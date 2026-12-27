import { useSyncExternalStore } from "react";
import { inApp, tell } from "./app";

/** Windows beside the main one (row O-J06): each has a project, or some of
 *  its tiles. A tile is in one window at a time, so its terminal has one
 *  size. What is where is kept in storage, which all windows share. */
export type Own = { project: string; whole: boolean; tiles: string[] };
export type Windows = Record<string, Own>;
type Placed = { key: string; place?: string };

export const MAIN = "main";
const KEY = "octopus.windows";
const ASK = "octopus.windows.ask";
const NAME = /^work-[1-9]$/;

/** Which window this is. */
export function nameOf(search: string): string {
  const name = new URLSearchParams(search).get("window");
  return name && NAME.test(name) ? name : MAIN;
}
export const here = typeof location === "undefined" ? MAIN : nameOf(location.search);
/** What a window keeps for itself, by a key all of them would have. */
export const ownKey = (key: string, window = here) => (window === MAIN ? key : `${key}@${window}`);

export function readWindows(text: string | null): Windows {
  const out: Windows = {};
  try {
    const v = JSON.parse(text ?? "{}") as Record<string, Partial<Own> | null>;
    for (const [name, w] of Object.entries(v ?? {})) {
      if (!NAME.test(name) || typeof w?.project !== "string") continue;
      const tiles = Array.isArray(w.tiles) ? w.tiles.filter((k) => typeof k === "string") : [];
      if (w.whole === true || tiles.length) out[name] = { project: w.project, whole: w.whole === true, tiles };
    }
  } catch {
    // Everything is in the main window then.
  }
  return out;
}

/** What a tile is known by: another agent in its workspace stays with it. */
const keysOf = (t: Placed) => (t.place ? [t.key, `work:${t.place}`] : [t.key]);

/** The window a tile of `project` is in. */
export function windowOf(all: Windows, project: string, t: Placed): string {
  const its = Object.entries(all).filter(([, w]) => w.project === project);
  const keys = keysOf(t);
  const at = its.find(([, w]) => w.tiles.some((k) => keys.includes(k))) ?? its.find(([, w]) => w.whole);
  return at?.[0] ?? MAIN;
}

/** The window that has the whole project. */
export const wholeOf = (all: Windows, project: string): string | null =>
  Object.entries(all).find(([, w]) => w.whole && w.project === project)?.[0] ?? null;

/** Puts a tile into a window; one that has nothing left is gone. */
export function moved(all: Windows, project: string, t: Placed, to: string): Windows {
  const keys = keysOf(t);
  const out: Windows = {};
  for (const [name, w] of Object.entries(all)) {
    const tiles = w.project === project ? w.tiles.filter((k) => !keys.includes(k)) : w.tiles;
    const now = name === to ? [...tiles, ...keys] : tiles;
    if (w.whole || now.length) out[name] = { ...w, tiles: now };
  }
  if (to !== MAIN && !out[to]) out[to] = { project, whole: false, tiles: keys };
  return out;
}

export function without(all: Windows, name: string): Windows {
  return Object.fromEntries(Object.entries(all).filter(([n]) => n !== name));
}

/** A name for one more window; nothing when there are enough. */
export function freeName(all: Windows): string | null {
  for (let n = 1; n <= 9; n++) if (!all[`work-${n}`]) return `work-${n}`;
  return null;
}

let last: { text: string | null; all: Windows } = { text: null, all: {} };
export function windowsNow(): Windows {
  const text = localStorage.getItem(KEY);
  if (text !== last.text) last = { text, all: readWindows(text) };
  return last.all;
}
const heard = new Set<() => void>();
export function setWindows(f: (all: Windows) => Windows) {
  const all = f(windowsNow());
  localStorage.setItem(KEY, JSON.stringify(all));
  for (const h of heard) h();
}
export function useWindows(): Windows {
  return useSyncExternalStore((f) => {
    const other = (e: StorageEvent) => e.key === KEY && f();
    heard.add(f);
    window.addEventListener("storage", other);
    return () => {
      heard.delete(f);
      window.removeEventListener("storage", other);
    };
  }, windowsNow);
}

