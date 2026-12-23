import {
  Activity,
  Bot as BotIcon,
  Boxes,
  ChevronDown,
  Clock,
  Cloud,
  Columns3,
  Computer,
  FolderOpen,
  FolderPlus,
  Gauge,
  GitPullRequest,
  History,
  Inbox as InboxIcon,
  KeyRound,
  LifeBuoy,
  LayoutGrid,
  MessageSquare,
  PlugZap,
  Plus,
  Search,
  SquareActivity,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Guard } from "@/components/guard";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuChoice,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { IconButton, TipProvider } from "@/components/ui/tip";
import {
  type AgentNow,
  Client,
  type Connection,
  type InboxCounts,
  type InboxEntry,
  type Island,
  type Project,
  connect,
  saveManualConnection,
} from "@/lib/api";
import { tell } from "@/lib/app";
import { ISLAND_MODE_KEY, type IslandMode, type Tone, bucketLook, readIslandMode } from "@/lib/format";
import {
  type Layout,
  type Spot,
  type Tile,
  arrange,
  readLayout,
  readSpot,
  tileLook,
  tileTitle,
  tilesOf,
} from "@/lib/grid";
import { type Work, useWork } from "@/lib/hooks";
import { appKey } from "@/lib/keys";
import { tileOf } from "@/lib/running";
import { cn } from "@/lib/utils";
import { AgentGrid } from "@/views/agents";
import { BotsView, type Picked } from "@/views/bots";
import { ChatView } from "@/views/chat";
import { CloudView } from "@/views/cloud";
import { EnvironmentView } from "@/views/environment";
import { FilesView } from "@/views/files";
import { InboxView, chime } from "@/views/inbox";
import { LeaveReminder } from "@/views/leave";
import { NewAgent } from "@/views/new-agent";
import { type Jump, Palette } from "@/views/palette";
import { ProvidersView } from "@/views/providers";
import { ReportDialog } from "@/views/report";
import { ResourcesDialog } from "@/views/resources";
import { ReviewView } from "@/views/review";
import { RunningView } from "@/views/running";
import { SecretsDialog } from "@/views/secrets";
import { SessionsView } from "@/views/sessions";
import { ActivityView } from "@/views/tasks";
import type { Asked } from "@/views/tile";
import { VersionsView } from "@/views/versions";

const PROJECT_KEY = "director.project";

type Icon = typeof LayoutGrid;
/** The project's views. The first ones are tabs, the others in More. */
const TABS = [
  { id: "agents", label: "Agents", icon: LayoutGrid },
  { id: "review", label: "Review", icon: GitPullRequest },
  { id: "files", label: "Files", icon: FolderOpen },
  { id: "advisor", label: "Advisor", icon: MessageSquare },
  { id: "bots", label: "Bots", icon: BotIcon },
] as const satisfies { id: string; label: string; icon: Icon }[];
const MORE = [
  { id: "versions", label: "Time Machine", icon: Clock },
  { id: "environment", label: "Environment", icon: Boxes },
  { id: "cloud", label: "Cloud", icon: Cloud },
  { id: "activity", label: "Activity", icon: Activity },
] as const satisfies { id: string; label: string; icon: Icon }[];
type Tab = (typeof TABS)[number]["id"] | (typeof MORE)[number]["id"];
/** What is about this computer, not one project. */
type Page = "running" | "inbox" | "sessions" | "providers";

export function App() {
  const [conn, setConn] = useState<Connection | null | undefined>(undefined);
  useEffect(() => {
    connect()
      .then(setConn)
      .catch(() => setConn(null));
  }, []);
  if (conn === undefined) return <Splash text="Starting Director" />;
  if (conn === null) return <ConnectForm onDone={setConn} />;
  return (
    <TipProvider delayDuration={400}>
      <Workbench conn={conn} />
    </TipProvider>
  );
}

function Splash({ text }: { text: string }) {
  return (
    <div className="grid h-full place-items-center">
      <div className="flex items-center gap-2 text-text-1">
        <PixelGlyph tone="thinking" /> {text}
      </div>
    </div>
  );
}

