import { Check } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { CandidateLook, Client } from "@/lib/api";
import { parseDiff } from "@/lib/review";
import { candidateWord, isKept, measured, verdictLine } from "@/lib/rsi";
import { Changes } from "@/views/changes";

/** One of RSI's candidates: the idea, what it measured and all it would
 *  change, before the user applies it. */
export function CandidateDialog({
  client,
  project,
  id,
  onClose,
  onApplied,
}: {
  client: Client;
  project: string;
  id: string;
  onClose: () => void;
  onApplied: (what: string) => Promise<void> | void;
}) {
  const [look, setLook] = useState<CandidateLook | null>(null);
  const [fault, setFault] = useState<string | null>(null);
  const act = useRequest();
  useEffect(() => {
    let gone = false;
    client.rsiCandidate(project, id).then(
      (v) => !gone && setLook(v),
      (e: Error) => !gone && setFault(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, project, id]);

  const files = useMemo(() => parseDiff(look?.diff ?? ""), [look?.diff]);
  const k = look?.candidate;
  const [title = id, ...rest] = (k?.hypothesis ?? "").trim().split("\n");
  const idea = rest.join("\n").trim();
  const escalated = k?.verdict?.verdict === "escalate";
  const bad = act.error ?? fault;
  return (
    <Dialog open onOpenChange={(o) => !o && !act.busy && onClose()}>
      <DialogContent className="w-[min(960px,94vw)] gap-3">
        <div className="pr-8">
          <DialogTitle>{title || id}</DialogTitle>
          <DialogDescription>
            {k && candidateWord(k.status)}
            {k?.verdict && ` · ${verdictLine(k.verdict)}`}
          </DialogDescription>
        </div>
        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-1">
          {!look && !bad && <PixelGlyph tone="thinking" size={14} />}
          {idea && <p className="whitespace-pre-wrap text-[12px] leading-relaxed text-text-2">{idea}</p>}
          {!!k?.measurements.length && (
            <table className="text-[12px]">
              <thead className="text-left text-[11px] text-text-3">
                <tr>
                  <th className="pr-6 font-normal" />
                  <th className="pr-6 font-normal">Before</th>
                  <th className="font-normal">With it</th>
                </tr>
              </thead>
              <tbody>
                {k.measurements.map((m) => (
                  <tr key={m.metric}>
                    <td className="pr-6 text-text-2">{m.metric}</td>
                    <td className="pr-6 font-mono text-text-3">
                      {measured(look?.before.find((b) => b.metric === m.metric))}
                    </td>
                    <td className="font-mono text-text-1">{measured(m)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          )}
          <Changes files={files} cut={look?.cut} />
        </div>
        {bad && (
          <div role="alert" className="whitespace-pre-wrap text-[12px] text-danger">
            {bad}
          </div>
        )}
        {k && k.kind !== "strategy" && isKept(k.status) && (
          <div className="flex items-center justify-end gap-2">
            {act.busy && <PixelGlyph tone="shipping" size={12} />}
            <Button
              variant="default"
              disabled={act.busy}
              onClick={() =>
                void act.run(async () => {
                  const v = await client.rsiPromote(project, id, escalated);
                  await onApplied(v.applied);
                  onClose();
                })
              }
            >
              <Check /> {escalated ? "Accept and apply" : "Apply"}
            </Button>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
