import { Check, CornerDownLeft, CornerDownRight, Pause, Play, Plus, Power, Settings2, X } from "lucide-react";
import { useCallback, useState } from "react";
import { Field, Lines, Shell, linesOf, useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DropdownMenuItem } from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import { HowFields } from "@/components/how";
import { type Known, WhoField, remember, useKnown } from "@/components/who";
import type { BoardEvent, Client, Launcher, OrchestratorBoard, WorkItem, WorkerRow } from "@/lib/api";
import { type Tone, ago, endOf, togglePlace, workLook, workTree } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { workerLine, workerName, workerOf } from "@/lib/how";
import { type Frame, TileFrame, useFault, useGrid } from "@/views/tile";

/** The Orchestrator (spec §45, §50), one of the agents on the grid: it plans
 *  the goal, and its workers change isolated copies that Director
 *  integrates once they are verified. */
export function OrchestratorTile({ frame }: { frame: Frame }) {
  const g = useGrid();
  const { client, project } = g;
  const [b, setB] = useState<OrchestratorBoard | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [setting, setSetting] = useState(false);
  const act = useRequest();
  const { agents } = useKnown(client);
  const fault = useFault("orchestrator");

  const load = useCallback(async () => {
    try {
      const v = await client.orchestrator(project.id);
      setB((old) => same(old, v));
      setError(null);
    } catch (e) {
      setError((e as Error).message);
    }
  }, [client, project.id]);
  usePoll(load, 2000);

  const bad = act.error ?? error ?? fault;
  const s = b?.settings;
  const working = b?.items.filter((i) => i.status === "running").length ?? 0;
  const waiting = b?.items.filter((i) => i.status === "awaiting_approval").length ?? 0;
  const open = b?.items.some((i) => ["pending", "running", "awaiting_approval", "approved"].includes(i.status)) ?? false;
  const busy = !!b?.run || working > 0;
  const look: { tone: Tone; verb: string } = waiting
    ? { tone: "warning", verb: "Needs you" }
    : busy
      ? s?.paused
        ? { tone: "idle", verb: "Paused" }
        : { tone: "creating", verb: working ? `${working} working` : "Planning" }
      : { tone: "idle", verb: b?.finished ? "Finished" : "Idle" };

  const end = b && !busy && !b.finished ? endOf(b.events) : null;

  const does = (f: () => Promise<unknown>) =>
    act.run(async () => {
      await f();
      await Promise.all([load(), g.refresh()]);
    });
  const start = (goal?: string) =>
    does(async () => {
      await client.orchestratorStart(project.id, goal);
      setText("");
    });
  const send = () => {
    const t = text.trim();
    if (!t || act.busy) return;
    if (busy) {
      void does(async () => {
        await client.orchestratorSay(project.id, t);
        setText("");
      });
    } else if (s?.model) void start(t);
    // It needs a model first; the goal stays until there is one.
    else setSetting(true);
  };

  return (
    <TileFrame
      frame={frame}
      tone={look.tone}
      title="Orchestrator"
      verb={look.verb}
      actions={
        s && busy ? (
          <IconButton
            label={s.paused ? "Resume" : "Pause: workers finish, no new ones start"}
            disabled={act.busy}
            onClick={() => void does(() => client.orchestratorControl(project.id, s.paused ? "resume" : "pause"))}
          >
            {s.paused ? <Play /> : <Pause />}
          </IconButton>
        ) : undefined
      }
      menu={
        <>
          <DropdownMenuItem onSelect={() => setSetting(true)}>
            <Settings2 /> Settings
          </DropdownMenuItem>
          {s?.enabled && (
            <DropdownMenuItem onSelect={() => void does(() => client.orchestratorControl(project.id, "disable"))}>
              <Power /> Turn off
            </DropdownMenuItem>
          )}
        </>
      }
    >
      <div className="@container flex h-full flex-col">
        {b?.goal && (
          <div className="shrink-0 border-b border-line px-3 py-1.5 text-[12px] text-text-1">
            <span className="line-clamp-2">{b.goal}</span>
            {b.finished && <span className="line-clamp-2 text-success">{b.finished}</span>}
            {end && (
              <span className="line-clamp-2 text-warning" title={end.why}>
                {end.why}
              </span>
            )}
          </div>
        )}
        <div className="flex min-h-0 flex-1">
          <div className="min-h-0 min-w-0 flex-1 overflow-y-auto p-1.5">
            {end?.said && <div className="whitespace-pre-wrap p-2 text-[12px] leading-relaxed text-text-1">{end.said}</div>}
            {b?.items.length === 0 && !end && (
              <div className="p-2 text-[12px] leading-relaxed text-text-3">
                Give it a goal. It splits the work so that no two workers change the same files, and brings in what they
                verified.
              </div>
            )}
            {b &&
              workTree(b.items).map(({ item, depth }) => (
                <ItemRow
                  key={item.id}
                  item={item}
                  depth={depth}
                  workers={b.workers.filter((w) => w.item === item.id)}
                  agents={agents}
                  busy={act.busy}
                  onApprove={() => void does(() => client.workItem(project.id, item.id, "approve"))}
                  onCancel={() => void does(() => client.workItem(project.id, item.id, "cancel"))}
                />
              ))}
            {b && !busy && open && (
              <Button size="sm" className="m-1.5" disabled={act.busy} onClick={() => void start()}>
                <Play /> Go on with this work
              </Button>
            )}
          </div>
          <aside className="hidden min-h-0 w-72 shrink-0 overflow-y-auto border-l border-line px-3 py-2 @2xl:block">
            {b?.messages
              .slice(-30)
              .reverse()
              .map((m) => (
                <div key={m.id} className="py-1 text-[12px]">
                  <div className="font-mono text-[11px] text-text-3">
                    {m.from} to {m.to} · {ago(m.at)}
                  </div>
                  <div className="line-clamp-3 whitespace-pre-wrap text-text-2">{m.body}</div>
                </div>
              ))}
            {b?.events
              .slice(-60)
              .reverse()
              .map((e) => <EventLine key={e.seq} e={e} />)}
          </aside>
        </div>
        <form
          className="shrink-0 border-t border-line p-2"
          onSubmit={(e) => {
            e.preventDefault();
            send();
          }}
        >
          {bad && (
            <div role="alert" className="mb-1.5 line-clamp-3 text-[12px] text-danger">
              {bad}
            </div>
          )}
          <div className="flex gap-1.5">
            <Input
              value={text}
              onChange={(e) => setText(e.target.value)}
              placeholder={busy ? "Tell it something" : "A goal for the team"}
              aria-label={busy ? "Tell the Orchestrator" : "Goal for the Orchestrator"}
            />
            <Button type="submit" size="icon" variant="ghost" aria-label="Send" disabled={!b || !text.trim() || act.busy}>
              <CornerDownLeft />
            </Button>
          </div>
        </form>
      </div>
      {setting && b && (
        <SettingsDialog
          board={b}
          goal={busy ? "" : text.trim()}
          onClose={() => setSetting(false)}
          onSaved={(goal) => {
            setSetting(false);
            if (goal) void start(goal);
            else void load();
          }}
        />
      )}
    </TileFrame>
  );
}

