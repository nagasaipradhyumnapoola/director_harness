/** A CSV or TSV file as rows and columns (row O-D04). Every change is made in
 *  the text itself, at the place of the cell, so that all else stays letter
 *  for letter: quotes, spaces, and rows that are shorter than others. */

export type Cell = { from: number; to: number; value: string; quoted: boolean };
export type Table = { text: string; cut: string; eol: string; rows: Cell[][]; width: number };
export type Change = { row: number; col: number; value: string };

/** What divides the columns: a tab in a TSV file, else what the first lines
 *  hold most of, outside quotes. */
export function cutOf(text: string, name: string): string {
  if (/\.(tsv|tab)$/i.test(name)) return "\t";
  const counts: Record<string, number> = { ",": 0, ";": 0, "\t": 0, "|": 0 };
  let quoted = false;
  let lines = 0;
  for (let i = 0; i < text.length && lines < 5; i++) {
    const c = text[i]!;
    if (c === '"') quoted = !quoted;
    else if (quoted) continue;
    else if (c === "\n") lines++;
    else if (c in counts) counts[c]!++;
  }
  return Object.entries(counts).reduce((a, b) => (b[1] > a[1] ? b : a))[0];
}

export function readTable(text: string, name = ""): Table {
  const cut = cutOf(text, name);
  const rows: Cell[][] = [];
  let row: Cell[] = [];
  let i = 0;
  let width = 1;
  const n = text.length;
  for (;;) {
    const from = i;
    let value = "";
    const quoted = text[i] === '"';
    if (quoted) {
      i++;
      for (;;) {
        const end = text.indexOf('"', i);
        value += text.slice(i, end < 0 ? n : end);
        i = end < 0 ? n : end + 1;
        if (end < 0 || text[i] !== '"') break;
        value += '"';
        i++;
      }
    }
    const rest = i;
    while (i < n && text[i] !== cut && text[i] !== "\n" && text[i] !== "\r") i++;
    row.push({ from, to: i, value: value + text.slice(rest, i), quoted });
    if (i < n && text[i] === cut) {
      i++;
      continue;
    }
    rows.push(row);
    width = Math.max(width, row.length);
    row = [];
    if (i >= n) break;
    i += text[i] === "\r" && text[i + 1] === "\n" ? 2 : 1;
    // The newline at the end of a file ends its last row.
    if (i >= n) break;
  }
  return { text, cut, eol: text.includes("\r\n") ? "\r\n" : "\n", rows, width };
}

