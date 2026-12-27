// Octopus mobile web client: continue a project from a phone (spec §77).
// Talks only to the relay that served it; seals and opens every value on
// the phone. Everything shown is set with textContent, never as HTML.

import { sealer } from "./seal.js";
import { isOn, possible, turnOff, turnOn } from "./push.js";
import { start } from "./work.js";
import { ago, choose, chosen, load, NAMES, tr } from "./say.js";

const STORE = "octopus.pairing.v1";
// Phones paired before the program was called Octopus stay paired. First of
// all, so that a link never replaces such a pairing without asking.
try {
  const old = localStorage.getItem("director.pairing.v1");
  if (old && !localStorage.getItem(STORE)) localStorage.setItem(STORE, old);
  localStorage.removeItem("director.pairing.v1");
} catch {}
const $ = (id) => document.getElementById(id);
const dec = new TextDecoder();
const enc = new TextEncoder();

function readPairing() {
  const m = location.hash.match(/^#pair=([A-Za-z0-9_-]+)$/);
  if (m) {
    try {
      const b64 = m[1].replace(/-/g, "+").replace(/_/g, "/");
      const json = atob(b64 + "===".slice((b64.length + 3) % 4));
      const p = JSON.parse(json);
      // A pairing is accepted only for the relay that served this page,
      // and never replaces an existing one without the user saying so: a
      // link someone else sent must not quietly move this phone's tasks
      // into their project.
      let current = null;
      try { current = JSON.parse(localStorage.getItem(STORE) || "null"); } catch {}
      const sameRelay = typeof p.relay === "string" && new URL(p.relay).origin === location.origin;
      const fresh = !current || current.project !== p.project || current.token !== p.token;
      const ok =
        p.token && p.project && p.key && sameRelay &&
        (!current || !fresh ||
          confirm(
            [
              tr("Replace this phone's pairing?"),
              `${tr("New project: {0}", String(p.project).slice(0, 12))}\n${tr("New device name: {0}", String(p.device || ""))}`,
              tr("Only continue if you just opened this link from your own computer."),
            ].join("\n\n"),
          ));
      history.replaceState(null, "", location.pathname);
      if (ok) {
        try { localStorage.setItem(STORE, JSON.stringify(p)); } catch {}
        return p;
      }
      return current;
    } catch {}
    history.replaceState(null, "", location.pathname);
  }
  try { return JSON.parse(localStorage.getItem(STORE) || "null"); } catch { return null; }
}

function island(verb, meta, state) {
  $("island-verb").textContent = verb;
  $("island-meta").textContent = meta;
  $("glyph").className = "glyph " + (state || "");
}

function id16() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");
}

async function client(p) {
  const s = await sealer(p.key);
  const base = `p/${p.project}/`;
  const auth = { authorization: `Bearer ${p.token}` };
  const api = {
    async get(rest) {
      const key = base + rest;
      const r = await fetch(`/v1/o/${key}`, { headers: auth, cache: "no-store" });
      if (r.status === 404) return null;
      if (r.status === 401 || r.status === 403) throw new Error(tr("This phone's pairing was revoked."));
      if (!r.ok) throw new Error(`relay: ${r.status}`);
      const plain = await s.open(key, new Uint8Array(await r.arrayBuffer()));
      return JSON.parse(dec.decode(plain));
    },
    async bytes(rest) {
      const key = base + rest;
      const r = await fetch(`/v1/o/${key}`, { headers: auth, cache: "no-store" });
      if (r.status === 404) return null;
      if (!r.ok) throw new Error(`relay: ${r.status}`);
      return s.open(key, new Uint8Array(await r.arrayBuffer()));
    },
    async create(rest, value) {
      const key = base + rest;
      const body = await s.seal(key, enc.encode(JSON.stringify(value)));
      const r = await fetch(`/v1/o/${key}`, { method: "PUT", headers: { ...auth, "if-none-match": "*" }, body });
      if (r.status === 412) return "exists";
      if (!r.ok) throw new Error(`relay: ${r.status}`);
      return "created";
    },
    async put(rest, value) {
      const key = base + rest;
      const body = await s.seal(key, enc.encode(JSON.stringify(value)));
      const r = await fetch(`/v1/o/${key}`, { method: "PUT", headers: auth, body });
      if (!r.ok) throw new Error(`relay: ${r.status}`);
    },
    async remove(rest) {
      const r = await fetch(`/v1/o/${base + rest}`, { method: "DELETE", headers: auth });
      if (!r.ok && r.status !== 404) throw new Error(`relay: ${r.status}`);
    },
    async list(rest) {
      const r = await fetch(`/v1/list?prefix=${encodeURIComponent(base + rest)}`, { headers: auth, cache: "no-store" });
      if (!r.ok) throw new Error(`relay: ${r.status}`);
      return (await r.json()).keys.map((k) => k.slice(base.length));
    },
  };
  return api;
}

