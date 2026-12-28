import { describe, expect, it } from "vitest";
import type { Lane, RunInfo, TerminalInfo, WorkMachine } from "./api";
import type { WebTab } from "./browser";
import type { ChatHead } from "./chat";
import {
  EMPTY,
  type Layout,
  arranged,
  readLayouts,
  withLayout,
  asTab,
  dropped,
  inPlaceOf,
  filesOf,
  pagesOf,
  pagesTogether,
  inFront,
  slotsOf,
  alongside,
  LEAST,
  type Tile,
  arrange,
  drag,
  goesAlong,
  parts,
  place,
  readLayout,
  rowsOf,
  tileLook,
  tileTitle,
  tilesOf,
  readSpot,
} from "./grid";

const terminal = (id: string, more: Partial<TerminalInfo> = {}): TerminalInfo => ({
  id,
  owner: "p",
  title: "Claude Code",
  kind: "agent",
  started_at: "2026-12-23T10:00:00Z",
  running: true,
  exit_code: null,
  memory_limit: null,
  here: true,
  ...more,
});
const web = (id: string, place: string | null = null) =>
  pagesOf([{ id, place, title: "", url: "http://localhost:1/", asleep: false } as WebTab])[0]!;

describe("pages of the web in the grid", () => {
  it("come as tabs beside those of the same workspace, in front", () => {
    const l = pagesTogether(EMPTY, [web("t1"), web("t2", "fix"), web("t3")]);
    expect(l.tabs).toEqual([["web:t1", "web:t3"]]);
    expect(l.front).toEqual(["web:t3"]);
    expect(pagesTogether(EMPTY, [web("t1"), web("t2", "fix")])).toBe(EMPTY);
  });
  it("stay where the user put them", () => {
    const apart = { ...EMPTY, order: ["web:t1", "web:t3"] };
    expect(pagesTogether(apart, [web("t1"), web("t3")])).toBe(apart);
    // One more joins the first of them.
    expect(pagesTogether(apart, [web("t1"), web("t3"), web("t4")]).tabs).toEqual([["web:t1", "web:t4"]]);
  });
});

const run = (id: string, more: Partial<RunInfo> = {}): RunInfo => ({
  id,
  project: "p",
  task: "do it",
  pid: 1,
  log: "",
  what: "task",
  started_at: `2026-12-23T10:00:0${id}Z`,
  status: "exited",
  exit_code: 0,
  ...more,
});
const lane = (name: string, files: string[] = []): Lane => ({
  name,
  path: "",
  branch: name,
  ahead: 0,
  behind: 0,
  files,
  unsaved: false,
  clash: [],
  meets: [],
});
const chat = (id: string, more: Partial<ChatHead> = {}): ChatHead => ({
  id,
  agent: "claude",
  name: "Claude Code",
  owner: "p",
  place: null,
  folder: "/work",
  permissions: "ask",
  title: null,
  status: "idle",
  stopping: false,
  problem: null,
  logins: [],
  settings: [],
  commands: [],
  plan: [],
  paused: false,
  used: null,
  size: null,
  cost: null,
  can: { images: false, resume: true, fork: false },
  asks: [],
  session: null,
  at: 1,
  done_at: null,
  limited: null,
  ...more,
});
const keys = (t: Tile[]) => t.map((x) => x.key);