/** Only outside the desktop app (a browser during development): the port
 *  and token of a running `director serve`. */
function ConnectForm({ onDone }: { onDone: (c: Connection) => void }) {
  const [port, setPort] = useState("7860");
  const [token, setToken] = useState("");
  return (
    <div className="grid h-full place-items-center">
      <div className="w-96 rounded-[18px] border border-line bg-surface-2 p-5">
        <div className="text-[15px] font-semibold text-text-1">Connect to director serve</div>
        <p className="mt-1 text-text-2">Paste the token from your Director home, server/token.</p>
        <Input className="mt-4 font-mono" value={port} onChange={(e) => setPort(e.target.value)} aria-label="Port" />
        <Input
          className="mt-2 font-mono"
          type="password"
          value={token}
          onChange={(e) => setToken(e.target.value)}
          placeholder="token"
          aria-label="Token"
        />
        <Button
          variant="default"
          className="mt-4 w-full"
          onClick={() => onDone(saveManualConnection(Number(port), token))}
          disabled={!/^\d+$/.test(port) || !token.trim()}
        >
          Connect
        </Button>
      </div>
    </div>
  );
}

const spotKey = (project: string) => `director.spot.${project}`;
const spotOf = (project: string | null) => {
  const all = [...TABS, ...MORE].map((t) => t.id);
  return readSpot(project && localStorage.getItem(spotKey(project)), all) as Spot & { tab: Tab };
};
const layoutKey = (project: string) => `director.grid.${project}`;

/** The user's arrangement of a project's grid, kept for the next time. */
function useLayout(project: string | null): [Layout, (l: Layout) => void] {
  const [all, setAll] = useState<Record<string, Layout>>({});
  const now = useMemo(
    () => (project ? (all[project] ?? readLayout(localStorage.getItem(layoutKey(project)))) : readLayout(null)),
    [all, project],
  );
  const set = useCallback(
    (l: Layout) => {
      if (!project) return;
      localStorage.setItem(layoutKey(project), JSON.stringify(l));
      setAll((old) => ({ ...old, [project]: l }));
    },
    [project],
  );
  return [now, set];
}

/** How an agent reads in the sidebar. The Orchestrator's and RSI's own
 *  tiles know more; here it is whether they are at work. */
function sideLook(t: Tile, work: Work): { tone: Tone; verb: string } {
  if (t.kind === "orchestrator" || t.kind === "rsi") {
    const on = work.runs.some((r) => r.what === t.kind && r.status === "running");
    return on ? { tone: "creating", verb: "Working" } : { tone: "idle", verb: "Idle" };
  }
  return tileLook(t, work.lanes);
}

