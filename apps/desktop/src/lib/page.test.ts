import { EditorState, TextSelection } from "prosemirror-state";
import { describe, expect, it } from "vitest";
import { read, save, schema } from "./markdown";
import { asked, choose, copied, link, matching, pasted, plugins, withEnd } from "./page";

/** A page without a screen: typing goes through the same rules and keys. */
function page(text: string) {
  const p = read(text);
  const all = plugins();
  const h = {
    state: EditorState.create({ doc: withEnd(p.doc), plugins: all }),
    composing: false,
    endOfTextblock: () => false,
    dispatch: (tr: Parameters<EditorState["apply"]>[0]) => void (h.state = h.state.apply(tr)),
    text: () => save({ ...p, doc: h.state.doc }).text,
    end() {
      h.dispatch(h.state.tr.setSelection(TextSelection.atEnd(h.state.doc)));
      return h;
    },
    /** Puts the cursor after some text. */
    after(what: string) {
      let at = -1;
      h.state.doc.descendants((n, pos) => {
        const i = n.isText ? n.text!.indexOf(what) : -1;
        if (i >= 0 && at < 0) at = pos + i + what.length;
      });
      h.dispatch(h.state.tr.setSelection(TextSelection.create(h.state.doc, at)));
      return h;
    },
    type(s: string) {
      for (const c of s) {
        const { from, to } = h.state.selection;
        const taken = all.some((x) => x.props.handleTextInput?.call(x as never, h as never, from, to, c, () => h.state.tr.insertText(c)));
        if (!taken) h.dispatch(h.state.tr.insertText(c, from, to));
      }
      return h;
    },
    key(key: string, shiftKey = false) {
      const e = { key, shiftKey, ctrlKey: false, altKey: false, metaKey: false, keyCode: 0, preventDefault() {} };
      return all.some((x) => x.props.handleKeyDown?.call(x as never, h as never, e as never));
    },
    slash(query: string) {
      h.type(`/${query}`);
      const a = asked(h.state)!;
      choose(h, a, matching(h.state, a.query)[0]!);
      return h;
    },
  };
  return h;
}

