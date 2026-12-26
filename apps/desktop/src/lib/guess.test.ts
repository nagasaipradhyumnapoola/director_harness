import { expect, test } from "vitest";
import { Guess, type View } from "./guess";

/** A line on another machine that answers when it is told to. */
function far(text = "$ ") {
  const line = [...text];
  const view: View = {
    cols: 20,
    cursor: { x: line.length, y: 3 },
    hidden: false,
    full: false,
    cell: ({ x, y }) => (y === 3 ? (line[x] ?? "") : ""),
  };
  return {
    view,
    says: (s: string) => {
      for (const c of s) line[view.cursor.x++] = c;
    },
  };
}
const text = (g: Guess, when: "slow" | "always" = "always", now = 0) =>
  g
    .shown(when, now)
    .map((p) => p.char)
    .join("");

test("what is typed is shown once the line shows what is typed", () => {
  const g = new Guess();
  const f = far();
  g.typed("l", f.view, 0);
  expect(text(g)).toBe("");
  f.says("l");
  g.drawn(f.view, 200);
  g.typed("s", f.view, 210);
  g.typed(" ", f.view, 220);
  g.typed("-", f.view, 230);
  expect(g.shown("always", 230).map((p) => [p.x, p.char])).toEqual([
    [3, "s"],
    [4, " "],
    [5, "-"],
  ]);
  expect(text(g, "slow", 230)).toBe("s -");
  f.says("s ");
  g.drawn(f.view, 400);
  expect(text(g, "always", 400)).toBe("-");
});

test("a machine that answers fast needs no guess", () => {
  const g = new Guess();
  const f = far();
  g.typed("l", f.view, 0);
  f.says("l");
  g.drawn(f.view, 5);
  g.typed("s", f.view, 10);
  expect(text(g, "slow", 10)).toBe("");
  expect(text(g, "always", 10)).toBe("s");
});

test("a password is never shown", () => {
  const g = new Guess();
  const f = far();
  g.typed("s", f.view, 0);
  f.says("s");
  g.drawn(f.view, 200);
  g.typed("\r", f.view, 210);
  // It asks on the next line, and shows nothing of what comes.
  f.view.cursor = { x: 10, y: 4 };
  g.drawn(f.view, 400);
  for (let at = 1000; at < 9000; at += 100) {
    g.typed("x", f.view, at);
    g.drawn(f.view, at + 50);
    expect(text(g, "always", at + 50)).toBe("");
  }
});

test("a wrong guess goes away, and in the middle of a line there is none", () => {
  const g = new Guess();
  const f = far();
  g.typed("a", f.view, 0);
  f.says("a");
  g.drawn(f.view, 200);
  g.typed("b", f.view, 210);
  expect(text(g, "always", 210)).toBe("b");
  f.says("X");
  g.drawn(f.view, 400);
  expect(text(g, "always", 400)).toBe("");
  const m = far("$ word");
  m.view.cursor = { x: 3, y: 3 };
  g.clear();
  g.typed("a", m.view, 5000);
  expect(text(g, "always", 5000)).toBe("");
});

test("a program that hides the cursor or draws the whole screen is left alone", () => {
  for (const how of ["hidden", "full"] as const) {
    const g = new Guess();
    const f = far();
    g.typed("a", f.view, 0);
    f.says("a");
    g.drawn(f.view, 200);
    g.typed("b", f.view, 210);
    f.view[how] = true;
    g.drawn(f.view, 220);
    g.typed("c", f.view, 5000);
    expect(text(g, "always", 5000)).toBe("");
  }
});
