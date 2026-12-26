import { Check, MoreHorizontal, Save, UserRound } from "lucide-react";
import { Suspense, lazy, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Segments } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import type { Client } from "@/lib/api";
import {
  BESIDE,
  type Blamed,
  Doc,
  HABITS_KEY,
  type Habits,
  beside,
  forget,
  keep,
  keyOf,
  kept,
  readHabits,
  readText,
  sha256,
} from "@/lib/doc";
import { schemaOf } from "@/lib/code";
import { holdTo, knows } from "@/lib/code-places";
import { ago } from "@/lib/format";
import { usePoll } from "@/lib/hooks";
import { LOOKS, textLook } from "@/lib/looks";
import { OPTIONS, bufferOf, formatNoMore, formatWith, languageOf, monaco } from "@/lib/monaco";
import { cn } from "@/lib/utils";
import type { LookProps } from "@/views/text-look";

const LookMarkdown = lazy(() => import("@/views/markdown"));
const LookTable = lazy(() => import("@/views/look-table"));
const LookNotebook = lazy(() => import("@/views/look-notebook"));
const LookPicture = lazy(() => import("@/views/look-picture"));

/** The file on this computer is looked at this often, for changes that
 *  somebody else makes. */
const LOOK_MS = 2000;
/** With saving by itself on: after this long without typing. */
const PAUSE_MS = 1000;

type Shown = ["page" | "text" | "changes", string];
type Model = monaco.editor.ITextModel;
/** The texts of the open files, which stay while they are not saved. */
const models = new Map<string, Model>();
/** How each editor saves, for `:w`. */
const savers = new WeakMap<object, () => void>();
const views = new Map<string, monaco.editor.ICodeEditorViewState | null>();

const habits = {
  now: readHabits(localStorage.getItem(HABITS_KEY)),
  all: new Set<() => void>(),
  on: (f: () => void) => {
    habits.all.add(f);
    return () => void habits.all.delete(f);
  },
  get: () => habits.now,
  set: (h: Partial<Habits>) => {
    habits.now = { ...habits.now, ...h };
    localStorage.setItem(HABITS_KEY, JSON.stringify(habits.now));
    for (const f of habits.all) f();
  },
};

// Chosen in another window, or in the settings file.
window.addEventListener("storage", (e) => {
  if (e.key !== HABITS_KEY) return;
  habits.now = readHabits(localStorage.getItem(HABITS_KEY));
  for (const f of habits.all) f();
});

/** How many views show a file. */
const inUse = new Map<string, number>();
const drop = (key: string) => {
  forget(key);
  const m = models.get(key);
  if (m) formatNoMore(m);
  m?.dispose();
  models.delete(key);
};

/** A text file of the project, to read and to change (row O-D02). */
export default function Editor(p: {
  client: Client;
  project: string;
  host: string;
  path: string;
  name: string;
  /** Where to begin, for a line that was searched for. */
  line?: number;
  onSaved?: () => void;
  /** Another file of the project, from a link in this one. */
  onOpen?: (path: string, line?: number, from?: number) => void;
  /** Where comments are sent from. */
  onReview?: () => void;
}) {
  const { client, project, host, path } = p;
  const key = keyOf(project, host, path);
  const [open, setOpen] = useState<{ doc: Doc; model: Model } | null>(null);
  const [why, setWhy] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    const begin = async () => {
      // One that was saved after it was left may be old by now.
      if (kept(key)?.get().dirty === false && !inUse.get(key)) drop(key);
      let doc = kept(key);
      let model = models.get(key);
      if (!doc || !model) {
        const bytes = await client.readFile(project, path, host);
        const first = readText(bytes);
        const sum = await sha256(bytes);
        if (gone) return;
        if (!("text" in first)) return setWhy(first.why);
        model = monaco.editor.createModel(
          first.text,
          languageOf(p.name),
          monaco.Uri.from({ scheme: "director", authority: project, path: `/${path}`, query: host }),
        );
        const m = model;
        doc = new Doc(
          bufferOf(m),
          {
            read: () => client.readFile(project, path, host),
            version: () => client.fileVersion(project, path),
            save: (b, over) => client.saveFile(project, path, host, new Blob([b]), over),
          },
          first,
          sum,
        );
        const d = doc;
        m.onDidChangeContent(() => d.changed());
        models.set(key, m);
        keep(key, d);
      }
      setOpen({ doc, model });
    };
    begin().catch((e: Error) => !gone && setWhy(e.message));
    return () => {
      gone = true;
      const doc = kept(key);
      const done = () => {
        // Opened again meanwhile, or still not saved: it stays.
        if (!inUse.get(key) && !kept(key)?.get().dirty) drop(key);
      };
      // With saving by itself on, leaving the file is a pause too.
      if (doc?.get().dirty && habits.now.auto) void doc.save().then(done);
      else queueMicrotask(done);
    };
  }, [client, project, host, path, key, p.name]);
  if (why)
    return (
      <div role="alert" className="p-4 text-text-2">
        {why}
      </div>
    );
  if (!open)
    return (
      <div className="p-4">
        <PixelGlyph tone="analyzing" size={14} />
      </div>
    );
  return <Text key={key} {...p} id={key} {...open} />;
}

