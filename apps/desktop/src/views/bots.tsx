import {
  Bot as BotIcon,
  CalendarClock,
  Check,
  ChevronRight,
  CornerDownLeft,
  Ellipsis,
  FileDown,
  FolderInput,
  MessageSquarePlus,
  Plus,
  Power,
  Settings2,
  Trash2,
  Unplug,
  UserPlus,
  Users,
  X,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Field, Lines, Shell, useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { ManagedNote } from "@/components/managed";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import type { Automation, Bot, BotDetail, BotItem, BotLine, Client, Project } from "@/lib/api";
import { OTHERS, askedBy, byFolder, chatOf, fileSize, itemLook, outcomeTone, until, whenText } from "@/lib/bots";
import { type Tone, ago } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { saveAs } from "@/lib/save";
import { cn } from "@/lib/utils";
import { BotDialog, ConnectDialog, FolderDialog, PeopleDialog, RoomsDialog, SERVICES } from "@/views/bot-dialogs";
import { ScheduleDialog, SchedulePane } from "@/views/schedules";

export type Picked = { kind: "bot"; name: string; item?: string } | { kind: "schedule"; name: string };

type Making = { what: "bot"; bot?: BotDetail } | { what: "schedule"; schedule?: Automation; bot?: string } | null;

function botLook(b: Bot): { tone: Tone; verb: string } {
  if (b.needs_you) return { tone: "warning", verb: "Needs you" };
  if (b.active) return { tone: "creating", verb: "Working" };
  if (!b.enabled) return { tone: "idle", verb: "Off" };
  if (b.waiting) return { tone: "idle", verb: `${b.waiting} waiting` };
  return { tone: b.last?.state === "failed" ? "danger" : "success", verb: "Ready" };
}

/** Helpers that wait for a request, and work that starts by itself. A bot
 *  is who does it, a schedule is when. */
export function BotsView({
  client,
  project,
  start,
}: {
  client: Client;
  project: Project;
  start: Picked | null;
}) {
  const [bots, setBots] = useState<Bot[] | null>(null);
  const [plans, setPlans] = useState<Automation[]>([]);
  const [picked, setPicked] = useState<Picked | null>(start);
  const [making, setMaking] = useState<Making>(null);
  const [lost, setLost] = useState<string | null>(null);
  const [folded, setFolded] = useState(() => foldedOf(project.id));
  const [naming, setNaming] = useState<string | null>(null);
  const load = useCallback(async () => {
    try {
      const [b, a] = await Promise.all([client.bots(project.id), client.automations(project.id)]);
      setBots((old) => same(old, b));
      setPlans((old) => same(old, a));
      setLost(null);
    } catch (e) {
      setLost((e as Error).message);
    }
  }, [client, project.id]);
  usePoll(load, 3000);

  // What was chosen, while it is still there; the first otherwise.
  const has = (p: Picked) =>
    p.kind === "bot" ? !!bots?.some((b) => b.name === p.name) : plans.some((a) => a.name === p.name);
  const first: Picked | null = bots?.[0]
    ? { kind: "bot", name: bots[0].name }
    : plans[0]
      ? { kind: "schedule", name: plans[0].name }
      : null;
  const now = picked && has(picked) ? picked : first;
  const plan = now?.kind === "schedule" ? plans.find((a) => a.name === now.name) : undefined;
  const folders = byFolder(bots ?? []);
  const names = folders.flatMap((f) => f.folder ?? []);
  const fold = (name: string) => {
    const next = folded.includes(name) ? folded.filter((f) => f !== name) : [...folded, name];
    setFolded(next);
    localStorage.setItem(FOLDED + project.id, JSON.stringify(next));
  };
  /** The bots of a folder go to another together. */
  const refolder = async (from: string, to: string | null) => {
    for (const b of (bots ?? []).filter((b) => b.folder === from))
      await client.saveBot(project.id, { name: b.name, folder: to });
    await load();
  };

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ManagedNote client={client} part="bots" />
      <div className="flex min-h-0 flex-1">
        <div className="flex w-60 shrink-0 flex-col overflow-y-auto border-r border-line p-2">
          <ListHead label="Bots" action="New bot" onAction={() => setMaking({ what: "bot" })} />
          {folders.map(({ folder, bots: its }) => {
            const shut = folder !== null && folded.includes(folder);
            const calls = its.filter((b) => b.needs_you).length;
            return (
              <div key={folder ?? ""}>
                {folder !== null && (
                  <div className="group flex h-8 items-center">
                    <button
                      type="button"
                      aria-expanded={!shut}
                      onClick={() => fold(folder)}
                      className="flex h-8 min-w-0 flex-1 items-center gap-1.5 rounded-[8px] px-1.5 text-left text-[12px] text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
                    >
                      <ChevronRight className={cn("size-3.5 shrink-0 text-text-3", !shut && "rotate-90")} />
                      <span className="min-w-0 flex-1 truncate">{folder}</span>
                      {shut && calls > 0 && (
                        <span className="shrink-0 text-[11px] text-warning">
                          {calls === 1 ? "1 needs you" : `${calls} need you`}
                        </span>
                      )}
                    </button>
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <IconButton label={`Folder ${folder}`}>
                          <Ellipsis />
                        </IconButton>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        <DropdownMenuItem onSelect={() => setNaming(folder)}>
                          <FolderInput /> Rename the folder
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          onSelect={() => void refolder(folder, null).catch((e: Error) => setLost(e.message))}
                        >
                          <X /> Take the folder away, keep its bots
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </div>
                )}
                {!shut &&
                  its.map((b) => {
                    const look = botLook(b);
                    return (
                      <Row
                        key={b.name}
                        tone={look.tone}
                        name={b.name}
                        note={look.verb}
                        loud={look.tone === "warning"}
                        inside={folder !== null}
                        on={now?.kind === "bot" && now.name === b.name}
                        onClick={() => setPicked({ kind: "bot", name: b.name })}
                      />
                    );
                  })}
              </div>
            );
          })}
          {bots?.length === 0 && <Hint>None yet.</Hint>}
          <div className="h-3" />
          <ListHead
            label="Schedules"
            action="New schedule"
            onAction={() => setMaking({ what: "schedule", bot: now?.kind === "bot" ? now.name : (plan?.bot ?? undefined) })}
          />
          {plans.map((a) => (
            <Row
              key={a.name}
              tone={!a.enabled ? "idle" : a.last ? outcomeTone(a.last) : "success"}
              name={a.name}
              note={!a.enabled ? "Off" : a.next ? until(a.next) : a.hook ? "Webhook" : ""}
              on={now?.kind === "schedule" && now.name === a.name}
              onClick={() => setPicked({ kind: "schedule", name: a.name })}
            />
          ))}
          {bots && plans.length === 0 && <Hint>None yet.</Hint>}
          {lost && (
            <div role="alert" className="mt-2 px-2 text-[11px] text-danger">
              {lost}
            </div>
          )}
        </div>
        <div className="min-w-0 flex-1">
          {now?.kind === "bot" && (
            <BotPane
              key={now.name}
              client={client}
              project={project}
              name={now.name}
              item={now.item}
              folders={names}
              plans={plans.filter((a) => a.bot === now.name)}
              onPlan={(name) => setPicked({ kind: "schedule", name })}
              onEdit={(bot) => setMaking({ what: "bot", bot })}
              onChanged={load}
            />
          )}
          {plan && (
            <SchedulePane
              key={plan.name}
              client={client}
              project={project}
              plan={plan}
              onEdit={() => setMaking({ what: "schedule", schedule: plan })}
              onBot={(name) => setPicked({ kind: "bot", name })}
              onChanged={load}
            />
          )}
          {bots && !now && (
            <div className="grid h-full place-items-center">
              <div className="max-w-sm text-center">
                <BotIcon className="mx-auto size-5 text-text-3" />
                <div className="mt-3 text-[15px] font-semibold text-text-1">Work that starts by itself</div>
                <p className="mt-1 leading-relaxed text-text-2">
                  A bot answers when it is asked, here or on Slack, Telegram, Discord, Lark, iMessage, GitHub and
                  Linear. A schedule starts a bot, an agent or RSI at a time, or when a webhook is called.
                </p>
              </div>
            </div>
          )}
        </div>
        {naming !== null && (
          <FolderDialog
            title={`Rename ${naming}`}
            value={naming}
            folders={names}
            onClose={() => setNaming(null)}
            onSave={(to) => refolder(naming, to)}
          />
        )}
        {making?.what === "bot" && (
          <BotDialog
            client={client}
            project={project}
            bot={making.bot}
            onClose={() => setMaking(null)}
            onSaved={(name) => {
              setMaking(null);
              void load().then(() => setPicked({ kind: "bot", name }));
            }}
          />
        )}
        {making?.what === "schedule" && (
          <ScheduleDialog
            client={client}
            project={project}
            bots={bots ?? []}
            plan={making.schedule}
            bot={making.bot}
            onClose={() => setMaking(null)}
            onSaved={(name) => {
              setMaking(null);
              void load().then(() => setPicked({ kind: "schedule", name }));
            }}
          />
        )}
      </div>
    </div>
  );
}

