// What the Cloud view decides from the API's answers, kept apart from the
// components so it can be tested.

import type { CloudJob, CloudView, Cost, CostPart, LivePhones, MachineRow, ModelPrice, Price, SyncWhen } from "./api";
import type { Tone } from "./format";
import { stateLook } from "./format";
import { locale } from "./language";

type Connected = Extract<CloudView, { connected: true }>;

/** Where this copy stands next to the cloud's, and what to do about it. */
export function relationLook(v: Connected): { tone: Tone; label: string; hint: string } {
  if (!v.status) return { tone: "danger", label: "Storage not reachable", hint: v.error ?? "It did not answer." };
  const n = v.status.unsaved_changes;
  const local = n ? `${n} file${n === 1 ? "" : "s"} changed here since the last version.` : "";
  switch (v.status.relation) {
    case "cloud empty":
      return { tone: "warning", label: "Nothing in the cloud yet", hint: "Push to Cloud sends the first version." };
    case "in sync":
      return n
        ? { tone: "warning", label: "Changes not in the cloud", hint: local }
        : { tone: "success", label: "In sync", hint: "This copy and the cloud hold the same version." };
    case "ahead":
      return { tone: "warning", label: "Newer than the cloud", hint: `Push to Cloud sends your versions. ${local}`.trim() };
    case "behind":
      return { tone: "thinking", label: "The cloud is newer", hint: `Catch Up brings its work here. ${local}`.trim() };
    case "diverged":
      return {
        tone: "warning",
        label: "Both sides changed",
        hint: "Catch Up merges them. Lines that clash are marked for you, never overwritten.",
      };
  }
}

/** How a phone's way to this computer stands. */
export function phoneLook(device: string, now: LivePhones["now"]): { tone: Tone; label: string } {
  if (now?.phones.includes(device)) return { tone: "success", label: "Connected now" };
  if (now?.state === "ready") return { tone: "idle", label: "Can connect" };
  if (now?.problem) return { tone: "danger", label: "Relay not reached" };
  return { tone: "thinking", label: "Connecting to the relay" };
}

/** When a project is uploaded, as the menu's value. */
export function syncValue(c: Connected["config"]): string {
  if (c.sync === "verified" || c.sync === "done" || c.sync === "changes") return c.sync;
  return c.every_minutes ? String(c.every_minutes) : "";
}

/** The choice behind a menu value, and what it means once it is made. */
export function syncChoice(value: string): { when: SyncWhen; said: string } {
  if (value === "verified")
    return { when: "verified", said: "Work is uploaded when it verifies. Edits made since stay here until you push." };
  if (value === "done")
    return { when: "done", said: "Work is uploaded when an agent finishes, verified or not. A stopped run is not." };
  if (value === "changes")
    return {
      when: "changes",
      said: "Uploaded once 10 files differ from the cloud and none changed for 2 minutes, while Director runs.",
    };
  const m = Number(value);
  return m
    ? { when: m, said: `Pushed every ${m} minutes while Director runs.` }
    : { when: null, said: "Nothing is uploaded until you push." };
}

/** Work that exists only on this device. Storage that cannot be asked
 *  counts: it is not known to be there. */
export function unsynced(v: CloudView): boolean {
  if (!v.connected) return false;
  if (!v.status) return true;
  return v.status.unsaved_changes > 0 || ["cloud empty", "ahead", "diverged"].includes(v.status.relation);
}

export type StepId = "storage" | "push" | "runtime" | "job";
export type Step = { id: StepId; title: string; detail: string; done: boolean };

/** The setup, worked out from what exists rather than from what was
 *  clicked, so it can be left and picked up again anywhere. */
export function setupSteps(v: CloudView): Step[] {
  const s = v.connected ? v.status : null;
  const runtimes = v.connected ? v.deployments.length + (s?.runtimes.length ?? 0) : 0;
  return [
    {
      id: "storage",
      title: "Connect storage you own",
      detail: "A shared folder, S3-compatible storage such as Cloudflare R2, or your own relay.",
      done: v.connected,
    },
    {
      id: "push",
      title: "Push this project",
      detail: "Files are encrypted on this device before they leave it.",
      done: !!s?.cloud_version,
    },
    {
      id: "runtime",
      title: "Choose where it runs",
      detail: "Another computer, a server, WSL, or a machine in your own cloud account.",
      done: runtimes > 0,
    },
    {
      id: "job",
      title: "Send it a first task",
      detail: "Then switch this computer off, and Catch Up later.",
      done: (s?.jobs ?? 0) > 0,
    },
  ];
}

export function jobLook(j: CloudJob, now: number): { tone: Tone; label: string } {
  if (j.result) {
    const l = stateLook(j.result.state);
    return { tone: l.tone, label: l.verb };
  }
  if (j.lease && Date.parse(j.lease.expires_at) > now) return { tone: "creating", label: `Working on ${j.lease.holder}` };
  return { tone: "idle", label: "Waiting for a machine" };
}

const SYMBOL: Record<string, string> = { EUR: "€", USD: "$" };

