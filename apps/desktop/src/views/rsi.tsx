import { CornerDownLeft, Infinity as Endless, Pause, Pencil, Play, Power, Settings2, Square, X } from "lucide-react";
import { useCallback, useState } from "react";
import { Field, Lines, Segments, Shell, linesOf, useRequest } from "@/components/form";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DropdownMenuItem } from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import { WorkerField, firstThinker } from "@/components/worker";
import { remember, useKnown } from "@/components/who";
import type { RsiCandidate, RsiConfig, RsiGoal, RsiState } from "@/lib/api";
import { type Tone, ago } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { atIt, candidateTone, candidateWord, goalLook, isKept, isOver, lasting, measured, verdictLine } from "@/lib/rsi";
import { CandidateDialog } from "@/views/candidate";
import { Talk } from "@/views/orchestrator";
import { type Frame, TileFrame, useFault, useGrid } from "@/views/tile";

/** RSI (spec §47–50), one of the agents on the grid: it tries to better one
 *  measured thing. A kept candidate reaches the project only when applied
 *  here, after Octopus measured it again. */
export function RsiTile({ frame }: { frame: Frame }) {
  const g = useGrid();
  const { client, project } = g;
  const [r, setR] = useState<RsiState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [setting, setSetting] = useState(false);
  const [looking, setLooking] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [editing, setEditing] = useState(false);
  const act = useRequest();
  const fault = useFault("rsi");

  const load = useCallback(async () => {
    try {
      const v = await client.rsi(project.id);
      setR((old) => same(old, v));
      setError(null);
    } catch (e) {
      setError((e as Error).message);
    }
  }, [client, project.id]);
  usePoll(load, 3000);

  /** Does it, looks again, and says `told` of what came back. */
  const does = <T,>(f: () => Promise<T>, told?: (v: T) => string) =>
    void act.run(async () => {
      setNote(null);
      const v = await f();
      if (told) setNote(told(v));
      await Promise.all([load(), g.refresh()]);
    });

  const c = r?.config;
  const goal = r?.goal ?? null;
  const now = g.runs.find((x) => x.what === "rsi" && x.status === "running");
  const ways = r?.candidates.filter((k) => k.kind === "strategy" && k.status === "proposed") ?? [];
  const tried = r?.candidates.filter((k) => k.kind !== "strategy") ?? [];
  const wait = tried.filter((k) => isKept(k.status)).length;
  const last = r?.cycles[0];
  const ended =
    !goal && !r?.running && last?.ended_at ? `Last cycle ended ${ago(last.ended_at)}: ${last.stop ?? "stopped"}` : null;
  const bad = act.error ?? error ?? fault;
  const look: { tone: Tone; verb: string } = goal && !isOver(goal)
    ? goalLook(goal)
    : r?.running
    ? { tone: "thinking", verb: "Trying" }
    : wait
      ? { tone: "warning", verb: `${wait} to apply` }
      : { tone: "idle", verb: !r ? "" : c ? (c.enabled ? "Idle" : "Off") : "Not set up" };

  /** Starts a goal, or tells it something while it is at one. */
  const send = () => {
    const t = text.trim();
    if (act.busy || (goal && !t)) return;
    does(async () => {
      await client.rsiGoal(project.id, { act: goal ? "say" : "start", text: t });
      setText("");
    });
  };

  return (
    <TileFrame
      frame={frame}
      tone={look.tone}
      title="RSI"
      verb={look.verb}
      actions={
        c?.enabled && !r?.running && !(goal && atIt(goal)) ? (
          <>
            <IconButton
              label="Persistent mode: it keeps at a goal by itself for up to 24 hours. This can use much more of your plan."
              aria-pressed={c.persistent}
              className={c.persistent ? "bg-surface-3 text-text-1" : undefined}
              disabled={act.busy}
              onClick={() => does(() => client.rsiGoal(project.id, { act: "mode", on: !c.persistent }))}
            >
              <Endless />
            </IconButton>
            {!c.persistent && (!goal || isOver(goal)) && (
              <Button
                size="sm"
                className="h-6"
                disabled={act.busy || !c.model || !!r?.valid}
                onClick={() => does(() => client.rsiRun(project.id))}
              >
                <Play /> Run a cycle
              </Button>
            )}
          </>
        ) : now && !goal ? (
          <Button
            size="sm"
            variant="ghost"
            className="h-6"
            disabled={act.busy}
            onClick={() => does(() => client.cancelRun(project.id, now.id))}
          >
            <Square /> Stop
          </Button>
        ) : undefined
      }
      menu={
        c ? (
          <>
            <DropdownMenuItem onSelect={() => setSetting(true)}>
              <Settings2 /> Settings
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => does(() => client.rsiControl(project.id, c.enabled ? "disable" : "enable"))}>
              <Power /> {c.enabled ? "Turn off" : "Turn on"}
            </DropdownMenuItem>
          </>
        ) : undefined
      }
    >
      <div className="@container flex h-full flex-col text-[12px]">
        {(bad ?? note ?? r?.valid) && (
          <div
            role="status"
            className={`shrink-0 border-b border-line px-3 py-1.5 ${bad ? "text-danger" : note ? "text-text-2" : "text-warning"}`}
          >
            {bad ?? note ?? r?.valid}
          </div>
        )}
        {r && !c && (
          <div className="p-3">
            <p className="leading-relaxed text-text-3">
              It betters one thing you can measure, by experiments in copies of the project. Nothing changes until you
              apply it.
            </p>
            <Button size="sm" className="mt-2.5" onClick={() => setSetting(true)}>
              Set it up
            </Button>
          </div>
        )}
        {goal && (
          <GoalRow
            goal={goal}
            busy={act.busy}
            onAct={(a) => does(() => client.rsiGoal(project.id, { act: a }))}
            onEdit={() => setEditing(true)}
          />
        )}
        {c && (
          <div className="shrink-0 border-b border-line px-3 py-1.5">
            {!goal && <div className="line-clamp-2 text-text-1">{c.objective}</div>}
            <div className="flex flex-wrap gap-x-3 text-text-3">
              {c.metrics.map((m) => {
                const found = r?.baseline?.measurements.find((x) => x.metric === m.name);
                return (
                  <span key={m.name} title={m.command}>
                    {m.name}{" "}
                    <span className="font-mono text-text-2">
                      {found?.values.length ? measured(found) : "not measured"}
                    </span>
                  </span>
                );
              })}
              {r?.baseline && <span>measured {ago(r.baseline.at)}</span>}
            </div>
            {ended && (
              <div className="truncate text-text-3" title={ended}>
                {ended}
              </div>
            )}
          </div>
        )}
        <div className="flex min-h-0 flex-1">
          <div className="min-h-0 min-w-0 flex-1 overflow-y-auto p-1.5">
            {c && tried.length === 0 && (
              <div className="p-1.5 text-text-3">
                {!r?.running && last?.ended_at && r?.lessons[0] ? `Nothing was tried. ${r.lessons[0].statement}.` : "No experiment yet."}
              </div>
            )}
            {tried.map((k) => (
              <CandidateRow key={k.id} k={k} onLook={() => setLooking(k.id)} />
            ))}
            {ways.map((k) => (
              <div key={k.id} className="flex items-center gap-2 px-2 py-1.5">
                <span className="min-w-0 flex-1 truncate text-text-2" title={k.hypothesis}>
                  New way of working: {k.hypothesis.split("\n")[0]}
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={act.busy || !!r?.strategy.trial}
                  onClick={() => does(() => client.rsiStrategy(project.id, "trial", k.id))}
                >
                  Try
                </Button>
              </div>
            ))}
            {r?.strategy.trial && (
              <div className="flex items-center gap-2 px-2 py-1.5">
                <span className="min-w-0 flex-1 truncate text-text-2" title={r.strategy.trial.strategy.text}>
                  On trial: {r.strategy.trial.strategy.text}
                </span>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={act.busy}
                  onClick={() => does(() => client.rsiStrategy(project.id, "stop"))}
                >
                  End trial
                </Button>
              </div>
            )}
            {goal && (
              <Talk
                label="Conversation with RSI"
                all={goal.said.map((s, i) => ({ id: i, at: s.at, from: s.who, kind: "", body: s.text }))}
              />
            )}
          </div>
          {!!r?.lessons.length && (
            <aside className="hidden min-h-0 w-72 shrink-0 overflow-y-auto border-l border-line px-3 py-2 @2xl:block">
              <div className="pb-1 text-[11px] text-text-3">What it learned</div>
              {r.lessons.map((l, i) => (
                <div key={`${l.at}-${i}`} className="py-0.5 text-text-2">
                  <span className={l.positive ? "text-success" : "text-warning"}>{l.positive ? "+ " : "− "}</span>
                  {l.statement}
                </div>
              ))}
            </aside>
          )}
        </div>
        {c?.enabled && (c.persistent || goal) && (
          <form
            className="flex shrink-0 gap-1.5 border-t border-line p-2"
            onSubmit={(e) => {
              e.preventDefault();
              send();
            }}
          >
            <Input
              value={text}
              maxLength={4000}
              onChange={(e) => setText(e.target.value)}
              placeholder={
                goal ? (goal.state === "asks" ? "Answer it" : isOver(goal) ? "Say what to do next" : "Tell it something") : c.objective
              }
              aria-label={goal ? "Tell RSI" : "Goal for RSI"}
            />
            <Button
              type="submit"
              size="icon"
              variant="ghost"
              aria-label={goal ? "Send" : "Start"}
              disabled={act.busy || (goal ? !text.trim() : !c.model || !!r?.valid || !!r?.running)}
            >
              {goal ? <CornerDownLeft /> : <Play />}
            </Button>
          </form>
        )}
      </div>
      {editing && goal && (
        <GoalDialog
          goal={goal}
          onClose={() => setEditing(false)}
          onSaved={() => {
            setEditing(false);
            void load();
          }}
        />
      )}
      {looking && (
        <CandidateDialog
          client={client}
          project={project.id}
          id={looking}
          onClose={() => setLooking(null)}
          onApplied={async (what) => {
            setNote(`Applied: ${what}`);
            await Promise.all([load(), g.refresh()]);
          }}
        />
      )}
      {setting && (
        <SetupDialog
          config={c ?? null}
          onClose={() => setSetting(false)}
          onSaved={() => {
            setSetting(false);
            void load();
          }}
        />
      )}
    </TileFrame>
  );
}

