import { useSyncExternalStore } from "react";
import type { Client } from "./api";
import { DETAILS, LINKS_KEY } from "./browser";
import { SEND_KEY } from "./chat";
import { AWAKE, CHAT_CONTRAST, CHAT_LETTERS, CHAT_SIZE, CHAT_STEPS, CHAT_WIDTH, CLOSING, type Choice, FIRST, GUESS, LINKS_AS } from "./choice";
import { HABITS_KEY, type Habits, unsaved } from "./doc";
import { ISLAND_MODE_KEY } from "./format";
import { KEY as KEYS_KEY, SHORTCUTS } from "./keys";
import { KEY as LANGUAGE_KEY, NAMES } from "./language";
import { LOOK as LOOK_KEY, PLAIN, SIZES } from "./theme";
import { CHOICE as UPDATES_KEY } from "./update";
import { unsavedElsewhere } from "./windows";

/** The choices that are kept in `settings.json` beside Octopus's other
 *  files, to be taken to other computers (ADR-096). They stay in the
 *  browser's storage as well, where every window reads them at once, so a
 *  file with a mistake in it costs nobody a setting. Accounts, keys, folders,
 *  commands and what agents may do are not among them. */

export type Kept = string | number | boolean;
export type Entry = {
  name: string;
  /** Where the browser keeps it. */
  key: string;
  usual: Kept;
  get: () => Kept;
  set: (v: Kept) => void;
  fits: (v: unknown) => boolean;
};

const oneOf = (all: readonly unknown[]) => (v: unknown) => all.includes(v);
const isShort = (v: unknown) => typeof v === "string" && v.length <= 100;
const isYesNo = (v: unknown) => typeof v === "boolean";

function put(key: string, text: string | null) {
  if (text === null) localStorage.removeItem(key);
  else localStorage.setItem(key, text);
  // Whoever hears of other windows' choices hears of this one the same way.
  window.dispatchEvent(new StorageEvent("storage", { key, newValue: text }));
}

/** One that is kept as it is. */
function whole(name: string, key: string, values: readonly string[], usual: string): Entry {
  const fits = oneOf(values);
  return {
    name,
    key,
    usual,
    fits,
    get: () => {
      const v = localStorage.getItem(key);
      return fits(v) ? v! : usual;
    },
    set: (v) => put(key, String(v)),
  };
}
const chosenOf = <T extends string>(name: string, c: Choice<T>) => whole(name, c.key, c.values, c.usual);

function fields(key: string): Record<string, unknown> {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(key) ?? "{}");
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

/** One of several that are kept together. */
function part(name: string, key: string, field: string, usual: Kept, fits: (v: unknown) => boolean): Entry {
  return {
    name,
    key,
    usual,
    fits,
    get: () => {
      const v = fields(key)[field];
      return fits(v) ? (v as Kept) : usual;
    },
    set: (v) => put(key, JSON.stringify({ ...fields(key), [field]: v })),
  };
}
const habit = (name: string, field: keyof Habits, usual: boolean) => part(name, HABITS_KEY, field, usual, isYesNo);

/** In the file, for a language that follows the computer. */
const COMPUTER = "computer";
/** In the file, for keys as they were at first. */
const DEFAULT = "default";

export const ENTRIES: Entry[] = [
  {
    name: "app.language",
    key: LANGUAGE_KEY,
    usual: COMPUTER,
    fits: oneOf([COMPUTER, ...Object.keys(NAMES)]),
    get: () => {
      const v = localStorage.getItem(LANGUAGE_KEY) ?? "";
      return v in NAMES ? v : COMPUTER;
    },
    set: (v) => put(LANGUAGE_KEY, v === COMPUTER ? null : String(v)),
  },
  whole("app.island", ISLAND_MODE_KEY, ["always", "needs", "off"], "always"),
  chosenOf("app.keepAwake", AWAKE),
  chosenOf("app.closing", CLOSING),
  whole("app.updates", UPDATES_KEY, ["off", "releases", "candidates"], "releases"),
  part("terminal.theme", LOOK_KEY, "theme", PLAIN.theme, isShort),
  part("terminal.fontSize", LOOK_KEY, "size", PLAIN.size, oneOf(SIZES)),
  part("terminal.highContrast", LOOK_KEY, "contrast", PLAIN.contrast, isYesNo),
  chosenOf("terminal.shortcutsFirst", FIRST),
  chosenOf("terminal.showTypingAtOnce", GUESS),
  whole("browser.links", LINKS_KEY, ["near", "all", "none"], "near"),
  chosenOf("browser.openLinksAs", LINKS_AS),
  chosenOf("browser.noteDetails", DETAILS),
  whole("chat.sendWith", SEND_KEY, ["enter", "ctrl", "shift"], "enter"),
  chosenOf("chat.textSize", CHAT_SIZE),
  chosenOf("chat.lineWidth", CHAT_WIDTH),
  chosenOf("chat.letters", CHAT_LETTERS),
  chosenOf("chat.contrast", CHAT_CONTRAST),
  chosenOf("chat.steps", CHAT_STEPS),
  habit("editor.autoSave", "auto", false),
  habit("editor.formatOnSave", "format", false),
  habit("editor.wrapLines", "wrap", false),
  habit("editor.markdownAsPage", "page", true),
  habit("editor.vim", "vim", false),
  habit("editor.jsonSchemas", "schemas", true),
  ...SHORTCUTS.map(({ id }): Entry => ({
    name: `keys.${id}`,
    key: KEYS_KEY,
    usual: DEFAULT,
    fits: isShort,
    get: () => {
      const v = fields(KEYS_KEY)[id];
      return typeof v === "string" ? v : DEFAULT;
    },
    set: (v) => {
      const own = fields(KEYS_KEY);
      if (v === DEFAULT) delete own[id];
      else own[id] = v;
      put(KEYS_KEY, JSON.stringify(own));
    },
  })),
];