export function money(amount: number, currency: string): string {
  const s = SYMBOL[currency];
  return s ? `${s}${amount.toFixed(2)}` : `${amount.toFixed(2)} ${currency}`;
}

/** Where a cost is heading, in words. */
export const heading = (c: Cost, currency: string, atLeast = false) =>
  c.by_end === null ? "too early to tell for the whole month"
    : atLeast
      ? `at least ${money(c.by_end, currency)} by the end of the month`
      : `about ${money(c.by_end, currency)} by the end of the month`;

const CALLS: Record<CostPart["what"], (n: number) => string> = {
  runs: (n) => (n === 1 ? "1 run" : `${n} runs`),
  advisor: (n) => (n === 1 ? "1 Advisor call" : `${n} Advisor calls`),
  orchestrator: (n) => (n === 1 ? "1 Orchestrator call" : `${n} Orchestrator calls`),
  workers: (n) => (n === 1 ? "1 worker call" : `${n} worker calls`),
  skills: (n) => (n === 1 ? "1 skill assistant call" : `${n} skill assistant calls`),
  rsi: (n) => (n === 1 ? "1 RSI call" : `${n} RSI calls`),
};

/** What the money went to: "3 runs, 12 Advisor calls". */
export const spentOn = (parts: CostPart[]) =>
  parts.map((p) => CALLS[p.what](p.count)).join(", ");

/** An amount of which some may be unknown, which is not nothing. */
export const known = (p: { so_far: number; count: number; without_cost: number }) =>
  p.without_cost === p.count ? "not known" : p.without_cost ? `at least ${money(p.so_far, "USD")}` : money(p.so_far, "USD");

/** A price as typed: the two a provider always lists, and the cached one.
 *  `null` while it is not a price yet. */
export function typedPrice(input: string, output: string, cached: string): ModelPrice | null {
  const n = (s: string) => (s.trim() ? Number(s) : NaN);
  const ok = (v: number) => Number.isFinite(v) && v >= 0;
  const [i, o, c] = [n(input), n(output), n(cached)];
  if (!ok(i) || !ok(o) || (cached.trim() && !ok(c))) return null;
  return { input_per_mtok: i, output_per_mtok: o, cached_input_per_mtok: cached.trim() ? c : null };
}

const HOUR = 3_600_000;
const clock = (t: Date) =>
  t.toLocaleString(locale(), { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });

/** When a machine is deleted, or why it was not, in words. Null when the
 *  user chose no time. */
export function ending(m: MachineRow, now = new Date()): { tone: Tone; text: string } | null {
  if (!m.delete_at) return null;
  const at = new Date(m.delete_at);
  const left = at.getTime() - now.getTime();
  if (m.deleted_at) return { tone: m.note ? "warning" : "idle", text: m.note ?? `Deleted ${clock(new Date(m.deleted_at))}` };
  if (m.note) return { tone: "warning", text: `Kept after its time, and still charged: ${m.note}` };
  if (left <= 0) return { tone: "warning", text: "Its time has come. Director is about to delete it" };
  if (left < HOUR) return { tone: "warning", text: `Will be deleted in ${Math.ceil(left / 60_000)} min` };
  return { tone: "idle", text: `Will be deleted ${clock(at)}` };
}

/** Machines that are there, and those their time ended in the last two
 *  days, so that none is missing without a word. */
export function split(all: MachineRow[], now = new Date()): { live: MachineRow[]; ended: MachineRow[] } {
  return {
    live: all.filter((m) => !m.deleted_at),
    ended: all.filter(
      (m) => m.deleted_at && m.delete_at && now.getTime() - new Date(m.deleted_at).getTime() < 48 * HOUR,
    ),
  };
}

/** A time as a `datetime-local` input wants it. */
export function forInput(t: Date): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `${t.getFullYear()}-${two(t.getMonth() + 1)}-${two(t.getDate())}T${two(t.getHours())}:${two(t.getMinutes())}`;
}

export const monthly = (p: Price) => `${money(p.monthly, p.currency)} a month`;

/** The price to accept: never less than what was shown. */
export const acceptable = (p: Price) => Math.ceil(p.monthly * 100 - 1e-6) / 100;

export function size(bytes: number): string {
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let n = bytes;
  while (n >= 1024 && i < u.length - 1) {
    n /= 1024;
    i += 1;
  }
  return `${i === 0 || n >= 100 ? Math.round(n) : n.toFixed(1)} ${u[i]}`;
}

/** A path as people write it: Windows' long-path prefix is left out. */
export const shownPath = (p: string) => p.replace(/^\\\\\?\\UNC\\/, "\\\\").replace(/^\\\\\?\\/, "");

/** Whether a runtime is the one of host `name`. On a machine that was given
 * an id of its own, the runtime's name ends with eight hex digits of it. */
export const runsOn = (holder: string, name: string) =>
  holder === name || (holder.startsWith(`${name}-`) && /^[0-9a-f]{8}$/.test(holder.slice(name.length + 1)));

/** A host name Director accepts, from what the user typed. */
export const validName = (n: string) => /^[a-z0-9](?:[a-z0-9-]{0,38}[a-z0-9])?$/.test(n);
