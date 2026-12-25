// The pages of the computer's browser on a phone: their live picture, and
// what a finger does to it. The page runs on the computer; the phone gets
// pictures alone, so nothing of a page ever runs here.

import { tr } from "./say.js";

/** Where on the page a point of its picture is. */
export function spot(at, box, size) {
  const part = (v, from, len, all) => Math.min(all, Math.max(0, ((v - from) * all) / (len || 1)));
  return {
    x: part(at.clientX, box.left, box.width, size.width),
    y: part(at.clientY, box.top, box.height, size.height),
  };
}

/** How two fingers changed the picture: larger from where they are, and
 *  moved along with them. It never leaves its frame empty. */
export function pinched(old, before, now, frame) {
  const mid = (p) => ({ x: (p[0].x + p[1].x) / 2, y: (p[0].y + p[1].y) / 2 });
  const far = (p) => Math.hypot(p[0].x - p[1].x, p[0].y - p[1].y) || 1;
  const [a, b] = [mid(before), mid(now)];
  const by = Math.min(4, Math.max(1, (old.by * far(now)) / far(before)));
  const kept = (v, all) => Math.min(0, Math.max(all * (1 - by), v));
  return {
    by,
    x: kept(b.x - ((a.x - old.x) * by) / old.by, frame.width),
    y: kept(b.y - ((a.y - old.y) * by) / old.by, frame.height),
  };
}

/** What a page is called in a list. */
export function named(t) {
  if (t.title.trim()) return t.title.trim();
  if (t.url === "about:blank") return tr("New page");
  try {
    return new URL(t.url).host || t.url;
  } catch {
    return t.url;
  }
}

const KEYS = [
  ["Enter", "Enter"],
  ["Tab", "Tab"],
  ["⌫", "Backspace"],
  ["Esc", "Escape"],
  ["↑", "ArrowUp"],
  ["↓", "ArrowDown"],
];

/** The page `t` over the whole screen. `kit` is what the rest of the work
 *  on the computer has too: `el`, `view`, `doing`, `live`, `get`, `post`. */
