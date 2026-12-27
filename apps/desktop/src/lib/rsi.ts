import type { RsiMeasurement, RsiVerdict } from "@/lib/api";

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

/** Whether the user can apply it. */
export function isKept(status: string): boolean {
  return ["preserved", "recommended", "escalated"].includes(status);
}

/** How a candidate stands, in plain words. */
export function candidateWord(status: string): string {
  switch (status) {
    case "running":
      return "Being tried";
    case "preserved":
    case "recommended":
      return "Better, ready to apply";
    case "escalated":
      return "Better, but look at it first";
    case "promoted":
      return "Applied";
    case "rejected":
      return "Not better";
    case "failed":
      return "It did not work";
    default:
      return status.replaceAll("_", " ");
  }
}

/** What was measured, over all repeats. */
export function measured(m: RsiMeasurement | undefined): string {
  if (!m?.values.length) return "–";
  return round(m.values.reduce((a, x) => a + x, 0) / m.values.length);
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
