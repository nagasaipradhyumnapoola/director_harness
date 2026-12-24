import { expect, it } from "vitest";
import { inside, readBox } from "./floating";
import { readLayout, tilesOf, withoutFloating } from "./grid";
import { lineKey } from "./keyboard";
import { appKey } from "./keys";

const win = { width: 1000, height: 700 };

it("keeps the floating terminal inside the window", () => {
  expect(inside(readBox(null), win)).toEqual({ x: 264, y: 304, width: 720, height: 380 });
  expect(inside({ x: -50, y: 9, width: 5000, height: 10 }, win)).toEqual({ x: 16, y: 16, width: 968, height: 160 });
  // A window smaller than it can be: its top left stays in reach.
  expect(inside(readBox("{}"), { width: 200, height: 100 })).toMatchObject({ x: 16, y: 16 });
  expect(readBox('{"x":1}')).toEqual(readBox("nonsense"));
});

it("shows a terminal either floating or in the grid", () => {
  const t = { id: "a", owner: "p", title: "PowerShell", kind: "shell", running: true } as never;
  const all = tilesOf([t], [], [], []);
  const floats = readLayout('{"floating":"terminal:a"}').floating;
  expect(all.some((x) => x.key === floats)).toBe(true);
  expect(withoutFloating(all, floats).some((x) => x.key === floats)).toBe(false);
  expect(withoutFloating(all, undefined)).toEqual(all);
  expect(readLayout('{"floating":3}').floating).toBeUndefined();
});

const press = (key: string, more = {}) => ({
  type: "keydown",
  key,
  code: key === "`" ? "Backquote" : key,
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  ...more,
});

it("opens with Ctrl+`, also from a terminal", () => {
  expect(appKey(press("`", { ctrlKey: true }) as never, true)).toEqual({ do: "float" });
  // Of another layout, where that key is somewhere else.
  expect(appKey(press("ö", { ctrlKey: true, code: "Backquote" }) as never, false)).toEqual({ do: "float" });
  expect(appKey(press("`", { metaKey: true }) as never, true)).toBeNull();
});

it("edits a line with the keys of the system", () => {
  const mac = { mac: true, posix: true };
  expect(lineKey(press("ArrowLeft", { metaKey: true }) as never, mac)).toBe("\x01");
  expect(lineKey(press("Backspace", { metaKey: true }) as never, mac)).toBe("\x15");
  expect(lineKey(press("Delete", { altKey: true }) as never, mac)).toBe("\x1bd");
  expect(lineKey(press("Backspace", { ctrlKey: true }) as never, { mac: false, posix: true })).toBe("\x1b\x7f");
  // Windows shells know these keys themselves.
  expect(lineKey(press("Backspace", { ctrlKey: true }) as never, { mac: false, posix: false })).toBeNull();
  expect(lineKey(press("Backspace") as never, mac)).toBeNull();
  expect(lineKey(press("ArrowLeft", { metaKey: true, shiftKey: true }) as never, mac)).toBeNull();
});
