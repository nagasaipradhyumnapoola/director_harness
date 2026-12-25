// The words of this page in the language of the phone (row O-J13). The
// source is English, and the English text is the key: `say/<tag>.json` has
// it in the others. What the computer, its agents and the relay say comes as
// they say it.

const KEY = "director.language";
/** Each language by its own name, as in the app. */
export const NAMES = {
  en: "English",
  "zh-Hans": "简体中文",
  "zh-Hant": "繁體中文",
  ko: "한국어",
  ja: "日本語",
  es: "Español",
  fr: "Français",
  "pt-BR": "Português (Brasil)",
  ru: "Русский",
  tr: "Türkçe",
  de: "Deutsch",
};
let words = {};
let tag = "en";

function reads(of) {
  try {
    const { language, script } = new Intl.Locale(of).maximize();
    return `${language}-${script}`;
  } catch {
    return String(of).toLowerCase();
  }
}

/** The language of the list that somebody reading these wants. */
export function match(wanted) {
  const have = Object.keys(NAMES);
  for (const w of wanted) {
    const found = have.find((h) => h.toLowerCase() === w.toLowerCase()) ?? have.find((h) => reads(h) === reads(w));
    if (found) return found;
  }
  return "en";
}

/** What was chosen here; empty follows the phone. */
export function chosen() {
  try {
    const v = localStorage.getItem(KEY) ?? "";
    return v in NAMES ? v : "";
  } catch {
    return "";
  }
}

export function choose(to) {
  try {
    if (to) localStorage.setItem(KEY, to);
    else localStorage.removeItem(KEY);
  } catch {}
  location.reload();
}

/** The text in this language, with what belongs into it. */
export function tr(key, ...parts) {
  return (words[key] ?? key.replace(/\|\w+$/, "")).replace(/\{(\d)\}/g, (all, n) => (n < parts.length ? String(parts[n]) : all));
}

/** How long ago something was. */
export function ago(iso, now = Date.now()) {
  const s = Math.max(0, (now - Date.parse(iso)) / 1000);
  const [n, unit] = s < 60 ? [s, "second"] : s < 3600 ? [s / 60, "minute"] : s < 86400 ? [s / 3600, "hour"] : [s / 86400, "day"];
  return new Intl.RelativeTimeFormat(tag, { style: "narrow" }).format(-Math.round(n), unit);
}

/** A stretch of time in its largest whole unit. */
export function span(minutes) {
  const [n, unit] =
    minutes % 10080 === 0 ? [minutes / 10080, "week"] : minutes % 1440 === 0 ? [minutes / 1440, "day"] : minutes % 60 === 0 ? [minutes / 60, "hour"] : [minutes, "minute"];
  return new Intl.NumberFormat(tag, { style: "unit", unit, unitDisplay: "short" }).format(n);
}

/** For tests. */
export const use = (w, of = "en") => ([words, tag] = [w, of]);

/** Before anything is shown. Without its words the page stays English. */
export async function load() {
  tag = chosen() || match(navigator.languages ?? []);
  document.documentElement.lang = tag;
  if (tag === "en") return;
  words = await fetch(`/say/${tag}.json`)
    .then((r) => (r.ok ? r.json() : {}))
    .catch(() => ({}));
  for (const e of document.body.querySelectorAll("*")) {
    for (const a of ["placeholder", "aria-label"]) if (e.hasAttribute(a)) e.setAttribute(a, tr(e.getAttribute(a)));
    const inside = [...e.childNodes];
    if (!inside.some((n) => n.nodeType === 3 && n.data.trim())) continue;
    // An element between the words goes where the language wants it.
    const parts = inside.filter((n) => n.nodeType === 1);
    const key = inside.map((n) => (n.nodeType === 1 ? `{${parts.indexOf(n)}}` : n.data)).join("");
    const to = words[key.replace(/\s+/g, " ").trim()];
    if (to) e.replaceChildren(...to.split(/\{(\d)\}/).map((s, i) => (i % 2 ? parts[s] : s)));
  }
}