describe("tiles", () => {
  it("has chats for the workspaces they are in", () => {
    const old = run("1", { place: "claude-1" });
    const all = tilesOf([], [old], [lane("claude-1", ["a"])], [], [chat("a", { place: "claude-1" }), chat("b", { title: "Fix it" })]);
    expect(keys(all)).toEqual(["orchestrator", "rsi", "chat:a", "chat:b"]);
    expect(all.slice(2).map(tileTitle)).toEqual(["Claude Code", "Fix it"]);
    const landing = { landings: { "claude-1": { phase: "asked" as const, detail: "", at: "" } }, lanes: [] };
    expect(tileLook(all[2]!, landing).verb).toBe("Settling a collision");
    expect(tileLook(all[3]!, landing).verb).toBe("Ready");
  });

  it("has the Orchestrator and RSI beside every agent", () => {
    const all = tilesOf(
      [terminal("a", { place: "claude-1" })],
      [run("1", { place: "task-1" })],
      [lane("claude-1"), lane("task-1")],
      [],
    );
    expect(keys(all)).toEqual(["orchestrator", "rsi", "terminal:a", "run:task-1"]);
  });
  it("shows the terminals that came with a workspace until they and it are gone", () => {
    const team = [
      terminal("l", { kind: "agent", title: "Claude Code", place: "claude-1", team: true }),
      terminal("m", { kind: "agent", title: "tester", place: "claude-1", lead: "l" }),
    ];
    const its = tilesOf(team, [], [lane("claude-1")], []).slice(2);
    // One tile has the workspace, so its work lands from one place.
    expect(its.map((t) => [t.key, t.place])).toEqual([
      ["terminal:l", "claude-1"],
      ["terminal:m", undefined],
    ]);
    const beside = (running: boolean) => [
      terminal("s", { kind: "beside", title: "Server", place: "claude-1", running }),
    ];
    const [, , shown] = tilesOf(beside(true), [], [lane("claude-1")], []);
    expect(shown && tileTitle(shown)).toBe("Server, claude-1");
    expect(keys(tilesOf(beside(false), [], [lane("claude-1")], []))).toContain("terminal:s");
    expect(keys(tilesOf(beside(false), [], [], []))).toEqual(["orchestrator", "rsi"]);
  });
  it("drops a run that is over once its workspace went, but not one at work", () => {
    const runs = [run("1", { place: "task-1" }), run("2", { place: "task-2", status: "running" }), run("3")];
    expect(keys(tilesOf([], runs, [], [])).slice(2)).toEqual(["run:task-2", "run:3"]);
  });
  it("shows a workspace once: by who is in it, or by itself", () => {
    const lanes = [lane("claude-1", ["a"]), lane("task-1"), lane("left-1", ["b"])];
    const all = tilesOf(
      [terminal("a", { place: "claude-1" })],
      [run("1", { place: "task-1" }), run("2", { place: "task-1" }), run("3", { what: "rsi" })],
      lanes,
      [],
    );
    expect(keys(all).slice(2)).toEqual(["terminal:a", "run:task-1", "work:left-1"]);
    expect(all[3]?.kind === "run" && all[3].run.id).toBe("2");
  });
  it("keeps work of a run that was put away, and a bot only while it works", () => {
    const lanes = [lane("task-1", ["a"]), lane("bot-scout")];
    const put = tilesOf([], [run("1", { place: "task-1" })], lanes, ["1"]);
    expect(keys(put).slice(2)).toEqual(["work:task-1"]);
    const bot = run("2", { place: "bot-scout", status: "running", what: "bot" });
    const over = run("3", { what: "bot" });
    expect(keys(tilesOf([], [bot, over], lanes, ["1", "2"])).slice(2)).toEqual(["run:bot-scout", "work:task-1"]);
  });
  it("says of a finished run how it ended, not how its program exited", () => {
    const verb = (more: Partial<RunInfo>) =>
      tileLook({ key: "r", kind: "run", run: run("1", { status: "exited", exit_code: 1, ...more }) }, { lanes: [], landings: {} }).verb;
    expect(verb({ end: "COMPLETED_WITH_LIMITATIONS" })).toBe("Done, unproven");
    expect(verb({ end: "FAILED" })).toBe("Did not work out");
    expect(verb({ end: "BLOCKED" })).toBe("Needs you");
    expect(verb({ end: "VERIFIED", exit_code: 0 })).toBe("Done");
    expect(verb({})).toBe("Ended early");
  });
  it("lets only an empty workspace Octopus named go with its agent", () => {
    expect(goesAlong(lane("claude-2"))).toBe(true);
    expect(goesAlong(lane("claude-2", ["a"]))).toBe(false);
    expect(goesAlong(lane("mine"))).toBe(false);
    expect(goesAlong({ ...lane("claude-2"), trouble: "not there" })).toBe(false);
  });
  it("says who needs the user", () => {
    const none = { lanes: [], landings: {} };
    const t = terminal("a", { attention: { at: "", text: "Allow?" }, place: "w" });
    expect(tileLook({ key: "t", kind: "terminal", terminal: t, place: "w" }, none).verb).toBe("Needs you");
    const said = (stage: "working" | "done") =>
      tileLook({ key: "t", kind: "terminal", terminal: terminal("a", { kind: "agent", stage }) }, none).verb;
    expect([said("working"), said("done")]).toEqual(["Working", "Your turn"]);
    const asleep = terminal("a", { kind: "agent", asleep: true, running: false, exit_code: 1 });
    expect(tileLook({ key: "t", kind: "terminal", terminal: asleep }, none)).toEqual({ tone: "idle", verb: "Asleep" });
    const step = { phase: "asked" as const, detail: "", at: "" };
    expect(tileLook({ key: "t", kind: "terminal", terminal: t, place: "w" }, { lanes: [], landings: { w: step } }).tone).toBe(
      "shipping",
    );
  });
});