/** What one window wants of another. */
export type Ask = {
  /** A project by its name, which is all the island knows. */
  named?: string;
  project?: string; tile?: string; file?: string; settings?: string | null };

/** Brings a window to the front, to show something. */
export function askWindow(to: string, ask: Ask) {
  localStorage.setItem(ASK, JSON.stringify({ to, ask, at: Date.now() }));
  if (inApp) void tell(to === MAIN ? "show_main" : "show_window", { name: to }).catch(() => {});
  else (to === MAIN ? (window.opener as Window | null) : pages.get(to))?.focus();
}
export function onAsked(f: (ask: Ask) => void): () => void {
  const hear = (e: StorageEvent) => {
    if (e.key !== ASK || !e.newValue) return;
    const v = JSON.parse(e.newValue) as { to: string; ask: Ask };
    if (v.to === here) f(v.ask);
  };
  window.addEventListener("storage", hear);
  return () => window.removeEventListener("storage", hear);
}

/** Windows that a page in a browser opened, during development. */
const pages = new Map<string, Window>();

export async function openWindow(name: string, title: string) {
  if (inApp) return tell("open_window", { name, title });
  const w = window.open(`${location.pathname}?window=${name}`, name, "popup,width=960,height=680");
  if (!w) throw new Error("The browser did not open a window");
  pages.set(name, w);
}

/** Closes the window this is. */
export function closeHere() {
  if (inApp) void tell("close_window");
  else window.close();
}

/** What a window is called: by what is in it, and by its project. */
export const titleFor = (tiles: readonly string[], project: string) => [...tiles.slice(0, 3), project].join(", ");

/** Names the window this is, now and whenever something is moved. */
export function nameHere(title: string) {
  document.title = title;
  if (inApp) void tell("name_window", { title }).catch(() => {});
}

/** For the main window: opens those that were there the last time, and what
 *  a window had comes back when it is closed. */
export function keepWindows(titleOf: (w: Own) => string, onGone: (name: string, w: Own) => void, onFail: (e: Error) => void): () => void {
  const gone = (name: string) => {
    const w = windowsNow()[name];
    if (w) onGone(name, w);
    setWindows((all) => without(all, name));
  };
  if (!inApp) {
    // A page may not open windows by itself; those that are open close.
    for (const name of Object.keys(windowsNow())) if (!pages.has(name)) gone(name);
    const timer = setInterval(() => {
      for (const [name, w] of pages) {
        if (!w.closed) continue;
        pages.delete(name);
        gone(name);
      }
    }, 500);
    return () => clearInterval(timer);
  }
  let off: (() => void) | undefined;
  let over = false;
  void import("@tauri-apps/api/event")
    .then((e) => e.listen<string>("window-gone", (m) => gone(m.payload)))
    .then((f) => {
      if (over) return f();
      off = f;
      for (const [name, w] of Object.entries(windowsNow()))
        void openWindow(name, titleOf(w)).catch((e: Error) => {
          gone(name);
          onFail(e);
        });
    });
  return () => {
    over = true;
    off?.();
  };
}

const UNSAVED = "octopus.unsaved";
/** Says which files are not saved in this window, for when the app ends. */
export function shareUnsaved(names: readonly string[]) {
  if (here !== MAIN) localStorage.setItem(ownKey(UNSAVED), JSON.stringify(names));
}
/** Those of the other windows. */
export function unsavedElsewhere(): string[] {
  return Object.keys(windowsNow()).flatMap((name) => {
    const v = JSON.parse(localStorage.getItem(ownKey(UNSAVED, name)) ?? "[]") as unknown;
    return Array.isArray(v) ? v.filter((x) => typeof x === "string") : [];
  });
}
