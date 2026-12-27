import type { Bot, BotItem, Outcome } from "./api";
import type { Tone } from "./format";

/** How the app offers a schedule. Whatever else one says is `other`. */
export type When =
  | { every: "hour" }
  | { every: "day" | "weekday"; at: string }
  | { every: "week"; at: string; day: number }
  | { every: "call" }
  | { every: "mail"; search: string }
  | { every: "event"; minutes: number }
  | { every: "other"; text: string };

export const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

const two = (n: string) => n.padStart(2, "0");

/** The schedule as the server keeps it: a cron line, or its own words. */
export function scheduleOf(w: When): string {
  if (w.every === "hour") return "0 * * * *";
  if (w.every === "call") return "webhook";
  if (w.every === "mail") return w.search.trim() ? `mail: ${w.search.trim()}` : "mail";
  if (w.every === "event") return `event: ${w.minutes}`;
  if (w.every === "other") return w.text.trim();
  const [h = "9", m = "0"] = w.at.split(":");
  const day = w.every === "week" ? String(w.day) : w.every === "day" ? "*" : "1-5";
  return `${Number(m)} ${Number(h)} * * ${day}`;
}

export function whenOf(schedule: string): When {
  const s = schedule.trim();
  if (s === "webhook") return { every: "call" };
  const g = /^(mail|event)\s*(?::\s*(.*))?$/i.exec(s);
  if (g?.[1]?.toLowerCase() === "mail") return { every: "mail", search: g[2] ?? "" };
  if (g && /^\d*$/.test(g[2] ?? "")) return { every: "event", minutes: Number(g[2] || 10) };
  if (s === "0 * * * *") return { every: "hour" };
  const m = /^(\d{1,2}) (\d{1,2}) \* \* (\*|1-5|[0-7])$/.exec(s);
  if (!m) return { every: "other", text: s };
  const at = `${two(m[2] ?? "")}:${two(m[1] ?? "")}`;
  if (m[3] === "*") return { every: "day", at };
  if (m[3] === "1-5") return { every: "weekday", at };
  return { every: "week", at, day: Number(m[3]) % 7 };
}

export function whenText(schedule: string): string {
  const w = whenOf(schedule);
  switch (w.every) {
    case "hour":
      return "Every hour";
    case "day":
      return `Every day at ${w.at}`;
    case "weekday":
      return `Weekdays at ${w.at}`;
    case "week":
      return `${DAYS[w.day]}s at ${w.at}`;
    case "call":
      return "When its webhook is called";
    case "mail":
      return w.search ? `When mail comes: ${w.search}` : "When mail comes";
    case "event":
      return `${w.minutes} min before an event`;
    case "other":
      return w.text;
  }
}

/** The time until `iso`, in the words of a list. */
export function until(iso: string | null | undefined, now = Date.now()): string {
  if (!iso) return "";
  const s = Math.round((Date.parse(iso) - now) / 1000);
  if (Number.isNaN(s)) return "";
  if (s < 60) return "now";
  if (s < 3600) return `in ${Math.round(s / 60)} min`;
  if (s < 86_400) return `in ${Math.round(s / 3600)} h`;
  return `in ${Math.round(s / 86_400)} d`;
}

export function itemLook(s: BotItem["state"]): { tone: Tone; verb: string } {
  switch (s) {
    case "pending":
      return { tone: "idle", verb: "Waiting" };
    case "active":
      return { tone: "creating", verb: "Working" };
    case "needs_you":
      return { tone: "warning", verb: "Needs you" };
    case "completed":
      return { tone: "success", verb: "Done" };
    case "failed":
      return { tone: "danger", verb: "Failed" };
    case "cancelled":
      return { tone: "idle", verb: "Cancelled" };
  }
}

export function outcomeTone(o: Outcome): Tone {
  if (o.what === "failed") return "danger";
  if (o.what === "done") return "success";
  if (o.what === "started" || o.what === "asked") return "creating";
  return "idle";
}

/** The bots as they are listed: those in no folder, then each folder. */
export function byFolder<B extends Pick<Bot, "folder">>(bots: B[]): { folder: string | null; bots: B[] }[] {
  const names = [...new Set(bots.flatMap((b) => (b.folder ? [b.folder] : [])))].sort((a, b) => a.localeCompare(b));
  return [null, ...names].map((folder) => ({ folder, bots: bots.filter((b) => (b.folder ?? null) === folder) }));
}

/** Requests of others, among the chats of a bot. */
export const OTHERS = "others";
/** The chat a request is shown in: the owner's first is "". */
export const chatOf = (i: Pick<BotItem, "from" | "chat">) => (i.from.by === "owner" ? (i.chat ?? "") : OTHERS);

export function fileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${Math.round(bytes / 1024)} KB`;
  return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

/** Who asked, as the page names them. */
export function askedBy(from: BotItem["from"]): string {
  switch (from.by) {
    case "owner":
      return "You";
    case "schedule":
      return `Schedule ${from.who}`;
    case "webhook":
      return `Webhook ${from.who}`;
    case "bot":
      return `@${from.who}`;
    case "person":
      return from.who;
  }
}
