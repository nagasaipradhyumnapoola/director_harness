import { describe, expect, it } from "vitest";
import { definition, definitions, mention, parts, related, schemaOf, Trail } from "./code";

describe("where a name is defined", () => {
  const is = (name: string, line: string) => new RegExp(definition(name)).test(line);
  it.each([
    ["go", "pub(crate) fn go(x: u8) {"],
    ["go", "async fn go() -> u8 {"],
    ["LIMIT", "const LIMIT: u8 = 3;"],
    ["say", "macro_rules! say {"],
    ["Go", "func (s *Server) Go(ctx context.Context) error {"],
    ["go", "def go(self):"],
    ["Files", "export default class Files extends View {"],
    ["go", "export async function go(a: string) {"],
    ["go", "const go = (a: string) => a;"],
    ["load", "private async load(path: string) {"],
    ["main", "int main(int argc, char **argv) {"],
    ["build", "build() {"],
    ["Kind", "enum class Kind { A }"],
  ])("%s in %s", (name, line) => expect(is(name, line)).toBe(true));
  it.each([
    ["go", "  go(1);"],
    ["go", "return go;"],
    ["go", "fn going() {"],
    ["go", "x.go = 1"],
    ["go", "let a = go;"],
  ])("%s not in %s", (name, line) => expect(is(name, line)).toBe(false));
  it("is in a file it can mean, the nearest first", () => {
    const found = [
      { path: "b/far.ts", line: 1, text: "function go() {" },
      { path: "a/near.tsx", line: 2, text: "function go() {" },
      { path: "a/near.tsx", line: 3, text: "function GO() {" },
      { path: "a/near.py", line: 4, text: "def go():" },
      { path: "a/it.ts", line: 5, text: "const go = 1;" },
    ];
    expect(definitions(found, "go", "a/it.ts").map((f) => f.line)).toEqual([5, 2, 1]);
  });
  it("knows which languages go together", () => {
    expect(related("a.ts", "b/c.jsx")).toBe(true);
    expect(related("a.rs", "a.ts")).toBe(false);
    expect(related("Makefile", "Dockerfile")).toBe(true);
  });
  it("is mentioned as a whole word", () => {
    const m = (line: string) => new RegExp(mention("$a")).test(line);
    expect([m("f($a)"), m("$a"), m("$ab"), m("b$a")]).toEqual([true, true, false, false]);
  });
});

it("tells what a file defines", () => {
  const text = "use x;\npub struct A {\n  let inner = 1;\n}\nimpl A {\n    pub fn go() {}\n}\nconst B: u8 = 1;\nrun() {\n}\n";
  expect(parts(text)).toEqual([
    { name: "A", kind: "struct", line: 2, deep: 0 },
    { name: "go", kind: "fn", line: 6, deep: 4 },
    { name: "B", kind: "const", line: 8, deep: 0 },
    { name: "run", kind: "function", line: 9, deep: 0 },
  ]);
});

it("reads which schema a file names", () => {
  expect(schemaOf('// a\n{ "a": 1, "$schema": "https://x.example/s" }')).toBe("https://x.example/s");
  expect(schemaOf('{"a": 1}')).toBeNull();
  expect(schemaOf('["$schema"]')).toBeNull();
});

it("goes back and forward", () => {
  const t = new Trail<number>(2);
  t.leave(1);
  t.leave(2);
  t.leave(3);
  expect(t.back(4)).toBe(3);
  expect(t.back(3)).toBe(2);
  expect(t.back(2)).toBeUndefined();
  expect(t.forward(2)).toBe(3);
  t.leave(3);
  expect(t.can).toEqual({ back: true, forward: false });
});
