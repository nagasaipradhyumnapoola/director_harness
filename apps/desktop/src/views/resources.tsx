import { X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Shell } from "@/components/form";
import type { Client, Load, TerminalInfo } from "@/lib/api";
import { cpu, memory } from "@/lib/terminal";
import { cn } from "@/lib/utils";

/** How often it looks again. */
const LOOK_MS = 3000;
const SLEEP: (readonly [number | null, string])[] = [
  [null, "Never"],
  [15, "After 15 minutes"],
  [30, "After 30 minutes"],
  [60, "After an hour"],
  [240, "After 4 hours"],
];

/** Every terminal of every project, with what its programs use. */
export function ResourcesDialog({ client, onClose }: { client: Client; onClose: () => void }) {
  const [all, setAll] = useState<TerminalInfo[] | null>(null);
  const [load, setLoad] = useState<Load | null>(null);
  const [error, setError] = useState<string | null>(null);
  // What the user asked for and did not get, which the next look leaves.
  const [failed, setFailed] = useState<string | null>(null);
  const [after, setAfter] = useState<number | null | undefined>(undefined);
  useEffect(() => {
    void client.sleepAfter().then(
      (v) => setAfter(v.after_minutes),
      () => {},
    );
  }, [client]);
  const look = useCallback(
    () =>
      Promise.all([client.allTerminals(), client.terminalLoad()])
        .then(([a, l]) => {
          setAll(a);
          setLoad(l);
          setError(null);
        })
        .catch((e: Error) => setError(e.message)),
    [client],
  );
  useEffect(() => {
    void look();
    const t = setInterval(() => void look(), LOOK_MS);
    return () => clearInterval(t);
  }, [look]);
  const running = all?.filter((t) => t.running) ?? [];
  const c = load?.computer;
  return (
    <Shell
      title="Resources"
      text="What the programs in each terminal use, with all they started. Processor use is of the whole computer it runs on."
      error={failed ?? error}
      action="Look again"
      leave="Close"
      onAction={() => {
        setFailed(null);
        void look();
      }}
      onClose={onClose}
    >
      {!all ? (
        <div className="text-text-2">Looking…</div>
      ) : running.length === 0 ? (
        <div className="text-text-2">No terminal is running.</div>
      ) : (
        <table className="w-full text-[12px]">
          <thead className="text-left text-text-3">
            <tr>
              <th className="pb-1 font-normal">Terminal</th>
              <th className="pb-1 text-right font-normal">Memory</th>
              <th className="pb-1 text-right font-normal">Processor</th>
              <th className="pb-1 text-right font-normal">Limit</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {running.map((t) => {
              const u = load?.terminals[t.id];
              const at = load?.machines[t.host ?? t.inside ?? ""];
              const near = u && t.memory_limit && u.memory > t.memory_limit * 0.8;
              return (
                <tr key={t.id} className="border-t border-line">
                  <td className="py-1.5 pr-2 text-text-1">
                    {t.title}
                    {t.place && <span className="font-mono text-text-3"> {t.place}</span>}
                    {u && u.processes > 1 && <span className="text-text-3"> · {u.processes} programs</span>}
                  </td>
                  <td className={cn("py-1.5 text-right font-mono", near ? "text-warning" : "text-text-2")}>
                    {u ? memory(u.memory) : at ? <span title={"error" in at ? at.error : undefined}>not known</span> : "…"}
                  </td>
                  <td className="py-1.5 text-right font-mono text-text-2">{u ? cpu(u.cpu) : ""}</td>
                  <td className="py-1.5 text-right font-mono text-text-3">
                    {t.memory_limit ? memory(t.memory_limit) : "none"}
                  </td>
                  <td className="py-1.5 pl-2 text-right">
                    <button
                      aria-label={`End ${t.title}`}
                      title="End it"
                      onClick={() =>
                        void client
                          .closeTerminal(t.owner, t.id)
                          .then(look)
                          .catch((e: Error) => setFailed(e.message))
                      }
                      className="rounded-full p-1 text-text-3 hover:bg-surface-3 hover:text-danger"
                    >
                      <X className="size-3" />
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {after !== undefined && (
        <label className="flex items-center gap-3 text-[12px]">
          <span className="min-w-0 flex-1 text-text-2">
            Put agents to sleep that wait for you
            <span className="block text-[11px] text-text-3">
              That frees their memory. A key wakes one where it was. For agents that say when their turn ends and can go on
              with a conversation.
            </span>
          </span>
          <select
            aria-label="When agents are put to sleep"
            value={after ?? ""}
            onChange={(e) => {
              const m = e.target.value ? Number(e.target.value) : null;
              setAfter(m);
              void client.setSleepAfter(m).catch((x: Error) => {
                setAfter(after);
                setFailed(x.message);
              });
            }}
            className="h-8 rounded-full border border-line bg-surface-2 px-3 text-[12px] text-text-2 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
          >
            {(SLEEP.some(([m]) => m === after) ? SLEEP : [...SLEEP, [after, `After ${after} minutes`] as const]).map(([m, label]) => (
              <option key={m ?? ""} value={m ?? ""}>
                {label}
              </option>
            ))}
          </select>
        </label>
      )}
      {c && c.memory_total > 0 && (
        <div className="text-[11px] text-text-3">
          This computer: {memory(c.memory_used)} of {memory(c.memory_total)} memory in use.
          {Object.entries(load.machines).map(([name, m]) => (
            <div key={name}>
              {name}:{" "}
              {"error" in m
                ? m.error
                : m.memory_total > 0
                  ? `${memory(m.memory_used)} of ${memory(m.memory_total)} memory in use.`
                  : "does not say how much memory is in use."}
            </div>
          ))}
        </div>
      )}
    </Shell>
  );
}

