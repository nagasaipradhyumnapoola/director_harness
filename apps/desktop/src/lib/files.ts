import type { GitState } from "./api";
/** The largest file shown as text; larger ones are for downloading. */
export const MAX_SHOWN = 1024 * 1024;

/** `name` in the folder `dir` of a project. */
export const join = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

/** How an entry git knows something about is shown: a colour for its
 * name and a word for those who cannot tell the colour. */
export function gitLook(state: GitState | undefined): { tone: string; word: string } | null {
  switch (state) {
    case "conflict":
      return { tone: "text-danger", word: "conflict" };
    case "modified":
      return { tone: "text-warning", word: "changed" };
    case "added":
      return { tone: "text-success", word: "added" };
    case "untracked":
      return { tone: "text-success", word: "new" };
    case "ignored":
      return { tone: "text-text-3", word: "ignored" };
    default:
      return null;
  }
}

/** The folder a path is in, and its own name. */
export function split(path: string): { dir: string; name: string } {
  const i = path.lastIndexOf("/");
  return i < 0 ? { dir: "", name: path } : { dir: path.slice(0, i), name: path.slice(i + 1) };
}

/** Why `name` cannot be a new name in a folder, or null when it can. */
export function badName(name: string): string | null {
  const n = name.trim();
  if (!n || n === "." || n === "..") return "Give it a name.";
  if (/[/\\]/.test(n)) return "A name has no slash.";
  if (n !== name) return "A name does not start or end with a space.";
  return null;
}

/** The folders from the project down to `dir`, each with its path. */
export function crumbs(dir: string): { name: string; path: string }[] {
  const names = dir.split("/").filter(Boolean);
  return names.map((name, i) => ({ name, path: names.slice(0, i + 1).join("/") }));
}

/** A file's text, or why it is not shown. */
export function asText(bytes: Uint8Array): { text: string } | { why: string } {
  if (bytes.length > MAX_SHOWN) return { why: "This file is too large to show here." };
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    if (!text.includes("\0")) return { text };
  } catch {
    // Not text.
  }
  return { why: "This is not a text file." };
}

export function size(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb < 10 ? kb.toFixed(1) : Math.round(kb)} KB`;
  const mb = kb / 1024;
  return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
}
