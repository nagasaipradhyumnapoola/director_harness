// Drives the app's pages over the debugging port of its web view.
import { writeFileSync } from "node:fs";

export const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

export async function connect(port) {
  let url;
  for (let i = 0; i < 450 && !url; i++) {
    url = await fetch(`http://127.0.0.1:${port}/json/version`).then(
      async (r) => (await r.json()).webSocketDebuggerUrl,
      () => null,
    );
    if (!url) await sleep(200);
  }
  if (!url) throw new Error("the app did not start");
  const ws = new WebSocket(url);
  await new Promise((ok, no) => {
    ws.onopen = ok;
    ws.onerror = () => no(new Error("no connection to the app"));
  });
  let last = 0;
  const waiting = new Map();
  const pages = new Map();
  const send = (method, params = {}, sessionId) =>
    new Promise((ok, no) => {
      const id = ++last;
      waiting.set(id, { ok, no });
      setTimeout(() => waiting.delete(id) && no(new Error(`${method} took too long`)), 20_000);
      ws.send(JSON.stringify({ id, method, params, sessionId }));
    });
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id) {
      const w = waiting.get(m.id);
      waiting.delete(m.id);
      return m.error ? w?.no(new Error(m.error.message)) : w?.ok(m.result);
    }
    if (m.method === "Target.attachedToTarget") {
      const { sessionId, targetInfo } = m.params;
      pages.set(sessionId, targetInfo);
      send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true }, sessionId).catch(() => {});
    } else if (m.method === "Target.detachedFromTarget") pages.delete(m.params.sessionId);
    else if (m.method === "Target.targetInfoChanged") {
      for (const [s, t] of pages) if (t.targetId === m.params.targetInfo.targetId) pages.set(s, m.params.targetInfo);
    }
  };
  await send("Target.setDiscoverTargets", { discover: true });
  await send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true });

  const js = async (s, expression) => {
    const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, userGesture: true }, s);
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };
  const until = async (s, expression, what = expression) => {
    for (let i = 0; i < 150; i++) {
      const v = await js(s, expression).catch(() => null);
      if (v) return v;
      await sleep(200);
    }
    throw new Error(`never: ${what}`);
  };
  /** The page or frame at an address. */
  const at = async (is, what) => {
    for (let i = 0; i < 150; i++) {
      for (const [s, t] of pages) if (is(t.url, t.type)) return s;
      await sleep(200);
    }
    throw new Error(`no ${what}: ${[...pages.values()].map((t) => t.url).join(", ")}`);
  };
  /** Clicks what has this name, the way a pointer does. */
  const click = async (s, name, role = "button,[role=menuitem],[role=tab],[cmdk-item]") => {
    const find = `(() => {
      const all = [...document.querySelectorAll(${JSON.stringify(role)})].filter((e) => e.offsetParent !== null);
      const n = (e) => (e.getAttribute("aria-label") ?? e.textContent).trim();
      const e = all.find((e) => n(e) === ${JSON.stringify(name)}) ?? all.find((e) => n(e).startsWith(${JSON.stringify(name)}));
      if (!e) return null;
      e.scrollIntoView({ block: "nearest" });
      const r = e.getBoundingClientRect();
      return [r.x + r.width / 2, r.y + r.height / 2];
    })()`;
    const [x, y] = await until(s, find, `click ${name}`);
    for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
      const button = type === "mouseMoved" ? "none" : "left";
      const sent = send("Input.dispatchMouseEvent", { type, x, y, button, buttons: type === "mousePressed" ? 1 : 0, clickCount: 1 }, s);
      // What opens a window takes the front, and then this page answers late.
      await (type === "mouseReleased" ? Promise.race([sent.catch(() => {}), sleep(700)]) : sent);
    }
    await sleep(300);
  };
  const shot = async (s, file) => {
    const r = await send("Page.captureScreenshot", { format: "png" }, s).catch(() => null);
    if (r) writeFileSync(file, Buffer.from(r.data, "base64"));
  };
  return { js, until, at, click, shot, pages, close: () => ws.close() };
}
