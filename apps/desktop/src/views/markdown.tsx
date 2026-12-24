import {
  Bold,
  Code,
  Italic,
  Link as LinkIcon,
  MessageSquarePlus,
  Strikethrough,
  Unlink,
} from "lucide-react";
import { dropCursor } from "prosemirror-dropcursor";
import { type MarkType, type Node, Slice } from "prosemirror-model";
import { EditorState, Plugin, TextSelection } from "prosemirror-state";
import { Decoration, DecorationSet, EditorView, type NodeView } from "prosemirror-view";
import { useEffect, useMemo, useRef, useState } from "react";
import { useRequest } from "@/components/form";
import { Button } from "@/components/ui/button";
import { Input, Textarea } from "@/components/ui/input";
import { IconButton } from "@/components/ui/tip";
import type { LineComment } from "@/lib/api";
import { openPage } from "@/lib/app";
import { diagram, svgUrl } from "@/lib/diagram";
import { type Page, read, save, step, target, wikiFile } from "@/lib/markdown";
import { type Act, type Asked, M, N, asked, choose, copied, link, mark, matching, pasted, plugins, withEnd } from "@/lib/page";
import { preview } from "@/lib/review";
import { cn } from "@/lib/utils";
import type { LookProps } from "@/views/text-look";

/** What is open over the page, at the cursor or at what is chosen. */
type Over = { menu: Asked | null; bar: boolean };
type Lines = ({ from: number; to: number } | null)[];

const el = (tag: string, cls: string, text = "") => {
  const e = document.createElement(tag);
  e.className = cls;
  e.textContent = text;
  return e;
};

