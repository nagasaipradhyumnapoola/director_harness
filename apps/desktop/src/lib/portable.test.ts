import { beforeEach, expect, it, vi } from "vitest";
import { ENTRIES, type Entry, type Kept, merge, syncSettings } from "./portable";

const kept = new Map<string, string>();
const heard: string[] = [];
beforeEach(() => {
  kept.clear();
  heard.length = 0;
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => kept.get(k) ?? null,
    setItem: (k: string, v: string) => void kept.set(k, v),
    removeItem: (k: string) => void kept.delete(k),
  });
  vi.stubGlobal("StorageEvent", class { key: string; constructor(_: string, o: { key: string }) { this.key = o.key; } });
  vi.stubGlobal("window", { dispatchEvent: (e: { key: string }) => heard.push(e.key) });
});

const one = (here: Kept): Entry[] => [
  { name: "a", key: "k", usual: 1, get: () => here, set: () => {}, fits: (v) => typeof v === "number" },
];

it("evens out the file and this computer", () => {
  const go = (file: Record<string, unknown> | null, both: number | null, here: number) => {
    const m = merge(file, both === null ? null : { a: both }, one(here));
    return [m.write.a, m.apply.a, m.agreed.a];
  };
  // The first time: the file wins, and gets what it lacks.
  expect(go(null, null, 1)).toEqual([undefined, undefined, 1]);
  expect(go(null, null, 2)).toEqual([2, undefined, 2]);
  expect(go({ a: 3 }, null, 2)).toEqual([undefined, 3, 3]);
  expect(go({}, null, 2)).toEqual([2, undefined, 2]);
  // Later: whoever changed it is followed, and the file when both did.
  expect(go({ a: 3 }, 3, 2)).toEqual([2, undefined, 2]);
  expect(go({ a: 4 }, 3, 3)).toEqual([undefined, 4, 4]);
  expect(go({ a: 4 }, 3, 2)).toEqual([undefined, 4, 4]);
  expect(go({ a: 2 }, 3, 2)).toEqual([undefined, undefined, 2]);
  // A line that was taken out means the usual; back to the usual needs none.
  expect(go({}, 3, 3)).toEqual([undefined, 1, 1]);
  expect(go({}, 3, 1)).toEqual([undefined, undefined, 1]);
  // A file that is gone takes nothing with it.
  expect(go(null, 3, 3)).toEqual([3, undefined, 3]);
});

it("says what in the file is of no use, and keeps what was chosen", () => {
  const m = merge({ a: "x", b: 1 }, { a: 2 }, one(2));
  expect(m).toEqual({ write: {}, apply: {}, agreed: { a: 2 }, wrong: ["a"], unknown: ["b"] });
  expect(merge({ a: "x" }, { a: 2 }, one(5)).write).toEqual({ a: 5 });
});

it("reads and writes each setting where the app keeps it", () => {
  expect(new Set(ENTRIES.map((e) => e.name)).size).toBe(ENTRIES.length);
  for (const e of ENTRIES) {
    expect(e.get(), e.name).toBe(e.usual);
    expect(e.fits(e.usual), e.name).toBe(true);
    expect(e.fits(null) || e.fits({}), e.name).toBe(false);
    const other = [true, false, "off", "none", "stay", "terminal", "narrow", "high", "18", "tab", "screen", "never", "all", "ctrl", "de", 14, "Ctrl Y"].find(
      (v) => e.fits(v) && v !== e.usual,
    )!;
    e.set(other);
    expect(e.get(), e.name).toBe(other);
    expect(heard).toContain(e.key);
    e.set(e.usual);
    expect(e.get(), e.name).toBe(e.usual);
  }
});

it("keeps to the file, and to this computer while the file has a mistake", async () => {
  let file: { path: string; exists: boolean; values: Record<string, Kept>; problem?: string } = {
    path: "settings.json",
    exists: true,
    values: { "terminal.fontSize": 16, "editor.vim": true },
  };
  let fails = false;
  const client = {
    preferences: () => Promise.resolve(file),
    setPreferences: (changes: Record<string, Kept>) => {
      if (fails) return Promise.reject(new Error("the file may only be read"));
      file = { ...file, exists: true, values: { ...file.values, ...changes } };
      return Promise.resolve(file);
    },
  };
  const at = (name: string) => ENTRIES.find((e) => e.name === name)!;
  at("chat.sendWith").set("ctrl");
  await syncSettings(client);
  expect([at("terminal.fontSize").get(), at("editor.vim").get()]).toEqual([16, true]);
  expect(file.values["chat.sendWith"]).toBe("ctrl");

  const good = file;
  file = { ...file, values: {}, problem: "line 2: a comma is missing" };
  at("terminal.fontSize").set(18);
  await syncSettings(client);
  expect(at("chat.sendWith").get()).toBe("ctrl");

  file = good;
  fails = true;
  await syncSettings(client);
  expect(at("terminal.fontSize").get()).toBe(18);
  fails = false;
  await syncSettings(client);
  expect(file.values["terminal.fontSize"]).toBe(18);
});