describe("layout", () => {
  it("fits the window and spreads what is left", () => {
    expect(rowsOf(2, 1200, 0)).toEqual([2]);
    expect(rowsOf(5, 1200, 0)).toEqual([2, 3]);
    expect(rowsOf(4, 1200, 0)).toEqual([2, 2]);
    expect(rowsOf(7, 1500, 4)).toEqual([3, 4]);
    expect(rowsOf(3, 500, 0)).toEqual([1, 1, 1]);
    for (let n = 1; n < 20; n++) {
      for (const c of [0, 1, 2, 3, 4]) {
        const r = rowsOf(n, 2000, c);
        expect(r.reduce((a, b) => a + b, 0)).toBe(n);
        expect(Math.min(...r)).toBeGreaterThan(0);
      }
    }
  });
  it("shows seven agents on one page: the Orchestrator, RSI and five more", () => {
    const five = ["a", "b", "c", "d", "e"].map((id) => terminal(id, { place: `claude-${id}` }));
    const all = tilesOf(five, [], [], []);
    expect(all).toHaveLength(7);
    expect(all.filter((t) => t.kind === "orchestrator")).toHaveLength(1);
    expect(all.filter((t) => t.kind === "rsi")).toHaveLength(1);
    // The app's window as it opens, without the sidebar and the top bar.
    const page = { width: 1320 - 224, height: 840 - 48 };
    const rows = rowsOf(all.length, page.width, 0, page.height);
    expect(rows).toEqual([2, 2, 3]);
    expect(rows.length * LEAST.height).toBeLessThanOrEqual(page.height);
    // A low, wide window puts more side by side instead of scrolling.
    expect(rowsOf(7, 1400, 0, 500)).toEqual([3, 4]);
  });
  it("covers the whole space without overlap", () => {
    const { tiles, lines } = place([2, 3], [[0.7, 0.3]], []);
    expect(tiles).toHaveLength(5);
    expect(tiles.reduce((a, t) => a + t.width * t.height, 0)).toBeCloseTo(1);
    expect(lines.filter((l) => l.way === "row")).toHaveLength(1);
    expect(lines.filter((l) => l.way === "column")).toHaveLength(3);
  });
  it("moves a line without squeezing a tile away", () => {
    expect(drag([0.5, 0.5], 0, 0.1, 0.2)).toEqual([0.6, 0.4]);
    expect(drag([0.5, 0.5], 0, 0.9, 0.2)[1]).toBeCloseTo(0.2);
    expect(drag([0.5, 0.5], 1, 0.1, 0.2)).toEqual([0.5, 0.5]);
    expect(parts([1, 2, 3], 2)).toEqual([0.5, 0.5]);
  });
  it("keeps the user's order, new ones last", () => {
    const all = tilesOf([terminal("a"), terminal("b")], [], [], []);
    expect(keys(arrange(all, ["terminal:b", "gone", "orchestrator"]))).toEqual([
      "terminal:b",
      "orchestrator",
      "rsi",
      "terminal:a",
    ]);
  });
  it("starts over from a layout it cannot read", () => {
    expect(readLayout("{")).toEqual(readLayout(null));
    expect(readLayout('{"columns":9,"order":[1,"a"],"widths":[["x",0.5]]}')).toMatchObject({
      columns: 0,
      order: ["a"],
      widths: [[0.5]],
    });
  });
});