/** A Markdown file as a page to write on (row O-D03). */
export default function LookMarkdown(p: LookProps) {
  const box = useRef<HTMLDivElement>(null);
  const now = useRef(p);
  now.current = p;
  const [view, setView] = useState<EditorView | null>(null);
  const [over, setOver] = useState<Over>({ menu: null, bar: false });
  const [, redraw] = useState(0);
  /** The menu that Escape closed stays closed while the same is typed. */
  const closed = useRef<number | null>(null);
  const keys = useRef<((e: KeyboardEvent) => boolean) | null>(null);
  const lines = useRef<Lines>([]);
  /** A field of the bar is open. */
  const asking = useRef(false);
  const [note, setNote] = useState<string | null>(null);
  const [comments, setComments] = useState<LineComment[]>([]);
  const said = useRef(comments);
  said.current = comments;
  const { client, project, path, host } = p;

  const loadComments = useMemo(
    () => () =>
      host
        ? Promise.resolve()
        : client.comments(project, "").then(
            (all) => setComments(all.filter((c) => c.path === path)),
            () => {},
          ),
    [client, project, path, host],
  );
  useEffect(() => void loadComments(), [loadComments]);
  const remove = useRef<(id: number) => void>(() => {});
  remove.current = (id) => void client.removeComments(project, "", [id]).then(loadComments, (e: Error) => setNote(e.message));

  useEffect(() => {
    if (!box.current) return;
    const buffer = () => now.current.buffer;
    const text = () => buffer().text().replace(/\r\n?/g, "\n");
    let page: Page = read(text());
    let last = text();
    let own = false;
    lines.current = save(page).lines;

    const open = async (href: string, wiki: boolean) => {
      const { client, project, host, path, onOpen } = now.current;
      setNote(null);
      try {
        if (wiki) {
          const name = href.replace(/#.*$/, "").trim();
          const { found } = await client.searchFiles(project, name, false, host);
          const file = wikiFile(href, found.map((f) => f.path));
          return file ? onOpen?.(file) : setNote(`There is no page called ${name} in this project.`);
        }
        const file = target(path, href);
        if (file) return onOpen?.(file);
        if (!/^https?:/i.test(href)) return setNote("Only web pages and files of the project are opened.");
        await openPage(client, href);
      } catch (e) {
        setNote((e as Error).message);
      }
    };

    /** What the cursor, or what is chosen, asks for. */
    const look = () => {
      const s = v.state.selection;
      const menu = asked(v.state);
      if (!menu) closed.current = null;
      const code = s.$from.parent.type.spec.code;
      setOver({
        menu: menu && closed.current !== menu.from ? menu : null,
        bar: s instanceof TextSelection && !s.empty && !code && s.$from.sameParent(s.$to),
      });
    };
    const v = new EditorView(box.current, {
      state: EditorState.create({
        doc: withEnd(page.doc),
        plugins: [
          // Before the page's own keys: an open menu takes them.
          new Plugin({ props: { handleKeyDown: (_, e) => keys.current?.(e) ?? false } }),
          ...plugins(),
          dropCursor({ color: "#3b82f6", width: 2 }),
          new Plugin({ props: { decorations: (s) => marks(s, said.current, lines.current, asking.current, (id) => remove.current(id)) } }),
        ],
      }),
      attributes: { "aria-label": p.name, role: "textbox", "aria-multiline": "true", class: "md-page", spellcheck: "true" },
      nodeViews: {
        code_block: (n, view, at) => new CodeView(n, view, at),
        source: (n) => new SourceView(n),
        list_item: (n, view, at) => new ItemView(n, view, at),
        image: (n) => new ImageView(n, now.current),
      },
      clipboardTextParser: (t, $at, plain) => (plain || $at.parent.type.spec.code ? textOnly(t, $at.parent.type.spec.code === true) : pasted(t)),
      clipboardTextSerializer: copied,
      scrollMargin: 48,
      scrollThreshold: 24,
      handleDOMEvents: {
        click(_, e) {
          if (!e.ctrlKey && !e.metaKey) return false;
          const a = (e.target as HTMLElement).closest<HTMLElement>("[data-href],[data-wiki]");
          if (!a) return false;
          e.preventDefault();
          void open(a.dataset.href ?? a.dataset.wiki ?? "", a.dataset.wiki !== undefined);
          return true;
        },
        blur(_, e) {
          if (left(e.relatedTarget)) setOver({ menu: null, bar: false });
          return false;
        },
        focus() {
          look();
          return false;
        },
      },
      dispatchTransaction(tr) {
        v.updateState(v.state.apply(tr));
        if (tr.docChanged && !tr.getMeta("outside")) {
          const out = save({ ...page, doc: v.state.doc });
          lines.current = out.lines;
          if (out.text !== last) {
            last = out.text;
            own = true;
            // At once: a change from somewhere else must find this one.
            buffer().replace(/\r\n/.test(buffer().text()) ? last.replace(/\n/g, "\r\n") : last);
            own = false;
          }
        }
        if (v.hasFocus()) look();
        redraw((n) => n + 1);
      },
    });
    setView(v);
    v.focus();
    const off = now.current.onText(() => {
      if (own || text() === last) return;
      last = text();
      page = read(last);
      const s = step(v.state.doc, withEnd(page.doc));
      if (s) {
        const tr = v.state.tr.replace(s.from, s.to, new Slice(s.content, 0, 0));
        v.dispatch(tr.setMeta("outside", true).setMeta("addToHistory", false));
      }
      lines.current = save({ ...page, doc: v.state.doc }).lines;
    });
    return () => {
      off();
      v.destroy();
      setView(null);
    };
    // One view for as long as this file is shown.
  }, []);
  // The comments are not in the text: the page is told to draw them.
  useEffect(() => view?.dispatch(view.state.tr), [view, comments]);

  return (
    <>
      <div
        className="min-h-0 flex-1 overflow-y-auto"
        onScroll={() => redraw((n) => n + 1)}
        onMouseDown={(e) => {
          // Below the last line is still the page.
          if (e.target !== e.currentTarget || !view) return;
          e.preventDefault();
          view.dispatch(view.state.tr.setSelection(TextSelection.atEnd(view.state.doc)));
          view.focus();
        }}
      >
        <div ref={box} />
      </div>
      {view && over.menu && (
        <Menu
          key={`${over.menu.what}${over.menu.from}`}
          view={view}
          at={over.menu}
          keys={keys}
          find={(q) => p.client.searchFiles(p.project, q || ".md", false, p.host).then((r) => r.found.map((f) => f.path))}
          onClose={() => {
            closed.current = over.menu?.from ?? null;
            setOver({ menu: null, bar: false });
          }}
        />
      )}
      {view && over.bar && !over.menu && (
        <Bar
          view={view}
          onLeave={() => setOver({ menu: null, bar: false })}
          onAsk={(on) => {
            asking.current = on;
            if (!view.isDestroyed) view.dispatch(view.state.tr);
          }}
          comment={
            p.host
              ? null
              : {
                  off: p.dirty,
                  add: async (body) => {
                    const at = place(view.state, lines.current, p.buffer.text().split(/\r?\n/));
                    if (!at) throw new Error("This part of the page is not in the file.");
                    await p.client.addComment(p.project, "", { path: p.path, ...at, body });
                    await loadComments();
                  },
                }
          }
        />
      )}
      {note && (
        <div role="status" className="border-t border-line px-3 py-1.5 text-[12px] text-text-2">
          {note}
        </div>
      )}
      {comments.length > 0 && (
        <div className="flex h-10 shrink-0 items-center gap-3 border-t border-line pl-3 pr-2 text-[12px] text-text-2">
          <span className="min-w-0 flex-1 truncate">
            {comments.length === 1 ? "1 comment" : `${comments.length} comments`} on this page, not sent to an agent yet
          </span>
          {p.onReview && (
            <Button size="sm" onClick={p.onReview}>
              Go to Review
            </Button>
          )}
        </div>
      )}
    </>
  );
}

/** The focus went away from the page and from what is open over it. Another
 *  window in front is not that: a comment half written must still be there. */
const left = (to: EventTarget | null) => document.hasFocus() && !(to instanceof Element && to.closest("[data-over]"));

const textOnly = (text: string, code: boolean) => {
  if (code) return new Slice(N.code_block!.create(null, text ? N.code_block!.schema.text(text) : null).content, 0, 0);
  const lines = text.split(/\r\n?|\n/).map((l) => N.paragraph!.create(null, l ? N.paragraph!.schema.text(l) : null));
  return Slice.maxOpen(N.doc!.create(null, lines).content);
};

/** The lines of the file that what is chosen is written on. */
function place(state: EditorState, lines: Lines, file: string[]): { line: number; end: number } | null {
  const { $from, $to } = state.selection;
  const [a, z] = [lines[$from.index(0)], lines[$to.index(0)]];
  if (!a || !z) return null;
  // Inside a list or a table: the one line that begins like it.
  let start = "";
  $from.parent.descendants((n) => {
    if (!start && n.isText) start = n.text!.trim().slice(0, 24);
  });
  if (a === z && a.to > a.from && $from.depth > 1 && start) {
    const i = file.slice(a.from - 1, a.to).findIndex((l) => l.includes(start));
    if (i >= 0) return { line: a.from + i, end: a.from + i };
  }
  return { line: a.from, end: z.to };
}

/** What is drawn on the page besides its text: the hint on an empty line,
 *  and the comments under the block they are about. */
function marks(state: EditorState, comments: LineComment[], lines: Lines, asking: boolean, onRemove: (id: number) => void): DecorationSet {
  const all: Decoration[] = [];
  const { $from, from, to, empty } = state.selection;
  // The browser shows no selection where the focus is not.
  if (asking && !empty) all.push(Decoration.inline(from, to, { class: "md-chosen" }));
  if (empty && $from.parent.type === N.paragraph && !$from.parent.childCount && $from.depth > 0)
    all.push(Decoration.node($from.before(), $from.after(), { class: "md-hint", "data-hint": "Type / for blocks" }));
  if (comments.length)
    state.doc.forEach((n, at, i) => {
      const l = lines[i];
      const here = l ? comments.filter((c) => c.line >= l.from && c.line <= l.to) : [];
      if (!here.length) return;
      all.push(Decoration.node(at, at + n.nodeSize, { class: "md-commented" }));
      all.push(
        Decoration.widget(
          at + n.nodeSize,
          () => {
            const w = el("div", "md-comments");
            w.contentEditable = "false";
            for (const c of here) {
              const row = w.appendChild(el("div", "md-comment"));
              row.append(el("span", "", c.body));
              const x = el("button", "", "Remove") as HTMLButtonElement;
              x.type = "button";
              x.onclick = () => onRemove(c.id);
              row.append(x);
            }
            return w;
          },
          { side: -1, key: here.map((c) => c.id).join(","), stopEvent: () => true, ignoreSelection: true },
        ),
      );
    });
  return DecorationSet.create(state.doc, all);
}

/** Where a small window of this size goes: under the line, or over it where
 *  there is no room below. */
function near(view: EditorView, pos: number, wide: number, tall: number, above: boolean) {
  const c = view.coordsAtPos(pos);
  const left = Math.max(8, Math.min(c.left, window.innerWidth - wide - 8));
  const over = c.top - tall - 8;
  const under = c.bottom + 6;
  const top = above ? (over > 8 ? over : under) : under + tall < window.innerHeight - 8 ? under : Math.max(8, over);
  return { left, top };
}

function Menu(p: {
  view: EditorView;
  at: Asked;
  keys: React.RefObject<((e: KeyboardEvent) => boolean) | null>;
  find: (q: string) => Promise<string[]>;
  onClose: () => void;
}) {
  const { view, at } = p;
  const [picked, setPicked] = useState(0);
  const [files, setFiles] = useState<string[] | null>(null);
  const list = useRef<HTMLDivElement>(null);
  const find = useRef(p.find);
  find.current = p.find;
  const pages = at.what === "pages";
  useEffect(() => {
    setPicked(0);
    if (!pages) return;
    let gone = false;
    const t = setTimeout(
      () =>
        find.current(at.query).then(
          (all) => !gone && setFiles(all.filter((f) => /\.(md|markdown|mdx)$/i.test(f)).slice(0, 20)),
          () => !gone && setFiles([]),
        ),
      150,
    );
    return () => {
      gone = true;
      clearTimeout(t);
    };
  }, [pages, at.query]);
  // What is offered is worked out where the menu's own letters are gone.
  const acts = useMemo(
    () => (pages ? [] : matching(view.state.apply(view.state.tr.delete(at.from, at.to)), at.query)),
    [pages, view, at],
  );
  const base = (f: string) => f.slice(f.lastIndexOf("/") + 1).replace(/\.\w+$/, "");
  const rows: { key: string; name: string; more?: string; run: () => void }[] = pages
    ? (files ?? []).map((f) => {
        const same = (files ?? []).filter((x) => base(x).toLowerCase() === base(f).toLowerCase()).length > 1;
        return { key: f, name: base(f), more: f, run: () => link(view, at, same ? f.replace(/\.\w+$/, "") : base(f)) };
      })
    : acts.map((a: Act) => ({ key: a.id, name: a.name, run: () => choose(view, at, a) }));
  const i = Math.min(picked, rows.length - 1);
  p.keys.current = (e) => {
    if (e.key === "Escape") {
      p.onClose();
      return true;
    }
    if (!rows.length || e.ctrlKey || e.altKey || e.metaKey) return false;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      setPicked((i + (e.key === "ArrowDown" ? 1 : rows.length - 1)) % rows.length);
      return true;
    }
    if (e.key !== "Enter" && e.key !== "Tab") return false;
    rows[i]!.run();
    return true;
  };
  useEffect(() => {
    const k = p.keys;
    return () => void (k.current = null);
  }, [p.keys]);
  useEffect(() => {
    list.current?.children[i]?.scrollIntoView({ block: "nearest" });
  }, [i]);
  if (pages ? !files?.length : !rows.length) return null;
  return (
    <div
      ref={list}
      role="listbox"
      aria-label={pages ? "Pages" : "Blocks"}
      style={near(view, at.from, 256, Math.min(288, rows.length * 32 + 8), false)}
      className="fixed z-50 max-h-72 w-64 overflow-y-auto rounded-[12px] border border-line-strong bg-surface-2 p-1 shadow-[var(--shadow-float)]"
      onMouseDown={(e) => e.preventDefault()}
    >
      {rows.map((r, n) => (
        <button
          key={r.key}
          type="button"
          role="option"
          aria-selected={n === i}
          onMouseMove={() => n !== i && setPicked(n)}
          onClick={() => {
            r.run();
            view.focus();
          }}
          className={cn(
            "flex h-8 w-full items-center gap-2 rounded-[8px] px-2.5 text-left text-[13px] text-text-2",
            n === i && "bg-surface-3 text-text-1",
          )}
        >
          <span className="shrink-0">{r.name}</span>
          {r.more && <span className="min-w-0 truncate text-[11px] text-text-3">{r.more}</span>}
        </button>
      ))}
    </div>
  );
}