const FOLDED = "octopus.bots.folded.";
/** The folders the user closed in a project. */
function foldedOf(project: string): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(FOLDED + project) ?? "[]") as unknown;
    return Array.isArray(v) ? v.filter((f): f is string => typeof f === "string") : [];
  } catch {
    return [];
  }
}

function ListHead({ label, action, onAction }: { label: string; action: string; onAction: () => void }) {
  return (
    <div className="flex h-8 shrink-0 items-center justify-between pl-2">
      <span className="text-[11px] text-text-3">{label}</span>
      <IconButton label={action} onClick={onAction}>
        <Plus />
      </IconButton>
    </div>
  );
}

const Hint = ({ children }: { children: React.ReactNode }) => (
  <div className="px-2 py-1 text-[12px] text-text-3">{children}</div>
);

function Row({
  tone,
  name,
  note,
  loud,
  inside,
  on,
  onClick,
}: {
  tone: Tone;
  name: string;
  note: string;
  loud?: boolean;
  /** It is in a folder. */
  inside?: boolean;
  on: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-current={on || undefined}
      onClick={onClick}
      className={cn(
        "flex h-8 w-full shrink-0 items-center gap-2 rounded-[8px] px-2 text-left text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
        inside && "pl-6",
        on && "bg-surface-3 text-text-1",
      )}
    >
      <LiveDot tone={tone} />
      <span className="min-w-0 flex-1 truncate">{name}</span>
      <span className={cn("shrink-0 text-[11px]", loud ? "text-warning" : "text-text-3")}>{note}</span>
    </button>
  );
}

