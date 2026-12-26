import type { ITheme } from "@xterm/xterm";

/** How terminals look, for all of them on this computer (row O-C05). */
export type Look = { theme: string; size: number; contrast: boolean };
export type Named = { name: string; colors: ITheme };

export const DIRECTOR: Named = {
  name: "Director",
  colors: {
    background: "#111113",
    foreground: "#f4f4f5",
    cursor: "#f4f4f5",
    cursorAccent: "#111113",
    selectionBackground: "#3b82f659",
    black: "#1f1f23",
    red: "#f87171",
    green: "#34d399",
    yellow: "#fbbf24",
    blue: "#60a5fa",
    magenta: "#f472b6",
    cyan: "#22d3ee",
    white: "#d4d4d8",
    brightBlack: "#71717a",
    brightRed: "#fca5a5",
    brightGreen: "#6ee7b7",
    brightYellow: "#fde68a",
    brightBlue: "#93c5fd",
    brightMagenta: "#f9a8d4",
    brightCyan: "#67e8f9",
    brightWhite: "#fafafa",
  },
};

export const SIZES = [10, 11, 12, 13, 14, 16, 18, 20] as const;
export const PLAIN: Look = { theme: DIRECTOR.name, size: 12, contrast: false };
/** The least contrast of text, when the user wants one: WCAG AA. */
export const CONTRAST = 4.5;

const HUES = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"] as const;
const bright = (h: string) => `bright${h[0]!.toUpperCase()}${h.slice(1)}` as keyof ITheme;
/** The 16 colours in the order terminals number them. */
const NUMBERED: (keyof ITheme)[] = [...HUES, ...HUES.map(bright)];

