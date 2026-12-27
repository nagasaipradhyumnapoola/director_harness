import { expect, test } from "vitest";
import { renamed } from "./before";

function store(of: Record<string, string>): Storage {
  const m = new Map(Object.entries(of));
  return {
    get length() {
      return m.size;
    },
    key: (i) => [...m.keys()][i] ?? null,
    getItem: (k) => m.get(k) ?? null,
    setItem: (k, v) => void m.set(k, v),
    removeItem: (k) => void m.delete(k),
    clear: () => m.clear(),
  };
}

test("what was kept under the old name has the new one, and what is newer stays", () => {
  const s = store({
    "director.chat.size": "16",
    "director.language": "de",
    "octopus.language": "fr",
    "director.grid.shop-1": "{}",
    directory: "x",
  });
  renamed(s);
  const left = Object.fromEntries(Array.from({ length: s.length }, (_, i) => [s.key(i), s.getItem(s.key(i)!)]));
  expect(left).toEqual({ "octopus.chat.size": "16", "octopus.language": "fr", "octopus.grid.shop-1": "{}", directory: "x" });
  renamed(s);
  expect(s.length).toBe(4);
});
