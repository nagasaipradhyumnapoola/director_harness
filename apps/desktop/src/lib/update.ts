import { useSyncExternalStore } from "react";
import type { AgentNow } from "./api";
import { askApp, inApp } from "./app";

/** Updates of the desktop app (row O-J07). It looks by itself, and fetches
 *  nothing before the user says so. */
export type Choice = "off" | "releases" | "candidates";
export type Newer = { version: string; notes: string; page: string | null; installs: boolean };
export type Look = { current: string; looks: boolean; newer: Newer | null };
export type Update = {
  look: Look | null;
  busy: "looking" | "installing" | null;
  /** How much of it is here, in percent. */
  percent: number;
  error: string | null;
  /** Whether what was found is being shown. */
  open: boolean;
  /** Whether it begins by itself once the agents are done. */
  waits: boolean;
};

export const CHOICE = "octopus.updates";
const LAST = "octopus.updates.last";
const HOUR = 3_600_000;

export const readChoice = (text: string | null): Choice =>
  text === "off" || text === "candidates" ? text : "releases";
export const choiceNow = () => readChoice(localStorage.getItem(CHOICE));

/** Whether to look again by itself: every six hours, and when the clock was
 *  put back. */
export function due(last: string | null, now: number): boolean {
  const at = Number(last ?? 0);
  return !(at <= now && now - at < 6 * HOUR);
}

let state: Update = { look: null, busy: null, percent: 0, error: null, open: false, waits: false };
const heard = new Set<() => void>();
function set(part: Partial<Update>) {
  state = { ...state, ...part };
  for (const f of heard) f();
}
export function useUpdate(): Update {
  return useSyncExternalStore(
    (f) => {
      heard.add(f);
      return () => void heard.delete(f);
    },
    () => state,
  );
}
export const showUpdate = (open: boolean) => set({ open });
export const waitForAgents = (waits: boolean) => set({ waits });

/** What to do about an update that waits for the agents of this computer:
 *  wait on, ask again, or begin. Nothing the user was not told of is lost:
 *  neither a file that is not saved, nor an agent that cannot go on after. */
export function afterWork(
  now: Pick<AgentNow, "state" | "host">[],
  /** Those that end with it, by id, and those the user knows of. */
  ends: string[],
  told: string[],
  files: number,
): "wait" | "ask" | "go" {
  if (now.some((a) => !a.host && (a.state === "working" || a.state === "needs_you"))) return "wait";
  return files || ends.some((id) => !told.includes(id)) ? "ask" : "go";
}

/** Looks for a newer version. By itself, it keeps to itself why it could
 *  not: that this computer is offline is no news. */
export async function lookForUpdate(bySelf = false): Promise<void> {
  if (!inApp || state.busy) return;
  set({ busy: "looking", error: null });
  try {
    const look = await askApp<Look>("update_check", { rc: choiceNow() === "candidates" });
    localStorage.setItem(LAST, String(Date.now()));
    set({ look, busy: null });
  } catch (e) {
    set({ busy: null, error: bySelf ? null : String((e as Error).message ?? e) });
  }
}

export function choose(c: Choice) {
  localStorage.setItem(CHOICE, c);
  // What was found may not be what is wanted now.
  set({ look: state.look && { ...state.look, newer: null }, waits: false });
  if (c !== "off") void lookForUpdate();
}

/** Installs what was found. The app ends and starts again, so this comes
 *  back only when it went wrong. */
export async function installUpdate(): Promise<void> {
  set({ busy: "installing", percent: 0, error: null, open: true, waits: false });
  try {
    const { listen } = await import("@tauri-apps/api/event");
    const off = await listen<number>("update-progress", (e) => set({ percent: e.payload }));
    try {
      await askApp("update_install");
    } finally {
      off();
    }
  } catch (e) {
    set({ busy: null, error: String((e as Error).message ?? e) });
  }
}

/** For the main window: looks now and then, unless it is off. */
export function keepLooking(): () => void {
  if (!inApp) return () => {};
  const look = () => {
    if (choiceNow() !== "off" && (!state.look || due(localStorage.getItem(LAST), Date.now()))) void lookForUpdate(true);
  };
  // Starting has enough to do.
  const first = setTimeout(look, 10_000);
  const timer = setInterval(look, HOUR);
  return () => {
    clearTimeout(first);
    clearInterval(timer);
  };
}
