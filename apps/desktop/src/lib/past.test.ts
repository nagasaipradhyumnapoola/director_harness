import { expect, it } from "vitest";
import { type Row, grouped, has } from "./past";

const row = (key: string, more: Partial<Row>): Row => ({
  key,
  title: key,
  agent: "Codex",
  folder: "/a",
  project: null,
  at: null,
  ...more,
});

it("groups past conversations, the newest first", () => {
  const shop = { id: "1", name: "shop" };
  const rows = [
    row("old", { at: "2026-01-01T00:00:00Z", project: shop }),
    row("undated", {}),
    row("new", { at: "2026-03-01T00:00:00Z", agent: "Claude Code", folder: "/b" }),
    row("middle", { at: "2026-02-01T00:00:00Z", project: shop }),
    // Another project of the same name.
    row("twin", { at: "2026-01-15T00:00:00Z", project: { id: "2", name: "shop" } }),
  ];
  const as = (by: Parameters<typeof grouped>[1]) => grouped(rows, by).map((g) => [g.name, g.rows.map((r) => r.key)]);
  expect(as("")).toEqual([["", ["new", "middle", "twin", "old", "undated"]]]);
  expect(as("project")).toEqual([
    ["In no project", ["new", "undated"]],
    ["shop", ["middle", "old"]],
    ["shop", ["twin"]],
  ]);
  expect(as("agent").map(([n]) => n)).toEqual(["Claude Code", "Codex"]);
  expect(as("folder").map(([n]) => n)).toEqual(["/b", "/a"]);
});

it("finds by every word", () => {
  const r = row("x", { title: "Fix the parser", folder: "/work/Shop" });
  expect(has(r, "shop PARSER")).toBe(true);
  expect(has(r, "shop lexer")).toBe(false);
});