export function page(kit, t, { small = false } = {}) {
  const { el, doing } = kit;
  const problem = document.getElementById("view-problem");
  const act = (what) => kit.post(`/browser/tabs/${t.id}`, what);
  let now = t;
  let over = false;
  let line = null;

  const img = el("img", "page");
  img.alt = tr("The page");
  img.draggable = false;
  const stage = el("div", "stage", [img]);
  const asked = el("div");

  // ---- What it is told

  const pass = (what) => line?.json({ pass: what });
  const mouse = (kind, at, more = {}) => pass({ mouse: { kind, ...at, ...more } });
  const tap = (e) => {
    const at = spot(e, img.getBoundingClientRect(), now.size);
    mouse("move", at);
    mouse("down", at, { button: "left", buttons: 1, count: 1 });
    mouse("up", at, { button: "left", buttons: 0, count: 1 });
  };

  let look = { by: 1, x: 0, y: 0 };
  const shown = () => (img.style.transform = `translate(${look.x}px, ${look.y}px) scale(${look.by})`);
  const fingers = new Map();
  let moved = false;
  let owed = null;
  const point = (e) => {
    const r = stage.getBoundingClientRect();
    return { x: e.clientX - r.left, y: e.clientY - r.top };
  };
  stage.addEventListener("pointerdown", (e) => {
    if (!fingers.size) moved = false;
    fingers.set(e.pointerId, { ...point(e), from: point(e) });
    stage.setPointerCapture(e.pointerId);
  });
  stage.addEventListener("pointermove", (e) => {
    const f = fingers.get(e.pointerId);
    if (!f) return;
    const at = point(e);
    if (fingers.size === 2) {
      const before = [...fingers.values()];
      const after = [...fingers].map(([id, p]) => (id === e.pointerId ? at : p));
      look = pinched(look, before, after, { width: stage.clientWidth, height: stage.clientHeight });
      moved = true;
      shown();
    } else if (moved || Math.hypot(at.x - f.from.x, at.y - f.from.y) > 8) {
      // One finger moves the page under it, as on every phone.
      if (!moved) Object.assign(f, f.from);
      moved = true;
      const many = now.size.width / (img.getBoundingClientRect().width || 1);
      const turn = { dx: (f.x - at.x) * many, dy: (f.y - at.y) * many };
      if (owed) {
        owed.dx += turn.dx;
        owed.dy += turn.dy;
      } else {
        owed = turn;
        const where = spot(e, img.getBoundingClientRect(), now.size);
        requestAnimationFrame(() => {
          mouse("wheel", where, owed);
          owed = null;
        });
      }
    }
    Object.assign(f, at);
  });
  const up = (e) => {
    const last = fingers.delete(e.pointerId) && !fingers.size;
    if (last && !moved && e.type === "pointerup") tap(e);
  };
  stage.addEventListener("pointerup", up);
  stage.addEventListener("pointercancel", up);

  // ---- What is around it

  const button = (name, label, f) => {
    const b = el("button", "key", name);
    b.setAttribute("aria-label", label);
    b.addEventListener("click", doing(b, async () => (await f(), await refresh())));
    return b;
  };
  const back = button("←", tr("Back"), () => act({ do: "back" }));
  const forward = button("→", tr("Forward"), () => act({ do: "forward" }));
  const again = button("⟳", tr("Load it again"), () => act({ do: "reload" }));
  const address = el("input", "mono");
  address.setAttribute("aria-label", tr("Address"));
  address.placeholder = tr("Address, or what to look for");
  address.inputMode = "url";
  address.autocapitalize = "off";
  address.spellcheck = false;
  const where = el("form", "row bar", [back, forward, again, address]);
  where.addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!address.value.trim()) return;
    address.blur();
    problem.textContent = "";
    try {
      await act({ do: "go", url: address.value.trim() });
      await refresh();
    } catch (x) {
      problem.textContent = String(x.message || x);
    }
  });

  const fits = () => ({
    width: Math.max(200, stage.clientWidth),
    height: Math.max(150, stage.clientHeight),
    mobile: true,
    scale: Math.min(2, window.devicePixelRatio || 1),
  });
  // As the page is on the computer, or as this phone would have it.
  const size = el("button", "key", tr("Phone size"));
  size.addEventListener(
    "click",
    doing(size, async () => {
      const on = now.fixed && now.size.mobile;
      await act(on ? { do: "size", fixed: false, width: 1280, height: 800, mobile: false, scale: 1 } : { do: "size", fixed: true, ...fits() });
      look = { by: 1, x: 0, y: 0 };
      shown();
      await refresh();
    }),
  );
  const close = el("button", "key danger", tr("Close page"));
  close.addEventListener(
    "click",
    doing(close, async () => {
      await act({ do: "close" });
      document.getElementById("view").close();
    }),
  );
  const text = el("input");
  text.placeholder = tr("Type on the page");
  text.setAttribute("aria-label", tr("Type on the page"));
  text.autocapitalize = "off";
  text.autocomplete = "off";
  const type = el("button", "primary", tr("Type"));
  type.type = "submit";
  const typing = el("form", "row", [text, type]);
  typing.addEventListener("submit", (e) => {
    e.preventDefault();
    if (text.value) pass({ text: text.value });
    text.value = "";
  });
  const keys = el("div", "keys", [
    ...KEYS.map(([name, key]) => {
      const b = el("button", "key", name, () => pass({ key }));
      // A tap must not take the keyboard away.
      b.addEventListener("pointerdown", (e) => e.preventDefault());
      return b;
    }),
    size,
    close,
  ]);

  // ---- How it is now

  let question = "";
  function ask(q) {
    const key = q ? `${q.kind} ${q.text}` : "";
    if (key === question) return;
    question = key;
    if (!q) return asked.replaceChildren();
    const words = q.kind === "beforeunload" ? tr("Leave it? What you typed there may be lost.") : q.text;
    const say = el("input");
    say.setAttribute("aria-label", tr("Your answer"));
    const reply = (name, cls, yes) => {
      const b = el("button", cls, name);
      const what = () => ({ do: "answer", yes, ...(yes && q.kind === "prompt" ? { text: say.value } : {}) });
      b.addEventListener("click", doing(b, async () => (await act(what()), await refresh())));
      return b;
    };
    asked.replaceChildren(
      el("div", "card ask", [
        el("div", "label", tr("The page says")),
        el("div", "said", words),
        q.kind === "prompt" ? say : null,
        el("div", "answers", [reply(tr("OK"), "primary", true), q.kind === "alert" ? null : reply(tr("Cancel"), "ghost", false)]),
      ]),
    );
  }

  async function refresh() {
    const { tabs } = await kit.get("/browser/tabs");
    const found = tabs.find((x) => x.id === t.id);
    if (over) return;
    if (!found) {
      problem.textContent = tr("The page was closed on the computer.");
      return;
    }
    now = found;
    document.getElementById("view-title").textContent = named(now);
    if (document.activeElement !== address) address.value = now.url === "about:blank" ? "" : now.url;
    back.disabled = !now.back;
    forward.disabled = !now.forward;
    size.setAttribute("aria-pressed", String(now.fixed && now.size.mobile));
    ask(now.question);
    if (now.failed) problem.textContent = now.failed;
  }

  kit.view(named(t), () => {
    over = true;
    clearInterval(every);
    line?.close();
  });
  document.getElementById("view-body").append(where, asked, stage);
  document.getElementById("view-foot").append(typing, keys);
  line = kit.live().open(`/browser/tabs/${t.id}/watch`, {
    // A picture is base64 as it is; everything else is an object.
    raw(m) {
      if (!m.startsWith("{")) img.src = `data:image/jpeg;base64,${m}`;
      else if (JSON.parse(m).error) problem.textContent = JSON.parse(m).error;
    },
    end: (why) => !over && (problem.textContent = why || tr("The connection ended.")),
  });
  const every = setInterval(() => !document.hidden && refresh().catch(() => {}), 1500);
  const first = small ? act({ do: "size", fixed: true, ...fits() }) : Promise.resolve();
  first.then(refresh).catch((e) => (problem.textContent = String(e.message || e)));
}

/** The list of open pages, and where to open another. */
export async function pages(kit) {
  const { el, doing } = kit;
  const { tabs } = await kit.get("/browser/tabs");
  const rows = tabs.map((t) => {
    const below = [t.asleep && tr("asleep"), t.question && tr("needs you"), t.place, t.via, t.title.trim() && t.url];
    const cls = t.question ? "queued" : t.asleep ? "" : "running";
    return kit.row(cls, named(t), below.filter(Boolean).join(" · "), () => page(kit, t));
  });
  const url = el("input", "mono");
  url.id = "page-address";
  url.placeholder = tr("{0}, or what to look for", "localhost:3000");
  url.setAttribute("aria-label", tr("Address"));
  url.inputMode = "url";
  url.autocapitalize = "off";
  url.spellcheck = false;
  url.value = document.getElementById("page-address")?.value ?? "";
  const go = el("button", "primary", tr("Open"));
  go.addEventListener(
    "click",
    doing(go, async () => {
      const t = await kit.post("/browser/tabs", { url: url.value.trim() || "about:blank" });
      url.value = "";
      page(kit, t, { small: true });
    }),
  );
  return [
    kit.list(rows, tr("No pages are open.")),
    el("div", "card form", [el("div", "label", tr("New page, in the browser on the computer")), url, go]),
  ];
}
