import { X } from "lucide-react";
import { useEffect, useState } from "react";
import { Field, Lines, Segments, Shell, linesOf, useRequest } from "@/components/form";
import { IconButton } from "@/components/ui/tip";
import { HowFields, rememberModel } from "@/components/how";
import { WhoField, remember, selectLook, useKnown } from "@/components/who";
import type {
  AgentHow,
  Bot,
  BotDetail,
  BotTemplate,
  BroughtBot,
  Client,
  GoogleUse,
  Project,
  Room,
  RoomMember,
  Service,
} from "@/lib/api";
import { whenText } from "@/lib/bots";
import { GoogleDialog, GoogleFields, useGoogle } from "@/views/google";

/** The services a bot can be asked on, and what each needs. */
export const SERVICES: {
  id: Service;
  name: string;
  /** What its own key is called there; none where Octopus uses the user's. */
  key?: string;
  chats: string;
  hint: string;
  must?: boolean;
}[] = [
  {
    id: "telegram",
    name: "Telegram",
    key: "Bot token from @BotFather",
    chats: "Chats (optional)",
    hint: "A chat's id a line. Empty: every chat the bot is in.",
  },
  {
    id: "slack",
    name: "Slack",
    key: "Bot token, starting with xoxb-",
    chats: "Channels",
    hint: "A channel's id a line, such as C0123ABCD. In a channel it answers when it is called.",
    must: true,
  },
  {
    id: "discord",
    name: "Discord",
    key: "Bot token",
    chats: "Channels",
    hint: "A channel's id a line. It needs the Message Content intent.",
    must: true,
  },
  {
    id: "lark",
    name: "Lark",
    key: "App ID and App Secret, as cli_…:secret",
    chats: "Chats",
    hint: "A chat's id a line, starting with oc_. In a group it answers when it is called.",
    must: true,
  },
  {
    id: "imessage",
    name: "iMessage",
    chats: "Numbers and addresses",
    hint: "One a line, as Messages shows it. Only on a Mac, which asks you to let Octopus read and use Messages.",
    must: true,
  },
  {
    id: "github",
    name: "GitHub",
    chats: "",
    hint: "It uses your own gh sign-in and listens on this project's repository. A comment that starts with /its-name asks it.",
  },
  {
    id: "linear",
    name: "Linear",
    chats: "Teams (optional)",
    hint: "It uses the Linear connection from Review, Issues. A comment that starts with /its-name asks it. A team's key a line.",
  },
];

/** An agent id or a model, as the server takes them. */
export const whoOf = (v: string): { model: string | null; agent: string | null } =>
  v.includes("/") ? { model: v, agent: null } : { model: null, agent: v || null };

const NONE = "";
const FOLDER = "\u0000folder";
const count = (v: string) => (v.trim() ? Number(v) : null);
const badCount = (v: string) => v.trim() !== "" && !(Number(v) > 0);

/** Makes a bot, from a template, another assistant's folder or nothing, or
 *  changes one. */