type Open = "connect" | "people" | "rooms" | "papers" | "folder" | "rename" | "remove" | null;

function BotPane({
  client,
  project,
  name,
  item,
  folders,
  plans,
  onPlan,
  onEdit,
  onChanged,
}: {
  client: Client;
  project: Project;
  name: string;
  /** The request to show first. */
  item?: string;
  /** The folders there are. */
  folders: string[];
  plans: Automation[];
  onPlan: (name: string) => void;
  onEdit: (b: BotDetail) => void;
  onChanged: () => Promise<void>;
}) {
  const [b, setB] = useState<BotDetail | null>(null);
  const [lost, setLost] = useState<string | null>(null);
  const [text, setText] = useState("");
  const [open, setOpen] = useState<Open>(null);
  /** The chat on show; until one is chosen, that of the request to show. */
  const [chosen, setChosen] = useState<string | null>(null);
  const act = useRequest();
  const load = useCallback(async () => {
    try {
      const v = await client.bot(project.id, name);
      setB((old) => same(old, v));
      setLost(null);
    } catch (e) {
      setLost((e as Error).message);
    }
  }, [client, project.id, name]);
  usePoll(load, 2000);
  const does = (f: () => Promise<unknown>) =>
    act.run(async () => {
      await f();
      await Promise.all([load(), onChanged()]);
    });
  const send = () => {
    const t = text.trim();
    if (!t || act.busy) return;
    void does(async () => {
      await client.askBot(project.id, name, t, chat || undefined);
      setText("");
    });
  };
  const chats = b?.chats ?? [];
  const asked = b?.items.find((i) => i.id === item);
  const wanted = chosen ?? (asked ? chatOf(asked) : "");
  // One that was closed meanwhile is not on show any more.
  const chat = wanted === OTHERS || chats.some((c) => c.id === wanted && !c.closed) ? wanted : "";
  if (!b) {
    return <div className="p-6 text-text-3">{lost ?? "Looking…"}</div>;
  }
  const look = botLook(b);
  const wants = b.lines.flatMap((l) => l.wants);
  const shown = b.items.filter((i) => chatOf(i) === chat);
  const titled = (c: { title: string }) => c.title || "New chat";
  const closed = chats.filter((c) => c.closed);
  const tabs = [
    { id: "", title: "First chat" },
    ...chats.filter((c) => !c.closed).map((c) => ({ id: c.id, title: titled(c) })),
    ...(b.lines.length || b.items.some((i) => chatOf(i) === OTHERS) ? [{ id: OTHERS, title: "From others" }] : []),
  ];
  const here = chats.find((c) => c.id === chat);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex shrink-0 items-start gap-3 border-b border-line px-5 py-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <h2 className="truncate text-[15px] font-semibold text-text-1">{b.name}</h2>
            <LiveDot tone={look.tone} />
            <span className={cn("text-[12px]", look.tone === "warning" ? "text-warning" : "text-text-3")}>
              {look.verb}
            </span>
          </div>
          {b.purpose && <p className="mt-0.5 text-text-2">{b.purpose}</p>}
          <p className="mt-1 text-[12px] text-text-3">
            <span className="font-mono">{[b.agent ?? b.model, b.agent_model, b.effort].filter(Boolean).join(" ")}</span>
            {b.edits ? ", may change files in its own workspace" : ", only looks"}
          </p>
        </div>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button variant="ghost">
              <Settings2 /> Manage
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="w-56">
            <DropdownMenuItem onSelect={() => onEdit(b)}>
              <Settings2 /> Settings
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => setOpen("papers")}>
              <BotIcon /> What it remembers
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => setOpen("people")}>
              <UserPlus /> Who may ask it
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => setOpen("rooms")}>
              <Users /> Who it works with
            </DropdownMenuItem>
            <DropdownMenuItem onSelect={() => setOpen("folder")}>
              <FolderInput /> Move to a folder
            </DropdownMenuItem>
            <DropdownMenuItem
              onSelect={() => void does(() => client.saveBot(project.id, { name, enabled: !b.enabled }))}
            >
              <Power /> {b.enabled ? "Turn off" : "Turn on"}
            </DropdownMenuItem>
            <DropdownMenuSeparator />
            <DropdownMenuItem onSelect={() => setOpen("remove")}>
              <Trash2 /> Remove
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </header>

      <div className="flex shrink-0 flex-wrap items-center gap-1.5 border-b border-line px-5 py-2">
        {b.lines.map((l) => (
          <LineChip
            key={l.service}
            line={l}
            busy={act.busy}
            onLeave={() => void does(() => client.disconnectBot(project.id, name, l.service))}
          />
        ))}
        {plans.map((a) => (
          <button
            key={a.name}
            type="button"
            onClick={() => onPlan(a.name)}
            className="flex h-7 items-center gap-1.5 rounded-full border border-line px-2.5 text-[12px] text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
          >
            <CalendarClock className="size-3.5" /> {a.enabled ? whenText(a.schedule) : `${a.name}, off`}
          </button>
        ))}
        <Button size="sm" variant="ghost" onClick={() => setOpen("connect")}>
          <Plus /> Connect a service
        </Button>
      </div>

      {(act.error ?? lost) && (
        <div role="alert" className="shrink-0 whitespace-pre-wrap border-b border-line px-5 py-2 text-[12px] text-danger">
          {act.error ?? lost}
        </div>
      )}
      {wants.length > 0 && (
        <div className="shrink-0 border-b border-line px-5 py-2">
          {wants.map((w) => (
            <div key={w.who} className="flex h-8 items-center gap-2 text-[12px]">
              <UserPlus className="size-3.5 text-warning" />
              <span className="min-w-0 flex-1 truncate text-text-1">
                {w.name || w.who} asked it something <span className="font-mono text-text-3">{w.who}</span>
              </span>
              <span className="text-text-3">{ago(w.at)}</span>
              <Button
                size="sm"
                disabled={act.busy}
                onClick={() => void does(() => client.botPeople(project.id, name, { allow: w.who }))}
              >
                Let them ask
              </Button>
            </div>
          ))}
        </div>
      )}

      <div className="flex h-10 shrink-0 items-center gap-1 border-b border-line px-3">
        <div role="tablist" aria-label={`Chats with ${name}`} className="flex min-w-0 items-center gap-1 overflow-x-auto">
          {tabs.map((t) => (
            <button
              key={t.id}
              type="button"
              role="tab"
              aria-selected={t.id === chat}
              onClick={() => setChosen(t.id)}
              className={cn(
                "flex h-7 max-w-48 shrink-0 items-center gap-1.5 rounded-full px-3 text-[12px] text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
                t.id === chat && "bg-surface-3 text-text-1",
              )}
            >
              <span className="truncate">{t.title}</span>
              {b.items.some((i) => i.state === "needs_you" && chatOf(i) === t.id) && (
                <span className="text-[11px] text-warning">Needs you</span>
              )}
            </button>
          ))}
        </div>
        <IconButton
          label="New chat"
          disabled={act.busy}
          onClick={() => void does(async () => setChosen((await client.botChat(project.id, name, {})).id))}
        >
          <MessageSquarePlus />
        </IconButton>
        {(here || closed.length > 0) && (
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <IconButton label="More about these chats">
                <Ellipsis />
              </IconButton>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end" className="max-h-80 w-64 overflow-y-auto">
              {here && (
                <>
                  <DropdownMenuItem onSelect={() => setOpen("rename")}>
                    <Settings2 /> Rename this chat
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    onSelect={() => void does(() => client.botChat(project.id, name, { id: here.id, closed: true }))}
                  >
                    <X /> Close this chat
                  </DropdownMenuItem>
                </>
              )}
              {here && closed.length > 0 && <DropdownMenuSeparator />}
              {closed.map((c) => (
                <DropdownMenuItem
                  key={c.id}
                  onSelect={() =>
                    void does(async () => {
                      await client.botChat(project.id, name, { id: c.id, closed: false });
                      setChosen(c.id);
                    })
                  }
                >
                  <Plus /> <span className="truncate">Open again: {titled(c)}</span>
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        )}
      </div>

      <div className="min-h-0 flex-1 overflow-y-auto px-3 py-2">
        {shown.length === 0 && (
          <div className="grid h-full place-items-center text-text-3">
            {chat === OTHERS ? "Nobody else asked anything yet." : "Nothing asked yet. Try it below."}
          </div>
        )}
        {shown.map((i, n) => (
          <ItemCard
            key={i.id}
            item={i}
            first={i.id === item || (!item && n === 0)}
            scroll={i.id === item}
            busy={act.busy}
            onDo={(action, t) => does(() => client.botItem(project.id, name, i.id, action, t))}
            onFile={(k, file) =>
              void act.run(async () => saveAs(await client.botFile(project.id, name, i.id, k), file))
            }
          />
        ))}
      </div>
      {chat !== OTHERS && (
        <div className="flex shrink-0 items-center gap-2 border-t border-line p-3">
          <Input
            value={text}
            disabled={!b.enabled}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && send()}
            placeholder={b.enabled ? `Ask ${b.name}` : `${b.name} is off`}
            aria-label={`Ask ${b.name}`}
          />
          <IconButton label="Send" disabled={!text.trim() || act.busy} onClick={send}>
            <CornerDownLeft />
          </IconButton>
        </div>
      )}

      {open === "connect" && (
        <ConnectDialog
          client={client}
          project={project}
          bot={b}
          onClose={() => setOpen(null)}
          onDone={() => {
            setOpen(null);
            void load();
          }}
        />
      )}
      {open === "people" && (
        <PeopleDialog client={client} project={project} bot={b} onClose={() => setOpen(null)} onDone={load} />
      )}
      {open === "folder" && (
        <FolderDialog
          title={`Where ${name} is listed`}
          value={b.folder ?? ""}
          folders={folders}
          onClose={() => setOpen(null)}
          onSave={async (folder) => {
            await client.saveBot(project.id, { name, folder });
            await Promise.all([load(), onChanged()]);
          }}
        />
      )}
      {open === "rename" && here && (
        <RenameChat
          title={here.title}
          onClose={() => setOpen(null)}
          onSave={async (title) => {
            await client.botChat(project.id, name, { id: here.id, title });
            await load();
            setOpen(null);
          }}
        />
      )}
      {open === "rooms" && (
        <RoomsDialog client={client} project={project} bot={name} onClose={() => (setOpen(null), void load())} />
      )}
      {open === "papers" && (
        <PapersDialog
          bot={b}
          onClose={() => setOpen(null)}
          onSave={async (memory) => {
            setB(await client.botPapers(project.id, name, { memory }));
            setOpen(null);
          }}
        />
      )}
      {open === "remove" && (
        <RemoveBot
          bot={b}
          plans={plans}
          onClose={() => setOpen(null)}
          onRemove={async () => {
            await client.removeBot(project.id, name);
            await onChanged();
          }}
        />
      )}
    </div>
  );
}

