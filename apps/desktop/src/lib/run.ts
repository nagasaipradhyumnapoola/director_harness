import type { DirectorEvent } from "./api";

export type RunLine = {
  key: string;
  /** What the model said, what it did, how the task moves on, or what
   *  went wrong. */
  kind: "said" | "did" | "state" | "bad";
  text: string;
};

const str = (v: unknown) => (typeof v === "string" ? v : "");
const obj = (v: unknown) => (v && typeof v === "object" ? (v as Record<string, unknown>) : {});

const VERBS: Record<string, string> = {
  read_file: "Read",
  edit_file: "Edited",
  write_file: "Wrote",
  run_command: "Ran",
  search: "Searched for",
  list_files: "Listed",
};
const STATES: Record<string, string> = {
  PLANNING: "Planning",
  EXECUTING: "Working on it",
  VERIFYING: "Checking the work",
  DIAGNOSING: "Looking for the cause",
  REPAIRING: "Repairing",
  BLOCKED: "Stopped: it needs you",
  AWAITING_APPROVAL: "Waiting for your approval",
};

/** One line an agent program printed: words, or JSON in the way of Claude
 *  Code or Codex, of which only what it says and does is of interest. */
function agentLine(line: string): [RunLine["kind"], string][] {
  if (!line.startsWith("{")) return [["said", line]];
  let v: Record<string, unknown>;
  try {
    v = obj(JSON.parse(line));
  } catch {
    // Cut, as a line with a whole file in it is.
    const name = /"type":"tool_use".*?"name":"([^"]+)"/.exec(line)?.[1];
    const path = /"(?:file_path|path)":"((?:[^"\\]|\\.)*)"/.exec(line)?.[1]?.replaceAll("\\\\", "\\");
    return name ? [["did", `${name}${path ? ` ${path}` : ""}`]] : [];
  }
  if (v.type === "assistant") {
    const all = obj(v.message).content;
    return (Array.isArray(all) ? all.map(obj) : []).flatMap((c): [RunLine["kind"], string][] => {
      if (c.type === "text") return [["said", str(c.text).trim()]];
      if (c.type !== "tool_use") return [];
      const a = obj(c.input);
      const what = str(a.file_path) || str(a.path) || str(a.command) || str(a.pattern) || str(a.query) || str(a.description);
      return [["did", `${str(c.name)}${what ? ` ${what}` : ""}`]];
    });
  }
  if (v.type === "item.completed") {
    const i = obj(v.item);
    if (i.type === "agent_message") return [["said", str(i.text).trim()]];
    if (i.type === "command_execution") return [["did", `Ran ${str(i.command)}`]];
    if (i.type === "file_change" && Array.isArray(i.changes))
      return [["did", `Changed ${i.changes.map((c) => str(obj(c).path)).join(", ")}`]];
  }
  return [];
}

/** A run as somebody follows it: what is only bookkeeping is left out. */
export function runLines(events: DirectorEvent[]): RunLine[] {
  const out: RunLine[] = [];
  const add = (e: DirectorEvent, kind: RunLine["kind"], text: string) => {
    if (text.trim()) out.push({ key: e.id || `${e.run_id}:${e.seq}`, kind, text });
  };
  for (const e of events) {
    const d = e.data ?? {};
    switch (e.kind) {
      case "model_response":
        add(e, "said", str(d.text).trim());
        break;
      case "agent_output":
        agentLine(str(d.line)).forEach(([kind, text], n) => {
          if (text) out.push({ key: `${e.id || `${e.run_id}:${e.seq}`}:${n}`, kind, text });
        });
        break;
      case "tool_requested": {
        const call = obj(d.call);
        const args = obj(call.args);
        const name = str(call.name);
        const what = str(args.path) || str(args.command) || str(args.pattern) || str(args.query);
        add(e, "did", `${VERBS[name] ?? name.replaceAll("_", " ")}${what ? ` ${what}` : ""}`);
        break;
      }
      case "tool_completed": {
        const o = obj(d.observation);
        if (str(o.status) === "error") add(e, "bad", str(o.summary).replace(/^error: /, ""));
        break;
      }
      case "state_changed":
        add(e, "state", STATES[str(d.to)] ?? "");
        break;
      case "failure_diagnosed":
        add(e, "state", "Found out why it failed");
        break;
      default:
    }
  }
  return out;
}

const ENDS: Record<string, string> = {
  VERIFIED: "Done, and the checks prove it",
  PARTIALLY_VERIFIED: "Done, partly proven by checks",
  COMPLETED_WITH_LIMITATIONS: "Done, without a check that proves it",
  FAILED: "It did not work out",
  CANCELLED: "Stopped",
  BLOCKED: "It needs you",
};

/** Why a program of Director's own ended, from what it said last. */
export function faultOf(said: string[]): string | null {
  const l = said.filter((x) => x.startsWith("error: ")).at(-1);
  return l ? l.slice("error: ".length).trim() || null : null;
}

export function endLine(state: string): string {
  return ENDS[state.toUpperCase()] ?? state.toLowerCase().replaceAll("_", " ");
}
