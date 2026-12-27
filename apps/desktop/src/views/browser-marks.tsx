import { Crosshair, PenLine, Trash2, Undo2, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { IconButton } from "@/components/ui/tip";
import { selectLook } from "@/components/who";
import type { Client } from "@/lib/api";
import {
  DETAILS,
  type Drawn,
  type Mark,
  type Stroke,
  type WebNote,
  type WebTab,
  drawnText,
  notesText,
  pickedName,
} from "@/lib/browser";
import { cn } from "@/lib/utils";
import { useGrid } from "@/views/tile";

const INK = "#ff3b5c";
/** The keyboard stays with the page, where the keys of the tools are heard. */
const hold = (e: React.MouseEvent) => {
  e.preventDefault();
  e.stopPropagation();
};

/** The notes on a page. They are kept with it, so they are there again after
 *  a reload, and an agent can read them before they are sent. */
export function useNotes(client: Client, project: string, tab: string) {
  const [notes, setNotes] = useState<WebNote[] | null>(null);
  const kept = useRef("[]");
  useEffect(() => {
    let over = false;
    client.webNotes(project, tab).then(
      (r) => {
        if (over) return;
        kept.current = JSON.stringify(r.notes);
        // One made while they were on their way stays.
        setNotes((now) => (now?.length ? now : r.notes));
      },
      () => !over && setNotes((now) => now ?? []),
    );
    return () => {
      over = true;
    };
  }, [client, project, tab]);
  const latest = useRef(notes);
  latest.current = notes;
  const keep = useCallback(() => {
    const now = latest.current;
    if (!now || JSON.stringify(now) === kept.current) return;
    kept.current = JSON.stringify(now);
    client.keepWebNotes(project, tab, now).catch(() => {
      kept.current = "";
    });
  }, [client, project, tab]);
  useEffect(() => {
    const t = setTimeout(keep, 400);
    return () => clearTimeout(t);
  }, [notes, keep]);
  useEffect(() => keep, [keep]);
  const change = useCallback((f: (all: WebNote[]) => WebNote[]) => setNotes((all) => f(all ?? [])), []);
  return [notes ?? [], change] as const;
}

/** The tools of marking a page, over its picture. */
export function Marks({ mark, onMark }: { mark: Mark; onMark: (m: Mark | null) => void }) {
  const tools = [
    { id: "note", key: "A", name: "Note", say: "Click something and say what to change" },
    { id: "copy", key: "G", name: "Copy", say: "Click something to copy what it is" },
    { id: "draw", key: "D", name: "Draw", say: "Draw on the page. With Shift, a box" },
  ] as const;
  return (
    <div
      role="toolbar"
      aria-label="Mark the page"
      className="absolute left-1/2 top-2 z-10 flex -translate-x-1/2 items-center gap-0.5 rounded-full border border-line-strong bg-surface-2 p-1 shadow-lg"
      onMouseDown={hold}
      onPointerDown={(e) => e.stopPropagation()}
    >
      {tools.map((t) => (
        <button
          key={t.id}
          type="button"
          title={t.say}
          aria-pressed={mark === t.id}
          onClick={() => onMark(t.id)}
          className={cn(
            "flex h-7 items-center gap-1.5 rounded-full px-2.5 text-[12px] text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
            mark === t.id && "bg-surface-3 text-text-1",
          )}
        >
          {t.name}
          <kbd className="font-mono text-[10px] text-text-3">{t.key}</kbd>
        </button>
      ))}
    </div>
  );
}

const line = (s: Stroke, w: number, h: number) => {
  const p = s.points.map(([x, y]) => [x * w, y * h] as const);
  const [a, b] = [p[0], p.at(-1)];
  if (!a || !b) return "";
  if (s.box) return `M${a[0]} ${a[1]}H${b[0]}V${b[1]}H${a[0]}Z`;
  return p.map(([x, y], i) => `${i ? "L" : "M"}${x} ${y}`).join("");
};

/** The page's picture with what was drawn on it, as a PNG in base64. */
export function drawOn(page: HTMLCanvasElement, strokes: Stroke[]): string {
  const c = document.createElement("canvas");
  c.width = page.width;
  c.height = page.height;
  const g = c.getContext("2d");
  if (!g) return "";
  g.drawImage(page, 0, 0);
  g.strokeStyle = INK;
  g.lineWidth = Math.max(3, c.width / 300);
  g.lineCap = g.lineJoin = "round";
  for (const s of strokes) g.stroke(new Path2D(line(s, c.width, c.height)));
  return c.toDataURL("image/png").split(",")[1] ?? "";
}

/** Where the user draws. The page's picture stands still meanwhile. */
export function Board({
  at,
  page,
  onDone,
}: {
  at: { left: number; top: number; width: number; height: number };
  page: () => HTMLCanvasElement | null;
  onDone: (png: string | null) => void;
}) {
  const [strokes, setStrokes] = useState<Stroke[]>([]);
  const [now, setNow] = useState<Stroke | null>(null);
  const box = useRef<SVGSVGElement>(null);
  const spot = (e: React.PointerEvent): [number, number] => {
    const r = box.current!.getBoundingClientRect();
    const part = (v: number) => Math.min(1, Math.max(0, v));
    return [part((e.clientX - r.left) / r.width), part((e.clientY - r.top) / r.height)];
  };
  const undo = useCallback(() => setStrokes((s) => s.slice(0, -1)), []);
  useEffect(() => {
    const f = (e: KeyboardEvent) => {
      const writes = (e.target as HTMLElement | null)?.closest?.("input, textarea, [contenteditable=true]");
      if (!writes && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z") {
        e.preventDefault();
        undo();
      }
    };
    window.addEventListener("keydown", f);
    return () => window.removeEventListener("keydown", f);
  }, [undo]);
  const end = () => {
    if (now && now.points.length > 1) setStrokes((s) => [...s, now]);
    setNow(null);
  };
  const all = now ? [...strokes, now] : strokes;
  return (
    <>
      <svg
        ref={box}
        aria-label="Draw on the page"
        className="absolute touch-none"
        style={{ ...at, cursor: "crosshair" }}
        onMouseDown={hold}
        onPointerDown={(e) => {
          e.stopPropagation();
          if (e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          setNow({ box: e.shiftKey, points: [spot(e)] });
        }}
        onPointerMove={(e) => {
          if (!now) return;
          const p = spot(e);
          setNow({ ...now, points: now.box ? [...now.points.slice(0, 1), p] : [...now.points, p] });
        }}
        onPointerUp={end}
        onPointerCancel={end}
      >
        {all.map((s, i) => (
          <path
            key={i}
            d={line(s, at.width, at.height)}
            fill="none"
            stroke={INK}
            strokeWidth={3}
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        ))}
      </svg>
      <div
        className="absolute bottom-2 left-1/2 z-10 flex -translate-x-1/2 items-center gap-1 rounded-full border border-line-strong bg-surface-2 p-1 shadow-lg"
        onMouseDown={hold}
        onPointerDown={(e) => e.stopPropagation()}
      >
        <IconButton label="Take the last line back" disabled={!strokes.length} onClick={undo}>
          <Undo2 />
        </IconButton>
        <IconButton label="Take all lines back" disabled={!strokes.length} onClick={() => setStrokes([])}>
          <Trash2 />
        </IconButton>
        <Button
          size="sm"
          disabled={!strokes.length}
          onClick={() => {
            const p = page();
            onDone((p && drawOn(p, strokes)) || null);
          }}
        >
          Use the drawing
        </Button>
      </div>
    </>
  );
}

const NEW = "new";

/** What was marked, with what is to be done about it, for an agent. */
export function Notes({
  tab,
  notes,
  drawn,
  onNotes,
  onDrawn,
  onDone,
}: {
  tab: WebTab;
  notes: WebNote[];
  drawn: Drawn | null;
  onNotes: (f: (n: WebNote[]) => WebNote[]) => void;
  onDrawn: (d: Drawn | null) => void;
  onDone: () => void;
}) {
  const g = useGrid();
  const [to, setTo] = useState("");
  const [picture, setPicture] = useState(true);
  const [busy, setBusy] = useState(false);
  const details = useSyncExternalStore(DETAILS.on, DETAILS.now) === "all";
  const usual = g.agents.find((a) => (a.place ?? null) === tab.place) ?? g.agents[0];
  const chosen = g.agents.find((a) => a.key === to) ?? (to === NEW && !drawn ? undefined : usual);
  const send = async () => {
    const sent = notes.map((n) => n.id);
    const text = [notes.length && notesText(notes, details), drawn && drawnText(drawn)].filter(Boolean).join("\n\n");
    // What was noted while they were on their way stays.
    const gone = () => {
      onNotes((all) => all.filter((n) => !sent.includes(n.id) || notes.find((o) => o.id === n.id)?.text !== n.text));
      onDrawn(null);
      onDone();
    };
    if (!chosen) {
      g.onNew({ workspace: tab.place ?? undefined, task: text });
      return gone();
    }
    setBusy(true);
    try {
      await g.client.sendWeb(g.project.id, tab.id, { to: chosen.key, text, picture: picture && !drawn, drawn: drawn?.png });
      gone();
      g.onShow(chosen.key);
    } catch (e) {
      g.fail(e as Error);
    } finally {
      setBusy(false);
    }
  };
  return (
    <form
      aria-label="Notes for an agent"
      className="shrink-0 border-t border-line bg-surface-2"
      onSubmit={(e) => {
        e.preventDefault();
        if (!busy) void send();
      }}
    >
      <ul className="max-h-36 overflow-y-auto px-2 pt-2">
        {drawn && (
          <li className="flex items-center gap-2 pb-1.5">
            <span className="flex w-2/5 min-w-0 shrink-0 items-center gap-2 text-[12px] text-text-2">
              <img alt="" src={`data:image/png;base64,${drawn.png}`} className="h-8 max-w-20 rounded-[4px] object-cover ring-1 ring-line" />
              <PenLine className="size-3.5 shrink-0" />
              <span className="truncate">Your drawing</span>
            </span>
            <Input
              autoFocus
              aria-label="What to do about the drawing"
              placeholder="What to change"
              value={drawn.text}
              onChange={(e) => onDrawn({ ...drawn, text: e.target.value })}
              className="h-7 min-w-0 flex-1 text-[12px]"
            />
            <IconButton label="Remove the drawing" onClick={() => onDrawn(null)}>
              <X />
            </IconButton>
          </li>
        )}
        {notes.map((n) => (
          <li key={n.id} className="flex items-center gap-2 pb-1.5">
            <span
              className="flex w-2/5 min-w-0 shrink-0 items-center gap-2 text-[12px] text-text-2"
              title={n.picked.source ?? n.picked.selector}
            >
              <Crosshair className="size-3.5 shrink-0 text-text-3" />
              <span className="truncate">{pickedName(n.picked)}</span>
            </span>
            <Input
              autoFocus={!n.text}
              aria-label={`What to do with ${pickedName(n.picked)}`}
              placeholder="What to change"
              value={n.text}
              onChange={(e) => {
                const text = e.target.value;
                onNotes((all) => all.map((x) => (x.id === n.id ? { ...x, text } : x)));
              }}
              className="h-7 min-w-0 flex-1 text-[12px]"
            />
            <IconButton label="Remove this note" onClick={() => onNotes((all) => all.filter((x) => x.id !== n.id))}>
              <X />
            </IconButton>
          </li>
        ))}
      </ul>
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 px-2 pb-2">
        <select
          aria-label="Who gets the notes"
          value={chosen?.key ?? NEW}
          onChange={(e) => setTo(e.target.value)}
          className={cn(selectLook, "min-w-32 flex-1")}
        >
          {g.agents.map((a) => (
            <option key={a.key} value={a.key}>
              {a.place ? `${a.name}, ${a.place}` : a.name}
            </option>
          ))}
          {!drawn && <option value={NEW}>A new agent</option>}
          {drawn && !chosen && <option value={NEW}>Start an agent first</option>}
        </select>
        {notes.length > 0 && (
          <label className="flex shrink-0 items-center gap-1.5 text-[12px] text-text-2" title="Their HTML, look and place too">
            <input
              type="checkbox"
              className="accent-white"
              checked={details}
              onChange={(e) => DETAILS.choose(e.target.checked ? "all" : "few")}
            />
            With page details
          </label>
        )}
        {chosen && !drawn && (
          <label className="flex shrink-0 items-center gap-1.5 text-[12px] text-text-2">
            <input type="checkbox" className="accent-white" checked={picture} onChange={(e) => setPicture(e.target.checked)} />
            With a picture
          </label>
        )}
        <Button type="submit" size="sm" disabled={busy || (!!drawn && !chosen)}>
          Send
        </Button>
      </div>
    </form>
  );
}
