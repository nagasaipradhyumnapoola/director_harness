import { useSyncExternalStore } from "react";
import { FIRST } from "./choice";

/** The app's shortcuts. In a terminal most keys are the program's, so there
 *  only those that programs do not use. The user can choose others. */
export type Action = "palette" | "files" | "new" | "chat" | "reopen" | "big" | "inbox" | "next" | "float" | "settings" | "dictate";
export type AppKey = { do: Action } | { do: "tile"; n: number };

type Shortcut = { id: Action; name: string; keys: string[] };

/** With the keys each has at first, the first of them as it is shown.
 *  "Ctrl" is also the command key of a Mac. */
export const SHORTCUTS: Shortcut[] = [
  { id: "palette", name: "Search everything", keys: ["Ctrl K", "Ctrl Shift P"] },
  { id: "files", name: "Open a file", keys: ["Ctrl P"] },
  { id: "new", name: "New agent", keys: ["Ctrl Shift N"] },
  { id: "chat", name: "New chat", keys: ["Ctrl Shift O"] },
  { id: "reopen", name: "Open again what was closed", keys: ["Ctrl Shift T"] },
  { id: "big", name: "Fill the window with a tile", keys: ["Ctrl Shift M"] },
  { id: "float", name: "Floating terminal", keys: ["Ctrl `"] },
  { id: "inbox", name: "Inbox", keys: ["Ctrl Shift I"] },
  { id: "next", name: "Go to who needs you", keys: ["Ctrl Shift E"] },
  { id: "dictate", name: "Dictate", keys: ["Ctrl Shift D"] },
  { id: "settings", name: "Settings", keys: ["Ctrl ,"] },
];

/** What text fields and terminals use them for. */
const TAKEN = ["A", "C", "F", "S", "V", "X", "Y", "Z"].map((k) => `Ctrl ${k}`).concat(
  ["C", "F", "V", "Z"].map((k) => `Ctrl Shift ${k}`),
);

type Pressed = Pick<KeyboardEvent, "type" | "key" | "code" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey">;

/** The keys that are pressed, as they are written; null when a modifier or
 *  a key that only types is all there is. */
export function chord(e: Pressed): string | null {
  const mod = e.ctrlKey || e.metaKey;
  let key: string | null = null;
  // By its place: many layouts have another character there, and with Alt a
  // Mac has another one on every key.
  if (e.code === "Backquote") key = "`";
  else if (/^Digit\d$/.test(e.code)) key = e.code.slice(5);
  else if (e.altKey && /^Key[A-Z]$/.test(e.code)) key = e.code.slice(3);
  else if (/^F\d{1,2}$/.test(e.key)) key = e.key;
  else if (e.key.length === 1 && e.key !== " ") key = e.key.toUpperCase();
  if (!key || (!mod && !e.altKey && !/^F\d/.test(key))) return null;
  // With the command key it changes windows on a Mac.
  if (key === "`" && e.metaKey) return null;
  return [mod && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", key].filter(Boolean).join(" ");
}

export const KEY = "octopus.keys";
type Own = Partial<Record<Action, string>>;
const heard = new Set<() => void>();
let own: Own | null = null;

/** What the user chose; an empty text is no key at all. */
export function readOwn(text: string | null): Own {
  let v: Record<string, unknown> | null = null;
  try {
    v = JSON.parse(text ?? "{}") as Record<string, unknown> | null;
  } catch {
    // As if nothing was chosen.
  }
  const chosen: Own = {};
  for (const { id } of SHORTCUTS) {
    const keys = v?.[id];
    if (typeof keys === "string") chosen[id] = keys;
  }
  return chosen;
}

const now = (): Own => (own ??= readOwn(typeof localStorage === "undefined" ? null : localStorage.getItem(KEY)));

export function keysOf(id: Action, chosen: Own = now()): string[] {
  const mine = chosen[id];
  if (mine !== undefined) return mine ? [mine] : [];
  return SHORTCUTS.find((s) => s.id === id)?.keys ?? [];
}

/** As it is shown beside what it does. */
export const shortcut = (id: Action): string | undefined => keysOf(id)[0];

/** Why `keys` cannot be the shortcut of `id`; null when they can. */
export function refused(id: Action, keys: string, chosen: Own = now()): string | null {
  if (TAKEN.includes(keys)) return `${keys} is needed for text.`;
  if (/^Alt [1-9]$/.test(keys)) return `${keys} goes to a tile.`;
  const other = SHORTCUTS.find((s) => s.id !== id && keysOf(s.id, chosen).includes(keys));
  return other ? `${keys} is taken: ${other.name}.` : null;
}

/** Chooses the keys; `null` gives back those it had at first. */
export function setKeys(id: Action, keys: string | null) {
  const next = { ...now() };
  if (keys === null) delete next[id];
  else next[id] = keys;
  own = next;
  localStorage.setItem(KEY, JSON.stringify(next));
  for (const f of heard) f();
}

// Chosen in another window.
if (typeof window !== "undefined")
  window.addEventListener("storage", (e) => {
    if (e.key !== KEY) return;
    own = null;
    for (const f of heard) f();
  });

export function useKeys(): Own {
  return useSyncExternalStore((f) => {
    heard.add(f);
    return () => void heard.delete(f);
  }, now);
}

export function appKey(e: Pressed, inTerminal: boolean, chosen: Own = now(), first = FIRST.now()): AppKey | null {
  if (e.type !== "keydown") return null;
  const keys = chord(e);
  if (!keys) return null;
  // A terminal cannot send these with Shift or the command key, so they are
  // the app's whoever comes first.
  if (inTerminal && first === "terminal" && !e.metaKey && !/^Ctrl (Alt )?Shift /.test(keys)) return null;
  const tile = /^Alt ([1-9])$/.exec(keys);
  if (tile) return { do: "tile", n: Number(tile[1]) };
  // These edit the line in a shell; the command key does not.
  if (inTerminal && !e.metaKey && /^Ctrl [A-Z]$/.test(keys)) return null;
  const s = SHORTCUTS.find((x) => keysOf(x.id, chosen).includes(keys));
  return s ? { do: s.id } : null;
}
