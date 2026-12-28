import type { Lane, LandingStep, Lanes, RunInfo, TerminalInfo, WorkMachine } from "./api";
import { type WebTab, pageName } from "./browser";
import { type ChatHead, chatLook } from "./chat";
import type { Phone } from "./computer";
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
 *  RSI, agents and shells in terminals, chats, Octopus's own runs, and workspaces
 *  whose work has not landed though nobody is there any more. */
export type Tile =
  | { key: "orchestrator"; kind: "orchestrator"; place?: undefined }
  | { key: "rsi"; kind: "rsi"; place?: undefined }
  | { key: string; kind: "terminal"; terminal: TerminalInfo; place?: string }
  | { key: string; kind: "chat"; chat: ChatHead; place?: string }
  | { key: string; kind: "run"; run: RunInfo; place?: string }
  | { key: string; kind: "work"; place: string }
  /** A file of the project the user wants beside them. */
  | { key: string; kind: "file"; path: string; place?: undefined }
  /** A page of the web. Its workspace is its agents' tile. */
  | { key: string; kind: "web"; tab: WebTab; place?: undefined }
  | { key: string; kind: "phone"; phone: Phone; place?: undefined };

export const fileKey = (path: string) => `file:${path}`;
export const pagesOf = (tabs: WebTab[]): Tile[] => tabs.map((tab) => ({ key: `web:${tab.id}`, kind: "web", tab }));
export const phonesOf = (all: Phone[]): Tile[] => all.map((phone) => ({ key: `phone:${phone.id}`, kind: "phone", phone }));
export const filesOf = (paths: string[]): Tile[] => paths.map((path) => ({ key: fileKey(path), kind: "file", path }));

/** A bot's workspace. Bots have their own view, so they are here only while
 *  they work. */
const BOT = "bot-";

export const FIXED: Tile[] = [
  { key: "orchestrator", kind: "orchestrator" },
  { key: "rsi", kind: "rsi" },
];

/** What is on the grid. `hidden` holds the runs that were put away. */
export function tilesOf(
  terminals: TerminalInfo[],
  runs: RunInfo[],
  lanes: Lane[],
  hidden: string[],
  chats: ChatHead[] = [],
  machines: WorkMachine[] = [],
): Tile[] {
  const out: Tile[] = [...FIXED];
  const there = new Set<string>();
  for (const t of terminals) {
    if (t.kind === "beside") {
      // Its workspace is somebody else's tile, or one of its own.
      if (t.running || lanes.some((l) => l.name === t.place)) out.push({ key: `terminal:${t.id}`, kind: "terminal", terminal: t });
      continue;
    }
    // The workspace is the tile's of the one that started it.
    if (t.lead && terminals.some((l) => l.id === t.lead)) {
      out.push({ key: `terminal:${t.id}`, kind: "terminal", terminal: t });
      continue;
    }
    out.push({ key: `terminal:${t.id}`, kind: "terminal", terminal: t, place: t.place });
    if (t.place && (t.running || t.asleep)) there.add(t.place);
  }
  for (const c of chats) {
    out.push({ key: `chat:${c.id}`, kind: "chat", chat: c, place: c.place ?? undefined });
    if (c.place) there.add(c.place);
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
    there.add(l.name);
  }
  // One that could not be ended may still cost money.
  for (const m of machines) {
    if (!there.has(m.workspace)) out.push({ key: `work:${m.workspace}`, kind: "work", place: m.workspace });
  }
  return out;
}

export const machineOf = (lanes: Lanes, place: string | undefined) => lanes.machines?.find((m) => m.workspace === place);

/** How a workspace's machine reads while it is not simply there. */
export function machineLook(m: WorkMachine | undefined): { tone: Tone; verb: string } | undefined {
  switch (m?.phase) {
    case "creating":
      return { tone: "thinking", verb: "Making its machine" };
    case "suspending":
      return { tone: "thinking", verb: "Suspending" };
    case "suspended":
      return { tone: "idle", verb: "Suspended" };
    case "resuming":
      return { tone: "thinking", verb: "Resuming" };
    case "destroying":
      return { tone: "thinking", verb: "Ending its machine" };
    case "failed":
      return { tone: "danger", verb: "Machine trouble" };
    default:
      return undefined;
  }
}

/** It holds something the project does not have. */
export function holdsWork(l: Lane): boolean {
  return l.ahead > 0 || l.files.length > 0 || l.unsaved;
}