function Workbench({ conn }: { conn: Connection }) {
  const client = useMemo(() => new Client(conn), [conn]);
  const [projects, setProjects] = useState<Project[] | null>(null);
  const [current, setCurrent] = useState<string | null>(() => localStorage.getItem(PROJECT_KEY));
  const [was] = useState(() => spotOf(current));
  const [tab, setTab] = useState<Tab>(was.tab);
  const [page, setPage] = useState<Page | null>(null);
  const [island, setIsland] = useState<Island | null>(null);
  const [inbox, setInbox] = useState<InboxCounts>({ unread: 0, needs_you: 0 });
  const [attach, setAttach] = useState<string | null>(null);
  const [quote, setQuote] = useState<string | null>(null);
  const onQuoteUsed = useCallback(() => setQuote(null), []);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [asked, setAsked] = useState<Asked | null>(null);
  const [finding, setFinding] = useState<"all" | "files" | null>(null);
  const [dialog, setDialog] = useState<"report" | "resources" | "secrets" | null>(null);
  const [active, setActive] = useState<string | null>(was.active);
  const [big, setBig] = useState<string | null>(was.big);
  const [review, setReview] = useState({ workspace: "", saved: false, n: 0 });
  const [file, setFile] = useState({ path: "", n: 0 });
  const [bot, setBot] = useState<{ picked: Picked | null; n: number }>({ picked: null, n: 0 });

  const refresh = useCallback(
    () =>
      client.projects().then(
        (p) => {
          setProjects(p);
          setError(null);
        },
        (e: Error) => setError(e.message),
      ),
    [client],
  );
  useEffect(() => {
    void refresh();
    void client.inbox().then(setInbox, () => {});
    return client.stream(null, {
      status: setIsland,
      inbox: setInbox,
      notify: (e, sound) => {
        if (sound) chime(e.kind);
        const body = [e.detail, e.project_name].filter(Boolean).join(" · ");
        void tell("notify", { title: e.title, body, urgent: e.kind === "needs_you" }).catch(() => {});
      },
    });
  }, [client, refresh]);
  useEffect(() => void tell("badge", { count: inbox.unread }).catch(() => {}), [inbox.unread]);

  const project = useMemo(
    () => projects?.find((p) => p.id === current) ?? projects?.[0] ?? null,
    [projects, current],
  );
  const id = project?.id ?? null;
  useEffect(() => {
    if (id) localStorage.setItem(PROJECT_KEY, id);
  }, [id]);
  useEffect(() => {
    if (id) localStorage.setItem(spotKey(id), JSON.stringify({ tab, active, big } satisfies Spot));
  }, [id, tab, active, big]);

  const work = useWork(client, id);
  const [layout, setLayout] = useLayout(id);
  const tiles = useMemo(
    () => arrange(tilesOf(work.terminals, work.runs, work.lanes.lanes, layout.hidden), layout.order),
    [work.terminals, work.runs, work.lanes.lanes, layout.hidden, layout.order],
  );

  const choose = (p: string) => {
    setCurrent(p);
    setPage(null);
    if (p !== id) {
      const there = spotOf(p);
      setTab(there.tab);
      setActive(there.active);
      setBig(there.big);
    }
  };
  const go = (t: Tab) => {
    setTab(t);
    setPage(null);
  };
  /** Shows one agent, wherever the user is. */
  const focus = useCallback((key: string) => {
    setTab("agents");
    setPage(null);
    setActive(key);
    setBig((b) => (b ? key : null));
    requestAnimationFrame(() => {
      document.querySelector(`[data-tile="${CSS.escape(key)}"]`)?.scrollIntoView({ block: "nearest" });
    });
  }, []);
  const onNew = useCallback((o?: Asked) => setAsked(o ?? {}), []);
  const onReview = useCallback((workspace: string, saved: boolean, of?: string) => {
    if (of) {
      setCurrent(of);
      setActive(null);
      setBig(null);
    }
    setReview((r) => ({ workspace, saved, n: r.n + 1 }));
    setTab("review");
    setPage(null);
  }, []);
  const onProject = useCallback((p: string) => {
    setCurrent(p);
    setActive(null);
    setBig(null);
    setTab("agents");
    setPage(null);
  }, []);
  const onAsk = useCallback((text: string) => {
    setQuote(text);
    setTab("advisor");
    setPage(null);
  }, []);
  const onFile = (path: string) => {
    setFile((f) => ({ path, n: f.n + 1 }));
    go("files");
  };
  const openEntry = (e: InboxEntry) => {
    choose(e.project);
    if (e.source === "automation" || e.bot) {
      const picked: Picked = e.bot ? { kind: "bot", name: e.bot, item: e.of } : { kind: "schedule", name: e.of };
      setBot((b) => ({ picked, n: b.n + 1 }));
      return go("bots");
    }
    const key =
      e.source === "terminal"
        ? `terminal:${e.of}`
        : e.source === "workspace"
          ? (tiles.find((t) => t.place === e.of)?.key ?? `work:${e.of}`)
          : null;
    if (key) focus(key);
    else go("agents");
  };

  const openAgent = (a: AgentNow) => {
    choose(a.project);
    const key = tileOf(a);
    if (key) focus(key);
    else go("bots");
  };

  const latest = useRef({ tiles, active, big, id, focus });
  latest.current = { tiles, active, big, id, focus };
  useEffect(() => {
    const down = (e: KeyboardEvent) => {
      const k = appKey(e, !!(e.target as HTMLElement | null)?.closest?.(".xterm"));
      if (!k || document.querySelector('[role="dialog"]')) return;
      e.preventDefault();
      const now = latest.current;
      switch (k.do) {
        case "palette":
          return setFinding("all");
        case "files":
          return now.id ? setFinding("files") : undefined;
        case "new":
          return now.id ? setAsked({}) : undefined;
        case "inbox":
          return setPage("inbox");
        case "big":
          return setBig(now.big ? null : (now.active ?? now.tiles[0]?.key ?? null));
        case "tile": {
          const t = now.tiles[k.n - 1];
          return t && now.focus(t.key);
        }
      }
    };
    window.addEventListener("keydown", down);
    return () => window.removeEventListener("keydown", down);
  }, []);

  const jumps: Jump[] = [
    ...tiles.map((t, i) => ({
      group: "Agents",
      name: tileTitle(t),
      hint: t.place,
      icon: <LiveDot tone={sideLook(t, work).tone} className="mx-[5px]" />,
      keys: i < 9 ? `Alt ${i + 1}` : undefined,
      run: () => focus(t.key),
    })),
    ...(project
      ? [
          { group: "Do", name: "New agent", icon: <Plus />, keys: "Ctrl Shift N", run: () => setAsked({}) },
          ...[...TABS, ...MORE].map((v) => ({
            group: "Go to",
            name: v.label,
            icon: <v.icon />,
            run: () => go(v.id),
          })),
          { group: "Go to", name: "Secrets", icon: <KeyRound />, run: () => setDialog("secrets") },
        ]
      : []),
    { group: "Go to", name: "Running agents", icon: <SquareActivity />, run: () => setPage("running") },
    { group: "Go to", name: "Inbox", icon: <InboxIcon />, keys: "Ctrl Shift I", run: () => setPage("inbox") },
    { group: "Go to", name: "Sessions", icon: <History />, run: () => setPage("sessions") },
    { group: "Go to", name: "Providers", icon: <PlugZap />, run: () => setPage("providers") },
    { group: "Go to", name: "Resources", icon: <Gauge />, run: () => setDialog("resources") },
    { group: "Go to", name: "Report a problem", icon: <LifeBuoy />, run: () => setDialog("report") },
    ...(projects ?? [])
      .filter((p) => p.id !== id)
      .map((p) => ({
        group: "Projects",
        name: p.name,
        hint: p.repo,
        icon: <FolderOpen />,
        run: () => choose(p.id),
      })),
  ];

  const inMore = MORE.find((m) => m.id === tab);
  const shown = page === null;
  return (
    <div className="flex h-full">
      <nav aria-label="Projects and agents" className="flex w-56 shrink-0 flex-col border-r border-line bg-surface-1">
        <div className="flex h-12 shrink-0 items-center gap-2 px-4">
          <PixelGlyph tone={island?.working ? "thinking" : "idle"} size={14} />
          <span className="text-[14px] font-semibold text-text-1">Director</span>
        </div>
        <div className="flex flex-col gap-0.5 px-2">
          <SideRow icon={Search} label="Search" onClick={() => setFinding("all")}>
            <kbd className="font-mono text-[11px] text-text-3">Ctrl K</kbd>
          </SideRow>
          <SideRow icon={SquareActivity} label="Running" on={page === "running"} onClick={() => setPage("running")} />
          <SideRow icon={InboxIcon} label="Inbox" on={page === "inbox"} onClick={() => setPage("inbox")}>
            {inbox.unread > 0 && (
              <span
                className={cn(
                  "rounded-full px-1.5 text-[11px]",
                  inbox.needs_you ? "bg-warning/15 text-warning" : "bg-surface-3 text-text-2",
                )}
              >
                {inbox.unread}
              </span>
            )}
          </SideRow>
        </div>
        <div className="mt-4 flex items-center justify-between pl-4 pr-2">
          <span className="text-[11px] text-text-3">Projects</span>
          <IconButton label="Add project" onClick={() => setAdding(true)}>
            <FolderPlus />
          </IconButton>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto px-2 pb-2">
          {projects?.map((p) => (
            <div key={p.id}>
              <button
                type="button"
                title={p.repo}
                aria-current={p.id === id && shown ? "page" : undefined}
                onClick={() => choose(p.id)}
                className={cn(
                  "flex h-8 w-full items-center gap-2 rounded-[8px] px-2 text-left outline-none hover:bg-surface-3 focus-visible:ring-2 focus-visible:ring-info/60",
                  p.id === id ? "font-medium text-text-1" : "text-text-2",
                )}
              >
                <FolderOpen className="size-4 shrink-0 text-text-3" />
                <span className="min-w-0 flex-1 truncate">{p.name}</span>
                {p.id !== id && <ProjectMark island={island} name={p.name} />}
              </button>
              {p.id === id && (
                <div className="mb-1 ml-3.5 border-l border-line pl-1.5">
                  {tiles.map((t) => {
                    const look = sideLook(t, work);
                    return (
                      <button
                        key={t.key}
                        type="button"
                        title={t.place ? `${tileTitle(t)} in ${t.place}` : tileTitle(t)}
                        onClick={() => focus(t.key)}
                        className={cn(
                          "flex h-7 w-full items-center gap-2 rounded-[8px] px-2 text-left text-[12px] text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
                          shown && tab === "agents" && active === t.key && "bg-surface-3 text-text-1",
                        )}
                      >
                        <LiveDot tone={look.tone} />
                        <span className="min-w-0 flex-1 truncate">{tileTitle(t)}</span>
                        {look.tone === "warning" && <span className="shrink-0 text-[11px] text-warning">{look.verb}</span>}
                      </button>
                    );
                  })}
                </div>
              )}
            </div>
          ))}
          {adding && (
            <AddProject
              client={client}
              onDone={(p) => {
                setAdding(false);
                if (p) {
                  void refresh();
                  choose(p.id);
                }
              }}
            />
          )}
        </div>
        {error && <div className="px-4 pb-2 text-[11px] text-danger">{error}</div>}
        <div className="border-t border-line p-2">
          <ComputerMenu page={page} onPage={setPage} onDialog={setDialog} />
        </div>
      </nav>

      <main className="flex min-w-0 flex-1 flex-col">
        {project && (
          <div className={cn("flex min-h-0 flex-1 flex-col", !shown && "hidden")}>
            <div className="flex h-12 shrink-0 items-center gap-1 border-b border-line px-3">
              <div role="tablist" aria-label={project.name} className="flex items-center gap-1">
                {TABS.map((t) => (
                  <button
                    key={t.id}
                    type="button"
                    role="tab"
                    aria-selected={tab === t.id}
                    onClick={() => go(t.id)}
                    className={cn(
                      "flex h-8 items-center gap-2 rounded-full px-3 text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
                      tab === t.id && "bg-surface-3 text-text-1",
                    )}
                  >
                    <t.icon className="size-4" /> {t.label}
                  </button>
                ))}
              </div>
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <button
                    type="button"
                    className={cn(
                      "flex h-8 items-center gap-1.5 rounded-full px-3 text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
                      inMore && "bg-surface-3 text-text-1",
                    )}
                  >
                    {inMore?.label ?? "More"} <ChevronDown className="size-3.5" />
                  </button>
                </DropdownMenuTrigger>
                <DropdownMenuContent align="start">
                  {MORE.map((m) => (
                    <DropdownMenuItem key={m.id} onSelect={() => go(m.id)}>
                      <m.icon /> {m.label}
                    </DropdownMenuItem>
                  ))}
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onSelect={() => setDialog("secrets")}>
                    <KeyRound /> Secrets
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
              <span className="flex-1" />
              {tab === "agents" && (
                <>
                  <DropdownMenu>
                    <DropdownMenuTrigger asChild>
                      <button
                        type="button"
                        aria-label="Agents side by side"
                        className="flex h-8 items-center gap-1.5 rounded-full px-3 text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
                      >
                        <Columns3 className="size-4" />
                      </button>
                    </DropdownMenuTrigger>
                    <DropdownMenuContent align="end">
                      <DropdownMenuLabel>Side by side</DropdownMenuLabel>
                      {[0, 1, 2, 3, 4].map((n) => (
                        <DropdownMenuChoice
                          key={n}
                          chosen={layout.columns === n}
                          onSelect={() => setLayout({ ...layout, columns: n, widths: [], heights: [] })}
                        >
                          {n === 0 ? "As the window allows" : n === 1 ? "One" : `Up to ${n}`}
                        </DropdownMenuChoice>
                      ))}
                    </DropdownMenuContent>
                  </DropdownMenu>
                  <Button variant="default" onClick={() => setAsked({})}>
                    <Plus /> New agent
                  </Button>
                </>
              )}
            </div>
            <div className="min-h-0 flex-1">
              {/* It stays while another view is open, so nobody's terminal starts over. */}
              <div className={cn("h-full p-1", tab !== "agents" && "hidden")}>
                <AgentGrid
                  key={project.id}
                  client={client}
                  project={project}
                  work={work}
                  tiles={tiles}
                  layout={layout}
                  onLayout={setLayout}
                  active={shown && tab === "agents" ? active : null}
                  onActive={setActive}
                  big={big}
                  onBig={setBig}
                  onNew={onNew}
                  onReview={onReview}
                  onProject={onProject}
                  onAsk={onAsk}
                />
              </div>
              <Guard key={tab} what={[...TABS, ...MORE].find((v) => v.id === tab)?.label ?? "This view"}>
                {tab === "review" && (
                  <ReviewView
                    key={`${project.id}.${review.n}`}
                    client={client}
                    project={project}
                    start={review.workspace}
                    saved={review.saved}
                  />
                )}
                {tab === "files" && (
                  <FilesView key={`${project.id}.${file.n}`} client={client} project={project} start={file.path} />
                )}
                {tab === "advisor" && (
                  <ChatView
                    key={project.id}
                    client={client}
                    project={project}
                    attach={attach}
                    onAttachUsed={() => setAttach(null)}
                    quote={quote}
                    onQuoteUsed={onQuoteUsed}
                  />
                )}
                {tab === "bots" && (
                  <BotsView key={`${project.id}.${bot.n}`} client={client} project={project} start={bot.picked} />
                )}
                {tab === "versions" && <VersionsView client={client} project={project} />}
                {tab === "environment" && (
                  <EnvironmentView
                    key={project.id}
                    client={client}
                    project={project}
                    onTerminal={() => {
                      void work.refresh();
                      go("agents");
                    }}
                  />
                )}
                {tab === "cloud" && <CloudView client={client} project={project} />}
                {tab === "activity" && <ActivityView client={client} project={project} />}
              </Guard>
            </div>
          </div>
        )}
        {page === "running" && <RunningView client={client} onOpen={openAgent} />}
        {page === "inbox" && <InboxView client={client} onOpen={openEntry} />}
        {page === "providers" && <ProvidersView client={client} />}
        {page === "sessions" && (
          <SessionsView
            client={client}
            onSideChat={(ref) => {
              setAttach(ref);
              go("advisor");
            }}
          />
        )}
        {shown && projects && !project && <Empty onAdd={() => setAdding(true)} />}
      </main>

      {asked && project && (
        <NewAgent
          client={client}
          project={project}
          asked={asked}
          noWorkspaces={work.lanes.unavailable}
          onClose={() => {
            setAsked(null);
            // Of several, some may have started before one failed.
            void work.refresh();
          }}
          onStarted={(keys) => {
            setAsked(null);
            void work.refresh().then(() => keys[0] && focus(keys[0]));
          }}
        />
      )}
      {finding && (
        <Palette
          client={client}
          project={id}
          jumps={jumps}
          files={finding === "files"}
          onFile={onFile}
          onClose={() => setFinding(null)}
        />
      )}
      {dialog === "resources" && (
        <ResourcesDialog
          client={client}
          onClose={() => {
            setDialog(null);
            void work.refresh();
          }}
        />
      )}
      {dialog === "report" && <ReportDialog client={client} onClose={() => setDialog(null)} />}
      {dialog === "secrets" && project && (
        <SecretsDialog client={client} project={project} onClose={() => setDialog(null)} />
      )}
      <LeaveReminder client={client} />
    </div>
  );
}

