/** Markdown as a page that can be edited (row O-D03). Each block remembers how
 *  it was written: only a block that was changed is written anew, so the rest
 *  of the user's file stays as it is, letter for letter. What this page has no
 *  block for (HTML, front matter, footnotes) is shown and kept as its source. */
import MarkdownIt, { type StateBlock, type StateInline, type Token } from "markdown-it";
import { MarkdownSerializer, type MarkdownSerializerState } from "prosemirror-markdown";
import { Fragment, type Mark, type Node, type NodeSpec, Schema } from "prosemirror-model";
import { tableNodes } from "prosemirror-tables";

export const CALLOUTS = ["note", "tip", "important", "warning", "caution"] as const;

const flat = (text: string): [string, Record<string, string>, string] => ["span", { class: "md-soft" }, text];
const align = (el: HTMLElement) => (["left", "center", "right"].includes(el.style.textAlign) ? el.style.textAlign : null);

const list = (more: NodeSpec): NodeSpec => ({ group: "block", content: "list_item+", ...more });

export const schema = new Schema({
  nodes: {
    doc: { content: "block+" },
    paragraph: { group: "block", content: "inline*", parseDOM: [{ tag: "p" }], toDOM: () => ["p", 0] },
    heading: {
      group: "block",
      content: "inline*",
      defining: true,
      attrs: { level: { default: 1, validate: "number" } },
      parseDOM: [1, 2, 3, 4, 5, 6].map((level) => ({ tag: `h${level}`, attrs: { level } })),
      toDOM: (n) => [`h${n.attrs.level as number}`, 0],
    },
    blockquote: {
      group: "block",
      content: "block+",
      defining: true,
      parseDOM: [{ tag: "blockquote" }],
      toDOM: () => ["blockquote", 0],
    },
    callout: {
      group: "block",
      content: "block+",
      defining: true,
      attrs: {
        kind: { default: "NOTE", validate: "string" },
        fold: { default: "", validate: "string" },
        title: { default: "", validate: "string" },
      },
      parseDOM: [
        {
          tag: "aside[data-kind]",
          contentElement: ".md-callout-body",
          getAttrs: (el) => ({ kind: el.dataset.kind, fold: el.dataset.fold ?? "", title: el.dataset.title ?? "" }),
        },
      ],
      toDOM: (n) => {
        const { kind, fold, title } = n.attrs as Record<string, string>;
        const low = kind!.toLowerCase();
        return [
          "aside",
          { "data-kind": kind, "data-fold": fold, "data-title": title, "data-look": calloutLook(low) },
          ["div", { class: "md-callout-name", contenteditable: "false" }, title || low[0]!.toUpperCase() + low.slice(1)],
          ["div", { class: "md-callout-body" }, 0],
        ];
      },
    },
    bullet_list: list({
      attrs: { tight: { default: true }, bullet: { default: "-", validate: "string" } },
      parseDOM: [{ tag: "ul" }],
      toDOM: () => ["ul", 0],
    }),
    ordered_list: list({
      attrs: { tight: { default: true }, order: { default: 1, validate: "number" }, after: { default: ".", validate: "string" } },
      parseDOM: [{ tag: "ol", getAttrs: (el) => ({ order: Number(el.getAttribute("start") ?? 1) || 1 }) }],
      toDOM: (n) => ["ol", n.attrs.order === 1 ? {} : { start: String(n.attrs.order) }, 0],
    }),
    list_item: {
      content: "paragraph block*",
      defining: true,
      // Null where it is no task.
      attrs: { checked: { default: null } },
      parseDOM: [
        {
          tag: "li",
          getAttrs: (el) => ({ checked: el.dataset.checked ? el.dataset.checked === "true" : null }),
        },
      ],
      toDOM: (n) => ["li", n.attrs.checked === null ? {} : { "data-checked": String(n.attrs.checked) }, 0],
    },
    code_block: {
      group: "block",
      content: "text*",
      marks: "",
      code: true,
      defining: true,
      attrs: { info: { default: "", validate: "string" }, fence: { default: "```", validate: "string" } },
      parseDOM: [{ tag: "pre", preserveWhitespace: "full", getAttrs: (el) => ({ info: el.dataset.info ?? "" }) }],
      toDOM: (n) => ["pre", { "data-info": n.attrs.info as string }, ["code", 0]],
    },
    /** Kept as it is written. */
    source: {
      group: "block",
      content: "text*",
      marks: "",
      code: true,
      defining: true,
      attrs: { what: { default: "HTML", validate: "string" } },
      parseDOM: [{ tag: "pre[data-source]", priority: 60, preserveWhitespace: "full" }],
      toDOM: (n) => ["pre", { "data-source": n.attrs.what as string }, ["code", 0]],
    },
    horizontal_rule: { group: "block", parseDOM: [{ tag: "hr" }], toDOM: () => ["hr"] },
    ...tableNodes({
      tableGroup: "block",
      cellContent: "inline*",
      cellAttributes: {
        align: {
          default: null,
          getFromDOM: align,
          setDOMAttr: (v, attrs) => {
            if (v) attrs.style = `text-align: ${String(v)}`;
          },
        },
      },
    }),
    text: { group: "inline" },
    /** A line that ends in the file, but not on the page. */
    soft_break: { group: "inline", inline: true, selectable: false, toDOM: () => flat(" ") },
    hard_break: {
      group: "inline",
      inline: true,
      selectable: false,
      parseDOM: [{ tag: "br" }],
      toDOM: () => ["br"],
    },
    image: {
      group: "inline",
      inline: true,
      draggable: true,
      attrs: { src: { validate: "string" }, alt: { default: "", validate: "string" }, title: { default: "", validate: "string" } },
      parseDOM: [
        {
          tag: "img[data-src]",
          getAttrs: (el) => ({ src: el.dataset.src, alt: el.getAttribute("alt") ?? "", title: el.title }),
        },
      ],
      toDOM: (n) => ["img", { "data-src": n.attrs.src as string, alt: n.attrs.alt as string, title: n.attrs.title as string }],
    },
    /** `[[page]]`, or `[[page|as it is called here]]`. */
    wiki: {
      group: "inline",
      inline: true,
      attrs: { to: { validate: "string" }, label: { default: "", validate: "string" } },
      parseDOM: [{ tag: "span[data-wiki]", getAttrs: (el) => ({ to: el.dataset.wiki, label: el.dataset.label ?? "" }) }],
      toDOM: (n) => [
        "span",
        { "data-wiki": n.attrs.to as string, "data-label": n.attrs.label as string, title: `${n.attrs.to as string} (Ctrl+click opens it)` },
        (n.attrs.label as string) || (n.attrs.to as string),
      ],
    },
    /** HTML and footnotes inside a line, as they are written. */
    inline_source: {
      group: "inline",
      inline: true,
      attrs: { text: { validate: "string" } },
      parseDOM: [{ tag: "code[data-inline]", priority: 60, getAttrs: (el) => ({ text: el.dataset.inline }) }],
      toDOM: (n) => ["code", { "data-inline": n.attrs.text as string }, n.attrs.text as string],
    },
  },
  marks: {
    link: {
      inclusive: false,
      attrs: { href: { validate: "string" }, title: { default: "", validate: "string" } },
      // Pasted: only what a browser opens as a page, a mail or a file here.
      parseDOM: [{ tag: "a[data-href]", getAttrs: (el) => ({ href: el.dataset.href, title: "" }) }, {
        tag: "a[href]",
        getAttrs: (el) => (/^(https?|mailto):/i.test(el.getAttribute("href") ?? "") ? { href: el.getAttribute("href"), title: "" } : false),
      }],
      // No `href`: a click must not leave the app.
      toDOM: (m) => ["a", { "data-href": m.attrs.href as string, title: `${m.attrs.href as string} (Ctrl+click opens it)` }, 0],
    },
    em: {
      attrs: { by: { default: "*", validate: "string" } },
      parseDOM: [{ tag: "em" }, { tag: "i" }],
      toDOM: () => ["em", 0],
    },
    strong: {
      attrs: { by: { default: "**", validate: "string" } },
      parseDOM: [{ tag: "strong" }, { tag: "b" }],
      toDOM: () => ["strong", 0],
    },
    strike: { parseDOM: [{ tag: "s" }, { tag: "del" }], toDOM: () => ["s", 0] },
    code: { code: true, parseDOM: [{ tag: "code" }], toDOM: () => ["code", 0] },
  },
});
const N = schema.nodes;
const M = schema.marks;

