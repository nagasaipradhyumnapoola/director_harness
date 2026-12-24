import { describe, expect, it } from "vitest";
import type { AgentUse } from "./api";
import { byDay, byModel, fillOf, isOver, lowOn, short, untilThen, windowName } from "./usage";

const NOW = Date.parse("2026-12-24T12:00:00Z");
const at = (minutes: number) => NOW / 1000 + minutes * 60;
const use = (day: string, model: string, input: number, cost: number | null = null): AgentUse => ({
  agent: "claude",
  day,
  model,
  tokens: { input, output: 10, cached: 1000, kept: 0 },
  price_of: `anthropic/${model}`,
  price: null,
  cost_usd: cost,
});

describe("limits", () => {
  it("are named and counted down", () => {
    expect([300, 10080, 1440, 45].map(windowName)).toEqual(["5 hours", "Week", "Day", "45 minutes"]);
    expect([5, 65, 1500, 2880].map((m) => untilThen(at(m), NOW))).toEqual(["5 min", "1 h 5 min", "1 d 1 h", "2 d"]);
  });
  it("warn before more work is given, and not for a window that is over", () => {
    const limits = (used: number, resets: number, account?: string) => [
      { agent: "claude", account, at: "", windows: [{ minutes: 300, used_percent: used, resets_at: at(resets) }] },
    ];
    expect(lowOn(limits(92, 30), "claude", undefined, NOW)).toBe(
      "Claude Code has 8% left of its limit (5 hours). It starts anew in 30 min.",
    );
    expect(lowOn(limits(100, 30), "claude", undefined, NOW)).toContain("nothing left");
    expect(lowOn(limits(92, -1), "claude", undefined, NOW)).toBeNull();
    expect(lowOn(limits(50, 30), "claude", undefined, NOW)).toBeNull();
    // Another account has limits of its own.
    expect(lowOn(limits(92, 30, "work"), "claude", undefined, NOW)).toBeNull();
    expect(isOver({ minutes: 300, used_percent: 1 }, NOW)).toBe(false);
    expect([10, 80, 95, 100].map((p) => fillOf(p).word)).toEqual(["", "Getting low", "Nearly used up", "Used up"]);
  });
});

describe("use", () => {
  it("has every day, and adds up by model", () => {
    const used = [use("2026-12-22", "opus", 5), use("2026-12-24", "opus", 7, 0.5), use("2026-12-24", "haiku", 90)];
    expect(byDay(used, "2026-12-22", "2026-12-24T12:00:00Z").map((d) => d.tokens)).toEqual([15, 0, 117]);
    const sums = byModel(used);
    expect(sums.map((s) => [s.model, s.tokens.input, s.cost_usd])).toEqual([
      ["haiku", 90, null],
      ["opus", 12, 0.5],
    ]);
    expect(used[0]?.tokens.input).toBe(5);
  });
  it("is short to read", () => {
    expect([560, 34_400, 1_240_000, 12_400_000, 2_100_000_000].map(short)).toEqual(["560", "34 K", "1.2 M", "12 M", "2.1 B"]);
  });
});