export function BotDialog({
  client,
  project,
  bot,
  onClose,
  onSaved,
}: {
  client: Client;
  project: Project;
  bot?: BotDetail;
  onClose: () => void;
  onSaved: (name: string) => void;
}) {
  const known = useKnown(client);
  const [kits, setKits] = useState<BotTemplate[]>([]);
  const [kit, setKit] = useState(NONE);
  const [name, setName] = useState(bot?.name ?? "");
  const [purpose, setPurpose] = useState(bot?.purpose ?? "");
  const [who, setWho] = useState(bot?.agent ?? bot?.model ?? "");
  const [how, setHow] = useState<AgentHow>({
    model: bot?.agent_model ?? undefined,
    effort: bot?.effort ?? undefined,
  });
  const [soul, setSoul] = useState(bot?.soul ?? "");
  const [edits, setEdits] = useState(bot?.edits ?? false);
  const [checks, setChecks] = useState(bot?.checks?.join("\n") ?? "");
  const [gather, setGather] = useState(bot?.gather?.join("\n") ?? "");
  const [use, setUse] = useState<GoogleUse>(bot?.google ?? {});
  const [connecting, setConnecting] = useState(false);
  const { google, look } = useGoogle(client);
  const [minutes, setMinutes] = useState(bot?.max_minutes?.toString() ?? "");
  const [cost, setCost] = useState(bot?.max_cost_usd?.toString() ?? "");
  const [timed, setTimed] = useState(true);
  const [folder, setFolder] = useState("");
  const [found, setFound] = useState<BroughtBot | null>(null);
  const { busy, error, run } = useRequest();
  useEffect(() => {
    if (!bot) void client.botTemplates().then(setKits, () => {});
  }, [client, bot]);

  const from = kits.find((k) => k.id === kit);
  const bring = kit === FOLDER;
  // Only what Octopus can hold to looking may be a bot.
  const agents = known.agents.filter((a) => a.id === "claude" || a.id === "codex");
  const agent = agents.find((a) => a.id === who);
  const choose = (id: string) => {
    const k = kits.find((x) => x.id === id);
    setKit(id);
    setFound(null);
    if (!k) return;
    setName((n) => (n && !kits.some((x) => x.id === n) ? n : k.id));
    setPurpose(k.purpose);
    setSoul(k.soul);
    setEdits(k.edits);
    setGather(k.gather.join("\n"));
  };
  const save = () =>
    run(async () => {
      if (bring) {
        if (!found) {
          setFound((await client.lookAtBot(project.id, folder.trim())).found);
          return;
        }
        const w = whoOf(who);
        await client.importBot(project.id, {
          from: folder.trim(),
          name: name.trim(),
          ...(w.model ? { model: w.model } : { agent: w.agent ?? undefined }),
        });
      } else {
        await client.saveBot(project.id, {
          name: name.trim(),
          purpose: purpose.trim(),
          ...whoOf(who),
          agent_model: (agent && how.model) || null,
          effort: (agent && how.effort) || null,
          soul,
          edits,
          checks: edits ? linesOf(checks) : [],
          gather: linesOf(gather),
          google: use,
          max_minutes: count(minutes),
          max_cost_usd: count(cost),
          ...(bot ? {} : { new: true, template: from?.id, schedule: !!from?.schedule && timed }),
        });
      }
      remember(who);
      if (agent) rememberModel(agent.id, how.model);
      onSaved(name.trim());
    });
  const looking = bring && !found;
  const badDays = use.days != null && !(use.days >= 1 && use.days <= 31);
  const ready = looking
    ? !!folder.trim()
    : !!name.trim() && !!who && !badDays && !badCount(minutes) && !badCount(cost);
  // Beside the form and not in it: it is a form too.
  return (
    <>
      <Shell
        title={bot ? `Settings of ${bot.name}` : "New bot"}
        text="It waits until it is asked, answers one request at a time and never sees more than it needs."
        error={error}
        busy={busy}
        disabled={!ready}
        action={looking ? "Look" : bot ? "Save" : "Make it"}
        onClose={onClose}
        onAction={() => void save()}
      >
        {!bot && (
          <label className="block text-[12px] text-text-2">
            Start from
            <select value={kit} onChange={(e) => choose(e.target.value)} className={`mt-1 ${selectLook}`}>
              <option value={NONE}>Nothing</option>
              <optgroup label="Templates">
                {kits.map((k) => (
                  <option key={k.id} value={k.id}>
                    {k.name}
                  </option>
                ))}
              </optgroup>
              <option value={FOLDER}>A Hermes or OpenClaw folder…</option>
            </select>
          </label>
        )}
        {bring && (
          <>
            <Field
              label="Folder"
              autoFocus
              value={folder}
              onChange={(e) => {
                setFolder(e.target.value);
                setFound(null);
              }}
              placeholder="~/.hermes"
              hint="Its instructions, memory and schedules come along. Keys and passwords do not."
            />
            {found && <WhatIsThere found={found} />}
          </>
        )}
        {!looking && (
          <div className="grid grid-cols-2 gap-3">
            <Field
              label="Name"
              value={name}
              disabled={!!bot}
              onChange={(e) => setName(e.target.value.toLowerCase().replace(/[^a-z0-9-]/g, "-"))}
              placeholder="helper"
            />
            <WhoField
              label="Who"
              known={{ ...known, agents }}
              value={who}
              onChange={(w) => {
                setWho(w);
                // Another agent has other models.
                setHow({});
              }}
            />
          </div>
        )}
        {!bring && agent && (
          <HowFields
            client={client}
            // What it may do follows from who asked, and whose words are in it.
            agent={{ ...agent, can: { ...agent.can, edits: false, full: false, accounts: [] } }}
            how={how}
            onChange={setHow}
            watched={false}
          />
        )}
        {!bring && (
          <>
            <Field label="What it is for" value={purpose} onChange={(e) => setPurpose(e.target.value)} className="font-sans text-[13px]" />
            <Lines label="Instructions" value={soul} onChange={setSoul} rows={5} />
            <Lines
              label="Show it the output of"
              value={gather}
              onChange={setGather}
              placeholder="git log --oneline -20"
              hint="A command a line, run before each request. {n} is the first number in the request."
            />
            <GoogleFields
              google={google}
              use={use}
              onChange={setUse}
              onConnect={() => setConnecting(true)}
              onForget={() =>
                void run(async () => {
                  await client.disconnect("google").finally(look);
                })
              }
            />
            <label className="flex items-start gap-2 text-text-1">
              <input type="checkbox" className="mt-0.5" checked={edits} onChange={(e) => setEdits(e.target.checked)} />
              <span>
                It may change files
                <span className="block text-[11px] text-text-3">
                  In a workspace of its own, which you land. A request with other people's words in it only looks until
                  you approve.
                </span>
              </span>
            </label>
            {edits && (
              <Lines label="Checks that prove its work" value={checks} onChange={setChecks} placeholder="npm test" />
            )}
            <div className="grid grid-cols-2 gap-3">
              <Field
                label="Most minutes a request"
                inputMode="numeric"
                value={minutes}
                onChange={(e) => setMinutes(e.target.value)}
                placeholder="No limit"
              />
              <Field
                label="Most cost a request, US$"
                inputMode="decimal"
                value={cost}
                onChange={(e) => setCost(e.target.value)}
                placeholder="No limit"
              />
            </div>
            {from?.schedule && (
              <label className="flex items-start gap-2 text-text-1">
                <input type="checkbox" className="mt-0.5" checked={timed} onChange={(e) => setTimed(e.target.checked)} />
                <span>
                  {whenText(from.schedule[0])}, ask it: {from.schedule[1]}
                </span>
              </label>
            )}
          </>
        )}
      </Shell>
      {connecting && (
        <GoogleDialog client={client} google={google} look={look} write={use.drafts} onClose={() => setConnecting(false)} />
      )}
    </>
  );
}