describe("a Markdown page", () => {
  it("inserts a table from the slash menu", () => {
    const h = page("# Plan\n").end().slash("tab").type("Name");
    h.key("Tab");
    h.type("Size");
    expect(h.text()).toBe(
      ["# Plan", "", "| Name | Size |     |", "| ---- | ---- | --- |", "|      |      |     |", "|      |      |     |", ""].join("\n"),
    );
  });

  it("goes through a table with Tab and Enter, and grows it", () => {
    const h = page("| a | b |\n|---|--:|\n| 1 | 2 |\n").after("2");
    h.key("Tab");
    h.type("3");
    h.key("Enter");
    h.type("4");
    expect(read(h.text()).doc.firstChild!.children.map((r) => r.children.map((c) => c.textContent))).toEqual([
      ["a", "b"],
      ["1", "2"],
      ["3", ""],
      ["4", ""],
    ]);
    // The new cells stand where their column does.
    expect(h.text().split("\n")[3]).toMatch(/^\| 3 +\| +\|$/);
    const names = matching(h.state, "").map((a) => a.id);
    expect(names).toContain("no-row");
    expect(names).not.toContain("table");
    h.after("a");
    expect(matching(h.state, "").map((a) => a.id)).not.toContain("no-row");
  });

  it("offers what fits, best first, and only where it can be done", () => {
    const h = page("").end().type("/he");
    expect(matching(h.state, "he").map((a) => a.id)).toEqual(["h1", "h2", "h3"]);
    expect(matching(h.state, "todo").map((a) => a.id)).toEqual(["tasks"]);
    expect(matching(h.state, "nothing")).toEqual([]);
    expect(asked(page("```\nx\n```\n").after("x").type("/").state)).toBeNull();
    expect(asked(page("a").after("a").type("/b").state)).toBeNull();
    expect(asked(page("a").after("a").type(" /b").state)).toMatchObject({ what: "blocks", query: "b" });
  });

  it("makes each block the menu offers, and reads it back", () => {
    for (const a of matching(page("").end().state, "")) {
      if (a.id === "wiki") continue;
      const h = page("before\n").end();
      h.key("Enter");
      h.type("/");
      choose(h, asked(h.state)!, a);
      if (a.id !== "rule") h.type("x");
      const back = withEnd(read(h.text()).doc);
      expect(back.children.map((c) => c.type.name), a.id).toEqual(withEnd(h.state.doc).children.map((c) => c.type.name));
      expect(h.text().startsWith("before\n\n"), a.id).toBe(true);
    }
  });

  it("turns what is typed into blocks", () => {
    const typed = (s: string) => page("").end().type(s).text();
    expect(typed("## Two")).toBe("## Two\n");
    expect(typed("* one")).toBe("* one\n");
    expect(typed("3) three")).toBe("3) three\n");
    expect(typed("[ ] do it")).toBe("- [ ] do it\n");
    expect(typed("- [x] did it")).toBe("- [x] did it\n");
    expect(typed("> [!tip] text")).toBe("> [!TIP]\n> text\n");
    expect(typed("---after")).toBe("---\n\nafter\n");
    expect(typed("some **bold** and *it* `co*de` ~~no~~.")).toBe("some **bold** and *it* `co*de` ~~no~~.\n");
    expect(typed("**b** x")).toBe("**b** x\n");
    expect(typed("2 * 3 * 4 snake_case_name")).toBe("2 * 3 * 4 snake_case_name\n");
    expect(typed("see [[Plan|the plan]]!")).toBe("see [[Plan|the plan]]!\n");
  });

  it("goes on with a list, and a new task is open", () => {
    const h = page("- [x] a\n").after("a");
    h.key("Enter");
    h.type("b");
    expect(h.text()).toBe("- [x] a\n- [ ] b\n");
    h.key("Tab");
    expect(h.text()).toBe("- [x] a\n  - [ ] b\n");
    h.key("Tab", true);
    h.key("Enter");
    h.key("Enter");
    h.type("end");
    expect(h.text()).toBe("- [x] a\n- [ ] b\n\nend\n");
  });

  it("finds a block by several words", () => {
    const h = page("| a | b |\n|---|---|\n| c | d |\n").after("c");
    h.type(" /del col");
    const at = asked(h.state)!;
    expect(at.query).toBe("del col");
    expect(matching(h.state, at.query).map((x) => x.id)).toEqual(["no-column"]);
    choose(h, at, matching(h.state, at.query)[0]!);
    expect(h.text()).toBe("| b   |\n| --- |\n| d   |\n");
    // A path, and a slash on its own, ask for nothing that is there.
    const p = page("").end();
    p.type("see /usr bin");
    expect(matching(p.state, asked(p.state)!.query)).toEqual([]);
  });

  it("joins a list to the one it touches", () => {
    const h = page("- a\n\ntext\n\n- b\n").after("text");
    h.dispatch(h.state.tr.setSelection(TextSelection.create(h.state.doc, h.state.selection.$from.start())));
    h.slash("list");
    expect(h.text()).toBe("- a\n- text\n- b\n");
  });

  it("links to a page that was chosen", () => {
    const h = page("").end().type("see [[pl");
    const a = asked(h.state)!;
    expect(a).toMatchObject({ what: "pages", query: "pl" });
    link(h, a, "Plan");
    expect(h.type("now").text()).toBe("see [[Plan]] now\n");
  });

  it("takes and gives Markdown", () => {
    const h = page("").end();
    h.dispatch(h.state.tr.replaceSelection(pasted("## H\r\n\r\n- a\r\n- b")));
    expect(h.text()).toContain("- a\n- b");
    const all = h.state.doc.slice(0, h.state.doc.content.size);
    expect(copied(all)).toContain("## H\n\n- a\n- b");
    expect(copied(page("one *two*\n").state.doc.slice(1, 8))).toBe("one two");
    expect(schema.nodes.wiki).toBeDefined();
  });
});
