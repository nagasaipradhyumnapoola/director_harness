import { describe, expect, it } from "vitest";
import type { AgentNow } from "./api";
import { narrowed, tileOf } from "./running";

const agent = (id: string, more: Partial<AgentNow> = {}): AgentNow => ({
  id,
  kind: "terminal",
  project: "p",
  project_name: "Shop",
  name: "Claude Code",
  detail: "",
  state: "working",
  at: "2026-12-23T10:00:00Z",
  ...more,
});
const ANY = { text: "", project: "", host: "", name: "" };

describe("every running agent", () => {
  const all = [
    agent("1"),
    agent("2", { host: "box", detail: "Fix the login" }),
    agent("3", { project: "q", project_name: "Blog", name: "Codex", place: "codex-1" }),
  ];
  const ids = (by: Partial<typeof ANY>) => narrowed(all, { ...ANY, ...by }).map((a) => a.id);

  it("is narrowed by where it is, whose it is, who it is and what is said", () => {
    expect(ids({})).toEqual(["1", "2", "3"]);
    expect(ids({ host: "box" })).toEqual(["2"]);
    expect(ids({ host: "here" })).toEqual(["1", "3"]);
    expect(ids({ project: "q" })).toEqual(["3"]);
    expect(ids({ name: "Codex", project: "p" })).toEqual([]);
    expect(ids({ text: "LOGIN shop" })).toEqual(["2"]);
  });

  it("leads to its tile", () => {
    expect(tileOf(agent("1"))).toBe("terminal:1");
    expect(tileOf(agent("4", { kind: "task", place: "task-1" }))).toBe("run:task-1");
    expect(tileOf(agent("5", { kind: "rsi" }))).toBe("rsi");
    expect(tileOf(agent("6", { kind: "bot", state: "done" }))).toBeNull();
  });
});
