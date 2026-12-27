import { describe, expect, it } from "vitest";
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

describe("what an agent program prints", () => {
  const line = (l: unknown) => runLines([e(1, "agent_output", { line: typeof l === "string" ? l : JSON.stringify(l) })]).map((x) => x.text);
  it("is what it says and does, in either way of writing it", () => {
    expect(line("Thinking about it")).toEqual(["Thinking about it"]);
    expect(
      line({
        type: "assistant",
        message: { content: [{ type: "text", text: "First the page." }, { type: "tool_use", name: "Edit", input: { file_path: "a.ts" } }] },
      }),
    ).toEqual(["First the page.", "Edit a.ts"]);
    expect(line({ type: "item.completed", item: { type: "command_execution", command: "npm test" } })).toEqual(["Ran npm test"]);
    expect(line({ type: "item.completed", item: { type: "file_change", changes: [{ path: "b.ts" }] } })).toEqual(["Changed b.ts"]);
  });
  it("leaves out bookkeeping, and reads what was cut", () => {
    expect(line({ type: "system", subtype: "init" })).toEqual([]);
    expect(line('{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"C:\\\\a.ts","content":"xx')).toEqual([
      "Write C:\\a.ts",
    ]);
  });
});