function write(t: Table, value: string, quoted = false) {
  const must = value.includes(t.cut) || /["\r\n]/.test(value);
  return must || quoted ? `"${value.replace(/"/g, '""')}"` : value;
}

type Splice = { from: number; to: number; text: string };
/** In the order of the text; two at one place keep their order. */
function splice(text: string, all: Splice[]) {
  let out = "";
  let at = 0;
  for (const s of all) {
    out += text.slice(at, s.from) + s.text;
    at = s.to;
  }
  return out + text.slice(at);
}
const start = (t: Table, row: number) => t.rows[row]![0]!.from;
const end = (t: Table, row: number) => t.rows[row]!.at(-1)!.to;

/** The text with rows after its last one. Whether it ends with a newline
 *  stays as it was. */
function append(t: Table, text: string, rows: string[]) {
  if (!rows.length) return text;
  if (!text) return rows.join(t.eol) + t.eol;
  const closed = /[\r\n]$/.test(text);
  return text + (closed ? "" : t.eol) + rows.join(t.eol) + (closed ? t.eol : "");
}

export function setCells(t: Table, changes: Change[]): string {
  const byRow = new Map<number, Map<number, string>>();
  for (const c of changes) {
    if (!byRow.has(c.row)) byRow.set(c.row, new Map());
    byRow.get(c.row)!.set(c.col, c.value);
  }
  const all: Splice[] = [];
  const more: string[] = [];
  // An empty file has one row that is not written yet.
  const have = t.text ? t.rows.length : 0;
  for (const row of [...byRow.keys()].sort((a, b) => a - b)) {
    const cols = byRow.get(row)!;
    const last = Math.max(...cols.keys());
    if (row >= have) {
      while (more.length < row - have) more.push(t.cut.repeat(t.width - 1));
      const wide = Math.max(t.width, last + 1);
      more.push(Array.from({ length: wide }, (_, i) => write(t, cols.get(i) ?? "")).join(t.cut));
      continue;
    }
    const cells = t.rows[row]!;
    for (const col of [...cols.keys()].sort((a, b) => a - b)) {
      const cell = cells[col];
      if (cell && cell.value !== cols.get(col))
        all.push({ from: cell.from, to: cell.to, text: write(t, cols.get(col)!, cell.quoted) });
    }
    // A row that is shorter than the others grows, if there is something to write.
    let grown = "";
    let blank = "";
    for (let i = cells.length; i <= last; i++) {
      blank += t.cut + write(t, cols.get(i) ?? "");
      if (cols.get(i)) grown = blank;
    }
    if (grown) all.push({ from: end(t, row), to: end(t, row), text: grown });
  }
  return append(t, splice(t.text, all), more);
}

/** An empty row before `at`. */
export function addRow(t: Table, at: number): string {
  const row = t.cut.repeat(t.width - 1);
  if (at >= t.rows.length) return append(t, t.text, [row]);
  return splice(t.text, [{ from: start(t, at), to: start(t, at), text: row + t.eol }]);
}
export function removeRows(t: Table, from: number, to: number): string {
  const after = t.rows[to + 1] ? start(t, to + 1) : t.text.length;
  if (t.rows[to + 1] || from === 0) return splice(t.text, [{ from: start(t, from), to: after, text: "" }]);
  // The last ones: the row before keeps the end that the file had.
  const tail = t.text.slice(end(t, to));
  return splice(t.text, [{ from: end(t, from - 1), to: after, text: tail }]);
}
/** An empty column before `at`. */
export function addColumn(t: Table, at: number): string {
  return splice(
    t.text,
    t.rows.flatMap((cells) => {
      if (at > cells.length) return [];
      const from = cells[at]?.from ?? cells.at(-1)!.to;
      return [{ from, to: from, text: t.cut }];
    }),
  );
}
export function removeColumns(t: Table, from: number, to: number): string {
  return splice(
    t.text,
    t.rows.flatMap((cells) => {
      const last = Math.min(to, cells.length - 1);
      if (from > last) return [];
      const a = from > 0 ? cells[from - 1]!.to : cells[0]!.from;
      const z = from > 0 || !cells[last + 1] ? cells[last]!.to : cells[last + 1]!.from;
      return [{ from: a, to: z, text: "" }];
    }),
  );
}

/** What is chosen, as other programs take a table from the clipboard. */
export function copyCells(t: Table, r0: number, r1: number, c0: number, c1: number): string {
  const tabs = { ...t, cut: "\t" };
  return t.rows
    .slice(r0, r1 + 1)
    .map((cells) => Array.from({ length: c1 - c0 + 1 }, (_, i) => write(tabs, cells[c0 + i]?.value ?? "")).join("\t"))
    .join("\n");
}
/** Cells from the clipboard, put down with their first one at `row`, `col`. */
export function pasteCells(t: Table, row: number, col: number, clip: string): string {
  const from = readTable(clip, "clip.tsv");
  return setCells(
    t,
    from.rows.flatMap((cells, r) => cells.map((c, i) => ({ row: row + r, col: col + i, value: c.value }))),
  );
}

/** How wide each column is drawn, from rows all over the table. */
export function widths(t: Table, letter: number, least: number, most: number): number[] {
  const out = Array<number>(t.width).fill(0);
  const step = Math.max(1, Math.floor(t.rows.length / 500));
  for (let r = 0; r < t.rows.length; r += r < 100 ? 1 : step)
    t.rows[r]!.forEach((c, i) => {
      out[i] = Math.max(out[i]!, Math.min(80, c.value.length));
    });
  return out.map((n) => Math.round(Math.max(least, Math.min(most, n * letter + 20))));
}