function WhatIsThere({ found: f }: { found: BroughtBot }) {
  const has = [
    f.soul && "instructions",
    f.memory && "a memory",
    f.schedules.length > 0 && (f.schedules.length === 1 ? "1 schedule, off" : `${f.schedules.length} schedules, off`),
  ].filter(Boolean);
  return (
    <div className="rounded-[12px] border border-line p-3 text-[12px]">
      <div className="text-text-1">{has.length ? `Brings ${has.join(", ")}` : "Nothing to bring in that folder"}</div>
      {f.left_out.map((l) => (
        <div key={l} className="mt-1 text-text-3">
          Not brought: {l}
        </div>
      ))}
    </div>
  );
}

const FEISHU = "https://open.feishu.cn";

/** Lets a bot be asked from a service. */
export function ConnectDialog({
  client,
  project,
  bot,
  onClose,
  onDone,
}: {
  client: Client;
  project: Project;
  bot: BotDetail;
  onClose: () => void;
  onDone: () => void;
}) {
  const [service, setService] = useState<Service>("slack");
  const [key, setKey] = useState("");
  const [chats, setChats] = useState("");
  const [feishu, setFeishu] = useState(false);
  const { busy, error, run } = useRequest();
  const s = SERVICES.find((x) => x.id === service);
  const had = bot.lines.some((l) => l.service === service);
  const list = linesOf(chats);
  const ready = (!s?.key || had || !!key.trim()) && (!s?.must || list.length > 0);
  return (
    <Shell
      title={`Ask ${bot.name} from elsewhere`}
      text="Only people you let in are answered. Whoever else tries shows up on its page, and hears nothing."
      error={error}
      busy={busy}
      disabled={!ready}
      action={had ? "Connect again" : "Connect"}
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          await client.connectBot(project.id, bot.name, {
            service,
            chats: list,
            key: key.trim() || undefined,
            url: service === "lark" && feishu ? FEISHU : undefined,
          });
          onDone();
        })
      }
    >
      <Segments
        label="Service"
        value={service}
        onChange={(v) => {
          setService(v);
          setKey("");
          const line = bot.lines.find((l) => l.service === v);
          setChats(line?.chats.join("\n") ?? "");
          setFeishu(line?.url === FEISHU);
        }}
        options={SERVICES.map((x) => [x.id, x.name])}
      />
      {service === "lark" && (
        <label className="flex items-center gap-2 text-text-1">
          <input type="checkbox" checked={feishu} onChange={(e) => setFeishu(e.target.checked)} />
          It is on Feishu
        </label>
      )}
      {s?.key && (
        <Field
          label={s.key}
          type="password"
          value={key}
          onChange={(e) => setKey(e.target.value)}
          placeholder={had ? "Unchanged" : undefined}
          hint="Kept in this computer's keychain."
        />
      )}
      {s?.chats ? (
        <Lines label={s.chats} value={chats} onChange={setChats} hint={s.hint} />
      ) : (
        <p className="text-[12px] leading-relaxed text-text-2">{s?.hint}</p>
      )}
    </Shell>
  );
}

