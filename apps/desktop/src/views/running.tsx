import { Monitor, Search, Server } from "lucide-react";
import { useCallback, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { AgentNow, Client } from "@/lib/api";
import { ago } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { COLUMNS, type Narrow, narrowed, stateVerb } from "@/lib/running";
import { cn } from "@/lib/utils";

const pickLook =
  "h-8 max-w-44 rounded-full border border-line bg-surface-2 px-3 text-[12px] text-text-2 outline-none focus-visible:ring-2 focus-visible:ring-info/60";

/** Every agent in every project, here and on the user's machines, by who
 *  needs the user (ADR-060). */
export function RunningView({ client, onOpen }: { client: Client; onOpen: (a: AgentNow) => void }) {
  const [all, setAll] = useState<AgentNow[] | null>(null);
  const [lost, setLost] = useState<string | null>(null);
  const [by, setBy] = useState<Narrow>({ text: "", project: "", host: "", name: "" });
  const [idle, setIdle] = useState(false);
  const load = useCallback(async () => {
    try {
      const v = await client.agentsNow();
      setAll((old) => (old ? same(old, v) : v));
      setLost(null);
    } catch (e) {
      setLost((e as Error).message);
    }
  }, [client]);
  usePoll(load, 3000);

  const rows = narrowed(all ?? [], by);
  const quiet = rows.filter((a) => a.state === "idle").length;
  const narrows = !!(by.text || by.project || by.host || by.name);
  const choices = (of: (a: AgentNow) => [string, string]) =>
    [...new Map((all ?? []).map(of)).entries()].sort((a, b) => a[1].localeCompare(b[1]));
  const pick = (key: "project" | "host" | "name", every: string, options: [string, string][]) =>
    // One of a kind leaves nothing to choose.
    (options.length > 1 || by[key]) && (
      <select aria-label={every} value={by[key]} onChange={(e) => setBy({ ...by, [key]: e.target.value })} className={pickLook}>
        <option value="">{every}</option>
        {options.map(([v, label]) => (
          <option key={v} value={v}>
            {label}
          </option>
        ))}
      </select>
    );
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex min-h-12 shrink-0 flex-wrap items-center gap-2 border-b border-line px-4 py-2">
        <h1 className="mr-1 text-[14px] font-semibold text-text-1">Running</h1>
        <label className="relative">
          <Search className="pointer-events-none absolute left-2.5 top-2 size-4 text-text-3" />
          <Input
            aria-label="Find an agent"
            placeholder="Find an agent"
            value={by.text}
            onChange={(e) => setBy({ ...by, text: e.target.value })}
            className="h-8 w-52 pl-8"
          />
        </label>
        {pick("project", "Every project", choices((a) => [a.project, a.project_name]))}
        {pick("host", "Everywhere", choices((a) => [a.host ?? "here", a.host ?? "This computer"]))}
        {pick("name", "Every agent", choices((a) => [a.name, a.name]))}
        {narrows && (
          <Button size="sm" variant="ghost" onClick={() => setBy({ text: "", project: "", host: "", name: "" })}>
            Clear
          </Button>
        )}
        <span className="flex-1" />
        {quiet > 0 && (
          <Button size="sm" variant="ghost" aria-pressed={idle} onClick={() => setIdle(!idle)}>
            {idle ? "Hide idle ones" : `${quiet} idle`}
          </Button>
        )}
      </header>
      {lost && (
        <div role="alert" className="border-b border-line px-4 py-2 text-[12px] text-danger">
          {lost}
        </div>
      )}
      {all && rows.length === 0 ? (
        <div className="grid min-h-0 flex-1 place-items-center text-text-3">
          {narrows ? "No agent is like that." : "No agent is at work. Start one in a project with New agent."}
        </div>
      ) : (
        <div className={cn("grid min-h-0 flex-1 gap-3 p-3", idle ? "grid-cols-4" : "grid-cols-3")}>
          {COLUMNS.filter((c) => idle || c.state !== "idle").map((c) => {
            const its = rows.filter((a) => a.state === c.state);
            return (
              <section key={c.state} aria-label={c.label} className="flex min-h-0 flex-col rounded-[12px] bg-surface-1">
                <h2 className="flex shrink-0 items-center gap-2 px-3 pb-1 pt-3 text-[12px] font-medium text-text-2">
                  {c.state === "working" && its.length ? <PixelGlyph tone={c.tone} size={11} /> : <LiveDot tone={c.tone} />}
                  {c.label}
                  <span className="text-text-3">{its.length}</span>
                </h2>
                <div className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-2">
                  {its.map((a) => (
                    <button
                      key={`${a.kind}:${a.id}`}
                      type="button"
                      onClick={() => onOpen(a)}
                      className={cn(
                        "shrink-0 rounded-[12px] border bg-surface-2 px-3 py-2.5 text-left outline-none hover:bg-surface-3 focus-visible:ring-2 focus-visible:ring-info/60",
                        c.state === "needs_you" ? "border-warning/40" : "border-line",
                      )}
                    >
                      <span className="flex items-baseline gap-2">
                        <span className="min-w-0 flex-1 truncate text-[13px] font-medium text-text-1">{a.name}</span>
                        <span className="shrink-0 text-[11px] text-text-3">{ago(a.at)}</span>
                      </span>
                      <span className="mt-0.5 line-clamp-2 text-[12px] text-text-2">{a.detail || stateVerb(a)}</span>
                      <span className="mt-1.5 flex items-center gap-1.5 text-[11px] text-text-3">
                        <span className="min-w-0 truncate">
                          {a.project_name}
                          {a.place && <span className="font-mono"> {a.place}</span>}
                        </span>
                        <span className="ml-auto flex shrink-0 items-center gap-1">
                          {a.host ? <Server className="size-3" /> : <Monitor className="size-3" />}
                          {a.host ?? "Here"}
                        </span>
                      </span>
                    </button>
                  ))}
                </div>
              </section>
            );
          })}
        </div>
      )}
    </div>
  );
}
