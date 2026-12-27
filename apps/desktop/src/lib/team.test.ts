import { describe, expect, it } from "vitest";
import type { BoardMessage, WorkItem } from "@/lib/api";
import { askedNow, byGoal, canDo, goalOpen, talkOf } from "@/lib/team";

const item = (id: string, status: WorkItem["status"], created_at: string) => ({ id, status, created_at }) as WorkItem;
const says = (id: number, from: string, to: string, kind: string) => ({ id, from, to, kind, body: "" }) as BoardMessage;

describe("the work of a goal", () => {
  it("leaves out what ended before the goal was given", () => {
    const items = [
      item("t1", "integrated", "2026-01-01T10:00:00Z"),
      item("t2", "pending", "2026-01-01T10:00:00Z"),
      item("t3", "integrated", "2026-01-02T10:00:00Z"),
    ];
    const { now, earlier } = byGoal(items, "2026-01-02T09:00:00+00:00");
    expect(now.map((i) => i.id)).toEqual(["t2", "t3"]);
    expect(earlier.map((i) => i.id)).toEqual(["t1"]);
    expect(byGoal(items, null).earlier).toEqual([]);
  });
});

describe("the conversation", () => {
  const all = [
    says(1, "user", "orchestrator", "direction"),
    says(2, "t1-w1", "orchestrator", "question"),
    says(3, "orchestrator", "user", "escalation"),
    says(4, "orchestrator", "user", "said"),
  ];
  it("is what the user and the Orchestrator said", () => {
    expect(talkOf(all).map((m) => m.id)).toEqual([1, 3, 4]);
  });
  it("waits for an answer until there is one", () => {
    expect(askedNow(all)?.id).toBe(3);
    expect(askedNow([...all, says(5, "user", "orchestrator", "direction")])).toBeNull();
    expect(askedNow([])).toBeNull();
  });
  it("goes on until the goal is finished", () => {
    expect(goalOpen({ goal: "a", finished: null })).toBe(true);
    expect(goalOpen({ goal: "a", finished: "done" })).toBe(false);
    expect(goalOpen({ goal: null, finished: null })).toBe(false);
  });
});

it("offers what fits the state of the work", () => {
  expect(canDo("awaiting_approval")).toEqual({ approve: true, back: true, cancel: true });
  expect(canDo("failed")).toEqual({ approve: false, back: true, cancel: false });
  expect(canDo("integrated")).toEqual({ approve: false, back: false, cancel: false });
});
