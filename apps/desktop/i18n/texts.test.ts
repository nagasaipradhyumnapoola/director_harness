import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { fillsOf, missing } from "./catalogue.ts";
import { all, sources, SRC } from "./list.ts";
import { isSource, LANGUAGES } from "./plugin.ts";
import { NAMES } from "../src/lib/language.ts";
import { compared, textsOf, wrapped } from "./texts.ts";

const keys = (source: string) =>
  textsOf("x.tsx", source)
    .filter((t) => t.sure)
    .map((t) => t.key.trim());

describe("texts of the interface", () => {
  it("are found between tags, with what is put into them", () => {
    expect(keys('const a = <p>\n  Go to <b>{name}</b>{" "}\n  now.\n</p>')).toEqual(["Go to {0} now."]);
    expect(keys('const a = <p>A{" "}{op} is under way</p>')).toEqual(["A {0} is under way"]);
    expect(keys('const a = <p title="Its name">{n === 1 ? "1 file" : `${n} files`}</p>')).toEqual(["Its name", "1 file", "{0} files"]);
    expect(keys("const a = { verb: /* as state */ \"Open\" }")).toEqual(["Open|state"]);
  });
  it("are not what the program goes by", () => {
    expect(keys('const a = x === "Some words" ? 1 : go("agents")')).toEqual([]);
    expect(keys('const a = <p className="flex h-8" style={{ font: "12px Geist Mono" }} />')).toEqual([]);
    expect(keys('const a = "ar bn cs".split(" "); el.setAttribute("name", "Some words")')).toEqual([]);
  });
  it("are looked up, and every line stays where it was", () => {
    const source = 'const a = (\n  <p title="Its name">\n    Go to <b title="Its name">{f("x")}</b>{" "}\n    now.\n  </p>\n);\nthrow new Error("gone wrong");\n';
    const out = wrapped("x.tsx", source, () => true)!;
    expect(out).toContain('title={__t("Its name")}');
    expect(out).toContain('__tx("Go to {0} now.", [<b title={__t("Its name")}>{f("x")}</b>]');
    expect(out.split("\n").findIndex((l) => l.includes("throw"))).toBe(6);
    expect(wrapped("x.tsx", source, () => false)).toBeNull();
  });
});

const texts = all();
const program = new Set(sources().flatMap((f) => [...compared(f, readFileSync(join(SRC, f), "utf8"))]));
it("offers the languages there are", () => {
  const files = readdirSync(LANGUAGES).map((f) => f.replace(".json", ""));
  expect(Object.keys(NAMES).filter((n) => n !== "en").sort()).toEqual(files.sort());
});

/** Chinese and Japanese have marks of their own. */
const marks = (s: string) => s.replace(/[。：？，、]/g, (m) => ({ "。": ".", "：": ":", "？": "?" })[m] ?? ",");
describe.each(readdirSync(LANGUAGES))("%s", (file) => {
  const said = JSON.parse(readFileSync(join(LANGUAGES, file), "utf8")) as Record<string, string>;
  it("has every text and no other", () => {
    expect(missing(said, texts)).toEqual([]);
    expect(Object.keys(said).filter((k) => !texts.get(k)?.sure)).toEqual([]);
  });
  it("holds texts alone, not lines of a list they came from", () => {
    expect(Object.entries(said).filter(([, v]) => !v.trim() || /=>|\|/.test(v))).toEqual([]);
  });
  it("puts in what the source does", () => {
    const wrong = Object.entries(said).filter(([k, v]) => fillsOf(k, v) !== null);
    expect(wrong.map(([k, v]) => `${k} | ${v} | ${fillsOf(k, v)}`)).toEqual([]);
  });
  it("keeps the ends of a text that goes on", () => {
    const end = (s: string) => /[.:…?]$/.exec(marks(s).replace(/\|\w+$/, ""))?.[0];
    const begin = (s: string) => /^[.,:·/+]/.exec(marks(s))?.[0];
    expect(Object.entries(said).filter(([k, v]) => begin(k) !== begin(v) || end(k) !== end(v))).toEqual([]);
  });
});

it("a word that is both shown and compared with is told apart by where it is", () => {
  // Those the program knows by their type; `npm run languages` checks that.
  const both = [...texts].filter(([k, e]) => e.sure && program.has(k)).map(([k]) => k);
  expect(both.filter((k) => / /.test(k) && k !== "cloud empty")).toEqual([]);
});

it("wraps what is listed", () => {
  for (const f of sources()) expect(isSource(`/x/src/${f}`), f).toBe(f !== "main.tsx");
});
