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
        add(e, "said", str(d.line));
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
