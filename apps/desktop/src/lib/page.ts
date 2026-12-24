/** What can be done on a Markdown page: the slash menu, the keys and what is
 *  turned into a block while it is typed. It knows no screen. */
import { baseKeymap, chainCommands, exitCode, setBlockType, toggleMark, wrapIn } from "prosemirror-commands";
import { history, redo, undo } from "prosemirror-history";
import { InputRule, inputRules, textblockTypeInputRule, undoInputRule, wrappingInputRule } from "prosemirror-inputrules";
import { keymap } from "prosemirror-keymap";
import { type Attrs, type MarkType, type Node, Slice } from "prosemirror-model";
import { liftListItem, sinkListItem, splitListItem, wrapInList } from "prosemirror-schema-list";
import { type Command, type EditorState, Plugin, TextSelection, type Transaction } from "prosemirror-state";
import {
  TableMap,
  addColumnAfter,
  addColumnBefore,
  addRowAfter,
  addRowBefore,
  deleteColumn,
  deleteRow,
  deleteTable,
  goToNextCell,
  isInTable,
  selectedRect,
  tableEditing,
} from "prosemirror-tables";
import { CALLOUTS, read, save, schema } from "./markdown";

const N = schema.nodes;
const M = schema.marks;

export type Act = {
  id: string;
  name: string;
  /** Found by these too. */
  words: string;
  run: Command;
};

const heading = (level: number, words: string): Act => ({
  id: `h${level}`,
  name: `Heading ${level}`,
  words: `h${level} title ${words}`,
  run: setBlockType(N.heading!, { level }),
});

/** Puts a block where the empty line is, or after the line. */
const put =
  (make: () => Node[], inside: (at: number, tr: Transaction) => number): Command =>
  (state, dispatch) => {
    const { $from } = state.selection;
    if (!$from.parent.isTextblock || $from.depth === 0 || $from.parent.type.spec.code) return false;
    const place = $from.node(-1);
    const i = $from.index(-1);
    const nodes = make();
    const instead = !$from.parent.childCount;
    if (!place.canReplaceWith(instead ? i : i + 1, i + 1, nodes[0]!.type)) return false;
    if (dispatch) {
      const at = instead ? $from.before() : $from.after();
      const tr = state.tr.replaceWith(at, $from.after(), nodes);
      dispatch(tr.setSelection(TextSelection.near(tr.doc.resolve(inside(at, tr)))).scrollIntoView());
    }
    return true;
  };

const table = () => {
  const row = (type: typeof N.table_cell) => N.table_row!.create(null, [0, 1, 2].map(() => type!.create()));
  return [N.table!.create(null, [row(N.table_header), row(N.table_cell), row(N.table_cell)])];
};

const tasks: Command = (state, dispatch) =>
  wrapInList(N.bullet_list!)(
    state,
    dispatch &&
      ((tr) => {
        const { $from } = tr.selection;
        for (let d = $from.depth; d > 0; d--)
          if ($from.node(d).type === N.list_item) {
            tr.setNodeMarkup($from.before(d), null, { checked: false });
            break;
          }
        dispatch(tr);
      }),
  );

/** Whether the cursor is in the first row, which names the columns. */
const atHead = (state: EditorState) => isInTable(state) && selectedRect(state).top === 0;
const notAtHead =
  (c: Command): Command =>
  (state, dispatch) =>
    !atHead(state) && c(state, dispatch);