function SideRow({
  icon: Icon,
  label,
  on,
  onClick,
  children,
}: {
  icon: Icon;
  label: string;
  on?: boolean;
  onClick: () => void;
  children?: React.ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-current={on ? "page" : undefined}
      className={cn(
        "flex h-8 items-center gap-2.5 rounded-[8px] px-2 text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
        on && "bg-surface-3 text-text-1",
      )}
    >
      <Icon className="size-4" />
      <span className="flex-1 text-left">{label}</span>
      {children}
    </button>
  );
}

const ISLAND: [IslandMode, string][] = [
  ["always", "Always"],
  ["needs", "When something needs me"],
  ["off", "Never"],
];

/** What is about this computer rather than one project. */
function ComputerMenu({
  page,
  onPage,
  onDialog,
}: {
  page: Page | null;
  onPage: (p: Page) => void;
  onDialog: (d: "report" | "resources") => void;
}) {
  const [mode, setMode] = useState<IslandMode>(() => readIslandMode(localStorage.getItem(ISLAND_MODE_KEY)));
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          className={cn(
            "flex h-8 w-full items-center gap-2.5 rounded-[8px] px-2 text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
            (page === "sessions" || page === "providers") && "bg-surface-3 text-text-1",
          )}
        >
          <Computer className="size-4" />
          <span className="flex-1 text-left">
            {page === "sessions" ? "Sessions" : page === "providers" ? "Providers" : "This computer"}
          </span>
          <ChevronDown className="size-3.5 text-text-3" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" side="top" className="w-56">
        <DropdownMenuItem onSelect={() => onPage("providers")}>
          <PlugZap /> Providers
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onPage("sessions")}>
          <History /> Sessions
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onDialog("resources")}>
          <Gauge /> Resources
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onDialog("report")}>
          <LifeBuoy /> Report a problem
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuLabel>Status island over other apps</DropdownMenuLabel>
        {ISLAND.map(([m, label]) => (
          <DropdownMenuChoice
            key={m}
            chosen={mode === m}
            onSelect={() => {
              localStorage.setItem(ISLAND_MODE_KEY, m);
              setMode(m);
            }}
          >
            {label}
          </DropdownMenuChoice>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Another project at work or in need, seen from here. */
function ProjectMark({ island, name }: { island: Island | null; name: string }) {
  const item = island?.items.find((i) => i.project === name);
  return item ? <LiveDot tone={bucketLook(item.bucket).tone} /> : null;
}

function AddProject({ client, onDone }: { client: Client; onDone: (p: Project | null) => void }) {
  const [repo, setRepo] = useState("");
  const [error, setError] = useState<string | null>(null);
  const add = () =>
    client
      .addProject(repo.trim())
      .then(onDone)
      .catch((e: Error) => setError(e.message));
  return (
    <div className="mt-1 px-1">
      <Input
        autoFocus
        value={repo}
        onChange={(e) => setRepo(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") void add();
          if (e.key === "Escape") onDone(null);
        }}
        onBlur={() => !repo.trim() && onDone(null)}
        placeholder="Folder path, then Enter"
        aria-label="Folder of the project"
        className="font-mono text-[12px]"
      />
      {error && <div className="mt-1 text-[11px] text-danger">{error}</div>}
    </div>
  );
}

function Empty({ onAdd }: { onAdd: () => void }) {
  return (
    <div className="grid h-full place-items-center">
      <div className="text-center">
        <div className="text-[15px] font-semibold text-text-1">Add a project to start</div>
        <p className="mt-1 text-text-2">Any folder with code. Director keeps its state outside it.</p>
        <Button variant="default" className="mt-4" onClick={onAdd}>
          <FolderPlus /> Choose a folder
        </Button>
      </div>
    </div>
  );
}