/** What can be done with the words that are chosen. */
function Bar(p: { view: EditorView; onLeave: () => void; onAsk: (on: boolean) => void; comment: { off: boolean; add: (body: string) => Promise<void> } | null }) {
  const { view } = p;
  const [asks, setAsks] = useState<"link" | "comment" | null>(null);
  const [text, setText] = useState("");
  const req = useRequest();
  const tell = useRef(p.onAsk);
  tell.current = p.onAsk;
  useEffect(() => {
    if (!asks) return;
    tell.current(true);
    return () => tell.current(false);
  }, [asks]);
  const done = () => {
    setAsks(null);
    view.focus();
  };
  const s = view.state;
  const { from, to } = s.selection;
  const has = (m: MarkType) => s.doc.rangeHasMark(from, to, m);
  const at = near(view, from, asks ? 320 : 232, asks === "comment" ? 118 : 40, true);
  const button = (label: string, keys: string, type: MarkType, icon: React.ReactNode) => (
    <IconButton
      label={label}
      keys={keys}
      side="top"
      aria-pressed={has(type)}
      className={cn(has(type) && "bg-surface-3 text-text-1")}
      onClick={() => mark(type)(view.state, view.dispatch)}
    >
      {icon}
    </IconButton>
  );
  const setLink = () => {
    const href = text.trim();
    // A bare name of a site is meant as one.
    const full = /^[\w-]+(\.[\w-]+)+(\/|$)/.test(href) && !/\.(md|txt|html?)$/i.test(href) ? `https://${href}` : href;
    const tr = view.state.tr.removeMark(from, to, M.link!);
    view.dispatch(full ? tr.addMark(from, to, M.link!.create({ href: full })) : tr);
    done();
  };
  const field = "bg-surface-1";
  return (
    <div
      role="toolbar"
      aria-label="Format"
      data-over
      onBlur={(e) => {
        if (left(e.relatedTarget) && !view.dom.contains(e.relatedTarget as globalThis.Node | null)) p.onLeave();
      }}
      style={at}
      className={cn(
        "fixed z-40 rounded-[12px] border border-line-strong bg-surface-2 p-1 shadow-[var(--shadow-float)]",
        asks && "w-80",
      )}
      onMouseDown={(e) => {
        // Not away from the page, but into a field of this bar.
        if (!(e.target as HTMLElement).closest("input,textarea")) e.preventDefault();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") done();
      }}
    >
      {asks === null ? (
        <div className="flex items-center gap-0.5">
          {button("Bold", "Ctrl B", M.strong!, <Bold />)}
          {button("Italic", "Ctrl I", M.em!, <Italic />)}
          {button("Strike through", "Ctrl Shift X", M.strike!, <Strikethrough />)}
          {button("Code", "Ctrl E", M.code!, <Code />)}
          <span className="mx-1 h-4 w-px bg-line-strong" />
          {has(M.link!) ? (
            <IconButton
              label="Remove the link"
              side="top"
              onClick={() => view.dispatch(view.state.tr.removeMark(from, to, M.link!))}
            >
              <Unlink />
            </IconButton>
          ) : (
            <IconButton label="Link" side="top" onClick={() => (setText(""), setAsks("link"))}>
              <LinkIcon />
            </IconButton>
          )}
          {p.comment && (
            <IconButton
              label={p.comment.off ? "Save the page to comment on it" : "Comment for an agent"}
              side="top"
              aria-disabled={p.comment.off}
              className={cn(p.comment.off && "opacity-40")}
              onClick={() => p.comment?.off || (setText(""), setAsks("comment"))}
            >
              <MessageSquarePlus />
            </IconButton>
          )}
        </div>
      ) : asks === "link" ? (
        <form
          className="flex items-center gap-1"
          onSubmit={(e) => {
            e.preventDefault();
            setLink();
          }}
        >
          <Input
            autoFocus
            aria-label="Address of the link"
            placeholder="https://… or other-page.md"
            className={field}
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
          <Button size="sm" type="submit" disabled={!text.trim()}>
            Link
          </Button>
        </form>
      ) : (
        <form
          className="flex flex-col gap-1.5"
          onSubmit={(e) => {
            e.preventDefault();
            if (text.trim() && !req.busy) void req.run(() => p.comment!.add(text).then(done));
          }}
        >
          <Textarea
            autoFocus
            rows={2}
            aria-label="Comment"
            placeholder="What should change here?"
            className={field}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) e.currentTarget.form?.requestSubmit();
            }}
          />
          <div className="flex items-center justify-end gap-2">
            {req.error && (
              <span role="alert" className="min-w-0 flex-1 truncate pl-1 text-[12px] text-danger" title={req.error}>
                {req.error}
              </span>
            )}
            <Button size="sm" type="submit" disabled={!text.trim() || req.busy}>
              Add comment
            </Button>
          </div>
        </form>
      )}
    </div>
  );
}