/** The goal it is at: for how long, how long it still has, and what one
 *  can do about it. */
function GoalRow({
  goal: g,
  busy,
  onAct,
  onEdit,
}: {
  goal: RsiGoal;
  busy: boolean;
  onAct: (a: "pause" | "resume" | "clear") => void;
  onEdit: () => void;
}) {
  const over = isOver(g);
  const look = goalLook(g);
  return (
    <div className="shrink-0 border-b border-line px-3 py-1.5">
      <div className="flex items-start gap-1">
        <div className="min-w-0 flex-1">
          <div className="line-clamp-2 break-words text-text-1" title={g.objective}>
            {g.objective}
          </div>
          <div className="flex flex-wrap gap-x-3 text-text-3">
            <span>
              {look.verb} <span className="font-mono text-text-2">{lasting(g.worked)}</span>
            </span>
            {!over && (
              <span title="Time it still has, whatever happens">
                Time left <span className="font-mono text-text-2">{lasting(g.left)}</span>
              </span>
            )}
            <span>
              Cycles <span className="font-mono text-text-2">{g.rounds}</span>
            </span>
          </div>
        </div>
        {!over && (
          <IconButton
            label={atIt(g) ? "Pause" : "Resume"}
            disabled={busy}
            onClick={() => onAct(atIt(g) ? "pause" : "resume")}
          >
            {atIt(g) ? <Pause /> : <Play />}
          </IconButton>
        )}
        {!over && (
          <IconButton label="Change the goal" disabled={busy} onClick={onEdit}>
            <Pencil />
          </IconButton>
        )}
        <IconButton label="Clear the goal. What it found stays." disabled={busy} onClick={() => onAct("clear")}>
          <X />
        </IconButton>
      </div>
      {g.why && !over && (
        <div role="status" className={`line-clamp-3 break-words ${g.state === "asks" ? "text-warning" : "text-text-3"}`} title={g.why}>
          {g.why}
        </div>
      )}
    </div>
  );
}

