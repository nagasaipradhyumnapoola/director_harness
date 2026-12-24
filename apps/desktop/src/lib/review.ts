import type { GitCommit, GitView, Who } from "./api";

type Status = Pick<GitView["status"], "branch" | "head" | "upstream" | "ahead" | "behind">;

/** Both sides have commits the other does not. */
export const parted = (s: Status) => s.ahead > 0 && s.behind > 0;
export const canPull = (s: Status) => s.behind > 0 && !s.ahead;
export const canPush = (s: Status) => !!s.head && !!s.branch && !parted(s) && (!s.upstream || s.ahead > 0);

/** How a branch stands to its remote one. */
export const standing = (s: Status) => (s.upstream ? `${s.ahead} to push, ${s.behind} to pull` : "Not pushed yet");

export type DiffLine = {
  kind: "add" | "del" | "same" | "note";
  old?: number;
  new?: number;
  text: string;
};
export type FileDiff = { path: string; binary: boolean; hunks: { head: string; lines: DiffLine[] }[] };

/** A path as git writes it: quoted, with bytes in octal, when it holds
 *  anything unusual. */
function unquote(s: string): string {
  if (!s.startsWith('"') || !s.endsWith('"')) return s;
  const bytes: number[] = [];
  const names: Record<string, number> = { n: 10, t: 9, r: 13, '"': 34, "\\": 92, a: 7, b: 8, f: 12, v: 11 };
  const inner = s.slice(1, -1);
  for (let i = 0; i < inner.length; i++) {
    const c = inner[i] ?? "";
    if (c !== "\\") {
      bytes.push(...new TextEncoder().encode(c));
      continue;
    }
    const octal = /^[0-3][0-7]{2}/.exec(inner.slice(i + 1));
    if (octal) {
      bytes.push(parseInt(octal[0], 8));
      i += 3;
    } else {
      bytes.push(names[inner[i + 1] ?? ""] ?? 63);
      i += 1;
    }
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

const named = (s: string) => unquote(s.replace(/\t$/, "")).replace(/^[ab]\//, "");

export function countLines(files: FileDiff[]): { added: number; removed: number } {
  const n = { added: 0, removed: 0 };
  for (const f of files)
    for (const h of f.hunks)
      for (const l of h.lines) {
        if (l.kind === "add") n.added++;
        if (l.kind === "del") n.removed++;
      }
  return n;
}

/** Reads a unified diff. How many lines a hunk has comes from its head, so
 *  a changed line that looks like a header stays a line. */
export function parseDiff(text: string): FileDiff[] {
  const files: FileDiff[] = [];
  let file: FileDiff | null = null;
  let lines: DiffLine[] = [];
  let [o, n, oldLeft, newLeft] = [0, 0, 0, 0];
  for (const l of text.split("\n")) {
    if (oldLeft > 0 || newLeft > 0) {
      const rest = l.slice(1);
      if (l[0] === "+") {
        lines.push({ kind: "add", new: n++, text: rest });
        newLeft--;
      } else if (l[0] === "-") {
        lines.push({ kind: "del", old: o++, text: rest });
        oldLeft--;
      } else if (l[0] === "\\") {
        lines.push({ kind: "note", text: rest.trim() });
      } else {
        lines.push({ kind: "same", old: o++, new: n++, text: rest });
        oldLeft--;
        newLeft--;
      }
      continue;
    }
    if (l.startsWith("diff --")) {
      // `a/x b/x`; the exact name comes with the lines below, if any do.
      const both = l.replace(/^diff --(git|cc|combined) /, "");
      const half = both.slice((both.length + 1) / 2);
      file = { path: named(l.startsWith("diff --git") ? half : both), binary: false, hunks: [] };
      files.push(file);
    } else if (!file) {
      continue;
    } else if (l.startsWith("rename to ") || l.startsWith("copy to ")) {
      file.path = unquote(l.replace(/^(rename|copy) to /, ""));
    } else if (l.startsWith("--- ") && l !== "--- /dev/null") {
      file.path = named(l.slice(4));
    } else if (l.startsWith("+++ ") && l !== "+++ /dev/null") {
      file.path = named(l.slice(4));
    } else if (l.startsWith("Binary files ") || l === "GIT binary patch") {
      file.binary = true;
    } else if (l.startsWith("\\") && lines.length) {
      lines.push({ kind: "note", text: l.slice(1).trim() });
    } else {
      const m = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@ ?(.*)$/.exec(l);
      if (!m) continue;
      const count = (s: string | undefined) => (s ? Number(s) : 1);
      [o, oldLeft, n, newLeft] = [Number(m[1]), count(m[2]), Number(m[3]), count(m[4])];
      lines = [];
      file.hunks.push({ head: m[5] ?? "", lines });
    }
  }
  return files;
}

export type TreeRow<T> = { depth: number; dir: string; name: string; item?: T };

/** Files as a tree, folders first. A folder with nothing but one folder in
 *  it shares its row. `closed` holds the folders not to look into. */
export function fileTree<T extends { path: string }>(items: T[], closed: ReadonlySet<string>): TreeRow<T>[] {
  type Node = { dirs: Map<string, Node>; files: T[] };
  const make = (): Node => ({ dirs: new Map(), files: [] });
  const root = make();
  for (const i of items) {
    const parts = i.path.split("/");
    let at = root;
    for (const p of parts.slice(0, -1)) {
      let next = at.dirs.get(p);
      if (!next) at.dirs.set(p, (next = make()));
      at = next;
    }
    at.files.push(i);
  }
  const rows: TreeRow<T>[] = [];
  const walk = (n: Node, dir: string, depth: number) => {
    for (const [first, child] of [...n.dirs].sort((a, b) => a[0].localeCompare(b[0]))) {
      let name = first;
      let at = child;
      for (;;) {
        const [only] = at.dirs;
        if (!only || at.files.length > 0 || at.dirs.size > 1) break;
        name = `${name}/${only[0]}`;
        at = only[1];
      }
      const path = dir + name;
      rows.push({ depth, dir: path, name });
      if (!closed.has(path)) walk(at, `${path}/`, depth + 1);
    }
    for (const f of n.files.sort((a, b) => a.path.localeCompare(b.path))) {
      rows.push({ depth, dir: dir.slice(0, -1), name: f.path.slice(f.path.lastIndexOf("/") + 1), item: f });
    }
  };
  walk(root, "", 0);
  return rows;
}

export type GraphRow = {
  lane: number;
  /** Lines from the row's top to its middle, and from there to its end. */
  top: [number, number][];
  bottom: [number, number][];
  width: number;
};

/** Which column each commit is in, and the lines between them. Commits come
 *  children first. */
export function lanes(commits: Pick<GitCommit, "id" | "parents">[]): GraphRow[] {
  let open: (string | null)[] = [];
  return commits.map(({ id, parents }) => {
    const before = [...open];
    const free = () => {
      const i = open.indexOf(null);
      return i < 0 ? open.length : i;
    };
    let lane = open.indexOf(id);
    if (lane < 0) lane = free();
    open = open.map((x) => (x === id ? null : x));
    open[lane] = parents[0] ?? null;
    const down: [number, number][] = parents[0] ? [[lane, lane]] : [];
    for (const p of parents.slice(1)) {
      let to = open.indexOf(p);
      if (to < 0) {
        to = free();
        open[to] = p;
      }
      down.push([lane, to]);
    }
    const top = before.flatMap((x, i): [number, number][] => (x ? [[i, x === id ? lane : i]] : []));
    const bottom = [
      ...before.flatMap((x, i): [number, number][] => (x && x !== id ? [[i, i]] : [])),
      ...down,
    ];
    while (open.length && open[open.length - 1] === null) open.pop();
    return { lane, top, bottom, width: Math.max(before.length, open.length, lane + 1) };
  });
}

/** `codex`, or `preset/model`. */
export function who(target: string): Who | null {
  const t = target.trim();
  if (!t) return null;
  return t.includes("/") ? { model: t } : { agent: t };
}

const PICTURES: Record<string, string> = {
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  avif: "image/avif",
  bmp: "image/bmp",
  ico: "image/x-icon",
  svg: "image/svg+xml",
};

/** How a file can be looked at besides its lines. */
export function preview(path: string): { kind: "image"; type: string } | { kind: "page" } | null {
  const end = path.slice(path.lastIndexOf(".") + 1).toLowerCase();
  if (PICTURES[end]) return { kind: "image", type: PICTURES[end] };
  return end === "html" || end === "htm" ? { kind: "page" } : null;
}
