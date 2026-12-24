import { expect, it } from "vitest";
import { MAIN, freeName, moved, nameOf, ownKey, readWindows, titleFor, wholeOf, windowOf, without } from "./windows";

const a = { key: "terminal:1", place: "blue" };
const b = { key: "terminal:2" };

it("has each tile in one window", () => {
  const one = moved({}, "p", a, "work-1");
  expect(windowOf(one, "p", a)).toBe("work-1");
  expect(windowOf(one, "p", b)).toBe(MAIN);
  // One of another project may have the same key.
  expect(windowOf(one, "q", a)).toBe(MAIN);
  // The next agent in that workspace, and what is left of the first.
  expect(windowOf(one, "p", { key: "terminal:9", place: "blue" })).toBe("work-1");
  expect(windowOf(one, "p", { key: "work:blue", place: "blue" })).toBe("work-1");
  const two = moved(moved(one, "p", b, "work-1"), "p", a, "work-2");
  expect(windowOf(two, "p", a)).toBe("work-2");
  expect(windowOf(two, "p", b)).toBe("work-1");
  // A window that has nothing left is gone.
  expect(moved(two, "p", b, MAIN)).toEqual({ "work-2": { project: "p", whole: false, tiles: ["terminal:1", "work:blue"] } });
});

it("is called by what is in it, and never by more than three things", () => {
  expect(titleFor(["Orchestrator"], "shop")).toBe("Orchestrator, shop");
  expect(titleFor(["a", "b", "c", "d"], "shop")).toBe("a, b, c, shop");
  expect(titleFor([], "shop")).toBe("shop");
});

it("has a whole project in one, but for tiles that are in another", () => {
  const all = moved({ "work-1": { project: "p", whole: true, tiles: [] } }, "p", a, "work-2");
  expect(wholeOf(all, "p")).toBe("work-1");
  expect(wholeOf(all, "q")).toBeNull();
  expect(windowOf(all, "p", b)).toBe("work-1");
  expect(windowOf(all, "p", a)).toBe("work-2");
  expect(windowOf(without(all, "work-2"), "p", a)).toBe("work-1");
  expect(windowOf(without(all, "work-1"), "p", b)).toBe(MAIN);
});

it("reads only what can be a window", () => {
  expect(readWindows("no")).toEqual({});
  expect(readWindows("null")).toEqual({});
  const good = { project: "p", whole: false, tiles: ["x"] };
  const all = { "work-1": good, "work-10": good, main: good, "work-2": { project: "p", tiles: [] }, "work-3": null };
  expect(readWindows(JSON.stringify(all))).toEqual({ "work-1": good });
  expect(freeName({ "work-1": good })).toBe("work-2");
  expect(freeName(Object.fromEntries([1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => [`work-${n}`, good])))).toBeNull();
});

it("knows which window it is by its address", () => {
  expect(nameOf("?window=work-3")).toBe("work-3");
  expect(nameOf("?window=island")).toBe(MAIN);
  expect(nameOf("")).toBe(MAIN);
  expect(ownKey("k", MAIN)).toBe("k");
  expect(ownKey("k", "work-1")).toBe("k@work-1");
});