/** Who plans, who works and where, and what has to pass. */
function SettingsDialog({
  board,
  goal,
  onClose,
  onSaved,
}: {
  board: OrchestratorBoard;
  /** Typed before there was a model; it starts once this is saved. */
  goal: string;
  onClose: () => void;
  onSaved: (goal: string) => void;
}) {
  const { client, project } = useGrid();
  const known = useKnown(client);
  const s = board.settings;
  const [model, setModel] = useState(s.model ?? "");
  const [worker, setWorker] = useState(s.worker_model ?? "");
  const [others, setOthers] = useState(s.other_workers);
  const [most, setMost] = useState(String(s.max_workers));
  const [ask, setAsk] = useState(s.require_approval);
  const [checks, setChecks] = useState(s.integration_checks.join("\n"));
  const [allowed, setAllowed] = useState(s.allowed_checks.join("\n"));
  const [places, setPlaces] = useState({ machines: s.machines, work_here: s.work_here });
  const [hosts, setHosts] = useState<string[]>([]);
  const { busy, error, run } = useRequest();
  usePoll(
    useCallback(() => client.hosts().then((h) => setHosts(h.hosts.map((x) => x.name))), [client]),
    60_000,
  );
  // A machine that was disconnected since is shown, so it can be turned off.
  const names = [...new Set([...hosts, ...s.machines])];
  const n = Number(most);
  const right = Number.isInteger(n) && n >= 1 && n <= 16;
  return (
    <Shell
      title="Orchestrator"
      text="It plans and supervises. Workers write the code, each in its own copy of the project."
      action={goal ? "Save and start" : "Save"}
      busy={busy}
      disabled={!model.includes("/") || !right}
      error={error}
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          await client.orchestratorSet(project.id, {
            model,
            worker_model: worker,
            other_workers: [...new Set(others.filter((o) => o && o !== worker))],
            max_workers: n,
            require_approval: ask,
            checks: linesOf(checks),
            allowed_checks: linesOf(allowed),
          });
          if (places.work_here !== s.work_here || places.machines.join() !== s.machines.join()) {
            await client.workerMachines(project.id, places.machines, places.work_here);
          }
          remember(model);
          onSaved(goal);
        })
      }
    >
      <WhoField label="Model that plans" known={known} agents={false} value={model} onChange={setModel} />
      <WorkerField
        client={client}
        known={known}
        label="Who does the work"
        none="The model that plans"
        value={worker}
        onChange={setWorker}
      />
      <fieldset>
        <legend className="mb-1 text-[12px] text-text-2">It may also give work to</legend>
        {others.map((o, i) => (
          // Two rows may be alike while they are chosen.
          <div key={i} className="mb-1.5 flex items-start gap-1">
            <WorkerField
              client={client}
              known={known}
              label={`Other worker ${i + 1}`}
              bare
              value={o}
              onChange={(v) => setOthers(others.map((x, n) => (n === i ? v : x)))}
            />
            <IconButton label={`Without other worker ${i + 1}`} onClick={() => setOthers(others.filter((_, n) => n !== i))}>
              <X />
            </IconButton>
          </div>
        ))}
        {others.length < 8 && (
          <Button type="button" size="sm" variant="ghost" onClick={() => setOthers([...others, ""])}>
            <Plus /> Another worker
          </Button>
        )}
        <div className="mt-1 text-[11px] text-text-3">
          It chooses who suits a piece of work. An agent works with its own login, on this computer only.
        </div>
      </fieldset>
      <Field
        label="Workers at the same time"
        type="number"
        min={1}
        max={16}
        value={most}
        onChange={(e) => setMost(e.target.value)}
      />
      {names.length > 0 && (
        <fieldset>
          <legend className="mb-1 text-[12px] text-text-2">Workers run on</legend>
          {[null, ...names].map((name) => {
            const on = name === null ? places.work_here : places.machines.includes(name);
            const next = togglePlace(places, name);
            return (
              <label key={name ?? ""} className="flex items-center gap-2 py-0.5 text-text-1">
                <input type="checkbox" checked={on} disabled={!next} onChange={() => next && setPlaces(next)} />
                {name ?? "This computer"}
              </label>
            );
          })}
          <div className="mt-1 text-[11px] text-text-3">
            Machines get the project's files. Model keys stay on this computer.
          </div>
        </fieldset>
      )}
      <Lines
        label="Checks before work is brought in"
        value={checks}
        onChange={setChecks}
        placeholder="cargo test"
        hint="One command a line."
      />
      <Lines
        label="Checks it may give its workers"
        value={allowed}
        onChange={setAllowed}
        placeholder="npm test"
        hint="One command a line. It cannot run others."
      />
      <label className="flex items-center gap-2 text-text-1">
        <input type="checkbox" checked={ask} onChange={(e) => setAsk(e.target.checked)} />
        Ask me before work is brought in
      </label>
    </Shell>
  );
}

