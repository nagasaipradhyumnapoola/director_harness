import type { Lane, LandingStep, Lanes, RunInfo, TerminalInfo } from "./api";
import type { Tone } from "./format";

/** Where the user was in a project (row O-B07). */
export type Spot = { tab: string; active: string | null; big: string | null };
export function readSpot(text: string | null, tabs: readonly string[]): Spot {
  try {
    const v = JSON.parse(text ?? "") as Partial<Spot> | null;
    const word = (x: unknown) => (typeof x === "string" ? x : null);
    return { tab: tabs.find((t) => t === v?.tab) ?? "agents", active: word(v?.active), big: word(v?.big) };
  } catch {
    return { tab: "agents", active: null, big: null };
  }
}

/** Whoever works on the project, side by side (ADR-055): the Orchestrator,
 *  RSI, agents and shells in terminals, Director's own runs, and workspaces
 *  whose work has not landed though nobody is there any more. */
export type Tile =
  | { key: "orchestrator"; kind: "orchestrator"; place?: undefined }
  | { key: "rsi"; kind: "rsi"; place?: undefined }
  | { key: string; kind: "terminal"; terminal: TerminalInfo; place?: string }
  | { key: string; kind: "run"; run: RunInfo; place?: string }
  | { key: string; kind: "work"; place: string };

/** A bot's workspace. Bots have their own view, so they are here only while
 *  they work. */
const BOT = "bot-";

export const FIXED: Tile[] = [
  { key: "orchestrator", kind: "orchestrator" },
  { key: "rsi", kind: "rsi" },
];

/** What is on the grid. `hidden` holds the runs that were put away. */
export function tilesOf(terminals: TerminalInfo[], runs: RunInfo[], lanes: Lane[], hidden: string[]): Tile[] {
  const out: Tile[] = [...FIXED];
  const there = new Set<string>();
  for (const t of terminals) {
    if (t.kind === "beside") {
      // Its workspace is somebody else's tile, or one of its own.
      if (t.running || lanes.some((l) => l.name === t.place)) out.push({ key: `terminal:${t.id}`, kind: "terminal", terminal: t });
      continue;
    }
    out.push({ key: `terminal:${t.id}`, kind: "terminal", terminal: t, place: t.place });
    if (t.place && t.running) there.add(t.place);
  }
  // The newest of a workspace stands for it.
  const newest = new Map<string, RunInfo>();
  for (const r of [...runs].sort((a, b) => a.started_at.localeCompare(b.started_at))) {
    if (r.what === "task" || r.what === "bot") newest.set(r.place ?? `:${r.id}`, r);
  }
  for (const r of newest.values()) {
    const running = r.status === "running";
    // What a bot answered is on its own page.
    if (!running && (hidden.includes(r.id) || r.what === "bot")) continue;
    if (!running && r.place && there.has(r.place)) continue;
    // Its workspace went, as after a race: there is nothing to go on with.
    if (!running && r.place && !lanes.some((l) => l.name === r.place)) continue;
    out.push({ key: `run:${r.place ?? r.id}`, kind: "run", run: r, place: r.place });
  }
  for (const t of out) if (t.place) there.add(t.place);
  for (const l of lanes) {
    if (there.has(l.name)) continue;
    if (l.name.startsWith(BOT) && !holdsWork(l)) continue;
    out.push({ key: `work:${l.name}`, kind: "work", place: l.name });
  }
  return out;
}

/** It holds something the project does not have. */
export function holdsWork(l: Lane): boolean {
  return l.ahead > 0 || l.files.length > 0 || l.unsaved;
}

/** A workspace Director named, and nothing in it is lost with it. */
export function goesAlong(l: Lane): boolean {
  return /-\d+$/.test(l.name) && !holdsWork(l) && !l.trouble;
}

/** The other projects a workspace is in, and whether this one leads. */
export function alongside(l: Lane | undefined, project: string) {
  const all = l?.together?.members ?? [];
  const known = all.flatMap((m) => (m.project ? [{ id: m.project, name: m.name ?? m.folder }] : []));
  return { leads: !all.length || all[0]?.project === project, others: known.filter((m) => m.id !== project), lead: known[0] };
}

export function landingUnderWay(s: LandingStep | undefined): boolean {
  return s?.phase === "landing" || s?.phase === "asked";
}

/** How a run that is over reads. One without checks is done all the same,
 *  only nothing proves it. */
function endLook(r: RunInfo): { tone: Tone; verb: string } {
  switch (r.end) {
    case "PARTIALLY_VERIFIED":
    case "COMPLETED_WITH_LIMITATIONS":
      return { tone: "success", verb: "Done, unproven" };
    case "BLOCKED":
      return { tone: "warning", verb: "Needs you" };
    case "FAILED":
      return { tone: "danger", verb: "Did not work out" };
    default:
      return r.exit_code === 0 ? { tone: "success", verb: "Done" } : { tone: "warning", verb: "Ended early" };
  }
}

/** How a tile of a terminal, a run or a workspace reads. */
export function tileLook(t: Tile, lanes: Lanes): { tone: Tone; verb: string } {
  const step = t.place ? lanes.landings[t.place] : undefined;
  if (step?.phase === "landing") return { tone: "shipping", verb: "Landing" };
  if (step?.phase === "asked") return { tone: "shipping", verb: "Settling a collision" };
  switch (t.kind) {
    case "terminal": {
      const x = t.terminal;
      if (!x.running) {
        if (x.ended_because) return { tone: "warning", verb: `Ended: ${x.ended_because}` };
        return x.exit_code ? { tone: "danger", verb: `Ended with ${x.exit_code}` } : { tone: "idle", verb: "Ended" };
      }
      if (x.attention) return { tone: "warning", verb: "Needs you" };
      return { tone: "success", verb: x.kind === "agent" ? "Open" : "Shell" };
    }
    case "run":
      if (t.run.status === "running") return { tone: "creating", verb: "Working" };
      if (t.run.status === "cancelled") return { tone: "idle", verb: "Stopped" };
      return endLook(t.run);
    case "work": {
      const l = lanes.lanes.find((x) => x.name === t.place);
      return l && holdsWork(l) ? { tone: "analyzing", verb: "Not landed" } : { tone: "idle", verb: "Empty" };
    }
    default:
      return { tone: "idle", verb: "" };
  }
}