/** Which of the five looks a callout has; Obsidian has more names for them. */
export function calloutLook(kind: string): (typeof CALLOUTS)[number] {
  const k = kind.toLowerCase();
  if ((CALLOUTS as readonly string[]).includes(k)) return k as (typeof CALLOUTS)[number];
  if (["success", "check", "done", "hint"].includes(k)) return "tip";
  if (["question", "help", "faq", "attention"].includes(k)) return "warning";
  if (["danger", "error", "bug", "failure", "fail", "missing"].includes(k)) return "caution";
  return "note";
}

// ---- Reading --------------------------------------------------------------

const md = new MarkdownIt("default", { html: true, linkify: false, typographer: false });

const FOOTNOTE = /^\[\^[^\]\s]+\]:/;
const CALLOUT = /^\[!([A-Za-z][\w-]*)\]([+-]?)[ \t]*([^\n]*)(?:\n|$)/;
const TASK = /^\[([ xX])\][ \t]+(?=\S)/;

// A footnote looks like the address of a link otherwise.
md.block.ruler.before("reference", "footnote", (state: StateBlock, from: number, to: number, quiet: boolean) => {
  const line = (n: number) => state.src.slice(state.bMarks[n]! + state.tShift[n]!, state.eMarks[n]!);
  if (state.sCount[from]! - state.blkIndent >= 4 || !FOOTNOTE.test(line(from))) return false;
  if (quiet) return true;
  let next = from + 1;
  while (next < to && !state.isEmpty(next) && !FOOTNOTE.test(line(next))) next++;
  const t = state.push("footnote_source", "", 0);
  t.map = [from, next];
  t.content = state.getLines(from, next, state.blkIndent, false);
  state.line = next;
  return true;
});
md.inline.ruler.before("link", "footnote", (state: StateInline, quiet: boolean) => {
  const m = /^\[\^[^\]\s]+\]/.exec(state.src.slice(state.pos, state.pos + 200));
  if (!m) return false;
  if (!quiet) state.push("inline_source", "", 0).content = m[0];
  state.pos += m[0].length;
  return true;
});
md.inline.ruler.before("link", "wiki", (state: StateInline, quiet: boolean) => {
  if (state.src[state.pos] !== "[" || state.src[state.pos + 1] !== "[") return false;
  const m = /^\[\[([^[\]|\n]+)(?:\|([^[\]\n]+))?\]\]/.exec(state.src.slice(state.pos, state.pos + 1000));
  if (!m) return false;
  if (!quiet) state.push("wiki", "", 0).meta = { to: m[1], label: m[2] ?? "" };
  state.pos += m[0].length;
  return true;
});
// Before the lines are read: what makes a quote a callout, and an item a task.
md.core.ruler.before("inline", "callouts and tasks", (state) => {
  const t = state.tokens;
  for (let i = 0; i + 2 < t.length; i++) {
    const [open, p, text] = [t[i]!, t[i + 1]!, t[i + 2]!];
    if (p.type !== "paragraph_open" || text.type !== "inline") continue;
    if (open.type === "blockquote_open") {
      const m = CALLOUT.exec(text.content);
      if (!m) continue;
      open.meta = { kind: m[1], fold: m[2], title: m[3]!.trimEnd() };
      text.content = text.content.slice(m[0].length);
      if (!text.content) t.splice(i + 1, 3);
    } else if (open.type === "list_item_open") {
      const m = TASK.exec(text.content);
      if (!m) continue;
      open.meta = { checked: m[1] !== " " };
      text.content = text.content.slice(m[0].length);
    }
  }
});

