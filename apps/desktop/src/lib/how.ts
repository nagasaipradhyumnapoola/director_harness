import type { AgentHow, Launcher } from "@/lib/api";

/** What an agent may do without asking, in the order it is offered. */
export function modes(can: Launcher["can"], watched: boolean): [NonNullable<AgentHow["permissions"]>, string][] {
  return [
    // Nobody is there to be asked when Director watches over it.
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