/** Who may ask it from elsewhere. */
export function PeopleDialog({
  client,
  project,
  bot,
  onClose,
  onDone,
}: {
  client: Client;
  project: Project;
  bot: BotDetail;
  onClose: () => void;
  onDone: () => Promise<void>;
}) {
  const [who, setWho] = useState("");
  const { busy, error, run } = useRequest();
  const change = (p: { allow: string } | { deny: string }) =>
    run(async () => {
      await client.botPeople(project.id, bot.name, p);
      await onDone();
    });
  return (
    <Shell
      title={`Who may ask ${bot.name}`}
      text="You always may. Whoever is taken off the list is not answered any more, and what they asked for stops."
      error={error}
      busy={busy}
      disabled={!/^[a-z]+:\S+$/.test(who.trim())}
      action="Let them ask"
      leave="Done"
      onClose={onClose}
      onAction={() => void change({ allow: who.trim() }).then((ok) => ok && setWho(""))}
    >
      {bot.who_can_ask.map((w) => (
        <div key={w} className="flex h-8 items-center text-text-1">
          <span className="min-w-0 flex-1 truncate font-mono text-[12px]">{w}</span>
          <IconButton label={`Take ${w} off the list`} disabled={busy} onClick={() => void change({ deny: w })}>
            <X />
          </IconButton>
        </div>
      ))}
      <Field
        label="Person or role"
        value={who}
        onChange={(e) => setWho(e.target.value)}
        placeholder="slack:U0123ABCD"
        hint="The service and who it is there. discord:role/123 lets in everybody with that role on Discord."
      />
    </Shell>
  );
}

/** Puts a bot in a folder of the list, or gives the folder another name. */
export function FolderDialog({
  title,
  value,
  folders,
  onClose,
  onSave,
}: {
  title: string;
  value: string;
  folders: string[];
  onClose: () => void;
  onSave: (folder: string | null) => Promise<void>;
}) {
  const [name, setName] = useState(value);
  const { busy, error, run } = useRequest();
  return (
    <Shell
      title={title}
      text="Folders only sort the list. A bot works the same in any of them."
      error={error}
      busy={busy}
      disabled={name.trim() === value}
      action="Save"
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          await onSave(name.trim() || null);
          onClose();
        })
      }
    >
      <Field
        label="Folder"
        autoFocus
        value={name}
        maxLength={40}
        list="folders"
        onChange={(e) => setName(e.target.value)}
        placeholder="In no folder"
      />
      <datalist id="folders">
        {folders.map((f) => (
          <option key={f} value={f} />
        ))}
      </datalist>
    </Shell>
  );
}

