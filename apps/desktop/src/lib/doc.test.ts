import { afterEach, describe, expect, it, vi } from "vitest";
import {
  BESIDE,
  MAX_EDITED,
  Doc,
  beside,
  difference,
  forget,
  keep,
  keyOf,
  readHabits,
  readText,
  sha256,
  toBytes,
  unsaved,
  unsavedAt,
} from "./doc";

const bytes = (t: string) => new TextEncoder().encode(t);
const fail = (status: number) => Object.assign(new Error(`error ${status}`), { status });

/** A disk with one file, and a text with undo like the editor's. */
async function opened(text: string) {
  const disk = { file: bytes(text) as Uint8Array<ArrayBuffer> | null, saves: 0 };
  let steps = [text];
  let doc: Doc;
  const edit = (t: string) => {
    steps.push(t);
    doc.changed();
  };
  const first = readText(disk.file!);
  if (!("text" in first)) throw new Error("not text");
  doc = new Doc(
    {
      text: () => steps.at(-1)!,
      version: () => steps.length,
      replace: (t) => void (steps = [...steps, t]),
    },
    {
      read: async () => {
        if (!disk.file) throw fail(404);
        return disk.file;
      },
      version: async () => {
        if (!disk.file) throw fail(404);
        return sha256(disk.file);
      },
      save: async (b, over) => {
        if ((disk.file && (await sha256(disk.file))) !== over) throw fail(409);
        disk.file = b;
        disk.saves++;
      },
    },
    first,
    await sha256(disk.file!),
  );
  const undo = () => {
    steps.pop();
    doc.changed();
  };
  return { doc, disk, edit, undo, now: () => steps.at(-1)!, onDisk: () => disk.file && new TextDecoder().decode(disk.file) };
}

afterEach(() => vi.useRealTimers());

describe("a file in the editor", () => {
  it("is saved, and undoing back to it leaves nothing to save", async () => {
    const f = await opened("one");
    f.edit("two");
    expect(f.doc.get().dirty).toBe(true);
    f.undo();
    expect(f.doc.get().dirty).toBe(false);
    f.edit("two");
    await f.doc.save();
    expect([f.onDisk(), f.doc.get().dirty]).toEqual(["two", false]);
  });

  it("follows what an agent writes while nothing was changed here", async () => {
    const f = await opened("one");
    f.disk.file = bytes("by an agent");
    await f.doc.look();
    expect(f.now()).toBe("by an agent");
    expect(f.doc.get()).toMatchObject({ dirty: false, conflict: null });
  });

  it("never writes over somebody else's change, nor takes it unasked", async () => {
    const f = await opened("one");
    f.edit("mine");
    f.disk.file = bytes("theirs");
    await f.doc.save();
    expect(f.onDisk()).toBe("theirs");
    expect(f.now()).toBe("mine");
    expect(f.doc.get().conflict).toEqual({ disk: "theirs", gone: false });
    // It stays so until the user says which.
    await f.doc.save();
    expect(f.onDisk()).toBe("theirs");
    // A third change is noticed too, and keeping mine is over that one.
    f.disk.file = bytes("theirs again");
    await f.doc.look();
    expect(f.doc.get().conflict?.disk).toBe("theirs again");
    await f.doc.keep();
    expect(f.onDisk()).toBe("mine");
    expect(f.doc.get()).toMatchObject({ dirty: false, conflict: null });
  });

  it("asks again when the file changed while the user decided", async () => {
    const f = await opened("one");
    f.edit("mine");
    f.disk.file = bytes("theirs");
    await f.doc.look();
    f.disk.file = bytes("newer");
    await f.doc.keep();
    expect(f.onDisk()).toBe("newer");
    expect(f.doc.get().conflict?.disk).toBe("newer");
    await f.doc.take();
    expect([f.now(), f.doc.get().dirty, f.doc.get().conflict]).toEqual(["newer", false, null]);
  });

  it("sees no conflict where both wrote the same", async () => {
    const f = await opened("one");
    f.edit("same");
    f.disk.file = bytes("same");
    await f.doc.save();
    expect(f.doc.get()).toMatchObject({ dirty: false, conflict: null });
  });

  it("puts a deleted file back only when asked", async () => {
    const f = await opened("one");
    f.disk.file = null;
    await f.doc.look();
    expect(f.doc.get().conflict).toEqual({ disk: null, gone: true });
    await f.doc.keep();
    expect(f.onDisk()).toBe("one");
  });

  it("saves by itself after a pause, but not into a conflict", async () => {
    const f = await opened("one");
    f.doc.setAuto(5);
    f.edit("two");
    await vi.waitFor(() => expect(f.onDisk()).toBe("two"));
    await vi.waitFor(() => expect(f.doc.get().saving).toBe(false));
    f.disk.file = bytes("theirs");
    f.edit("three");
    await vi.waitFor(() => expect(f.doc.get().conflict).not.toBeNull());
    f.edit("four");
    await new Promise((r) => setTimeout(r, 30));
    expect([f.onDisk(), f.disk.saves]).toEqual(["theirs", 1]);
  });

  it("opens text, and nothing that only looks like it", () => {
    expect(readText(new TextEncoder().encode("café\n"))).toMatchObject({ text: "café\n" });
    expect(readText(new Uint8Array([0xff, 0xfe, 0x41]))).toHaveProperty("why");
    expect(readText(new Uint8Array([0x41, 0, 0x42]))).toHaveProperty("why");
    expect(readText(new Uint8Array(MAX_EDITED + 1).fill(65))).toHaveProperty("why");
  });

  it("keeps a byte order mark and tells mixed line endings", () => {
    const o = readText(bytes("\ufeffa\r\nb\n"));
    expect(o).toEqual({ text: "a\r\nb\n", bom: true, mixed: true });
    expect(toBytes("a", true)).toEqual(bytes("\ufeffa"));
    expect(readText(bytes("a\nb\n"))).toMatchObject({ mixed: false, bom: false });
    expect(readText(bytes("a\r\nb\r\n"))).toMatchObject({ mixed: false });
    expect(readText(new Uint8Array([0x41, 0]))).toHaveProperty("why");
  });

  it("changes only the piece that differs", () => {
    const put = (old: string, now: string) => {
      const d = difference(old, now);
      return d ? old.slice(0, d.from) + d.text + old.slice(d.to) : old;
    };
    for (const [a, b] of [
      ["a\nb\nc", "a\nX\nc"],
      ["", "new"],
      ["aa", "aaa"],
      ["aba", "a"],
      ["x😀y", "x😁y"],
      ["same", "same"],
    ] as const)
      expect(put(a, b)).toBe(b);
    expect(difference("a\nb\nc", "a\nX\nc")).toEqual({ from: 2, to: 3, text: "X" });
    expect(difference("x😀y", "x😁y")).toEqual({ from: 1, to: 3, text: "😁" });
  });
});

