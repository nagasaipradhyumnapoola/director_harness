import { AlarmClock, GitPullRequest, Monitor, Search, Server } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuTrigger } from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import type { AgentNow, Client } from "@/lib/api";
import { ago } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { COLUMNS, NARROW, PULLS, type Narrow, type Pulls, idOf, isOff, keepOff, narrowed, pullOf, putOff, stateVerb, tomorrow } from "@/lib/running";
import { cn } from "@/lib/utils";

const pickLook =
  "h-8 max-w-44 rounded-full border border-line bg-surface-2 px-3 text-[12px] text-text-2 outline-none focus-visible:ring-2 focus-visible:ring-info/60";

const KEPT = "octopus.running.only";
/** As the user left it, but for the words they looked for. */
function wasNarrowed(): Narrow {
  try {
    const v = JSON.parse(localStorage.getItem(KEPT) ?? "{}") as Record<string, unknown>;
    const kept = Object.keys(NARROW).filter((k) => typeof v[k] === "string");
    return { ...NARROW, ...Object.fromEntries(kept.map((k) => [k, v[k]])) };
  } catch {
    return NARROW;
  }
}

function PullMark({ a, pulls }: { a: AgentNow; pulls: Pulls }) {
  const p = pullOf(a, pulls);
  const look = PULLS.find((x) => x.state === p?.state);
  return p && look ? (
    <span title={p.title} className={cn("flex shrink-0 items-center gap-1", look.tone)}>
      <GitPullRequest className="size-3" />#{p.number} {look.label.toLowerCase()}
    </span>
  ) : null;
}

const HOUR = 3_600_000;
/** Leaves an agent out until later. */
function PutOff({ onPick }: { onPick: (until: number) => void }) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <IconButton
          label="Put it off"
          className="absolute bottom-1.5 right-1.5 bg-surface-3 opacity-0 focus-visible:opacity-100 group-hover:opacity-100 data-[state=open]:opacity-100"
        >
          <AlarmClock />
        </IconButton>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuLabel>It comes back sooner when something is new.</DropdownMenuLabel>
        <DropdownMenuItem onSelect={() => onPick(Date.now() + HOUR)}>For an hour</DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onPick(Date.now() + 3 * HOUR)}>For three hours</DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onPick(tomorrow())}>Until tomorrow at nine</DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onPick(Date.now() + 7 * 24 * HOUR)}>For a week</DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Every agent in every project, here and on the user's machines, by who
 *  needs the user (ADR-060). */
export function RunningView({ client, onOpen }: { client: Client; onOpen: (a: AgentNow) => void }) {
  const [all, setAll] = useState<AgentNow[] | null>(null);
  const [lost, setLost] = useState<string | null>(null);
  const [by, setBy] = useState<Narrow>(wasNarrowed);
  useEffect(() => localStorage.setItem(KEPT, JSON.stringify({ ...by, text: "" })), [by]);
  const [pulls, setPulls] = useState<Pulls>({});
  const [idle, setIdle] = useState(false);
  const [off, setOff] = useState(() => putOff());
  const [showOff, setShowOff] = useState(false);
  const change = (next: typeof off) => {
    setOff(next);
    keepOff(next);
  };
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
  const projects = [...new Set((all ?? []).map((a) => a.project))].sort().join(" ");
  const ask = useCallback(async () => {
    // One without a service that has them has none.
    const of = async (p: string) => [p, await client.pullsByPlace(p).catch(() => ({}))] as const;
    if (projects) setPulls(Object.fromEntries(await Promise.all(projects.split(" ").map(of))));
  }, [client, projects]);
  usePoll(ask, 60_000);

  const fits = narrowed(all ?? [], by, pulls);
  const later = fits.filter((a) => isOff(a, off));
  const rows = showOff && later.length ? later : fits.filter((a) => !isOff(a, off));
  const quiet = rows.filter((a) => a.state === "idle").length;
  const narrows = Object.values(by).some(Boolean);
  const choices = (of: (a: AgentNow) => [string, string]) =>
    [...new Map((all ?? []).map(of)).entries()].sort((a, b) => a[1].localeCompare(b[1]));
  const pick = (key: Exclude<keyof Narrow, "text">, every: string, options: [string, string][]) =>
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
        {pick(
          "pull",
          "Any pull request",
          PULLS.filter((p) => (all ?? []).some((a) => (pullOf(a, pulls)?.state ?? "none") === p.state)).map((p) => [
            p.state,
            p.state === "none" ? "No pull request" : `${p.label} pull request`,
          ]),
        )}
        {narrows && (
          <Button size="sm" variant="ghost" onClick={() => setBy(NARROW)}>
            Clear
          </Button>
        )}
        <span className="flex-1" />
        {later.length > 0 && (
          <Button size="sm" variant="ghost" aria-pressed={showOff} onClick={() => setShowOff(!showOff)}>
            {showOff ? "Show the others" : `${later.length} put off`}
          </Button>
        )}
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
                    <div key={idOf(a)} className="group relative shrink-0">
                    <button
                      type="button"
                      onClick={() => onOpen(a)}
                      className={cn(
                        "w-full rounded-[12px] border bg-surface-2 px-3 py-2.5 text-left outline-none hover:bg-surface-3 focus-visible:ring-2 focus-visible:ring-info/60",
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
                        <PullMark a={a} pulls={pulls} />
                        <span className="ml-auto flex shrink-0 items-center gap-1">
                          {a.host ? <Server className="size-3" /> : <Monitor className="size-3" />}
                          {a.host ?? "Here"}
                        </span>
                      </span>
                    </button>
                    {isOff(a, off) ? (
                      <Button
                        size="sm"
                        className="absolute bottom-1.5 right-1.5"
                        onClick={() => change(Object.fromEntries(Object.entries(off).filter(([k]) => k !== idOf(a))))}
                      >
                        Bring it back
                      </Button>
                    ) : (
                      a.state !== "working" && <PutOff onPick={(until) => change({ ...off, [idOf(a)]: { until, at: a.at } })} />
                    )}
                    </div>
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
