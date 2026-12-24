import { expect, it } from "vitest";
import { due, readChoice } from "./update";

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