class Unknown extends Error {}

/** The nodes of a line of text. */
function inline(tokens: Token[], inCell: boolean): Node[] {
  const out: Node[] = [];
  let marks: readonly Mark[] = [];
  const add = (n: Node) => out.push(n.mark(marks));
  const text = (s: string, more: readonly Mark[] = marks) => s && out.push(schema.text(s, more));
  for (const t of tokens) {
    switch (t.type) {
      case "text":
      case "text_special":
        text(t.content);
        break;
      case "code_inline":
        text(t.content, M.code!.create().addToSet(marks));
        break;
      case "softbreak":
        add(N.soft_break!.create());
        break;
      case "hardbreak":
        add(N.hard_break!.create());
        break;
      case "html_inline":
        if (inCell && /^<br\s*\/?>$/i.test(t.content)) add(N.hard_break!.create());
        else add(N.inline_source!.create({ text: t.content }));
        break;
      case "inline_source":
        add(N.inline_source!.create({ text: t.content }));
        break;
      case "wiki":
        add(N.wiki!.create(t.meta as object));
        break;
      case "image":
        add(N.image!.create({ src: t.attrGet("src") ?? "", alt: t.content, title: t.attrGet("title") ?? "" }));
        break;
      case "link_open":
        marks = M.link!.create({ href: t.attrGet("href") ?? "", title: t.attrGet("title") ?? "" }).addToSet(marks);
        break;
      case "em_open":
        marks = M.em!.create({ by: t.markup }).addToSet(marks);
        break;
      case "strong_open":
        marks = M.strong!.create({ by: t.markup }).addToSet(marks);
        break;
      case "s_open":
        marks = M.strike!.create().addToSet(marks);
        break;
      case "link_close":
        marks = M.link!.removeFromSet(marks);
        break;
      case "em_close":
        marks = M.em!.removeFromSet(marks);
        break;
      case "strong_close":
        marks = M.strong!.removeFromSet(marks);
        break;
      case "s_close":
        marks = M.strike!.removeFromSet(marks);
        break;
      default:
        throw new Unknown(t.type);
    }
  }
  return out;
}

