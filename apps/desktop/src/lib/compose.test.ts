import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Entry } from "./chat";
import {
  holding,
  isGiven,
  named,
  plainName,
  putAside,
  quoted,
  recall,
  saidBefore,
  shownOf,
  speakable,
  stashed,
  takeBack,
} from "./compose";

let n = 0;
const user = (text: string): Entry => ({ n: ++n, rev: 1, kind: "user", text, files: [], images: 0 });
const agent = (text: string): Entry => ({ n: ++n, rev: 1, kind: "agent", text });
const thought = (text: string): Entry => ({ n: ++n, rev: 1, kind: "thought", text });
const tool = (title: string, status: string): Entry => ({
  n: ++n,
  rev: 1,
  kind: "tool",
  id: title,
  title,
  does: "execute",
  status,
  paths: [],
  command: null,
  diffs: [],
  output: "",
});
const texts = (all: Entry[]) => all.map((e) => ("text" in e ? e.text : "title" in e ? e.title : ""));

describe("messages said before", () => {
  const said = saidBefore([user("one"), agent("a"), user("two"), user("two"), user(" "), user("three")]);
  it("are the newest first, and each once in a row", () => expect(said).toEqual(["three", "two", "one"]));
  it("come back one by one, and stop at the oldest", () => {
    expect(recall(said, null, "", 1)).toEqual({ at: 0, text: "three" });
    expect(recall(said, 0, "three", 1)).toEqual({ at: 1, text: "two" });
    expect(recall(said, 2, "one", 1)).toEqual({ at: 2, text: "one" });
    expect(recall(said, 1, "two", -1)).toEqual({ at: 0, text: "three" });
    expect(recall(said, 0, "three", -1)).toEqual({ at: -1, text: "" });
  });
  it("leave the keys alone while something else is typed", () => {
    expect(recall(said, null, "x", 1)).toBeNull();
    expect(recall(said, 0, "three!", 1)).toBeNull();
    expect(recall(said, null, "", -1)).toBeNull();
    expect(recall([], null, "", 1)).toBeNull();
  });
});

describe("messages put aside", () => {
  beforeEach(() => {
    const kept = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => kept.get(k) ?? null,
      setItem: (k: string, v: string) => void kept.set(k, v),
    });
  });
  it("are kept once each, and gone when they are taken back", () => {
    putAside("a");
    putAside("b");
    putAside("a");
    expect(stashed()).toEqual(["a", "b"]);
    takeBack("a");
    expect(stashed()).toEqual(["b"]);
  });
  it("are none when what is kept cannot be read", () => {
    expect(stashed("{")).toEqual([]);
    expect(stashed('{"a":1}')).toEqual([]);
    expect(stashed('[1,"x"]')).toEqual(["x"]);
  });
});

describe("what is shown of a turn", () => {
  const all = [
    user("do it"),
    thought("hm"),
    agent("I look"),
    tool("ls", "completed"),
    tool("make", "failed"),
    agent("done"),
    user("more"),
    agent("I begin"),
    tool("run", "in_progress"),
  ];
  it("is everything, unless the user wants less", () => {
    expect(shownOf(all, "all", true)).toBe(all);
    expect(texts(shownOf(all, "failed", true))).toEqual(["do it", "hm", "I look", "make", "done", "more", "I begin", "run"]);
    expect(texts(shownOf(all, "none", true))).toEqual(["do it", "I look", "done", "more", "I begin"]);
  });
  it("is only its last answer, once there is one", () => {
    expect(texts(shownOf(all, "answers", true))).toEqual(["do it", "done", "more"]);
    expect(texts(shownOf(all, "answers", false))).toEqual(["do it", "done", "more", "I begin"]);
  });
});

it("quotes a passage", () => expect(quoted("a\n\nb ")).toBe("> a\n>\n> b\n\n"));

it("reads an answer aloud without its marks and code", () => {
  const md = "## Done\n\n- I **fixed** `sum` in [app.ts](app.ts:3)\n\n```ts\nconst x = 1;\n```\nSee https://a.b/c now.\n\n| a | b |\n|---|---|";
  expect(speakable(md)).toBe("Done\nI fixed sum in app.ts\nSee now.\na b");
  expect(speakable("Look:\n```\nnever closed")).toBe("Look:");
});

it("finds words in all that is said and done", () => {
  const all = [user("Fix the Tax"), agent("ok"), tool("tax.test.ts", "completed")];
  expect(holding(all, " tax ")).toEqual([all[0]!.n, all[2]!.n]);
  expect(holding(all, " ")).toEqual([]);
});

it("names an issue so that its brackets break nothing", () =>
  expect(named({ key: "#12", title: "Add [x]", url: "https://a.b/12" })).toBe("[#12 Add  x](https://a.b/12) "));

it("tells a file that was given from one of the folder", () => {
  expect([isGiven("C:\\a\\b.txt"), isGiven("/a/b"), isGiven("src/a.ts")]).toEqual([true, true, false]);
  expect(plainName("C:\\d\\0a1b2c3d-notes.txt")).toBe("notes.txt");
});