/** A model or an agent of this computer, and how the agent works. */
function WorkerField({
  client,
  known,
  label,
  value,
  onChange,
  none,
  bare,
}: {
  client: Client;
  known: Known;
  label: string;
  value: string;
  onChange: (line: string) => void;
  none?: string;
  bare?: boolean;
}) {
  const { who, how } = workerOf(value);
  // Only agents that work without somebody at their terminal.
  const able = { ...known, agents: known.agents.filter((a) => a.runs) };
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

function ItemRow({
  item,
  depth,
  workers,
  agents,
  busy,
  onApprove,
  onCancel,
}: {
  item: WorkItem;
  depth: number;
  workers: WorkerRow[];
  agents: Launcher[];
  busy: boolean;
  onApprove: () => void;
  onCancel: () => void;
}) {
  const look = workLook(item.status);
  const last = workers.at(-1);
  const stops = ["pending", "running", "awaiting_approval"].includes(item.status);
  const touches = item.touches ?? [];
  const beside = item.beside ?? [];
  return (
    <div className="group rounded-[8px] px-2 py-1.5 hover:bg-surface-2" style={{ marginLeft: Math.min(depth, 4) * 12 }}>
      <div className="flex items-center gap-2 text-[12px]">
        {depth > 0 && <CornerDownRight className="size-3 shrink-0 text-text-3" />}
        {item.status === "running" ? <PixelGlyph tone={look.tone} size={10} /> : <LiveDot tone={look.tone} />}
        <span className="min-w-0 flex-1 truncate text-text-1" title={item.objective}>
          {item.title}
        </span>
        <span className="shrink-0 text-[11px] text-text-3">{look.label}</span>
        {item.status === "awaiting_approval" && (
          <Button size="sm" variant="default" className="h-6" disabled={busy} onClick={onApprove}>
            <Check /> Approve
          </Button>
        )}
        {stops && (
          <button
            type="button"
            aria-label={`Cancel ${item.title}`}
            disabled={busy}
            onClick={onCancel}
            className="rounded-full p-0.5 text-text-3 opacity-0 outline-none hover:text-text-1 focus-visible:opacity-100 group-hover:opacity-100"
          >
            <X className="size-3" />
          </button>
        )}
      </div>
      <div className="truncate pl-3.5 text-[11px] text-text-3">
        {last?.who && `${workerName(last.who, agents)} · `}
        {last?.machine && `on ${last.machine} · `}
        {touches.length > 0 && <span className="font-mono">{touches.join(", ")}</span>}
        {item.redone > 0 && ` · done again${beside.length ? ` after ${beside.join(", ")} landed` : ""}`}
      </div>
      {item.note && item.status !== "integrated" && (
        <div
          className={`line-clamp-2 pl-3.5 text-[11px] ${look.tone === "danger" ? "text-danger" : look.tone === "warning" ? "text-warning" : "text-text-3"}`}
        >
          {item.note}
        </div>
      )}
    </div>
  );
}

/** What an event says where its name alone does not. */
function said(e: BoardEvent): string {
  const d = e.detail ?? {};
  const text = (v: unknown) => (Array.isArray(v) ? v.join(", ") : typeof v === "string" ? v : "");
  switch (e.kind) {
    case "held":
      return `waits for ${text(d.until)}: both change ${text(d.path)}`;
    case "redone":
      return `done again, ${text(d.beside) || "other work"} landed first`;
    default:
      return e.kind.replaceAll("_", " ");
  }
}

const BAD = ["policy_violation", "task_failed", "integration_rejected"];
const LOOK = ["conflict", "escalation", "deadlock", "outside_change", "machine_failed"];

function EventLine({ e }: { e: BoardEvent }) {
  const tone: Tone = BAD.includes(e.kind)
    ? "danger"
    : LOOK.includes(e.kind)
      ? "warning"
      : e.kind === "task_completed"
        ? "success"
        : "idle";
  return (
    <div className="flex items-center gap-2 py-0.5 text-[11px]">
      <LiveDot tone={tone} />
      <span className="min-w-0 truncate text-text-2" title={said(e)}>
        {e.item && <span className="font-mono text-text-3">{e.item} </span>}
        {said(e)}
      </span>
      <span className="ml-auto shrink-0 font-mono text-text-3">{ago(e.at)}</span>
    </div>
  );
}