/** The blocks of a run of tokens that open and close evenly. */
function blocks(t: Token[]): Node[] {
  const out: Node[] = [];
  for (let i = 0; i < t.length; i++) {
    const open = t[i]!;
    let end = i;
    if (open.nesting === 1) for (let d = 1; d > 0; ) d += t[++end]!.nesting;
    const inside = () => blocks(t.slice(i + 1, end));
    const line = () => inline(t[i + 1]?.children ?? [], false);
    const filled = () => {
      const b = inside();
      return b.length ? b : [N.paragraph!.create()];
    };
    switch (open.type) {
      case "paragraph_open":
        out.push(N.paragraph!.create(null, line()));
        break;
      case "heading_open":
        out.push(N.heading!.create({ level: Number(open.tag.slice(1)) }, line()));
        break;
      case "blockquote_open":
        out.push(open.meta ? N.callout!.create(open.meta as object, filled()) : N.blockquote!.create(null, filled()));
        break;
      case "bullet_list_open":
      case "ordered_list_open": {
        const tight = !t.slice(i, end).some((x) => x.type === "paragraph_open" && x.level === open.level + 2 && !x.hidden);
        out.push(
          open.type === "bullet_list_open"
            ? N.bullet_list!.createChecked({ tight, bullet: open.markup }, inside())
            : N.ordered_list!.createChecked({ tight, order: Number(open.attrGet("start") ?? 1), after: open.markup }, inside()),
        );
        break;
      }
      case "list_item_open": {
        const b = inside();
        // Something else may come first: an item begins with its text.
        if (b[0]?.type !== N.paragraph) {
          if (b.length) throw new Unknown("an item without text");
          b.push(N.paragraph!.create());
        }
        out.push(N.list_item!.createChecked((open.meta as object | null) ?? null, b));
        break;
      }
      case "fence":
        out.push(code(open.content, { info: open.info.trim(), fence: open.markup }));
        break;
      case "code_block":
        out.push(code(open.content, { info: "", fence: "" }));
        break;
      case "html_block":
      case "footnote_source":
        out.push(source(open.content.replace(/\n+$/, ""), open.type === "html_block" ? "HTML" : "Footnote"));
        break;
      case "hr":
        out.push(N.horizontal_rule!.create());
        break;
      case "table_open":
        out.push(N.table!.createChecked(null, rows(t.slice(i + 1, end))));
        break;
      default:
        throw new Unknown(open.type);
    }
    i = end;
  }
  return out;
}
const code = (text: string, attrs: object) => {
  const body = text.replace(/\n$/, "");
  return N.code_block!.create(attrs, body ? schema.text(body) : null);
};
const source = (text: string, what: string) => N.source!.create({ what }, text ? schema.text(text) : null);
function rows(t: Token[]): Node[] {
  const out: Node[] = [];
  let cells: Node[] = [];
  t.forEach((x, i) => {
    if (x.type === "tr_open") cells = [];
    else if (x.type === "tr_close") out.push(N.table_row!.create(null, cells));
    else if (x.type === "th_open" || x.type === "td_open") {
      const a = /text-align:(\w+)/.exec(String(x.attrGet("style") ?? ""))?.[1] ?? null;
      const type = x.type === "th_open" ? N.table_header! : N.table_cell!;
      cells.push(type.create({ align: a }, inline(t[i + 1]?.children ?? [], true)));
    }
  });
  return out;
}

