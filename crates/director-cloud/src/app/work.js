// What a phone shows of the computer it is connected to now: terminals,
// chats with agents, what changed in the working copy, and its files.
// Everything shown is set with textContent, never as HTML.

import { Live } from "./live.js";
import { span, tr } from "./say.js";
import { pages } from "./web.js";

const $ = (id) => document.getElementById(id);
const dec = new TextDecoder();
const enc = new TextEncoder();
const query = (o) => new URLSearchParams(Object.entries(o).filter(([, v]) => v)).toString();

/** An element with its class, its text or children, and what a tap does. */
function el(tag, cls, inside, tap) {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (Array.isArray(inside)) e.append(...inside.filter(Boolean));
  else if (inside != null) e.textContent = inside;
  if (tag === "button") e.type = "button";
  if (tap) {
    e.addEventListener("click", tap);
    if (tag !== "button") {
      e.tabIndex = 0;
      e.addEventListener("keydown", (k) => k.key === "Enter" && k.target === e && tap(k));
    }
  }
  return e;
}

// ---- What is shown, worked out apart from the page (tested on its own).

/** The bytes a key of the bar, or a typed one with Ctrl or Alt held, sends. */
export function pressed(data, held) {
  let d = data;
  if (held.ctrl && d.length === 1) {
    const c = d.toUpperCase().charCodeAt(0);
    if (c >= 64 && c < 96) d = String.fromCharCode(c - 64);
    else if (d === " ") d = "\0";
    else if (d === "?") d = "\x7f";
  }
  return held.alt ? `\x1b${d}` : d;
}

/** A chat with what is new in it: `now` holds only the changed entries. */
export function merged(old, now) {
  if (!old || old.id !== now.id || now.rev < old.rev) return now;
  const all = new Map(old.entries.map((e) => [e.n, e]));
  for (const e of now.entries) all.set(e.n, e);
  return { ...now, entries: [...all.values()].filter((e) => e.n >= now.first).sort((a, b) => a.n - b.n) };
}

/** What a chat is doing, in words, and the colour of its dot. */
export function standing(h) {
  if (h.asks.length || h.status === "needs_sign_in") return [tr("Needs you"), "queued"];
  if (h.status === "working") return [h.stopping ? tr("Stopping") : tr("Working"), "running"];
  if (h.status === "starting") return [tr("Starting"), "running"];
  if (h.status === "waiting") return [tr("Waits its turn"), "queued"];
  if (h.status === "failed") return [tr("Did not start"), "failed"];
  if (h.paused) return [tr("Stopped"), "queued"];
  return [h.status === "asleep" ? tr("Asleep") : h.done_at == null ? tr("Ready") : tr("Your turn"), "done"];
}

/** A diff of git's as [op, line] pairs, without its heading. */
export function lines(diff) {
  const all = diff.split("\n");
  const from = all.findIndex((l) => l.startsWith("@@"));
  if (from < 0) return all.filter(Boolean).map((l) => [" ", l]);
  const body = all.slice(from);
  if (body.at(-1) === "") body.pop();
  return body.map((l) => (l.startsWith("@@") ? ["@", l.slice(1)] : [l[0] ?? " ", l.slice(1)]));
}

/** How much of an account's limits is gone, the fullest first; nothing of
 *  what began anew since it was told. */
export function gone(limits, account, now = Date.now()) {
  const l = limits.find((x) => (x.account ?? "") === account);
  return (l?.windows ?? [])
    .filter((w) => w.resets_at === undefined || w.resets_at * 1000 > now)
    .sort((a, b) => b.used_percent - a.used_percent)
    .map((w) => tr("{0}% of {1} used", Math.round(w.used_percent), span(w.minutes)))
    .join(", ");
}

/** The changes as two lists; one that is in both is changed twice. */
export function sides(changes) {
  return {
    staged: changes.filter((c) => c.staged && !c.conflict),
    not: changes.filter((c) => c.unstaged || c.conflict),
  };
}

// ---- The page.

