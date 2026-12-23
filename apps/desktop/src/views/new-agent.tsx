import { ChevronRight, FolderPlus, Plus, X } from "lucide-react";
import { useEffect, useState } from "react";
import { Field, Lines, Segments, Shell, linesOf, useRequest } from "@/components/form";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/input";
import { IconButton } from "@/components/ui/tip";
import { TARGET_KEY, WhoField, remember, selectLook, useKnown } from "@/components/who";
import type { Client, HostRow, Launchers, Project, QuickCommand, WorkspaceFile } from "@/lib/api";
import { memoryLimit } from "@/lib/terminal";
import type { Asked } from "@/views/tile";

/** The choice that adds a quick command instead of opening a saved one. */
const NEW = "\u0000new";
/** The size a program starts with; its tile sends its own at once. */
const START = { cols: 80, rows: 24 };
/** How many the same task may be given to at once. */
const MOST = 6;
/** How many projects one task may be over. */
const MOST_PROJECTS = 6;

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
  /** Who else gets the same task. */
  const [others, setOthers] = useState<string[]>([]);
  const [race, setRace] = useState(true);
  const [projects, setProjects] = useState<Project[]>([]);
  /** The other projects this one task is over. */
  const [also, setAlso] = useState<string[]>([]);
  const { after } = asked;
  const [along, setAlong] = useState(true);
  // It goes on where the other one was.
  const [own, setOwn] = useState(!after);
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
  const [file, setFile] = useState<WorkspaceFile | null>(null);
  const { busy, error, run } = useRequest();

  useEffect(() => {
    void client.launchers().then(setFound, () => {});
    void client.projects().then(
      (all) => setProjects(all.filter((p) => p.id !== project.id)),
      () => {},
    );
    void client.workspaceFile(project.id).then(setFile, () => {});
    void client.quickCommands(project.id).then(setSaved, () => {});
    void client.hosts().then(
      (h) => setHosts(h.hosts),
      () => {},
    );
  }, [client, project.id]);

  // The one used last, if it is still there; the first otherwise.
  const listed = [...known.agents.map((a) => a.id), ...known.models];
  const chosen = target || (known.seen ? (listed[0] ?? "") : "");
  const isModel = (who: string) => who.includes("/");
  const isWatched = (who: string) => isModel(who) || directed;
  const watched = kind === "agent" && isWatched(chosen);
  const away = host !== "" && !watched;
  const canOwn = !asked.workspace && !after && !noWorkspaces && !away;
  const makes = canOwn && own;
  const all = kind === "agent" && makes ? [chosen, ...others] : [chosen];
  const many = all.length;
  const anyWatched = kind === "agent" && all.some(isWatched);
  // One agent that is talked to: only that is started in a folder of several.
  const canSpan = kind === "agent" && makes && many === 1 && !isWatched(chosen);
  const spans = canSpan ? also : [];
  const free = projects.filter((p) => !also.includes(p.id));
  const anyOpen = kind !== "agent" || !all.every(isWatched);
  const savedName = saved.some((q) => q.name === pick) ? pick : (saved[0]?.name ?? NEW);
  const adding = kind === "saved" && savedName === NEW;
  const capped = memoryLimit(limit);
  const ready =
    kind === "agent"
      ? all.every(Boolean) && ((!anyWatched && many === 1) || !!task.trim() || (!!after && along))
      : kind === "shell" || !adding || (!!name.trim() && !!command.trim());

  const start = () =>
    run(async () => {
      const said = after && along ? after.text + (task.trim() || "Go on from there.") : task.trim();
      const where = asked.workspace ? { workspace: asked.workspace } : makes ? { new_workspace: true } : {};
      if (adding) await client.saveQuickCommand(project.id, { name: name.trim(), command: command.trim() });
      const one = async (who: string): Promise<{ key: string; place?: string | null }> => {
        if (kind === "agent" && isWatched(who)) {
          const r = await client.startRun(project.id, {
            task: said,
            ...(isModel(who) ? { model: who } : { agent: who }),
            checks: linesOf(checks),
            ...where,
          });
          return { key: `run:${r.place ?? r.run}`, place: r.place };
        }
        const t = await client.openTerminal(project.id, {
          ...(kind === "agent"
            ? { agent: who, prompt: said || undefined }
            : kind === "saved"
              ? { command: adding ? name.trim() : savedName }
              : { shell: away ? undefined : shell || undefined }),
          ...where,
          together: spans.length ? spans : undefined,
          host: away ? host : undefined,
          memory_mb: capped.mb,
          ...START,
        });
        return { key: `terminal:${t.id}`, place: t.place };
      };
      const ends = await Promise.allSettled(all.map(one));
      const started = ends.flatMap((e) => (e.status === "fulfilled" ? [e.value] : []));
      const places = started.flatMap((x) => (x.place ? [x.place] : []));
      if (many > 1 && race && places.length > 1) await client.startRace(project.id, task.trim(), places);
      const failed = ends.find((e) => e.status === "rejected");
      if (failed) {
        // The others are at work: say so instead of losing them.
        const why = (failed.reason as Error).message;
        throw new Error(started.length ? `${started.length} of ${many} started. ${why}` : why);
      }
      // Two in one folder would change it under each other.
      if (after?.terminal) await client.closeTerminal(project.id, after.terminal).catch(() => {});
      if (kind === "agent") all.forEach(remember);
      if (kind === "agent") remember(chosen);
      onStarted(started.map((x) => x.key));
    });

  return (
    <Shell
      title={after ? `Go on after ${after.from}` : asked.workspace ? `New agent in ${asked.workspace}` : "New agent"}
      text={
        after
          ? `Another agent takes over in ${asked.workspace ?? "the project's folder"}.${after.terminal ? ` ${after.from} ends once it is there.` : ""}`
          : `It works on ${project.name} beside the others and keeps going while you look elsewhere.`
      }
      error={error ?? capped.why}
      busy={busy}
      disabled={!ready || capped.why !== undefined}
      action={many > 1 ? `Start ${many}` : "Start"}
      onClose={onClose}
      onAction={() => void start()}
    >
      {!after && (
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
      )}
      {kind === "agent" && (
        <>
          <Textarea
            autoFocus
            rows={3}
            value={task}
            aria-label="Task"
            placeholder={after && along ? "Go on from there." : anyWatched || many > 1 ? "What should it do?" : "What should it do? Leave empty to talk to it first."}
            onChange={(e) => setTask(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && ready && !busy) {
                e.preventDefault();
                void start();
              }
            }}
          />
          <div className="flex flex-col gap-1.5">
            <WhoField label="Who" known={known} value={chosen} onChange={setTarget} />
            {makes &&
              others.map((who, i) => (
                <div key={i} className="flex items-center gap-1">
                  <WhoField
                    bare
                    className="min-w-0 flex-1"
                    label={`Who else, ${i + 1}`}
                    known={known}
                    value={who}
                    onChange={(v) => setOthers(others.map((o, k) => (k === i ? v : o)))}
                  />
                  <IconButton label="Leave this one out" onClick={() => setOthers(others.filter((_, k) => k !== i))}>
                    <X />
                  </IconButton>
                </div>
              ))}
            {makes && many < MOST && !spans.length && (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="self-start"
                // The next one that has no part in it yet.
                onClick={() => setOthers([...others, listed.find((l) => !all.includes(l)) ?? chosen])}
              >
                <Plus /> Give it to another one too
              </Button>
            )}
            {canSpan &&
              also.map((id, i) => (
                <div key={id} className="flex items-center gap-1">
                  <select
                    aria-label={`Also in, ${i + 1}`}
                    value={id}
                    onChange={(e) => setAlso(also.map((o, k) => (k === i ? e.target.value : o)))}
                    className={`min-w-0 flex-1 ${selectLook}`}
                  >
                    {projects
                      .filter((p) => p.id === id || !also.includes(p.id))
                      .map((p) => (
                        <option key={p.id} value={p.id}>
                          Also in {p.name}
                        </option>
                      ))}
                  </select>
                  <IconButton label="Leave this project out" onClick={() => setAlso(also.filter((_, k) => k !== i))}>
                    <X />
                  </IconButton>
                </div>
              ))}
            {canSpan && free[0] && also.length + 1 < MOST_PROJECTS && (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="self-start"
                onClick={() => free[0] && setAlso([...also, free[0].id])}
              >
                <FolderPlus /> Let it change another project too
              </Button>
            )}
            {spans.length > 0 && (
              <p className="text-[11px] text-text-3">
                It gets one folder with a copy of each. What it changes lands in all of them, or in none.
              </p>
            )}
          </div>
          {after && (
            <div>
              <label className="flex items-start gap-2 text-text-1">
                <input type="checkbox" className="mt-0.5" checked={along} onChange={(e) => setAlong(e.target.checked)} />
                <span>
                  Tell it what {after.from} did
                  <span className="block text-[11px] text-text-3">
                    {after.messages
                      ? `The last of ${after.messages} messages. They go to the agent or model you choose.`
                      : "What was said cannot be read. It is told where to look."}
                  </span>
                </span>
              </label>
              {along && (
                <details className="ml-5 mt-1 text-[12px] text-text-3">
                  <summary className="w-fit cursor-pointer rounded outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60">
                    Show it
                  </summary>
                  <pre className="mt-1 max-h-52 overflow-auto whitespace-pre-wrap rounded-[8px] border border-line bg-surface-1 p-2 font-mono text-[11px] text-text-2">
                    {after.text}
                  </pre>
                </details>
              )}
            </div>
          )}
          {many > 1 && (
            <label className="flex items-start gap-2 text-text-1">
              <input type="checkbox" className="mt-0.5" checked={race} onChange={(e) => setRace(e.target.checked)} />
              <span>
                Only the best one lands
                <span className="block text-[11px] text-text-3">
                  {race
                    ? "You compare what they made and pick one. The others are put away, with their work on a branch."
                    : "Each lands by itself, merged with the others."}
                </span>
              </span>
            </label>
          )}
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
      {!asked.workspace && !after && (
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
      {makes && file?.acts && !file.trusted && (
        <Unread
          file={file}
          busy={busy}
          onAllow={() =>
            void run(async () => {
              try {
                await client.trustWorkspaceFile(project.id, file.digest);
              } finally {
                setFile(await client.workspaceFile(project.id));
              }
            })
          }
        />
      )}
      {kind === "agent" && !all.every(isModel) && !spans.length && (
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
      {anyWatched && (
        <Lines
          label="Checks that prove it (optional)"
          value={checks}
          onChange={setChecks}
          placeholder="npm test"
          hint="One command a line."
        />
      )}
      {anyOpen && (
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
              {hosts.length > 0 && !asked.workspace && !after && (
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

/** What the project's own file would do in the new workspace. It came with
 *  the repository, so nothing of it happens before the user has read it. */
function Unread({ file, busy, onAllow }: { file: WorkspaceFile; busy: boolean; onAllow: () => void }) {
  const [open, setOpen] = useState(false);
  const parts: [string, string[]][] = [
    ["Runs in each new workspace", file.setup],
    ["Opens beside the agent", file.terminals.map((t) => t.command)],
    ["Must pass before work lands", file.checks],
    ["Runs before a workspace goes", file.archive],
    ["Said to an agent that starts on an issue", file.issue_task ? [file.issue_task] : []],
  ];
  return (
    <div className="rounded-[12px] border border-warning/40 px-3 py-2.5 text-[12px]">
      <div className="flex items-center gap-3">
        <span className="min-w-0 flex-1 text-text-1">
          This project wants to run commands of its own here. They stay off until you allow them.
        </span>
        {!open && (
          <Button size="sm" onClick={() => setOpen(true)}>
            Read them
          </Button>
        )}
      </div>
      {open && (
        <>
          <div className="mt-2 flex max-h-56 flex-col gap-2 overflow-y-auto">
            {parts
              .filter(([, lines]) => lines.length > 0)
              .map(([what, lines]) => (
                <div key={what}>
                  <div className="text-[11px] text-text-3">{what}</div>
                  {lines.map((l, i) => (
                    <pre key={i} className="whitespace-pre-wrap break-words font-mono text-[11px] text-text-1">
                      {l}
                    </pre>
                  ))}
                </div>
              ))}
          </div>
          <div className="mt-2.5 flex items-center gap-3">
            <span className="min-w-0 flex-1 truncate font-mono text-[11px] text-text-3">{file.file}</span>
            <Button size="sm" disabled={busy} onClick={onAllow}>
              Allow until it changes
            </Button>
          </div>
        </>
      )}
    </div>
  );
}
