import { Check, RotateCcw, X } from "lucide-react";
import { useCallback, useMemo, useState } from "react";
import { useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Textarea } from "@/components/ui/input";
import type { Client, Launcher, WorkLook } from "@/lib/api";
import { ago, workLook } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { workerName } from "@/lib/how";
import { countLines, parseDiff } from "@/lib/review";
import { runLines } from "@/lib/run";
import { canDo } from "@/lib/team";
import { cn } from "@/lib/utils";
import { Changes } from "@/views/changes";

/** One piece of the Orchestrator's work: what its worker does and changed,
 *  live, and what the user decides about it. */
export function WorkDialog({
  client,
  project,
  id,
  agents,
  onClose,
  onDone,
}: {
  client: Client;
  project: string;
  id: string;
  agents: Launcher[];
  onClose: () => void;
  /** Something was decided; `goOn` when there is work to do again. */
  onDone: (goOn: boolean) => Promise<void> | void;
}) {
  const [look, setLook] = useState<WorkLook | null>(null);
  const [fault, setFault] = useState<string | null>(null);
  const [words, setWords] = useState("");
  const act = useRequest();
  const load = useCallback(async () => {
    try {
      const v = await client.workLook(project, id);
      setLook((old) => same(old, v));
      setFault(null);
    } catch (e) {
      setFault((e as Error).message);
    }
  }, [client, project, id]);
  usePoll(load, 2000);

  const files = useMemo(() => parseDiff(look?.diff ?? ""), [look?.diff]);
  const steps = useMemo(() => runLines(look?.steps ?? []).slice(-12), [look?.steps]);
  const item = look?.item;
  const state = item && workLook(item.status);
  const can = item ? canDo(item.status) : null;
  const running = item?.status === "running";
  const bad = act.error ?? fault;
  const decide = (f: () => Promise<unknown>, goOn: boolean) =>
    void act.run(async () => {
      await f();
      await onDone(goOn);
      onClose();
    });

  return (
    <Dialog open onOpenChange={(o) => !o && !act.busy && onClose()}>
      <DialogContent className="w-[min(960px,94vw)] gap-3" onInteractOutside={(e) => words.trim() && e.preventDefault()}>
        <div className="pr-8">
          <DialogTitle>{item?.title ?? id}</DialogTitle>
          <DialogDescription asChild>
            <div className="mt-1 flex items-center gap-2 text-[12px]">
              {state && (running ? <PixelGlyph tone={state.tone} size={10} /> : <LiveDot tone={state.tone} />)}
              <span>{state?.label}</span>
              {files.length > 0 && (
                <span className="font-mono text-[11px]">
                  <span className="text-success">+{countLines(files).added}</span>{" "}
                  <span className="text-danger">-{countLines(files).removed}</span>
                </span>
              )}
            </div>
          </DialogDescription>
        </div>
        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-1">
          {!look && !bad && <PixelGlyph tone="thinking" size={14} />}
          {item && <p className="whitespace-pre-wrap text-[12px] leading-relaxed text-text-2">{item.objective}</p>}
          {item?.note && item.status !== "integrated" && (
            <p className={cn("whitespace-pre-wrap text-[12px]", state?.tone === "danger" ? "text-danger" : "text-warning")}>
              {item.note}
            </p>
          )}
          {item && item.checks.length > 0 && (
            <div className="text-[12px] text-text-3">
              Checks <span className="font-mono text-[11px] text-text-2">{item.checks.join(" ; ")}</span>
            </div>
          )}
          {look?.workers.map((w) => (
            <div key={w.id} className="flex items-center gap-2 text-[11px] text-text-3">
              <span className="font-mono">{w.id}</span>
              {w.who && <span>{workerName(w.who, agents)}</span>}
              <span>{w.status.replaceAll("_", " ")}</span>
              <span>{ago(w.ended_at ?? w.started_at)}</span>
            </div>
          ))}
          {steps.length > 0 && (
            <section aria-label="What the worker did last" className="space-y-1 rounded-[12px] border border-line p-3">
              {steps.map((l) => (
                <div
                  key={l.key}
                  className={cn(
                    "line-clamp-2 break-words text-[12px]",
                    l.kind === "did" && "font-mono text-[11px]",
                    l.kind === "bad" ? "text-danger" : l.kind === "said" ? "text-text-1" : "text-text-3",
                  )}
                >
                  {l.text}
                </div>
              ))}
            </section>
          )}
          {item?.worker && !files.length && <p className="text-[12px] text-text-3">No files changed yet.</p>}
          <Changes files={files} cut={look?.cut} />
        </div>
        {bad && (
          <div role="alert" className="whitespace-pre-wrap text-[12px] text-danger">
            {bad}
          </div>
        )}
        {can?.back && (
          <Textarea
            rows={2}
            value={words}
            onChange={(e) => setWords(e.target.value)}
            aria-label="What should be different"
            placeholder="What should be different"
          />
        )}
        {can && (can.back || can.approve || can.cancel) && (
          <div className="flex items-center justify-end gap-2">
            {act.busy && <PixelGlyph tone="shipping" size={12} />}
            {can.cancel && (
              <Button
                variant="ghost"
                disabled={act.busy}
                onClick={() => decide(() => client.workItem(project, id, "cancel"), false)}
              >
                <X /> Drop this work
              </Button>
            )}
            {can.back && (
              <Button
                variant="ghost"
                // Work that went wrong can be tried again as it was asked for.
                disabled={act.busy || (!words.trim() && (running || can.approve))}
                onClick={() => decide(() => client.workRetry(project, id, words.trim()), true)}
              >
                <RotateCcw /> Do it again
              </Button>
            )}
            {can.approve && (
              <Button variant="default" disabled={act.busy} onClick={() => decide(() => client.workItem(project, id, "approve"), true)}>
                <Check /> Approve
              </Button>
            )}
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
