import { describe, expect, it } from "vitest";
import type { AgentNow } from "./api";
import { NARROW as ANY, type Pulls, idOf, isOff, narrowed, nextOf, pullOf, putOff, tileOf, tomorrow } from "./running";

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

it("shows a chat on its project's grid", () => {
  expect(tileOf(agent("7", { kind: "chat" }))).toBe("chat:7");
});

it("goes from one that waits for the user to the next, the longest first", () => {
  const waits = (id: string, at: string) => agent(id, { kind: "chat", state: "needs_you", at });
  const all = [agent("1"), waits("2", "2026-12-23T12:00:00Z"), waits("3", "2026-12-23T11:00:00Z")];
  expect(nextOf(all, null)?.id).toBe("3");
  expect(nextOf(all, "chat:3")?.id).toBe("2");
  expect(nextOf(all, "chat:2")?.id).toBe("3");
  expect(nextOf([agent("1")], null)).toBeNull();
});

it("leaves out what was put off until its time comes or something is new", () => {
  const a = agent("1", { kind: "chat", state: "needs_you" });
  const off = { [idOf(a)]: { until: 2000, at: a.at } };
  expect(isOff(a, off, 1000)).toBe(true);
  expect(isOff(a, off, 2000)).toBe(false);
  expect(isOff({ ...a, at: "2026-12-23T10:00:01Z" }, off, 1000)).toBe(false);
  const later = { [idOf(a)]: { until: Date.now() + 60_000, at: a.at } };
  expect(nextOf([a], null, later)).toBeNull();
  expect(putOff(JSON.stringify(later))).toEqual(later);
  expect(putOff('{"chat:1":3}')).toEqual({});
  expect(putOff("no")).toEqual({});
  expect(tomorrow(new Date(2026, 11, 31, 23))).toBe(new Date(2027, 0, 1, 9).getTime());
});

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

  it("is narrowed by the pull request of its branch", () => {
    const pull = (state: "open" | "merged") => ({ number: 1, title: "t", url: "u", state });
    const pulls: Pulls = { p: { "": pull("merged") }, q: { "codex-1": pull("open") } };
    const by = (state: string) => narrowed(all, { ...ANY, pull: state }, pulls).map((a) => a.id);
    expect(by("open")).toEqual(["3"]);
    expect(by("merged")).toEqual(["1"]);
    // On another machine it works in a copy.
    expect(by("none")).toEqual(["2"]);
    expect(pullOf(agent("4", { project: "none" }), pulls)).toBeUndefined();
  });

  it("leads to its tile", () => {
    expect(tileOf(agent("1"))).toBe("terminal:1");
    expect(tileOf(agent("4", { kind: "task", place: "task-1" }))).toBe("run:task-1");
    expect(tileOf(agent("5", { kind: "rsi" }))).toBe("rsi");
    expect(tileOf(agent("6", { kind: "bot", state: "done" }))).toBeNull();
  });
});
