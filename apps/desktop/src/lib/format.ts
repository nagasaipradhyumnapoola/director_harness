import type { BoardEvent, Bucket, DirectorEvent } from "./api";

/** Agent-state hues from the style brief: glyph and glow only. */
export type Tone = "analyzing" | "thinking" | "creating" | "shipping" | "success" | "warning" | "danger" | "idle";

export const toneColor: Record<Tone, string> = {
  analyzing: "#F5A524",
  thinking: "#8B9CFF",
  creating: "#F472B6",
  shipping: "#FACC15",
  success: "#34D399",
  warning: "#FBBF24",
  danger: "#F87171",
  idle: "#71717A",
};

/** A task state as a tone and a one-word verb. */
export function stateLook(state: string): { tone: Tone; verb: string } {
  switch (state) {
    case "CREATED":
    case "UNDERSTANDING":
      return { tone: "analyzing", verb: "Reading" };
    case "READY":
    case "PLANNING":
    case "DIAGNOSING":
      return { tone: "thinking", verb: "Thinking" };
    case "EXECUTING":
    case "REPAIRING":
      return { tone: "creating", verb: "Editing" };
    case "VERIFYING":
      return { tone: "shipping", verb: "Verifying" };
    case "AWAITING_APPROVAL":
    case "AWAITING_ACCEPTANCE":
    case "BLOCKED":
      return { tone: "warning", verb: "Needs you" };
    case "VERIFIED":
      return { tone: "success", verb: "Done" };
    case "PARTIALLY_VERIFIED":
    case "COMPLETED_WITH_LIMITATIONS":
      return { tone: "warning", verb: "Limited" };
    case "FAILED":
      return { tone: "danger", verb: "Failed" };
    default:
      return { tone: "idle", verb: state.toLowerCase().replace(/_/g, " ") };
  }
}

export function bucketLook(b: Bucket): { tone: Tone; label: string } {
  switch (b) {
    case "needs_you":
      return { tone: "warning", label: "Needs you" };
    case "problem":
      return { tone: "danger", label: "Problem" };
    case "done":
      return { tone: "success", label: "Done" };
    case "working":
      return { tone: "thinking", label: "Working" };
  }
}

const str = (v: unknown) => (typeof v === "string" ? v : "");

/** One muted line for an event in the activity timeline. */
export function eventLine(e: DirectorEvent): string {
  const d = e.data ?? {};
  switch (e.kind) {
    case "task_created":
      return `Task created: ${str((d.goal as Record<string, unknown> | undefined)?.user_objective)}`;
    case "state_changed":
      return `${str(d.from)} → ${str(d.to)}${d.reason ? ` · ${str(d.reason)}` : ""}`;
    case "model_response": {
      const n = Number(d.tool_calls ?? 0);
      return n > 0 ? `Model asked for ${n} tool call${n === 1 ? "" : "s"}` : "Model answered";
    }
    case "tool_requested": {
      const call = (d.call ?? {}) as Record<string, unknown>;
      const args = (call.args ?? {}) as Record<string, unknown>;
      const what = str(args.path) || str(args.command) || str(args.pattern);
      return `${str(call.name)}${what ? ` · ${what}` : ""}`;
    }
    case "tool_completed":
      return `Tool ${str((d.observation as Record<string, unknown> | undefined)?.status).toLowerCase() || "done"}`;
    case "agent_output":
      return `${str(d.agent)}: ${str(d.line)}`;
    case "workspace_changed": {
      const paths = Array.isArray(d.paths) ? (d.paths as string[]) : [];
      return paths.length ? `Changed ${paths.slice(0, 3).join(", ")}${paths.length > 3 ? ` +${paths.length - 3}` : ""}` : "Workspace changed";
    }
    case "evidence_recorded":
      return "Evidence recorded";
    case "failure_diagnosed":
      return "Failure diagnosed";
    case "review_completed":
      return "Review completed";
    case "profile_selected":
      return `Profile ${str(d.profile)}`;
    case "run_finished":
      return `Finished ${str(d.state)}${d.summary ? ` · ${str(d.summary)}` : ""}`;
    default:
      return e.kind.replace(/_/g, " ");
  }
}

/** "3m ago" style relative time, from an RFC 3339 string. */
export function ago(iso: string | null | undefined, now = Date.now()): string {
  if (!iso) return "";
  const t = Date.parse(iso);
  if (Number.isNaN(t)) return "";
  const s = Math.max(0, Math.round((now - t) / 1000));
  if (s < 45) return "just now";
  const m = Math.round(s / 60);
  if (m < 60) return `${m}m ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h}h ago`;
  return `${Math.round(h / 24)}d ago`;
}

/** The island's two lines and tone, given the snapshot. */
export function islandLines(s: {
  top: { project: string; objective: string; state: string; bucket: Bucket } | null;
  working: number;
}): { tone: Tone; line1: string; line2: string } {
  if (!s.top) {
    return { tone: "idle", line1: "", line2: s.working > 0 ? `${s.working} working` : "Idle" };
  }
  const { tone, label } = bucketLook(s.top.bucket);
  const verb = s.top.bucket === "working" ? stateLook(s.top.state).verb : label;
  return { tone: s.top.bucket === "working" ? stateLook(s.top.state).tone : tone, line1: `${s.top.project} · ${s.top.objective}`, line2: verb };
}