const KEYS = [
  ["Esc", "\x1b"],
  ["Tab", "\t"],
  ["⇧Tab", "\x1b[Z"],
  ["Ctrl", null, "ctrl"],
  ["Alt", null, "alt"],
  ["←", "\x1b[D"],
  ["↑", "\x1b[A"],
  ["↓", "\x1b[B"],
  ["→", "\x1b[C"],
];

export function start(pairing, say) {
  let live = null;
  let tab = "terminals";
  let wait = 1000;
  let timer = 0;
  let every = 0;
  let known = { shells: [], agents: [] };
  let place = "";
  // Ends what the full screen view shows; set while it is open.
  let leave = null;

  const get = (path) => live.json("GET", path);
  const post = (path, body = {}) => live.json("POST", path, body);
  const trouble = (e) => ($("live-problem").textContent = String(e.message || e));
  /** Runs what a tap asks for once at a time, and says why it failed. */
  const doing = (button, f) => async () => {
    button.disabled = true;
    $("live-problem").textContent = "";
    try {
      await f();
    } catch (e) {
      trouble(e);
      if (leave) $("view-problem").textContent = String(e.message || e);
    } finally {
      button.disabled = false;
    }
  };

  function status(words, cls) {
    $("live-status").textContent = words;
    $("live-dot").className = `dot ${cls}`;
  }

  function connect() {
    clearTimeout(timer);
    if (live) return;
    status(tr("Connecting to {0}", pairing.live.computer), "queued");
    const mine = new Live(pairing, {
      here(info) {
        wait = 1000;
        status(tr("Connected to {0}", info.name), "done");
        $("live-body").hidden = false;
        $("cloud-files").hidden = true;
        live = mine;
        get("~/terminals/launchers").then((k) => (known = k)).then(show).catch(trouble);
        clearInterval(every);
        every = setInterval(() => !leave && !document.hidden && show().catch(() => {}), 4000);
      },
      gone(why) {
        live = null;
        clearInterval(every);
        $("live-body").hidden = true;
        $("cloud-files").hidden = false;
        if (why === "revoked") return status(tr("This phone's pairing was revoked."), "failed");
        status(
          why === "away"
            ? tr("{0} is not connected. Director must run there.", pairing.live.computer)
            : why === "full"
              ? tr("Too many phones are connected.")
              : tr("Not connected"),
          "failed",
        );
        if (!document.hidden) timer = setTimeout(connect, wait);
        wait = Math.min(wait * 2, 30000);
      },
    });
    live = mine;
  }
  document.addEventListener("visibilitychange", () => {
    if (document.hidden || live) return;
    wait = 1000;
    connect();
  });

  /** Opens the full screen view; `end` runs when it closes. */
  function view(title, end) {
    leave?.();
    leave = end;
    $("view-title").textContent = title;
    $("view-problem").textContent = "";
    $("view-body").replaceChildren();
    $("view-foot").replaceChildren();
    if (!$("view").open) $("view").showModal();
  }
  $("view").addEventListener("close", () => {
    leave?.();
    leave = null;
    if (live) show().catch(trouble);
  });

  // ---- Terminals

  async function terminal(t) {
    const { Terminal } = await import("./xterm.js");
    const box = el("div", "screen");
    const held = { ctrl: false, alt: false };
    const term = new Terminal({
      fontFamily: '"Geist Mono", ui-monospace, Menlo, Consolas, monospace',
      fontSize: 12,
      scrollback: 5000,
      theme: { background: "#0a0a0b", foreground: "#f4f4f5", cursor: "#8b9cff" },
    });
    let line = null;
    let at = 0;
    let old = 0;
    let done = false;
    const send = (d) => line?.bytes(enc.encode(d));
    const toggles = {};
    const hold = (k, on) => {
      held[k] = on;
      toggles[k].setAttribute("aria-pressed", String(on));
    };
    const type = (d) => {
      send(pressed(d, held));
      for (const k of ["ctrl", "alt"]) if (held[k]) hold(k, false);
    };
    const fit = () => {
      const s = box.querySelector(".xterm-screen");
      if (!s || !box.clientWidth) return;
      const w = s.clientWidth / term.cols;
      const h = s.clientHeight / term.rows;
      if (!w || !h) return;
      const cols = Math.max(20, Math.floor((box.clientWidth - 14) / w));
      const rows = Math.max(5, Math.floor(box.clientHeight / h));
      if (cols !== term.cols || rows !== term.rows) term.resize(cols, rows);
      line?.json({ cols, rows });
    };
    const seen = new ResizeObserver(fit);
    view(t.title, () => {
      done = true;
      seen.disconnect();
      line?.close();
      term.dispose();
    });
    $("view-body").append(box);
    const bar = el("div", "keys");
    for (const [name, data, k] of KEYS) {
      const b = el("button", "key", name, () => (k ? hold(k, !held[k]) : type(data)));
      // A tap must not take the keyboard away.
      b.addEventListener("pointerdown", (e) => e.preventDefault());
      if (k) {
        toggles[k] = b;
        b.setAttribute("aria-pressed", "false");
      }
      bar.append(b);
    }
    const end = el("button", "key danger", tr("End"));
    end.addEventListener(
      "click",
      doing(end, async () => {
        if (!confirm(tr("End {0}? What runs in it stops.", t.title))) return;
        await post(`/terminals/${t.id}/close`);
        $("view").close();
      }),
    );
    bar.append(end);
    $("view-foot").append(bar);
    term.open(box);
    term.onData((d) => {
      // Questions in a repeated part were answered when it was new.
      if (at < old && /^\x1b[[\]P]/.test(d)) return;
      type(d);
    });
    const over = (why) => {
      if (done) return;
      line = null;
      $("view-problem").textContent = why;
    };
    line = live.open(`/terminals/${t.id}/attach`, {
      text(m) {
        if (m.type === "start") [at, old] = [m.at, m.live];
        else if (m.type === "gap") at = m.at;
        else if (m.type === "ended") over(m.code == null ? tr("It ended.") : tr("It ended with {0}.", m.code));
        else if (m.type === "taken_over") over(tr("It is shown elsewhere now. Close this and open it again to have it here."));
      },
      bytes(b) {
        const copy = b.slice();
        term.write(copy, () => (at += copy.length));
      },
      end: (why) => over($("view-problem").textContent || why || tr("The connection ended.")),
    });
    seen.observe(box);
    fit();
    term.focus();
  }

  // ---- Accounts

  const limits = new Map();
  /** Which account an agent starts as from now on, for those that have
   *  more than one. It holds on the computer as well. */
  function account(id) {
    const a = known.agents.find((x) => x.id === id);
    if (!a?.can?.accounts.length) return null;
    const told = limits.get(id);
    if (!told || Date.now() - told.at > 60000) {
      limits.set(id, { at: Date.now(), all: told?.all ?? [] });
      get(`~/agents/${id}/account`)
        .then((r) => {
          limits.set(id, { at: Date.now(), all: r.limits });
          a.can.now.account = r.now ?? undefined;
          return show();
        })
        .catch(() => {});
    }
    const all = limits.get(id).all;
    const words = (n, name) => [name, gone(all, n)].filter(Boolean).join(" · ");
    const s = choice([["", words("", tr("Usual sign-in"))], ...a.can.accounts.map((n) => [n, words(n, n)])]);
    s.value = a.can.now.account ?? "";
    s.addEventListener("change", async () => {
      try {
        const r = await post(`~/agents/${id}/account`, { account: s.value || null });
        a.can.now.account = r.now ?? undefined;
      } catch (e) {
        s.value = a.can.now.account ?? "";
        trouble(e);
      }
    });
    return el("label", "field", [el("span", "label", tr("Account")), s]);
  }

  // What was chosen in a form stays when the list around it changes.
  const chosen = {};
  /** A choice of agent, with the account of the one that is chosen. */
  function agent(form, options) {
    const which = choice(options);
    if (options.some(([v]) => v === chosen[form])) which.value = chosen[form];
    const box = el("div", "field");
    const fits = () => {
      chosen[form] = which.value;
      const a = account(which.value.replace(/^a:/, ""));
      box.replaceChildren(...(a ? [a] : []));
      box.hidden = !a;
    };
    which.addEventListener("change", fits);
    fits();
    return { which, box };
  }

  async function terminals() {
    const all = await get("/terminals");
    const rows = all.map((t) => {
      const words = t.asleep ? tr("asleep") : t.running ? (t.attention ? tr("needs you") : tr("running")) : tr("ended");
      const cls = t.attention ? "queued" : t.running ? "running" : "";
      return row(cls, t.title, [words, t.place, t.host].filter(Boolean).join(" · "), () => terminal(t).catch(trouble));
    });
    const { which, box } = agent("terminals", [
      ...known.agents.filter((a) => a.installed).map((a) => [`a:${a.id}`, a.name]),
      ...known.shells.map((s) => [`s:${s.id}`, s.name]),
    ]);
    const own = tick(tr("In a workspace of its own"));
    const go = el("button", "primary", tr("Open"));
    go.addEventListener(
      "click",
      doing(go, async () => {
        const [k, id] = [which.value[0], which.value.slice(2)];
        const what = k === "a" ? { agent: id, new_workspace: own.box.checked } : { shell: id };
        await terminal(await post("/terminals", { ...what, cols: 80, rows: 24 }));
      }),
    );
    const fits = () => (own.hidden = !which.value.startsWith("a:"));
    which.addEventListener("change", fits);
    fits();
    return [list(rows, tr("No terminals are open.")), el("div", "card form", [el("div", "label", tr("New terminal")), which, box, own, go])];
  }

  // ---- Chats

  // How far a step of an agent is.
  const FAR = {
    pending: () => tr("waiting"),
    in_progress: () => tr("in progress"),
    completed: () => tr("done"),
    failed: () => tr("failed"),
    stopped: () => tr("stopped"),
  };

  function entry(e) {
    if (e.kind === "user") return el("div", "said mine", e.text);
    if (e.kind === "agent") return el("div", "said", e.text);
    if (e.kind === "thought") return el("details", "tool", [el("summary", "", tr("Thought")), el("div", "said", e.text)]);
    if (e.kind === "notice") return el("div", `note${e.bad ? " bad" : ""}`, e.text);
    if (e.kind === "asked") return el("div", "note", `${e.title}: ${e.answer}`);
    const inside = [el("summary", "", `${e.title} · ${FAR[e.status]?.() ?? e.status}`)];
    if (e.command) inside.push(el("pre", "mono", e.command));
    for (const d of e.diffs) inside.push(change(d));
    if (e.output) inside.push(el("pre", "mono", e.output));
    return el("details", "tool", inside);
  }

  function change(d) {
    const pre = el("pre", "mono");
    const rows = say.lineDiff(d.old ?? "", d.new) ?? d.new.split("\n").map((l) => ["+", l]);
    for (const [op, l] of rows) pre.append(el("span", op === "+" ? "add" : op === "-" ? "del" : "", `${op}${l}\n`));
    return el("div", "", [el("div", "label mono", d.path), pre]);
  }

  /** What the agent asks, with its answers or its form. */
  function question(a, act) {
    const parts = [el("div", "title", a.title), a.text && el("div", "said", a.text)];
    if (a.command) parts.push(el("pre", "mono", a.command));
    parts.push(...a.diffs.map(change));
    if (a.url) parts.push(el("div", "mono wrap", a.url));
    const row = el("div", "answers");
    const answer = (name, reply, cls) => {
      const b = el("button", cls, name);
      b.addEventListener("click", doing(b, () => act({ act: "reply", ask: a.id, reply: reply() })));
      row.append(b);
    };
    for (const x of a.answers) answer(x.name, () => ({ pick: x.id }), x.kind === "allow_once" ? "primary" : "ghost");
    if (!a.answers.length) {
      const fields = a.fields.map((f) => [f, field(f)]);
      parts.push(...fields.map(([, x]) => x.shown));
      answer(
        a.url ? tr("Done") : tr("Send"),
        () => ({ fill: Object.fromEntries(fields.map(([f, x]) => [f.name, x.value()]).filter(([, v]) => v !== undefined)) }),
        "primary",
      );
      answer(tr("Decline"), () => "decline", "ghost");
    }
    return el("div", "card ask", [...parts, row]);
  }

  function field(f) {
    const label = (x) => el("label", "field", [el("span", "label", f.title || f.name), x]);
    if (f.kind === "boolean") {
      const t = tick(f.title || f.name);
      t.box.checked = f.now === true;
      return { shown: t, value: () => t.box.checked };
    }
    if (f.kind === "one" || f.kind === "many") {
      const s = choice(f.choices.map((c) => [c.value, c.name]));
      s.multiple = f.kind === "many";
      const now = new Set([f.now].flat());
      for (const o of s.options) o.selected = now.has(o.value);
      const all = () => [...s.selectedOptions].map((o) => o.value);
      return { shown: label(s), value: () => (f.kind === "many" ? all() : all()[0]) };
    }
    const i = el("input");
    if (f.kind !== "text") i.inputMode = "decimal";
    i.value = f.now == null ? "" : String(f.now);
    const value = () => (i.value === "" ? undefined : f.kind === "text" ? i.value : Number(i.value));
    return { shown: label(i), value };
  }

  function chat(h) {
    let now = null;
    const log = el("div", "log");
    const asks = el("div", "asks");
    const text = el("textarea");
    text.rows = 2;
    text.placeholder = tr("Message");
    text.setAttribute("aria-label", tr("Message"));
    const act = (b) => post(`/chats/${h.id}`, b);
    const go = el("button", "primary", tr("Send"));
    go.addEventListener(
      "click",
      doing(go, async () => {
        if (!text.value.trim()) return;
        await act({ act: "say", text: text.value });
        text.value = "";
      }),
    );
    const stop = el("button", "ghost", tr("Stop"));
    stop.addEventListener("click", doing(stop, () => act({ act: "stop" })));
    const words = el("span", "muted grow");
    let shownAsks = "";
    const line = live.open(`/chats/${h.id}/attach`, {
      text(m) {
        const changed = new Set(m.entries.map((e) => e.n));
        const before = now;
        now = merged(now, m);
        const low = log.scrollHeight - log.scrollTop - log.clientHeight < 60;
        if (before && now.entries.length >= before.entries.length && now !== m) {
          for (const e of now.entries) {
            if (!changed.has(e.n)) continue;
            const x = entry(e);
            x.dataset.n = e.n;
            const there = log.querySelector(`[data-n="${Number(e.n)}"]`);
            if (there?.open) x.open = true;
            there ? there.replaceWith(x) : log.append(x);
          }
        } else {
          log.replaceChildren(
            ...now.entries.map((e) => {
              const x = entry(e);
              x.dataset.n = e.n;
              return x;
            }),
          );
        }
        // A form that is being filled in is left alone.
        const key = now.asks.map((a) => a.id).join();
        if (key !== shownAsks) asks.replaceChildren(...now.asks.map((a) => question(a, act)));
        shownAsks = key;
        const [verb] = standing(now);
        const waits = now.queue.length ? ` · ${tr("{0} waiting", now.queue.length)}` : "";
        words.textContent = (now.problem ?? verb) + waits;
        stop.hidden = !["starting", "working"].includes(now.status);
        if (low) log.scrollTop = log.scrollHeight;
      },
      end: (why) => leave && ($("view-problem").textContent = why || tr("The connection ended.")),
    });
    view(h.title || h.name, () => line.close());
    $("view-body").append(log);
    $("view-foot").append(asks, text, el("div", "row", [words, stop, go]));
  }

  async function chats() {
    const all = await get("/chats");
    const rows = all.map((h) => {
      const [verb, cls] = standing(h);
      return row(cls, h.title || h.name, [verb, h.name, h.place].filter(Boolean).join(" · "), () => chat(h));
    });
    const ready = known.agents.filter((a) => a.chat?.ready && a.installed);
    if (!ready.length) return [list(rows, tr("No chats yet. No agent on that computer can chat here."))];
    const { which, box } = agent("chats", ready.map((a) => [a.id, a.name]));
    const text = el("textarea");
    text.rows = 2;
    text.placeholder = tr("What to do");
    text.setAttribute("aria-label", tr("What to do"));
    const own = tick(tr("In a workspace of its own"));
    const go = el("button", "primary", tr("Start"));
    go.addEventListener(
      "click",
      doing(go, async () => {
        chat(await post("/chats", { agent: which.value, prompt: text.value || null, new_workspace: own.box.checked }));
      }),
    );
    return [list(rows, tr("No chats yet.")), el("div", "card form", [el("div", "label", tr("New chat")), which, box, text, own, go])];
  }

  // ---- Changes

  async function changes() {
    const g = await get(`/git?${query({ workspace: place })}`);
    const s = g.status;
    const act = (action, more = {}) => post("/git/do", { workspace: place, action, ...more });
    const button = (name, cls, f) => {
      const b = el("button", cls, name);
      b.addEventListener("click", doing(b, async () => (await f(), await show(true))));
      return b;
    };
    const where = choice([["", tr("The project's folder")], ...g.workspaces.map((w) => [w.name, w.name])]);
    where.value = place;
    where.setAttribute("aria-label", tr("Working copy"));
    where.addEventListener("change", () => {
      place = where.value;
      show(true).catch(trouble);
    });
    const { staged, not } = sides(s.changes);
    const part = (title, of, name, all, action) =>
      of.length
        ? [
            el("div", "row", [
              el("div", "label grow", `${title} (${of.length})`),
              button(all, "ghost small", () => act(action, { paths: of.map((c) => c.path) })),
            ]),
            el(
              "ul",
              "list files",
              of.map((c) => {
                const kind = c.conflict ? "C" : (action === "stage" ? c.unstaged : c.staged)[0].toUpperCase();
                const path = el("span", "grow mono", c.path);
                const open = async () => {
                  const q = query({ workspace: place, path: c.path, staged: action === "unstage" && "true" });
                  say.showLines(c.path, lines((await get(`/git/diff?${q}`)).diff));
                };
                const it = el("li", "file", [el("span", `op ${kind}`, kind), path], () => open().catch(trouble));
                const b = button(name, "ghost small", () => act(action, { paths: [c.path] }));
                b.addEventListener("click", (e) => e.stopPropagation());
                it.append(b);
                return it;
              }),
            ),
          ]
        : [];
    const message = el("textarea");
    message.id = "commit-message";
    message.rows = 2;
    message.placeholder = tr("Commit message");
    message.setAttribute("aria-label", tr("Commit message"));
    message.value = $("commit-message")?.value ?? "";
    const far = [s.ahead && tr("{0} to push", s.ahead), s.behind && tr("{0} to pull", s.behind)].filter(Boolean).join(" · ");
    return [
      where,
      el("p", "muted mono", [s.branch ?? tr("no branch"), far, s.operation].filter(Boolean).join(" · ")),
      ...part(tr("Staged"), staged, tr("Unstage"), tr("Unstage all"), "unstage"),
      ...part(tr("Changes"), not, tr("Stage"), tr("Stage all"), "stage"),
      s.changes.length ? null : el("p", "muted center", tr("Nothing changed.")),
      staged.length
        ? el("div", "card form", [
            message,
            button(tr("Commit"), "primary", async () => {
              await act("commit", { message: message.value });
              message.value = "";
            }),
          ])
        : null,
      s.upstream || s.ahead
        ? el("div", "row", [
            s.behind ? button(tr("Pull"), "ghost", () => act("pull")) : null,
            s.ahead ? button(tr("Push"), "ghost", () => act("push")) : null,
          ])
        : null,
    ];
  }

  // ---- Files

  let folder = "";
  let sought = "";

  async function file(path) {
    const b = await live.bytes("GET", `/files/content?${query({ path })}`);
    const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", b));
    let over = [...hash].map((x) => x.toString(16).padStart(2, "0")).join("");
    if (b.includes(0)) throw new Error(tr("{0} is not text.", path));
    const text = el("textarea", "mono edit");
    text.value = dec.decode(b);
    // Saved with the line ends it had: a text area knows only one kind.
    const windows = dec.decode(b).includes("\r\n");
    text.spellcheck = false;
    text.setAttribute("aria-label", path);
    const save = el("button", "primary", tr("Save"));
    save.disabled = true;
    let dirty = false;
    text.addEventListener("input", () => {
      dirty = true;
      save.disabled = false;
    });
    save.addEventListener("click", async () => {
      save.disabled = true;
      const out = enc.encode(windows ? text.value.replace(/\r?\n/g, "\r\n") : text.value);
      try {
        // Refused when the file changed there since it was read here.
        await live.json("POST", `/files/content?${query({ path, replace: "true", over })}`, out);
        const h = new Uint8Array(await crypto.subtle.digest("SHA-256", out));
        over = [...h].map((x) => x.toString(16).padStart(2, "0")).join("");
        dirty = false;
        $("view-problem").textContent = tr("Saved.");
      } catch (e) {
        save.disabled = false;
        $("view-problem").textContent = String(e.message || e);
      }
    });
    view(path, () => {});
    $("view-body").append(text);
    $("view-foot").append(el("div", "row", [el("span", "grow"), save]));
    $("view").oncancel = (e) => dirty && !confirm(tr("Close without saving?")) && e.preventDefault();
  }

  async function files() {
    const find = el("input", "mono");
    find.type = "search";
    find.placeholder = tr("Find a file");
    find.setAttribute("aria-label", tr("Find a file"));
    find.value = sought;
    find.addEventListener("change", () => {
      sought = find.value.trim();
      show(true).catch(trouble);
    });
    const open = (path) => file(path).catch(trouble);
    let rows;
    if (sought) {
      const found = await get(`/files/search?${query({ q: sought })}`);
      rows = found.found.map((f) => el("li", "file", [el("span", "grow mono", f.path)], () => open(f.path)));
    } else {
      const all = await get(`/files?${query({ path: folder })}`);
      const go = (to) => () => {
        folder = to;
        show(true).catch(trouble);
      };
      rows = all.map((f) => {
        const path = folder ? `${folder}/${f.name}` : f.name;
        const dir = f.kind === "dir";
        const cls = f.git === "ignored" ? "file none" : "file";
        return el("li", cls, [el("span", "grow mono", dir ? `${f.name}/` : f.name)], dir ? go(path) : () => open(path));
      });
      if (folder) rows.unshift(el("li", "file", [el("span", "grow mono", "..")], go(folder.split("/").slice(0, -1).join("/"))));
    }
    return [find, el("p", "muted mono", sought ? "" : folder || tr("The project's folder")), list(rows, tr("Nothing here."), "list files")];
  }

  // ---- Parts they share

  function row(cls, title, below, tap) {
    return el("li", "job", [el("span", `dot ${cls}`), el("div", "grow", [el("div", "title", title), el("div", "meta mono", below)])], tap);
  }
  function list(rows, none, cls = "list") {
    return rows.length ? el("ul", cls, rows) : el("p", "muted center", none);
  }
  function choice(options) {
    const s = el("select");
    for (const [v, name] of options) s.append(Object.assign(el("option", "", name), { value: v }));
    return s;
  }
  function tick(name) {
    const box = el("input");
    box.type = "checkbox";
    const l = el("label", "tick", [box, el("span", "", name)]);
    return Object.assign(l, { box });
  }

  const kit = { el, doing, view, get, post, row, list, live: () => live };
  const SHOWS = { terminals, chats, changes, files, pages: () => pages(kit) };
  let turn = 0;
  let last = "";
  /** Shows the open tab again, unless something in it is being used. */
  async function show(asked = false) {
    const mine = ++turn;
    const parts = (await SHOWS[tab]()).filter(Boolean);
    const body = $("live-tab");
    const used = body.contains(document.activeElement) && /^(SELECT|INPUT|TEXTAREA)$/.test(document.activeElement.tagName);
    if (mine !== turn || (used && asked !== true)) return;
    const made = el("div", "", parts);
    const now = tab + made.textContent;
    // The same again: what was typed or chosen stays.
    if (now === last && asked !== true) return;
    last = now;
    body.replaceChildren(...made.childNodes);
  }
  for (const b of $("live-tabs").children) {
    b.addEventListener("click", () => {
      tab = b.dataset.tab;
      for (const o of $("live-tabs").children) o.setAttribute("aria-selected", String(o === b));
      $("live-problem").textContent = "";
      show(true).catch(trouble);
    });
  }
  $("live").hidden = false;
  connect();
}
