import { Trash2 } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Field, Shell, useRequest } from "@/components/form";
import type { Client, Project, Secret } from "@/lib/api";

type Who = Omit<Secret, "name">;
const NOBODY: Who = { agents: false, checks: false, machines: false };

/** Who gets a secret besides the terminals the user opens here. */
const WHO: { key: keyof Who; label: string; hint: string }[] = [
  { key: "agents", label: "Agents", hint: "In terminals. An agent may send what it reads to its model's provider." },
  {
    key: "checks",
    label: "Checks",
    hint: "The commands that check work, also when nobody watches. They run code the model wrote: give a test account, not the real one.",
  },
  { key: "machines", label: "My machines", hint: "The same there. The value then leaves this computer." },
];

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
  const [who, setWho] = useState(NOBODY);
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
      text={`Environment variables for ${project.name}. Terminals you open on this computer get them; who else does is up to you. Values are kept in ${found?.keychain ?? "the system keychain"}, not in the project.`}
      error={error}
      busy={busy}
      disabled={!name.trim() || !value}
      action={exists ? "Replace" : "Add"}
      leave="Close"
      onClose={onClose}
      onAction={() =>
        change(async () => {
          await client.setSecret(project.id, { ...(exists ?? who), name: name.trim(), value });
          setName("");
          setValue("");
          setWho(NOBODY);
        })
      }
    >
      {found && found.secrets.length > 0 && (
        <ul className="flex flex-col divide-y divide-line rounded-[8px] border border-line">
          {found.secrets.map((s) => (
            <li key={s.name} className="flex items-center gap-3 px-3 py-2">
              <span className="min-w-0 flex-1 truncate font-mono text-[12px] text-text-1">{s.name}</span>
              {WHO.map((w) => (
                <label key={w.key} title={w.hint} className="flex shrink-0 items-center gap-1.5 text-[12px] text-text-2">
                  <input
                    type="checkbox"
                    className="accent-info"
                    checked={s[w.key]}
                    disabled={busy}
                    onChange={(e) => change(() => client.setSecret(project.id, { ...s, [w.key]: e.target.checked }))}
                  />
                  {w.label}
                </label>
              ))}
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
      <fieldset className="flex flex-col gap-2">
        <legend className="mb-1.5 text-[12px] text-text-2">Who else gets it</legend>
        {WHO.map((w) => (
          <label key={w.key} className="flex items-start gap-2 text-[12px] text-text-2">
            <input
              type="checkbox"
              className="mt-0.5 accent-info"
              checked={(exists ?? who)[w.key]}
              disabled={!!exists}
              onChange={(e) => setWho({ ...who, [w.key]: e.target.checked })}
            />
            <span>
              {w.label}
              <span className="block text-[11px] text-text-3">{w.hint}</span>
            </span>
          </label>
        ))}
      </fieldset>
      {found?.secrets.some((s) => s.machines) && (
        <div className="text-[11px] text-text-3">
          A machine keeps what it was given until you run the project there again.
        </div>
      )}
    </Shell>
  );
}
