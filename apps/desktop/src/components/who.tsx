import { useEffect, useId, useState } from "react";
import { Input } from "@/components/ui/input";
import type { Client } from "@/lib/api";
import { cn } from "@/lib/utils";

/** The agent or model chosen last, for the next one. */
export const TARGET_KEY = "director.run.target";
const TYPED_KEY = "director.models";
const OTHER = "\u0000other";

export type Known = { agents: { id: string; name: string }[]; models: string[]; seen: boolean };

/** Models that were typed in and used. */
function typed(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(TYPED_KEY) ?? "[]") as unknown;
    return Array.isArray(v) ? v.filter((m): m is string => typeof m === "string" && m.includes("/")) : [];
  } catch {
    return [];
  }
}
export function remember(target: string) {
  if (target.includes("/")) {
    localStorage.setItem(TYPED_KEY, JSON.stringify([...new Set([target, ...typed()])].slice(0, 12)));
  }
  localStorage.setItem(TARGET_KEY, target);
}

/** The agents installed here and the models of connected providers. */
export function useKnown(client: Client): Known {
  const [k, setK] = useState<Known>(() => ({ agents: [], models: typed(), seen: false }));
  useEffect(() => {
    let gone = false;
    void Promise.all([client.launchers().catch(() => null), client.providers().catch(() => null)]).then(([l, p]) => {
      if (gone) return;
      const own = (p?.accounts ?? []).flatMap((a) =>
        a.default_model && !a.paused ? [`${a.name}@${a.preset}/${a.default_model}`] : [],
      );
      setK({
        agents: (l?.agents ?? []).filter((a) => a.installed),
        models: [...new Set([...own, ...typed()])],
        seen: true,
      });
    });
    return () => {
      gone = true;
    };
  }, [client]);
  return k;
}

export const selectLook =
  "block h-8 w-full rounded-[8px] border border-line bg-surface-3 px-2 text-[13px] text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60 disabled:opacity-40";

/** Who does it: an installed agent or a model. Any other model can be
 *  typed. */
export function WhoField({
  label,
  known,
  value,
  onChange,
  agents = true,
  none,
  hint,
  disabled,
  bare,
  className,
}: {
  label: string;
  known: Known;
  value: string;
  onChange: (v: string) => void;
  /** Installed agents too, not only models. */
  agents?: boolean;
  /** What choosing nobody means, where that is possible. */
  none?: string;
  hint?: string;
  disabled?: boolean;
  /** Without the label on screen, for a toolbar. */
  bare?: boolean;
  className?: string;
}) {
  const id = useId();
  const [typing, setTyping] = useState(false);
  const shown = [
    ...(agents ? known.agents.map((a) => a.id) : []),
    ...known.models,
  ];
  // One that is not known here, as another computer's, is still the choice.
  const extra = value && !shown.includes(value) ? [value] : [];
  const models = [...known.models, ...extra.filter((v) => v.includes("/"))];
  return (
    <div className={className}>
      {!bare && (
        <label htmlFor={id} className="mb-1 block text-[12px] text-text-2">
          {label}
        </label>
      )}
      {typing ? (
        <Input
          id={id}
          autoFocus
          aria-label={bare ? label : undefined}
          className="font-mono text-[12px]"
          placeholder="provider/model"
          spellCheck={false}
          autoComplete="off"
          defaultValue=""
          onChange={(e) => onChange(e.target.value.trim())}
          onKeyDown={(e) => {
            if (e.key === "Escape") {
              e.stopPropagation();
              onChange("");
              setTyping(false);
            }
          }}
          onBlur={(e) => !e.target.value.trim() && setTyping(false)}
        />
      ) : (
        <select
          id={id}
          aria-label={bare ? label : undefined}
          value={value}
          disabled={disabled}
          onChange={(e) => {
            if (e.target.value === OTHER) {
              onChange("");
              setTyping(true);
            } else onChange(e.target.value);
          }}
          className={cn(selectLook, bare && "text-[12px]")}
        >
          {(none !== undefined || !value) && <option value="">{none ?? "Choose…"}</option>}
          {agents && known.agents.length > 0 && (
            <optgroup label="Agents on this computer">
              {known.agents.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
              {extra
                .filter((v) => !v.includes("/"))
                .map((v) => (
                  <option key={v}>{v}</option>
                ))}
            </optgroup>
          )}
          <optgroup label="Models">
            {models.map((m) => (
              <option key={m}>{m}</option>
            ))}
            <option value={OTHER}>Another model…</option>
          </optgroup>
        </select>
      )}
      {hint && <div className="mt-1 text-[11px] text-text-3">{hint}</div>}
    </div>
  );
}
