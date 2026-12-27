import type { AgentHow, Launcher } from "@/lib/api";

/** What an agent may do without asking, in the order it is offered. */
export function modes(can: Launcher["can"], watched: boolean): [NonNullable<AgentHow["permissions"]>, string][] {
  return [
    // Nobody is there to be asked when Octopus watches over it.
    ...(watched ? [] : ([["ask", "Asks first"]] as [NonNullable<AgentHow["permissions"]>, string][])),
    ...(can.edits || watched ? ([["edits", "Edits files"]] as [NonNullable<AgentHow["permissions"]>, string][]) : []),
    ...(can.full ? ([["full", "Asks nothing"]] as [NonNullable<AgentHow["permissions"]>, string][]) : []),
  ];
}

/** The mode that is shown as chosen. */
export function modeNow(can: Launcher["can"], how: AgentHow, watched: boolean): NonNullable<AgentHow["permissions"]> {
  const offered = modes(can, watched).map(([m]) => m);
  const asked = how.permissions ?? "ask";
  return offered.includes(asked) ? asked : (offered[0] ?? "ask");
}

/** What starts the id of a place inside WSL. */
export const IN_WSL = "wsl:";

/** The agents that can be started in a Linux of WSL, as they are there: with
 *  the account that is signed in there, and only in a terminal. */
export function agentsThere(all: Launcher[], there: string[]): Launcher[] {
  return all
    .filter((a) => there.includes(a.id))
    .map((a) => ({ ...a, installed: true, chat: null, can: { ...a.can, accounts: [] } }));
}

/** What is new against what is kept for the agent; null when nothing is. */
export function toKeep(can: Launcher["can"], how: AgentHow): AgentHow | null {
  const clean = (h: AgentHow): AgentHow => ({
    ...(h.model ? { model: h.model } : {}),
    ...(h.effort && can.efforts.includes(h.effort) ? { effort: h.effort } : {}),
    ...(h.permissions && h.permissions !== "ask" ? { permissions: h.permissions } : {}),
    ...(h.account ? { account: h.account } : {}),
    ...(h.shared_server && can.shared ? { shared_server: true } : {}),
  });
  const [a, b] = [clean(how), clean(can.now)];
  const same = (["model", "effort", "permissions", "account", "shared_server"] as const).every((k) => a[k] === b[k]);
  return same ? null : a;
}

const EFFORTS = ["minimal", "low", "medium", "high", "xhigh", "max"];

/** Who does the Orchestrator's work, as one line: `provider/model`, or
 *  `agent/codex:model@effort`. */
export function workerLine(who: string, how: AgentHow): string {
  if (!who || who.includes("/")) return who;
  return `agent/${who}${how.model ? `:${how.model}` : ""}${how.effort ? `@${how.effort}` : ""}`;
}

/** What `workerLine` wrote: a model, or an agent's id and how it works. */
export function workerOf(line: string): { who: string; how: AgentHow } {
  if (!line.startsWith("agent/")) return { who: line, how: {} };
  let rest = line.slice("agent/".length);
  const how: AgentHow = {};
  const at = rest.lastIndexOf("@");
  if (at > 0 && EFFORTS.includes(rest.slice(at + 1))) {
    how.effort = rest.slice(at + 1);
    rest = rest.slice(0, at);
  }
  const colon = rest.indexOf(":");
  if (colon > 0) how.model = rest.slice(colon + 1);
  return { who: colon > 0 ? rest.slice(0, colon) : rest, how };
}

/** A worker's name for people. */
export function workerName(line: string, agents: { id: string; name: string }[]): string {
  const { who, how } = workerOf(line);
  if (who.includes("/")) return who.slice(who.lastIndexOf("/") + 1);
  return [agents.find((a) => a.id === who)?.name ?? who, how.model].filter(Boolean).join(" ");
}

/** Where an agent is talked to: a chat in the app, or its own terminal. */
export type Side = "terminal" | "app";

/** Where a new agent is talked to before anything is picked: in a chat, also
 *  when that needs one more program, unless the user went to terminals. One
 *  that cannot chat at all has its terminal. */
export function firstSide(chat: { ready: boolean; install?: string | null } | null | undefined, kept: string | null): Side {
  return kept !== "terminal" && (chat?.ready || chat?.install) ? "app" : "terminal";
}
