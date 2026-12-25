import { describe, expect, it } from "vitest";
// The page a phone gets from the relay is plain JavaScript without a build.
// @ts-expect-error It has no types.
import { gone, lines, merged, pressed, sides, standing } from "../../../../crates/director-cloud/src/app/work.js";
// @ts-expect-error It has no types.
import { named, pinched, spot } from "../../../../crates/director-cloud/src/app/web.js";

describe("the phone's page", () => {
  it("knows where on a page a finger is", () => {
    const box = { left: 10, top: 100, width: 300, height: 600 };
    const size = { width: 1200, height: 2400 };
    expect(spot({ clientX: 160, clientY: 400 }, box, size)).toEqual({ x: 600, y: 1200 });
    expect(spot({ clientX: 0, clientY: 9999 }, box, size)).toEqual({ x: 0, y: 2400 });
  });

  it("makes the picture larger where two fingers are, and never smaller than its frame", () => {
    const frame = { width: 300, height: 600 };
    const [a, b] = [{ x: 100, y: 300 }, { x: 200, y: 300 }];
    const large = pinched({ by: 1, x: 0, y: 0 }, [a, b], [{ x: 50, y: 300 }, { x: 250, y: 300 }], frame);
    // What was between the fingers still is.
    expect(large).toEqual({ by: 2, x: -150, y: -300 });
    expect(pinched(large, [{ x: 50, y: 300 }, { x: 250, y: 300 }], [a, b], frame)).toMatchObject({ by: 1 });
    expect(pinched(large, [a, b], [{ x: 900, y: 300 }, { x: 1000, y: 300 }], frame).x).toBeCloseTo(0);
    expect(pinched(large, [a, b], [{ x: -900, y: 300 }, { x: -800, y: 300 }], frame).x).toBe(-300);
  });

  it("calls a page by its title or its host", () => {
    expect(named({ title: " Shop ", url: "http://localhost:3000/a" })).toBe("Shop");
    expect(named({ title: "", url: "http://localhost:3000/a" })).toBe("localhost:3000");
    expect(named({ title: "", url: "about:blank" })).toBe("New page");
  });

  it("says how much of an account's limits is gone, but nothing old", () => {
    const now = 1_000_000_000_000;
    const windows = [
      { minutes: 300, used_percent: 12.4, resets_at: now / 1000 + 60 },
      { minutes: 10080, used_percent: 80 },
      { minutes: 60, used_percent: 99, resets_at: now / 1000 - 60 },
    ];
    const all = [{ agent: "claude", windows }, { agent: "claude", account: "work", windows: [] }];
    expect(gone(all, "", now)).toBe("80% of 1 wk used, 12% of 5 hr used");
    expect(gone(all, "work", now)).toBe("");
    expect(gone([], "work", now)).toBe("");
  });

  it("sends what a key means with Ctrl or Alt held", () => {
    const none = { ctrl: false, alt: false };
    expect(pressed("c", none)).toBe("c");
    expect(pressed("c", { ctrl: true, alt: false })).toBe("\x03");
    expect(pressed("C", { ctrl: true, alt: false })).toBe("\x03");
    expect(pressed(" ", { ctrl: true, alt: false })).toBe("\0");
    expect(pressed("b", { ctrl: false, alt: true })).toBe("\x1bb");
    // More than one letter is a pasted text or a key of its own.
    expect(pressed("cd", { ctrl: true, alt: false })).toBe("cd");
  });

  it("puts what is new into a chat", () => {
    const old = { id: "a", rev: 3, first: 1, entries: [{ n: 1, t: "x" }, { n: 2, t: "y" }] };
    const now = { id: "a", rev: 4, first: 2, entries: [{ n: 3, t: "new" }, { n: 2, t: "more" }] };
    expect(merged(old, now).entries).toEqual([{ n: 2, t: "more" }, { n: 3, t: "new" }]);
    expect(merged(null, now)).toBe(now);
    expect(merged(old, { ...now, id: "b" }).entries).toHaveLength(2);
    expect(merged(old, { ...now, rev: 1 }).rev).toBe(1);
  });

  it("says what a chat is doing", () => {
    const chat = { asks: [], status: "ready", stopping: false, paused: false, done_at: null };
    expect(standing({ ...chat, asks: [{}], status: "working" })[0]).toBe("Needs you");
    expect(standing({ ...chat, status: "working" })[0]).toBe("Working");
    expect(standing(chat)[0]).toBe("Ready");
    expect(standing({ ...chat, done_at: "2026-12-25T00:00:00Z" })[0]).toBe("Your turn");
  });

  it("shows a diff without its heading", () => {
    const diff = "diff --git a/x b/x\nindex 1..2\n--- a/x\n+++ b/x\n@@ -1 +1,2 @@\n one\n-two\n+three\n";
    expect(lines(diff)).toEqual([["@", "@ -1 +1,2 @@"], [" ", "one"], ["-", "two"], ["+", "three"]]);
    expect(lines("Binary files differ\n")).toEqual([[" ", "Binary files differ"]]);
  });

  it("lists a file that is staged and changed again twice", () => {
    const both = { path: "a", staged: "modified", unstaged: "modified", conflict: false };
    const clash = { path: "b", staged: "modified", conflict: true };
    const s = sides([both, clash]);
    expect(s.staged).toEqual([both]);
    expect(s.not).toEqual([both, clash]);
  });
});
