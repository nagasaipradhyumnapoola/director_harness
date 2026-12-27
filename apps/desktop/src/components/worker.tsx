import { HowFields } from "@/components/how";
import { type Known, WhoField } from "@/components/who";
import type { Client } from "@/lib/api";
import { workerLine, workerOf } from "@/lib/how";

/** A model or an agent of this computer, and how the agent works. */
export function WorkerField({
  client,
  known,
  label,
  value,
  onChange,
  none,
  hint,
  bare,
  plans,
}: {
  client: Client;
  known: Known;
  label: string;
  value: string;
  onChange: (line: string) => void;
  none?: string;
  hint?: string;
  bare?: boolean;
  /** It thinks and changes nothing: only agents that can be kept from
   *  writing. */
  plans?: boolean;
}) {
  const { who, how } = workerOf(value);
  // Only agents that work without somebody at their terminal.
  const able = { ...known, agents: known.agents.filter((a) => (plans ? a.plans : a.runs)) };
  const agent = able.agents.find((a) => a.id === who);
  return (
    <div className="min-w-0 flex-1 space-y-1">
      <WhoField
        label={label}
        bare={bare}
        known={able}
        value={who}
        onChange={(w) => onChange(workerLine(w, {}))}
        none={none}
        hint={hint}
      />
      {agent && (
        <HowFields
          client={client}
          // What it may do is set for the agent, for all its work.
          agent={{ ...agent, can: { ...agent.can, edits: false, full: false, accounts: [] } }}
          how={how}
          onChange={(h) => onChange(workerLine(who, h))}
          watched={false}
        />
      )}
    </div>
  );
}

/** Who thinks when nobody was chosen yet: an agent the user is signed in
 *  to needs no key. */
export function firstThinker(known: Known): string {
  const agent = known.agents.find((a) => a.plans);
  return agent ? workerLine(agent.id, {}) : (known.models[0] ?? "");
}
