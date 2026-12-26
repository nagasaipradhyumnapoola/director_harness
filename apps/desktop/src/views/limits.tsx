import type { AccountLimits } from "@/lib/api";
import { ago } from "@/lib/format";
import { agentName, fillOf, isOver, untilThen, windowName } from "@/lib/usage";
import { cn } from "@/lib/utils";

const FILL = { info: "bg-info", warning: "bg-warning", danger: "bg-danger" } as const;

/** What is left of the limits of one account. */
export function LimitCard({ l, children }: { l: AccountLimits; children?: React.ReactNode }) {
  return (
    <div className="flex flex-col gap-3 rounded-[12px] border border-line bg-surface-1 p-4">
      <div className="flex items-baseline gap-2">
        <span className="text-[13px] font-medium text-text-1">{agentName(l.agent)}</span>
        <span className="min-w-0 flex-1 truncate text-[12px] text-text-3">
          {[l.account, l.plan].filter(Boolean).join(", ")}
        </span>
        {l.at && <span className="text-[11px] text-text-3">{ago(l.at)}</span>}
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
      {children}
    </div>
  );
}