type Values = Record<string, Kept>;
export type Merged = {
  /** For the file. */
  write: Values;
  /** For this computer. */
  apply: Values;
  /** What both say afterwards. */
  agreed: Values;
  /** Names whose value in the file cannot be used. */
  wrong: string[];
  /** Names that are no settings. */
  unknown: string[];
};

/** Brings together what the file says, what is chosen here, and what both
 *  said the last time. A line that is missing means the usual. Where both
 *  were changed, the file wins. */
export function merge(file: Record<string, unknown> | null, agreed: Values | null, all: Entry[] = ENTRIES): Merged {
  const m: Merged = { write: {}, apply: {}, agreed: {}, wrong: [], unknown: [] };
  // A file that is gone is no wish to lose everything.
  const last = file ? agreed : null;
  const lines = new Map(Object.entries(file ?? {}));
  for (const e of all) {
    const has = lines.has(e.name);
    const line = lines.get(e.name);
    lines.delete(e.name);
    const here = e.get();
    const both = last?.[e.name];
    if (has && !e.fits(line)) {
      m.wrong.push(e.name);
      // One chosen here since is a way to mend it.
      if (both !== undefined && here !== both) m.write[e.name] = here;
      m.agreed[e.name] = here;
      continue;
    }
    const there = has ? (line as Kept) : e.usual;
    const changedThere = both === undefined ? has : there !== both;
    if (!changedThere && here !== there) {
      m.write[e.name] = here;
      m.agreed[e.name] = here;
    } else {
      if (here !== there) m.apply[e.name] = there;
      m.agreed[e.name] = there;
    }
  }
  m.unknown = [...lines.keys()];
  return m;
}

export type FileState = {
  path: string;
  exists: boolean;
  /** Why it cannot be read or written. */
  problem: string | null;
  wrong: string[];
  unknown: string[];
};

const AGREED = "octopus.settings.agreed";
let state: FileState | null = null;
const heard = new Set<() => void>();
function show(next: FileState) {
  if (JSON.stringify(next) === JSON.stringify(state)) return;
  state = next;
  for (const f of heard) f();
}
export const useSettingsFile = (): FileState | null =>
  useSyncExternalStore(
    (f) => {
      heard.add(f);
      return () => void heard.delete(f);
    },
    () => state,
  );

function lastAgreed(): Values | null {
  const v = fields(AGREED);
  return Object.keys(v).length ? (v as Values) : null;
}

let busy = false;
/** Looks at the file and at what is chosen here, and evens them out. */
export async function syncSettings(client: Pick<Client, "preferences" | "setPreferences">): Promise<void> {
  if (busy) return;
  busy = true;
  try {
    const file = await client.preferences();
    const now = { path: file.path, exists: file.exists, problem: file.problem ?? null };
    if (file.problem) return show({ ...now, wrong: [], unknown: [] });
    const last = lastAgreed();
    const m = merge(file.exists ? file.values : null, last);
    // The app starts again in another language, so nothing may be unsaved.
    if ("app.language" in m.apply && [...unsaved(), ...unsavedElsewhere()].length) {
      delete m.apply["app.language"];
      if (last?.["app.language"] === undefined) delete m.agreed["app.language"];
      else m.agreed["app.language"] = last["app.language"];
    }
    if (Object.keys(m.write).length) {
      try {
        now.exists = (await client.setPreferences(m.write)).exists;
      } catch (e) {
        now.problem = (e as Error).message;
        // Still to be written, the next time or once it can be.
        for (const name of Object.keys(m.write)) {
          if (last?.[name] === undefined) delete m.agreed[name];
          else m.agreed[name] = last[name];
        }
      }
    }
    const text = JSON.stringify(m.agreed);
    if (text !== localStorage.getItem(AGREED)) localStorage.setItem(AGREED, text);
    show({ ...now, wrong: m.wrong, unknown: m.unknown });
    for (const e of ENTRIES) if (e.name in m.apply && e.name !== "app.language") e.set(m.apply[e.name]!);
    // Last: with it, this page is loaded again.
    const language = m.apply["app.language"];
    if (language !== undefined) ENTRIES[0]!.set(language);
  } finally {
    busy = false;
  }
}
