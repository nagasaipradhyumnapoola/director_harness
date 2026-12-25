import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import ts from "typescript";
import { afterEach, describe, expect, it } from "vitest";
import { match as inApp, NAMES as OF_APP } from "../src/lib/language.ts";
// The page a phone gets from the relay is plain JavaScript without a build.
// @ts-expect-error It has no types.
import { ago, match, NAMES, span, tr, use } from "../../../crates/director-cloud/src/app/say.js";
import { fillsOf } from "./catalogue.ts";

const APP = join(import.meta.dirname, "../../../crates/director-cloud/src/app");
const SOURCES = ["app.js", "live.js", "push.js", "web.js", "work.js"];
const read = (f: string) => readFileSync(join(APP, f), "utf8");

/** The texts of its HTML, with {0} for an element between the words. */
function ofPage(): string[] {
  const html = read("index.html");
  const body = html
    .slice(html.indexOf("<body>"))
    .replace(/<svg[\s\S]*?<\/svg>/g, "")
    .replace(/<code[\s\S]*?<\/code>/g, "{0}");
  return [...body.matchAll(/(?:placeholder|aria-label)="([^"]*)"|>([^<]*\p{L}[^<]*)</gu)]
    .map((m) => (m[1] ?? m[2]!).replace(/\s+/g, " ").trim())
    .filter((t) => t !== "Director" && !t.startsWith("https://"));
}

/** The texts given to `tr`, and the strings that read like a text but are not. */
function ofScript(f: string): { said: string[]; bare: string[] } {
  const [said, bare]: [string[], string[]] = [[], []];
  const look = (n: ts.Node) => {
    if (ts.isCallExpression(n) && n.expression.getText(file) === "tr") {
      const [key, ...rest] = n.arguments;
      if (key && ts.isStringLiteral(key)) said.push(key.text);
      else bare.push(n.getText(file));
      rest.forEach(look);
      return;
    }
    const text = ts.isTemplateExpression(n)
      ? [n.head, ...n.templateSpans.map((s) => s.literal)].map((p) => p.text).join("")
      : ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n)
        ? n.text
        : "";
    if (/^[A-Z][a-z]{2,}|[a-z]{2,} [a-z]{2,}/.test(text) && !ts.isImportDeclaration(n.parent)) bare.push(text);
    ts.forEachChild(n, look);
  };
  const file = ts.createSourceFile(f, read(f), ts.ScriptTarget.Latest, true, ts.ScriptKind.JS);
  look(file);
  return { said, bare };
}

afterEach(() => use({}));

const texts = new Set([...ofPage(), ...SOURCES.flatMap((f) => ofScript(f).said)]);

describe("the page for phones", () => {
  it("shows no text that is not looked up", () => {
    // Keys of a keyboard, the program's own name, what the browser and the
    // seals go by, and classes.
    const known =
      /^(Director|Enter|Tab|Escape|Backspace|Arrow(Up|Down)|Ctrl|Alt|Esc|Bearer |Notification|PushManager|director live |not a computer$|(card|row|key|list|file|mono|said|ghost|label|meta|muted|grow|big) |"Geist Mono")/;
    for (const f of SOURCES) expect(ofScript(f).bare.filter((t) => !known.test(t)), f).toEqual([]);
  });
  it("speaks what the app does, and picks it alike", () => {
    expect(NAMES).toEqual(OF_APP);
    expect(readdirSync(join(APP, "say")).sort()).toEqual(
      Object.keys(OF_APP).filter((t) => t !== "en").map((t) => `${t}.json`).sort(),
    );
    for (const w of [["zh-TW"], ["zh"], ["pt-PT"], ["it", "de-AT"], ["it"], [], ["not a language"]]) expect(match(w)).toBe(inApp(w));
  });
  it.each(readdirSync(join(APP, "say")))("%s has every text and no other", (f) => {
    const said = JSON.parse(read(`say/${f}`)) as Record<string, string>;
    expect(Object.keys(said).sort()).toEqual([...texts].sort());
    expect(Object.entries(said).filter(([k, v]) => !v.trim() || fillsOf(k, v) !== null)).toEqual([]);
  });
  it("puts in what belongs into a text, and only once", () => {
    use({ "{0}% of {1} used": "{1}: {0} %" }, "de");
    expect(tr("{0}% of {1} used", 80, "{0}")).toBe("{0}: 80 %");
    expect(tr("Open|state")).toBe("Open");
  });
  it("tells times as the language does", () => {
    const now = Date.parse("2026-12-25T12:00:00Z");
    expect(ago("2026-12-25T11:57:00Z", now)).toMatch(/^3 ?m/);
    expect(span(10080)).toBe("1 wk");
    expect(span(90)).toBe("90 min");
    use({}, "de");
    expect(ago("2026-12-23T12:00:00Z", now)).toMatch(/^vor 2/);
    expect(span(300)).toBe("5 Std.");
  });
});
