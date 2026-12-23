import { describe, expect, it } from "vitest";
import type { Lane, RunInfo, TerminalInfo } from "./api";
import {
  alongside,
  LEAST,
  type Tile,
  arrange,
  drag,
  goesAlong,
  move,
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
const keys = (t: Tile[]) => t.map((x) => x.key);

describe("tiles", () => {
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
  it("lets only an empty workspace Director named go with its agent", () => {
    expect(goesAlong(lane("claude-2"))).toBe(true);
    expect(goesAlong(lane("claude-2", ["a"]))).toBe(false);
    expect(goesAlong(lane("mine"))).toBe(false);
    expect(goesAlong({ ...lane("claude-2"), trouble: "not there" })).toBe(false);
  });
  it("says who needs the user", () => {
    const none = { lanes: [], landings: {} };
    const t = terminal("a", { attention: { at: "", text: "Allow?" }, place: "w" });
    expect(tileLook({ key: "t", kind: "terminal", terminal: t, place: "w" }, none).verb).toBe("Needs you");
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
    expect(move(["a", "b", "c"], "a", "c")).toEqual(["b", "c", "a"]);
    expect(move(["a", "b", "c"], "c", "a")).toEqual(["c", "a", "b"]);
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