// ---- Blocks that are more than their text ---------------------------------

class CodeView implements NodeView {
  dom = el("div", "md-code");
  contentDOM: HTMLElement;
  private info = document.createElement("input");
  private drawn = document.createElement("img");
  private source = "";
  private wait: ReturnType<typeof setTimeout> | undefined;
  constructor(
    private node: Node,
    view: EditorView,
    at: () => number | undefined,
  ) {
    this.info.className = "md-code-info";
    this.info.setAttribute("aria-label", "Language of the code");
    this.info.placeholder = "language";
    this.info.spellcheck = false;
    this.info.value = node.attrs.info as string;
    this.info.addEventListener("change", () => {
      const pos = at();
      const info = this.info.value.replace(/[`\n]/g, "").trim();
      if (pos !== undefined) view.dispatch(view.state.tr.setNodeMarkup(pos, null, { ...this.node.attrs, info }));
    });
    this.info.addEventListener("keydown", (e) => {
      if (e.key !== "Enter") return;
      e.preventDefault();
      view.focus();
    });
    const pre = document.createElement("pre");
    this.contentDOM = pre.appendChild(document.createElement("code"));
    this.drawn.className = "md-diagram";
    this.drawn.alt = "Diagram";
    this.drawn.hidden = true;
    this.dom.append(this.info, pre, this.drawn);
    this.draw();
  }
  private draw() {
    const source = /^mermaid\b/i.test(this.node.attrs.info as string) ? this.node.textContent : "";
    if (source === this.source) return;
    this.source = source;
    clearTimeout(this.wait);
    if (!source.trim()) this.drawn.hidden = true;
    else
      this.wait = setTimeout(async () => {
        const d = await diagram(source);
        // While it is being changed, the last one that was right stays.
        if (this.source !== source || !("svg" in d)) return;
        this.drawn.src = svgUrl(d.svg);
        this.drawn.width = d.width;
        this.drawn.hidden = false;
      }, 300);
  }
  destroy() {
    clearTimeout(this.wait);
    this.source = "";
  }
  update(n: Node) {
    if (n.type !== this.node.type) return false;
    this.node = n;
    if (document.activeElement !== this.info) this.info.value = n.attrs.info as string;
    this.draw();
    return true;
  }
  stopEvent = (e: Event) => e.target === this.info;
  ignoreMutation = (m: { target: globalThis.Node }) => !this.contentDOM.contains(m.target);
}

class SourceView implements NodeView {
  dom = el("div", "md-code md-source");
  contentDOM: HTMLElement;
  constructor(private node: Node) {
    const name = el("div", "md-code-info", node.attrs.what as string);
    name.contentEditable = "false";
    const pre = document.createElement("pre");
    this.contentDOM = pre.appendChild(document.createElement("code"));
    this.dom.append(name, pre);
  }
  update(n: Node) {
    if (n.type !== this.node.type || n.attrs.what !== this.node.attrs.what) return false;
    this.node = n;
    return true;
  }
  ignoreMutation = (m: { target: globalThis.Node }) => !this.contentDOM.contains(m.target);
}

class ItemView implements NodeView {
  dom = document.createElement("li");
  contentDOM: HTMLElement;
  private tick: HTMLInputElement | null = null;
  constructor(
    private node: Node,
    view: EditorView,
    at: () => number | undefined,
  ) {
    if (node.attrs.checked === null) {
      this.contentDOM = this.dom;
      return;
    }
    this.dom.className = "md-task";
    this.tick = document.createElement("input");
    this.tick.type = "checkbox";
    this.tick.contentEditable = "false";
    this.tick.setAttribute("aria-label", "Done");
    this.tick.addEventListener("change", () => {
      const pos = at();
      if (pos !== undefined) view.dispatch(view.state.tr.setNodeMarkup(pos, null, { checked: this.tick!.checked }));
    });
    this.contentDOM = el("div", "");
    this.dom.append(this.tick, this.contentDOM);
    this.show(node);
  }
  private show(n: Node) {
    if (this.tick) this.tick.checked = n.attrs.checked as boolean;
    this.dom.dataset.checked = String(n.attrs.checked);
  }
  update(n: Node) {
    if (n.type !== this.node.type || (n.attrs.checked === null) !== (this.node.attrs.checked === null)) return false;
    this.node = n;
    if (this.tick) this.show(n);
    return true;
  }
  stopEvent = (e: Event) => !!this.tick && e.target === this.tick;
  ignoreMutation = (m: { target: globalThis.Node }) => m.target !== this.contentDOM && !this.contentDOM.contains(m.target);
}

/** A picture of the project. One from the web is named, not fetched: whoever
 *  wrote the page would learn that it was opened. */
class ImageView implements NodeView {
  dom = el("span", "md-image");
  private gone = false;
  constructor(node: Node, p: LookProps) {
    const { src, alt } = node.attrs as { src: string; alt: string };
    this.dom.title = src;
    const show = (url: string) => {
      const img = document.createElement("img");
      img.src = url;
      img.alt = alt;
      this.dom.replaceChildren(img);
    };
    const words = (why: string) => this.dom.replaceChildren(el("span", "md-no-image", `${alt || "Picture"} (${why})`));
    const file = target(p.path, src);
    const look = file ? preview(file) : null;
    if (/^data:image\//i.test(src)) show(src);
    else if (!file) words("on the web, not shown");
    else if (look?.kind !== "image") words("not a picture");
    else this.load(p, file, look.type, show, words);
  }
  private load(p: LookProps, file: string, type: string, show: (url: string) => void, words: (why: string) => void) {
    words("loading");
    p.client.readFile(p.project, file, p.host).then(
      (bytes) => {
        const r = new FileReader();
        r.onload = () => !this.gone && show(String(r.result));
        r.readAsDataURL(new Blob([bytes], { type }));
      },
      () => !this.gone && words("not found"),
    );
  }
  destroy() {
    this.gone = true;
  }
}

