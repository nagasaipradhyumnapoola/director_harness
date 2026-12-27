import { describe, expect, it } from "vitest";
import type { RsiGoal } from "@/lib/api";
import { atIt, candidateTone, candidateWord, goalLook, isKept, isOver, lasting, measured, verdictLine } from "@/lib/rsi";

describe("rsi", () => {
  it("colours only what needs it", () => {
    expect(candidateTone("preserved")).toBe("bg-success");
    expect(candidateTone("recommended")).toBe("bg-success");
    expect(candidateTone("escalated")).toBe("bg-warning");
    expect(candidateTone("rejected")).toBe("bg-text-3");
  });
  it("says how a candidate stands and what it measured", () => {
    expect(candidateWord("preserved")).toBe("Better, ready to apply");
    expect(candidateWord("gone_away")).toBe("gone away");
    expect([isKept("escalated"), isKept("promoted")]).toEqual([true, false]);
    expect(measured({ metric: "a", values: [1, 2], ok: [true, true], tail: "" })).toBe("1.5");
    expect(measured(undefined)).toBe("–");
  });
  it("says a verdict in a few words", () => {
    expect(verdictLine({ verdict: "preserve", gain: 2.34567, notes: [] })).toBe("+2.346");
    expect(verdictLine({ verdict: "escalate", gain: 1, reason: "size got worse" })).toBe("+1, but size got worse");
    expect(verdictLine({ verdict: "reject", reason: "tests does not hold" })).toBe("tests does not hold");
  });
});

describe("a goal it keeps at", () => {
  const goal = (state: RsiGoal["state"]): RsiGoal => ({
    id: "g", objective: "Faster", state, why: null, rest_until: null, worked: 0, left: 0, rounds: 0, best: null, said: [],
  });

  it("is at work while it rests, and asks for the user only when it does", () => {
    expect(["working", "resting", "paused", "asks", "finished", "incomplete"].map((s) => atIt(goal(s as RsiGoal["state"])))).toEqual(
      [true, true, false, false, false, false],
    );
    expect(goalLook(goal("asks"))).toEqual({ tone: "warning", verb: "Needs you" });
    expect(isOver(goal("asks"))).toBe(false);
    expect(isOver(goal("incomplete"))).toBe(true);
  });

  it("says how long in hours and minutes", () => {
    expect([0, 59, 60, 3599, 36_540, 86_400].map(lasting)).toEqual(["0m", "0m", "1m", "59m", "10h 9m", "24h 0m"]);
  });
});