function GoalDialog({ goal, onClose, onSaved }: { goal: RsiGoal; onClose: () => void; onSaved: () => void }) {
  const { client, project } = useGrid();
  const [text, setText] = useState(goal.objective);
  const { busy, error, run } = useRequest();
  return (
    <Shell
      title="Change the goal"
      text="It reads this at its next step. The time it has stays the same."
      action="Save"
      busy={busy}
      disabled={!text.trim() || text.trim().length > 4000}
      error={error}
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          await client.rsiGoal(project.id, { act: "edit", text: text.trim() });
          onSaved();
        })
      }
    >
      <Lines label="What it works towards" value={text} onChange={setText} hint="Say when it is done, so that it can tell." />
    </Shell>
  );
}

function CandidateRow({ k, onLook }: { k: RsiCandidate; onLook: () => void }) {
  return (
    <button
      type="button"
      onClick={onLook}
      className="flex w-full items-start gap-2 rounded-[8px] px-2 py-1.5 text-left outline-none hover:bg-surface-2 focus-visible:ring-2 focus-visible:ring-info/60"
    >
      <span className={`mt-1.5 size-1.5 shrink-0 rounded-full ${candidateTone(k.status)}`} aria-hidden />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-text-1">{k.hypothesis.split("\n")[0]}</span>
        <span className="block truncate text-[11px] text-text-3">
          {candidateWord(k.status)}
          {k.verdict ? ` · ${verdictLine(k.verdict)}` : ""}
          {k.changed.length > 0 ? ` · ${k.changed.length} file${k.changed.length === 1 ? "" : "s"}` : ""}
        </span>
      </span>
    </button>
  );
}

