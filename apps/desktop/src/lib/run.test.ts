import { expect, it } from "vitest";
import type { DirectorEvent } from "./api";
import { endLine, faultOf, runLines } from "./run";

const e = (seq: number, kind: string, data: Record<string, unknown>): DirectorEvent => ({
  id: "",
  task_id: "t",
  run_id: "r",
  seq,
  at: "",
  kind,
  data,
});

it("tells what was said and done, and leaves out bookkeeping", () => {
  const lines = runLines([
    e(1, "task_created", {}),
    e(2, "context_compiled", { sections: [] }),
    e(3, "state_changed", { from: "READY", to: "EXECUTING" }),
    e(4, "model_response", { text: "", tool_calls: 1 }),
    e(5, "tool_requested", { call: { name: "edit_file", args: { path: "a.ts" } } }),
    e(6, "tool_completed", { observation: { status: "ok", summary: "fine" } }),
    e(7, "tool_requested", { call: { name: "new_tool", args: {} } }),
    e(8, "tool_completed", { observation: { status: "error", summary: "error: no such file" } }),
    e(9, "model_response", { text: "All done.\n" }),
  ]);
  expect(lines.map((l) => [l.kind, l.text])).toEqual([
    ["state", "Working on it"],
    ["did", "Edited a.ts"],
    ["did", "new tool"],
    ["bad", "no such file"],
    ["said", "All done."],
  ]);
  expect(new Set(lines.map((l) => l.key)).size).toBe(lines.length);
});

it("says how it ended", () => {
  expect(endLine("VERIFIED")).toContain("prove");
  expect(endLine("SOMETHING_NEW")).toBe("something new");
});

it("gives the last error a program told as why it ended", () => {
  expect(faultOf(["measuring", "error: first", "error: the store is busy "])).toBe("the store is busy");
  expect(faultOf(["all fine"])).toBeNull();
});
