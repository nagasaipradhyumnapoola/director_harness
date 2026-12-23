import { ArrowRightLeft, CornerDownLeft, Plus, Trash2 } from "lucide-react";
import { Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Guard } from "@/components/guard";
import { Shell, useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DropdownMenuItem } from "@/components/ui/menu";
import type { Client, DirectorEvent, Project, RunInfo, RunOutput, TerminalInfo } from "@/lib/api";
import { stateLook } from "@/lib/format";
import {
  LEAST,
  type Layout,
  type Line,
  type Tile,
  alongside,
  drag,
  goesAlong,
  holdsWork,
  move,
  parts,
  place,
  rowsOf,
  tileLook,
  tileTitle,
} from "@/lib/grid";
import type { Work } from "@/lib/hooks";
import { endLine, runLines } from "@/lib/run";
import { cn } from "@/lib/utils";
import { Compare } from "@/views/compare";
import { OrchestratorTile } from "@/views/orchestrator";
import { RsiTile } from "@/views/rsi";
import { type Frame, type Grid, GridProvider, TileFrame, useGrid } from "@/views/tile";

// The terminal emulator is as big as the rest of the app.
const Screen = lazy(() => import("@/views/screen"));

const KEEP = 400;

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
}) {
  const box = useRef<HTMLDivElement>(null);
  const [size, setSize] = useState({ width: 0, height: 0 });
  const [error, setError] = useState<string | null>(null);
  const [comparing, setComparing] = useState<string | null>(null);
  const [held, setHeld] = useState<{ key: string; over: string | null } | null>(null);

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

  const rows = useMemo(
    () => rowsOf(tiles.length, size.width, layout.columns, size.height),
    [tiles.length, size.width, size.height, layout.columns],
  );
  const spots = useMemo(() => place(rows, layout.widths, layout.heights), [rows, layout.widths, layout.heights]);
  const tall = Math.max(size.height, rows.length * LEAST.height);
  const keys = tiles.map((t) => t.key);
  const filled = big !== null && keys.includes(big);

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
    }),
    [client, project, work.lanes, work.runs, work.refresh, onNew, onReview, onProject, onAsk],
  );

  /** Moves a tile with the pointer: it goes where it is let go. */
  const grab = (key: string) => (e: React.PointerEvent) => {
    if (e.button !== 0 || filled || (e.target as HTMLElement).closest("button,a,input,select,[tabindex]")) return;
    const el = box.current;
    if (!el) return;
    const from = { x: e.clientX, y: e.clientY };
    let over: string | null = null;
    let moving = false;
    const at = (x: number, y: number) => {
      const b = el.getBoundingClientRect();
      const px = (x - b.left) / b.width;
      const py = (y - b.top + el.scrollTop) / tall;
      const i = spots.tiles.findIndex(
        (r) => px >= r.left && px < r.left + r.width && py >= r.top && py < r.top + r.height,
      );
      return keys[i] ?? null;
    };
    const go = (m: PointerEvent) => {
      if (!moving && Math.hypot(m.clientX - from.x, m.clientY - from.y) < 6) return;
      moving = true;
      over = at(m.clientX, m.clientY);
      setHeld({ key, over });
    };
    const end = (drop: boolean) => {
      window.removeEventListener("pointermove", go);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", stop);
      window.removeEventListener("keydown", esc);
      setHeld(null);
      if (drop && moving && over && over !== key) onLayout({ ...layout, order: move(keys, key, over) });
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
              tiles.map((t, i) => {
                const r = spots.tiles[i];
                if (!r) return null;
                const isBig = big === t.key;
                const box = isBig ? { left: 0, top: 0, width: 1, height: 1 } : r;
                return (
                  <div
                    key={t.key}
                    data-tile={t.key}
                    onPointerDownCapture={() => active !== t.key && onActive(t.key)}
                    onFocusCapture={() => active !== t.key && onActive(t.key)}
                    className={cn(
                      "absolute p-1",
                      filled && !isBig && "invisible",
                      held?.key === t.key && "opacity-50",
                      held && held.over === t.key && held.key !== t.key && "rounded-[14px] ring-2 ring-info",
                    )}
                    style={{
                      left: `${box.left * 100}%`,
                      top: `${box.top * 100}%`,
                      width: `${box.width * 100}%`,
                      height: `${box.height * 100}%`,
                    }}
                  >
                    <TileOf
                      tile={t}
                      frame={{
                        active: active === t.key,
                        big: isBig,
                        onBig: () => onBig(isBig ? null : t.key),
                        onGrab: grab(t.key),
                      }}
                      onHide={(run) => onLayout({ ...layout, hidden: [...layout.hidden, run].slice(-200) })}
                    />
                  </div>
                );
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

function TileOf(p: { tile: Tile; frame: Frame; onHide: (run: string) => void }) {
  return (
    <Guard what={tileTitle(p.tile)}>
      <TileKind {...p} />
    </Guard>
  );
}

function TileKind({ tile: t, frame, onHide }: { tile: Tile; frame: Frame; onHide: (run: string) => void }) {
  switch (t.kind) {
    case "orchestrator":
      return <OrchestratorTile frame={frame} />;
    case "rsi":
      return <RsiTile frame={frame} />;
    case "terminal":
      return <TerminalTile tile={t} terminal={t.terminal} frame={frame} />;
    case "run":
      return <RunTile tile={t} run={t.run} frame={frame} onHide={onHide} />;
    case "work":
      return <WorkTile tile={t} frame={frame} />;
  }
}

/** Asks who goes on with what an agent did, in the same folder. */
function handOver(g: Grid, workspace: string | undefined, of: { terminal: string } | { run: string }, live: boolean) {
  void g.client.handoff(g.project.id, of).then(
    (h) => g.onNew({ workspace, after: { ...h, ...(live && "terminal" in of ? { terminal: of.terminal } : {}) } }),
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
  const end = () =>
    void g.client
      .closeTerminal(g.project.id, t.id)
      .then(g.refresh)
      .then(() => (t.kind === "beside" ? undefined : tidy(g, t.place)))
      .then(g.refresh)
      .catch(g.fail);
  return (
    <TileFrame
      frame={frame}
      tone={look.tone}
      title={tileTitle(tile)}
      verb={look.verb}
      asks={t.running ? t.attention?.text : undefined}
      terminal={t.id}
      place={t.place}
      close={{ label: t.running ? "End it and close" : "Close", run: end }}
      menu={
        t.running && t.kind === "agent" && t.here ? (
          <DropdownMenuItem onSelect={() => handOver(g, t.place, { terminal: t.id }, true)}>
            <ArrowRightLeft /> Hand over to another agent
          </DropdownMenuItem>
        ) : undefined
      }
      actions={
        !t.running && t.place ? (
          <Button
            size="sm"
            className="h-6"
            onClick={() =>
              t.kind === "agent" ? handOver(g, t.place, { terminal: t.id }, true) : g.onNew({ workspace: t.place })
            }
          >
            Go on here
          </Button>
        ) : undefined
      }
    >
      <Suspense fallback={null}>
        <Screen
          client={g.client}
          project={g.project.id}
          terminal={t}
          active={frame.active}
          onEnded={() => void g.refresh()}
          onAsk={(text) => g.onAsk(`From the terminal of ${tileTitle(tile)}:\n\n${text}\n\n`)}
          onGive={(text) => g.onNew({ task: `From the terminal of ${tileTitle(tile)}:\n\n${text}\n\n` })}
          onFail={g.fail}
        />
      </Suspense>
    </TileFrame>
  );
}

/** Follows what a run says until it ended and all of it is here. */
function useOutput(client: Client, project: string, run: RunInfo) {
  const [out, setOut] = useState<{ events: DirectorEvent[]; text: string[]; result: RunOutput["result"] }>({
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
  const { busy, error, run } = useRequest();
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
        <DropdownMenuItem danger onSelect={() => setRemoving(true)}>
          <Trash2 /> Remove workspace
        </DropdownMenuItem>
      }
    >
      <div className="flex h-full flex-col gap-2 overflow-y-auto p-3 text-[12px]">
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
          <div className="text-text-3">Nothing changed here yet.</div>
        )}
        {leader ? (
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
          }${span.others.length ? ` It goes from ${span.others.map((o) => o.name).join(", ")} as well.` : ""}`}
          // What stopped it is said; the user may not mind.
          action={error ? "Remove anyway" : "Remove"}
          danger
          busy={busy}
          error={error}
          onAction={() => void drop(!!holds || !!error)}
          onClose={() => setRemoving(false)}
        />
      )}
    </TileFrame>
  );
}
