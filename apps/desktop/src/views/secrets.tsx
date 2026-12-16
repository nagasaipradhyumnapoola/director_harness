import { Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Field, Shell, useRequest } from "@/components/form";
import type { Client, Project, Secret } from "@/lib/api";

/** The project's environment variables. Each change is made at once; values
 *  go in and are never shown again. */
export function SecretsDialog({
  client,
  project,
  onClose,
}: {
  client: Client;
  project: Project;
  onClose: () => void;
}) {
  const [found, setFound] = useState<{ secrets: Secret[]; keychain: string } | null>(null);
  const [name, setName] = useState("");
  const [value, setValue] = useState("");
  const [agents, setAgents] = useState(false);
  const { busy, error, run } = useRequest();

  const load = useCallback(() => client.secrets(project.id).then(setFound), [client, project.id]);
  useEffect(() => {
    void run(load);
    // Once: `run` is new on each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load]);

  const change = (f: () => Promise<unknown>) =>
    void run(async () => {
      await f();
      await load();
    });
  // A new value does not change who gets it.
  const exists = found?.secrets.find((s) => s.name === name.trim());

  return (
    <Shell
      title="Secrets"
      text={`Environment variables for terminals you open in ${project.name} on this computer. Values are kept in ${found?.keychain ?? "the system keychain"}, not in the project. Terminals on other machines do not get them.`}
      error={error}
      busy={busy}
      disabled={!name.trim() || !value}
      action={exists ? "Replace" : "Add"}
      leave="Close"
      onClose={onClose}
      onAction={() =>
        change(async () => {
          await client.setSecret(project.id, { name: name.trim(), value, agents: exists?.agents ?? agents });
          setName("");
          setValue("");
          setAgents(false);
        })
      }
    >
      {found && found.secrets.length > 0 && (
        <ul className="flex flex-col divide-y divide-line rounded-[8px] border border-line">
          {found.secrets.map((s) => (
            <li key={s.name} className="flex items-center gap-3 px-3 py-2">
              <span className="min-w-0 flex-1 truncate font-mono text-[12px] text-text-1">{s.name}</span>
              <label className="flex shrink-0 items-center gap-1.5 text-[12px] text-text-2">
                <input
                  type="checkbox"
                  className="accent-info"
                  checked={s.agents}
                  disabled={busy}
                  onChange={(e) => change(() => client.setSecret(project.id, { name: s.name, agents: e.target.checked }))}
                />
                Agents too
              </label>
              <button
                type="button"
                aria-label={`Delete ${s.name}`}
                title="Delete"
                disabled={busy}
                onClick={() => change(() => client.removeSecret(project.id, s.name))}
                className="rounded-full p-1 text-text-3 hover:bg-surface-3 hover:text-danger"
              >
                <Trash2 className="size-3.5" />
              </button>
            </li>
          ))}
        </ul>
      )}
      <Field label="Name" placeholder="DATABASE_URL" value={name} onChange={(e) => setName(e.target.value)} />
      <Field label="Value" type="password" value={value} onChange={(e) => setValue(e.target.value)} />
      <label className="flex items-start gap-2 text-[12px] text-text-2">
        <input
          type="checkbox"
          className="mt-0.5 accent-info"
          checked={exists?.agents ?? agents}
          disabled={!!exists}
          onChange={(e) => setAgents(e.target.checked)}
        />
        <span>
          Give it to agents too
          <span className="block text-[11px] text-text-3">
            An agent may send what it reads to its model&apos;s provider.
          </span>
        </span>
      </label>
    </Shell>
  );
}
