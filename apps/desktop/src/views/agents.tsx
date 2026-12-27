import {
  ArrowRightLeft,
  CornerDownLeft,
  GitFork,
  MessageSquare,
  Moon,
  Pencil,
  PictureInPicture2,
  Plus,
  RotateCw,
  Server,
  ServerOff,
  SquareTerminal,
  Trash2,
} from "lucide-react";
import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Guard } from "@/components/guard";
import { Field, Shell, useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DropdownMenuItem } from "@/components/ui/menu";
import { looksAt } from "@/lib/focus";
import type { Client, OctopusEvent, Launcher, Project, RunInfo, RunOutput, TerminalInfo } from "@/lib/api";
import { type ChatHead, type ChatNow, copies, isBusy, staysChat } from "@/lib/chat";
import { keyOf, onUnsaved, unsaved } from "@/lib/doc";
import { split } from "@/lib/files";
import { stateLook } from "@/lib/format";
import {
  LEAST,
  type Layout,
  type Line,
  type Slot,
  type Tile,
  alongside,
  drag,
  dropped,
  goesAlong,
  holdsWork,
  inFront,
  machineOf,
  parts,
  place,
  rowsOf,
  slotsOf,
  tileLook,
  tileTitle,
} from "@/lib/grid";
import type { Work } from "@/lib/hooks";
import { endLine, runLines } from "@/lib/run";
import { cn } from "@/lib/utils";
import { BrowserTile } from "@/views/browser";
import { PhoneTile } from "@/views/phone";
import { Compare } from "@/views/compare";
import { FileShown } from "@/views/files";
import { OrchestratorTile } from "@/views/orchestrator";
import { RsiTile } from "@/views/rsi";
import { NewChat, Sides } from "@/views/sides";
import { type Frame, type Grid, GridProvider, TileFrame, useGrid } from "@/views/tile";

// The terminal emulator is as big as the rest of the app.
const Screen = lazy(() => import("@/views/screen"));
const Talk = lazy(() => import("@/views/talk"));

/** The size a program starts with; its tile sends its own at once. */
const START = { cols: 80, rows: 24 };

const KEEP = 400;

/** How high the tabs of a place are, and how far down a tile what is let go
 *  on it becomes one of them. */
const TABS = 30;
const TOP = 44;