/** How the island is set: always on, only when something needs the
 *  user, or off. Shared by both windows through localStorage. */
export type IslandMode = "always" | "needs" | "off";
export const ISLAND_MODE_KEY = "director.island.mode";

export function readIslandMode(v: string | null): IslandMode {
  return v === "needs" || v === "off" ? v : "always";
}

/** What the island shows now. A finished task shows for `doneMs`, then
 *  the island settles back to the idle capsule. */
export function islandShape(
  s: { top: { bucket: Bucket; task_id: string; updated_at: string } | null; working: number } | null,
  mode: IslandMode,
  doneSince: number | null,
  now: number,
  doneMs = 6000,
): "hidden" | "idle" | "working" | "needs" | "problem" | "done" {
  if (mode === "off" || !s) return "hidden";
  const b = s.top?.bucket;
  if (b === "needs_you") return "needs";
  if (b === "problem") return "problem";
  if (mode === "needs") return "hidden";
  if (b === "done") return doneSince !== null && now - doneSince > doneMs ? (s.working ? "working" : "idle") : "done";
  if (b === "working") return "working";
  return "idle";
}

/** A version's verification state (spec §65) as a tone and a label. */
export function verificationLook(state: string): { tone: Tone; label: string } {
  switch (state) {
    case "verified":
      return { tone: "success", label: "verified" };
    case "partially_verified":
      return { tone: "warning", label: "partly verified" };
    case "failed":
      return { tone: "danger", label: "checks failed" };
    case "stale":
      return { tone: "warning", label: "evidence stale" };
    default:
      return { tone: "idle", label: "not verified" };
  }
}

/** How a work item of the Orchestrator's board reads. */
export function workLook(status: string): { tone: Tone; label: string } {
  switch (status) {
    case "running":
      return { tone: "creating", label: "working" };
    case "pending":
      return { tone: "idle", label: "queued" };
    case "awaiting_approval":
      return { tone: "warning", label: "needs your approval" };
    case "approved":
      return { tone: "shipping", label: "integrating" };
    case "integrated":
      return { tone: "success", label: "integrated" };
    case "conflict":
      return { tone: "warning", label: "conflict" };
    case "blocked":
      return { tone: "warning", label: "blocked" };
    case "failed":
    case "rejected":
      return { tone: "danger", label: status };
    case "cancelled":
      return { tone: "idle", label: "cancelled" };
    default:
      return { tone: "idle", label: status.replaceAll("_", " ") };
  }
}

/** How the last goal ended when the Orchestrator did not finish it, and what
 *  it said then. Nothing while a newer goal is there. */
export function endOf(events: BoardEvent[]): { why: string; said: string } | null {
  const e = events.filter((x) => ["goal", "finished", "ended"].includes(x.kind)).at(-1);
  if (e?.kind !== "ended") return null;
  const text = (v: unknown) => (typeof v === "string" ? v.trim() : "");
  const why = text(e.detail.why);
  return { why: why.slice(0, 1).toUpperCase() + why.slice(1), said: text(e.detail.said) };
}

/** Work items as a tree: each delegated item right after its parent, in
 *  board order otherwise, with its depth for indentation. An item whose
 *  parent is missing stays at the top level. */
export function workTree<T extends { id: string; parent: string | null }>(items: T[]): { item: T; depth: number }[] {
  const ids = new Set(items.map((i) => i.id));
  const children = new Map<string, T[]>();
  for (const i of items) {
    if (i.parent && ids.has(i.parent)) {
      const list = children.get(i.parent) ?? [];
      list.push(i);
      children.set(i.parent, list);
    }
  }
  const out: { item: T; depth: number }[] = [];
  const seen = new Set<string>();
  const visit = (i: T, depth: number) => {
    if (seen.has(i.id)) return;
    seen.add(i.id);
    out.push({ item: i, depth });
    for (const c of children.get(i.id) ?? []) visit(c, depth + 1);
  };
  for (const i of items) if (!i.parent || !ids.has(i.parent)) visit(i, 0);
  // A cycle of parents (never written by Director) still shows every item.
  for (const i of items) visit(i, 0);
  return out;
}

/** Where workers run after turning one place on or off; `null` as the name
 *  is this computer. Nothing when no place would be left. */
export function togglePlace(
  now: { machines: string[]; work_here: boolean },
  name: string | null,
): { machines: string[]; work_here: boolean } | null {
  const next =
    name === null
      ? { machines: now.machines, work_here: !now.work_here }
      : {
          machines: now.machines.includes(name) ? now.machines.filter((m) => m !== name) : [...now.machines, name],
          work_here: now.work_here,
        };
  return next.machines.length > 0 || next.work_here ? next : null;
}
