import type { BoardMessage, OrchestratorBoard, WorkItem } from "@/lib/api";

const ENDED = ["integrated", "failed", "conflict", "rejected", "cancelled", "blocked"];

/** Work of the goal there is now, and what ended as a part of others. */
export function byGoal(items: WorkItem[], since: string | null): { now: WorkItem[]; earlier: WorkItem[] } {
  const at = since ? Date.parse(since) : Number.NaN;
  const old = (i: WorkItem) => ENDED.includes(i.status) && Date.parse(i.created_at) < at;
  return { now: items.filter((i) => !old(i)), earlier: items.filter(old) };
}

/** What the user and the Orchestrator said to each other, oldest first.
 *  What it says to its workers is not a part of it. */
export function talkOf(messages: BoardMessage[]): BoardMessage[] {
  return messages.filter((m) => m.to === "user" || m.from === "user");
}

/** The question it waits for the user with: the last one that nobody has
 *  answered since. */
export function askedNow(messages: BoardMessage[]): BoardMessage | null {
  const last = talkOf(messages)
    .filter((m) => m.kind === "escalation" || m.from === "user")
    .at(-1);
  return last?.kind === "escalation" ? last : null;
}

/** Whether its goal is still open, so that what the user says now is a part
 *  of it and not another goal. */
export function goalOpen(b: Pick<OrchestratorBoard, "goal" | "finished">): boolean {
  return !!b.goal && !b.finished;
}

/** What can be done about a piece of work. */
export function canDo(status: WorkItem["status"]): { approve: boolean; back: boolean; cancel: boolean } {
  return {
    approve: status === "awaiting_approval",
    back: ["awaiting_approval", "running", "failed", "conflict", "rejected", "cancelled", "blocked"].includes(status),
    cancel: ["pending", "running", "awaiting_approval"].includes(status),
  };
}
