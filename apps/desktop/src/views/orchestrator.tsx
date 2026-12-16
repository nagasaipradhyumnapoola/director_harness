import { Check, CornerDownRight, Pause, Play, Power, Send, X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { BoardEvent, Client, OrchestratorBoard, OrchestratorSettings, Project, WorkItem, WorkerRow } from "@/lib/api";
import { ago, togglePlace, workLook, workTree } from "@/lib/format";

/** The Orchestrator (spec §45, §50): the plan as a tree of work items and
 *  the workers on each, what happened, and the messages between agents.
 *  The Orchestrator never writes code: workers change isolated copies and
 *  Director integrates what they verify. */
export function OrchestratorView({ client, project }: { client: Client; project: Project }) {
  const [b, setB] = useState<OrchestratorBoard | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);

  const load = useCallback(
    () =>
      client
        .orchestrator(project.id)
        .then((v) => {
          setB(v);
          setError(null);
        })
        .catch((e: Error) => setError(e.message)),
    [client, project.id],
  );
  useEffect(() => {
    void load();
    const i = setInterval(() => void load(), 2000);
    return () => clearInterval(i);
  }, [load]);

  const [hosts, setHosts] = useState<string[]>([]);
  useEffect(() => {
    client
      .hosts()
      .then((h) => setHosts(h.hosts.map((x) => x.name)))
      .catch(() => setHosts([]));
  }, [client]);

  const act = (p: Promise<unknown>) => {
    setBusy(true);
    p.then(load)
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };
  const s = b?.settings;
  const running = b?.items.filter((i) => i.status === "running").length ?? 0;
  const waiting = b?.items.filter((i) => i.status === "awaiting_approval").length ?? 0;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex items-center gap-3 border-b border-line px-5 py-3">
        <PixelGlyph tone={running ? "creating" : waiting ? "warning" : "idle"} size={14} />
        <div className="min-w-0 flex-1">
          <div className="text-[14px] font-semibold text-text-1">Orchestrator</div>
          <div className="truncate text-[12px] text-text-3">
            {!s
              ? "Reading the board…"
              : !s.enabled
                ? "Off. When on, it plans and supervises; workers write the code in isolated copies."
                : `${s.paused ? "Paused" : "On"} · ${running} working · ${waiting} waiting for you · up to ${s.max_workers} workers · ${s.require_approval ? "integration needs approval" : "verified work integrates"}`}
          </div>
        </div>
        {s && (
          <>
            {s.enabled && (
              <Button
                variant="ghost"
                disabled={busy}
                onClick={() => act(client.orchestratorControl(project.id, s.paused ? "resume" : "pause"))}
              >
                {s.paused ? <Play /> : <Pause />} {s.paused ? "Resume" : "Pause"}
              </Button>
            )}
            <Button
              variant={s.enabled ? "ghost" : "default"}
              disabled={busy}
              onClick={() => act(client.orchestratorControl(project.id, s.enabled ? "disable" : "enable"))}
            >
              <Power /> {s.enabled ? "Turn off" : "Turn on"}
            </Button>
          </>
        )}
      </header>
      {s && (hosts.length > 0 || s.machines.length > 0) && (
        <Places
          settings={s}
          hosts={hosts}
          busy={busy}
          onChange={(machines, here) => act(client.workerMachines(project.id, machines, here))}
        />
      )}
      {b?.goal && (
        <div className="border-b border-line px-5 py-2 text-[12px] text-text-2">
          <span className="text-text-3">Goal · </span>
          {b.goal}
          {b.finished && <span className="text-success"> · finished: {b.finished}</span>}
        </div>
      )}
      <div className="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_320px]">
        <div className="min-h-0 overflow-y-auto p-3">
          {error && <div className="p-3 text-danger">{error}</div>}
          {b && b.items.length === 0 && (
            <div className="p-3 text-text-3">
              No work planned yet. Start an orchestration with{" "}
              <span className="font-mono text-text-2">director orchestrate run --goal "…"</span>.
            </div>
          )}
          {b &&
            workTree(b.items).map(({ item, depth }) => (
              <ItemRow
                key={item.id}
                item={item}
                depth={depth}
                workers={b.workers.filter((w) => w.item === item.id)}
                busy={busy}
                onApprove={() => act(client.workItem(project.id, item.id, "approve"))}
                onCancel={() => act(client.workItem(project.id, item.id, "cancel"))}
              />
            ))}
        </div>
        <aside className="flex min-h-0 flex-col border-l border-line">
          <div className="px-4 pb-1 pt-3 text-[11px] font-medium uppercase tracking-wide text-text-3">Messages</div>
          <div className="max-h-[45%] min-h-0 overflow-y-auto px-4">
            {b?.messages.length === 0 && <div className="text-[12px] text-text-3">None yet.</div>}
            {b?.messages
              .slice()
              .reverse()
              .map((m) => (
                <div key={m.id} className="py-1.5 text-[12px]">
                  <div className="font-mono text-[11px] text-text-3">
                    {m.from} → {m.to} · {m.kind} · {ago(m.at)}
                  </div>
                  <div className="line-clamp-3 whitespace-pre-wrap text-text-2">{m.body}</div>
                </div>
              ))}
          </div>
          <div className="px-4 pb-1 pt-3 text-[11px] font-medium uppercase tracking-wide text-text-3">Events</div>
          <div className="min-h-0 flex-1 overflow-y-auto px-4 pb-3">
            {b?.events
              .slice()
              .reverse()
              .map((e) => <EventLine key={e.seq} e={e} />)}
          </div>
          <div className="flex gap-2 border-t border-line p-3">
            <Input
              value={message}
              onChange={(e) => setMessage(e.target.value)}
              placeholder="Tell the Orchestrator"
              aria-label="Message to the Orchestrator"
              onKeyDown={(e) => {
                if (e.key === "Enter" && message.trim() && !busy) {
                  act(client.orchestratorSay(project.id, message.trim()).then(() => setMessage("")));
                }
              }}
            />
            <Button
              variant="ghost"
              size="sm"
              aria-label="Send"
              disabled={!message.trim() || busy}
              onClick={() => act(client.orchestratorSay(project.id, message.trim()).then(() => setMessage("")))}
            >
              <Send />
            </Button>
          </div>
        </aside>
      </div>
    </div>
  );
}

