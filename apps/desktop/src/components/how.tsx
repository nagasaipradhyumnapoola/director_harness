import { useEffect, useState } from "react";
import { Input } from "@/components/ui/input";
import { selectLook } from "@/components/who";
import type { AgentHow, Client, Launcher } from "@/lib/api";
import { modeNow, modes } from "@/lib/how";
import { cn } from "@/lib/utils";

const OTHER = "\u0000other";
const typedKey = (id: string) => `director.agent.models.${id}`;

/** Models that were typed in for this agent. */
function typed(id: string): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(typedKey(id)) ?? "[]") as unknown;
    return Array.isArray(v) ? v.filter((m): m is string => typeof m === "string") : [];
  } catch {
    return [];
  }
}
export function rememberModel(id: string, model: string | undefined, listed: string[] = []) {
  if (!model || listed.includes(model)) return;
  localStorage.setItem(typedKey(id), JSON.stringify([...new Set([model, ...typed(id)])].slice(0, 12)));
}

/** Which model an agent uses, what it may do without asking and as whom it
 *  runs: only what this agent can be told. */
export function HowFields({
  client,
  agent,
  how,
  onChange,
  watched,
}: {
  client: Client;
  agent: Launcher;
  how: AgentHow;
  onChange: (h: AgentHow) => void;
  /** Director watches over it, so it can ask nobody. */
  watched: boolean;
}) {
  const { id, name, can } = agent;
  const [models, setModels] = useState<string[]>([]);
  const [typing, setTyping] = useState(false);
  useEffect(() => {
    let gone = false;
    setTyping(false);
    setModels(typed(id));
    if (can.model)
      void client.agentModels(id).then(
        (m) => !gone && setModels([...new Set([...m, ...typed(id)])]),
        () => {},
      );
    return () => {
      gone = true;
    };
  }, [client, id, can.model]);
  const offered = modes(can, watched);
  const shown = how.model && !models.includes(how.model) ? [how.model, ...models] : models;
  const look = cn(selectLook, "text-[12px]");
  if (!can.model && offered.length < 2 && !can.accounts.length) return null;
  return (
    <div className="grid grid-flow-col auto-cols-fr gap-1">
      {can.model &&
        (typing ? (
          <Input
            autoFocus
            aria-label={`Model of ${name}`}
            className="font-mono text-[12px]"
            placeholder="Name of the model"
            spellCheck={false}
            autoComplete="off"
            onChange={(e) => onChange({ ...how, model: e.target.value.trim() || undefined })}
            onKeyDown={(e) => {
              if (e.key === "Escape") {
                e.stopPropagation();
                onChange({ ...how, model: undefined });
                setTyping(false);
              }
            }}
            onBlur={(e) => !e.target.value.trim() && setTyping(false)}
          />
        ) : (
          <select
            aria-label={`Model of ${name}`}
            value={how.model ?? ""}
            onChange={(e) => {
              if (e.target.value === OTHER) {
                onChange({ ...how, model: undefined });
                setTyping(true);
              } else onChange({ ...how, model: e.target.value || undefined });
            }}
            className={look}
          >
            <option value="">Its usual model</option>
            {shown.map((m) => (
              <option key={m}>{m}</option>
            ))}
            <option value={OTHER}>Another model…</option>
          </select>
        ))}
      {offered.length > 1 && (
        <select
          aria-label={`What ${name} may do without asking`}
          value={modeNow(can, how, watched)}
          onChange={(e) => onChange({ ...how, permissions: e.target.value as AgentHow["permissions"] })}
          className={cn(look, modeNow(can, how, watched) === "full" && "text-warning")}
        >
          {offered.map(([m, label]) => (
            <option key={m} value={m}>
              {label}
            </option>
          ))}
        </select>
      )}
      {can.accounts.length > 0 && (
        <select
          aria-label={`Account of ${name}`}
          value={how.account ?? ""}
          onChange={(e) => onChange({ ...how, account: e.target.value || undefined })}
          className={look}
        >
          <option value="">Its own account</option>
          {can.accounts.map((a) => (
            <option key={a}>{a}</option>
          ))}
        </select>
      )}
    </div>
  );
}