export const ACTS: Act[] = [
  { id: "row", name: "Row below", words: "table add insert", run: addRowAfter },
  { id: "row-up", name: "Row above", words: "table add insert", run: notAtHead(addRowBefore) },
  { id: "column", name: "Column to the right", words: "table add insert", run: addColumnAfter },
  { id: "column-left", name: "Column to the left", words: "table add insert", run: addColumnBefore },
  { id: "no-row", name: "Delete this row", words: "table remove", run: notAtHead(deleteRow) },
  { id: "no-column", name: "Delete this column", words: "table remove", run: deleteColumn },
  { id: "no-table", name: "Delete this table", words: "table remove", run: deleteTable },
  { id: "text", name: "Text", words: "paragraph plain", run: setBlockType(N.paragraph!) },
  heading(1, "big"),
  heading(2, "middle"),
  heading(3, "small"),
  { id: "list", name: "List", words: "bullet unordered", run: wrapInList(N.bullet_list!) },
  { id: "numbers", name: "Numbered list", words: "ordered 1.", run: wrapInList(N.ordered_list!) },
  {
    id: "table",
    name: "Table",
    words: "grid rows columns",
    run: put(table, (at) => at + 3),
  },
  { id: "tasks", name: "Task list", words: "todo checkbox check", run: tasks },
  { id: "code", name: "Code", words: "block fence program", run: setBlockType(N.code_block!, { info: "", fence: "```" }) },
  {
    id: "diagram",
    name: "Diagram",
    words: "mermaid flowchart chart graph",
    run: put(
      () => [N.code_block!.create({ info: "mermaid" }, schema.text("flowchart LR\n  A[Start] --> B[End]"))],
      (at) => at + 1,
    ),
  },
  { id: "quote", name: "Quote", words: "blockquote citation", run: wrapIn(N.blockquote!) },
  ...CALLOUTS.map((kind) => ({
    id: kind,
    name: kind[0]!.toUpperCase() + kind.slice(1),
    words: "callout admonition alert box",
    run: wrapIn(N.callout!, { kind: kind.toUpperCase() }),
  })),
  {
    id: "rule",
    name: "Divider",
    words: "line horizontal rule separator hr",
    run: put(
      () => [N.horizontal_rule!.create(), N.paragraph!.create()],
      (at) => at + 2,
    ),
  },
  {
    id: "wiki",
    name: "Link to a page",
    words: "wiki file document",
    run: (state, dispatch) => {
      if (state.selection.$from.parent.type.spec.code) return false;
      dispatch?.(state.tr.insertText("[["));
      return true;
    },
  },
];

