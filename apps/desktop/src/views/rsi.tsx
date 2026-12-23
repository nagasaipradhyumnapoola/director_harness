import { Play, Power } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import type { Client, Project, RsiCandidate, RsiState } from "@/lib/api";
import { ago } from "@/lib/format";
import { candidateTone, verdictLine } from "@/lib/rsi";

/** RSI (spec §47–50): what it works towards, how far it got, what it tried
 *  and learned. It never changes the project: a kept candidate reaches it
 *  only when promoted here, after Director measures it again. */
export function RsiView({ client, project }: { client: Client; project: Project }) {
  const [r, setR] = useState<RsiState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const load = useCallback(
    () =>
      client
        .rsi(project.id)
        .then((v) => {
          setR(v);
          setError(null);
        })
        .catch((e: Error) => setError(e.message)),
    [client, project.id],
  );
  useEffect(() => {
    void load();
    const i = setInterval(() => void load(), 3000);
    return () => clearInterval(i);
  }, [load]);

  const act = (p: Promise<unknown>, said?: (v: unknown) => string) => {
    setBusy(true);
    setNote(null);
    p.then((v) => {
      if (said) setNote(said(v));
      return load();
    })
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };

  const c = r?.config;
  if (r && !c) {
    return (
      <div className="p-6 text-text-3">
        RSI is not set up for this project. Give it an objective and how to measure it:
        <pre className="mt-3 font-mono text-[12px] text-text-2">
          {'director rsi set --objective "…" --model <preset/model>\n'}
          {'director rsi metric add speed --command "…" --number --primary\n'}
          {"director rsi enable"}
        </pre>
      </div>
    );
  }
  const strategies = r?.candidates.filter((k) => k.kind === "strategy") ?? [];
  const tried = r?.candidates.filter((k) => k.kind !== "strategy") ?? [];

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex items-center gap-3 border-b border-line px-5 py-3">
        <PixelGlyph tone={r?.running ? "creating" : r?.valid ? "warning" : "idle"} size={14} />
        <div className="min-w-0 flex-1">
          <div className="text-[14px] font-semibold text-text-1">RSI</div>
          <div className="truncate text-[12px] text-text-3">
            {!c
              ? "Reading…"
              : `${c.objective} · ${c.enabled ? "on" : "off"}${r?.valid ? ` (not ready: ${r.valid})` : ""} · ${
                  r?.mode === "orchestrated" ? "recommends to the Orchestrator" : "kept candidates wait for you"
                }${r?.running ? " · a cycle is running" : ""}`}
          </div>
        </div>
        {c && (
          <>
            <Button
              variant="ghost"
              disabled={busy || !c.enabled || !c.model || r?.running}
              title={c.model ? undefined : "RSI needs a model: director rsi set --model"}
              onClick={() => act(client.rsiRun(project.id), () => "A cycle started; it shows in the runs.")}
            >
              <Play /> Run a cycle
            </Button>
            <Button
              variant={c.enabled ? "ghost" : "default"}
              disabled={busy}
              onClick={() => act(client.rsiControl(project.id, c.enabled ? "disable" : "enable"))}
            >
              <Power /> {c.enabled ? "Turn off" : "Turn on"}
            </Button>
          </>
        )}
      </header>
      {c && (
        <div className="flex flex-wrap gap-x-5 gap-y-1 border-b border-line px-5 py-2 text-[12px] text-text-2">
          {c.metrics.map((m) => {
            const b = r?.baseline?.measurements.find((x) => x.metric === m.name);
            const v = b?.values.length ? b.values.reduce((a, x) => a + x, 0) / b.values.length : null;
            return (
              <span key={m.name}>
                <span className="text-text-3">{m.primary ? "primary " : m.mandatory ? "must hold " : ""}</span>
                {m.name} <span className="font-mono">{v === null ? "–" : String(Math.round(v * 1000) / 1000)}</span>
              </span>
            );
          })}
          {r?.baseline && (
            <span className="text-text-3">
              baseline {ago(r.baseline.at)}
              {r.fresh ? "" : " (taken under other metrics)"}
            </span>
          )}
          <span className="text-text-3">
            {c.held_out.length} held-out task{c.held_out.length === 1 ? "" : "s"} · up to {c.budget.max_iterations}{" "}
            experiments a cycle
          </span>
        </div>
      )}
      {(error || note) && (
        <div className={`border-b border-line px-5 py-2 text-[12px] ${error ? "text-danger" : "text-text-2"}`}>
          {error ?? note}
        </div>
      )}
      <div className="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_320px]">
        <div className="min-h-0 overflow-y-auto p-3">
          {r && tried.length === 0 && <div className="p-3 text-text-3">No candidates yet.</div>}
          {tried.map((k) => (
            <CandidateRow
              key={k.id}
              k={k}
              busy={busy}
              onPromote={(accept) =>
                act(client.rsiPromote(project.id, k.id, accept), (v) => `Applied: ${(v as { applied: string }).applied}`)
              }
            />
          ))}
        </div>
        <aside className="flex min-h-0 flex-col border-l border-line">
          <div className="px-4 pb-1 pt-3 text-[11px] font-medium uppercase tracking-wide text-text-3">Strategy</div>
          <div className="px-4 text-[12px] text-text-2">
            {r?.strategy.trial ? (
              <div>
                On trial for {r.strategy.trial.cycles} cycle{r.strategy.trial.cycles === 1 ? "" : "s"}:{" "}
                {r.strategy.trial.strategy.text}
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy}
                  onClick={() => act(client.rsiStrategy(project.id, "stop"))}
                >
                  End trial
                </Button>
              </div>
            ) : r?.strategy.current ? (
              <div>Kept: {r.strategy.current.text}</div>
            ) : (
              <div className="text-text-3">Its own judgement.</div>
            )}
            {strategies
              .filter((k) => k.status === "proposed")
              .map((k) => (
                <div key={k.id} className="flex items-start gap-2 py-1">
                  <span className="min-w-0 flex-1">{k.hypothesis.split("\n")[0]}</span>
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={busy || !!r?.strategy.trial}
                    onClick={() => act(client.rsiStrategy(project.id, "trial", k.id))}
                  >
                    Try
                  </Button>
                </div>
              ))}
          </div>
          <div className="px-4 pb-1 pt-3 text-[11px] font-medium uppercase tracking-wide text-text-3">Lessons</div>
          <div className="min-h-0 flex-1 overflow-y-auto px-4 pb-3">
            {r?.lessons.map((l, i) => (
              <div key={`${l.at}-${i}`} className="py-1 text-[12px]">
                <span className={l.positive ? "text-text-3" : "text-warning"}>{l.positive ? "+ " : "− "}</span>
                <span className="text-text-2">{l.statement}</span>
              </div>
            ))}
          </div>
        </aside>
      </div>
    </div>
  );
}

