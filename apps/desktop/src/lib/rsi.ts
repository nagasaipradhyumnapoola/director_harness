import type { RsiVerdict } from "@/lib/api";

/** Colour only where it means something: kept, waiting for a decision,
 *  or not kept. */
export function candidateTone(status: string): string {
  switch (status) {
    case "preserved":
    case "recommended":
    case "promoted":
      return "bg-success";
    case "escalated":
      return "bg-warning";
    case "running":
      return "bg-thinking";
    default:
      return "bg-text-3";
  }
}

/** A verdict in a few words. */
export function verdictLine(v: RsiVerdict): string {
  switch (v.verdict) {
    case "preserve":
      return `+${round(v.gain)}`;
    case "escalate":
      return `+${round(v.gain)}, but ${v.reason}`;
    case "reject":
      return v.reason;
  }
}

function round(n: number): string {
  return String(Math.round(n * 1000) / 1000);
}