it("comes back to where the user was, if that is still a view", () => {
  const tabs = ["agents", "files"];
  const was = { tab: "files", active: "rsi", big: null };
  expect(readSpot(JSON.stringify(was), tabs)).toEqual(was);
  for (const bad of [null, "", "null", "[]", '{"tab":"gone","active":3}'])
    expect(readSpot(bad, tabs)).toEqual({ tab: "agents", active: null, big: null });
});

it("a task over several projects knows who leads it", () => {
  const lane = {
    together: { name: "pay-1", members: [{ repo: "/a", folder: "app", project: "a", name: "App" }, { repo: "/b", folder: "api", project: "b" }] },
  } as unknown as Lane;
  expect(alongside(lane, "a")).toEqual({ leads: true, others: [{ id: "b", name: "api" }], lead: { id: "a", name: "App" } });
  expect(alongside(lane, "b").leads).toBe(false);
  expect(alongside(undefined, "a")).toEqual({ leads: true, others: [], lead: undefined });
});

describe("tiles that share a place", () => {
  const tiles = filesOf(["a", "b", "c", "d"]);
  const k = (...names: string[]) => names.map((n) => `file:${n}`);
  const look = (l: Layout) => slotsOf(tiles, l).map((s) => `${s.tiles.map((t) => t.key.slice(5)).join("")}:${s.key.slice(5)}`);
  const drop = (l: Layout, key: string, whole: boolean, to: string, tab: boolean) =>
    dropped(l, slotsOf(tiles, l), { key: `file:${key}`, whole }, { key: `file:${to}`, tab });

  it("has one in front", () => {
    const l = { ...EMPTY, tabs: [k("a", "c")] };
    expect(look(l)).toEqual(["ac:a", "b:b", "d:d"]);
    expect(look(inFront(l, "file:c"))).toEqual(["ac:c", "b:b", "d:d"]);
    expect(inFront(l, "file:a")).toBe(l);
    expect(inFront(l, "file:b")).toBe(l);
    // One that is gone leaves the others.
    expect(slotsOf(tiles.slice(1), inFront(l, "file:a")).map((s) => s.key)).toEqual(k("b", "c", "d"));
  });

  it("takes in what is let go on its top", () => {
    const l = drop(EMPTY, "d", true, "b", true);
    expect(look(l)).toEqual(["a:a", "bd:d", "c:c"]);
    expect(look(drop(l, "b", true, "a", true))).toEqual(["abd:b", "c:c"]);
    expect(look(asTab(l, "file:b", "file:c"))).toEqual(["a:a", "bdc:c"]);
  });

  it("gives its place to what goes on with it", () => {
    const next = [...tiles, tiles[0]!];
    const see = (l: Layout) => {
      const x = inPlaceOf(l, arrange(tiles, l.order), "file:b", "file:x");
      const all = next.map((t, i) => (i === tiles.length ? { ...t, key: "file:x" } : t)).filter((t) => t.key !== "file:b");
      return slotsOf(arrange(all as Tile[], x.order), x).map((s) => `${s.tiles.map((t) => t.key.slice(5)).join("")}:${s.key.slice(5)}`);
    };
    const [first, ...rest] = tiles.map((t) => t.key.slice(5)).filter((k) => k !== "b");
    // Nobody moved it, and still it stays where it is.
    expect(see(EMPTY)).toEqual([`${first}:${first}`, "x:x", ...rest.map((k) => `${k}:${k}`)]);
    const l = { ...EMPTY, order: k("c", "b", "a"), tabs: [k("b", "a")], front: k("b") };
    expect(see(l).slice(0, 2)).toEqual(["c:c", "xa:x"]);
  });

  it("moves whole, and gives one tab away", () => {
    const l = { ...EMPTY, order: k("a", "b", "c", "d"), tabs: [k("a", "b")] };
    const now = (x: Layout) => slotsOf(x.order.flatMap((o) => tiles.find((t) => t.key === o) ?? []), x);
    const names = (x: Layout) => now(x).map((s) => s.tiles.map((t) => t.key.slice(5)).join(""));
    expect(names(drop(l, "a", true, "d", false))).toEqual(["c", "d", "ab"]);
    expect(names(drop(l, "b", false, "d", false))).toEqual(["a", "c", "b", "d"]);
    expect(names(drop(l, "a", false, "a", false))).toEqual(["b", "a", "c", "d"]);
    expect(drop(l, "a", true, "b", false)).toBe(l);
    expect(drop(l, "c", true, "c", true)).toBe(l);
  });

  it("is read as it was kept", () => {
    const l = drop({ ...EMPTY, files: ["a"] }, "a", true, "b", true);
    expect(readLayout(JSON.stringify(l))).toEqual({ ...l, floating: undefined });
    expect(readLayout('{"tabs":[["a"],3,["a","b"]],"front":"x"}')).toMatchObject({ tabs: [["a", "b"]], front: [] });
  });
});