const sameMember = (a: RoomMember, b: RoomMember) => a.project === b.project && a.bot === b.bot;

/** Bots in one room can hand work to each other. */
export function RoomsDialog({
  client,
  project,
  bot,
  onClose,
}: {
  client: Client;
  project: Project;
  bot: string;
  onClose: () => void;
}) {
  const [rooms, setRooms] = useState<Room[] | null>(null);
  const [all, setAll] = useState<{ project: Project; bot: Bot }[]>([]);
  const [name, setName] = useState("");
  const { busy, error, run } = useRequest();
  useEffect(() => {
    void client.rooms().then(setRooms, () => setRooms([]));
    void client.projects().then(async (ps) => {
      const lists = await Promise.all(ps.map((p) => client.bots(p.id).catch(() => [])));
      setAll(ps.flatMap((p, i) => (lists[i] ?? []).map((b) => ({ project: p, bot: b }))));
    });
  }, [client]);
  const me: RoomMember = { project: project.id, bot };
  const mine = rooms?.filter((r) => r.members.some((m) => sameMember(m, me))) ?? [];
  const others = rooms?.filter((r) => !mine.includes(r)) ?? [];
  const save = (r: Room) => run(async () => setRooms(await client.saveRoom(r)));
  const label = (m: RoomMember) => {
    const p = all.find((x) => x.project.id === m.project)?.project.name;
    return m.project === project.id || !p ? m.bot : `${m.bot} in ${p}`;
  };
  const add = () => {
    const old = rooms?.find((r) => r.name === name);
    void save({ name, members: [...(old?.members ?? []), me] }).then((ok) => ok && setName(""));
  };
  return (
    <Shell
      title={`Who ${bot} works with`}
      text="Bots in the same room can hand work to each other, also between projects. What they pass on keeps its limits."
      error={error}
      busy={busy}
      disabled={!/^[a-z0-9-]+$/.test(name)}
      action={others.some((r) => r.name === name) ? "Join" : "Make a room"}
      leave="Done"
      onClose={onClose}
      onAction={add}
    >
      {mine.map((r) => {
        const free = all
          .map((x) => ({ project: x.project.id, bot: x.bot.name }))
          .filter((m) => !r.members.some((o) => o.bot === m.bot));
        return (
          <div key={r.name} className="rounded-[12px] border border-line p-3">
            <div className="text-[12px] font-medium text-text-1">{r.name}</div>
            {r.members.map((m) => (
              <div key={`${m.project}/${m.bot}`} className="flex h-8 items-center text-text-2">
                <span className="flex-1 truncate">{label(m)}</span>
                <IconButton
                  label={`Take ${m.bot} out of ${r.name}`}
                  disabled={busy}
                  onClick={() => void save({ ...r, members: r.members.filter((o) => !sameMember(o, m)) })}
                >
                  <X />
                </IconButton>
              </div>
            ))}
            {free.length > 0 && (
              <select
                aria-label={`Add a bot to ${r.name}`}
                value=""
                disabled={busy}
                onChange={(e) => {
                  const m = free[Number(e.target.value)];
                  if (m) void save({ ...r, members: [...r.members, m] });
                }}
                className={`mt-1 ${selectLook}`}
              >
                <option value="">Add a bot…</option>
                {free.map((m, i) => (
                  <option key={`${m.project}/${m.bot}`} value={i}>
                    {label(m)}
                  </option>
                ))}
              </select>
            )}
          </div>
        );
      })}
      <Field
        label="Room"
        value={name}
        list="rooms"
        onChange={(e) => setName(e.target.value.toLowerCase().replace(/[^a-z0-9-]/g, "-"))}
        placeholder="team"
        hint={others.length ? `There are also: ${others.map((r) => r.name).join(", ")}` : undefined}
      />
    </Shell>
  );
}