/** How a block was written, and where: between the empty lines around it. */
type Written = { text: string; before: string; after: string; of: object; n: number };
const written = new WeakMap<Node, Written>();

export type Page = {
  doc: Node;
  /** What comes before the first block and after the last. */
  lead: string;
  tail: string;
};

/** The page of a text whose lines end in `\n`. */
export function read(text: string): Page {
  const of = {};
  const found: { node: Node; from: number; to: number }[] = [];
  const lines = text.split("\n");
  // Front matter is a rule and a heading to Markdown.
  let skip = 0;
  if (lines[0] === "---") {
    const end = lines.findIndex((l, i) => i > 0 && l.trimEnd() === "---");
    if (end > 0 && !lines.slice(1, end).some((l) => l.trim() === "")) {
      found.push({ node: source(lines.slice(0, end + 1).join("\n"), "Front matter"), from: 0, to: end + 1 });
      skip = end + 1;
    }
  }
  const tokens = md.parse(lines.slice(skip).join("\n"), {});
  const plain = (from: number, to: number) => source(lines.slice(from, to).join("\n"), "Markdown");
  for (let i = 0; i < tokens.length; i++) {
    const t = tokens[i]!;
    let end = i;
    if (t.nesting === 1) for (let d = 1; d > 0; ) d += tokens[++end]!.nesting;
    const from = t.map![0] + skip;
    let to = t.map![1] + skip;
    // A list counts the empty lines after it as its own.
    while (to > from + 1 && !lines[to - 1]?.trim()) to--;
    let node: Node;
    try {
      node = blocks(tokens.slice(i, end + 1))[0]!;
      node.check();
    } catch {
      node = plain(from, to);
    }
    found.push({ node, from, to });
    i = end;
  }
  // Lines that made no block name the addresses of links.
  let at = 0;
  const all: typeof found = [];
  const between = (to: number) => {
    let a = at;
    let z = to;
    while (a < z && !lines[a]!.trim()) a++;
    while (z > a && !lines[z - 1]!.trim()) z--;
    if (a < z) all.push({ node: plain(a, z), from: a, to: z });
  };
  for (const f of found) {
    between(f.from);
    all.push(f);
    at = f.to;
  }
  between(lines.length);

  const gap = (from: number, to: number) => `\n${lines.slice(from, to).map((l) => `${l}\n`).join("")}`;
  all.forEach((f, n) => {
    const [prev, next] = [all[n - 1], all[n + 1]];
    written.set(f.node, {
      text: lines.slice(f.from, f.to).join("\n"),
      before: prev ? gap(prev.to, f.from) : "",
      after: next ? gap(f.to, next.from) : "",
      of,
      n,
    });
  });
  const [first, last] = [all[0], all.at(-1)];
  return {
    doc: N.doc!.create(null, all.length ? all.map((f) => f.node) : N.paragraph!.create()),
    lead: first ? lines.slice(0, first.from).map((l) => `${l}\n`).join("") : "",
    tail: last ? (last.to < lines.length ? `\n${lines.slice(last.to).join("\n")}` : "") : "\n",
  };
}

// ---- Writing --------------------------------------------------------------

