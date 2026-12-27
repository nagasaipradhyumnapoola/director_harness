import type { AgentNow, PullState } from "./api";
import type { Tone } from "./format";

export const COLUMNS: { state: AgentNow["state"]; label: string; tone: Tone }[] = [
  { state: "needs_you", label: "Needs you", tone: "warning" },
  { state: "working", label: "Working", tone: "creating" },
  { state: "done", label: "Done", tone: "success" },
  { state: "idle", label: "Idle", tone: "idle" },
];

export type Narrow = { text: string; project: string; host: string; name: string; pull: string };
export const NARROW: Narrow = { text: "", project: "", host: "", name: "", pull: "" };

export const PULLS: { state: PullState["state"] | "none"; label: string; tone: string }[] = [
  { state: "open", label: /* as state */ "Open", tone: "text-success" },
  { state: "draft", label: "Draft", tone: "text-text-3" },
  { state: "merged", label: "Merged", tone: "text-thinking" },
  { state: "closed", label: "Closed", tone: "text-danger" },
  { state: "none", label: "None", tone: "text-text-3" },
];

/** By project, then by workspace. */
export type Pulls = Record<string, Record<string, PullState>>;
/** The pull request of the branch an agent works on. One on another machine
 *  works in a copy of its own. */
export const pullOf = (a: AgentNow, pulls: Pulls): PullState | undefined =>
  a.host ? undefined : pulls[a.project]?.[a.place ?? ""];

/** The agents that fit. `here` as the host is this computer. */
export function narrowed(all: AgentNow[], by: Narrow, pulls: Pulls = {}): AgentNow[] {
  const words = by.text.toLowerCase().split(/\s+/).filter(Boolean);
  return all.filter((a) => {
    if (by.project && a.project !== by.project) return false;
    if (by.host && (a.host ?? "here") !== by.host) return false;
    if (by.name && a.name !== by.name) return false;
    if (by.pull && (pullOf(a, pulls)?.state ?? "none") !== by.pull) return false;
    const said = [a.name, a.detail, a.project_name, a.place, a.host].join(" ").toLowerCase();
    return words.every((w) => said.includes(w));
  });
}

/** What the user put off: when it comes back, if not before with news. */
export type Off = Record<string, { until: number; at: string }>;
const OFF_KEY = "octopus.running.off";
export const idOf = (a: AgentNow) => `${a.kind}:${a.id}`;
export function putOff(text: string | null = localStorage.getItem(OFF_KEY)): Off {
  try {
    const all = JSON.parse(text ?? "{}") as Off;
    return Object.fromEntries(Object.entries(all).filter(([, x]) => typeof x?.until === "number" && typeof x.at === "string"));
  } catch {
    return {};
  }
}
/** Without those whose time is over. */
export const keepOff = (off: Off, now = Date.now()) =>
  localStorage.setItem(OFF_KEY, JSON.stringify(Object.fromEntries(Object.entries(off).filter(([, x]) => x.until > now))));
/** Something new of it, such as a question, brings it back at once. */
export function isOff(a: AgentNow, off: Off, now = Date.now()): boolean {
  const x = off[idOf(a)];
  return !!x && x.until > now && a.at <= x.at;
}
/** Tomorrow at nine, where the user is. */
export function tomorrow(now = new Date()): number {
  return new Date(now.getFullYear(), now.getMonth(), now.getDate() + 1, 9).getTime();
}

/** Who has waited longest for the user, after the one that is in front: so
 *  that the same key goes through all of them. */
export function nextOf(all: AgentNow[], front: string | null, off: Off = {}): AgentNow | null {
  const waits = all.filter((a) => a.state === "needs_you" && !isOff(a, off)).sort((a, b) => a.at.localeCompare(b.at));
  const at = waits.findIndex((a) => tileOf(a) === front);
  return waits[(at + 1) % waits.length] ?? null;
}

/** What is said of one that said nothing of itself. */
export function stateVerb(a: AgentNow): string {
  switch (a.state) {
    case "needs_you":
      return "Waits for your answer";
    case "working":
      return "At work";
    case "done":
      return "Finished its turn";
    case "idle":
      return "Quiet for a while";
  }
}

/** Its tile on its project's grid; a bot's answer is on the Bots page. */
export function tileOf(a: AgentNow): string | null {
  switch (a.kind) {
    case "terminal":
      return `terminal:${a.id}`;
    case "chat":
      return `chat:${a.id}`;
    case "orchestrator":
    case "rsi":
      return a.kind;
    case "task":
      return `run:${a.place ?? a.id}`;
    case "bot":
      return a.state === "working" ? `run:${a.place ?? a.id}` : null;
  }
}
