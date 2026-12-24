/** The language of the interface (row O-J13). The source is English; while
 *  the app is built, each text that a language has is looked up here
 *  (`i18n/plugin.ts`). What agents, programs and Director itself say comes
 *  as they say it. */
import { createElement, Fragment, type ReactNode } from "react";

/** Each language by its own name. */
export const NAMES: Record<string, string> = { en: "English", es: "Español" };

const KEY = "director.language";
const files = import.meta.glob<Record<string, string>>("../languages/*.json", { import: "default" });
let words: Record<string, string> = {};
let tag = "en";

/** The language of the list that somebody reading these wants. */
export function match(wanted: readonly string[], have: readonly string[] = Object.keys(NAMES)): string {
  for (const w of wanted) {
    const low = w.toLowerCase();
    const found = have.find((h) => h.toLowerCase() === low) ?? have.find((h) => h.toLowerCase() === low.split("-")[0]);
    if (found) return found;
  }
  return "en";
}

const system = () => match(navigator.languages);
/** What was chosen; empty follows the computer. */
export const chosen = (): string => {
  const v = localStorage.getItem(KEY) ?? "";
  return v in NAMES ? v : "";
};
/** How dates and numbers are written. */
export const locale = (): string | undefined => (tag === system() ? undefined : tag);
export const language = () => tag;

/** Before anything of the interface is loaded: many texts are made once. */
export async function loadLanguage(): Promise<void> {
  tag = chosen() || system();
  document.documentElement.lang = tag;
  if (tag !== "en") words = (await files[`../languages/${tag}.json`]?.().catch(() => null)) ?? {};
  // Another window chose another one. Nothing is unsaved then: see below.
  window.addEventListener("storage", (e) => {
    if (e.key === KEY) location.reload();
  });
}

/** Every window starts again with it, so first everything is saved. */
export function choose(to: string) {
  if (to) localStorage.setItem(KEY, to);
  else localStorage.removeItem(KEY);
  if ((to || system()) !== tag) location.reload();
}

const said = (key: string) => words[key] ?? key.replace(/\|\w+$/, "");

/** For tests. */
export const use = (w: Record<string, string>) => void (words = w);

export function t(key: string, parts?: unknown[]): string {
  const text = said(key);
  return parts ? text.replace(/\{(\d+)\}/g, (all, n: string) => (Number(n) < parts.length ? String(parts[Number(n)]) : all)) : text;
}

/** Between tags, where a part can be an element. */
export function tx(key: string, parts?: ReactNode[]): ReactNode {
  const text = said(key);
  if (!parts) return text;
  return createElement(Fragment, null, ...text.split(/\{(\d+)\}/).map((s, i) => (i % 2 ? parts[Number(s)] : s)));
}