/** A workspace Octopus named, and nothing in it is lost with it. */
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
      if (x.asleep) return { tone: "idle", verb: "Asleep" };
      if (!x.running) {
        if (x.ended_because) return { tone: "warning", verb: `Ended: ${x.ended_because}` };
        return x.exit_code ? { tone: "danger", verb: `Ended with ${x.exit_code}` } : { tone: "idle", verb: "Ended" };
      }
      if (x.attention) return { tone: "warning", verb: "Needs you" };
      if (x.stage === "working") return { tone: "creating", verb: "Working" };
      if (x.stage === "done") return { tone: "success", verb: "Your turn" };
      return { tone: "success", verb: x.lead ? "Teammate" : x.kind === "agent" ? /* as state */ "Open" : "Shell" };
    }
    case "chat":
      return chatLook(t.chat);
    case "run":
      if (t.run.status === "running") return { tone: "creating", verb: "Working" };
      if (t.run.status === "cancelled") return { tone: "idle", verb: "Stopped" };
      return endLook(t.run);
    case "work": {
      const m = machineLook(machineOf(lanes, t.place));
      if (m) return m;
      const l = lanes.lanes.find((x) => x.name === t.place);
      return l && holdsWork(l) ? { tone: "analyzing", verb: "Not landed" } : { tone: "idle", verb: "Empty" };
    }
    case "web":
      if (t.tab.question) return { tone: "warning", verb: "Needs you" };
      if (t.tab.asleep) return { tone: "idle", verb: "Asleep" };
      if (t.tab.failed) return { tone: "danger", verb: "Did not load" };
      return t.tab.loading ? { tone: "thinking", verb: "Loading" } : { tone: "success", verb: /* as state */ "Open" };
    case "phone":
      return { tone: "success", verb: "Phone" };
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
    case "chat":
      return t.chat.title ?? t.chat.name;
    case "run":
      return t.run.task.split("\n")[0] || "Run";
    case "work":
      return t.place;
    case "file":
      return t.path.split("/").pop() ?? t.path;
    case "web":
      return pageName(t.tab);
    case "phone":
      return t.phone.name;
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
  /** The tile that floats over everything instead of being in the grid. */
  floating?: string;
  /** Tiles that share one place, as tabs. */
  tabs: string[][];
  /** Which tab of each is in front; the first one without any. */
  front: string[];
  /** The files that are tiles, by their paths. */
  files: string[];
};
export const EMPTY: Layout = { order: [], columns: 0, widths: [], heights: [], hidden: [], tabs: [], front: [], files: [] };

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
      floating: typeof v.floating === "string" ? v.floating : undefined,
      tabs: Array.isArray(v.tabs) ? v.tabs.map(strings).filter((g) => g.length > 1) : [],
      front: strings(v.front).slice(-50),
      files: strings(v.files).slice(-50),
    };
  } catch {
    return EMPTY;
  }
}

export const LAYOUTS_KEY = "octopus.layouts";
/** An arrangement the user gave a name, and the project it was made in. */
export type NamedLayout = { name: string; project: string; layout: Layout };

export function readLayouts(text: string | null): NamedLayout[] {
  try {
    const all: unknown = JSON.parse(text ?? "[]");
    if (!Array.isArray(all)) return [];
    return all.flatMap((x: Partial<NamedLayout> | null) =>
      typeof x?.name === "string" && x.name && typeof x.project === "string"
        ? [{ name: x.name, project: x.project, layout: readLayout(JSON.stringify(x.layout ?? {})) }]
        : [],
    );
  } catch {
    return [];
  }
}

/** With this one among them; one of the same name gives way. */
export function withLayout(all: NamedLayout[], one: NamedLayout): NamedLayout[] {
  // What was put away or floats is of the moment.
  const layout = { ...one.layout, hidden: [], floating: undefined };
  return [...all.filter((l) => l.name !== one.name), { ...one, layout }].sort((a, b) => a.name.localeCompare(b.name));
}

/** The arrangement as the saved one has it. Who is where holds in its own
 *  project; elsewhere only how many are side by side, and how wide. No file
 *  that is open goes. */
export function arranged(now: Layout, saved: NamedLayout, project: string): Layout {
  const { columns, widths, heights, order, tabs, front, files } = saved.layout;
  const shape = { ...now, columns, widths, heights };
  if (saved.project !== project) return shape;
  return { ...shape, order, tabs, front, files: [...new Set([...files, ...now.files])].slice(-50) };
}

/** New pages come as tabs beside those of the same workspace, so ten pages
 *  do not take ten places. Once the user arranged them, they stay so. */