export function tileTitle(t: Tile): string {
  switch (t.kind) {
    case "orchestrator":
      return "Orchestrator";
    case "rsi":
      return "RSI";
    case "terminal":
      return t.terminal.kind === "beside" ? `${t.terminal.title}, ${t.terminal.place}` : t.terminal.title;
    case "run":
      return t.run.task.split("\n")[0] || "Run";
    case "work":
      return t.place;
  }
}

/** How the user arranged a project's grid. */
export type Layout = {
  order: string[];
  /** Side by side at most; 0 lets the window decide. */
  columns: number;
  /** Widths of each row's tiles, and the rows' heights, as parts of 1. */
  widths: number[][];
  heights: number[];
  hidden: string[];
};
export const EMPTY: Layout = { order: [], columns: 0, widths: [], heights: [], hidden: [] };

export function readLayout(text: string | null): Layout {
  try {
    const v = JSON.parse(text ?? "{}") as Partial<Layout>;
    const strings = (x: unknown) => (Array.isArray(x) ? x.filter((k): k is string => typeof k === "string") : []);
    const numbers = (x: unknown) => (Array.isArray(x) ? x.filter((k): k is number => Number.isFinite(k)) : []);
    return {
      order: strings(v.order),
      columns: [1, 2, 3, 4].includes(v.columns ?? 0) ? (v.columns ?? 0) : 0,
      widths: Array.isArray(v.widths) ? v.widths.map(numbers) : [],
      heights: numbers(v.heights),
      hidden: strings(v.hidden).slice(-200),
    };
  } catch {
    return EMPTY;
  }
}

/** In the user's order; what is new comes last. */
export function arrange(tiles: Tile[], order: string[]): Tile[] {
  const at = (t: Tile) => {
    const i = order.indexOf(t.key);
    return i < 0 ? order.length : i;
  };
  return tiles.map((t, i) => [t, i] as const).sort(([a, i], [b, j]) => at(a) - at(b) || i - j).map(([t]) => t);
}

/** `key` put where `target` is. */
export function move(keys: string[], key: string, target: string): string[] {
  const from = keys.indexOf(key);
  const to = keys.indexOf(target);
  if (from < 0 || to < 0 || from === to) return keys;
  const rest = keys.filter((k) => k !== key);
  rest.splice(to, 0, key);
  return rest;
}

/** The least a tile can be used at. */
export const LEAST = { width: 300, height: 220 };

/** How many tiles each row holds. Everybody is on one page as long as the
 *  window has room: more go side by side before anything has to scroll. */
export function rowsOf(count: number, width: number, columns: number, height = Infinity): number[] {
  if (count === 0) return [];
  const fit = Math.max(1, Math.min(4, Math.floor(width / LEAST.width)));
  let cols = Math.min(columns || Math.ceil(Math.sqrt(count)), fit, count);
  while (!columns && cols < Math.min(fit, count) && Math.ceil(count / cols) * LEAST.height > height) cols++;
  const rows = Math.ceil(count / cols);
  // Spread evenly, the fuller rows last: 5 in 3 columns are 2 and 3.
  const short = rows * cols - count;
  return Array.from({ length: rows }, (_, r) => cols - Math.floor(short / rows) - (r < short % rows ? 1 : 0));
}

/** The saved parts if they still fit `n` things, or equal ones. */
export function parts(saved: number[] | undefined, n: number): number[] {
  const sum = saved?.reduce((a, b) => a + b, 0) ?? 0;
  if (saved?.length === n && saved.every((x) => x > 0) && sum > 0) return saved.map((x) => x / sum);
  return Array.from({ length: n }, () => 1 / n);
}

/** The line after part `i` moved by `by`; neither side gets below `least`. */
export function drag(all: number[], i: number, by: number, least: number): number[] {
  const a = all[i];
  const b = all[i + 1];
  if (a === undefined || b === undefined) return all;
  const low = Math.min(least, (a + b) / 2);
  const next = Math.max(low, Math.min(a + b - low, a + by));
  return all.map((x, k) => (k === i ? next : k === i + 1 ? a + b - next : x));
}

export type Rect = { left: number; top: number; width: number; height: number };
export type Line =
  | { way: "column"; row: number; after: number; at: Rect }
  | { way: "row"; after: number; at: Rect };

/** Where each tile is and where the lines between them are, as parts of 1. */
export function place(rows: number[], widths: number[][], heights: number[]): { tiles: Rect[]; lines: Line[] } {
  const tiles: Rect[] = [];
  const lines: Line[] = [];
  const tall = parts(heights, rows.length);
  let top = 0;
  rows.forEach((n, row) => {
    const height = tall[row] ?? 0;
    let left = 0;
    parts(widths[row], n).forEach((width, i) => {
      tiles.push({ left, top, width, height });
      left += width;
      if (i < n - 1) lines.push({ way: "column", row, after: i, at: { left, top, width: 0, height } });
    });
    top += height;
    if (row < rows.length - 1) lines.push({ way: "row", after: row, at: { left: 0, top, width: 1, height: 0 } });
  });
  return { tiles, lines };
}
