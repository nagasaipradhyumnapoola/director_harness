import { expect, it } from "vitest";
import { appKey, chord, keysOf, readOwn, refused } from "./keys";

const press = (key: string, more = {}) => ({
  type: "keydown",
  key,
  code: /\d/.test(key) ? `Digit${key}` : `Key${key.toUpperCase()}`,
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  ...more,
});

it("leaves a shell its own keys", () => {
  expect(appKey(press("k", { ctrlKey: true }), false)).toEqual({ do: "palette" });
  expect(appKey(press("k", { ctrlKey: true }), true)).toBeNull();
  expect(appKey(press("p", { ctrlKey: true }), true)).toBeNull();
  expect(appKey(press("p", { ctrlKey: true }), false)).toEqual({ do: "files" });
  expect(appKey(press("P", { ctrlKey: true, shiftKey: true }), true)).toEqual({ do: "palette" });
  expect(appKey(press("k", { metaKey: true }), true)).toEqual({ do: "palette" });
  expect(appKey(press("c", { ctrlKey: true, shiftKey: true }), true)).toBeNull();
  // One more chat, also from a terminal.
  expect(appKey(press("O", { ctrlKey: true, shiftKey: true }), true)).toEqual({ do: "chat" });
  expect(appKey(press("o", { ctrlKey: true }), false)).toBeNull();
});

it("takes the keys the user chose, and no others that are in use", () => {
  const own = readOwn(JSON.stringify({ new: "Alt N", inbox: "", other: "Ctrl J", files: 3 }));
  expect(own).toEqual({ new: "Alt N", inbox: "" });
  expect(readOwn("{")).toEqual({});
  expect(appKey(press("ñ", { altKey: true, code: "KeyN" }), true, own)).toEqual({ do: "new" });
  expect(appKey(press("N", { ctrlKey: true, shiftKey: true }), false, own)).toBeNull();
  expect(appKey(press("I", { ctrlKey: true, shiftKey: true }), false, own)).toBeNull();
  expect(appKey(press(",", { ctrlKey: true, code: "Comma" }), true, own)).toEqual({ do: "settings" });
  expect(keysOf("inbox", own)).toEqual([]);
  expect(refused("inbox", "Alt N", own)).toContain("New agent");
  expect(refused("new", "Alt N", own)).toBeNull();
  expect(refused("inbox", "Ctrl Shift N", own)).toBeNull();
  expect(refused("inbox", "Ctrl C", own)).toContain("text");
  expect(refused("inbox", "Alt 3", own)).toContain("tile");
});

it("leaves a terminal what it can use, when that is wanted", () => {
  const of = (key: string, held: object) => appKey(press(key, held), true, {}, "terminal");
  expect(of("3", { altKey: true })).toBeNull();
  expect(of(",", { ctrlKey: true, code: "Comma" })).toBeNull();
  expect(of("N", { ctrlKey: true, shiftKey: true })).toEqual({ do: "new" });
  expect(appKey(press("3", { altKey: true }), false, {}, "terminal")).toEqual({ do: "tile", n: 3 });
});

it("writes down only keys that do not type", () => {
  expect(chord(press("a"))).toBeNull();
  expect(chord({ ...press("Shift", { shiftKey: true, ctrlKey: true }), code: "ShiftLeft" })).toBeNull();
  expect(chord({ ...press("F9"), code: "F9" })).toBe("F9");
  expect(chord(press("j", { ctrlKey: true, altKey: true }))).toBe("Ctrl Alt J");
});

it("goes to a tile by its number", () => {
  expect(appKey(press("3", { altKey: true }), true)).toEqual({ do: "tile", n: 3 });
  expect(appKey(press("3"), false)).toBeNull();
  expect(appKey({ ...press("3", { altKey: true }), type: "keyup" }, true)).toBeNull();
});