async function sha256hex(bytes) {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
}

// A file's text, checked against the index it is listed in: the relay
// cannot swap one file for another.
async function readText(api, f) {
  if (!f || !f.text) return null;
  const b = await api.bytes(`t/${f.blob}`);
  if (!b) return null;
  if ((await sha256hex(b)) !== f.sha256) throw new Error(tr("{0} does not match its index", f.path));
  return dec.decode(b);
}

// The lines of `a` and `b` as [op, line] pairs (" ", "-", "+"), with three
// lines of context around the part that differs; null when the part is
// too long to compare on a phone.
export function lineDiff(a, b) {
  const x = a.split("\n");
  const y = b.split("\n");
  let s = 0;
  while (s < x.length && s < y.length && x[s] === y[s]) s++;
  let e = 0;
  while (e < x.length - s && e < y.length - s && x[x.length - 1 - e] === y[y.length - 1 - e]) e++;
  const xs = x.slice(s, x.length - e);
  const ys = y.slice(s, y.length - e);
  const n = xs.length;
  const m = ys.length;
  if (n * m > 4_000_000) return null;
  const w = m + 1;
  const t = new Uint32Array((n + 1) * w);
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      t[i * w + j] = xs[i] === ys[j] ? t[(i + 1) * w + j + 1] + 1 : Math.max(t[(i + 1) * w + j], t[i * w + j + 1]);
    }
  }
  const ops = [];
  for (let k = Math.max(0, s - 3); k < s; k++) ops.push([" ", x[k]]);
  let i = 0;
  let j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && xs[i] === ys[j]) {
      ops.push([" ", xs[i]]);
      i++;
      j++;
    } else if (i < n && (j === m || t[(i + 1) * w + j] >= t[i * w + j + 1])) {
      // Removed lines before added ones, as diffs show them.
      ops.push(["-", xs[i]]);
      i++;
    } else {
      ops.push(["+", ys[j]]);
      j++;
    }
  }
  for (let k = x.length - e; k < Math.min(x.length, x.length - e + 3); k++) ops.push([" ", x[k]]);
  return ops;
}

// What changed between two indexes: added, modified and deleted paths.
export function changes(before, after) {
  const old = new Map((before ? before.files : []).map((f) => [f.path, f]));
  const out = [];
  for (const f of after.files) {
    const o = old.get(f.path);
    if (!o) out.push({ op: "A", path: f.path, old: null, now: f });
    else if (o.sha256 !== f.sha256) out.push({ op: "M", path: f.path, old: o, now: f });
    old.delete(f.path);
  }
  for (const o of old.values()) out.push({ op: "D", path: o.path, old: o, now: null });
  return out.sort((p, q) => p.path.localeCompare(q.path));
}