function LineChip({ line, busy, onLeave }: { line: BotLine; busy: boolean; onLeave: () => void }) {
  const s = SERVICES.find((x) => x.id === line.service);
  return (
    <span
      title={line.error ?? (line.read_at ? `Listened ${ago(line.read_at)}` : "Not heard from yet")}
      className="flex h-7 items-center gap-1.5 rounded-full border border-line pl-2.5 text-[12px] text-text-1"
    >
      <LiveDot tone={line.error ? "danger" : line.read_at ? "success" : "idle"} />
      {s?.name ?? line.service}
      {line.error && <span className="max-w-64 truncate text-danger">{line.error}</span>}
      <IconButton label={`Disconnect ${s?.name ?? line.service}`} disabled={busy} onClick={onLeave} className="size-6">
        <Unplug />
      </IconButton>
    </span>
  );
}

function ItemCard({
  item: i,
  first,
  scroll,
  busy,
  onDo,
  onFile,
}: {
  item: BotItem;
  first: boolean;
  scroll: boolean;
  busy: boolean;
  onDo: (action: "reply" | "approve" | "send" | "cancel" | "remember" | "forget", text?: string) => Promise<unknown>;
  /** Saves the file `n` of its answer. */
  onFile: (n: number, name: string) => void;
}) {
  const needs = i.state === "needs_you";
  const [opened, setOpened] = useState<boolean | null>(null);
  const [text, setText] = useState("");
  const at = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (scroll) at.current?.scrollIntoView({ block: "nearest" });
  }, [scroll]);
  const open = opened ?? (first || needs);
  const look = itemLook(i.state);
  const over = ["completed", "failed", "cancelled"].includes(i.state);
  return (
    <div ref={at} className={cn("rounded-[12px] px-2 py-1", open && "my-1 bg-surface-2")}>
      <div className="flex items-center gap-2">
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpened(!open)}
          className="flex min-h-8 min-w-0 flex-1 items-center gap-2 rounded text-left outline-none focus-visible:ring-2 focus-visible:ring-info/60"
        >
          {i.state === "active" ? <PixelGlyph tone="creating" size={12} /> : <LiveDot tone={look.tone} />}
          <span className={cn("min-w-0 flex-1 text-text-1", open ? "whitespace-pre-wrap" : "truncate")}>{i.text}</span>
          <span className={cn("shrink-0 text-[11px]", needs ? "text-warning" : "text-text-3")}>
            {over ? "" : `${look.verb}, `}
            {askedBy(i.from)}, {ago(i.updated_at)}
          </span>
          <ChevronRight className={cn("size-3.5 shrink-0 text-text-3", open && "rotate-90")} />
        </button>
        {!over && (
          <IconButton label="Cancel this request" disabled={busy} onClick={() => void onDo("cancel")}>
            <X />
          </IconButton>
        )}
      </div>
      {open && (
        <div className="flex flex-col gap-2 pb-2 pl-5 pr-2 text-[13px]">
          {i.data && (
            <details className="text-[12px] text-text-3">
              <summary className="cursor-pointer">What came with it</summary>
              <pre className="mt-1 max-h-48 overflow-auto whitespace-pre-wrap font-mono text-[11px]">{i.data}</pre>
            </details>
          )}
          {i.notes?.map((n) => (
            <p key={n.at} className="whitespace-pre-wrap text-text-2">
              <span className="text-text-3">{n.owner ? "You: " : "It: "}</span>
              {n.text}
            </p>
          ))}
          {i.answer && <p className="whitespace-pre-wrap leading-relaxed text-text-1">{i.answer}</p>}
          {!!i.files?.length && (
            <div className="flex flex-wrap gap-1.5">
              {i.files.map((f, n) => (
                <Button key={n} size="sm" disabled={busy} title={`Save ${f.name}`} onClick={() => onFile(n, f.name)}>
                  <FileDown /> <span className="max-w-64 truncate">{f.name}</span>
                  <span className="text-text-3">{fileSize(f.bytes)}</span>
                </Button>
              ))}
            </div>
          )}
          {i.verified && (
            <p className="flex items-center gap-1.5 text-[12px] text-success">
              <Check className="size-3.5" /> The checks prove it
            </p>
          )}
          {i.drafts?.map((d, n) => (
            <details key={n} className="rounded-[8px] border border-line p-2">
              <summary className="cursor-pointer text-[12px] text-text-2">
                {d.why ? "A mail that is not in Gmail" : "A draft in Gmail, not sent"}
                <span className="ml-2 text-text-3">{[d.to, d.subject].filter(Boolean).join(", ")}</span>
              </summary>
              {d.why && <p className="mt-1 text-[12px] text-danger">{d.why}</p>}
              <p className="mt-1 whitespace-pre-wrap text-text-1">{d.text}</p>
            </details>
          ))}
          {i.undelivered && <p className="text-[12px] text-danger">The answer did not arrive: {i.undelivered}</p>}
          {!!i.to_remember?.length && (
            <div className="rounded-[8px] border border-line p-2">
              <div className="text-[12px] text-text-3">It would like to remember</div>
              {i.to_remember.map((t) => (
                <p key={t} className="mt-1 text-text-1">
                  {t}
                </p>
              ))}
              <div className="mt-2 flex gap-2">
                <Button size="sm" disabled={busy} onClick={() => void onDo("remember")}>
                  Remember
                </Button>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => void onDo("forget")}>
                  Forget
                </Button>
              </div>
            </div>
          )}
          {needs && (
            <div className="flex items-center gap-2">
              <Input
                value={text}
                onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.nativeEvent.isComposing && text.trim() && !busy) void onDo("reply", text.trim());
                }}
                placeholder="Answer it"
                aria-label="Answer it"
              />
              <Button disabled={busy || !text.trim()} onClick={() => void onDo("reply", text.trim())}>
                Answer
              </Button>
              {i.post === "held" ? (
                <Button variant="default" disabled={busy} onClick={() => void onDo("send")}>
                  Send it
                </Button>
              ) : (
                <Button variant="default" disabled={busy} onClick={() => void onDo("approve", text.trim())}>
                  Approve
                </Button>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function RenameChat({
  title,
  onClose,
  onSave,
}: {
  title: string;
  onClose: () => void;
  onSave: (title: string) => Promise<void>;
}) {
  const [text, setText] = useState(title);
  const { busy, error, run } = useRequest();
  return (
    <Shell
      title="Rename this chat"
      text="Without one, a chat is called after the first thing asked in it."
      error={error}
      busy={busy}
      disabled={!text.trim() || text.trim() === title}
      action="Save"
      onClose={onClose}
      onAction={() => void run(() => onSave(text.trim()))}
    >
      <Field label="Name" autoFocus value={text} maxLength={60} onChange={(e) => setText(e.target.value)} />
    </Shell>
  );
}

/** What it learned, in the user's hands. */
function PapersDialog({
  bot,
  onClose,
  onSave,
}: {
  bot: BotDetail;
  onClose: () => void;
  onSave: (memory: string) => Promise<void>;
}) {
  const [memory, setMemory] = useState(bot.memory);
  const { busy, error, run } = useRequest();
  return (
    <Shell
      title={`What ${bot.name} remembers`}
      text="It reads this before every request. It adds nothing by itself: you decide on each thing it would like to keep."
      error={error}
      busy={busy}
      disabled={memory === bot.memory}
      action="Save"
      onClose={onClose}
      onAction={() => void run(() => onSave(memory))}
    >
      <Lines label="Memory" value={memory} onChange={setMemory} rows={10} />
    </Shell>
  );
}

function RemoveBot({
  bot,
  plans,
  onClose,
  onRemove,
}: {
  bot: BotDetail;
  plans: Automation[];
  onClose: () => void;
  onRemove: () => Promise<void>;
}) {
  const { busy, error, run } = useRequest();
  const gone = [
    "its memory and requests",
    ...(bot.lines.length ? ["the keys of its services"] : []),
    ...(plans.length ? [plans.length === 1 ? "its schedule" : `its ${plans.length} schedules`] : []),
  ];
  return (
    <Shell
      danger
      title={`Remove ${bot.name}?`}
      text={`It goes with ${gone.join(", ")}. This cannot be undone.`}
      error={error}
      busy={busy}
      action="Remove"
      onClose={onClose}
      onAction={() => void run(onRemove)}
    />
  );
}
