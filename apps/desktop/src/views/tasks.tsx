import { Play, Square } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input, Textarea } from "@/components/ui/input";
import type { Client, DirectorEvent, Project, RunInfo, TaskRow } from "@/lib/api";
import { ago, eventLine, stateLook } from "@/lib/format";
import { cn } from "@/lib/utils";

const KEEP = 200;
export const TARGET_KEY = "director.run.target";

/** The right rail: the project's tasks, a live activity timeline from the
 *  event stream, and a box to start a task. */
export function TaskPanel({ client, project }: { client: Client; project: Project }) {
  const [tasks, setTasks] = useState<TaskRow[]>([]);
  const [events, setEvents] = useState<{ cursor: number; e: DirectorEvent }[]>([]);
  const [live, setLive] = useState(false);
  const [focus, setFocus] = useState<string | null>(null);

  useEffect(() => {
    setEvents([]);
    setFocus(null);
    const load = () => client.tasks(project.id).then(setTasks).catch(() => {});
    void load();
    let pending: ReturnType<typeof setTimeout> | null = null;
    const stop = client.stream(project.id, {
      open: setLive,
      event: (cursor, e) => {
        setEvents((old) => (old.some((x) => x.cursor === cursor) ? old : [...old, { cursor, e }].slice(-KEEP)));
        // A state change or a new task moves the list; refresh it once
        // the burst settles.
        if (e.kind === "state_changed" || e.kind === "task_created" || e.kind === "run_finished") {
          if (pending) clearTimeout(pending);
          pending = setTimeout(load, 300);
        }
      },
    });
    return () => {
      stop();
      if (pending) clearTimeout(pending);
    };
  }, [client, project.id]);

  const shown = useMemo(
    () => (focus ? events.filter((x) => x.e.task_id === focus) : events).slice().reverse(),
    [events, focus],
  );

  return (
    <aside className="flex w-80 shrink-0 flex-col border-l border-line bg-surface-1">
      <NewTask client={client} project={project} />
      <div className="flex items-center justify-between px-4 pb-1 pt-3">
        <span className="text-[11px] font-medium uppercase tracking-wide text-text-3">Tasks</span>
        <span className="text-[11px] text-text-3">{tasks.length}</span>
      </div>
      <div className="max-h-[34%] overflow-y-auto px-2">
        {tasks.length === 0 && <div className="px-2 py-3 text-text-3">No tasks yet.</div>}
        {tasks.map((t) => {
          const look = stateLook(t.state);
          const moving = ["analyzing", "thinking", "creating", "shipping"].includes(look.tone);
          return (
            <button
              key={t.id}
              onClick={() => setFocus(focus === t.id ? null : t.id)}
              className={cn(
                "flex w-full items-center gap-2.5 rounded-[8px] px-2 py-2 text-left hover:bg-surface-3",
                focus === t.id && "bg-surface-3",
              )}
            >
              {moving ? <PixelGlyph tone={look.tone} size={12} /> : <LiveDot tone={look.tone} className="mx-[3px]" />}
              <span className="min-w-0 flex-1">
                <span className="line-clamp-1 text-text-1">{t.objective}</span>
                <span className="text-[11px] text-text-3">
                  {look.verb} · {ago(t.updated_at)}
                </span>
              </span>
            </button>
          );
        })}
      </div>
      <div className="flex items-center justify-between px-4 pb-1 pt-4">
        <span className="text-[11px] font-medium uppercase tracking-wide text-text-3">
          Activity{focus ? " · this task" : ""}
        </span>
        <span className="flex items-center gap-1.5 text-[11px] text-text-3">
          <LiveDot tone={live ? "success" : "idle"} /> {live ? "live" : "offline"}
        </span>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 pb-4">
        {shown.length === 0 && <div className="py-2 text-text-3">Nothing has happened yet.</div>}
        {shown.map(({ cursor, e }) => (
          <div key={cursor} className="flex gap-3 py-1.5">
            <span className="w-14 shrink-0 pt-px font-mono text-[11px] text-text-3">{ago(e.at)}</span>
            <span
              className={cn(
                "min-w-0 flex-1 break-words text-[12px] leading-snug",
                e.kind === "state_changed" || e.kind === "run_finished" ? "text-text-1" : "text-text-2",
                (e.kind === "tool_requested" || e.kind === "agent_output") && "font-mono text-[11px]",
              )}
            >
              {eventLine(e)}
            </span>
          </div>
        ))}
      </div>
    </aside>
  );
}

function NewTask({ client, project }: { client: Client; project: Project }) {
  const [running, setRunning] = useState<RunInfo[]>([]);
  useEffect(() => {
    const load = () =>
      client
        .runs(project.id)
        .then((r) => setRunning(r.filter((x) => x.status === "running")))
        .catch(() => {});
    void load();
    const t = setInterval(load, 2000);
    return () => clearInterval(t);
  }, [client, project.id]);
  const [task, setTask] = useState("");
  const [target, setTarget] = useState(() => localStorage.getItem(TARGET_KEY) ?? "");
  const [note, setNote] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const start = async () => {
    const t = target.trim();
    if (!task.trim() || !t || busy) {
      setNote({ ok: false, text: "Describe the task and name an agent (codex) or a model (preset/model)." });
      return;
    }
    setBusy(true);
    localStorage.setItem(TARGET_KEY, t);
    try {
      const r = await client.startRun(project.id, { task, ...(t.includes("/") ? { model: t } : { agent: t }) });
      setTask("");
      setNote({ ok: true, text: `Started run ${r.run}.` });
    } catch (e) {
      setNote({ ok: false, text: (e as Error).message });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="border-b border-line p-3">
      <Textarea
        rows={2}
        value={task}
        placeholder={`New task in ${project.name}`}
        onChange={(e) => setTask(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) void start();
        }}
      />
      <div className="mt-2 flex gap-2">
        <Input
          value={target}
          onChange={(e) => setTarget(e.target.value)}
          placeholder="codex or preset/model"
          className="font-mono text-[12px]"
          aria-label="Agent or model"
        />
        <Button variant="default" onClick={() => void start()} disabled={busy}>
          <Play /> Run
        </Button>
      </div>
      {note && <div className={cn("mt-2 text-[12px]", note.ok ? "text-text-3" : "text-danger")}>{note.text}</div>}
      {running.map((r) => (
        <div key={r.id} className="mt-2 flex items-center gap-2 text-[12px]">
          <PixelGlyph tone="creating" size={11} />
          <span className="min-w-0 flex-1 truncate text-text-2">{r.task}</span>
          <Button
            size="sm"
            variant="danger"
            onClick={() =>
              void client
                .cancelRun(project.id, r.id)
                .then(() => setRunning((old) => old.filter((x) => x.id !== r.id)))
                .catch((e: Error) => setNote({ ok: false, text: e.message }))
            }
          >
            <Square /> Stop
          </Button>
        </div>
      ))}
    </div>
  );
}
