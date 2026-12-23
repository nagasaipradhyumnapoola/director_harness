import { X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Shell } from "@/components/form";
import type { Client, Load, TerminalInfo } from "@/lib/api";
import { cpu, memory } from "@/lib/terminal";
import { cn } from "@/lib/utils";

/** How often it looks again. */
const LOOK_MS = 3000;

/** Every terminal of every project, with what its programs use. */
export function ResourcesDialog({ client, onClose }: { client: Client; onClose: () => void }) {
  const [all, setAll] = useState<TerminalInfo[] | null>(null);
  const [load, setLoad] = useState<Load | null>(null);
  const [error, setError] = useState<string | null>(null);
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
      text="What the programs in each terminal use, with all they started. Processor use is of the whole computer."
      error={error}
      action="Look again"
      leave="Close"
      onAction={() => void look()}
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
              const near = u && t.memory_limit && u.memory > t.memory_limit * 0.8;
              return (
                <tr key={t.id} className="border-t border-line">
                  <td className="py-1.5 pr-2 text-text-1">
                    {t.title}
                    {u && u.processes > 1 && <span className="text-text-3"> · {u.processes} programs</span>}
                  </td>
                  <td className={cn("py-1.5 text-right font-mono", near ? "text-warning" : "text-text-2")}>
                    {u ? memory(u.memory) : t.here ? "…" : "elsewhere"}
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
                          .catch((e: Error) => setError(e.message))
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
      {c && c.memory_total > 0 && (
        <div className="text-[11px] text-text-3">
          This computer: {memory(c.memory_used)} of {memory(c.memory_total)} memory in use.
        </div>
      )}
    </Shell>
  );
}