function CandidateRow({
  k,
  busy,
  onPromote,
}: {
  k: RsiCandidate;
  busy: boolean;
  onPromote: (acceptEscalated: boolean) => void;
}) {
  const kept = k.status === "preserved" || k.status === "recommended";
  const tone = candidateTone(k.status);
  return (
    <div className="flex items-start gap-3 rounded-md px-3 py-2 hover:bg-surface-2">
      <span className={`mt-1 size-2 shrink-0 rounded-full ${tone}`} aria-hidden />
      <div className="min-w-0 flex-1">
        <div className="truncate text-[13px] text-text-1">{k.hypothesis.split("\n")[0]}</div>
        <div className="truncate text-[12px] text-text-3">
          {k.kind} · generation {k.generation} · {k.status}
          {k.verdict ? ` · ${verdictLine(k.verdict)}` : ""}
          {k.changed.length > 0 ? ` · ${k.changed.length} file${k.changed.length === 1 ? "" : "s"}` : ""}
        </div>
      </div>
      {(kept || k.status === "escalated") && (
        <Button variant="ghost" size="sm" disabled={busy} onClick={() => onPromote(k.verdict?.verdict === "escalate")}>
          {k.verdict?.verdict === "escalate" ? "Accept and apply" : "Apply"}
        </Button>
      )}
    </div>
  );
}
