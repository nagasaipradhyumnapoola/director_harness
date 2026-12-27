import { Bot as BotIcon, Copy, Play, Power, Settings2, Trash2, Webhook } from "lucide-react";
import { useState } from "react";
import { Field, Lines, Segments, Shell, linesOf, useRequest } from "@/components/form";
import { LiveDot } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import { WhoField, remember, selectLook, useKnown } from "@/components/who";
import type { Automation, AutomationFields, Bot, Client, NewHook, Outcome, Project } from "@/lib/api";
import { DAYS, type When, outcomeTone, scheduleOf, until, whenOf, whenText } from "@/lib/bots";
import { ago } from "@/lib/format";
import { whoOf } from "@/views/bot-dialogs";
import { GoogleDialog, NeedsGoogle, useGoogle } from "@/views/google";

/** What the server is told of a schedule that changes: all of it. */
function fieldsOf(a: Automation): AutomationFields {
  return {
    name: a.name,
    schedule: a.schedule,
    tz: a.tz,
    task: a.task,
    rsi: a.rsi,
    checks: a.checks,
    model: a.model,
    agent: a.agent,
    bot: a.bot,
    reuse_session: a.reuse_session,
    max_minutes: a.max_minutes,
    max_cost_usd: a.max_cost_usd,
    precheck: a.precheck,
    grace_minutes: a.grace_minutes,
    enabled: a.enabled,
  };
}

