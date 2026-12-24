import { useCallback, useState } from "react";
import type { AccountLimits, Client, ModelPrice, UsageReport } from "@/lib/api";
import { ago } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { locale } from "@/lib/language";
import { agentName, byDay, byModel, fillOf, isOver, type ModelSum, short, untilThen, windowName } from "@/lib/usage";
import { cn } from "@/lib/utils";
import { PriceDialog } from "@/views/cloud-dialogs";

const SPANS = [
  [7, "7 days"],
  [30, "30 days"],
  [90, "90 days"],
] as const;
const FILL = { info: "bg-info", warning: "bg-warning", danger: "bg-danger" } as const;
const dayName = (day: string) =>
  new Date(`${day}T00:00:00Z`).toLocaleDateString(locale(), { day: "numeric", month: "short", timeZone: "UTC" });

/** What the agent CLIs on this computer used, and how much of their
 *  accounts' limits is left (ADR-068). */
export function UsageView({ client }: { client: Client }) {
  const [days, setDays] = useState(30);
  const [r, setR] = useState<UsageReport | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [priced, setPriced] = useState<ModelSum | null>(null);
  const load = useCallback(async () => {
    try {
      const v = await client.usage(days);
      setR((old) => (old ? same(old, v) : v));
      setError(null);
    } catch (e) {
      setError((e as Error).message);
    }
  }, [client, days]);
  usePoll(load, 30_000);
  const sums = byModel(r?.used ?? []);
  const known = sums.filter((s) => s.cost_usd !== null);
  const total = known.reduce((n, s) => n + (s.cost_usd ?? 0), 0);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex min-h-12 shrink-0 items-center gap-3 border-b border-line px-5 py-2">
        <div className="flex-1">
          <h1 className="text-[14px] font-semibold text-text-1">Usage</h1>
          <p className="text-[12px] text-text-3">Counted from what the agent CLIs keep on this computer.</p>
        </div>
        <select
          aria-label="How far back"
          value={days}
          onChange={(e) => setDays(Number(e.target.value))}
          className="h-8 rounded-full border border-line bg-surface-2 px-3 text-[12px] text-text-2 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
        >
          {SPANS.map(([n, label]) => (
            <option key={n} value={n}>
              {label}
            </option>
          ))}
        </select>
      </header>
      {error && (
        <div role="alert" className="border-b border-line px-5 py-2 text-[12px] text-danger">
          {error}
        </div>
      )}
      {!r && !error && <div className="p-5 text-text-3">Counting…</div>}
      {r && (
        <div className="flex min-h-0 flex-1 flex-col gap-6 overflow-y-auto p-5">
          <section aria-label="Limits" className="flex flex-col gap-2">
            <h2 className="text-[12px] font-medium text-text-2">Limits</h2>
            {r.limits.length ? (
              <div className="grid grid-cols-[repeat(auto-fill,minmax(280px,1fr))] gap-3">
                {r.limits.map((l) => (
                  <LimitCard key={`${l.agent}@${l.account ?? ""}`} l={l} />
                ))}
              </div>
            ) : (
              <p className="text-[12px] text-text-3">
                Nothing is known yet. Codex notes its limits as it works; Claude Code tells them to agents started here, on
                plans that have them.
              </p>
            )}
          </section>
          {sums.length ? (
            <>
              <DayBars days={byDay(r.used, r.since, r.now)} />
              <section aria-label="By model" className="flex flex-col gap-2">
                <h2 className="text-[12px] font-medium text-text-2">By model</h2>
                <table className="w-full text-left text-[12px] tabular-nums">
                  <thead className="text-text-3">
                    <tr className="border-b border-line [&>th]:py-1.5 [&>th]:font-normal">
                      <th>Model</th>
                      <th className="text-right">New input</th>
                      <th className="text-right">From cache</th>
                      <th className="text-right">Output</th>
                      <th className="text-right">Estimate</th>
                    </tr>
                  </thead>
                  <tbody>
                    {sums.map((s) => (
                      <tr key={JSON.stringify([s.agent, s.account, s.model])} className="border-b border-line [&>td]:py-2">
                        <td>
                          <span className="font-mono text-text-1">{s.model}</span>
                          <span className="ml-2 text-text-3">
                            {agentName(s.agent)}
                            {s.account && `, ${s.account}`}
                          </span>
                        </td>
                        <td className="text-right">{short(s.tokens.input + s.tokens.kept)}</td>
                        <td className="text-right">{short(s.tokens.cached)}</td>
                        <td className="text-right">{short(s.tokens.output)}</td>
                        <td className="text-right">
                          {s.price_of && (
                            <button
                              type="button"
                              aria-label={`${s.price ? "Change" : "Set"} the price of ${s.model}`}
                              onClick={() => setPriced(s)}
                              className="rounded-[6px] px-1.5 py-0.5 text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
                            >
                              {s.cost_usd === null ? "Set price" : `$${s.cost_usd.toFixed(2)}`}
                            </button>
                          )}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                <p className="text-[12px] text-text-3">
                  {known.length > 0 && (
                    <>
                      <span className="text-text-1">${total.toFixed(2)}</span> at the prices you gave
                      {known.length < sums.length && ", without the models that have none"}.{" "}
                    </>
                  )}
                  On a subscription you pay for the plan, not for this.
                </p>
              </section>
            </>
          ) : (
            <p className="text-[12px] text-text-3">No agent CLI was used in this time.</p>
          )}
        </div>
      )}
      {priced?.price_of && (
        <PriceDialog
          model={priced.price_of}
          price={priced.price ?? undefined}
          onClose={() => setPriced(null)}
          onConfirm={(p: ModelPrice | null) => {
            const model = priced.price_of!;
            setPriced(null);
            void client
              .setPrice(model, p)
              .then(load)
              .catch((e: Error) => setError(e.message));
          }}
        />
      )}
    </div>
  );
}

function LimitCard({ l }: { l: AccountLimits }) {
  return (
    <div className="flex flex-col gap-3 rounded-[12px] border border-line bg-surface-1 p-4">
      <div className="flex items-baseline gap-2">
        <span className="text-[13px] font-medium text-text-1">{agentName(l.agent)}</span>
        <span className="min-w-0 flex-1 truncate text-[12px] text-text-3">
          {[l.account, l.plan].filter(Boolean).join(", ")}
        </span>
        <span className="text-[11px] text-text-3">{ago(l.at)}</span>
      </div>
      {l.windows.map((w) => {
        const over = isOver(w);
        const percent = over ? 0 : Math.min(100, Math.max(0, w.used_percent));
        const fill = fillOf(percent);
        return (
          <div key={w.minutes} className="flex flex-col gap-1.5">
            <div className="flex items-baseline gap-2 text-[12px]">
              <span className="text-text-2">{windowName(w.minutes)}</span>
              <span className="flex-1 text-text-3">{fill.word}</span>
              <span className="tabular-nums text-text-1">{over ? "New since" : `${Math.round(percent)}%`}</span>
            </div>
            <div
              role="meter"
              aria-label={`${agentName(l.agent)}, ${windowName(w.minutes)}`}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={Math.round(percent)}
              className="h-1.5 overflow-hidden rounded-full bg-surface-3"
            >
              <div className={cn("h-full rounded-full", FILL[fill.tone])} style={{ width: `${percent}%` }} />
            </div>
            {!over && w.resets_at !== undefined && (
              <span className="text-[11px] text-text-3">Starts anew in {untilThen(w.resets_at)}</span>
            )}
          </div>
        );
      })}
      {l.credits && <span className="text-[12px] text-text-2">Credits left: {l.credits}</span>}
    </div>
  );
}

/** One series, so its heading names it. What a bar is, is said above them. */
function DayBars({ days }: { days: { day: string; tokens: number }[] }) {
  const [on, setOn] = useState<number | null>(null);
  const most = Math.max(1, ...days.map((d) => d.tokens));
  const shown = on === null ? null : days[on];
  const total = days.reduce((n, d) => n + d.tokens, 0);
  return (
    <section aria-label="Tokens a day" className="flex flex-col gap-2">
      <h2 className="flex items-baseline gap-2 text-[12px] font-medium text-text-2">
        New tokens a day
        <span aria-live="polite" className="font-normal tabular-nums text-text-3">
          {shown ? `${dayName(shown.day)}: ${short(shown.tokens)}` : `${short(total)} in all`}
        </span>
      </h2>
      <div className="flex gap-3">
        <div className="flex h-32 w-10 shrink-0 flex-col justify-between text-right text-[11px] tabular-nums text-text-3">
          <span>{short(most)}</span>
          <span>0</span>
        </div>
        <div className="min-w-0 flex-1">
          <div className="flex h-32 items-end border-b border-line-strong" onMouseLeave={() => setOn(null)}>
            {days.map((d, i) => (
              <div
                key={d.day}
                role="img"
                aria-label={`${dayName(d.day)}: ${short(d.tokens)}`}
                onMouseEnter={() => setOn(i)}
                className="flex h-full min-w-0 flex-1 items-end justify-center px-px"
              >
                <div
                  className={cn("w-full max-w-6 rounded-t-[4px] bg-info", on !== null && on !== i && "opacity-50")}
                  style={{ height: d.tokens ? `max(2px, ${(d.tokens / most) * 100}%)` : 0 }}
                />
              </div>
            ))}
          </div>
          <div className="mt-1 flex justify-between text-[11px] text-text-3">
            <span>{dayName(days[0]?.day ?? "")}</span>
            <span>{dayName(days.at(-1)?.day ?? "")}</span>
          </div>
        </div>
      </div>
    </section>
  );
}
