import type { McpAgent, McpList, McpRow, McpServer, McpWho } from "./api";

/** What a server is: its address, or the command that starts it. */
export const whatOf = (s: McpServer) => s.url ?? [s.command, ...(s.args ?? [])].filter(Boolean).join(" ");

/** What the user can do to make a server work, if anything. */
export type Step = "sign_in" | "value" | null;

const signsItself = (s: McpServer) => (s.private ?? []).some((p) => p.toLowerCase() === "authorization");

export function stepOf(r: McpRow): Step {
  if (r.state === "needs_value") return "value";
  if (r.state === "needs_sign_in") return "sign_in";
  // It said no to somebody nobody signed in as.
  return r.state === "failed" && r.url && !signsItself(r) && /sign-in/.test(r.why ?? "") ? "sign_in" : null;
}

export function stateOf(r: McpRow): { tone: "success" | "warning" | "danger"; text: string } {
  switch (r.state) {
    case "ready":
      return { tone: "success", text: r.tools === undefined ? "Ready" : r.tools === 1 ? "Ready, 1 tool" : `Ready, ${r.tools} tools` };
    case "needs_sign_in":
      return { tone: "warning", text: r.why ? `Needs sign-in: ${r.why}` : "Needs sign-in" };
    case "needs_value":
      return { tone: "warning", text: `Needs a value for ${(r.missing ?? []).join(", ")}` };
    case "not_found":
      return { tone: "danger", text: r.why ?? "Its command is not on this computer" };
    default:
      return { tone: "danger", text: r.why ?? "It did not work" };
  }
}

export const whoOf = (s: McpServer): McpWho => ({
  not_for: s.not_for ?? [],
  not_in: s.not_in ?? [],
  only_in: s.only_in ?? null,
});

const without = (l: string[], x: string) => l.filter((y) => y !== x);

export const agentGets = (w: McpWho, agent: string) => !w.not_for.includes(agent);
export const setAgent = (w: McpWho, agent: string, on: boolean): McpWho => ({
  ...w,
  not_for: on ? without(w.not_for, agent) : [...without(w.not_for, agent), agent],
});

export const projectGets = (w: McpWho, id: string) => !w.not_in.includes(id) && (w.only_in?.includes(id) ?? true);
export const setProject = (w: McpWho, id: string, on: boolean): McpWho => ({
  ...w,
  not_in: on || w.only_in ? without(w.not_in, id) : [...without(w.not_in, id), id],
  only_in: w.only_in ? (on ? [...without(w.only_in, id), id] : without(w.only_in, id)) : null,
});

/** Whether projects added later get it as well. Those of now stay as they are. */
export const setLater = (w: McpWho, projects: string[], on: boolean): McpWho => {
  const has = projects.filter((p) => projectGets(w, p));
  return on
    ? { ...w, only_in: null, not_in: projects.filter((p) => !has.includes(p)) }
    : { ...w, only_in: has, not_in: [] };
};

/** Who gets a server, in a few words; nothing when everybody does. */
export function whoText(s: McpServer, l: Pick<McpList, "agents" | "projects">): string | null {
  const w = whoOf(s);
  const names = <T extends { id: string; name: string }>(all: T[], on: (id: string) => boolean) =>
    all.filter((x) => on(x.id)).map((x) => x.name);
  const parts: string[] = [];
  if (w.only_in) parts.push(`only in ${names(l.projects, (p) => projectGets(w, p)).join(", ") || "no project"}`);
  else if (w.not_in.length) parts.push(`not in ${names(l.projects, (p) => !projectGets(w, p)).join(", ")}`);
  if (w.not_for.length) parts.push(`not for ${names(l.agents, (a) => !agentGets(w, a)).join(", ") || w.not_for.join(", ")}`);
  return parts.join(", ") || null;
}

/** The agents that get none of the servers as things are. */
export const leftOut = (agents: McpAgent[]) => agents.filter((a) => !a.at_start && !a.own_file);
