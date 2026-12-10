import { describe, expect, it } from "vitest";
import { nextCursor } from "./api";
import { ago, eventLine, islandLines, stateLook, verificationLook } from "./format";

describe("stateLook", () => {
  it("maps waiting states to the warning tone", () => {
    expect(stateLook("AWAITING_APPROVAL")).toEqual({ tone: "warning", verb: "Needs you" });
    expect(stateLook("BLOCKED").tone).toBe("warning");
  });
  it("keeps an unknown state readable", () => {
    expect(stateLook("SOMETHING_NEW")).toEqual({ tone: "idle", verb: "something new" });
  });
});

describe("eventLine", () => {
  const ev = (kind: string, data: Record<string, unknown>) =>
    ({ id: "e", task_id: "t", run_id: "r", seq: 1, at: "", kind, data });
  it("names the tool and its target", () => {
    expect(eventLine(ev("tool_requested", { call: { name: "read_file", args: { path: "src/a.rs" } } }))).toBe(
      "read_file · src/a.rs",
    );
  });
  it("shortens long change lists", () => {
    expect(eventLine(ev("workspace_changed", { paths: ["a", "b", "c", "d", "e"] }))).toBe("Changed a, b, c +2");
  });
  it("shows transitions", () => {
    expect(eventLine(ev("state_changed", { from: "READY", to: "EXECUTING", reason: "" }))).toBe("READY → EXECUTING");
  });
});

describe("island", () => {
  it("prefers the bucket label unless the top item is working", () => {
    expect(
      islandLines({ top: { project: "app", objective: "fix", state: "BLOCKED", bucket: "needs_you" }, working: 2 }),
    ).toEqual({ tone: "warning", line1: "app · fix", line2: "Needs you" });
    expect(
      islandLines({ top: { project: "app", objective: "fix", state: "EXECUTING", bucket: "working" }, working: 1 }).line2,
    ).toBe("Editing");
    expect(islandLines({ top: null, working: 0 }).line2).toBe("Idle");
  });
});

describe("time and cursors", () => {
  it("formats relative time", () => {
    const now = Date.parse("2026-12-10T12:00:00Z");
    expect(ago("2026-12-10T11:57:00Z", now)).toBe("3m ago");
    expect(ago("2026-12-10T09:00:00Z", now)).toBe("3h ago");
    expect(ago("garbage", now)).toBe("");
  });
  it("never moves a cursor backwards", () => {
    expect(nextCursor(10, 4)).toBe(10);
    expect(nextCursor(10, 12)).toBe(12);
  });
});

import { islandShape, readIslandMode } from "./format";

describe("islandShape", () => {
  const snap = (bucket: "needs_you" | "problem" | "done" | "working" | null, working = 0) => ({
    top: bucket ? { bucket, task_id: "t", updated_at: "x" } : null,
    working,
  });
  it("puts what needs the user first in every mode but off", () => {
    expect(islandShape(snap("needs_you"), "always", null, 0)).toBe("needs");
    expect(islandShape(snap("needs_you"), "needs", null, 0)).toBe("needs");
    expect(islandShape(snap("problem"), "needs", null, 0)).toBe("problem");
    expect(islandShape(snap("needs_you"), "off", null, 0)).toBe("hidden");
  });
  it("stays out of the way in needs-only mode", () => {
    expect(islandShape(snap("working", 2), "needs", null, 0)).toBe("hidden");
    expect(islandShape(snap(null), "needs", null, 0)).toBe("hidden");
  });
  it("shows done for a moment, then settles", () => {
    expect(islandShape(snap("done"), "always", 1000, 2000)).toBe("done");
    expect(islandShape(snap("done"), "always", 1000, 9000)).toBe("idle");
    expect(islandShape(snap("done", 1), "always", 1000, 9000)).toBe("working");
  });
  it("reads unknown modes as always", () => {
    expect(readIslandMode(null)).toBe("always");
    expect(readIslandMode("needs")).toBe("needs");
    expect(readIslandMode("bogus")).toBe("always");
  });
});

describe("verificationLook", () => {
  it("never shows an unknown state as verified", () => {
    expect(verificationLook("verified").tone).toBe("success");
    expect(verificationLook("stale").label).toBe("evidence stale");
    expect(verificationLook("something new").tone).toBe("idle");
  });
});