function size(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1048576) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1048576).toFixed(1)} MB`;
}

// Shows lines in the file dialog; a diff colours what was added and removed
// and folds long runs that stayed the same.
function showLines(title, lines) {
  $("file-title").textContent = title;
  const pre = $("file-body");
  pre.replaceChildren();
  let same = 0;
  const flush = (run) => {
    for (const [op, line] of run) {
      const span = document.createElement("span");
      span.className = op === "+" ? "add" : op === "-" ? "del" : op === "@" ? "gap" : "";
      span.textContent = `${op}${line}\n`;
      pre.append(span);
    }
  };
  let run = [];
  for (const l of lines) {
    if (l[0] === " ") {
      run.push(l);
      same++;
      continue;
    }
    if (same > 8) {
      flush(run.slice(0, 3));
      const gap = document.createElement("span");
      gap.className = "gap";
      gap.textContent = `… ${tr("{0} lines the same", same - 6)}\n`;
      pre.append(gap);
      flush(run.slice(-3));
    } else flush(run);
    run = [];
    same = 0;
    flush([l]);
  }
  flush(same > 3 ? run.slice(0, 3) : run);
  if (!$("file-dialog").open) $("file-dialog").showModal();
}

function showText(title, text) {
  $("file-title").textContent = title;
  $("file-body").replaceChildren(document.createTextNode(text));
  if (!$("file-dialog").open) $("file-dialog").showModal();
}

function jobState(view) {
  // Task states as `octopus run` reports them (VERIFIED, ...), plus the
  // runtime's own REFUSED, STOPPED and FAILED.
  if (view.result) return String(view.result.state).toUpperCase() === "VERIFIED" ? "done" : "failed";
  if (view.lease && Date.parse(view.lease.expires_at) > Date.now()) return "running";
  return "queued";
}

// How a task ended, in words; one that is not known here is said as it came.
const ENDED = {
  VERIFIED: () => tr("verified"),
  PARTIALLY_VERIFIED: () => tr("partially verified"),
  COMPLETED_WITH_LIMITATIONS: () => tr("completed with limitations"),
  FAILED: () => tr("failed"),
  CANCELLED: () => tr("cancelled"),
  BLOCKED: () => tr("blocked"),
  AWAITING_APPROVAL: () => tr("awaiting approval"),
  REFUSED: () => tr("refused"),
  STOPPED: () => tr("stopped"),
};

function describe(view) {
  const st = jobState(view);
  if (st === "running") return tr("running on {0}", view.lease.holder);
  if (st === "queued") return tr("queued {0}", ago(view.job.created_at));
  const state = String(view.result.state).toUpperCase();
  const word = ENDED[state]?.() ?? state.toLowerCase().replaceAll("_", " ");
  const cost = view.result.cost_usd != null && `$${view.result.cost_usd.toFixed(2)}`;
  return [word, view.result.holder, ago(view.result.finished_at), cost].filter(Boolean).join(" · ");
}

async function loadJobs(api) {
  const keys = await api.list("j/");
  const ids = [...new Set(keys.filter((k) => k.endsWith("/job")).map((k) => k.split("/")[1]))];
  const views = await Promise.all(
    ids.map(async (id) => {
      const job = await api.get(`j/${id}/job`);
      if (!job) return null;
      const [lease, result] = await Promise.all([api.get(`j/${id}/lease`), api.get(`j/${id}/result`)]);
      const msgKeys = keys.filter((k) => k.startsWith(`j/${id}/m/`));
      return { job, lease, result, msgKeys };
    }),
  );
  return views.filter(Boolean).sort((a, b) => Date.parse(b.job.created_at) - Date.parse(a.job.created_at));
}

function renderHead(head) {
  if (!head || !head.version) {
    $("head-version").textContent = tr("none yet");
    $("head-seq").textContent = "";
    $("head-meta").textContent = tr("Push to Cloud from the computer to start.");
    return;
  }
  $("head-version").textContent = head.version.slice(0, 12);
  $("head-seq").textContent = `#${head.seq}`;
  $("head-meta").textContent = `${tr("from {0}", head.device)} · ${ago(head.at)}`;
}

function renderJobs(views, open) {
  const ul = $("jobs");
  ul.replaceChildren();
  $("no-jobs").hidden = views.length > 0;
  for (const v of views) {
    const li = document.createElement("li");
    li.className = "job";
    li.tabIndex = 0;
    const dot = document.createElement("span");
    dot.className = "dot " + jobState(v);
    const body = document.createElement("div");
    body.className = "grow";
    const t = document.createElement("div");
    t.className = "title";
    t.textContent = v.job.objective;
    const m = document.createElement("div");
    m.className = "meta mono";
    m.textContent = describe(v);
    body.append(t, m);
    li.append(dot, body);
    li.addEventListener("click", () => open(v));
    li.addEventListener("keydown", (e) => e.key === "Enter" && open(v));
    ul.append(li);
  }
}

// The card that turns notifications on and off, or says what they need.
async function notifications(api, device) {
  $("push-card").hidden = false;
  const note = $("push-note");
  const btn = $("push");
  if (!device || !possible()) {
    note.textContent = !isSecureContext
      ? tr("They need an https address for the relay.")
      : tr("On an iPhone, add this page to the Home Screen and pair it there.");
    return;
  }
  let on = false;
  const show = () => {
    btn.hidden = false;
    btn.textContent = on ? tr("Turn off") : tr("Turn on");
    note.textContent = on ? tr("This phone hears when an agent is done or needs you.") : tr("Hear when an agent is done or needs you.");
  };
  on = await isOn(api, device);
  show();
  btn.addEventListener("click", async () => {
    btn.disabled = true;
    try {
      await (on ? turnOff(api, device) : turnOn(api, device));
      on = !on;
      show();
    } catch (e) {
      note.textContent = String(e.message || e);
    } finally {
      btn.disabled = false;
    }
  });
}

