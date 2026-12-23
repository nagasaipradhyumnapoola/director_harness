import { ChevronRight } from "lucide-react";
import { useEffect, useState } from "react";
import { Field, Lines, Segments, Shell, linesOf, useRequest } from "@/components/form";
import { Textarea } from "@/components/ui/input";
import { TARGET_KEY, WhoField, remember, selectLook, useKnown } from "@/components/who";
import type { Client, HostRow, Launchers, Project, QuickCommand } from "@/lib/api";
import { memoryLimit } from "@/lib/terminal";

/** The choice that adds a quick command instead of opening a saved one. */
const NEW = "\u0000new";
/** The size a program starts with; its tile sends its own at once. */
const START = { cols: 80, rows: 24 };
/** How many the same task may be given to at once. */
const MOST = 6;

export type Asked = { workspace?: string; task?: string };

/** The one place where work starts: an agent, several of them, a shell or a
 *  saved command, each in a workspace of its own unless told otherwise. */
export function NewAgent({
  client,
  project,
  asked,
  noWorkspaces,
  onClose,
  onStarted,
}: {
  client: Client;
  project: Project;
  asked: Asked;
  /** Why the project cannot have workspaces. */
  noWorkspaces?: string;
  onClose: () => void;
  /** The tiles that are new. */
  onStarted: (keys: string[]) => void;
}) {
  const known = useKnown(client);
  const [kind, setKind] = useState<"agent" | "shell" | "saved">("agent");
  const [target, setTarget] = useState(() => localStorage.getItem(TARGET_KEY) ?? "");
  const [task, setTask] = useState(asked.task ?? "");
  const [count, setCount] = useState(1);
  const [own, setOwn] = useState(true);
  const [directed, setDirected] = useState(false);
  const [checks, setChecks] = useState("");
  const [found, setFound] = useState<Launchers | null>(null);
  const [shell, setShell] = useState("");
  const [hosts, setHosts] = useState<HostRow[]>([]);
  const [host, setHost] = useState("");
  const [saved, setSaved] = useState<QuickCommand[]>([]);
  const [pick, setPick] = useState("");
  const [name, setName] = useState("");
  const [command, setCommand] = useState("");
  const [limit, setLimit] = useState("");
  const [more, setMore] = useState(false);
  const { busy, error, run } = useRequest();

  useEffect(() => {
    void client.launchers().then(setFound, () => {});
    void client.quickCommands(project.id).then(setSaved, () => {});
    void client.hosts().then(
      (h) => setHosts(h.hosts),
      () => {},
    );
  }, [client, project.id]);

  // The one used last, if it is still there; the first otherwise.
  const listed = [...known.agents.map((a) => a.id), ...known.models];
  const chosen = target || (known.seen ? (listed[0] ?? "") : "");
  const model = kind === "agent" && chosen.includes("/");
  const watched = kind === "agent" && (model || directed);
  const away = host !== "" && !watched;
  const canOwn = !asked.workspace && !noWorkspaces && !away;
  const makes = canOwn && own;
  const many = kind === "agent" && makes ? count : 1;
  const savedName = saved.some((q) => q.name === pick) ? pick : (saved[0]?.name ?? NEW);
  const adding = kind === "saved" && savedName === NEW;
  const capped = memoryLimit(limit);
  const ready =
    kind === "agent"
      ? !!chosen && (!watched || !!task.trim())
      : kind === "shell" || !adding || (!!name.trim() && !!command.trim());

  const start = () =>
    run(async () => {
      const where = asked.workspace ? { workspace: asked.workspace } : makes ? { new_workspace: true } : {};
      const keys: string[] = [];
      try {
        if (adding) await client.saveQuickCommand(project.id, { name: name.trim(), command: command.trim() });
        for (let n = 0; n < many; n++) {
          if (watched) {
            const r = await client.startRun(project.id, {
              task: task.trim(),
              ...(model ? { model: chosen } : { agent: chosen }),
              checks: linesOf(checks),
              ...where,
            });
            keys.push(`run:${r.place ?? r.run}`);
          } else {
            const t = await client.openTerminal(project.id, {
              ...(kind === "agent"
                ? { agent: chosen, prompt: task.trim() || undefined }
                : kind === "saved"
                  ? { command: adding ? name.trim() : savedName }
                  : { shell: away ? undefined : shell || undefined }),
              ...where,
              host: host || undefined,
              memory_mb: capped.mb,
              ...START,
            });
            keys.push(`terminal:${t.id}`);
          }
        }
      } catch (e) {
        // Those before it are at work: say so instead of losing them.
        if (keys.length) throw new Error(`${keys.length} of ${many} started. ${(e as Error).message}`);
        throw e;
      }
      if (kind === "agent") remember(chosen);
      onStarted(keys);
    });

  return (
    <Shell
      title={asked.workspace ? `New agent in ${asked.workspace}` : "New agent"}
      text={`It works on ${project.name} beside the others and keeps going while you look elsewhere.`}
      error={error ?? capped.why}
      busy={busy}
      disabled={!ready || capped.why !== undefined}
      action={many > 1 ? `Start ${many}` : "Start"}
      onClose={onClose}
      onAction={() => void start()}
    >
      <Segments
        label="What to start"
        value={kind}
        onChange={setKind}
        options={[
          ["agent", "Agent"],
          ["shell", "Terminal"],
          ["saved", "Saved command"],
        ]}
      />
      {kind === "agent" && (
        <>
          <Textarea
            autoFocus
            rows={3}
            value={task}
            aria-label="Task"
            placeholder={watched ? "What should it do?" : "What should it do? Leave empty to talk to it first."}
            onChange={(e) => setTask(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && ready && !busy) {
                e.preventDefault();
                void start();
              }
            }}
          />
          <div className="grid grid-cols-[minmax(0,1fr)_88px] gap-3">
            <WhoField label="Who" known={known} value={chosen} onChange={setTarget} />
            <label className="block text-[12px] text-text-2">
              How many
              <select
                value={many}
                disabled={!makes}
                onChange={(e) => setCount(Number(e.target.value))}
                className={`mt-1 ${selectLook}`}
              >
                {Array.from({ length: MOST }, (_, i) => (
                  <option key={i}>{i + 1}</option>
                ))}
              </select>
            </label>
          </div>
        </>
      )}
      {kind === "shell" && host === "" && (
        <label className="block text-[12px] text-text-2">
          Shell
          <select value={shell} onChange={(e) => setShell(e.target.value)} className={`mt-1 ${selectLook}`}>
            {found?.shells.map((s, i) => (
              <option key={s.id} value={i === 0 ? "" : s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {kind === "saved" && (
        <>
          <label className="block text-[12px] text-text-2">
            Command
            <select value={savedName} onChange={(e) => setPick(e.target.value)} className={`mt-1 ${selectLook}`}>
              {saved.map((q) => (
                <option key={q.name} value={q.name}>
                  {q.name}: {q.command ?? `${q.agent ?? ""}${q.prompt ? `, "${q.prompt}"` : ""}`}
                </option>
              ))}
              <option value={NEW}>Add one</option>
            </select>
          </label>
          {adding && (
            <div className="grid grid-cols-[1fr_2fr] gap-3">
              <Field label="Name" value={name} onChange={(e) => setName(e.target.value)} placeholder="test" />
              <Field
                label="Command"
                value={command}
                onChange={(e) => setCommand(e.target.value)}
                placeholder="cargo test"
              />
            </div>
          )}
        </>
      )}
      {!asked.workspace && (
        <label className="flex items-start gap-2 text-text-1">
          <input
            type="checkbox"
            className="mt-0.5"
            checked={makes}
            disabled={!canOwn}
            onChange={(e) => setOwn(e.target.checked)}
          />
          <span>
            In its own workspace
            <span className="block text-[11px] text-text-3">
              {noWorkspaces ??
                (away
                  ? `On ${host} it works in the project's folder there.`
                  : makes
                    ? "A copy of the project. Its work comes in when you land it, merged with everybody else's."
                    : "It changes the project's folder itself, and so may others at the same time.")}
            </span>
          </span>
        </label>
      )}
      {kind === "agent" && !model && (
        <label className="flex items-start gap-2 text-text-1">
          <input type="checkbox" className="mt-0.5" checked={directed} onChange={(e) => setDirected(e.target.checked)} />
          <span>
            Let Director see it through
            <span className="block text-[11px] text-text-3">
              Director checks the result and sends it back until the checks pass. You do not type to it.
            </span>
          </span>
        </label>
      )}
      {watched && (
        <Lines
          label="Checks that prove it (optional)"
          value={checks}
          onChange={setChecks}
          placeholder="npm test"
          hint="One command a line."
        />
      )}
      {!watched && (
        <div>
          <button
            type="button"
            aria-expanded={more}
            onClick={() => setMore(!more)}
            className="flex items-center gap-1 rounded text-[12px] text-text-3 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
          >
            <ChevronRight className={`size-3.5 ${more ? "rotate-90" : ""}`} /> More options
          </button>
          {more && (
            <div className="mt-2 flex flex-col gap-3">
              {hosts.length > 0 && !asked.workspace && (
                <label className="block text-[12px] text-text-2">
                  Where
                  <select value={host} onChange={(e) => setHost(e.target.value)} className={`mt-1 ${selectLook}`}>
                    <option value="">This computer</option>
                    {hosts.map((h) => (
                      <option key={h.name}>{h.name}</option>
                    ))}
                  </select>
                </label>
              )}
              <Field
                label="Memory limit"
                placeholder="No limit"
                value={limit}
                onChange={(e) => setLimit(e.target.value)}
                hint="In MB, or with GB after it. It ends, with all it started, when it uses more."
              />
            </div>
          )}
        </div>
      )}
    </Shell>
  );
}