function Text({
  client,
  project,
  host,
  path,
  name,
  line,
  onSaved,
  onOpen,
  onReview,
  id,
  doc,
  model,
}: React.ComponentProps<typeof Editor> & { id: string; doc: Doc; model: Model }) {
  const v = useSyncExternalStore(doc.on, doc.get);
  const h = useSyncExternalStore(habits.on, habits.get);
  /** The other way to see this kind of file, called `page` below. */
  const look = textLook(name);
  const paged = !!look;
  const box = useRef<HTMLDivElement>(null);
  const editor = useRef<monaco.editor.IStandaloneCodeEditor | null>(null);
  /** Where the keys of Vim say what they do. */
  const vimBar = useRef<HTMLDivElement>(null);
  /** The line that was gone to last. */
  const went = useRef<number | undefined>(undefined);
  const [mode, setMode] = useState<"page" | "text" | "changes" | "conflict">(paged && h.page && !line ? "page" : "text");
  /** Where the comparisons lead back to. */
  const home = paged && h.page ? "page" : "text";
  const [old, setOld] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [at, setAt] = useState({ line: 1, column: 1 });
  const [blame, setBlame] = useState<Blamed[] | null>(null);
  const [eol, setEol] = useState(model.getEOL());
  const [asked, setAsked] = useState(false);

  useEffect(() => {
    inUse.set(id, (inUse.get(id) ?? 0) + 1);
    return () => void inUse.set(id, (inUse.get(id) ?? 1) - 1);
  }, [id]);
  useEffect(() => {
    doc.setAuto(h.auto ? PAUSE_MS : null);
  }, [doc, h.auto]);
  usePoll(doc.look, LOOK_MS, !host);
  useEffect(() => {
    const c = model.onDidChangeContent(() => setEol(model.getEOL()));
    return () => c.dispose();
  }, [model]);
  useEffect(() => {
    if (!v.conflict) setMode((m) => (m === "conflict" ? home : m));
  }, [v.conflict, home]);

  // The editor itself.
  useEffect(() => {
    if (mode !== "text" || !box.current) return;
    const e = monaco.editor.create(box.current, { ...OPTIONS, model, ariaLabel: name });
    editor.current = e;
    e.restoreViewState(views.get(id) ?? null);
    if (line && went.current !== line) {
      went.current = line;
      e.setPosition({ lineNumber: line, column: 1 });
      e.revealLineInCenter(line);
    }
    // Where one came from may be gone, and with it the focus.
    if (line && document.activeElement === document.body) e.focus();
    const c = e.onDidChangeCursorPosition((c) => setAt({ line: c.position.lineNumber, column: c.position.column }));
    const pos = e.getPosition();
    if (pos) setAt({ line: pos.lineNumber, column: pos.column });
    return () => {
      views.set(id, e.saveViewState());
      c.dispose();
      e.dispose();
      editor.current = null;
    };
  }, [mode, model, id, name, line]);
  useEffect(() => {
    editor.current?.updateOptions({ wordWrap: h.wrap ? "on" : "off" });
  }, [h.wrap, mode]);

  // What is known of the project around it.
  const goes = useRef(onOpen);
  goes.current = onOpen;
  useEffect(
    () =>
      knows(model, {
        path,
        search: async (pattern) => (await client.searchFiles(project, pattern, true, host, true)).found,
        read: async (p) => {
          const t = readText(await client.readFile(project, p, host));
          return "text" in t ? t.text : null;
        },
        open: (p, l, from) => goes.current?.(p, l, from),
      }),
    [client, project, host, path, model],
  );
  const isJson = model.getLanguageId() === "json";
  useEffect(() => {
    if (!isJson || !h.schemas) return;
    let done: (() => void) | null = null;
    let gone = false;
    // Without it the file is only not checked: there may be no network.
    client.schemas(path, schemaOf(model.getValue())).then(
      (s) => {
        if (!gone && s.length) done = holdTo(model, s);
      },
      () => {},
    );
    return () => {
      gone = true;
      done?.();
    };
  }, [client, path, model, isJson, h.schemas]);
  useEffect(() => {
    const e = editor.current;
    if (!h.vim || mode !== "text" || !e) return;
    let vim: { dispose: () => void } | null = null;
    let gone = false;
    void import("monaco-vim").then(({ initVimMode, VimMode }) => {
      if (gone) return;
      // One for all editors, told which of them it is for.
      Object.assign(VimMode.commands, {
        save: (cm: { editor: monaco.editor.IStandaloneCodeEditor }) => savers.get(cm.editor)?.(),
      });
      savers.set(e, () => void saveNow.current());
      vim = initVimMode(e, vimBar.current);
    });
    return () => {
      gone = true;
      vim?.dispose();
    };
  }, [h.vim, mode, model, id, name, line]);

  // Beside another copy: the last commit, or what is on disk now.
  useEffect(() => {
    const text = mode === "conflict" ? v.conflict?.disk : mode === "changes" ? old : null;
    if (text == null || !box.current) return;
    const original = monaco.editor.createModel(text, model.getLanguageId());
    const e = monaco.editor.createDiffEditor(box.current, {
      ...OPTIONS,
      originalEditable: false,
      renderSideBySide: false,
      renderOverviewRuler: false,
      hideUnchangedRegions: { enabled: true },
    });
    e.setModel({ original, modified: model });
    return () => {
      e.dispose();
      original.dispose();
    };
  }, [mode, old, v.conflict, model]);

  const changes = async () => {
    setNote(null);
    try {
      const head = await client.gitBlob(project, "", path, "head");
      const read = head && readText(head);
      if (read && !("text" in read)) return setNote(read.why);
      if (!read) setNote("The last commit does not have this file: all of it is new.");
      setOld(read ? read.text : "");
      setMode("changes");
    } catch (e) {
      setNote((e as Error).message);
    }
  };

  // Who wrote each line. Every piece is marked in the text, so that it moves
  // along when lines come and go above it.
  const loadBlame = useCallback(
    () =>
      client.fileBlame(project, path).then(setBlame, (e: Error) => {
        setBlame(null);
        setNote(e.message);
      }),
    [client, project, path],
  );
  const pieces = useRef(new Map<string, Blamed>());
  const pieceAt = useCallback(
    (n: number) => {
      if (n > model.getLineCount()) return undefined;
      const d = model.getLineDecorations(n).find((d) => pieces.current.has(d.id));
      return d && { of: pieces.current.get(d.id)!, first: d.range.startLineNumber === n };
    },
    [model],
  );
  useEffect(() => {
    const e = editor.current;
    if (!blame || !e) return;
    const known = pieces.current;
    const last = model.getLineCount();
    const own = blame.filter((b) => b.line <= last);
    const ids = model.deltaDecorations(
      [],
      own.map((b) => ({
        range: new monaco.Range(b.line, 1, Math.min(last, b.line + b.lines - 1), 1),
        options: { isWholeLine: true, stickiness: monaco.editor.TrackedRangeStickiness.NeverGrowsWhenTypingAtEdges },
      })),
    );
    ids.forEach((d, i) => known.set(d, own[i]!));
    const width = String(last).length;
    e.updateOptions({
      lineNumbersMinChars: BESIDE + width + 1,
      lineNumbers: (n) => {
        const b = pieceAt(n);
        return beside(b?.of, b?.first ?? false) + String(n).padStart(width).replace(/ /g, "&#160;");
      },
    });
    return () => {
      known.clear();
      if (!model.isDisposed()) model.deltaDecorations(ids, []);
      if (editor.current === e) e.updateOptions({ lineNumbers: "on", lineNumbersMinChars: 5 });
    };
  }, [blame, mode, model, pieceAt]);

  const format = useCallback(
    async (e: monaco.editor.IStandaloneCodeEditor) => {
      let failed: string | null = null;
      formatWith(model, async (text) => {
        try {
          const r = await client.formatFile(project, path, text);
          if (r === null) failed = "No program that formats this kind of file is installed here.";
          return r;
        } catch (err) {
          failed = (err as Error).message;
          return null;
        }
      });
      const act = e.getAction("editor.action.formatDocument");
      if (!act?.isSupported()) failed = "There is no formatter for this kind of file.";
      else await act.run();
      setNote(failed);
    },
    [client, project, path, model],
  );
  const save = async () => {
    setNote(null);
    if (h.format && editor.current) await format(editor.current);
    await doc.save();
    if (doc.get().dirty) return;
    onSaved?.();
    if (blame) await loadBlame();
  };
  const saveNow = useRef(save);
  saveNow.current = save;

  const shown: LookProps = {
    client,
    project,
    host,
    path,
    name,
    buffer: bufferOf(model),
    onText: (f) => {
      const c = model.onDidChangeContent(f);
      return () => c.dispose();
    },
    onUndo: (again) => void (again ? model.redo() : model.undo()),
    dirty: v.dirty,
    onOpen,
    onReview,
  };
  const here = blame && mode === "text" ? pieceAt(at.line)?.of : undefined;
  const tick = (on: boolean) => (on ? <Check /> : <span className="size-4" />);
  return (
    <div
      className="flex h-full min-h-0 flex-col"
      onKeyDownCapture={(e) => {
        if (!(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || e.key.toLowerCase() !== "s") return;
        e.preventDefault();
        e.stopPropagation();
        void save();
      }}
    >
      <div className="flex h-10 shrink-0 items-center gap-2 border-b border-line px-2">
        {(!host || paged) && (
          <Segments
            label="Show"
            value={mode === "conflict" ? home : mode}
            onChange={(m) => {
              if (m === "changes") return void changes();
              if (paged) habits.set({ page: m === "page" });
              setMode(m);
              setNote(null);
            }}
            options={[
              ...(look ? [["page", LOOKS[look]] satisfies Shown] : []),
              ["text", "Text"],
              ...(host ? [] : [["changes", "Changes"] satisfies Shown]),
            ]}
          />
        )}
        <span role="status" className="min-w-0 flex-1 truncate text-[11px] text-text-3">
          {v.saving ? "Saving" : v.dirty ? "Not saved" : ""}
        </span>
        {!host && mode === "text" && (
          <IconButton
            label="Who wrote each line"
            aria-pressed={!!blame}
            className={cn(blame && "bg-surface-3 text-text-1")}
            onClick={() => (blame ? setBlame(null) : (setNote(null), void loadBlame()))}
          >
            <UserRound />
          </IconButton>
        )}
        <IconButton label="Save" keys="Ctrl S" disabled={!v.dirty || v.saving || !!v.conflict} onClick={() => void save()}>
          <Save />
        </IconButton>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <IconButton label="More for this file">
              <MoreHorizontal />
            </IconButton>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem
              disabled={mode !== "text"}
              onSelect={() => editor.current && void format(editor.current)}
            >
              <span className="size-4" /> Format now
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={mode !== "text"}
              // Once the menu has given the focus back.
              onSelect={() => setTimeout(() => void editor.current?.getAction("editor.action.quickOutline")?.run(), 0)}
            >
              <span className="size-4" /> Go to a part of this file
            </DropdownMenuItem>
            <DropdownMenuItem danger disabled={!v.dirty || !!v.conflict} onSelect={() => setAsked(true)}>
              <span className="size-4" /> Drop my changes
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            {(
              [
                ["auto", "Save by itself"],
                ["format", "Format when I save"],
                ["wrap", "Wrap long lines"],
                ["vim", "Vim keys"],
                ["schemas", "Check JSON by its schema"],
              ] as const
            ).map(([k, text]) => (
              <DropdownMenuItem
                key={k}
                role="menuitemcheckbox"
                aria-checked={h[k]}
                onSelect={() => habits.set({ [k]: !h[k] })}
              >
                {tick(h[k])} {text}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      {v.conflict && (
        <div role="alert" className="flex flex-wrap items-center gap-2 border-b border-line bg-surface-1 px-3 py-2">
          <span className="min-w-40 flex-1 text-[12px] text-warning">
            {v.conflict.gone
              ? "This file was deleted by something else."
              : v.conflict.disk === null
                ? "Something else wrote this file, and it is no longer text."
                : "Something else changed this file while you did."}
          </span>
          {v.conflict.disk !== null && (
            <>
              <Button className="h-7" onClick={() => setMode(mode === "conflict" ? home : "conflict")}>
                {mode === "conflict" ? "Back to mine" : "Compare"}
              </Button>
              <Button className="h-7" onClick={() => void doc.take()}>
                Take theirs
              </Button>
            </>
          )}
          <Button className="h-7" onClick={() => void doc.keep()}>
            {v.conflict.gone ? "Put it back" : "Keep mine"}
          </Button>
        </div>
      )}
      {asked && (
        <div role="alert" className="flex items-center gap-2 border-b border-line bg-surface-1 px-3 py-2">
          <span className="flex-1 text-[12px] text-text-2">Go back to the file as it is on disk?</span>
          <Button className="h-7" onClick={() => setAsked(false)}>
            Cancel
          </Button>
          <Button
            className="h-7"
            variant="danger"
            onClick={() => {
              setAsked(false);
              void doc.take();
            }}
          >
            Drop my changes
          </Button>
        </div>
      )}
      {(v.error ?? note) && (
        <div
          role={v.error ? "alert" : "status"}
          className={cn("border-b border-line px-3 py-1.5 text-[12px]", v.error ? "text-danger" : "text-text-2")}
        >
          {v.error ?? note}
        </div>
      )}
      {mode === "page" ? (
        <Suspense
          fallback={
            <div className="min-h-0 flex-1 p-4">
              <PixelGlyph tone="analyzing" size={14} />
            </div>
          }
        >
          {look === "markdown" ? (
            <LookMarkdown {...shown} />
          ) : look === "table" ? (
            <LookTable {...shown} />
          ) : look === "notebook" ? (
            <LookNotebook {...shown} />
          ) : look ? (
            <LookPicture kind={look} {...shown} />
          ) : null}
        </Suspense>
      ) : (
        <div key={mode} ref={box} className="min-h-0 flex-1" />
      )}
      {h.vim && mode === "text" && (
        <div ref={vimBar} className="h-6 shrink-0 truncate border-t border-line px-3 font-mono text-[11px] leading-6 text-text-2" />
      )}
      <div className="flex h-7 shrink-0 items-center gap-3 border-t border-line px-3 text-[11px] text-text-3">
        <span className="min-w-0 flex-1 truncate">
          {here &&
            (here.commit === null
              ? "This line is not committed yet"
              : `${here.by}, ${ago(here.at)}: ${here.summary}`)}
        </span>
        {v.mixed && <span className="text-warning">Mixed line endings: saving makes them all {eol === "\n" ? "LF" : "CRLF"}</span>}
        {mode === "text" && (
          <span className="font-mono">
            {at.line}:{at.column}
          </span>
        )}
        <select
          aria-label="Line endings"
          value={eol}
          onChange={(e) =>
            model.pushEOL(
              e.target.value === "\n"
                ? monaco.editor.EndOfLineSequence.LF
                : monaco.editor.EndOfLineSequence.CRLF,
            )
          }
          className="h-5 rounded bg-transparent font-mono outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
        >
          <option value={"\n"}>LF</option>
          <option value={"\r\n"}>CRLF</option>
        </select>
        <span>{model.getLanguageId()}</span>
      </div>
    </div>
  );
}