/** What is typed at the cursor that asks for a menu: `/tab`, or `[[pla`. */
export type Asked = { what: "blocks" | "pages"; from: number; to: number; query: string };
export function asked(state: EditorState): Asked | null {
  const s = state.selection;
  if (!(s instanceof TextSelection) || !s.empty || s.$from.parent.type.spec.code) return null;
  if (M.code!.isInSet(s.$from.marks())) return null;
  const before = s.$from.parent.textBetween(0, s.$from.parentOffset, undefined, "\ufffc");
  const pages = /\[\[([^[\]\n]{0,80})$/.exec(before);
  if (pages) return { what: "pages", from: s.from - pages[0].length, to: s.from, query: pages[1]! };
  const blocks = /(?:^|\s)\/((?:[\w-]{1,20}(?: [\w-]{0,20}){0,3})?)$/.exec(before);
  if (blocks) return { what: "blocks", from: s.from - blocks[1]!.length - 1, to: s.from, query: blocks[1]! };
  return null;
}

/** What fits what was typed and can be done here: names that begin with it
 *  first. */
export function matching(state: EditorState, query: string): Act[] {
  const q = query.toLowerCase().trim();
  const parts = q.split(/ +/);
  const rank = (a: Act) => {
    const name = a.name.toLowerCase();
    if (name.startsWith(q)) return 0;
    const all = (words: string[]) => parts.every((p) => words.some((w) => w.startsWith(p)));
    if (all(name.split(" "))) return 1;
    return all(`${name} ${a.words}`.split(" ")) ? 2 : 3;
  };
  return ACTS.map((a, i) => ({ a, i, r: rank(a) }))
    .filter((x) => x.r < 3 && x.a.run(state))
    .sort((x, y) => x.r - y.r || x.i - y.i)
    .map((x) => x.a);
}

type Host = { state: EditorState; dispatch: (tr: Transaction) => void };
/** Does it, in the place of what was typed to find it. */
export function choose(host: Host, at: Asked, act: Act) {
  host.dispatch(host.state.tr.delete(at.from, at.to));
  act.run(host.state, host.dispatch);
}
export function link(host: Host, at: Asked, to: string) {
  const tr = host.state.tr.replaceWith(at.from, at.to, N.wiki!.create({ to }));
  host.dispatch(tr.insertText(" ").scrollIntoView());
}

// ---- Keys -----------------------------------------------------------------

/** Enter in a table goes to the row below, and makes one at the end. */
const downTable: Command = (state, dispatch, view) => {
  if (!isInTable(state)) return false;
  if (!dispatch) return true;
  const go = (s: EditorState) => {
    const r = selectedRect(s);
    if (r.bottom >= r.map.height) return false;
    const cell = r.map.map[r.bottom * r.map.width + r.left]!;
    dispatch(s.tr.setSelection(TextSelection.near(s.doc.resolve(r.tableStart + cell + 1))).scrollIntoView());
    return true;
  };
  if (go(state)) return true;
  addRowAfter(state, dispatch);
  if (view) go(view.state);
  return true;
};
/** Tab goes to the next cell, and from the last one to a new row. */
const nextTable: Command = (state, dispatch, view) => {
  if (!isInTable(state)) return false;
  if (goToNextCell(1)(state, dispatch)) return true;
  addRowAfter(state, dispatch);
  if (view) goToNextCell(1)(view.state, dispatch);
  return true;
};

const nextItem: Command = (state, dispatch) => {
  const { $from } = state.selection;
  const item = $from.depth > 1 ? $from.node(-1) : null;
  if (item?.type !== N.list_item) return false;
  return splitListItem(N.list_item!, { checked: item.attrs.checked === null ? null : false })(state, dispatch);
};
const lineBreak: Command = chainCommands(exitCode, (state, dispatch) => {
  dispatch?.(state.tr.replaceSelectionWith(N.hard_break!.create()).scrollIntoView());
  return true;
});
const twoSpaces: Command = (state, dispatch) => {
  if (!state.selection.$from.parent.type.spec.code) return false;
  dispatch?.(state.tr.insertText("  "));
  return true;
};

/** Bold, italic and the like, in the words of this file. */
export const mark = (type: MarkType, attrs?: Attrs) => toggleMark(type, attrs);

const KEYS: Record<string, Command> = {
  "Mod-z": undo,
  "Shift-Mod-z": redo,
  "Mod-y": redo,
  "Mod-b": mark(M.strong!),
  "Mod-i": mark(M.em!),
  "Mod-e": mark(M.code!),
  "Mod-Shift-x": mark(M.strike!),
  Backspace: undoInputRule,
  Enter: chainCommands(downTable, nextItem),
  "Shift-Enter": lineBreak,
  "Mod-Enter": lineBreak,
  Tab: chainCommands(nextTable, sinkListItem(N.list_item!), twoSpaces),
  "Shift-Tab": chainCommands(goToNextCell(-1), liftListItem(N.list_item!)),
};

// ---- What becomes a block while it is typed -------------------------------

function markRule(at: RegExp, type: MarkType): InputRule {
  return new InputRule(at, (state, m, start, end) => {
    const inner = m[1]!;
    const lead = m[0].indexOf(m[0].trimStart()[0]!) + (/^[^*_~`]/.test(m[0]) ? 1 : 0);
    const from = start + (/^\s/.test(m[0]) ? lead - 1 : lead);
    const { $from } = state.selection;
    if (!$from.parent.type.allowsMarkType(type) || M.code!.isInSet($from.marks())) return null;
    const tr = state.tr.replaceWith(from, end, schema.text(inner, [...$from.marks(), type.create()]));
    return tr.removeStoredMark(type);
  });
}

const RULES = [
  textblockTypeInputRule(/^(#{1,6})\s$/, N.heading!, (m) => ({ level: m[1]!.length })),
  textblockTypeInputRule(/^```$/, N.code_block!),
  wrappingInputRule(/^>\s$/, N.blockquote!),
  wrappingInputRule(/^([-+*])\s$/, N.bullet_list!, (m) => ({ bullet: m[1] })),
  wrappingInputRule(
    /^(\d{1,9})([.)])\s$/,
    N.ordered_list!,
    (m) => ({ order: Number(m[1]), after: m[2] }),
    (m, n) => n.childCount + (n.attrs.order as number) === Number(m[1]),
  ),
  // In an item, or on a line of its own.
  new InputRule(/^\[([ xX]?)\]\s$/, (state, m, start, end) => {
    const $at = state.doc.resolve(start);
    const checked = /x/i.test(m[1]!);
    if ($at.node(-1).type === N.list_item && $at.index(-1) === 0)
      return state.tr.delete(start, end).setNodeMarkup($at.before(-1), null, { checked });
    if ($at.parent.type !== N.paragraph) return null;
    const tr = state.tr.delete(start, end);
    let done = false;
    wrapInList(N.bullet_list!)(state.apply(tr), (t) => {
      for (const s of t.steps) tr.step(s);
      done = true;
    });
    const $now = tr.selection.$from;
    return done ? tr.setNodeMarkup($now.before(-1), null, { checked }) : null;
  }),
  new InputRule(/^\[!([A-Za-z]+)\]\s$/, (state, m, start, end) => {
    const $at = state.doc.resolve(start);
    if ($at.node(-1).type !== N.blockquote || $at.index(-1) !== 0) return null;
    return state.tr.delete(start, end).setNodeMarkup($at.before(-1), N.callout!, { kind: m[1]!.toUpperCase() });
  }),
  new InputRule(/^---$/, (state, _, start) => {
    const $at = state.doc.resolve(start);
    if ($at.parent.type !== N.paragraph || !$at.node(-1).canReplaceWith($at.index(-1), $at.index(-1), N.horizontal_rule!)) return null;
    // The third stroke is not in the text yet.
    return state.tr.delete(start, $at.end()).insert($at.before(), N.horizontal_rule!.create());
  }),
  new InputRule(/\[\[([^[\]|\n]+)(?:\|([^[\]\n]+))?\]\]$/, (state, m, start, end) =>
    state.tr.replaceWith(start, end, N.wiki!.create({ to: m[1], label: m[2] ?? "" })),
  ),
  markRule(/(?:^|[^*\w])\*\*([^*\s](?:[^*]*[^*\s])?)\*\*$/, M.strong!),
  markRule(/(?:^|[^*\w])\*([^*\s](?:[^*]*[^*\s])?)\*$/, M.em!),
  markRule(/(?:^|[^~\w])~~([^~\s](?:[^~]*[^~\s])?)~~$/, M.strike!),
  markRule(/(?:^|[^`\w])`([^`\s](?:[^`]*[^`\s])?)`$/, M.code!),
];

/** Where two lists touch that are one in the file. */
function touching(n: Node, start: number): number | null {
  let at = start;
  for (let i = 0; i < n.childCount; i++) {
    const k = n.child(i);
    const next = n.maybeChild(i + 1);
    const list = k.type === N.bullet_list || k.type === N.ordered_list;
    if (list && next?.type === k.type && next.attrs.bullet === k.attrs.bullet && next.attrs.after === k.attrs.after)
      return at + k.nodeSize;
    const inside = k.isTextblock || k.isLeaf ? null : touching(k, at + 1);
    if (inside !== null) return inside;
    at += k.nodeSize;
  }
  return null;
}
/** Two lists that touch are one, as they are in the file; and there is always
 *  a line to write on at the end. */
const settle = new Plugin({
  appendTransaction(all, _, state) {
    if (!all.some((t) => t.docChanged)) return null;
    const { tr } = state;
    for (let at = touching(tr.doc, 0); at !== null; at = touching(tr.doc, 0)) tr.join(at);
    if (withEnd(tr.doc) !== tr.doc) tr.insert(tr.doc.content.size, N.paragraph!.create());
    return tr.docChanged ? tr : null;
  },
});

/** The page with a line at its end. One with nothing in it is not written. */
export const withEnd = (doc: Node): Node =>
  doc.lastChild?.type === N.paragraph ? doc : doc.copy(doc.content.addToEnd(N.paragraph!.create()));

export const plugins = (): Plugin[] => [
  inputRules({ rules: RULES }),
  keymap(KEYS),
  keymap(baseKeymap),
  history(),
  tableEditing(),
  settle,
];

/** Pasted text is Markdown here. */
export function pasted(text: string): Slice {
  return Slice.maxOpen(read(text.replace(/\r\n?/g, "\n")).doc.content);
}
/** What was chosen, as Markdown. */
export function copied(slice: Slice): string {
  if (slice.openStart === slice.openEnd && slice.content.childCount === 1 && slice.content.firstChild!.isTextblock)
    return slice.content.textBetween(0, slice.content.size, "\n", (n) => (n.type === N.wiki ? `[[${n.attrs.to as string}]]` : "\n"));
  try {
    const doc = N.doc!.createChecked(null, slice.content);
    return save({ doc, lead: "", tail: "" }).text;
  } catch {
    return slice.content.textBetween(0, slice.content.size, "\n\n", "\n");
  }
}

export { M, N, TableMap };
