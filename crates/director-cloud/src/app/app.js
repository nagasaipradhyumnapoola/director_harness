// Director mobile web client: continue a project from a phone (spec §77).
// Talks only to the relay that served it; seals and opens every value on
// the phone. Everything shown is set with textContent, never as HTML.

import { sealer } from "./seal.js";
import { isOn, possible, turnOff, turnOn } from "./push.js";
import { start } from "./work.js";

const STORE = "director.pairing.v1";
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
          confirm(`Replace this phone's pairing?\n\nNew project: ${String(p.project).slice(0, 12)}\nNew device name: ${String(p.device || "")}\n\nOnly continue if you just opened this link from your own computer.`));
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

function ago(iso) {
  const s = Math.max(0, (Date.now() - Date.parse(iso)) / 1000);
  if (s < 60) return `${Math.round(s)}s ago`;
  if (s < 3600) return `${Math.round(s / 60)}m ago`;
  if (s < 86400) return `${Math.round(s / 3600)}h ago`;
  return `${Math.round(s / 86400)}d ago`;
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
      if (r.status === 401 || r.status === 403) throw new Error("This phone's pairing was revoked.");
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
  if ((await sha256hex(b)) !== f.sha256) throw new Error(`${f.path} does not match its index`);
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
      gap.textContent = `… ${same - 6} lines the same\n`;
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
  // Task states as `director run` reports them (VERIFIED, ...), plus the
  // runtime's own REFUSED, STOPPED and FAILED.
  if (view.result) return String(view.result.state).toUpperCase() === "VERIFIED" ? "done" : "failed";
  if (view.lease && Date.parse(view.lease.expires_at) > Date.now()) return "running";
  return "queued";
}

function describe(view) {
  const st = jobState(view);
  if (st === "running") return `running on ${view.lease.holder}`;
  if (st === "queued") return `queued ${ago(view.job.created_at)}`;
  const cost = view.result.cost_usd != null ? ` · $${view.result.cost_usd.toFixed(2)}` : "";
  const state = String(view.result.state).toLowerCase().replaceAll("_", " ");
  return `${state} on ${view.result.holder} ${ago(view.result.finished_at)}${cost}`;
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
    $("head-version").textContent = "none yet";
    $("head-seq").textContent = "";
    $("head-meta").textContent = "Push to Cloud from the computer to start.";
    return;
  }
  $("head-version").textContent = head.version.slice(0, 12);
  $("head-seq").textContent = `#${head.seq}`;
  $("head-meta").textContent = `from ${head.device} · ${ago(head.at)}`;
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
      ? "They need an https address for the relay."
      : "On an iPhone, add this page to the Home Screen and pair it there.";
    return;
  }
  let on = false;
  const show = () => {
    btn.hidden = false;
    btn.textContent = on ? "Turn off" : "Turn on";
    note.textContent = on ? "This phone hears when an agent is done or needs you." : "Hear when an agent is done or needs you.";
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

async function main() {
  $("pair-form").addEventListener("submit", (e) => {
    e.preventDefault();
    const m = $("pair-link").value.trim().match(/#pair=[A-Za-z0-9_-]+$/);
    if (!m) return island("Not a pairing link", "Director", "bad");
    location.hash = m[0];
    location.reload();
  });
  const p = readPairing();
  if (!p) {
    $("unpaired").hidden = false;
    island("Not paired", "Director", "");
    return;
  }
  $("paired").hidden = false;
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
        ? "The files of this version were not sent to the phone."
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
    const more = hits.length > 100 ? ` · first 100 of ${hits.length} shown` : "";
    $("files-note").textContent = `${index.files.length} files${index.truncated ? "+" : ""}${more}`;
  }

  async function openFile(f) {
    try {
      const text = await readText(api, f);
      showText(f.path, text ?? "No copy on the phone: it is not text, or larger than 512 KB.");
    } catch (e) {
      island("Not shown", String(e.message || e), "bad");
    }
  }

  async function openChange(c) {
    try {
      const [a, b] = await Promise.all([readText(api, c.old), readText(api, c.now)]);
      if ((c.old && a == null) || (c.now && b == null)) {
        showText(c.path, "No copy on the phone: it is not text, or larger than 512 KB.");
        return;
      }
      const ops = lineDiff(a ?? "", b ?? "");
      if (ops) showLines(c.path, ops);
      else showText(c.path, "Too many changed lines to compare on a phone.");
    } catch (e) {
      island("Not shown", String(e.message || e), "bad");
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
    $("changes-head").textContent = list.length ? `Changes (${list.length})` : "No changes";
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
    const rows = [["State", describe(v)], ["Checks", v.job.checks.join(", ") || "none"], ["From", v.job.created_by]];
    if (v.result) rows.push(["Summary", v.result.summary], ["Version", (v.result.version || "none").slice(0, 12)]);
    for (const [k, val] of rows) {
      const dt = document.createElement("dt");
      dt.textContent = k;
      const dd = document.createElement("dd");
      dd.textContent = val;
      dl.append(dt, dd);
    }
    $("job-body").replaceChildren(dl);
    showChanges(v.result && v.result.version).catch((e) => island("Not shown", String(e.message || e), "bad"));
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
      island(running ? "Working" : "Up to date", running ? `${running} running` : `${views.length} tasks`, running ? "live" : "ok");
    } catch (e) {
      island("Offline", String(e.message || e), "bad");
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
      island("Not sent", String(err.message || err), "bad");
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
      island("Not sent", String(err.message || err), "bad");
    }
  });

  $("forget").addEventListener("click", async () => {
    if (!confirm("Unpair this phone? It forgets the project key; pair again from the computer.")) return;
    if (possible() && p.device) await turnOff(api, p.device).catch(() => {});
    try { localStorage.removeItem(STORE); } catch {}
    location.reload();
  });

  notifications(api, p.device).catch((e) => ($("push-note").textContent = String(e.message || e)));
  await refresh();
  setInterval(refresh, 5000);
}

main();
