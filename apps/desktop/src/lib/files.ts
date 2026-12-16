/** The largest file shown as text; larger ones are for downloading. */
export const MAX_SHOWN = 1024 * 1024;

/** `name` in the folder `dir` of a project. */
export const join = (dir: string, name: string) => (dir ? `${dir}/${name}` : name);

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