it("a commit's author cannot put markup beside a line", () => {
  const now = Date.parse("2026-12-24T00:00:00Z");
  const by = (name: string) => ({ line: 1, lines: 2, commit: "c", by: name, at: "2026-12-20T00:00:00Z", summary: "" });
  const plain = (s: string) => s.replace(/&#(\d+);/g, (_, n: string) => String.fromCharCode(Number(n)));
  const bad = beside(by('<img src=x onerror="a">'), true, now);
  expect(bad).not.toMatch(/[<>"]/);
  expect(plain(bad)).toHaveLength(BESIDE);
  expect(plain(beside(by("Ann"), true, now)).replace(/\u00a0+/g, " ")).toBe("Ann 4d ");
  expect(plain(beside(by("Ann"), false, now)).trim()).toBe("");
  expect(plain(beside(undefined, true, now))).toHaveLength(BESIDE);
});

it("knows which files are not saved, also in a folder", async () => {
  const f = await opened("one");
  const key = keyOf("p", "", "src/a.ts");
  keep(key, f.doc);
  expect(unsaved()).toEqual([]);
  f.edit("two");
  expect(unsaved()).toEqual([key]);
  expect(unsavedAt(unsaved(), "p", "", "src")).toEqual([key]);
  expect(unsavedAt(unsaved(), "p", "", "sr")).toEqual([]);
  expect(unsavedAt(unsaved(), "p", "box", "src")).toEqual([]);
  forget(key);
  expect(unsaved()).toEqual([]);
});

it("chooses nothing for the user", () => {
  const none = { auto: false, format: false, wrap: false, page: true, vim: false, schemas: true };
  for (const v of [null, "", "null", "[1]", '{"auto":"yes"}']) expect(readHabits(v)).toEqual(none);
  expect(readHabits('{"auto":true,"page":false}')).toEqual({ ...none, auto: true, page: false });
});
