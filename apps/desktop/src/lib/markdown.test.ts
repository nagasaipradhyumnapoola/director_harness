import type { Node } from "prosemirror-model";
import { describe, expect, it } from "vitest";
import { type Page, read, save, schema, step, target, wikiFile } from "./markdown";

const N = schema.nodes;
const kinds = (p: Page) => p.doc.children.map((c) => c.type.name);
const with_ = (p: Page, i: number, node: Node | null): Page => {
  const kids = [...p.doc.children];
  if (node) kids[i] = node;
  else kids.splice(i, 1);
  return { ...p, doc: p.doc.copy(p.doc.type.create(null, kids).content) };
};
/** The page with a block that says the same but was "changed". */
const touched = (p: Page, i: number) => with_(p, i, N[p.doc.child(i).type.name]!.create(p.doc.child(i).attrs, p.doc.child(i).content));
const para = (text: string) => N.paragraph!.create(null, text ? schema.text(text) : null);

const LONG = `---
title: A page
---

Setext heading
===

A line that is
wrapped by *hand*, with __strong__ and _em_, \`code\`, a [link](https://example.com "T"),
a [reference][r] and ![alt](a%20b.png).
* star
* list
    1) nested
    2) more

[r]: https://example.com/r

<details>
<summary>HTML</summary>
</details>

> [!WARNING] Careful
> With a body[^1]

[^1]: A footnote with *stars*.

- [ ] open
- [x] done

| a | b |
|---|:-:|
| 1 | x \\| y |

~~~js
const a = 1;
~~~

    indented

See [[Other page|here]].


Two empty lines above, none at the end`;