/** Whether a piece of text is read back as only itself. */
function plainText(text: string): boolean {
  const body = text.trim();
  if (!body) return true;
  const t = md.parse(body, {});
  return (
    t.length === 3 &&
    t[0]!.type === "paragraph_open" &&
    (t[1]!.children ?? []).every((c) => c.type === "text") &&
    (t[1]!.children ?? []).map((c) => c.content).join("") === body
  );
}
const escaped = (state: MarkdownSerializerState, text: string, first: boolean) => {
  const s = state.esc(text, first).replace(/<|&(?=#?\w+;)/g, "\\$&");
  return first ? s.replace(/^(\s*\d+)\)(?=\s|$)/, "$1\\)").replace(/^[=|]/, "\\$&") : s;
};

const longest = (text: string, c: string) =>
  Math.max(0, ...[...text.matchAll(new RegExp(`${c}+`, "g"))].map((m) => m[0].length));

function writer(careful: boolean): MarkdownSerializer {
  const table = (state: MarkdownSerializerState, node: Node) => {
    const s = state as unknown as { out: string };
    const cells: string[][] = [];
    node.forEach((row) => {
      const line: string[] = [];
      row.forEach((cell) => {
        const at = s.out;
        s.out = "";
        state.renderInline(cell);
        line.push(s.out.replace(/\\?\|/g, "\\|").replace(/\s*\n\s*/g, " ").trim());
        s.out = at;
      });
      cells.push(line);
    });
    const aligns: (string | null)[] = [];
    node.firstChild!.forEach((c) => aligns.push(c.attrs.align as string | null));
    const wide = aligns.map((_, i) => Math.min(60, Math.max(3, ...cells.map((r) => [...(r[i] ?? "")].length))));
    const pad = (text: string, i: number) => {
      const room = Math.max(0, wide[i]! - [...text].length);
      if (aligns[i] === "right") return " ".repeat(room) + text;
      if (aligns[i] === "center") return " ".repeat(room >> 1) + text + " ".repeat(room - (room >> 1));
      return text + " ".repeat(room);
    };
    const line = (r: string[]) => `| ${r.map(pad).join(" | ")} |`;
    const rule = aligns.map((a, i) => {
      const d = "-".repeat(wide[i]!);
      return a === "left" ? `:${d.slice(1)}` : a === "right" ? `${d.slice(1)}:` : a === "center" ? `:${d.slice(2)}:` : d;
    });
    [line(cells[0]!), `| ${rule.join(" | ")} |`, ...cells.slice(1).map(line)].forEach((l, i) => {
      if (i) state.ensureNewLine();
      state.write(l);
    });
    state.closeBlock(node);
  };
  const lines = (state: MarkdownSerializerState, node: Node, text: string) => {
    state.text(text, false);
    state.closeBlock(node);
  };
  const by = (m: Mark) => m.attrs.by as string;
  return new MarkdownSerializer(
    {
      paragraph(state, node) {
        state.renderInline(node);
        state.closeBlock(node);
      },
      heading(state, node) {
        state.write(`${"#".repeat(node.attrs.level as number)} `);
        state.renderInline(node, false);
        state.closeBlock(node);
      },
      blockquote(state, node) {
        state.wrapBlock("> ", null, node, () => state.renderContent(node));
      },
      callout(state, node) {
        const { kind, fold, title } = node.attrs as Record<string, string>;
        state.wrapBlock("> ", null, node, () => {
          state.write(`[!${kind}]${fold}${title ? ` ${title}` : ""}`);
          if (node.firstChild!.type === N.paragraph) state.ensureNewLine();
          else state.closeBlock(node);
          state.renderContent(node);
        });
      },
      bullet_list(state, node) {
        const b = `${node.attrs.bullet as string} `;
        state.renderList(node, "  ", () => b);
      },
      ordered_list(state, node) {
        const start = node.attrs.order as number;
        const wide = String(start + node.childCount - 1).length + 2;
        state.renderList(node, " ".repeat(wide), (i) => {
          const n = `${start + i}${node.attrs.after as string}`;
          return n + " ".repeat(wide - n.length);
        });
      },
      list_item(state, node) {
        const c = node.attrs.checked as boolean | null;
        if (c !== null) state.write(c ? "[x] " : "[ ] ");
        state.renderContent(node);
      },
      code_block(state, node) {
        const { info, fence } = node.attrs as Record<string, string>;
        const text = node.textContent;
        // Four spaces cannot say an empty first line, or a language.
        if (!fence && !info && text && !/^\s*\n|\n\s*$/.test(text)) {
          state.wrapBlock("    ", null, node, () => state.text(text, false));
          return;
        }
        const c = fence?.[0] === "~" ? "~" : "`";
        const f = c.repeat(Math.max(3, fence?.length ?? 0, longest(text, c) + 1 > 3 ? longest(text, c) + 1 : 0));
        state.write(`${f}${info}`);
        state.ensureNewLine();
        if (text) state.text(text, false);
        state.ensureNewLine();
        state.write(f);
        state.closeBlock(node);
      },
      source: (state, node) => lines(state, node, node.textContent),
      horizontal_rule: (state, node) => lines(state, node, "---"),
      table,
      text(state, node, parent, i) {
        const text = node.text ?? "";
        const raw = !careful && plainText(text);
        const first = i === 0 || /_break$/.test(parent.child(i - 1).type.name);
        state.text(raw ? text : escaped(state, text, first), false);
      },
      soft_break: (state) => state.write("\n"),
      hard_break(state, _, parent) {
        state.write(parent.type.spec.tableRole ? "<br>" : "\\\n");
      },
      image(state, node) {
        const { src, alt, title } = node.attrs as Record<string, string>;
        state.write(`![${state.esc(alt ?? "")}](${address(src!, title!)})`);
      },
      wiki(state, node) {
        const { to, label } = node.attrs as Record<string, string>;
        state.write(`[[${to}${label ? `|${label}` : ""}]]`);
      },
      inline_source: (state, node) => state.write(node.attrs.text as string),
    },
    {
      em: { open: (_, m) => by(m), close: (_, m) => by(m), mixable: true, expelEnclosingWhitespace: true },
      strong: { open: (_, m) => by(m), close: (_, m) => by(m), mixable: true, expelEnclosingWhitespace: true },
      strike: { open: "~~", close: "~~", mixable: true, expelEnclosingWhitespace: true },
      link: {
        open: (_, m, parent, index) => (bare(m, parent, index) ? "<" : "["),
        close: (_, m, parent, index) =>
          bare(m, parent, index) ? ">" : `](${address(m.attrs.href as string, m.attrs.title as string)})`,
        mixable: true,
      },
      code: {
        open: (_, __, parent, index) => ticks(parent.child(index), "open"),
        close: (_, __, parent, index) => ticks(parent.child(index - 1), "close"),
        escape: false,
      },
    },
    { hardBreakNodeName: "hard_break", strict: true },
  );
}
/** An address on its own, as in `<https://…>`. */
function bare(m: Mark, parent: Node, index: number): boolean {
  const href = m.attrs.href as string;
  if (m.attrs.title || !/^[a-z][a-z0-9+.-]+:\S+$/i.test(href)) return false;
  // Asked for at its beginning and again after its end.
  const holds = (i: number) =>
    i >= 0 && i < parent.childCount && parent.child(i).text === href && parent.child(i).marks.length === 1 && m.isInSet(parent.child(i).marks);
  return holds(index) || holds(index - 1);
}
const address = (to: string, title: string) => {
  const safe = to === "" || /[\s()<>]/.test(to) ? `<${to.replace(/[<>]/g, "\\$&")}>` : to;
  return title ? `${safe} "${title.replace(/"/g, '\\"')}"` : safe;
};
function ticks(n: Node, side: "open" | "close"): string {
  const text = n.text ?? "";
  const t = "`".repeat(longest(text, "`") + 1);
  const room = /^`|`$/.test(text) || (/^ .* $/.test(text) && text.trim()) ? " " : "";
  return side === "open" ? t + room : room + t;
}
const plainWriter = writer(false);
const carefulWriter = writer(true);

/** A block without what a file cannot say: paragraphs with nothing in them. */
function tidy(n: Node): Node {
  if (n.isTextblock || n.isLeaf) return n;
  const kids: Node[] = [];
  if (n.type === N.table) {
    // The first row names the columns, and says where their text stands.
    const head = n.firstChild!;
    n.forEach((row, _, i) => {
      const cells = row.children.slice(0, head.childCount);
      while (cells.length < head.childCount) cells.push(N.table_cell!.create());
      const type = i ? N.table_cell! : N.table_header!;
      kids.push(row.copy(Fragment.from(cells.map((c, k) => type.create({ align: head.child(k).attrs.align as string | null }, c.content)))));
    });
    return n.copy(Fragment.from(kids));
  }
  n.forEach((k, _, i) => {
    if (!(k.type === N.paragraph && !k.childCount && (n.type !== N.list_item || i > 0) && n.childCount > 1)) kids.push(tidy(k));
  });
  return n.copy(Fragment.from(kids.length ? kids : n.firstChild ? [tidy(n.firstChild)] : []));
}

const anew = new WeakMap<Node, string>();
/** A changed block, written so that it is read back as the same block. */
function write(node: Node): string {
  const known = anew.get(node);
  if (known !== undefined) return known;
  const one = N.doc!.create(null, tidy(node));
  let text = plainWriter.serialize(one, { tightLists: true });
  if (node.type !== N.source && !reads(text, one)) {
    const sure = carefulWriter.serialize(one, { tightLists: true });
    if (reads(sure, one)) text = sure;
  }
  anew.set(node, text);
  return text;
}
const reads = (text: string, doc: Node) => read(text).doc.eq(doc);

/** What comes between two blocks: the lines that were there, as long as the
 *  two are still read as two. */
function between(a: Node, z: Node, texts: [string, string]): string {
  const [wa, wz] = [written.get(a), written.get(z)];
  if (wa && wz && wa.of === wz.of && wa.n + 1 === wz.n) return wa.after;
  const two = (sep: string) => {
    const d = read(texts[0] + sep + texts[1]).doc;
    return d.childCount === 2 && d.child(0).type === a.type && d.child(1).type === z.type;
  };
  for (const sep of new Set([wa?.after || wz?.before || "\n\n", "\n\n"])) if (two(sep)) return sep;
  // Two lists, or a list and code, would become one.
  const apart = "\n\n<!-- -->\n\n";
  return read(texts[0] + apart + texts[1]).doc.childCount === 3 ? apart : "\n\n";
}

/** A page as text, and the lines each of its blocks takes, from 1. A block
 *  with nothing in it takes none. */
export function save(p: Page): { text: string; lines: ({ from: number; to: number } | null)[] } {
  let text = p.lead;
  let line = 1 + (p.lead.match(/\n/g)?.length ?? 0);
  const lines: ({ from: number; to: number } | null)[] = [];
  let last: { node: Node; text: string } | null = null;
  p.doc.forEach((node) => {
    if (node.type === N.paragraph && !node.childCount) return void lines.push(null);
    const own = written.get(node)?.text ?? write(node);
    if (!own) return void lines.push(null);
    if (last) {
      const sep = between(last.node, node, [last.text, own]);
      text += sep;
      line += sep.match(/\n/g)?.length ?? 0;
    }
    const tall = own.match(/\n/g)?.length ?? 0;
    lines.push({ from: line, to: line + tall });
    text += own;
    line += tall;
    last = { node, text: own };
  });
  return { text: last ? text + p.tail : "", lines };
}

/** The blocks that differ between two pages, as a step from one to the
 *  other. The blocks that stay learn how they are written now. */
export function step(old: Node, now: Node): { from: number; to: number; content: Fragment } | null {
  const learn = (a: Node, b: Node) => {
    const w = written.get(b);
    if (w) written.set(a, w);
    else written.delete(a);
  };
  let a = 0;
  let from = 0;
  while (a < old.childCount && a < now.childCount && old.child(a).eq(now.child(a))) {
    learn(old.child(a), now.child(a));
    from += old.child(a++).nodeSize;
  }
  let z = 0;
  let to = old.content.size;
  const most = Math.min(old.childCount, now.childCount) - a;
  while (z < most && old.child(old.childCount - 1 - z).eq(now.child(now.childCount - 1 - z))) {
    const n = old.child(old.childCount - 1 - z);
    learn(n, now.child(now.childCount - 1 - z));
    to -= n.nodeSize;
    z++;
  }
  if (from === to && a + z === now.childCount) return null;
  const kids: Node[] = [];
  for (let i = a; i < now.childCount - z; i++) kids.push(now.child(i));
  return { from, to, content: Fragment.from(kids) };
}

/** Which file a link leads to, from the file it is in; null for a link to a
 *  page of the web or a place in this file. */
export function target(from: string, href: string): string | null {
  if (/^[a-z][a-z0-9+.-]*:|^\/\/|^#/i.test(href)) return null;
  let path = href.replace(/[?#].*$/, "");
  try {
    path = decodeURIComponent(path);
  } catch {
    // As it is written.
  }
  if (!path || path.includes("\\") || path.includes("\0")) return null;
  const parts = path.startsWith("/") ? [] : from.split("/").slice(0, -1);
  for (const p of path.split("/")) {
    if (!p || p === ".") continue;
    // Not out of the project.
    if (p !== "..") parts.push(p);
    else if (parts.pop() === undefined) return null;
  }
  return parts.join("/") || null;
}

/** The file a wiki link names, among those whose path holds that name: the
 *  nearest to the project's folder. */
export function wikiFile(to: string, paths: string[]): string | null {
  const name = to.replace(/#.*$/, "").trim().replace(/\.md$/i, "").toLowerCase();
  if (!name) return null;
  const fits = paths.filter((p) => {
    const q = p.replace(/\.(md|markdown|mdx)$/i, "");
    return q !== p && (q.toLowerCase() === name || q.toLowerCase().endsWith(`/${name}`));
  });
  return fits.sort((a, b) => a.split("/").length - b.split("/").length || a.localeCompare(b))[0] ?? null;
}

export const isMarkdown = (name: string) => /\.(md|markdown)$/i.test(name);
