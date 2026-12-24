import { expect, it, vi } from "vitest";
import { type Host, type Plugin, answer, tabOf, themesOf, viewOf } from "./plugins";

const plugin = (may: ("files" | "agents")[], more: Partial<Plugin> = {}): Plugin => ({
  id: "notes",
  on: true,
  from: "C:/notes",
  digest: "d",
  key: "k",
  looks: [],
  manifest: {
    id: "notes",
    name: "Notes",
    version: "1",
    description: "",
    publisher: "",
    views: [{ id: "all", name: "All notes", page: "index.html" }],
    commands: [],
    themes: [],
    may,
  },
  ...more,
});

function host() {
  const kept = new Map<string, string>();
  const h = {
    client: {
      files: vi.fn(async () => [{ name: "src", kind: "dir" as const, size: 0 }]),
      readFile: vi.fn(async () => new TextEncoder().encode("hi")),
      searchFiles: vi.fn(async () => ({ found: [], more: false })),
      agentsNow: vi.fn(async () => [
        { project: "p", name: "Codex", state: "working", detail: "Fix it" },
        { project: "other", name: "Claude Code", state: "idle", detail: "A secret" },
      ]),
    },
    project: { id: "p", name: "Shop" },
    store: { getItem: (k: string) => kept.get(k) ?? null, setItem: (k: string, v: string) => void kept.set(k, v) },
    onOpen: vi.fn(),
    onTask: vi.fn(),
  };
  return { h: h as unknown as Host, client: h.client, kept, onOpen: h.onOpen, onTask: h.onTask };
}

it("gives a page only what the user agreed to", async () => {
  const { h, client } = host();
  for (const ask of ["files.list", "files.read", "files.search", "agents.list"])
    await expect(answer(h, plugin([]), ask, ["x"])).rejects.toThrow("does not say");
  await expect(answer(h, plugin(["agents"]), "files.read", ["x"])).rejects.toThrow("does not say");
  expect(client.readFile).not.toHaveBeenCalled();
  expect(await answer(h, plugin(["files"]), "files.read", ["a.txt"])).toBe("hi");
  expect(await answer(h, plugin(["files"]), "files.list", [""])).toEqual([{ name: "src", dir: true, size: 0 }]);
  // Of this project alone.
  expect(await answer(h, plugin(["agents"]), "agents.list", [])).toEqual([
    { name: "Codex", state: "working", task: "Fix it" },
  ]);
  expect(await answer(h, plugin([]), "project", [])).toEqual({ id: "p", name: "Shop" });
});

it("takes nothing on trust that a page sends", async () => {
  const { h, onOpen, onTask, kept } = host();
  const p = plugin(["files"]);
  await expect(answer(h, p, "files.read", [{ path: "x" }])).rejects.toThrow("must be text");
  await expect(answer(h, p, "agents.start", ["x".repeat(9000)])).rejects.toThrow("must be text");
  await expect(answer(h, p, "constructor", [])).rejects.toThrow("nothing called");
  await expect(answer(h, p, "store.set", ["x".repeat(200_000)])).rejects.toThrow("100 KB");
  await answer(h, p, "files.open", ["a.txt", "3"]);
  expect(onOpen).toHaveBeenCalledWith("a.txt", undefined);
  await answer(h, p, "files.open", ["a.txt", 3]);
  expect(onOpen).toHaveBeenLastCalledWith("a.txt", 3);
  await answer(h, p, "agents.start", ["Do it"]);
  expect(onTask).toHaveBeenCalledWith("Do it");
  await answer(h, p, "store.set", [{ a: 1 }]);
  expect([...kept.keys()]).toEqual(["director.plugin.notes.p"]);
  expect(await answer(h, p, "store.get", [])).toEqual({ a: 1 });
});

it("finds the view of a tab while its plugin is on", () => {
  const p = plugin([]);
  const tab = tabOf(p, "all");
  expect(viewOf(tab, [p])?.view.name).toBe("All notes");
  expect(viewOf(tab, [{ ...p, on: false }])).toBeNull();
  expect(viewOf("plugin:notes/none", [p])).toBeNull();
  expect(viewOf("agents", [p])).toBeNull();
});

it("takes the themes that can be read", () => {
  const ink = { file: "ink.conf", text: "background = #000000\nforeground = #ffffff" };
  const p = plugin([], { looks: [ink, { file: "no.conf", text: "nothing" }] });
  expect(themesOf([p]).map((t) => t.name)).toEqual(["ink"]);
  expect(themesOf([{ ...p, on: false }])).toEqual([]);
});