/** Where workers run: this computer and the user's connected machines. */
function Places({
  settings,
  hosts,
  busy,
  onChange,
}: {
  settings: OrchestratorSettings;
  hosts: string[];
  busy: boolean;
  onChange: (machines: string[], here: boolean) => void;
}) {
  // A machine that was disconnected since is shown, so it can be turned off.
  const names = [...new Set([...hosts, ...settings.machines])];
  const chip = (name: string | null, on: boolean) => {
    const next = togglePlace(settings, name);
    return (
      <button
        key={name ?? ""}
        type="button"
        aria-pressed={on}
        disabled={busy || !next}
        title={next ? undefined : "Workers need at least one place"}
        onClick={() => next && onChange(next.machines, next.work_here)}
        className={`rounded-full border px-2.5 py-0.5 text-[12px] disabled:cursor-default ${on ? "border-line bg-surface-2 text-text-1" : "border-line text-text-3 hover:text-text-2"}`}
      >
        {name ?? "This computer"}
      </button>
    );
  };
  return (
    <div className="flex flex-wrap items-center gap-2 border-b border-line px-5 py-2">
      <span className="text-[12px] text-text-3">Workers run on</span>
      {chip(null, settings.work_here)}
      {names.map((n) => chip(n, settings.machines.includes(n)))}
      {settings.machines.length > 0 && (
        <span className="text-[12px] text-text-3">
          They get the project's files. Model keys stay on this computer.
        </span>
      )}
    </div>
  );
}

