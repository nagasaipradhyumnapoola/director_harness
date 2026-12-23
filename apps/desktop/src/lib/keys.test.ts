import { expect, it } from "vitest";
import { appKey } from "./keys";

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
});

it("goes to a tile by its number", () => {
  expect(appKey(press("3", { altKey: true }), true)).toEqual({ do: "tile", n: 3 });
  expect(appKey(press("3"), false)).toBeNull();
  expect(appKey({ ...press("3", { altKey: true }), type: "keyup" }, true)).toBeNull();
});
