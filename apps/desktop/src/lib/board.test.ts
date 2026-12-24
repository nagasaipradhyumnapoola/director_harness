import { expect, it } from "vitest";
import { beside, laid } from "./board";

it("lays every card out", () => {
  const card = (id: string, column: string) => ({ id, title: id, column });
  const all = laid(["Todo", "Done"], [card("1", "Done"), card("2", ""), card("3", "Done")]);
  expect(all.map((c) => [c.name, c.cards.map((x) => x.id)])).toEqual([
    ["", ["2"]],
    ["Todo", []],
    ["Done", ["1", "3"]],
  ]);
});

it("knows the column beside", () => {
  const all = ["a", "b"];
  expect(beside(all, "a", 1)).toBe("b");
  expect(beside(all, "a", -1)).toBeNull();
  expect(beside(all, "b", 1)).toBeNull();
  expect(beside(all, "x", 1)).toBeNull();
});
