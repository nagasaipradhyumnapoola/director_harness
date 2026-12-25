import type { AccountLimits, AgentUse, LimitWindow } from "./api";
import { units } from "./language";

const NAMES: Record<string, string> = { claude: "Claude Code", codex: "Codex", gemini: "Gemini CLI" };
export const agentName = (id: string) => NAMES[id] ?? id;

/** How long a limit is, in words. */
export function windowName(minutes: number): string {
  if (minutes % 10080 === 0) return minutes === 10080 ? "Week" : `${minutes / 10080} weeks`;
  if (minutes % 1440 === 0) return minutes === 1440 ? "Day" : `${minutes / 1440} days`;
  if (minutes % 60 === 0) return `${minutes / 60} hours`;
  return `${minutes} minutes`;
}

/** The time until then, in its two largest units. */
export function untilThen(seconds: number, now = Date.now()): string {
  const m = Math.max(1, Math.ceil((seconds * 1000 - now) / 60_000));
  const [d, h] = [Math.floor(m / 1440), Math.floor((m % 1440) / 60)];
  const said = d ? [units(d, "day"), h && units(h, "hour")] : [h && units(h, "hour"), (m % 60 || !h) && units(m % 60, "minute")];
  return said.filter(Boolean).join(" ");
}

/** What it was told before the limit began anew says nothing any more. */
export const isOver = (w: LimitWindow, now = Date.now()) => w.resets_at !== undefined && w.resets_at * 1000 <= now;

export type Fill = { tone: "info" | "warning" | "danger"; word: string };
export function fillOf(percent: number): Fill {
  if (percent >= 100) return { tone: "danger", word: "Used up" };
  if (percent >= 90) return { tone: "danger", word: "Nearly used up" };
  if (percent >= 75) return { tone: "warning", word: "Getting low" };
  return { tone: "info", word: "" };
}

/** What to know before giving an agent more work; null when all is well. */
export function lowOn(all: AccountLimits[], agent: string, account: string | undefined, now = Date.now()): string | null {
  const l = all.find((x) => x.agent === agent && x.account === account);
  const w = l?.windows
    .filter((x) => !isOver(x, now) && x.used_percent >= 90)
    .sort((a, b) => b.used_percent - a.used_percent)[0];
  if (!w) return null;
  const left = Math.max(0, Math.round(100 - w.used_percent));
  const when = w.resets_at === undefined ? "" : ` It starts anew in ${untilThen(w.resets_at, now)}.`;
  return `${agentName(agent)} has ${left ? `${left}%` : "nothing"} left of its limit (${windowName(w.minutes).toLowerCase()}).${when}`;
}

/** Tokens read anew and written: what a limit mostly counts. */
export const fresh = (u: AgentUse) => u.tokens.input + u.tokens.kept + u.tokens.output;

/** Every day from `since` to `now`, also those without use. */
export function byDay(used: AgentUse[], since: string, now: string): { day: string; tokens: number }[] {
  const sums = new Map<string, number>();
  for (const u of used) sums.set(u.day, (sums.get(u.day) ?? 0) + fresh(u));
  const out: { day: string; tokens: number }[] = [];
  const end = now.slice(0, 10);
  for (let t = Date.parse(`${since}T00:00:00Z`); out.length < 400; t += 86_400_000) {
    const day = new Date(t).toISOString().slice(0, 10);
    if (day > end) break;
    out.push({ day, tokens: sums.get(day) ?? 0 });
  }
  return out;
}

export type ModelSum = Pick<AgentUse, "agent" | "account" | "model" | "price_of" | "price" | "cost_usd" | "tokens">;

/** One line for each model of each account, the most used first. */
export function byModel(used: AgentUse[]): ModelSum[] {
  const all = new Map<string, ModelSum>();
  for (const u of used) {
    const k = JSON.stringify([u.agent, u.account, u.model]);
    const s = all.get(k);
    if (!s) {
      all.set(k, { ...u, tokens: { ...u.tokens } });
      continue;
    }
    for (const n of ["input", "output", "cached", "kept"] as const) s.tokens[n] += u.tokens[n];
    if (u.cost_usd !== null) s.cost_usd = (s.cost_usd ?? 0) + u.cost_usd;
  }
  const size = (s: ModelSum) => s.tokens.input + s.tokens.kept + s.tokens.output;
  return [...all.values()].sort((a, b) => size(b) - size(a));
}

/** 1.2 M, 34 K, 560. */
export function short(n: number): string {
  if (n >= 999_500_000) return `${(n / 1e9).toFixed(1)} B`;
  if (n >= 999_500) return `${(n / 1e6).toFixed(n < 9_950_000 ? 1 : 0)} M`;
  if (n >= 1000) return `${Math.round(n / 1000)} K`;
  return String(n);
}
