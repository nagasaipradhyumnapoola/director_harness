// What helps while a message to an agent is written, and while its answers
// are read (ADR-102).
import type { Entry } from "./chat";

/** What the user said in a chat, the newest first, each once in a row. */
export function saidBefore(entries: readonly Entry[]): string[] {
  const all: string[] = [];
  for (const e of entries) if (e.kind === "user" && e.text.trim() && e.text !== all.at(-1)) all.push(e.text);
  return all.reverse();
}

export type Recalled = { at: number; text: string };
/** The message before (1) or after (-1) the one that is shown again; `null`
 *  when the key is an ordinary one, since something else is typed. */
export function recall(said: readonly string[], at: number | null, typed: string, step: 1 | -1): Recalled | null {
  const shown = at === null ? "" : said[at];
  if (typed !== shown) return null;
  const next = (at ?? -1) + step;
  if (at === null && step < 0) return null;
  if (next < 0) return { at: -1, text: "" };
  // The oldest stays where it is.
  const to = Math.min(next, said.length - 1);
  return to < 0 ? null : { at: to, text: said[to]! };
}

export const STASH_KEY = "octopus.chat.stash";
const STASHED = 100;
/** Messages put aside, the newest first. */
export function stashed(text: string | null = localStorage.getItem(STASH_KEY)): string[] {
  try {
    const all: unknown = JSON.parse(text ?? "[]");
    return Array.isArray(all) ? all.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}
const keep = (all: string[]) => localStorage.setItem(STASH_KEY, JSON.stringify(all.slice(0, STASHED)));
export const putAside = (text: string) => keep([text, ...stashed().filter((x) => x !== text)]);
export const takeBack = (text: string) => keep(stashed().filter((x) => x !== text));

/** A passage as Markdown quotes it, to answer below it. */
export const quoted = (text: string) =>
  `${text
    .trim()
    .split(/\r?\n/)
    .map((l) => `> ${l}`.trimEnd())
    .join("\n")}\n\n`;

/** More than this is a file beside the message, not a part of it. */
export const LONG_PASTE = 32 * 1024;

export type Steps = "all" | "failed" | "none" | "answers";
/** The entries that are shown. Whatever asks or went wrong always is. */
export function shownOf(entries: Entry[], how: Steps, busy: boolean): Entry[] {
  if (how === "all") return entries;
  const quiet = entries.filter((e) => {
    if (e.kind === "tool") return how === "failed" && e.status !== "completed";
    return e.kind !== "thought" || how === "failed";
  });
  if (how !== "answers") return quiet;
  // Of each turn that ended, only the last thing it said.
  let last = busy;
  return quiet
    .reduceRight<Entry[]>((out, e) => {
      if (e.kind === "user") last = false;
      if (e.kind === "agent") {
        if (last) return out;
        last = true;
      }
      out.push(e);
      return out;
    }, [])
    .reverse();
}

/** The words of an answer as they are read aloud: no code, no marks. */
export function speakable(md: string): string {
  return md
    .replace(/^(```|~~~)[\s\S]*?(^\1|$(?![\s\S]))/gm, " ")
    .replace(/!\[[^\]]*\]\([^)]*\)/g, " ")
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    .replace(/https?:\/\/\S+/g, " ")
    .replace(/^\s*\|?[\s:|-]+\|?\s*$/gm, " ")
    .replace(/^\s*(#{1,6}|>|[-*+]|\d+\.)\s+/gm, "")
    .replace(/[*_`~|]+/g, " ")
    .replace(/[ \t]+/g, " ")
    .replace(/ ?\n\s*/g, "\n")
    .trim();
}

/** Which entries hold the words, whatever their capitals. */
export function holding(entries: readonly Entry[], words: string): number[] {
  const q = words.trim().toLowerCase();
  if (!q) return [];
  const has = (...t: (string | null)[]) => t.some((x) => x?.toLowerCase().includes(q));
  return entries
    .filter((e) => {
      if (e.kind === "tool") return has(e.title, e.command);
      if (e.kind === "asked") return has(e.title, e.answer);
      return e.kind === "view" ? has(e.title) : has(e.text);
    })
    .map((e) => e.n);
}

/** What `#` stands for, as the agent and the user both can read it. */
export const named = (i: { key: string; title: string; url: string }) =>
  `[${`${i.key} ${i.title}`.replace(/[[\]\n]/g, " ").trim()}](${i.url}) `;

/** The name of a file Octopus keeps for a chat, without what it was given
 *  in front to be the only one. */
export const plainName = (path: string) => (path.split(/[/\\]/).at(-1) ?? path).replace(/^[0-9a-f]{8}-/, "");
/** Whether a file is one that was given to a chat, not one of its folder. */
export const isGiven = (path: string) => /^([a-z]:)?[/\\]/i.test(path);
