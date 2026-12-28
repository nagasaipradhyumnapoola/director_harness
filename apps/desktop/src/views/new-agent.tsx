import { ChevronRight, FolderPlus, Folders, Plus, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Field, Lines, Segments, Shell, linesOf, useRequest } from "@/components/form";
import { HowFields, rememberModel } from "@/components/how";
import { lowOn } from "@/lib/usage";
import { Button } from "@/components/ui/button";
import { Input, Textarea } from "@/components/ui/input";
import { IconButton } from "@/components/ui/tip";
import { TARGET_KEY, WhoField, remember, selectLook, useKnown } from "@/components/who";
import type { AccountLimits, AgentHow, Client, Group, HostRow, Launcher, Launchers, Project, QuickCommand, WorkspaceFile } from "@/lib/api";
import { SHELL_KEY } from "@/lib/floating";
import { IN_WSL, type Side, agentsThere, firstSide, modeNow, modes, toKeep } from "@/lib/how";
import { memoryLimit } from "@/lib/terminal";
import { useWeb } from "@/views/browser";
import { MicButton } from "@/views/dictation";
import { PhoneField } from "@/views/phone";
import type { Asked } from "@/views/tile";

/** The choice that adds a quick command instead of opening a saved one. */
const NEW = "\u0000new";
/** The size a program starts with; its tile sends its own at once. */
export const START = { cols: 80, rows: 24 };
/** Set once the user chose to talk to agents in their terminals instead. */
const TALK_KEY = "octopus.agent.side";
/** Before the name of a machine that is made for the workspace. */
const OWN = "new:";
/** The Linux of WSL a project's agents were last started in. */
const WHERE_KEY = "octopus.agent.where";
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
  machine,
  onClose,
  onStarted,
}: {
  client: Client;
  project: Project;
  asked: Asked;
  /** Why the project cannot have workspaces. */
  noWorkspaces?: string;
  /** The machine the workspace that was asked for has for itself. */
  machine?: string;
  onClose: () => void;
  /** The tiles that are new. */
  onStarted: (keys: string[]) => void;
}) {
  const here = useKnown(client);
  const [kind, setKind] = useState<"agent" | "shell" | "saved" | "page" | "phone">(
    asked.command ? "saved" : asked.page ? "page" : asked.phone ? "phone" : "agent",
  );
  const [address, setAddress] = useState("");
  const [phone, setPhone] = useState("");
  const [profile, setProfile] = useState("");
  const [via, setVia] = useState("");
  const web = useWeb(client);
  const [target, setTarget] = useState(() => localStorage.getItem(TARGET_KEY) ?? "");
  const say = useRef<HTMLTextAreaElement>(null);
  const [task, setTask] = useState(asked.task ?? "");
  /** How it starts, once that was changed here. */
  const [how, setHow] = useState<{ who: string; how: AgentHow } | null>(null);
  /** Who else gets the same task. */
  const [others, setOthers] = useState<{ who: string; how?: AgentHow }[]>([]);
  const [sides, setSides] = useState<Record<string, Side>>({});
  const [race, setRace] = useState(true);
  const [projects, setProjects] = useState<Project[]>([]);
  /** The other projects this one task is over. */
  const [also, setAlso] = useState<string[]>([]);
  const [groups, setGroups] = useState<Group[]>([]);
  /** The name to save them under, while it is asked for. */
  const [naming, setNaming] = useState<string | null>(null);
  const { after } = asked;
  const [along, setAlong] = useState(true);
  // It goes on where the other one was.
  const [own, setOwn] = useState(!after);
  const [directed, setDirected] = useState(false);
  const [mates, setMates] = useState(false);
  const [checks, setChecks] = useState("");
  const [found, setFound] = useState<Launchers | null>(null);
  const [shell, setShell] = useState(() => localStorage.getItem(SHELL_KEY) ?? "");
  const [admin, setAdmin] = useState(false);
  const [hosts, setHosts] = useState<HostRow[]>([]);
  const [host, setHost] = useState(() => localStorage.getItem(`${WHERE_KEY}.${project.id}`) ?? "");
  /** The agents in each Linux of WSL that was looked into. */
  const [inWsl, setInWsl] = useState<Record<string, string[] | Error>>({});
  const [saved, setSaved] = useState<QuickCommand[]>([]);
  const [pick, setPick] = useState(asked.command ? NEW : "");
  const [name, setName] = useState(asked.command?.name ?? "");
  const [command, setCommand] = useState(asked.command?.line ?? "");
  const [limit, setLimit] = useState("");
  /** The branch its workspace goes on with, instead of a new one. */
  const [branch, setBranch] = useState("");
  const [branches, setBranches] = useState<string[]>([]);
  const [more, setMore] = useState(host !== "");
  const [file, setFile] = useState<WorkspaceFile | null>(null);
  const [limits, setLimits] = useState<AccountLimits[]>([]);
  const { busy, error, run } = useRequest();

  useEffect(() => {
    void client.launchers().then(setFound, () => {});
    void client.usage(7).then(
      (u) => setLimits(u.limits),
      () => {},
    );
    void client.projects().then(
      (all) => setProjects(all.filter((p) => p.id !== project.id)),
      () => {},
    );
    void client.groups().then(setGroups, () => {});
    void client.workspaceFile(project.id).then(setFile, () => {});
    void client.quickCommands(project.id).then(setSaved, () => {});
    if (!noWorkspaces && !asked.workspace && !after) void client.branches(project.id).then(setBranches, () => {});
    void client.hosts().then(
      (h) => setHosts(h.hosts),
      () => {},
    );
  }, [client, project.id, noWorkspaces, asked.workspace, after]);

  const isModel = (who: string) => who.includes("/");
  // A Linux of this computer: the same folders, with agents of its own.
  const linux =
    kind === "agent" && !isModel(target) && found?.shells.some((s) => s.id === host) ? host.slice(IN_WSL.length) : null;
  const there = linux === null ? undefined : inWsl[linux];
  useEffect(() => {
    if (linux === null) return;
    let gone = false;
    const put = (v: string[] | Error) => !gone && setInWsl((all) => ({ ...all, [linux]: v }));
    void client.agentsInside(linux).then(put, put);
    return () => {
      gone = true;
    };
  }, [client, linux]);
  const known =
    linux === null
      ? here
      : { ...here, agents: agentsThere(found?.agents ?? [], Array.isArray(there) ? there : []), seen: Array.isArray(there) };
  // The one used last, if it is still there; the first otherwise.
  const listed = [...known.agents.map((a) => a.id), ...known.models];
  const last = linux !== null && !known.agents.some((a) => a.id === target) ? "" : target;
  const chosen = last || (known.seen ? ((linux === null ? listed[0] : known.agents[0]?.id) ?? "") : "");
  // A machine the project's own commands make for the new workspace.
  const recipes = asked.workspace || after || noWorkspaces ? [] : (file?.machines ?? []);
  const fresh = recipes.find((m) => host === OWN + m.name)?.name;
  const isWatched = (who: string) => isModel(who) || (directed && linux === null && !fresh && !machine);
  const watched = kind === "agent" && isWatched(chosen);
  const rented = watched ? undefined : fresh;
  const away = host !== "" && !host.startsWith(IN_WSL) && !host.startsWith(OWN) && !watched;
  /** It works on another machine, one way or the other. */
  const far = away || !!rented || !!machine;
  const canOwn = !asked.workspace && !after && !noWorkspaces && !away;
  const makes = canOwn && (own || !!rented);
  // Another agent starts the way that is kept for it.
  const first = { who: chosen, how: how?.who === chosen ? how.how : undefined };
  /** Where it is talked to; nothing for one that only has a terminal. */
  const sideOf = (who: string): Side | null =>
    kind !== "agent" || isWatched(who) || far || !launcherOf(who)?.chat
      ? null
      : (sides[who] ?? firstSide(launcherOf(who)?.chat, localStorage.getItem(TALK_KEY)));
  const team = kind === "agent" && makes ? [first, ...others] : [first];
  const all = team.map((t) => t.who);
  const launcherOf = (who: string) => known.agents.find((a) => a.id === who);
  const howOf = (t: { who: string; how?: AgentHow }): AgentHow => t.how ?? launcherOf(t.who)?.can.now ?? {};
  const low = linux !== null ? [] : [...new Set(team.flatMap((t) => (t.who ? (lowOn(limits, t.who, howOf(t).account) ?? []) : [])))];
  const many = all.length;
  const anyWatched = kind === "agent" && all.some(isWatched);
  // One agent that is talked to: only that is started in a folder of several.
  const canSpan = kind === "agent" && makes && many === 1 && !isWatched(chosen) && !rented;
  const spans = canSpan ? also : [];
  // One branch is in one place, so only one agent goes on with it.
  const canBranch = makes && many === 1 && !anyWatched && !spans.length && branches.length > 0;
  const free = projects.filter((p) => !also.includes(p.id));
  /** Saved groups this project is in, by the others of each. */
  const saveds = groups.flatMap((g) => {
    const beside = g.projects.filter((p) => p.id !== project.id && projects.some((o) => o.id === p.id));
    return beside.length && beside.length < g.projects.length ? [{ name: g.name, beside }] : [];
  });
  const group = saveds.find((g) => g.beside.length === also.length && g.beside.every((p) => also.includes(p.id)));
  const saveGroup = async () => {
    if (!naming?.trim()) return;
    await client.saveGroup(naming.trim(), [project.id, ...spans]);
    setGroups(await client.groups());
    setNaming(null);
  };
  /** Claude Code can start others; only there and only when talked to. */
  const canTeam =
    kind === "agent" && chosen === "claude" && many === 1 && !watched && !far && linux === null && sideOf(chosen) !== "app";
  const shares = kind === "agent" && !watched && !far && !!launcherOf(chosen)?.can.shared;
  const anyOpen = kind !== "page" && kind !== "phone" && (kind !== "agent" || !all.every((who) => isWatched(who) || sideOf(who) === "app"));
  const lacking = all.find((who) => sideOf(who) === "app" && !launcherOf(who)?.chat?.ready);
  const savedName = pick === NEW || saved.some((q) => q.name === pick) ? pick : (saved[0]?.name ?? NEW);
  const adding = kind === "saved" && savedName === NEW;
  const capped = memoryLimit(limit);
  /** An agent can be started in one; for a shell, that is a kind of shell. */
  /** Neither works on the project itself. */
  const isShown = kind === "page" || kind === "phone";
  const wsls = kind === "agent" ? (found?.shells.filter((s) => s.id.startsWith(IN_WSL)) ?? []) : [];
  // A workspace is on this computer.
  const machines = asked.workspace || after ? [] : hosts;
  // One that is gone since leaves the usual one.
  const shellId = found?.shells.some((s) => s.id === shell) ? shell : found?.shells[0]?.id;
  const canAdmin = kind === "shell" && host === "" && found?.admin === "ready" && !shellId?.startsWith("wsl:");
  const unread = makes && !isShown && !!file?.acts && !file.trusted;
  const ready =
    unread && rented ? false : kind === "agent"
      ? all.every(Boolean) &&
        !lacking && (found !== null || !host.startsWith(IN_WSL)) && ((!anyWatched && many === 1) || !!task.trim() || (!!after && along))
      : kind === "phone"
        ? !!phone
        : kind === "shell" || !adding || (!!name.trim() && !!command.trim());

  const start = () =>
    run(async () => {
      if (kind === "page") {
        const place = asked.workspace;
        const t = await client.openWeb(project.id, { url: address.trim() || "about:blank", place, profile, machine: via });
        return onStarted([`web:${t.id}`]);
      }
      if (kind === "phone") {
        const p = await client.showPhone(project.id, phone);
        return onStarted([`phone:${p.id}`]);
      }
      const said = after && along ? after.text + (task.trim() || "Go on from there.") : task.trim();
      const where = asked.workspace ? { workspace: asked.workspace } : makes
          ? { new_workspace: true, branch: (canBranch && branch.trim()) || undefined }
          : {};
      if (adding) await client.saveQuickCommand(project.id, { name: name.trim(), command: command.trim() });
      // What was chosen last is how each starts from now on.
      if (kind === "agent")
        for (const t of [...team].reverse()) {
          const a = launcherOf(t.who);
          // In the app it may do what it cannot be told on its command line.
          const fits = a && modes(a.can, isWatched(t.who)).some(([m]) => m === t.how?.permissions);
          const keep = a && t.how && toKeep(a.can, fits ? t.how : { ...t.how, permissions: a.can.now.permissions });
          // Only what was picked: one that cannot chat says nothing of the rest.
          const picked = sides[t.who];
          if (picked) localStorage.setItem(TALK_KEY, picked);
          if (keep) await client.setAgent(t.who, keep);
          if (a) rememberModel(t.who, howOf(t).model);
        }
      const one = async (m: { who: string; how?: AgentHow }): Promise<{ key: string; place?: string | null }> => {
        const { who } = m;
        const a = kind === "agent" ? launcherOf(who) : undefined;
        const told = a && {
          model: a.can.model ? (howOf(m).model ?? "") : undefined,
          effort: a.can.efforts.length ? (howOf(m).effort ?? "") : undefined,
          permissions: a.can.edits || a.can.full ? modeNow(a.can, howOf(m), isWatched(who)) : undefined,
        };
        if (kind === "agent" && isWatched(who)) {
          const r = await client.startRun(project.id, {
            task: said,
            ...(isModel(who)
              ? { model: who }
              : { agent: who, agent_model: told?.model, effort: told?.effort, permissions: told?.permissions }),
            checks: linesOf(checks),
            ...where,
          });
          return { key: `run:${r.place ?? r.run}`, place: r.place };
        }
        if (a && sideOf(who) === "app") {
          const c = await client.openChat(project.id, {
            agent: who,
            prompt: said || undefined,
            permissions: modeNow(inApp(a).can, howOf(m), false),
            ...where,
            together: spans.length ? spans : undefined,
          });
          return { key: `chat:${c.id}`, place: c.place };
        }
        const t = await client.openTerminal(project.id, {
          ...(kind === "agent"
            ? {
                agent: who,
                prompt: said || undefined,
                ...told,
                team: (canTeam && mates) || undefined,
                shell: linux === null ? undefined : host,
              }
            : kind === "saved"
              ? { command: adding ? name.trim() : savedName }
              : far
                ? {}
                : { shell: shellId, admin: (admin && canAdmin) || undefined }),
          ...where,
          together: spans.length ? spans : undefined,
          host: away ? host : undefined,
          machine: rented,
          memory_mb: linux === null ? capped.mb : undefined,
          ...START,
        });
        // Its machine is made first, which its workspace shows.
        return { key: t.id ? `terminal:${t.id}` : `work:${t.place}`, place: t.place };
      };
      const ends = await Promise.allSettled(team.map(one));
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
      if (after?.chat) await client.chatDo(project.id, after.chat, { act: "close" }).catch(() => {});
      if (kind === "shell" && !far && shellId) localStorage.setItem(SHELL_KEY, shellId);
      if (kind === "agent") {
        // Where the project's agents live stays; a machine is chosen anew.
        if (linux !== null) localStorage.setItem(`${WHERE_KEY}.${project.id}`, host);
        else localStorage.removeItem(`${WHERE_KEY}.${project.id}`);
      }
      if (kind === "agent") all.forEach(remember);
      if (kind === "agent") remember(chosen);
      onStarted(started.map((x) => x.key));
    });

  /** An agent's fields, and where it is talked to. */
  const fields = (t: { who: string; how?: AgentHow }, put: (h: AgentHow) => void) => {
    const a = launcherOf(t.who);
    if (!a) return null;
    const side = sideOf(t.who);
    return (
      <>
        {side && (
          <Segments
            label={`How you talk to ${a.name}`}
            value={side}
            onChange={(s) => setSides({ ...sides, [t.who]: s })}
            options={[
              ["app", "Chat"],
              ["terminal", "Terminal"],
            ]}
          />
        )}
        <HowFields
          client={client}
          agent={side === "app" ? inApp(a) : a}
          how={howOf(t)}
          onChange={put}
          watched={isWatched(t.who)}
        />
        {side === "app" && a.chat && (!a.chat.ready || a.chat.install) && (
          <div className="flex items-center gap-3 rounded-[12px] border border-line px-3 py-2 text-[12px] text-text-2">
            <span className="min-w-0 flex-1">
              {a.chat.install ? (
                <>
                  {a.chat.ready
                    ? "It can chat as it is. With one more program it also asks you while it works:"
                    : `${a.name} needs one more program to chat:`}{" "}
                  <code className="break-words font-mono text-[11px] text-text-1">{a.chat.install}</code>
                </>
              ) : (
                `This ${a.name} cannot chat. A newer one may.`
              )}
            </span>
            {a.chat.install && (
              <Button
                type="button"
                size="sm"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    const x = await client.installChat(project.id, a.id, START);
                    onStarted([`terminal:${x.id}`]);
                  })
                }
              >
                Install in a terminal
              </Button>
            )}
          </div>
        )}
      </>
    );
  };

  return (
    <Shell
      title={after ? `Go on after ${after.from}` : asked.workspace ? `New agent in ${asked.workspace}` : "New agent"}
      text={
        after
          ? `Another agent takes over in ${asked.workspace ?? "the project's folder"}.${after.terminal || after.chat ? ` ${after.from} ends once it is there.` : ""}`
          : isShown
            ? `It is shown beside those who work on ${project.name}, and agents there can use it too.`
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
            ["page", "Web page"],
            ["phone", "Phone"],
          ]}
        />
      )}
      {kind === "agent" && (
        <>
          <div className="relative">
            <Textarea
              ref={say}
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
              className="block pr-10"
            />
            <span className="absolute bottom-1.5 right-1.5">
              <MicButton field={say} />
            </span>
          </div>
          <div className="flex flex-col gap-1.5">
            <WhoField label={linux === null ? "Who" : `Who, in ${linux}`} known={known} value={chosen} onChange={setTarget} />
            {linux !== null && !known.agents.length && (
              <p role="status" className="text-[12px] text-text-3">
                {there === undefined
                  ? `Looking for agents in ${linux}.`
                  : there instanceof Error
                    ? there.message
                    : `No agent is installed in ${linux}. Install one there and sign in to it first.`}
              </p>
            )}
            {fields(first, (h) => setHow({ who: chosen, how: h }))}
            {makes &&
              others.map((o, i) => {
                const put = (n: { who: string; how?: AgentHow }) => setOthers(others.map((x, k) => (k === i ? n : x)));
                return (
                  <div key={i} className="mt-1 flex flex-col gap-1">
                    <div className="flex items-center gap-1">
                      <WhoField
                        bare
                        className="min-w-0 flex-1"
                        label={`Who else, ${i + 1}`}
                        known={known}
                        value={o.who}
                        onChange={(who) => put({ who })}
                      />
                      <IconButton label="Leave this one out" onClick={() => setOthers(others.filter((_, k) => k !== i))}>
                        <X />
                      </IconButton>
                    </div>
                    {fields(o, (h) => put({ who: o.who, how: h }))}
                  </div>
                );
              })}
            {!away &&
              low.map((l) => (
                <p key={l} role="status" className="text-[12px] text-warning">
                  {l}
                </p>
              ))}
            {makes && many < MOST && !spans.length && (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                className="self-start"
                // The next one that has no part in it yet.
                onClick={() => setOthers([...others, { who: listed.find((l) => !all.includes(l)) ?? chosen }])}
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
            {canSpan &&
              !also.length &&
              saveds.map((g) => (
                <Button
                  key={g.name}
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="max-w-full self-start"
                  onClick={() => setAlso(g.beside.map((p) => p.id))}
                >
                  <Folders /> <span className="truncate">All of {g.name}</span>
                </Button>
              ))}
            {spans.length > 0 && (
              <>
                <p className="text-[11px] text-text-3">
                  It gets one folder with a copy of each. What it changes lands in all of them, or in none.
                </p>
                {naming !== null ? (
                  <div className="flex items-center gap-1">
                    <Input
                      autoFocus
                      aria-label="Name of the group"
                      placeholder="Name of the group"
                      value={naming}
                      onChange={(e) => setNaming(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === "Escape") {
                          e.stopPropagation();
                          setNaming(null);
                        }
                        // It is not the dialog that is sent off.
                        if (e.key !== "Enter") return;
                        e.preventDefault();
                        void run(saveGroup);
                      }}
                      className="min-w-0 flex-1"
                    />
                    <Button type="button" size="sm" disabled={busy || !naming.trim()} onClick={() => void run(saveGroup)}>
                      Save
                    </Button>
                  </div>
                ) : group ? (
                  <p className="flex items-center gap-1 text-[12px] text-text-2">
                    <Folders className="size-3.5 text-text-3" /> The group {group.name}
                    <IconButton
                      label="Forget this group"
                      onClick={() =>
                        void run(async () => {
                          await client.removeGroup(group.name);
                          setGroups(await client.groups());
                        })
                      }
                    >
                      <X />
                    </IconButton>
                  </p>
                ) : (
                  <Button type="button" size="sm" variant="ghost" className="self-start" onClick={() => setNaming("")}>
                    <Folders /> Save these as a group
                  </Button>
                )}
              </>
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
          <select value={shellId ?? ""} onChange={(e) => setShell(e.target.value)} className={`mt-1 ${selectLook}`}>
            {found?.shells.map((s) => (
              <option key={s.id} value={s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {canAdmin && (
        <label className="flex items-start gap-2 text-[13px] text-text-1">
          <input
            type="checkbox"
            className="mt-0.5 accent-white"
            checked={admin}
            onChange={(e) => setAdmin(e.target.checked)}
          />
          <span>
            As administrator
            <span className="block text-[11px] text-text-3">
              Windows asks you first. Every program that can use Octopus can then type in it: end it when you are done.
            </span>
          </span>
        </label>
      )}
      {kind === "shell" && host === "" && found?.admin === "off" && (
        <p className="text-[11px] text-text-3">
          To open one as administrator, turn on sudo in the developer settings of Windows, set to inline.
        </p>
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
      {kind === "phone" && <PhoneField client={client} value={phone} onChange={setPhone} />}
      {kind === "page" && (
        <>
          <Field
            label="Address"
            value={address}
            autoFocus
            onChange={(e) => setAddress(e.target.value)}
            placeholder="localhost:5173"
            hint={web?.why ?? (web ? `Shown by ${web.name}, without its window. Agents of the project can use it too.` : undefined)}
          />
          {(web?.profiles.length ?? 0) > 1 && (
            <label className="block text-[12px] text-text-2">
              Profile, with its cookies and sign-ins
              <select value={profile} onChange={(e) => setProfile(e.target.value)} className={`mt-1 ${selectLook}`}>
                <option value="">The usual one</option>
                {web?.profiles.map((p) => (
                  <option key={p} value={p}>
                    {p === "default" ? "Default" : p}
                  </option>
                ))}
              </select>
            </label>
          )}
          {hosts.length > 0 && (
            <label className="block text-[12px] text-text-2">
              Go through
              <select value={via} onChange={(e) => setVia(e.target.value)} className={`mt-1 ${selectLook}`}>
                <option value="">This computer</option>
                {hosts.map((h) => (
                  <option key={h.name} value={h.name}>
                    {`${h.name}, whose localhost it then is`}
                  </option>
                ))}
              </select>
            </label>
          )}
        </>
      )}
      {!asked.workspace && !after && !isShown && (
        <label className="flex items-start gap-2 text-text-1">
          <input
            type="checkbox"
            className="mt-0.5"
            checked={makes}
            disabled={!canOwn || !!rented}
            onChange={(e) => setOwn(e.target.checked)}
          />
          <span>
            In its own workspace
            <span className="block text-[11px] text-text-3">
              {noWorkspaces ??
                (away
                  ? `On ${host} it works in the project's folder there.`
                  : rented
                    ? "A copy of the project on a machine made for it, which takes a few minutes. Its work comes here on its own, and into the project when you land it."
                    : makes
                    ? "A copy of the project. Its work comes in when you land it, merged with everybody else's."
                    : "It changes the project's folder itself, and so may others at the same time.")}
            </span>
          </span>
        </label>
      )}
      {unread && file && (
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
      {kind === "agent" && linux === null && !fresh && !machine && !all.every(isModel) && !spans.length && (
        <label className="flex items-start gap-2 text-text-1">
          <input type="checkbox" className="mt-0.5" checked={directed} onChange={(e) => setDirected(e.target.checked)} />
          <span>
            Let Octopus see it through
            <span className="block text-[11px] text-text-3">
              Octopus checks the result and sends it back until the checks pass. You do not type to it.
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
      {(anyOpen || canBranch) && (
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
              {canTeam && (
                <label className="flex items-start gap-2 text-text-1">
                  <input type="checkbox" className="mt-0.5" checked={mates} onChange={(e) => setMates(e.target.checked)} />
                  <span>
                    It may start a team
                    <span className="block text-[11px] text-text-3">
                      {navigator.userAgent.includes("Windows")
                        ? "Others that work with it in the same workspace. On Windows, Claude Code keeps them in its own terminal."
                        : "Others that work with it in the same workspace, each in a tile of its own. They end with it."}
                    </span>
                  </span>
                </label>
              )}
              {shares && (
                <label className="flex items-start gap-2 text-text-1">
                  <input
                    type="checkbox"
                    className="mt-0.5"
                    checked={!!howOf(first).shared_server}
                    onChange={(e) =>
                      setHow({ who: chosen, how: { ...howOf(first), shared_server: e.target.checked || undefined } })
                    }
                  />
                  <span>
                    Share one server with your other {launcherOf(chosen)?.name} terminals
                    <span className="block text-[11px] text-text-3">
                      Takes less memory. One that runs already does not hear of new MCP servers, and cannot say when it is
                      done.
                    </span>
                  </span>
                </label>
              )}
              {anyOpen && (machines.length > 0 || wsls.length > 0 || recipes.length > 0) && (
                <label className="block text-[12px] text-text-2">
                  Where
                  <select
                    value={wsls.length || !host.startsWith(IN_WSL) ? host : ""}
                    onChange={(e) => {
                      setHost(e.target.value);
                      if (e.target.value.startsWith(IN_WSL) && isModel(target)) setTarget("");
                    }}
                    className={`mt-1 ${selectLook}`}
                  >
                    <option value="">This computer</option>
                    {wsls.map((s) => (
                      <option key={s.id} value={s.id}>
                        {s.name}
                      </option>
                    ))}
                    {recipes.map((m) => (
                      <option key={OWN + m.name} value={OWN + m.name}>
                        {`A new machine for it: ${m.name}`}
                      </option>
                    ))}
                    {machines.map((h) => (
                      <option key={h.name}>{h.name}</option>
                    ))}
                  </select>
                </label>
              )}
              {canBranch && (
                <>
                  <Field
                    label="Branch"
                    list="branches-there"
                    placeholder="A new one"
                    value={branch}
                    onChange={(e) => setBranch(e.target.value)}
                    hint="Go on with one that is there. It stays when the workspace goes."
                  />
                  <datalist id="branches-there">
                    {branches.map((b) => (
                      <option key={b} value={b} />
                    ))}
                  </datalist>
                </>
              )}
              {anyOpen && linux === null && (
                <Field
                  label="Memory limit"
                  placeholder="No limit"
                  value={limit}
                  onChange={(e) => setLimit(e.target.value)}
                  hint="In MB, or with GB after it. It ends, with all it started, when it uses more."
                />
              )}
            </div>
          )}
        </div>
      )}
    </Shell>
  );
}

/** In the app Octopus says what it may do, and its model is chosen in the
 *  chat, among those it names. */
const inApp = (a: Launcher): Launcher => ({ ...a, can: { ...a.can, model: false, edits: true, full: true } });

/** What the project's own file would do in the new workspace. It came with
 *  the repository, so nothing of it happens before the user has read it. */
function Unread({ file, busy, onAllow }: { file: WorkspaceFile; busy: boolean; onAllow: () => void }) {
  const [open, setOpen] = useState(false);
  const parts: [string, string[]][] = [
    ["Runs in each new workspace", file.setup],
    ["Opens beside the agent", file.terminals.map((t) => t.command)],
    ["Must pass before work lands", file.checks],
    ["Runs before a workspace goes", file.archive],
    [
      "Makes, stops and ends a machine for a workspace that is to have one",
      file.machines.flatMap((m) => [m.create, m.suspend, m.resume, m.destroy].filter((c): c is string => !!c)),
    ],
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
