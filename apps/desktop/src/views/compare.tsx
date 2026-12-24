import { useCallback, useMemo, useState } from "react";
import { useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { Race } from "@/lib/api";
import { type Tile, landingUnderWay, tileLook, tileTitle } from "@/lib/grid";
import { usePoll } from "@/lib/hooks";
import { isBusy } from "@/lib/chat";
import { countLines, parseDiff } from "@/lib/review";
import { cn } from "@/lib/utils";
import { useGrid } from "@/views/tile";

/** Lines shown of one agent's work; Review has all of it. */
const LINES = 1500;

/** What each agent made of the same task, side by side. One lands. */
export function Compare({ race, tiles, onClose }: { race: Race; tiles: Tile[]; onClose: () => void }) {
  const { client, project, refresh } = useGrid();
  const { busy, error, run } = useRequest();
  const then = (f: () => Promise<unknown>) =>
    void run(async () => {
      await f();
      await refresh();
      onClose();
    });
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent
        className="h-[88vh] max-h-[88vh] w-[96vw] gap-3"
        // On no button: each of them decides something.
        onOpenAutoFocus={(e) => {
          e.preventDefault();
          (e.currentTarget as HTMLElement).focus();
        }}
      >
        <DialogTitle>Which one lands?</DialogTitle>
        <DialogDescription className="line-clamp-2 pr-8" title={race.task}>
          {race.task}
        </DialogDescription>
        <div className="flex min-h-0 flex-1 gap-2 overflow-x-auto">
          {race.places.map((place) => (
            <Column
              key={place}
              place={place}
              tile={tiles.find((t) => t.place === place)}
              busy={busy}
              onPick={() => then(() => client.pickRace(project.id, race.id, place))}
            />
          ))}
        </div>
        {error && (
          <div role="alert" className="text-[12px] text-danger">
            {error}
          </div>
        )}
        <div className="flex items-center justify-between gap-3">
          <span className="text-[12px] text-text-3">
            Once one landed, the others are put away. Their work stays on their branches.
          </span>
          <Button variant="ghost" disabled={busy} onClick={() => then(() => client.endRace(project.id, race.id))}>
            Keep them all
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

function Column({ place, tile, busy, onPick }: { place: string; tile?: Tile; busy: boolean; onPick: () => void }) {
  const { client, project, lanes } = useGrid();
  const [diff, setDiff] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const look = useCallback(async () => {
    try {
      setDiff(await client.laneDiff(project.id, place));
      setError(null);
    } catch (e) {
      setError((e as Error).message);
    }
  }, [client, project.id, place]);
  usePoll(look, 4000, true);
  const files = useMemo(() => (diff === null ? null : parseDiff(diff)), [diff]);
  const count = useMemo(() => countLines(files ?? []), [files]);
  const state = tile && tileLook(tile, lanes);
  const working = (tile?.kind === "run" && tile.run.status === "running") || (tile?.kind === "chat" && isBusy(tile.chat));
  const who = tile?.kind === "run" ? (tile.run.model ?? tile.run.agent) : tile?.kind === "terminal" || tile?.kind === "chat" ? tileTitle(tile) : null;
  let left = LINES;
  return (
    <section
      aria-label={who ?? place}
      className="flex min-w-[340px] flex-1 flex-col overflow-hidden rounded-[12px] border border-line bg-surface-1"
    >
      <header className="flex shrink-0 items-center gap-2 border-b border-line px-3 py-2">
        <LiveDot tone={state?.tone ?? "idle"} />
        <span className="min-w-0 flex-1">
          <span className="block truncate text-[13px] font-medium text-text-1" title={who ?? place}>
            {who ?? place}
          </span>
          <span className="block truncate text-[11px] text-text-3">
            {state?.verb && `${state.verb}. `}
            {files && (files.length === 1 ? "1 file " : `${files.length} files `)}
            {files && files.length > 0 && (
              <>
                <span className="text-success">+{count.added}</span> <span className="text-danger">-{count.removed}</span>
              </>
            )}
          </span>
        </span>
        <Button
          size="sm"
          disabled={busy || working || !files?.length || landingUnderWay(lanes.landings[place])}
          onClick={onPick}
        >
          Land this one
        </Button>
      </header>
      <div className="min-h-0 flex-1 overflow-auto">
        {error ? (
          <div role="alert" className="p-3 text-[12px] text-danger">
            {error}
          </div>
        ) : !files ? (
          <div className="p-3">
            <PixelGlyph tone="analyzing" size={12} />
          </div>
        ) : files.length === 0 ? (
          <div className="p-3 text-[12px] text-text-3">{working ? "Nothing changed yet." : "It changed nothing."}</div>
        ) : (
          files.map((f) => (
            <div key={f.path} className="pb-3">
              <div className="sticky top-0 truncate border-b border-line bg-surface-2 px-3 py-1 font-mono text-[11px] text-text-1">
                {f.path}
              </div>
              {f.binary && <div className="px-3 py-1 text-[12px] text-text-3">Not a text file.</div>}
              {f.hunks.map((h, i) => {
                const lines = h.lines.slice(0, Math.max(0, left));
                left -= h.lines.length;
                return (
                  <div key={i} className="min-w-fit border-b border-line font-mono text-[11px] leading-[18px]">
                    {lines.map((l, n) => (
                      <div
                        key={n}
                        className={cn(
                          "whitespace-pre px-3",
                          l.kind === "add" && "bg-success/10",
                          l.kind === "del" && "bg-danger/10",
                          l.kind === "note" ? "text-text-3" : "text-text-1",
                        )}
                      >
                        {l.kind === "add" ? "+ " : l.kind === "del" ? "- " : "  "}
                        {l.text}
                      </div>
                    ))}
                  </div>
                );
              })}
            </div>
          ))
        )}
        {left < 0 && <div className="px-3 pb-3 text-[12px] text-text-3">There is more. Review shows all of it.</div>}
      </div>
    </section>
  );
}