function languages() {
  const s = $("language");
  for (const [v, name] of [["", tr("Like this phone")], ...Object.entries(NAMES)]) s.append(new Option(name, v));
  s.value = chosen();
  s.addEventListener("change", () => choose(s.value));
}

async function main() {
  await load();
  $("pair-form").addEventListener("submit", (e) => {
    e.preventDefault();
    const m = $("pair-link").value.trim().match(/#pair=[A-Za-z0-9_-]+$/);
    if (!m) return island(tr("Not a pairing link"), "Octopus", "bad");
    location.hash = m[0];
    location.reload();
  });
  const p = readPairing();
  if (!p) {
    $("unpaired").hidden = false;
    island(tr("Not paired"), "Octopus", "");
    return;
  }
  $("paired").hidden = false;
  languages();
  if (p.live) start(p, { lineDiff, showLines });
  const api = await client(p);
  let current = null;
  let views = [];
  let index = null;
  let indexOf = null;

  function renderFiles() {
    const ul = $("files");
    ul.replaceChildren();
    if (!index) {
      $("files-note").textContent = indexOf
        ? tr("The files of this version were not sent to the phone.")
        : "";
      return;
    }
    const q = $("file-filter").value.trim().toLowerCase();
    const hits = index.files.filter((f) => !q || f.path.toLowerCase().includes(q));
    for (const f of hits.slice(0, 100)) {
      const li = document.createElement("li");
      li.className = "file" + (f.text ? "" : " none");
      li.tabIndex = 0;
      const name = document.createElement("span");
      name.className = "grow mono";
      name.textContent = f.path;
      const sz = document.createElement("span");
      sz.className = "muted mono";
      sz.textContent = size(f.size);
      li.append(name, sz);
      const open = () => openFile(f);
      li.addEventListener("click", open);
      li.addEventListener("keydown", (e) => e.key === "Enter" && open());
      ul.append(li);
    }
    const more = hits.length > 100 ? ` · ${tr("first 100 of {0} shown", hits.length)}` : "";
    $("files-note").textContent = tr("{0} files", `${index.files.length}${index.truncated ? "+" : ""}`) + more;
  }

  async function openFile(f) {
    try {
      const text = await readText(api, f);
      showText(f.path, text ?? tr("No copy on the phone: it is not text, or larger than 512 KB."));
    } catch (e) {
      island(tr("Not shown"), String(e.message || e), "bad");
    }
  }

  async function openChange(c) {
    try {
      const [a, b] = await Promise.all([readText(api, c.old), readText(api, c.now)]);
      if ((c.old && a == null) || (c.now && b == null)) {
        showText(c.path, tr("No copy on the phone: it is not text, or larger than 512 KB."));
        return;
      }
      const ops = lineDiff(a ?? "", b ?? "");
      if (ops) showLines(c.path, ops);
      else showText(c.path, tr("Too many changed lines to compare on a phone."));
    } catch (e) {
      island(tr("Not shown"), String(e.message || e), "bad");
    }
  }

  async function showChanges(version) {
    const ul = $("changes");
    ul.replaceChildren();
    $("changes-head").hidden = true;
    if (!version) return;
    const after = await api.get(`b/${version}`);
    if (!after) return;
    const before = after.parents.length ? await api.get(`b/${after.parents[0]}`) : null;
    if (after.parents.length && !before) return;
    const list = changes(before, after);
    $("changes-head").hidden = false;
    $("changes-head").textContent = list.length ? `${tr("Changes")} (${list.length})` : tr("No changes");
    for (const c of list.slice(0, 200)) {
      const li = document.createElement("li");
      li.className = "file";
      li.tabIndex = 0;
      const op = document.createElement("span");
      op.className = `op ${c.op}`;
      op.textContent = c.op;
      const name = document.createElement("span");
      name.className = "grow mono";
      name.textContent = c.path;
      li.append(op, name);
      li.addEventListener("click", () => openChange(c));
      li.addEventListener("keydown", (e) => e.key === "Enter" && openChange(c));
      ul.append(li);
    }
  }
  $("file-filter").addEventListener("input", renderFiles);

  async function openJob(v) {
    current = v;
    $("job-title").textContent = v.job.objective;
    const dl = document.createElement("dl");
    const rows = [[tr("State"), describe(v)], [tr("Checks"), v.job.checks.join(", ") || tr("none")], [tr("From"), v.job.created_by]];
    if (v.result) rows.push([tr("Summary"), v.result.summary], [tr("Version"), v.result.version?.slice(0, 12) || tr("none")]);
    for (const [k, val] of rows) {
      const dt = document.createElement("dt");
      dt.textContent = k;
      const dd = document.createElement("dd");
      dd.textContent = val;
      dl.append(dt, dd);
    }
    $("job-body").replaceChildren(dl);
    showChanges(v.result && v.result.version).catch((e) => island(tr("Not shown"), String(e.message || e), "bad"));
    const msgs = (await Promise.all(v.msgKeys.map((k) => api.get(k)))).filter(Boolean);
    msgs.sort((a, b) => Date.parse(a.at) - Date.parse(b.at));
    $("messages").replaceChildren(
      ...msgs.map((m) => {
        const li = document.createElement("li");
        li.textContent = `${m.from}: ${m.text}`;
        return li;
      }),
    );
    if (!$("job-dialog").open) $("job-dialog").showModal();
  }

  async function refresh() {
    try {
      const [head, list] = await Promise.all([api.get("head"), loadJobs(api)]);
      views = list;
      renderHead(head);
      const hv = head && head.version;
      if (hv !== indexOf) {
        index = hv ? await api.get(`b/${hv}`) : null;
        indexOf = hv || null;
        renderFiles();
      }
      renderJobs(views, openJob);
      const running = views.filter((v) => jobState(v) === "running").length;
      island(running ? tr("Working") : tr("Up to date"), running ? tr("{0} running", running) : tr("Tasks: {0}", views.length), running ? "live" : "ok");
    } catch (e) {
      island(tr("Offline"), String(e.message || e), "bad");
    }
  }

  // A job keeps the id it was first sent with, so a retry after a dropped
  // connection cannot queue it twice.
  let pendingJob = null;
  $("new-job").addEventListener("submit", async (e) => {
    e.preventDefault();
    const objective = $("objective").value.trim();
    if (!objective) return;
    const checks = $("checks").value.split(/[;\n]/).map((c) => c.trim()).filter(Boolean);
    if (!pendingJob || pendingJob.objective !== objective) {
      pendingJob = { id: id16(), objective, checks, model: null, created_by: p.device || "phone", created_at: new Date().toISOString() };
    }
    const btn = e.submitter;
    btn.disabled = true;
    try {
      await api.create(`j/${pendingJob.id}/job`, pendingJob);
      pendingJob = null;
      $("objective").value = "";
      $("checks").value = "";
      await refresh();
    } catch (err) {
      island(tr("Not sent"), String(err.message || err), "bad");
    } finally {
      btn.disabled = false;
    }
  });

  let pendingMsg = null;
  $("send-message").addEventListener("submit", async (e) => {
    e.preventDefault();
    if (!current) return;
    const text = $("message").value.trim();
    if (!text) return;
    if (!pendingMsg || pendingMsg.text !== text) pendingMsg = { id: id16(), from: p.device || "phone", text, at: new Date().toISOString() };
    try {
      await api.create(`j/${current.job.id}/m/${pendingMsg.id}`, pendingMsg);
      current.msgKeys.push(`j/${current.job.id}/m/${pendingMsg.id}`);
      pendingMsg = null;
      $("message").value = "";
      await openJob(current);
    } catch (err) {
      island(tr("Not sent"), String(err.message || err), "bad");
    }
  });

  $("forget").addEventListener("click", async () => {
    if (!confirm(tr("Unpair this phone? It forgets the project key; pair again from the computer."))) return;
    if (possible() && p.device) await turnOff(api, p.device).catch(() => {});
    try { localStorage.removeItem(STORE); } catch {}
    location.reload();
  });

  notifications(api, p.device).catch((e) => ($("push-note").textContent = String(e.message || e)));
  await refresh();
  setInterval(refresh, 5000);
}

main();
