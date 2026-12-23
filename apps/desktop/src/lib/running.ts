import type { AgentNow } from "./api";
import type { Tone } from "./format";

export const COLUMNS: { state: AgentNow["state"]; label: string; tone: Tone }[] = [
  { state: "needs_you", label: "Needs you", tone: "warning" },
  { state: "working", label: "Working", tone: "creating" },
  { state: "done", label: "Done", tone: "success" },
  { state: "idle", label: "Idle", tone: "idle" },
];

export type Narrow = { text: string; project: string; host: string; name: string };

/** The agents that fit. `here` as the host is this computer. */
export function narrowed(all: AgentNow[], by: Narrow): AgentNow[] {
  const words = by.text.toLowerCase().split(/\s+/).filter(Boolean);
  return all.filter((a) => {
    if (by.project && a.project !== by.project) return false;
    if (by.host && (a.host ?? "here") !== by.host) return false;
    if (by.name && a.name !== by.name) return false;
    const said = [a.name, a.detail, a.project_name, a.place, a.host].join(" ").toLowerCase();
    return words.every((w) => said.includes(w));
  });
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
    case "orchestrator":
    case "rsi":
      return a.kind;
    case "task":
      return `run:${a.place ?? a.id}`;
    case "bot":
      return a.state === "working" ? `run:${a.place ?? a.id}` : null;
  }
}