export function pagesTogether(l: Layout, tiles: Tile[]): Layout {
  const its = tiles.filter((t) => t.kind === "web");
  let tabs = l.tabs;
  let last: string | null = null;
  for (const t of its) {
    if (l.order.includes(t.key) || tabs.some((g) => g.includes(t.key))) continue;
    const by = its.find((x) => x !== t && x.tab.place === t.tab.place && (its.indexOf(x) < its.indexOf(t) || l.order.includes(x.key)));
    if (!by) continue;
    tabs = tabs.some((g) => g.includes(by.key))
      ? tabs.map((g) => (g.includes(by.key) ? [...g, t.key] : g))
      : [...tabs, [by.key, t.key]];
    last = t.key;
  }
  return last ? inFront({ ...l, tabs }, last) : l;
}

export function withoutFloating(tiles: Tile[], floating: string | undefined): Tile[] {
  return floating ? tiles.filter((t) => t.key !== floating) : tiles;
}

/** In the user's order; what is new comes last. */
export function arrange(tiles: Tile[], order: string[]): Tile[] {
  const at = (t: Tile) => {
    const i = order.indexOf(t.key);
    return i < 0 ? order.length : i;
  };
  return tiles.map((t, i) => [t, i] as const).sort(([a, i], [b, j]) => at(a) - at(b) || i - j).map(([t]) => t);
}

/** One place of the grid: the tiles in it, and the key of the one in front. */
export type Slot = { key: string; tiles: Tile[] };

export function slotsOf(tiles: Tile[], { tabs, front }: Pick<Layout, "tabs" | "front">): Slot[] {
  const out: Slot[] = [];
  const done = new Set<string>();
  for (const t of tiles) {
    if (done.has(t.key)) continue;
    const group = tabs.find((g) => g.includes(t.key)) ?? [t.key];
    const its = group.flatMap((k) => tiles.find((x) => x.key === k && !done.has(k)) ?? []);
    for (const x of its) done.add(x.key);
    out.push({ key: its.find((x) => front.includes(x.key))?.key ?? its[0]?.key ?? t.key, tiles: its });
  }
  return out;
}

/** The arrangement with this tile in front of those it shares its place with. */
export function inFront(l: Layout, key: string): Layout {
  const group = l.tabs.find((g) => g.includes(key));
  if (!group || (group.find((k) => l.front.includes(k)) ?? group[0]) === key) return l;
  return { ...l, front: [...l.front.filter((k) => !group.includes(k)), key].slice(-50) };
}

/** `key` as the last tab where `by` is, in front. */
export function asTab(l: Layout, by: string, key: string): Layout {
  if (by === key) return l;
  const rest = l.tabs.map((g) => g.filter((k) => k !== key));
  const at = rest.findIndex((g) => g.includes(by));
  const tabs = at < 0 ? [...rest, [by, key]] : rest.map((g, i) => (i === at ? [...g, key] : g));
  return inFront({ ...l, tabs: tabs.filter((g) => g.length > 1) }, key);
}

/** `to` in the place of `from`, whose work it goes on with. `tiles` are all
 *  of them, as they are shown. */
export function inPlaceOf(l: Layout, tiles: Tile[], from: string, to: string): Layout {
  const swap = (keys: string[]) => keys.map((k) => (k === from ? to : k));
  const at = tiles.findIndex((t) => t.key === from);
  // One that nobody moved is where it is because of those before it.
  const order = l.order.includes(from) || at < 0 ? l.order : tiles.slice(0, at + 1).map((t) => t.key);
  return { ...l, order: swap(order), tabs: l.tabs.map(swap), front: swap(l.front) };
}

/** The arrangement after a tile was let go: `whole` moves all tabs of its
 *  place. It becomes a tab of what it was let go on, or takes its place. A
 *  tab let go on its own place gets one beside it. */
export function dropped(
  l: Layout,
  slots: Slot[],
  from: { key: string; whole: boolean },
  to: { key: string; tab: boolean },
): Layout {
  const all = slots.map((s) => s.tiles.map((t) => t.key));
  const a = all.findIndex((g) => g.includes(from.key));
  const b = all.findIndex((g) => g.includes(to.key));
  const group = all[a];
  if (!group || b < 0) return l;
  if (a === b && (from.whole || to.tab || group.length < 2)) return l;
  const moved = from.whole ? group : [from.key];
  let left = all.map((g, i) => (i === a ? g.filter((k) => !moved.includes(k)) : g));
  if (to.tab) left = left.map((g, i) => (i === b ? [...g, ...moved] : g));
  else if (a === b) left.splice(b + 1, 0, moved);
  else {
    left = left.filter((g) => g.length > 0);
    left.splice(b, 0, moved);
  }
  const next = { ...l, order: left.flat(), tabs: left.filter((g) => g.length > 1) };
  return to.tab ? inFront(next, from.key) : next;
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