export function SchedulePane({
  client,
  project,
  plan: a,
  onEdit,
  onBot,
  onChanged,
}: {
  client: Client;
  project: Project;
  plan: Automation;
  onEdit: () => void;
  onBot: (name: string) => void;
  onChanged: () => Promise<void>;
}) {
  const [asking, setAsking] = useState<"hook" | "remove" | null>(null);
  const act = useRequest();
  const does = (f: () => Promise<unknown>) =>
    act.run(async () => {
      await f();
      await onChanged();
    });
  const called = a.schedule === "webhook";
  const past: Outcome[] = a.history?.length ? [...a.history].reverse() : a.last ? [a.last] : [];
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex shrink-0 items-start gap-3 border-b border-line px-5 py-3">
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-[15px] font-semibold text-text-1">{a.name}</h2>
          <p className="mt-0.5 text-text-2">
            {whenText(a.schedule)}
            {a.tz && ` in ${a.tz}`}
            <span className="text-text-3">{!a.enabled ? ", off" : a.next ? `, next ${until(a.next)}` : ""}</span>
          </p>
          {a.bot ? (
            <button
              type="button"
              onClick={() => onBot(a.bot ?? "")}
              className="mt-1 flex items-center gap-1.5 rounded text-[12px] text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
            >
              <BotIcon className="size-3.5" /> {a.bot}
            </button>
          ) : (
            <p className="mt-1 font-mono text-[12px] text-text-3">{a.rsi ? "RSI" : (a.agent ?? a.model)}</p>
          )}
        </div>
        <Button disabled={act.busy} onClick={() => void does(() => client.runAutomation(project.id, a.name))}>
          <Play /> Run now
        </Button>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button variant="ghost">
              <Settings2 /> Manage
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuItem onSelect={onEdit}>
              <Settings2 /> Settings
            </DropdownMenuItem>
            <DropdownMenuItem
              onSelect={() =>
                void does(() => client.saveAutomation(project.id, { ...fieldsOf(a), enabled: !a.enabled }))
              }
            >
              <Power /> {a.enabled ? "Turn off" : "Turn on"}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem onSelect={() => setAsking("remove")}>
              <Trash2 /> Remove
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </header>
      {act.error && (
        <div role="alert" className="shrink-0 border-b border-line px-5 py-2 text-[12px] text-danger">
          {act.error}
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto px-5 py-3">
        {a.task && !a.rsi && <p className="whitespace-pre-wrap leading-relaxed text-text-1">{a.task}</p>}
        {a.precheck && (
          <p className="mt-2 text-[12px] text-text-3">
            Only when <span className="font-mono text-text-2">{a.precheck}</span> succeeds
          </p>
        )}
        {called && (
          <div className="mt-3 flex items-center gap-3 rounded-[12px] border border-line p-3">
            <Webhook className="size-4 text-text-3" />
            <span className="min-w-0 flex-1 truncate text-[12px] text-text-2">
              {a.hook ? (a.hook.url ?? "Can be called on this computer only") : "It has no address yet"}
            </span>
            <Button size="sm" onClick={() => setAsking("hook")}>
              {a.hook ? "New secret" : "Make its address"}
            </Button>
            {a.hook && (
              <Button
                size="sm"
                variant="ghost"
                disabled={act.busy}
                onClick={() => void does(() => client.removeHook(project.id, a.name))}
              >
                Stop calls
              </Button>
            )}
          </div>
        )}
        <div className="mt-4 text-[11px] text-text-3">What happened</div>
        {past.length === 0 && <p className="mt-1 text-text-3">It has not run yet.</p>}
        {past.map((o) => (
          <div key={o.at} className="flex items-start gap-2 py-1.5">
            <LiveDot tone={outcomeTone(o)} className="mt-1.5" />
            <span className="min-w-0 flex-1">
              <span className="block text-text-1">{o.what.charAt(0).toUpperCase() + o.what.slice(1)}</span>
              {o.detail && <span className="line-clamp-3 whitespace-pre-wrap text-[12px] text-text-3">{o.detail}</span>}
            </span>
            {o.due && (
              <Button
                size="sm"
                disabled={act.busy}
                title="It is told when it was due, so that yesterday is the day before then."
                onClick={() => void does(() => client.rerunAutomation(project.id, a.name, o.at))}
              >
                Rerun
              </Button>
            )}
            <span className="shrink-0 text-[11px] text-text-3">{ago(o.at)}</span>
          </div>
        ))}
      </div>
      {asking === "hook" && (
        <HookDialog
          client={client}
          project={project}
          plan={a}
          onClose={() => {
            setAsking(null);
            void onChanged();
          }}
        />
      )}
      {asking === "remove" && (
        <RemovePlan
          plan={a}
          onClose={() => setAsking(null)}
          onRemove={async () => {
            await client.removeAutomation(project.id, a.name);
            await onChanged();
          }}
        />
      )}
    </div>
  );
}

function RemovePlan({ plan, onClose, onRemove }: { plan: Automation; onClose: () => void; onRemove: () => Promise<void> }) {
  const { busy, error, run } = useRequest();
  return (
    <Shell
      danger
      title={`Remove ${plan.name}?`}
      text={plan.hook ? "Its history goes, and its webhook stops working." : "Its history goes with it."}
      error={error}
      busy={busy}
      action="Remove"
      onClose={onClose}
      onAction={() => void run(onRemove)}
    />
  );
}

/** The address and the secret, which is shown this once. */
function HookDialog({
  client,
  project,
  plan,
  onClose,
}: {
  client: Client;
  project: Project;
  plan: Automation;
  onClose: () => void;
}) {
  const [made, setMade] = useState<NewHook | null>(null);
  const { busy, error, run } = useRequest();
  return (
    <Shell
      title={made ? "Copy these now" : plan.hook ? "Make a new secret?" : "Make its address"}
      text={
        made
          ? "The secret is shown this once. Whoever has it can start this schedule."
          : plan.hook
            ? "Calls signed with the old one are refused from then on."
            : "Every call must be signed with a secret. Through the project's relay it can be called from anywhere, and the relay can read what a call says."
      }
      error={error}
      busy={busy}
      action={made ? "I have them" : "Make it"}
      leave={made ? "Close" : undefined}
      keep={made ? "all" : false}
      onClose={onClose}
      onAction={() =>
        made ? onClose() : void run(async () => setMade(await client.makeHook(project.id, plan.name)))
      }
    >
      {made && (
        <>
          <Copyable label="Address" value={made.url ?? made.local} />
          <Copyable label="Secret" value={made.secret} />
          {made.no_relay && (
            <p className="text-[12px] text-warning">Only this computer can call it: {made.no_relay}</p>
          )}
        </>
      )}
    </Shell>
  );
}

function Copyable({ label, value }: { label: string; value: string }) {
  const [done, setDone] = useState(false);
  return (
    <div className="flex items-end gap-1">
      <div className="min-w-0 flex-1">
        <Field label={label} readOnly value={value} onFocus={(e) => e.target.select()} />
      </div>
      <IconButton
        label={done ? "Copied" : `Copy the ${label.toLowerCase()}`}
        onClick={() => void navigator.clipboard.writeText(value).then(() => setDone(true))}
      >
        <Copy />
      </IconButton>
    </div>
  );
}

const EVERY: [When["every"], string][] = [
  ["hour", "Every hour"],
  ["day", "Every day"],
  ["weekday", "Every weekday"],
  ["week", "Every week"],
  ["mail", "When mail comes"],
  ["event", "Before an event"],
  ["call", "When its webhook is called"],
  ["other", "Another schedule"],
];

export function ScheduleDialog({
  client,
  project,
  bots,
  plan,
  bot,
  onClose,
  onSaved,
}: {
  client: Client;
  project: Project;
  bots: Bot[];
  plan?: Automation;
  /** The bot it is for. */
  bot?: string;
  onClose: () => void;
  onSaved: (name: string) => void;
}) {
  const known = useKnown(client);
  const [name, setName] = useState(plan?.name ?? "");
  const [when, setWhen] = useState<When>(() => (plan ? whenOf(plan.schedule) : { every: "weekday", at: "09:00" }));
  const [tz, setTz] = useState(plan?.tz ?? "");
  const [by, setBy] = useState<"bot" | "agent" | "rsi">(
    plan ? (plan.rsi ? "rsi" : plan.bot ? "bot" : "agent") : bot || bots.length ? "bot" : "agent",
  );
  const [helper, setHelper] = useState(plan?.bot ?? bot ?? bots[0]?.name ?? "");
  const [who, setWho] = useState(plan?.agent ?? plan?.model ?? "");
  const [task, setTask] = useState(plan && !plan.rsi ? (plan.task ?? "") : "");
  const [checks, setChecks] = useState(plan?.checks?.join("\n") ?? "");
  const [again, setAgain] = useState(plan?.reuse_session ?? false);
  const [precheck, setPrecheck] = useState(plan?.precheck ?? "");
  const { busy, error, run } = useRequest();
  const { google, look } = useGoogle(client);
  const [connecting, setConnecting] = useState(false);

  const at = "at" in when ? when.at : "09:00";
  const first = (every: When["every"]): When => {
    switch (every) {
      case "hour":
      case "call":
        return { every };
      case "mail":
        return { every, search: "is:unread" };
      case "event":
        return { every, minutes: 10 };
      case "other":
        return { every, text: scheduleOf(when) };
      case "week":
        return { every, at, day: 1 };
      default:
        return { every, at };
    }
  };
  const schedule = scheduleOf(when);
  const soon = when.every !== "event" || (when.minutes >= 1 && when.minutes <= 1440);
  const ready =
    !!name.trim() && !!schedule && soon && (by === "rsi" || (!!task.trim() && (by === "bot" ? !!helper : !!who)));
  const save = () =>
    run(async () => {
      await client.saveAutomation(project.id, {
        name: name.trim(),
        schedule,
        tz: tz.trim() || null,
        enabled: plan?.enabled ?? true,
        grace_minutes: plan?.grace_minutes,
        max_minutes: plan?.max_minutes,
        max_cost_usd: plan?.max_cost_usd,
        precheck: precheck.trim() || null,
        ...(by === "rsi"
          ? { rsi: true }
          : by === "bot"
            ? { bot: helper, task: task.trim() }
            : { ...whoOf(who), task: task.trim(), checks: linesOf(checks), reuse_session: again }),
      });
      if (by === "agent") remember(who);
      onSaved(name.trim());
    });
  return (
    <>
      <Shell
        title={plan ? `Settings of ${plan.name}` : "New schedule"}
        text="It runs while Octopus does, in the background too. One it slept through runs once when Octopus is back within the hour."
        error={error}
        busy={busy}
        disabled={!ready}
        action={plan ? "Save" : "Schedule it"}
        onClose={onClose}
        onAction={() => void save()}
      >
        <Field
          label="Name"
          autoFocus={!plan}
          disabled={!!plan}
          value={name}
          onChange={(e) => setName(e.target.value.toLowerCase().replace(/[^a-z0-9-]/g, "-"))}
          placeholder="morning-triage"
        />
        <div className="grid grid-cols-[minmax(0,1fr)_auto_auto] items-end gap-3">
          <label className="block text-[12px] text-text-2">
            When
            <select
              value={when.every}
              onChange={(e) => setWhen(first(e.target.value as When["every"]))}
              className={`mt-1 ${selectLook}`}
            >
              {EVERY.map(([v, label]) => (
                <option key={v} value={v}>
                  {label}
                </option>
              ))}
            </select>
          </label>
          {when.every === "week" && (
            <select
              aria-label="Day"
              value={when.day}
              onChange={(e) => setWhen({ ...when, day: Number(e.target.value) })}
              className={selectLook}
            >
              {DAYS.map((d, i) => (
                <option key={d} value={i}>
                  {d}
                </option>
              ))}
            </select>
          )}
          {"at" in when && (
            <input
              type="time"
              aria-label="Time"
              required
              value={when.at}
              onChange={(e) => e.target.value && setWhen({ ...when, at: e.target.value })}
              className={selectLook}
            />
          )}
        </div>
        {when.every === "mail" && (
          <Field
            label="Only mail that this finds"
            value={when.search}
            onChange={(e) => setWhen({ every: "mail", search: e.target.value })}
            placeholder="in:inbox"
            hint="As you would type it in Gmail's search. It gets the new mails, and only looks."
          />
        )}
        {when.every === "event" && (
          <Field
            label="Minutes before it starts"
            inputMode="numeric"
            value={String(when.minutes || "")}
            onChange={(e) =>
              setWhen({ every: "event", minutes: Number(e.target.value.replace(/\D/g, "").slice(0, 4)) })
            }
            hint="Events you declined, and those of a whole day, are left out."
          />
        )}
        {(when.every === "mail" || when.every === "event") && (
          <NeedsGoogle google={google} onConnect={() => setConnecting(true)} />
        )}
        {when.every === "other" && (
          <Field
            label="Schedule"
            value={when.text}
            onChange={(e) => setWhen({ every: "other", text: e.target.value })}
            placeholder="*/30 9-17 * * 1-5"
            hint="A cron line, a recurrence rule that starts with RRULE:, or a date and time."
          />
        )}
        {("at" in when || when.every === "other") && (
          <Field label="Timezone" value={tz} onChange={(e) => setTz(e.target.value)} placeholder="This computer's" />
        )}
        <Segments
          label="Who does it"
          value={by}
          onChange={setBy}
          options={[
            ["bot", "A bot"],
            ["agent", "An agent"],
            ["rsi", "RSI"],
          ]}
        />
        {by === "bot" &&
          (bots.length ? (
            <label className="block text-[12px] text-text-2">
              Bot
              <select value={helper} onChange={(e) => setHelper(e.target.value)} className={`mt-1 ${selectLook}`}>
                {bots.map((b) => (
                  <option key={b.name}>{b.name}</option>
                ))}
              </select>
            </label>
          ) : (
            <p className="text-[12px] text-text-3">There is no bot yet. Make one first, or let an agent do it.</p>
          ))}
        {by === "agent" && <WhoField label="Who" known={known} value={who} onChange={setWho} />}
        {by === "rsi" ? (
          <p className="text-[12px] text-text-2">One round of improving the project, with the goal set on RSI's tile.</p>
        ) : (
          <Textarea
            rows={3}
            value={task}
            aria-label="Task"
            placeholder="What should it do?"
            onChange={(e) => setTask(e.target.value)}
          />
        )}
        {by === "agent" && (
          <>
            <Lines
              label="Checks that prove it (optional)"
              value={checks}
              onChange={setChecks}
              placeholder="npm test"
              hint="One command a line."
            />
            <label className="flex items-start gap-2 text-text-1">
              <input type="checkbox" className="mt-0.5" checked={again} onChange={(e) => setAgain(e.target.checked)} />
              <span>
                Go on in the same conversation
                <span className="block text-[11px] text-text-3">It remembers what it did the time before.</span>
              </span>
            </label>
          </>
        )}
        <Field
          label="Only when this command succeeds (optional)"
          value={precheck}
          onChange={(e) => setPrecheck(e.target.value)}
          placeholder="git fetch && git diff --quiet HEAD origin/main"
        />
      </Shell>
      {connecting && (
        <GoogleDialog client={client} google={google} look={look} onClose={() => setConnecting(false)} />
      )}
    </>
  );
}
