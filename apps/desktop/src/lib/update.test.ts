import { expect, it } from "vitest";
import { afterWork, due, readChoice } from "./update";

it("looks for releases unless told otherwise", () => {
  expect(readChoice(null)).toBe("releases");
  expect(readChoice("what")).toBe("releases");
  expect(readChoice("off")).toBe("off");
  expect(readChoice("candidates")).toBe("candidates");
});

it("looks again after six hours", () => {
  const now = 1_800_000_000_000;
  expect(due(null, now)).toBe(true);
  expect(due("nonsense", now)).toBe(true);
  expect(due(String(now - 60_000), now)).toBe(false);
  expect(due(String(now - 7 * 3_600_000), now)).toBe(true);
  // The clock was put back.
  expect(due(String(now + 3_600_000), now)).toBe(true);
});

it("begins once the agents here are done, and loses nothing it did not tell of", () => {
  const at = (state: "working" | "needs_you" | "done" | "idle", host?: string) => ({ state, host });
  expect(afterWork([at("done"), at("working")], [], [], 0)).toBe("wait");
  expect(afterWork([at("needs_you")], [], [], 0)).toBe("wait");
  // What works on another machine does not end with it.
  expect(afterWork([at("working", "box"), at("idle")], [], [], 0)).toBe("go");
  expect(afterWork([], ["a"], ["a"], 0)).toBe("go");
  expect(afterWork([], ["a", "b"], ["a"], 0)).toBe("ask");
  expect(afterWork([], [], [], 1)).toBe("ask");
});
