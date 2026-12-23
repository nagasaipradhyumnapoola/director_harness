import { useEffect, useMemo, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import type { Client, DirectorEvent, Project, TaskRow } from "@/lib/api";
import { ago, eventLine, stateLook } from "@/lib/format";
import { cn } from "@/lib/utils";

const KEEP = 200;

/** Every task of the project, and what happens as it happens. */
export function ActivityView({ client, project }: { client: Client; project: Project }) {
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
    <div className="mx-auto flex h-full max-w-3xl flex-col">
      <div className="flex items-center justify-between px-4 pb-1 pt-3">
        <span className="text-[11px] text-text-3">Tasks</span>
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
        <span className="text-[11px] text-text-3">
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
    </div>
  );
}
