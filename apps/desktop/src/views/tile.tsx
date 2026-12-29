import { AppWindow, FileDiff, GitMerge, Layers2, Maximize2, Minimize2, MoreHorizontal, SquareSplitHorizontal, X } from "lucide-react";
import { createContext, useContext, useEffect, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { IconButton, Tip } from "@/components/ui/tip";
import type { Client, Handoff, Lanes, Launcher, Project, RunInfo } from "@/lib/api";
import { type Tone, ago } from "@/lib/format";
import { alongside, holdsWork, landingUnderWay } from "@/lib/grid";
import { faultOf } from "@/lib/run";
import { shortcut } from "@/lib/keys";
import { cn } from "@/lib/utils";

/** What an agent is started with. */
export type Asked = {
  /** One that is there already. */
  workspace?: string;
  task?: string;
  /** A command line for a terminal instead, which is saved with its name. */
  command?: { name: string; line: string };
  /** A web page instead of an agent. */
  page?: boolean;
  /** A phone instead of an agent. */
  phone?: boolean;
  /** Another agent's work it goes on with. */
  after?: Handoff & {
    /** Its terminal or chat, which ends once the new one is there. */
    terminal?: string;
    chat?: string;
  };
};

/** Where a new tile goes. */
export type Next = { insteadOf: string } | { beside: string };

/** What every tile of the grid can use. */
export type Grid = {
  client: Client;
  project: Project;
  lanes: Lanes;
  runs: RunInfo[];
  refresh: () => Promise<void>;
  /** Shows what is asked, over the grid. */
  fail: (e: Error) => void;
  /** Starts an agent; in a workspace that is there already, if named. */
  onNew: (o?: Asked) => void;
  /** Of another project, if named. */
  onReview: (workspace: string, saved: boolean, project?: string) => void;
  /** Goes to another project. */
  onProject: (id: string) => void;
  /** Starts a message to the Advisor. */
  onAsk: (text: string) => void;
  /** Shows a race side by side. */
  onCompare: (race: string) => void;
  /** Shows a tile, also one that is about to be there. */
  onShow: (key: string) => void;
  /** The agents that can be talked to in a chat, once they are installed. */
  talks: Launcher[];
  /** Looks again which those are. */
  onLook: () => void;
  /** Opens a chat with an agent as a tab of the tile `by`. */
  onChat: (agent: string, by: string) => void;
  /** Shows a tile that is new, instead of the one it goes on from or as a
   *  tab beside one. */
  onNext: (key: string, at: Next) => void;
  /** Takes a terminal out of the grid, to be over everything. */
  onFloat: (key: string) => void;
  /** Those who can be given something to do. */
  agents: { key: string; name: string; place?: string }[];
  /** Shows a file of the project as a tab of the tile `by`. */
  onFile: (path: string, by: string) => void;
};
const GridContext = createContext<Grid | null>(null);
export const GridProvider = GridContext.Provider;
export function useGrid(): Grid {
  const g = useContext(GridContext);
  if (!g) throw new Error("outside the grid");
  return g;
}

/** Why the last run of the Orchestrator or RSI ended on its own, if it did:
 *  nobody else would say it. */
export function useFault(what: "orchestrator" | "rsi"): string | null {
  const { client, project, runs } = useGrid();
  const [why, setWhy] = useState<{ run: string; text: string } | null>(null);
  const last = runs.filter((r) => r.what === what).sort((a, b) => b.started_at.localeCompare(a.started_at))[0];
  const failed = last && last.status === "exited" && last.exit_code !== 0 ? last.id : null;
  useEffect(() => {
    if (!failed) return;
    let gone = false;
    client.runOutput(project.id, failed, null).then(
      (o) => {
        const text = faultOf(o.text);
        if (!gone && text) setWhy({ run: failed, text });
      },
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [client, project.id, failed]);
  return why && why.run === failed ? `It stopped: ${why.text}` : null;
}

/** Where a tile is and what the grid does with it. */
export type Frame = {
  active: boolean;
  /** Somebody can see it: it is in front, and so is the grid. */
  seen: boolean;
  big: boolean;
  onBig: () => void;
  onGrab: (e: React.PointerEvent) => void;
  /** Puts it with the tile before it, as tabs of one place. */
  join?: { to: string; run: () => void };
  /** Gives it a place of its own again. */
  leave?: () => void;
  /** Shows it in another window. */
  apart: { label: string; run: () => void };
};

const MOVING: Tone[] = ["analyzing", "thinking", "creating", "shipping"];

/** A tile: who it is, how it goes, what can be done with it, and the work
 *  itself. Its top moves it. */
export function TileFrame({
  frame,
  tone,
  title,
  verb,
  asks,
  place,
  actions,
  menu,
  close,
  busy,
  terminal,
  children,
}: {
  frame: Frame;
  tone: Tone;
  title: string;
  verb?: string;
  /** What it asks for, in place of the verb. */
  asks?: string;
  /** Its workspace. */
  place?: string;
  actions?: React.ReactNode;
  menu?: React.ReactNode;
  close?: { label: string; run: () => void };
  /** Its work goes on, so it cannot land yet. */
  busy?: boolean;
  /** Its terminal or chat: what it says of itself is kept with that. */
  terminal?: string;
  children: React.ReactNode;
}) {
  const { notes } = useGrid().lanes;
  const note = (place && notes?.[place]) || (terminal && notes?.[terminal]) || null;
  return (
    <section
      aria-label={title}
      className={cn(
        "@container flex h-full flex-col overflow-hidden rounded-[12px] border bg-surface-1",
        tone === "warning" ? "border-warning/40" : frame.active ? "border-white/20" : "border-line",
      )}
    >
      <header
        onPointerDown={frame.onGrab}
        onDoubleClick={(e) => !(e.target as HTMLElement).closest("button") && frame.onBig()}
        className="flex h-9 shrink-0 cursor-grab select-none items-center gap-1 border-b border-line pl-3 pr-1 active:cursor-grabbing @md:gap-2"
      >
        <span title={verb} className="mr-1 flex shrink-0 items-center @md:mr-0">
          {MOVING.includes(tone) ? <PixelGlyph tone={tone} size={11} /> : <LiveDot tone={tone} />}
        </span>
        <span className="flex min-w-0 flex-1 items-center gap-2 overflow-hidden">
          <span
            className={cn("truncate text-[13px] font-medium text-text-1", asks ? "max-w-[60%] shrink-0" : "min-w-0")}
            title={title}
          >
            {title}
          </span>
          {asks ? (
            <span className="min-w-0 truncate text-[11px] text-warning" title={asks}>
              {asks}
            </span>
          ) : (
            // Its dot says it too, and its name needs the room.
            verb && <span className={cn("shrink-0 whitespace-nowrap text-[11px] text-text-3", actions && "hidden @md:inline")}>{verb}</span>
          )}
        </span>
        {place && <LaneChip name={place} busy={busy} />}
        {actions}
        {
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <button
                type="button"
                aria-label={`More for ${title}`}
                className="grid size-7 shrink-0 place-items-center rounded-full text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
              >
                <MoreHorizontal className="size-3.5" />
              </button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              {menu}
              {menu && <DropdownMenuSeparator />}
              {frame.join && (
                <DropdownMenuItem onSelect={frame.join.run}>
                  <Layers2 /> Make it a tab beside {frame.join.to}
                </DropdownMenuItem>
              )}
              {frame.leave && (
                <DropdownMenuItem onSelect={frame.leave}>
                  <SquareSplitHorizontal /> Give it a tile of its own
                </DropdownMenuItem>
              )}
              <DropdownMenuItem onSelect={frame.apart.run}>
                <AppWindow /> {frame.apart.label}
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        }
        <IconButton label={frame.big ? "Back to the grid" : "Fill the window"} keys={shortcut("big")} onClick={frame.onBig}>
          {frame.big ? <Minimize2 /> : <Maximize2 />}
        </IconButton>
        {close && (
          <IconButton label={close.label} onClick={close.run}>
            <X />
          </IconButton>
        )}
      </header>
      {note && (
        <div className="flex shrink-0 items-baseline gap-2 border-b border-line px-3 py-1 text-[12px]" title={note.text || undefined}>
          <span className={cn("min-w-0 truncate text-text-2", note.text && "flex-1")}>{note.text}</span>
          {!!note.values?.length && (
            <span className={cn("flex min-w-0 items-baseline gap-3 overflow-hidden", note.text ? "max-w-[60%]" : "flex-1")}>
              {note.values.map((v) => (
                <span key={v.name} title={`${v.name}: ${v.value}`} className="shrink-0 whitespace-nowrap text-text-3">
                  {v.name} <span className="font-mono text-[11px] text-text-1">{v.value}</span>
                </span>
              ))}
            </span>
          )}
          <span className="shrink-0 text-[11px] text-text-3">{ago(note.at)}</span>
        </div>
      )}
      {place && <LandingStrip name={place} />}
      <div className="min-h-0 flex-1">{children}</div>
    </section>
  );
}

/** The workspace of a tile: what it changed, who else changes the same, and
 *  the one way its work gets into the project. */
function LaneChip({ name, busy }: { name: string; busy?: boolean }) {
  const { client, project, lanes, refresh, fail, onReview, onCompare } = useGrid();
  const l = lanes.lanes.find((x) => x.name === name);
  if (!l) return null;
  const n = l.files.length;
  const meets = l.meets.filter((m) => m.clash.length > 0);
  const landing = landingUnderWay(lanes.landings[name]);
  const race = lanes.races?.find((r) => r.places.includes(name));
  const { others } = alongside(l, project.id);
  return (
    <>
      {(meets.length > 0 || l.clash.length > 0) && (
        <Tip
          text={
            l.clash.length
              ? `What landed since changed the same lines of ${l.clash.join(", ")}. Its agent settles that when you land it.`
              : `${meets.map((m) => `${m.with} changes the same lines of ${m.clash.join(", ")}`).join(". ")}. Whoever lands last settles it.`
          }
        >
          <span tabIndex={0} aria-label="Others change the same lines" className="shrink-0 rounded-full p-1 text-warning">
            <GitMerge className="size-3.5" />
          </span>
        </Tip>
      )}
      <Tip text={`${n ? "Review what it changed in" : "Works in"} ${name}${others.length ? `. Works on ${others.map((o) => o.name).join(", ")} as well` : ""}`}>
        <button
          type="button"
          onClick={() => onReview(name, l.ahead > 0 && !l.unsaved)}
          className="flex h-6 shrink-0 items-center gap-1.5 rounded-full px-2 font-mono text-[11px] text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
        >
          <FileDiff className="size-3 shrink-0" />
          <span className="hidden max-w-40 truncate @md:inline">{name}</span>
          {n > 0 && <span className="shrink-0 text-text-1">{n}</span>}
        </button>
      </Tip>
      {others.map((o) => (
        <Tip key={o.id} text={`It works on ${o.name} as well. Review what it changed there`}>
          <button
            type="button"
            onClick={() => onReview(name, false, o.id)}
            className="hidden h-6 max-w-32 shrink-0 truncate rounded-full border border-line px-2 text-[11px] text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60 @md:inline"
          >
            {o.name}
          </button>
        </Tip>
      ))}
      {race && !landing && (
        <Tip text={`${race.places.length} agents do this task. See them side by side and pick the one that lands`}>
          <Button size="sm" className="h-6 shrink-0" onClick={() => onCompare(race.id)}>
            Compare
          </Button>
        </Tip>
      )}
      {!race && holdsWork(l) && !landing && !busy && (
        <Tip
          text={
            others.length
              ? `Merge it with the newest of each project, check it, and bring it into all ${others.length + 1} or none`
              : "Merge it with the newest project, check it, and bring it in"
          }
        >
          <Button
            size="sm"
            variant="default"
            className="h-6 shrink-0"
            onClick={() => void client.landLane(project.id, name).then(refresh, fail)}
          >
            Land
          </Button>
        </Tip>
      )}
    </>
  );
}

/** How landing goes, for as long as it says something. */
function LandingStrip({ name }: { name: string }) {
  const { lanes, onNew } = useGrid();
  const step = lanes.landings[name];
  const lane = lanes.lanes.find((l) => l.name === name);
  // New work since makes an old answer stale.
  if (!step || step.phase === "nothing" || (step.phase === "landed" && lane && holdsWork(lane))) return null;
  const { phase, prompt } = step;
  const bad = phase === "clash" || phase === "failed" || phase === "stopped";
  return (
    <div role="status" className="flex shrink-0 items-center gap-2 border-b border-line px-3 py-1.5 text-[12px]">
      {landingUnderWay(step) ? (
        <PixelGlyph tone="shipping" size={11} />
      ) : (
        <LiveDot tone={phase === "landed" ? "success" : "warning"} />
      )}
      <span className={cn("min-w-0 flex-1", bad ? "text-warning" : "text-text-2")}>
        {phase === "landed" ? "Landed. " : ""}
        {step.detail}
      </span>
      {bad && prompt && (
        <Button size="sm" onClick={() => onNew({ workspace: name, task: prompt })}>
          Have an agent settle it
        </Button>
      )}
    </div>
  );
}
