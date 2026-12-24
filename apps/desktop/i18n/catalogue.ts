// What a language has to have.
import { readFileSync } from "node:fs";
import { join } from "node:path";

/** Texts that are the same in every language: names, code, examples. */
export const same = new Set(JSON.parse(readFileSync(join(import.meta.dirname, "same.json"), "utf8")) as string[]);

type Texts = Map<string, { sure: boolean; at: string[] }>;

/** Texts without a translation, and where they are. */
export const missing = (said: Record<string, string>, texts: Texts) =>
  [...texts].filter(([k, e]) => e.sure && !(k in said) && !same.has(k)).map(([k, e]) => `${e.at[0]} ${k}`);

const PART = /\{\d+\}/g;
/** What is wrong with what is put into a translation. An English plural
 *  "s" ("file{1}") may be left out or used again. */
export function fillsOf(key: string, value: string): string | null {
  const asked = new Set(key.match(PART) ?? []);
  const plural = new Set([...key.matchAll(/\p{L}(\{\d+\})/gu)].map((m) => m[1]!));
  const has = new Set(value.match(PART) ?? []);
  for (const p of has) if (!asked.has(p)) return `${p} is not in the source`;
  for (const p of asked) if (!has.has(p) && !plural.has(p)) return `${p} is left out`;
  if (key.split("\n").length !== value.split("\n").length) return "other line breaks";
  return value.trim() === value && value ? null : "spaces around it, or nothing";
}
