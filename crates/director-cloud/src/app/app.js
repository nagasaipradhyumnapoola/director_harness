// Director mobile web client: continue a project from a phone (spec §77).
// Talks only to the relay that served it; seals and opens every value on
// the phone. Everything shown is set with textContent, never as HTML.

import { sealer } from "./seal.js";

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
    async create(rest, value) {
      const key = base + rest;
      const body = await s.seal(key, enc.encode(JSON.stringify(value)));
      const r = await fetch(`/v1/o/${key}`, { method: "PUT", headers: { ...auth, "if-none-match": "*" }, body });
      if (r.status === 412) return "exists";
      if (!r.ok) throw new Error(`relay: ${r.status}`);
      return "created";
    },
    async list(rest) {
      const r = await fetch(`/v1/list?prefix=${encodeURIComponent(base + rest)}`, { headers: auth, cache: "no-store" });
      if (!r.ok) throw new Error(`relay: ${r.status}`);
      return (await r.json()).keys.map((k) => k.slice(base.length));
    },
  };
  return api;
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

async function main() {
  const p = readPairing();
  if (!p) {
    $("unpaired").hidden = false;
    island("Not paired", "Director", "");
    return;
  }
  $("paired").hidden = false;
  const api = await client(p);
  let current = null;
  let views = [];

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

  $("forget").addEventListener("click", () => {
    if (!confirm("Unpair this phone? It forgets the project key; pair again from the computer.")) return;
    try { localStorage.removeItem(STORE); } catch {}
    location.reload();
  });

  await refresh();
  setInterval(refresh, 5000);
}

main();