describe("markdown", () => {
  it("writes what it did not change letter for letter", () => {
    for (const text of [LONG, `${LONG}\n`, `\n\n${LONG}\n\n\n`, "# Tight\ntext\n- a\n\n\n\n- b", "x", ""]) expect(save(read(text)).text).toBe(text);
  });

  it("keeps this project's own documents as they are", () => {
    const files = import.meta.glob<string>("../../../../docs/*.md", { query: "?raw", import: "default", eager: true });
    expect(Object.keys(files).length).toBeGreaterThan(5);
    for (const [f, raw] of Object.entries(files)) {
      const text = raw.replace(/\r\n/g, "\n");
      const p = read(text);
      expect(save(p).text).toBe(text);
      // And each of their blocks could be changed without harm.
      p.doc.children.forEach((c, i) => {
        if (c.type === N.source || i % 5) return;
        const again = read(save(touched(p, i)).text).doc;
        expect(again.childCount, `${f}, block ${i}`).toBe(p.doc.childCount);
        expect(again.child(i).textContent).toBe(c.textContent);
      });
    }
    // The documents grow, and each is read many times.
  }, 30_000);

  it("knows its blocks", () => {
    const p = read(LONG);
    expect(kinds(p)).toEqual([
      "source",
      "heading",
      "paragraph",
      "bullet_list",
      "source",
      "source",
      "callout",
      "source",
      "bullet_list",
      "table",
      "code_block",
      "code_block",
      "paragraph",
      "paragraph",
    ]);
    expect(p.doc.child(6).attrs).toEqual({ kind: "WARNING", fold: "", title: "Careful" });
    expect(p.doc.child(8).children.map((c) => c.attrs.checked as boolean)).toEqual([false, true]);
    expect(p.doc.child(9).child(1).child(1).textContent).toBe("x | y");
    expect(p.doc.child(9).child(1).child(1).attrs.align).toBe("center");
  });

  it("writes a changed block so that it is read back the same, and only that one", () => {
    const p = read(LONG);
    p.doc.children.forEach((c, i) => {
      const out = save(touched(p, i)).text;
      const back = read(out);
      expect(kinds(back), `block ${i}: ${out}`).toEqual(kinds(p));
      if (c.type.name !== "paragraph") expect(back.doc.child(i).eq(c), `block ${i}`).toBe(true);
      back.doc.children.forEach((b, k) => k !== i && expect(b.eq(p.doc.child(k)), `beside ${i}`).toBe(true));
    });
  });

  it("changes one line for one changed paragraph", () => {
    const text = "# Title\nIntro\n\n* a\n* b\n\nLast_line_ *x*\n";
    const p = read(text);
    expect(save(with_(p, 1, para("Intro 2 * 3 costs $5"))).text).toBe(text.replace("Intro", "Intro 2 * 3 costs $5"));
    expect(save(with_(p, 2, null)).text).toBe("# Title\nIntro\n\nLast_line_ *x*\n");
  });

  it("escapes only what would be read as something else", () => {
    for (const text of ["# no heading", "1. no list", "- x", "*a*", "[[x]]", "<b>", "&amp;", "a_b_c", "[ ] x", "`x", "| a |", "[x](y)", "\\*", "> q", "---", "[^1]", "[!NOTE]", "+ 1", "~~x~~"]) {
      const out = save({ doc: N.doc!.create(null, para(text)), lead: "", tail: "\n" }).text;
      const back = read(out).doc;
      expect(back.childCount).toBe(1);
      expect(back.child(0).eq(para(text)), `${text} became ${out}`).toBe(true);
    }
    expect(save({ doc: N.doc!.create(null, para("a_b_c, 3 * 4 & [x]")), lead: "", tail: "\n" }).text).toBe("a_b_c, 3 * 4 & [x]\n");
  });

  it("does not let two blocks become one", () => {
    const li = (t: string) => N.list_item!.create(null, para(t));
    const doc = N.doc!.create(null, [
      N.bullet_list!.create(null, li("a")),
      N.bullet_list!.create(null, li("b")),
      N.code_block!.create({ fence: "" }, schema.text("code")),
      para(""),
      para("end"),
    ]);
    const { text, lines } = save({ doc, lead: "", tail: "\n" });
    expect(read(text).doc.children.map((c) => c.type.name).filter((k) => k !== "source")).toEqual(["bullet_list", "bullet_list", "code_block", "paragraph"]);
    expect(lines[3]).toBeNull();
    // A paragraph after a list that had no empty line between.
    const p = read("- a\n# H\n- b\n");
    expect(read(save(with_(p, 1, para("H"))).text).doc.childCount).toBe(3);
  });

  it("makes a fence longer than the ones inside it", () => {
    const n = N.code_block!.create({ info: "md" }, schema.text("```\nx\n```"));
    expect(save({ doc: N.doc!.create(null, n), lead: "", tail: "\n" }).text).toBe("````md\n```\nx\n```\n````\n");
  });

  it("says which lines a block takes", () => {
    const text = "---\na: 1\n---\n\n# T\n\none\ntwo\n\n- x\n- y\n";
    expect(save(read(text)).lines).toEqual([
      { from: 1, to: 3 },
      { from: 5, to: 5 },
      { from: 7, to: 8 },
      { from: 10, to: 11 },
    ]);
  });

  it("takes over only the blocks that something else changed", () => {
    const old = read("a\n\nb\n\nc\n");
    const now = read("a\n\n\nB\n\nc\n");
    const s = step(old.doc, now.doc)!;
    expect(s.content.childCount).toBe(1);
    expect([s.from, s.to]).toEqual([3, 6]);
    const doc = old.doc.replace(s.from, s.to, now.doc.slice(s.from, s.to));
    expect(save({ ...now, doc }).text).toBe("a\n\n\nB\n\nc\n");
    expect(step(old.doc, read("a\n\nb\n\nc").doc)).toBeNull();
  });

  it("finds the file a link leads to, inside the project only", () => {
    expect(target("docs/a.md", "b.md#x")).toBe("docs/b.md");
    expect(target("docs/a.md", "../src/my%20file.rs")).toBe("src/my file.rs");
    expect(target("docs/a.md", "/README.md")).toBe("README.md");
    for (const no of ["../../x", "https://x.example", "#here", "mailto:a", "javascript:alert(1)", "//host/x", "C:\\x", ""]) expect(target("docs/a.md", no)).toBeNull();
    const files = ["docs/deep/Plan.md", "docs/plan.md", "plan.rs", "docs/plan-b.md"];
    expect(wikiFile("Plan#Part", files)).toBe("docs/plan.md");
    expect(wikiFile("deep/plan", files)).toBe("docs/deep/Plan.md");
    expect(wikiFile("nothing", files)).toBeNull();
  });
});