/** Everybody at work on the project, side by side (ADR-055). */
export function AgentGrid({
  client,
  project,
  work,
  tiles,
  layout,
  onLayout,
  active,
  onActive,
  big,
  onBig,
  onNew,
  onReview,
  onProject,
  onAsk,
  onShow,
  onFloat,
  onFile,
  onChat,
  onNext,
  windowed,
  seen,
}: {
  client: Client;
  project: Project;
  work: Work;
  /** In the order they are shown. */
  tiles: Tile[];
  layout: Layout;
  onLayout: (l: Layout) => void;
  active: string | null;
  onActive: (key: string) => void;
  big: string | null;
  onBig: (key: string | null) => void;
  onNew: Grid["onNew"];
  onReview: Grid["onReview"];
  onProject: Grid["onProject"];
  onAsk: Grid["onAsk"];
  onShow: Grid["onShow"];
  onFloat: Grid["onFloat"];
  onFile: Grid["onFile"];
  onChat: Grid["onChat"];
  onNext: Grid["onNext"];
  /** The grid is what is shown, and not another view. */
  seen: boolean;
  /** Which other window a tile can go to. */
  windowed: (t: Tile) => { label: string; run: () => void };
}) {
  const box = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [error, setError] = useState<string | null>(null);
  const [comparing, setComparing] = useState<string | null>(null);
  const [talks, setTalks] = useState<Launcher[]>([]);
  const onLook = useCallback(() => {
    client.launchers().then(
      (l) => setTalks(l.agents.filter((a) => a.chat)),
      () => {},
    );
  }, [client]);
  useEffect(onLook, [onLook]);
  const [held, setHeld] = useState<{ key: string; over: string | null; tab: boolean } | null>(null);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const watch = new ResizeObserver(() => {
      // Hidden behind another view: what it was still holds.
      if (el.clientWidth > 0) setSize({ width: el.clientWidth, height: el.clientHeight });
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, []);

  const slots = useMemo(() => slotsOf(tiles, layout), [tiles, layout]);
  const rows = useMemo(
    () => rowsOf(slots.length, size.width, layout.columns, size.height),
    [slots.length, size.width, size.height, layout.columns],
  );
  const spots = useMemo(() => place(rows, layout.widths, layout.heights), [rows, layout.widths, layout.heights]);
  const tall = Math.max(size.height, rows.length * LEAST.height);
  const filled = big !== null && tiles.some((t) => t.key === big);
  /** Brings a tab to the front. */
  const front = (key: string) => {
    onActive(key);
    onLayout(inFront(layout, key));
    if (filled) onBig(key);
  };

  const agents = useMemo(
    () => [
      ...work.terminals
        .filter((t) => t.kind === "agent" && (t.running || t.asleep))
        .map((t) => ({ key: `terminal:${t.id}`, name: t.title, place: t.place })),
      ...work.chats.map((c) => ({ key: `chat:${c.id}`, name: c.title ?? c.name, place: c.place ?? undefined })),
    ],
    [work.terminals, work.chats],
  );
  const grid = useMemo<Grid>(
    () => ({
      client,
      project,
      lanes: work.lanes,
      runs: work.runs,
      refresh: work.refresh,
      fail: (e) => setError(e.message),
      onNew,
      onReview,
      onProject,
      onAsk,
      onCompare: setComparing,
      onShow,
      talks,
      onLook,
      onChat,
      onNext,
      agents,
      onFloat,
      onFile,
    }),
    [client, project, work.lanes, work.runs, work.refresh, onNew, onReview, onProject, onAsk, onShow, talks, onLook, onChat, onNext, agents, onFloat, onFile],
  );

  /** Moves a tile with the pointer, with the tabs beside it when `whole`: it
   *  goes where it is let go. */
  const grab = (key: string, whole: boolean) => (e: React.PointerEvent) => {
    if (e.button !== 0 || filled) return;
    if (whole && (e.target as HTMLElement).closest("button,a,input,select,[tabindex]")) return;
    const el = box.current;
    if (!el) return;
    const from = { x: e.clientX, y: e.clientY };
    let over: { key: string; tab: boolean } | null = null;
    let moving = false;
    const at = (x: number, y: number) => {
      const b = el.getBoundingClientRect();
      const px = (x - b.left) / b.width;
      const py = (y - b.top + el.scrollTop) / tall;
      const i = spots.tiles.findIndex(
        (r) => px >= r.left && px < r.left + r.width && py >= r.top && py < r.top + r.height,
      );
      const slot = slots[i];
      const down = (py - (spots.tiles[i]?.top ?? 0)) * tall;
      return slot ? { key: slot.key, tab: down < TOP + (slot.tiles.length > 1 ? TABS : 0) } : null;
    };
    const go = (m: PointerEvent) => {
      if (!moving && Math.hypot(m.clientX - from.x, m.clientY - from.y) < 6) return;
      moving = true;
      over = at(m.clientX, m.clientY);
      setHeld({ key, over: over?.key ?? null, tab: !!over?.tab });
    };
    const end = (drop: boolean) => {
      window.removeEventListener("pointermove", go);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", stop);
      window.removeEventListener("keydown", esc);
      setHeld(null);
      if (drop && moving && over) onLayout(dropped(layout, slots, { key, whole }, over));
    };
    const up = () => end(true);
    const stop = () => end(false);
    const esc = (k: KeyboardEvent) => k.key === "Escape" && end(false);
    window.addEventListener("pointermove", go);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", stop);
    window.addEventListener("keydown", esc);
  };

  const shift = (line: Line, by: number, from = layout) => {
    if (line.way === "row") {
      const heights = drag(parts(from.heights, rows.length), line.after, by, LEAST.height / 2 / tall);
      return onLayout({ ...layout, heights });
    }
    const n = rows[line.row] ?? 0;
    const all = rows.map((_, r) => from.widths[r] ?? []);
    all[line.row] = drag(parts(from.widths[line.row], n), line.after, by, LEAST.width / 1.5 / size.width);
    return onLayout({ ...layout, widths: all });
  };

  // Gone once one of them landed.
  const race = work.lanes.races?.find((r) => r.id === comparing);

  return (
    <GridProvider value={grid}>
      {race && <Compare race={race} tiles={tiles} onClose={() => setComparing(null)} />}
      <div className="flex h-full min-h-0 flex-col">
        {(error ?? work.error) && (
          <div role="alert" className="flex items-center gap-3 border-b border-line px-4 py-2 text-[12px] text-danger">
            <span className="min-w-0 flex-1 whitespace-pre-wrap">{error ?? work.error}</span>
            {error && (
              <Button size="sm" variant="ghost" onClick={() => setError(null)}>
                Dismiss
              </Button>
            )}
          </div>
        )}
        <div ref={box} className={cn("relative min-h-0 flex-1 overflow-x-hidden", filled ? "overflow-y-hidden" : "overflow-y-auto")}>
          <div className="relative" style={{ height: filled ? size.height : tall }}>
            {size.width > 0 &&
              slots.flatMap((s, i) => {
                const r = spots.tiles[i];
                if (!r) return [];
                const isBig = s.tiles.some((t) => t.key === big);
                const box = isBig ? { left: 0, top: 0, width: 1, height: 1 } : r;
                const at = {
                  left: `${box.left * 100}%`,
                  top: `${box.top * 100}%`,
                  width: `${box.width * 100}%`,
                };
                const many = s.tiles.length > 1;
                const before = slots[i - 1];
                const over = held?.over === s.key;
                const own = !!held && s.tiles.some((t) => t.key === held.key);
                const all = s.tiles.map((t) => (
                  <div
                    key={t.key}
                    data-tile={t.key}
                    onPointerDownCapture={() => active !== t.key && onActive(t.key)}
                    onFocusCapture={() => active !== t.key && onActive(t.key)}
                    className={cn(
                      "absolute p-1",
                      // It stays in the page, so that its terminal goes on.
                      (t.key !== s.key || (filled && !isBig)) && "invisible",
                      held?.key === t.key && "opacity-50",
                      over && !held?.tab && (!own || many) && "rounded-[14px] ring-2 ring-info",
                    )}
                    style={{ ...at, height: `${box.height * 100}%`, ...(many && { paddingTop: TABS }) }}
                  >
                    <TileOf
                      tile={t}
                      frame={{
                        active: active === t.key,
                        seen: seen && t.key === s.key && (!filled || isBig),
                        big: isBig,
                        onBig: () => onBig(isBig ? null : t.key),
                        onGrab: grab(t.key, true),
                        apart: windowed(t),
                        join:
                          !many && before
                            ? {
                                to: tileTitle(before.tiles.find((x) => x.key === before.key) ?? t),
                                run: () =>
                                  onLayout(
                                    dropped(layout, slots, { key: t.key, whole: true }, { key: before.key, tab: true }),
                                  ),
                              }
                            : undefined,
                        leave: many
                          ? () =>
                              onLayout(dropped(layout, slots, { key: t.key, whole: false }, { key: t.key, tab: false }))
                          : undefined,
                      }}
                      onHide={(run) => onLayout({ ...layout, hidden: [...layout.hidden, run].slice(-200) })}
                      onAway={(path) => onLayout({ ...layout, files: layout.files.filter((p) => p !== path) })}
                    />
                  </div>
                ));
                if (many)
                  all.push(
                    <Tabs
                      key={`tabs:${s.tiles[0]?.key}`}
                      slot={s}
                      work={work}
                      hidden={filled && !isBig}
                      style={at}
                      onFront={front}
                      onGrab={(key) => grab(key, false)}
                    />,
                  );
                if (over && held?.tab && !own)
                  all.push(
                    <div
                      key="drop"
                      className="pointer-events-none absolute z-20 p-1"
                      style={{ ...at, height: TOP + (many ? TABS : 0) }}
                    >
                      <div className="grid h-full place-items-center rounded-[12px] border border-info bg-surface-3 text-[12px] text-text-1">
                        Put it here as a tab
                      </div>
                    </div>,
                  );
                return all;
              })}
            {!filled &&
              spots.lines.map((l) => (
                <Gutter
                  key={l.way === "row" ? `r${l.after}` : `c${l.row}.${l.after}`}
                  line={l}
                  space={{ width: size.width, height: tall }}
                  onStep={(by) => shift(l, by)}
                  onDrag={() => {
                    const from = layout;
                    return (by) => shift(l, by, from);
                  }}
                />
              ))}
          </div>
        </div>
      </div>
    </GridProvider>
  );
}

/** The tabs of tiles that share a place. */
function Tabs({
  slot,
  work,
  hidden,
  style,
  onFront,
  onGrab,
}: {
  slot: Slot;
  work: Work;
  hidden: boolean;
  style: React.CSSProperties;
  onFront: (key: string) => void;
  onGrab: (key: string) => (e: React.PointerEvent) => void;
}) {
  return (
    <div
      role="tablist"
      aria-label="In this tile"
      style={{ ...style, height: TABS }}
      className={cn("absolute z-10 flex gap-1 overflow-x-auto px-1.5 pt-1", hidden && "invisible")}
      onKeyDown={(e) => {
        const step = e.key === "ArrowRight" ? 1 : e.key === "ArrowLeft" ? -1 : 0;
        if (!step) return;
        e.preventDefault();
        const all = [...e.currentTarget.querySelectorAll<HTMLElement>('[role="tab"]')];
        const at = all.indexOf(document.activeElement as HTMLElement);
        all[(at + step + all.length) % all.length]?.focus();
      }}
    >
      {slot.tiles.map((t) => {
        const on = t.key === slot.key;
        const runs = (t.kind === "orchestrator" || t.kind === "rsi") && work.runs.some((r) => r.what === t.kind && r.status === "running");
        const { tone, verb } = runs ? { tone: "creating" as const, verb: "Working" } : tileLook(t, work.lanes);
        return (
          <button
            key={t.key}
            type="button"
            role="tab"
            aria-selected={on}
            tabIndex={on ? 0 : -1}
            title={verb ? `${tileTitle(t)}: ${verb}` : tileTitle(t)}
            onPointerDown={onGrab(t.key)}
            onClick={() => onFront(t.key)}
            className={cn(
              "flex h-6 min-w-0 max-w-44 items-center gap-1.5 rounded-full px-2.5 text-[12px] text-text-3 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
              on && "bg-surface-3 text-text-1",
              !on && tone === "warning" && "text-warning",
            )}
          >
            <LiveDot tone={tone} />
            {t.kind === "chat" && <MessageSquare className="size-3 shrink-0" />}
            {t.kind === "terminal" && <SquareTerminal className="size-3 shrink-0" />}
            <span className="truncate">{tileTitle(t)}</span>
          </button>
        );
      })}
    </div>
  );
}

/** The line between two tiles, which can be moved. */
function Gutter({
  line,
  space,
  onStep,
  onDrag,
}: {
  line: Line;
  space: { width: number; height: number };
  onStep: (by: number) => void;
  onDrag: () => (by: number) => void;
}) {
  const column = line.way === "column";
  return (
    <div
      role="separator"
      tabIndex={0}
      aria-orientation={column ? "vertical" : "horizontal"}
      aria-label={column ? "Width of these tiles" : "Height of these rows"}
      onKeyDown={(e) => {
        const by = { ArrowLeft: -0.02, ArrowUp: -0.02, ArrowRight: 0.02, ArrowDown: 0.02 }[e.key];
        if (by) {
          e.preventDefault();
          onStep(by);
        }
      }}
      onPointerDown={(e) => {
        e.preventDefault();
        const el = e.currentTarget;
        el.setPointerCapture(e.pointerId);
        const from = column ? e.clientX : e.clientY;
        const to = onDrag();
        const go = (m: PointerEvent) =>
          to(((column ? m.clientX : m.clientY) - from) / (column ? space.width : space.height));
        const end = () => {
          el.removeEventListener("pointermove", go);
          el.removeEventListener("pointerup", end);
          el.removeEventListener("pointercancel", end);
        };
        el.addEventListener("pointermove", go);
        el.addEventListener("pointerup", end);
        el.addEventListener("pointercancel", end);
      }}
      className={cn(
        "group absolute z-10 flex touch-none items-center justify-center outline-none",
        column ? "w-2 -translate-x-1/2 cursor-col-resize" : "h-2 -translate-y-1/2 cursor-row-resize",
      )}
      style={{
        left: `${line.at.left * 100}%`,
        top: `${line.at.top * 100}%`,
        ...(column ? { height: `${line.at.height * 100}%` } : { width: "100%" }),
      }}
    >
      <span
        className={cn(
          "rounded-full bg-info opacity-0 transition-opacity group-hover:opacity-70 group-focus-visible:opacity-100",
          column ? "h-10 w-[3px]" : "h-[3px] w-10",
        )}
      />
    </div>
  );
}

type TileProps = {
  tile: Tile;
  frame: Frame;
  onHide: (run: string) => void;
  /** Takes a file out of the grid. */
  onAway: (path: string) => void;
};

function TileOf(p: TileProps) {
  return (
    <Guard what={tileTitle(p.tile)}>
      <TileKind {...p} />
    </Guard>
  );
}

function TileKind({ tile: t, frame, onHide, onAway }: TileProps) {
  switch (t.kind) {
    case "orchestrator":
      return <OrchestratorTile frame={frame} />;
    case "rsi":
      return <RsiTile frame={frame} />;
    case "terminal":
      return <TerminalTile tile={t} terminal={t.terminal} frame={frame} />;
    case "chat":
      return <ChatTile tile={t} chat={t.chat} frame={frame} />;
    case "run":
      return <RunTile tile={t} run={t.run} frame={frame} onHide={onHide} />;
    case "work":
      return <WorkTile tile={t} frame={frame} />;
    case "web":
      return <BrowserTile key={t.tab.id} tile={t} frame={frame} />;
    case "phone":
      return <PhoneTile key={t.phone.id} tile={t} frame={frame} />;
    case "file":
      return <FileTile key={t.path} tile={t} frame={frame} onAway={onAway} />;
  }
}

/** A file of the project beside those who work on it. */
function FileTile({
  tile,
  frame,
  onAway,
}: {
  tile: Extract<Tile, { kind: "file" }>;
  frame: Frame;
  onAway: (path: string) => void;
}) {
  const { client, project, onReview, onFile } = useGrid();
  const [size, setSize] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { dir, name } = split(tile.path);
  const changed = useSyncExternalStore(onUnsaved, unsaved).includes(keyOf(project.id, "", tile.path));
  useEffect(() => {
    let gone = false;
    client.files(project.id, dir, "").then(
      (all) => {
        if (gone) return;
        const f = all.find((e) => e.name === name && e.kind !== "dir");
        if (f) setSize(f.size);
        else setError("This file is not there any more.");
      },
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, project.id, dir, name]);
  return (
    <TileFrame
      frame={frame}
      tone={changed ? "warning" : "idle"}
      title={name}
      verb={changed ? "Not saved" : dir || undefined}
      close={{ label: changed ? "Close. What is not saved stays in Files" : "Close", run: () => onAway(tile.path) }}
    >
      {error ? (
        <div role="alert" className="p-4 text-text-2">
          {error}
        </div>
      ) : (
        size !== null && (
          <FileShown
            client={client}
            project={project.id}
            host=""
            path={tile.path}
            name={name}
            size={size}
            onOpen={(path) => onFile(path, tile.key)}
            onReview={() => onReview("", false)}
          />
        )
      )}
    </TileFrame>
  );
}

/** Asks who goes on with what an agent did, in the same folder. */
function handOver(
  g: Grid,
  workspace: string | undefined,
  of: { terminal: string } | { run: string } | { chat: string },
  live: boolean,
) {
  void g.client.handoff(g.project.id, of).then(
    (h) => g.onNew({ workspace, after: { ...h, ...(live && !("run" in of) ? of : {}) } }),
    g.fail,
  );
}

/** Takes a workspace away with its agent when nothing is lost with it. */
async function tidy(g: Grid, name: string | undefined) {
  if (!name) return;
  const l = (await g.client.lanes(g.project.id)).lanes.find((x) => x.name === name);
  if (!l || !goesAlong(l)) return;
  // Its programs may take a moment to end, and hold the folder until then.
  for (let n = 0; n < 12; n++) {
    try {
      await g.client.removeLane(g.project.id, name, false);
      return;
    } catch {
      await new Promise((r) => setTimeout(r, 400));
    }
  }
}

function TerminalTile({ tile, terminal: t, frame }: { tile: Tile; terminal: TerminalInfo; frame: Frame }) {
  const g = useGrid();
  const look = tileLook(tile, g.lanes);
  // The workspace is another tile's, as for one of a team.
  const mine = tile.place !== undefined || (t.place === undefined && !t.lead);
  const end = () =>
    void g.client
      .closeTerminal(g.project.id, t.id)
      .then(g.refresh)
      .then(() => tidy(g, tile.place))
      .then(g.refresh)
      .catch(g.fail);
  /** What can be done where its program ended. */
  const after = !t.running && !t.asleep && t.place && !t.lead && (
    <Button
      size="sm"
      className="h-6"
      onClick={() => (t.kind === "agent" ? handOver(g, t.place, { terminal: t.id }, true) : g.onNew({ workspace: t.place }))}
    >
      Go on here
    </Button>
  );
  return (
    <TileFrame
      frame={frame}
      tone={look.tone}
      title={tileTitle(tile)}
      verb={look.verb}
      asks={t.running ? t.attention?.text : undefined}
      terminal={t.id}
      place={tile.place ?? (t.kind === "beside" ? t.place : undefined)}
      close={{ label: t.running ? "End it and close" : "Close", run: end }}
      menu={
        (t.running || t.asleep) && t.kind === "agent" && t.here && mine ? (
          <>
            <DropdownMenuItem onSelect={() => handOver(g, t.place, { terminal: t.id }, true)}>
              <ArrowRightLeft /> Hand over to another agent
            </DropdownMenuItem>
            {t.running && t.session && t.stage !== "working" && (
              <DropdownMenuItem
                onSelect={() => void g.client.sleepTerminal(g.project.id, t.id).then(g.refresh).catch(g.fail)}
              >
                <Moon /> Put to sleep
              </DropdownMenuItem>
            )}
            {t.news && t.stage !== "working" && (
              <DropdownMenuItem
                onSelect={() => void g.client.restartTerminal(g.project.id, t.id, START).then(g.refresh).catch(g.fail)}
              >
                <RotateCw /> Start again with what you changed
              </DropdownMenuItem>
            )}
          </>
        ) : t.running && (t.kind === "shell" || t.kind === "wsl") ? (
          <DropdownMenuItem onSelect={() => g.onFloat(tile.key)}>
            <PictureInPicture2 /> Float over everything
          </DropdownMenuItem>
        ) : undefined
      }
      actions={
        t.kind === "agent" && t.here && mine && (t.running || t.asleep || t.session) ? (
          <>
            {/* Also when its program ended: the conversation is still there. */}
            {!t.inside && g.talks.some((a) => a.id === t.agent) && (
              <Sides
                now="terminal"
                name={t.title}
                why={
                  t.running && t.stage === "working"
                    ? "It is at work. Stop it first."
                    : t.session
                      ? undefined
                      : "Its conversation is not known yet. Say something to it first."
                }
                onOther={async () => {
                  const c = await g.client.terminalToChat(g.project.id, t.id);
                  g.onNext(`chat:${c.id}`, { insteadOf: tile.key });
                }}
              />
            )}
            {t.running || t.asleep ? <NewChat by={tile.key} agent={t.agent} /> : after}
          </>
        ) : (
          after
        )
      }
    >
      <Suspense fallback={null}>
        <Screen
          client={g.client}
          project={g.project.id}
          terminal={t}
          active={frame.active}
          onEnded={() => void g.refresh()}
          onWake={(size) => g.client.wakeTerminal(g.project.id, t.id, size).then(g.refresh)}
          onRestart={
            t.kind === "agent" && t.here && t.session && mine
              ? (size) => g.client.restartTerminal(g.project.id, t.id, size).then(g.refresh)
              : undefined
          }
          onAsk={(text) => g.onAsk(`From the terminal of ${tileTitle(tile)}:\n\n${text}\n\n`)}
          onGive={(text) => g.onNew({ task: `From the terminal of ${tileTitle(tile)}:\n\n${text}\n\n` })}
          onFail={g.fail}
        />
      </Suspense>
    </TileFrame>
  );
}

function ChatTile({ tile, chat, frame }: { tile: Tile; chat: ChatHead; frame: Frame }) {
  const g = useGrid();
  const { client, project, refresh, fail, onNext } = g;
  // Its own connection knows sooner than the grid.
  const [live, setLive] = useState<ChatNow | null>(null);
  const h = live?.id === chat.id ? live : chat;
  const look = tileLook({ key: tile.key, kind: "chat", chat: h, place: tile.place }, g.lanes);
  const [name, setName] = useState<string | null>(null);
  const naming = useRequest();
  const busy = isBusy(h);
  // What the user sees here is no news in the inbox.
  const done = frame.active && !busy ? h.done_at : null;
  useEffect(() => {
    if (done === null) return;
    const seen = () => {
      if (!looksAt(tile.key)) return;
      window.removeEventListener("focus", seen);
      void client.inboxRead({ ids: [`chat:${chat.id}:done:${done}`] }).catch(() => {});
    };
    window.addEventListener("focus", seen);
    seen();
    return () => window.removeEventListener("focus", seen);
  }, [client, chat.id, done, tile.key]);
  const act = (f: () => Promise<unknown>) => void f().then(refresh).catch(fail);
  const fork = useCallback(
    async (say?: string) => {
      const c = await client.forkChat(project.id, chat.id);
      if (say) await client.chatDo(project.id, c.id, { act: "say", text: say });
      onNext(`chat:${c.id}`, { beside: tile.key });
    },
    [client, project.id, chat.id, onNext, tile.key],
  );
  return (
    <TileFrame
      frame={frame}
      tone={look.tone}
      title={tileTitle({ key: tile.key, kind: "chat", chat: h })}
      verb={look.verb}
      asks={h.asks[0]?.title}
      terminal={chat.id}
      place={tile.place}
      busy={busy}
      actions={
        <>
          <Sides
            now="chat"
            name={chat.name}
            why={staysChat(h, !live || live.entries.some((e) => e.kind === "user" || e.kind === "agent"))}
            onOther={async () => {
              const t = await client.chatToTerminal(project.id, chat.id, START);
              onNext(`terminal:${t.id}`, { insteadOf: tile.key });
            }}
          />
          <NewChat by={tile.key} agent={chat.agent} />
        </>
      }
      close={{
        label: busy ? "End it and close" : "Close",
        run: () =>
          act(async () => {
            await client.chatDo(project.id, chat.id, { act: "close" });
            localStorage.removeItem(`octopus.chat.draft.${chat.id}`);
            await refresh();
            await tidy(g, tile.place);
          }),
      }}
      menu={
        <>
          <DropdownMenuItem onSelect={() => setName(h.title ?? "")}>
            <Pencil /> Rename
          </DropdownMenuItem>
          {h.can.fork && h.session && (
            <DropdownMenuItem onSelect={() => void fork().catch(fail)}>
              <GitFork /> Go on in a second chat from here
            </DropdownMenuItem>
          )}
          {copies(h) && (
            <DropdownMenuItem
              onSelect={() =>
                void client
                  .chatToTerminal(project.id, chat.id, START, true)
                  .then((t) => onNext(`terminal:${t.id}`, { beside: tile.key }))
                  .catch(fail)
              }
            >
              <SquareTerminal /> Open a copy in its terminal
            </DropdownMenuItem>
          )}
          <DropdownMenuItem onSelect={() => handOver(g, tile.place, { chat: chat.id }, true)}>
            <ArrowRightLeft /> Hand over to another agent
          </DropdownMenuItem>
          {h.status === "idle" && h.can.resume && (
            <DropdownMenuItem onSelect={() => act(() => client.chatDo(project.id, chat.id, { act: "sleep" }))}>
              <Moon /> Put to sleep
            </DropdownMenuItem>
          )}
        </>
      }
    >
      <Suspense fallback={null}>
        <Talk
          client={client}
          project={project.id}
          chat={chat.id}
          active={frame.active}
          onNow={setLive}
          onFork={fork}
          onSignIn={() =>
            void client
              .openTerminal(project.id, { agent: chat.agent, workspace: tile.place, permissions: "ask", ...START })
              .then((t) => onNext(`terminal:${t.id}`, { beside: tile.key }))
              .catch(fail)
          }
        />
      </Suspense>
      {name !== null && (
        <Shell
          title="Rename this chat"
          text="Its name is on its tile and in the list of agents."
          action="Rename"
          disabled={!name.trim()}
          busy={naming.busy}
          error={naming.error}
          onAction={() =>
            void naming.run(async () => {
              await client.chatDo(project.id, chat.id, { act: "rename", title: name.trim() });
              setName(null);
              await refresh();
            })
          }
          onClose={() => setName(null)}
        >
          <Field autoFocus label="Name" value={name} onChange={(e) => setName(e.target.value)} />
        </Shell>
      )}
    </TileFrame>
  );
}

/** Follows what a run says until it ended and all of it is here. */
function useOutput(client: Client, project: string, run: RunInfo) {
  const [out, setOut] = useState<{ events: OctopusEvent[]; text: string[]; result: RunOutput["result"] }>({
    events: [],
    text: [],
    result: null,
  });
  const { id } = run;
  useEffect(() => {
    let gone = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let after: number | null = null;
    setOut({ events: [], text: [], result: null });
    const look = async () => {
      let wait = 1000;
      try {
        const v = await client.runOutput(project, id, after);
        if (gone) return;
        const more = v.cursor !== after;
        after = v.cursor;
        if (v.events.length || v.text.length || v.result) {
          setOut((o) => ({
            events: [...o.events, ...v.events].slice(-KEEP),
            text: [...o.text, ...v.text].slice(-KEEP),
            result: v.result ?? o.result,
          }));
        }
        if (v.run.status !== "running" && !more) return;
        if (more) wait = v.run.status === "running" ? 700 : 0;
      } catch {
        wait = 4000;
      }
      if (!gone) timer = setTimeout(() => void look(), wait);
    };
    void look();
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  }, [client, project, id]);
  return out;
}

function RunTile({
  tile,
  run,
  frame,
  onHide,
}: {
  tile: Tile;
  run: RunInfo;
  frame: Frame;
  onHide: (run: string) => void;
}) {
  const g = useGrid();
  const out = useOutput(g.client, g.project.id, run);
  const lines = useMemo(() => runLines(out.events), [out.events]);
  const running = run.status === "running";
  const look = tileLook(tile, g.lanes);
  const [more, setMore] = useState("");
  const asked = useRequest();
  const list = useRef<HTMLDivElement>(null);
  const stay = useRef(true);
  useEffect(() => {
    const el = list.current;
    // Someone who scrolled up is reading.
    if (el && stay.current) el.scrollTop = el.scrollHeight;
  }, [lines, out.result, out.text]);

  const goOn = () => {
    const text = more.trim();
    if (!text || asked.busy) return;
    void asked.run(async () => {
      await g.client.startRun(g.project.id, {
        task: `${text}\n\nThis goes on from earlier work here: ${run.task.slice(0, 600)}`,
        ...(run.agent ? { agent: run.agent } : { model: run.model }),
        ...(run.place ? { workspace: run.place } : {}),
      });
      setMore("");
      // The new one stands here for its workspace; elsewhere this one goes.
      if (!run.place) onHide(run.id);
      await g.refresh();
    });
  };
  const state = out.result?.state.toUpperCase();
  return (
    <TileFrame
      frame={frame}
      tone={look.tone}
      title={tileTitle(tile)}
      verb={look.verb}
      place={run.place}
      busy={running}
      menu={
        running ? undefined : (
          <DropdownMenuItem onSelect={() => handOver(g, run.place, { run: run.id }, false)}>
            <ArrowRightLeft /> Hand over to another agent
          </DropdownMenuItem>
        )
      }
      close={
        running
          ? { label: "Stop it", run: () => void g.client.cancelRun(g.project.id, run.id).then(g.refresh, g.fail) }
          : {
              label: "Put away",
              run: () => {
                onHide(run.id);
                void tidy(g, run.place).then(g.refresh).catch(g.fail);
              },
            }
      }
    >
      <div className="flex h-full flex-col">
        <div
          ref={list}
          onScroll={(e) => {
            const el = e.currentTarget;
            stay.current = el.scrollHeight - el.scrollTop - el.clientHeight < 40;
          }}
          className="min-h-0 flex-1 overflow-y-auto px-3 py-2.5 text-[12px] leading-relaxed"
        >
          <div className="mb-2 whitespace-pre-wrap rounded-[8px] bg-surface-3 px-2.5 py-1.5 text-text-1">
            {run.task.split("\n\nThis goes on from")[0]}
          </div>
          <div className="mb-2 font-mono text-[11px] text-text-3">{run.model ?? run.agent}</div>
          {lines.map((l) => (
            <div
              key={l.key}
              className={cn(
                "break-words py-0.5",
                l.kind === "said" && "whitespace-pre-wrap text-text-1",
                l.kind === "did" && "truncate font-mono text-[11px] text-text-3",
                l.kind === "state" && "text-text-2",
                l.kind === "bad" && "line-clamp-3 text-warning",
              )}
            >
              {l.text}
            </div>
          ))}
          {!running && out.text.length > 0 && (
            <pre className="mt-1 whitespace-pre-wrap font-mono text-[11px] text-text-3">{out.text.slice(-12).join("\n")}</pre>
          )}
          {running && (
            <div className="flex items-center gap-2 py-1 text-text-2">
              <PixelGlyph tone="creating" size={10} /> Working
            </div>
          )}
          {out.result && state && (
            <div className="mt-2 flex items-start gap-2 border-t border-line pt-2">
              <LiveDot tone={stateLook(state).tone} className="mt-1.5" />
              <div className="min-w-0">
                <div className="text-text-1">{endLine(state)}</div>
                {out.result.blocker && <div className="text-warning">{out.result.blocker}</div>}
              </div>
            </div>
          )}
        </div>
        {!running && (
          <form
            className="shrink-0 border-t border-line p-2"
            onSubmit={(e) => {
              e.preventDefault();
              goOn();
            }}
          >
            {asked.error && <div className="mb-1.5 text-[12px] text-danger">{asked.error}</div>}
            <div className="flex gap-1.5">
              <Input
                value={more}
                onChange={(e) => setMore(e.target.value)}
                placeholder="Ask for more"
                aria-label="Ask for more"
              />
              <Button type="submit" size="icon" variant="ghost" aria-label="Send" disabled={!more.trim() || asked.busy}>
                <CornerDownLeft />
              </Button>
            </div>
          </form>
        )}
      </div>
    </TileFrame>
  );
}

/** A workspace nobody is in: what it holds, and what can become of it. */
function WorkTile({ tile, frame }: { tile: Extract<Tile, { kind: "work" }>; frame: Frame }) {
  const g = useGrid();
  const look = tileLook(tile, g.lanes);
  const lane = g.lanes.lanes.find((l) => l.name === tile.place);
  const [removing, setRemoving] = useState(false);
  const [ending, setEnding] = useState(false);
  const machine = machineOf(g.lanes, tile.place);
  /** Nothing is being done with it just now. */
  const still = machine?.phase === "ready" || machine?.phase === "suspended" || machine?.phase === "failed";
  const act = (action: "suspend" | "resume") => {
    void g.client.machineDo(g.project.id, tile.place, action).then(g.refresh, g.fail).finally(g.refresh);
    // It takes a while, which shows at once.
    setTimeout(g.refresh, 600);
  };
  const { busy, error, run, clear } = useRequest();
  const drop = useCallback(
    (force: boolean) =>
      run(async () => {
        await g.client.removeLane(g.project.id, tile.place, force);
        setRemoving(false);
        await g.refresh();
      }),
    [g, tile.place, run],
  );
  const holds = lane && holdsWork(lane);
  const span = alongside(lane, g.project.id);
  const leader = span.leads ? undefined : span.lead;
  return (
    <TileFrame
      frame={frame}
      tone={look.tone}
      title={tileTitle(tile)}
      verb={look.verb}
      place={tile.place}
      menu={
        <>
          {machine?.phase === "ready" && machine.recipe.suspend && (
            <DropdownMenuItem onSelect={() => act("suspend")}>
              <Moon /> Suspend its machine
            </DropdownMenuItem>
          )}
          {still && lane && (
            <DropdownMenuItem danger onSelect={() => setEnding(true)}>
              <ServerOff /> End its machine
            </DropdownMenuItem>
          )}
          {lane && (
            <DropdownMenuItem
              danger
              onSelect={() => {
                // An old error would offer to remove it whatever it holds.
                clear();
                setRemoving(true);
              }}
            >
              <Trash2 /> Remove workspace
            </DropdownMenuItem>
          )}
        </>
      }
    >
      <div className="flex h-full flex-col gap-2 overflow-y-auto p-3 text-[12px]">
        {machine && (
          <div className="flex flex-col items-start gap-2 rounded-[12px] border border-line px-3 py-2">
            <div className="flex w-full items-center gap-2 text-text-2">
              <Server className="size-3.5 shrink-0 text-text-3" />
              <span className="min-w-0 flex-1 truncate font-mono text-[11px]">{machine.host}</span>
              {machine.phase === "suspended" && (
                <Button size="sm" onClick={() => act("resume")}>
                  Resume
                </Button>
              )}
              {machine.phase === "failed" && machine.folder && lane && (
                <Button size="sm" onClick={() => act("resume")}>
                  Try again
                </Button>
              )}
              {machine.phase === "failed" && !(machine.folder && lane) && (
                <Button size="sm" onClick={() => setEnding(true)}>
                  End its machine
                </Button>
              )}
            </div>
            {machine.detail && (
              <pre className="max-h-40 w-full overflow-y-auto whitespace-pre-wrap break-words font-mono text-[11px] text-warning">
                {machine.detail}
              </pre>
            )}
            {!lane && <div className="text-text-3">Its workspace is gone. The machine may still cost money.</div>}
          </div>
        )}
        {lane?.trouble && <div className="text-warning">{lane.trouble}</div>}
        {lane?.files.length ? (
          <ul className="font-mono text-[11px] text-text-2">
            {lane.files.slice(0, 60).map((f) => (
              <li key={f} className="truncate">
                {f}
              </li>
            ))}
            {lane.files.length > 60 && <li className="text-text-3">and {lane.files.length - 60} more</li>}
          </ul>
        ) : (
          lane && <div className="text-text-3">Nothing changed here yet.</div>
        )}
        {!lane || (machine && machine.phase !== "ready") ? null : leader ? (
          <>
            <div className="text-text-3">One task over several projects. It is worked on from {leader.name}.</div>
            <Button size="sm" className="self-start" onClick={() => g.onProject(leader.id)}>
              Go to {leader.name}
            </Button>
          </>
        ) : (
          <Button size="sm" className="self-start" onClick={() => g.onNew({ workspace: tile.place })}>
            <Plus /> Start an agent here
          </Button>
        )}
      </div>
      {removing && (
        <Shell
          title={`Remove ${tile.place}?`}
          text={`${
            holds
              ? `Its folder goes, with changes to ${lane.files.length === 1 ? "1 file" : `${lane.files.length} files`} that have not landed. This cannot be undone.`
              : "Its folder goes. It holds nothing the project does not have."
          }${span.others.length ? ` It goes from ${span.others.map((o) => o.name).join(", ")} as well.` : ""}${machine ? " Its machine is ended too." : ""}`}
          // What stopped it is said; the user may not mind.
          action={error ? "Remove anyway" : "Remove"}
          danger
          busy={busy}
          error={error}
          onAction={() => void drop(!!holds || !!error)}
          onClose={() => setRemoving(false)}
        />
      )}
      {ending && <EndMachine place={tile.place} stays={!!lane} onClose={() => setEnding(false)} />}
    </TileFrame>
  );
}

/** Ends the machine of a workspace. What stops it is said, and then it can be
 *  ended without its work, and in the end be forgotten. */
function EndMachine({ place, stays, onClose }: { place: string; stays: boolean; onClose: () => void }) {
  const g = useGrid();
  const { busy, error, run } = useRequest();
  const [step, setStep] = useState(stays ? 0 : 1);
  const go = () =>
    run(async () => {
      try {
        await g.client.machineDo(g.project.id, place, step === 2 ? "forget" : "destroy", step === 1);
      } catch (e) {
        setStep((s) => Math.min(s + 1, 2));
        throw e;
      } finally {
        await g.refresh();
      }
      onClose();
    });
  return (
    <Shell
      title={`End the machine of ${place}?`}
      text={
        step === 2
          ? "Octopus can take it off its list. That ends nothing: look at its provider, where it may go on costing money."
          : step === 1
            ? "It is ended as it is. What is only there is lost."
            : "Its work is brought here first. The workspace stays, and work goes on here."
      }
      action={step === 2 ? "Take it off the list" : step === 1 ? "End it anyway" : "End it"}
      danger
      busy={busy}
      error={error}
      onAction={() => void go()}
      onClose={onClose}
    />
  );
}