/** A colour as `#rrggbb`, however the file writes it. */
function colour(text: string): string | null {
  const t = text.trim().replace(/^["']|["']$/g, "");
  const m = /^(?:#|0x)?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(t);
  if (!m) return null;
  const d = m[1]!.toLowerCase();
  return `#${d.length === 3 ? [...d].map((c) => c + c).join("") : d}`;
}

/** Ghostty: `key = value` lines, and `palette = 4=#0000ff`. */
function ghostty(text: string): ITheme {
  const out: Record<string, string> = {};
  const keys: Record<string, keyof ITheme> = {
    background: "background",
    foreground: "foreground",
    "cursor-color": "cursor",
    "cursor-text": "cursorAccent",
    "selection-background": "selectionBackground",
    "selection-foreground": "selectionForeground",
  };
  for (const line of text.split(/\r?\n/)) {
    const m = /^\s*([a-z-]+)\s*=\s*(.*?)\s*$/.exec(line);
    if (!m) continue;
    const p = m[1] === "palette" ? /^(\d+)\s*=\s*(.+)$/.exec(m[2]!) : null;
    const key = p ? NUMBERED[Number(p[1])] : keys[m[1]!];
    const c = colour(p ? p[2]! : m[2]!);
    if (key && c) out[key] = c;
  }
  return out;
}

/** Warp: a small YAML file. Only what a theme has is read: names, two or
 *  three levels deep, each with a colour. */
function warp(text: string): ITheme {
  const out: Record<string, string> = {};
  let group = "";
  for (const line of text.split(/\r?\n/)) {
    const m = /^\s*([a-z_]+)\s*:\s*(.*?)\s*$/i.exec(line);
    if (!m) continue;
    const key = m[1]!.toLowerCase();
    // A colour starts with `#`, as a comment does: only one after it goes.
    const value = m[2]!.replace(/\s+#(?![0-9a-f]{3,6}\b).*$/i, "");
    if (!value) {
      group = key;
      continue;
    }
    const c = colour(value);
    if (!c) continue;
    if (group === "normal" && (HUES as readonly string[]).includes(key)) out[key] = c;
    else if (group === "bright" && (HUES as readonly string[]).includes(key)) out[bright(key)] = c;
    else if (key === "background" || key === "foreground" || key === "cursor") out[key] = c;
    else if (key === "accent") out.cursor ??= c;
  }
  return out;
}

/** The theme in a file of Ghostty or Warp, or why there is none. */
export function read(file: string, text: string): Named {
  const isWarp = /\.ya?ml$/i.test(file) || /^\s*terminal_colors\s*:/m.test(text);
  const colors = isWarp ? warp(text) : ghostty(text);
  if (!colors.background || !colors.foreground)
    throw new Error("That is not a theme of Ghostty or Warp: it has no background and foreground.");
  const name = /^name\s*:\s*["']?(.+?)["']?\s*$/m.exec(isWarp ? text : "")?.[1];
  const own = file.replace(/^.*[/\\]/, "").replace(/\.(ya?ml|conf|ghostty|txt)$/i, "");
  return {
    name: (name ?? own).slice(0, 60) || "Imported",
    // What it leaves out would be another theme's: only the cursor is safe.
    colors: { ...DIRECTOR.colors, cursorAccent: colors.background, cursor: colors.foreground, ...colors, ...veil(colors) },
  };
}

/** A selection that hides nothing, whatever the theme says of it. */
function veil(c: ITheme): ITheme {
  const s = c.selectionBackground ?? c.foreground;
  return s && !c.selectionForeground ? { selectionBackground: `${s}59` } : {};
}

export const LOOK = "director.terminal.look";
const THEMES = "director.terminal.themes";
const OTHERS = "director.terminal.themes.plugins";
const heard = new Set<() => void>();

function stored<T>(key: string, or: T): T {
  try {
    return (JSON.parse(localStorage.getItem(key) ?? "null") as T | null) ?? or;
  } catch {
    return or;
  }
}

let look: Look | null = null;
export function current(): Look {
  if (look) return look;
  const s = stored<Partial<Look>>(LOOK, {});
  look = {
    theme: typeof s.theme === "string" ? s.theme : PLAIN.theme,
    size: SIZES.find((n) => n === s.size) ?? PLAIN.size,
    contrast: s.contrast === true,
  };
  return look;
}

const kept = (key: string): Named[] => {
  const all = stored<Named[]>(key, []);
  return Array.isArray(all) ? all.filter((t) => typeof t?.name === "string" && !!t.colors) : [];
};
/** The user's own before those of plugins, where both have a name. */
export function themes(): Named[] {
  const own = [DIRECTOR, ...kept(THEMES)];
  return [...own, ...kept(OTHERS).filter((t) => !own.some((o) => o.name === t.name))];
}
/** Whether the user added it, and so can remove it here. */
export const isOwn = (name: string) => kept(THEMES).some((t) => t.name === name);

/** The themes of the plugins that are on. They are kept, so that a terminal
 *  has its colours before the plugins are known. */
export function fromPlugins(all: Named[]) {
  const text = JSON.stringify(all);
  if (text === (localStorage.getItem(OTHERS) ?? "[]")) return;
  localStorage.setItem(OTHERS, text);
  look = { ...current() };
  for (const f of heard) f();
}

/** The colours chosen, or Director's when that theme is gone. */
export function colours(l: Look): ITheme {
  return (themes().find((t) => t.name === l.theme) ?? DIRECTOR).colors;
}

export function choose(change: Partial<Look>) {
  look = { ...current(), ...change };
  localStorage.setItem(LOOK, JSON.stringify(look));
  for (const f of heard) f();
}

/** Keeps a theme and shows it. One of the same name is replaced. */
export function add(t: Named) {
  if (t.name === DIRECTOR.name) t = { ...t, name: `${t.name} (imported)` };
  const own = kept(THEMES).filter((x) => x.name !== t.name);
  localStorage.setItem(THEMES, JSON.stringify([...own, t]));
  choose({ theme: t.name });
}

export function remove(name: string) {
  localStorage.setItem(THEMES, JSON.stringify(kept(THEMES).filter((x) => x.name !== name)));
  if (current().theme === name) choose({ theme: DIRECTOR.name });
}

if (typeof window !== "undefined")
  window.addEventListener("storage", (e) => {
    if (e.key !== LOOK && e.key !== THEMES && e.key !== OTHERS) return;
    look = null;
    for (const f of heard) f();
  });

export function onLook(f: () => void): () => void {
  heard.add(f);
  return () => heard.delete(f);
}