/** What it betters, how that is measured, and how far it may go. */
function SetupDialog({
  config: c,
  onClose,
  onSaved,
}: {
  config: RsiConfig | null;
  onClose: () => void;
  onSaved: () => void;
}) {
  const { client, project } = useGrid();
  const known = useKnown(client);
  const main = c?.metrics.find((m) => m.primary);
  const [objective, setObjective] = useState(c?.objective ?? "");
  const [chosen, setModel] = useState(c?.model ?? null);
  const model = chosen ?? firstThinker(known);
  const [measure, setMeasure] = useState(main?.command ?? "");
  const [how, setHow] = useState<"pass" | "higher" | "lower">(
    main ? (main.kind.type === "number" ? main.direction : "pass") : "higher",
  );
  const [must, setMust] = useState(
    (c?.metrics ?? [])
      .filter((m) => m.mandatory && !m.primary)
      .map((m) => m.command)
      .join("\n"),
  );
  const [protect, setProtect] = useState(c?.protected.join("\n") ?? "");
  const [tries, setTries] = useState(c ? String(c.budget.max_iterations) : "");
  const [minutes, setMinutes] = useState(c ? String(c.budget.max_minutes) : "");
  const { busy, error, run } = useRequest();
  const count = (t: string) => (t.trim() ? Number(t) : undefined);
  const right = [tries, minutes].every((t) => !t.trim() || (Number.isInteger(Number(t)) && Number(t) > 0));
  return (
    <Shell
      title="RSI"
      text="It tries changes in copies of the project, measures each, and keeps what is better. You apply what you want."
      action="Save"
      busy={busy}
      disabled={!objective.trim() || !model.includes("/") || !measure.trim() || !right}
      error={error}
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          await client.rsiSetup(project.id, {
            objective: objective.trim(),
            model,
            measure: measure.trim(),
            number: how !== "pass",
            lower: how === "lower",
            must_pass: linesOf(must),
            protect: linesOf(protect),
            max_iterations: count(tries),
            max_minutes: count(minutes),
          });
          if (!model.startsWith("agent/")) remember(model);
          onSaved();
        })
      }
    >
      <Field
        label="What should get better"
        value={objective}
        onChange={(e) => setObjective(e.target.value)}
        placeholder="Make the parser faster"
      />
      <WorkerField
        client={client}
        known={known}
        label="Who thinks and tries"
        plans
        value={model}
        onChange={setModel}
        hint="It reads the project to find ideas, and tries them in copies. An agent works with its own login, without a key."
      />
      <Field
        label="Command that measures it"
        value={measure}
        onChange={(e) => setMeasure(e.target.value)}
        placeholder="node bench.js"
      />
      <Segments
        label="How the measure is read"
        value={how}
        onChange={setHow}
        options={[
          ["higher", "Number, more is better"],
          ["lower", "Number, less is better"],
          ["pass", "Passes or fails"],
        ]}
      />
      <Lines
        label="Must keep passing"
        value={must}
        onChange={setMust}
        placeholder="npm test"
        hint="One command a line. A change that breaks one is never kept."
      />
      <Lines label="May not change" value={protect} onChange={setProtect} placeholder="tests/**" hint="One path a line." />
      <div className="grid grid-cols-2 gap-3">
        <Field label="Experiments a cycle" type="number" min={1} value={tries} onChange={(e) => setTries(e.target.value)} />
        <Field label="Minutes a cycle" type="number" min={1} value={minutes} onChange={(e) => setMinutes(e.target.value)} />
      </div>
    </Shell>
  );
}
