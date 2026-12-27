import { ChevronDown, ChevronRight, CornerDownLeft, CornerDownRight, Pause, Play, Plus, Power, Settings2, Target, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Field, Lines, Shell, linesOf, useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DropdownMenuItem } from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import { WorkerField, firstThinker } from "@/components/worker";
import { remember, useKnown } from "@/components/who";
import type { BoardEvent, BoardMessage, OctopusEvent, Launcher, OrchestratorBoard, WorkItem, WorkerRow } from "@/lib/api";
import { type Tone, ago, endOf, togglePlace, workLook, workTree } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { workerName } from "@/lib/how";
import { runLines } from "@/lib/run";
import { askedNow, byGoal, goalOpen, talkOf } from "@/lib/team";
import { cn } from "@/lib/utils";
import { type Frame, TileFrame, useFault, useGrid } from "@/views/tile";
import { WorkDialog } from "@/views/work";

/** The Orchestrator (spec §45, §50), one of the agents on the grid: it plans
 *  the goal, and its workers change isolated copies that Octopus
 *  integrates once they are verified. */
export function OrchestratorTile({ frame }: { frame: Frame }) {
  const g = useGrid();
  const { client, project } = g;
  const [b, setB] = useState<OrchestratorBoard | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [setting, setSetting] = useState(false);
  /** The next words are another goal, although this one is not finished. */
  const [fresh, setFresh] = useState(false);
  const [looking, setLooking] = useState<string | null>(null);
  const [old, setOld] = useState(false);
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
  const end = b && !busy && !b.finished ? endOf(b.events) : null;
  const going = !!b && goalOpen(b);
  const talk = b ? talkOf(b.messages) : [];
  const look: { tone: Tone; verb: string } = waiting || (b && askedNow(b.messages)) || end
    ? { tone: "warning", verb: "Needs you" }
    : busy
      ? s?.paused
        ? { tone: "idle", verb: "Paused" }
        : { tone: "creating", verb: working ? `${working} working` : "Planning" }
      : { tone: "idle", verb: b?.finished ? "Finished" : "Idle" };

  const { now, earlier } = byGoal(b?.items ?? [], b?.goal_at ?? null);

  const does = (f: () => Promise<unknown>) =>
    act.run(async () => {
      await f();
      await Promise.all([load(), g.refresh()]);
    });
  const start = (goal?: string) =>
    does(async () => {
      await client.orchestratorStart(project.id, goal);
      setText("");
      setFresh(false);
    });
  const send = () => {
    const t = text.trim();
    if (!t || act.busy) return;
    if (busy || (going && !fresh && s?.model)) {
      void does(async () => {
        await client.orchestratorSay(project.id, t);
        setText("");
        // It stopped to ask: the answer wakes it, with all it knew.
        if (!busy) await client.orchestratorStart(project.id);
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
          {going && !busy && !fresh && (
            <DropdownMenuItem onSelect={() => setFresh(true)}>
              <Target /> New goal
            </DropdownMenuItem>
          )}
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
            {b?.items.length === 0 && talk.length === 0 && !end && (
              <div className="p-2 text-[12px] leading-relaxed text-text-3">
                Give it a goal. It splits the work so that no two workers change the same files, and brings in what they
                verified.
              </div>
            )}
            {b &&
              workTree(now).map(({ item, depth }) => (
                <ItemRow
                  key={item.id}
                  item={item}
                  depth={depth}
                  workers={b.workers.filter((w) => w.item === item.id)}
                  now={b.now?.[item.id]}
                  agents={agents}
                  onLook={() => setLooking(item.id)}
                />
              ))}
            {b && earlier.length > 0 && (
              <button
                type="button"
                aria-expanded={old}
                onClick={() => setOld(!old)}
                className="flex items-center gap-1 px-2 py-1.5 text-[11px] text-text-3 outline-none hover:text-text-1 focus-visible:text-text-1"
              >
                {old ? <ChevronDown className="size-3" /> : <ChevronRight className="size-3" />}
                Work of earlier goals
                <span className="font-mono">{earlier.length}</span>
              </button>
            )}
            {b &&
              old &&
              workTree(earlier).map(({ item, depth }) => (
                <ItemRow
                  key={item.id}
                  item={item}
                  depth={depth}
                  workers={b.workers.filter((w) => w.item === item.id)}
                  agents={agents}
                  onLook={() => setLooking(item.id)}
                />
              ))}
            {b && !busy && open && (
              <Button size="sm" className="m-1.5" disabled={act.busy} onClick={() => void start()}>
                <Play /> Go on with this work
              </Button>
            )}
            <Talk all={talk} />
          </div>
          <aside className="hidden min-h-0 w-72 shrink-0 overflow-y-auto border-l border-line px-3 py-2 @2xl:block">
            {b?.messages
              .filter((m) => !talk.includes(m))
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
              placeholder={busy ? "Tell it something" : going && !fresh ? "Answer it, or say what to do next" : "A goal for the team"}
              aria-label={busy || (going && !fresh) ? "Tell the Orchestrator" : "Goal for the Orchestrator"}
            />
            <Button type="submit" size="icon" variant="ghost" aria-label="Send" disabled={!b || !text.trim() || act.busy}>
              <CornerDownLeft />
            </Button>
          </div>
        </form>
      </div>
      {looking && (
        <WorkDialog
          client={client}
          project={project.id}
          id={looking}
          agents={agents}
          onClose={() => setLooking(null)}
          onDone={async (goOn) => {
            // Nobody would bring it in or do it again otherwise.
            if (goOn && !b?.run) await client.orchestratorStart(project.id);
            await Promise.all([load(), g.refresh()]);
          }}
        />
      )}
      {setting && b && (
        <SettingsDialog
          board={b}
          goal={busy || (going && !fresh) ? "" : text.trim()}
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
  const [chosen, setModel] = useState(s.model);
  const model = chosen ?? firstThinker(known);
  const [worker, setWorker] = useState(s.worker_model ?? "");
  const [others, setOthers] = useState(s.other_workers);
  const [most, setMost] = useState(String(s.max_workers));
  const [ask, setAsk] = useState(s.require_approval);
  const [checks, setChecks] = useState(s.integration_checks.join("\n"));
  const [allowed, setAllowed] = useState(s.allowed_checks.join("\n"));
  const [places, setPlaces] = useState({ machines: s.machines, work_here: s.work_here });
  const [hosts, setHosts] = useState<string[]>([]);
  const { busy, error, run } = useRequest();
  // Set up for the first time: what the project itself says it is tested
  // with, for the user to keep or change.
  const first = !s.model && !s.allowed_checks.length && !s.integration_checks.length;
  useEffect(() => {
    if (!first) return;
    let gone = false;
    client.foundChecks(project.id).then(
      (c) => !gone && setAllowed((now) => now || c.join("\n")),
      // It is only a proposal.
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [client, project.id, first]);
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
          if (!model.startsWith("agent/")) remember(model);
          onSaved(goal);
        })
      }
    >
      <WorkerField
        client={client}
        known={known}
        label="Who plans"
        plans
        value={model}
        onChange={setModel}
        hint="It only reads the project. An agent works with its own login, without a key."
      />
      <WorkerField
        client={client}
        known={known}
        label="Who does the work"
        none="Who plans does the work too"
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
        hint="One command a line. It cannot run others. Without any, you look at each result before it is brought in."
      />
      <label className="flex items-center gap-2 text-text-1">
        <input type="checkbox" checked={ask} onChange={(e) => setAsk(e.target.checked)} />
        Ask me before work is brought in
      </label>
    </Shell>
  );
}

function ItemRow({
  item,
  depth,
  workers,
  now,
  agents,
  onLook,
}: {
  item: WorkItem;
  depth: number;
  workers: WorkerRow[];
  /** What its worker did last. */
  now?: OctopusEvent[];
  agents: Launcher[];
  onLook: () => void;
}) {
  const look = workLook(item.status);
  const last = workers.at(-1);
  const touches = item.touches ?? [];
  const beside = item.beside ?? [];
  const step = item.status === "running" ? runLines(now ?? []).at(-1) : undefined;
  return (
    <button
      type="button"
      onClick={onLook}
      className="block w-full rounded-[8px] px-2 py-1.5 text-left outline-none hover:bg-surface-2 focus-visible:ring-2 focus-visible:ring-info/60"
      // The indent shows whose part it is.
      style={{ paddingLeft: 8 + Math.min(depth, 4) * 12 }}
    >
      <span className="flex items-center gap-2 text-[12px]">
        {depth > 0 && <CornerDownRight className="size-3 shrink-0 text-text-3" />}
        {item.status === "running" ? <PixelGlyph tone={look.tone} size={10} /> : <LiveDot tone={look.tone} />}
        <span className="min-w-0 flex-1 truncate text-text-1">{item.title}</span>
        <span className={cn("shrink-0 text-[11px]", item.status === "awaiting_approval" ? "text-warning" : "text-text-3")}>
          {look.label}
        </span>
      </span>
      <span className="block truncate pl-3.5 text-[11px] text-text-3">
        {last?.who && `${workerName(last.who, agents)} · `}
        {last?.machine && `on ${last.machine} · `}
        {touches.length > 0 && <span className="font-mono">{touches.join(", ")}</span>}
        {item.redone > 0 && ` · done again${beside.length ? ` after ${beside.join(", ")} landed` : ""}`}
      </span>
      {step && <span className="block truncate pl-3.5 text-[11px] text-text-2">{step.text}</span>}
      {item.note && !step && item.status !== "integrated" && (
        <span
          className={cn(
            "line-clamp-2 pl-3.5 text-[11px]",
            look.tone === "danger" ? "text-danger" : look.tone === "warning" ? "text-warning" : "text-text-3",
          )}
        >
          {item.note}
        </span>
      )}
    </button>
  );
}

/** What the user and the Orchestrator, or RSI, said, the newest at the end. */
export function Talk({
  all,
  label = "Conversation with the Orchestrator",
}: {
  all: Pick<BoardMessage, "id" | "at" | "from" | "kind" | "body">[];
  label?: string;
}) {
  const end = useRef<HTMLDivElement>(null);
  const last = all.at(-1)?.id;
  useEffect(() => {
    if (last !== undefined) end.current?.scrollIntoView({ block: "nearest" });
  }, [last]);
  if (!all.length) return null;
  return (
    <div role="log" aria-label={label} className="mt-1.5 space-y-2 border-t border-line px-2 pt-2.5">
      {all.slice(-40).map((m) => (
        <div
          key={m.id}
          title={ago(m.at)}
          className={cn(
            "w-fit max-w-[92%] whitespace-pre-wrap break-words text-[12px] leading-relaxed",
            m.from === "user"
              ? "ml-auto rounded-[12px] bg-surface-3 px-2.5 py-1.5 text-text-1"
              : m.kind === "escalation"
                ? "text-warning"
                : "text-text-1",
          )}
        >
          {m.body}
        </div>
      ))}
      <div ref={end} />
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
    case "model_failed":
      return `${text(d.why)}${typeof d.again_in_seconds === "number" ? ", asked again soon" : ""}`;
    case "redone":
      return `done again, ${text(d.beside) || "other work"} landed first`;
    default:
      return e.kind.replaceAll("_", " ");
  }
}

const BAD = ["policy_violation", "task_failed", "integration_rejected"];
const LOOK = ["model_failed", "conflict", "escalation", "deadlock", "outside_change", "machine_failed"];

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