function ItemRow({
  item,
  depth,
  workers,
  busy,
  onApprove,
  onCancel,
}: {
  item: WorkItem;
  depth: number;
  workers: WorkerRow[];
  busy: boolean;
  onApprove: () => void;
  onCancel: () => void;
}) {
  const look = workLook(item.status);
  const cancellable = ["pending", "running", "awaiting_approval"].includes(item.status);
  return (
    <div className="group rounded-[12px] px-3 py-2.5 hover:bg-surface-2" style={{ marginLeft: depth * 20 }}>
      <div className="flex items-center gap-2">
        {depth > 0 && <CornerDownRight className="size-3.5 shrink-0 text-text-3" />}
        {item.status === "running" ? <PixelGlyph tone={look.tone} size={11} /> : <LiveDot tone={look.tone} />}
        <span className="font-mono text-[11px] text-text-3">{item.id}</span>
        <span className="line-clamp-1 flex-1 text-text-1">{item.title}</span>
        <span className="shrink-0 text-[11px] text-text-2">{look.label}</span>
        {item.status === "awaiting_approval" && (
          <Button size="sm" variant="default" disabled={busy} onClick={onApprove}>
            <Check /> Approve
          </Button>
        )}
        {cancellable && (
          <Button
            size="sm"
            variant="ghost"
            className="opacity-0 group-hover:opacity-100"
            disabled={busy}
            onClick={onCancel}
            aria-label={`Cancel ${item.id}`}
          >
            <X />
          </Button>
        )}
      </div>
      <div className="mt-0.5 line-clamp-2 pl-5 text-[12px] text-text-3">{item.objective}</div>
      <div className="mt-1 flex flex-wrap gap-x-3 pl-5 font-mono text-[11px] text-text-3">
        <span>by {item.created_by}</span>
        {item.depends_on.length > 0 && <span>after {item.depends_on.join(", ")}</span>}
        <span>
          {item.attempts} attempt{item.attempts === 1 ? "" : "s"}
        </span>
        {item.version && <span>version {item.version.slice(0, 12)}</span>}
        <span>{ago(item.updated_at)}</span>
      </div>
      {item.note && item.status !== "integrated" && (
        <div
          className={`mt-1 line-clamp-2 pl-5 text-[12px] ${look.tone === "danger" ? "text-danger" : look.tone === "warning" ? "text-warning" : "text-text-3"}`}
        >
          {item.note}
        </div>
      )}
      {workers.map((w) => (
        <div key={w.id} className="mt-1 flex items-center gap-2 pl-5 font-mono text-[11px] text-text-3">
          <span className="shrink-0 text-text-2">{w.id}</span>
          <span className="shrink-0">{w.status.replaceAll("_", " ")}</span>
          {w.machine && <span className="shrink-0">on {w.machine}</span>}
          {w.summary && <span className="line-clamp-1 font-sans">{w.summary}</span>}
        </div>
      ))}
    </div>
  );
}

function EventLine({ e }: { e: BoardEvent }) {
  const tone =
    e.kind === "policy_violation" || e.kind === "task_failed" || e.kind === "integration_rejected"
      ? "danger"
      : e.kind === "conflict" || e.kind === "escalation" || e.kind === "deadlock" || e.kind === "outside_change" || e.kind === "machine_failed"
        ? "warning"
        : e.kind === "task_completed"
          ? "success"
          : "idle";
  return (
    <div className="flex items-center gap-2 py-0.5 text-[12px]">
      <LiveDot tone={tone} />
      <span className="text-text-2">{e.kind.replaceAll("_", " ")}</span>
      {e.item && <span className="font-mono text-[11px] text-text-3">{e.item}</span>}
      <span className="ml-auto shrink-0 font-mono text-[11px] text-text-3">{ago(e.at)}</span>
    </div>
  );
}
