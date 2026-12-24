import { describe, expect, it } from "vitest";
import { canPull, canPush, countLines, fileTree, lanes, parseDiff, parted, preview, standing, who } from "./review";

describe("review", () => {
  it("numbers the lines of a diff, whatever they look like", () => {
    const [a, b, c] = parseDiff(
      [
        "diff --git a/src/a b.rs b/src/a b.rs",
        "index 1..2 100644",
        "--- a/src/a b.rs\t",
        "+++ b/src/a b.rs\t",
        "@@ -3,3 +3,3 @@ fn x()",
        " same",
        "--- not a header",
        "+++ nor this",
        " end",
        "\\ No newline at end of file",
        "diff --git a/p.png b/p.png",
        "Binary files a/p.png and b/p.png differ",
        'diff --git "a/caf\\303\\251.txt" "b/caf\\303\\251.txt"',
        "new file mode 100644",
        "--- /dev/null",
        '+++ "b/caf\\303\\251.txt"',
        "@@ -0,0 +1 @@",
        "+n",
        "",
      ].join("\n"),
    );
    expect(a?.path).toBe("src/a b.rs");
    expect(a?.hunks[0]?.head).toBe("fn x()");
    expect(a?.hunks[0]?.lines).toEqual([
      { kind: "same", old: 3, new: 3, text: "same" },
      { kind: "del", old: 4, text: "-- not a header" },
      { kind: "add", new: 4, text: "++ nor this" },
      { kind: "same", old: 5, new: 5, text: "end" },
      { kind: "note", text: "No newline at end of file" },
    ]);
    expect([b?.path, b?.binary]).toEqual(["p.png", true]);
    expect(c?.path).toBe("café.txt");
    expect(c?.hunks[0]?.lines).toEqual([{ kind: "add", new: 1, text: "n" }]);
    expect(parseDiff("")).toEqual([]);
  });

  it("shows files as a tree that can be closed", () => {
    const files = ["z.txt", "a/b/c.rs", "a/b/d/e.rs", "k/one.rs"].map((path) => ({ path }));
    const show = (closed: string[]) =>
      fileTree(files, new Set(closed)).map((r) => `${" ".repeat(r.depth)}${r.name}${r.item ? "" : "/"}`);
    expect(show([])).toEqual(["a/b/", " d/", "  e.rs", " c.rs", "k/", " one.rs", "z.txt"]);
    expect(show(["a/b", "k"])).toEqual(["a/b/", "k/", "z.txt"]);
  });

  it("draws a merge as two lanes that meet again", () => {
    const g = lanes([
      { id: "m", parents: ["a", "b"] },
      { id: "b", parents: ["r"] },
      { id: "a", parents: ["r"] },
      { id: "r", parents: [] },
    ]);
    expect(g.map((r) => r.lane)).toEqual([0, 1, 0, 0]);
    expect(g[0]?.bottom).toEqual([
      [0, 0],
      [0, 1],
    ]);
    expect(g[3]?.top).toEqual([
      [0, 0],
      [1, 0],
    ]);
    expect(g[3]?.bottom).toEqual([]);
  });

  it("tells a model from an agent and a picture from a page", () => {
    expect(who(" codex ")).toEqual({ agent: "codex" });
    expect(who("ollama/qwen3")).toEqual({ model: "ollama/qwen3" });
    expect(who("  ")).toBeNull();
    expect(preview("a/B.PNG")).toEqual({ kind: "image", type: "image/png" });
    expect(preview("i.html")).toEqual({ kind: "page" });
    expect(preview("a.rs")).toBeNull();
  });
});

describe("a branch and its remote one", () => {
  const s = { branch: "main", head: "a1", upstream: "origin/main", ahead: 0, behind: 0 };
  const can = (o: Partial<typeof s> | { upstream: null } | { head: null }) => {
    const x = { ...s, ...o };
    return [canPull(x), canPush(x), parted(x)];
  };

  it("is pulled, pushed or replaced, and only one of them", () => {
    expect(can({})).toEqual([false, false, false]);
    expect(can({ ahead: 2 })).toEqual([false, true, false]);
    expect(can({ behind: 1 })).toEqual([true, false, false]);
    expect(can({ ahead: 2, behind: 1 })).toEqual([false, false, true]);
    expect(can({ upstream: null })).toEqual([false, true, false]);
    expect(can({ upstream: null, head: null })).toEqual([false, false, false]);
    expect(standing({ ...s, ahead: 2 })).toBe("2 to push, 0 to pull");
    expect(standing({ ...s, upstream: null })).toBe("Not pushed yet");
  });
});

describe("countLines", () => {
  it("counts what came and went over all files", () => {
    const d = "--- a/x\n+++ b/x\n@@ -1,2 +1,3 @@\n a\n-b\n+c\n+d\n";
    expect(countLines(parseDiff(`diff --git a/x b/x\n${d}diff --git a/y b/y\n${d}`))).toEqual({ added: 4, removed: 2 });
  });
});
