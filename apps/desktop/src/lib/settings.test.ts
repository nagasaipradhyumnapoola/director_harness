import { expect, it } from "vitest";
import page from "../views/settings.tsx?raw";
import { SECTIONS, findSettings } from "./settings";

const all = SECTIONS.flatMap((s) => s.settings);

it("finds a setting by what people call it", () => {
  const ids = (q: string) => findSettings(q).flatMap((s) => s.settings.map((x) => x.id));
  expect(ids("font")).toEqual(["look", "chats"]);
  expect(ids("api KEY")).toContain("providers");
  expect(ids("autosave")).toEqual(["editor"]);
  expect(ids("nothing like it")).toEqual([]);
  expect(findSettings("  ")).toBe(SECTIONS);
});

it("leads to every setting", () => {
  expect(new Set(all.map((s) => s.id)).size).toBe(all.length);
  // One without a place of its own is made on the page.
  const made = page.slice(page.indexOf("const CONTROLS"), page.indexOf("};"));
  for (const s of all) if (!s.at) expect(made, s.id).toContain(`  ${s.id}: {`);
});