describe("a machine of its own", () => {
  const machine = (workspace: string, phase: WorkMachine["phase"]): WorkMachine => ({
    workspace,
    host: `shop-${workspace}`,
    recipe: { name: "sandbox" },
    phase,
  });

  it("shows how it is while nobody can work there", () => {
    const [, , tile] = tilesOf([], [], [lane("claude-1")], [], [], [machine("claude-1", "creating")]);
    const look = (phase: WorkMachine["phase"]) =>
      tileLook(tile!, { lanes: [lane("claude-1")], landings: {}, machines: [machine("claude-1", phase)] }).verb;
    expect([look("creating"), look("suspended"), look("failed")]).toEqual([
      "Making its machine",
      "Suspended",
      "Machine trouble",
    ]);
    expect(look("ready")).toBe("Empty");
  });

  it("stays in sight when its workspace is gone", () => {
    const all = tilesOf([], [], [lane("a")], [], [], [machine("a", "ready"), machine("b", "failed")]);
    expect(all.slice(2).map((x) => x.key)).toEqual(["work:a", "work:b"]);
  });
});

describe("arrangements with a name", () => {
  const mine: Layout = { ...EMPTY, columns: 2, widths: [[0.7, 0.3]], order: ["b", "a"], hidden: ["c"], floating: "a", files: ["x.ts"] };

  it("are kept by name, without what is of the moment", () => {
    const one = withLayout([], { name: "Wide", project: "p", layout: mine });
    expect(one[0]!.layout).toMatchObject({ columns: 2, hidden: [], floating: undefined });
    const two = withLayout(withLayout(one, { name: "Few", project: "p", layout: EMPTY }), { name: "Wide", project: "q", layout: EMPTY });
    expect(two.map((l) => [l.name, l.project])).toEqual([["Few", "p"], ["Wide", "q"]]);
    expect(readLayouts(JSON.stringify(one))).toMatchObject([{ name: "Wide", project: "p", layout: { order: ["b", "a"] } }]);
    expect(readLayouts("not json")).toEqual([]);
    expect(readLayouts('[null, {"name": ""}, {"name": "x"}]')).toEqual([]);
  });

  it("place who is there only in their own project, and close no file", () => {
    const saved = { name: "Wide", project: "p", layout: mine };
    const now: Layout = { ...EMPTY, order: ["z"], hidden: ["y"], files: ["y.ts"] };
    expect(arranged(now, saved, "q")).toEqual({ ...now, columns: 2, widths: [[0.7, 0.3]] });
    expect(arranged(now, saved, "p")).toMatchObject({ columns: 2, order: ["b", "a"], hidden: ["y"], files: ["x.ts", "y.ts"] });
  });
});
