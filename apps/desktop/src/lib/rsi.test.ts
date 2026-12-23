import { describe, expect, it } from "vitest";
import { candidateTone, verdictLine } from "@/lib/rsi";

describe("rsi", () => {
  it("colours only what needs it", () => {
    expect(candidateTone("preserved")).toBe("bg-success");
    expect(candidateTone("recommended")).toBe("bg-success");
    expect(candidateTone("escalated")).toBe("bg-warning");
    expect(candidateTone("rejected")).toBe("bg-text-3");
  });
  it("says a verdict in a few words", () => {
    expect(verdictLine({ verdict: "preserve", gain: 2.34567, notes: [] })).toBe("+2.346");
    expect(verdictLine({ verdict: "escalate", gain: 1, reason: "size got worse" })).toBe("+1, but size got worse");
    expect(verdictLine({ verdict: "reject", reason: "tests does not hold" })).toBe("tests does not hold");
  });
});
