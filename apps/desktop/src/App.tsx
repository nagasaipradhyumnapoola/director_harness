import {
  Activity,
  AppWindow,
  Bell,
  Bot as BotIcon,
  Boxes,
  Blocks,
  ChartColumn,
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
  MessageSquarePlus,
  PictureInPicture2,
  PlugZap,
  Plus,
  Puzzle,
  Search,
  Settings2,
  Smartphone,
  SquareActivity,
  Globe,
  Undo2,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Logo } from "@/components/logo";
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
import { TARGET_KEY } from "@/components/who";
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
import { setOpener, tell } from "@/lib/app";
import { LINKS_AS } from "@/lib/choice";
import { webChanged } from "@/lib/browser";
import { chatters } from "@/lib/chat";
import { computerChanged } from "@/lib/computer";
import { sshChanged } from "@/lib/ssh";
import { type Tone, bucketLook } from "@/lib/format";
import {
  EMPTY,
  type Layout,
  type Spot,
  type Tile,
  arrange,
  asTab,
  fileKey,
  filesOf,
  inFront,
  inPlaceOf,
  machineOf,
  readLayout,
  readSpot,
  tileLook,
  tileTitle,
  tilesOf,
  withoutFloating,
  pagesOf,
  pagesTogether,
  phonesOf,
} from "@/lib/grid";
import { NONE, type Work, usePoll, useWork } from "@/lib/hooks";
import { pressed } from "@/lib/dictation";
import { appKey, shortcut, useKeys } from "@/lib/keys";
import { keyOf, onUnsaved, unsaved } from "@/lib/doc";
import {
  type Ask,
  MAIN,
  askWindow,
  closeHere,
  freeName,
  here,
  keepWindows,
  nameHere,
  titleFor,
  moved,
  onAsked,
  openWindow,
  ownKey,
  setWindows,
  shareUnsaved,
  useWindows,
  wholeOf,
  windowOf,
  windowsNow,
  without,
} from "@/lib/windows";
import { type PluginTab, refreshPlugins, tabOf, usePlugins, viewOf } from "@/lib/plugins";
import { looksAt } from "@/lib/focus";
import { nextOf, putOff, tileOf } from "@/lib/running";
import { syncSettings } from "@/lib/portable";
import { type Place, SECTIONS } from "@/lib/settings";
import { cn } from "@/lib/utils";
import { AgentGrid } from "@/views/agents";
import { BotsView, type Picked } from "@/views/bots";
import { ChatView } from "@/views/chat";
import { CloudView } from "@/views/cloud";
import { PermissionCard } from "@/views/computer";
import { SshQuestions } from "@/views/ssh";
import { ListeningPill } from "@/views/dictation";
import { EnvironmentView } from "@/views/environment";
import { FilesView } from "@/views/files";
import { InboxView, chime } from "@/views/inbox";
import { Background } from "@/views/background";
import { LayoutItems, LayoutsDialog } from "@/views/layouts";
import { CloseReminder, LeaveReminder } from "@/views/leave";
import { UpdateDialog, UpdateRow } from "@/views/update";
import { SHELL_KEY } from "@/lib/floating";
import { Floating } from "@/views/floating";
import { NewAgent, START } from "@/views/new-agent";
import { type Jump, Palette } from "@/views/palette";
import { PluginPage } from "@/views/plugins";
import { ProvidersView } from "@/views/providers";
import { ReportDialog } from "@/views/report";
import { ResourcesDialog } from "@/views/resources";
import { ReviewView } from "@/views/review";
import { RunningView } from "@/views/running";
import { useWords, Words } from "@/views/word";
import { SecretsDialog } from "@/views/secrets";
import { SessionsView } from "@/views/sessions";
import { SettingsView } from "@/views/settings";
import { McpView } from "@/views/mcp";
import { UsageView } from "@/views/usage";
import { ActivityView } from "@/views/tasks";
import type { Asked, Next } from "@/views/tile";
import { VersionsView } from "@/views/versions";

const PROJECT_KEY = "octopus.project";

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
type Tab = (typeof TABS)[number]["id"] | (typeof MORE)[number]["id"] | PluginTab;
/** What is about this computer, not one project. */
type Page = "running" | "inbox" | "sessions" | "providers" | "mcp" | "usage" | "settings";

/** Those that are in the menu of this computer. */
const HERE: Partial<Record<Page, string>> = {
  sessions: "Sessions",
  providers: "Providers",
  mcp: "MCP servers",
  usage: "Usage",
  settings: "Settings",
};

export function App() {
  const [conn, setConn] = useState<Connection | null | undefined>(undefined);
  useEffect(() => {
    connect()
      .then(setConn)
      .catch(() => setConn(null));
  }, []);
  if (conn === undefined) return <Splash text="Starting Octopus" />;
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
 *  and token of a running `octopus serve`. */
function ConnectForm({ onDone }: { onDone: (c: Connection) => void }) {
  const [port, setPort] = useState("7860");
  const [token, setToken] = useState("");
  return (
    <div className="grid h-full place-items-center">
      <div className="w-96 rounded-[18px] border border-line bg-surface-2 p-5">
        <Logo height={56} className="mb-4" />
        <div className="text-[15px] font-semibold text-text-1">Connect to octopus serve</div>
        <p className="mt-1 text-text-2">Paste the token from your Octopus home, server/token.</p>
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

const spotKey = (project: string) => ownKey(`octopus.spot.${project}`);
const spotOf = (project: string | null) => {
  const all = [...TABS, ...MORE].map((t) => t.id);
  return readSpot(project && localStorage.getItem(spotKey(project)), all) as Spot & { tab: Tab };
};
const layoutKey = (project: string) => ownKey(`octopus.grid.${project}`);

/** The user's arrangement of a project's grid, kept for the next time. */
function useLayout(project: string | null): [Layout, (l: Layout) => void, (project: string, files: string[]) => void] {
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
  /** Takes in the files another window had. */
  const bring = useCallback((of: string, files: string[]) => {
    setAll((old) => {
      const l = old[of] ?? readLayout(localStorage.getItem(layoutKey(of)));
      const next = { ...l, files: [...new Set([...l.files, ...files])] };
      localStorage.setItem(layoutKey(of), JSON.stringify(next));
      return { ...old, [of]: next };
    });
  }, []);
  return [now, set, bring];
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
  const [current, setCurrent] = useState<string | null>(
    () => windowsNow()[here]?.project ?? localStorage.getItem(PROJECT_KEY),
  );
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
  /** Tiles that were just started, to be shown as soon as they are there. */
  const [started, setStarted] = useState<string[]>([]);
  const [again, setAgain] = useState(0);
  const [finding, setFinding] = useState<"all" | "files" | null>(null);
  const [dialog, setDialog] = useState<"report" | "resources" | "secrets" | "layouts" | null>(null);
  const [setting, setSetting] = useState<{ id?: string; n: number }>({ n: 0 });
  useKeys();
  const [active, setActive] = useState<string | null>(was.active);
  const [big, setBig] = useState<string | null>(was.big);
  const [review, setReview] = useState({ workspace: "", saved: false, n: 0 });
  const [file, setFile] = useState<{ path: string; line?: number; n: number }>({ path: "", n: 0 });
  const plugins = usePlugins();
  usePoll(useCallback(() => refreshPlugins(client), [client]), 15_000);
  // One window does it for all: they share what they keep.
  usePoll(useCallback(() => syncSettings(client), [client]), 3000, here === MAIN);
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
  const { words, say, drop } = useWords();
  useEffect(() => {
    void refresh();
    void client.inbox().then(setInbox, () => {});
    return client.stream(null, {
      // What was settled while the server was away is not said again.
      open: (up) => {
        if (!up) return;
        webChanged();
        computerChanged();
        sshChanged();
      },
      status: setIsland,
      inbox: setInbox,
      browser: webChanged,
      computer: computerChanged,
      ssh: sshChanged,
      notify: (e, sound) => {
        // Said once, however many windows there are.
        if (here !== MAIN) return;
        // The question of an app is on the screen itself.
        const key = `${e.source}:${e.of}`;
        if (document.hasFocus() && e.source !== "computer" && !(latest.current.active === key && looksAt(key))) say(e);
        if (sound) chime(e.kind);
        const body = [e.detail, e.project_name].filter(Boolean).join(" · ");
        void tell("notify", { title: e.title, body, urgent: e.kind === "needs_you" }).catch(() => {});
      },
    });
  }, [client, refresh, say]);
  // A file dropped beside what takes files would replace the app with it.
  useEffect(() => {
    const keep = (e: DragEvent) => {
      if (e.dataTransfer?.types.includes("Files") && !e.defaultPrevented) {
        e.preventDefault();
        e.dataTransfer.dropEffect = "none";
      }
    };
    window.addEventListener("dragover", keep);
    window.addEventListener("drop", keep);
    return () => {
      window.removeEventListener("dragover", keep);
      window.removeEventListener("drop", keep);
    };
  }, []);
  useEffect(() => {
    if (here === MAIN) void tell("badge", { count: inbox.unread }).catch(() => {});
  }, [inbox.unread]);

  const project = useMemo(
    () => projects?.find((p) => p.id === current) ?? projects?.[0] ?? null,
    [projects, current],
  );
  const id = project?.id ?? null;
  useEffect(() => {
    if (id && here === MAIN) localStorage.setItem(PROJECT_KEY, id);
  }, [id]);
  useEffect(() => {
    if (id) localStorage.setItem(spotKey(id), JSON.stringify({ tab, active, big } satisfies Spot));
  }, [id, tab, active, big]);

  const work = useWork(client, id);
  const [arranged, setLayout, bringFiles] = useLayout(id);
  const pages = useMemo(() => pagesOf(work.pages), [work.pages]);
  const layout = useMemo(() => pagesTogether(arranged, pages), [arranged, pages]);
  const windows = useWindows();
  /** The project's tiles in all windows; the files are this one's. */
  const every = useMemo(
    () => [
      ...tilesOf(work.terminals, work.runs, work.lanes.lanes, layout.hidden, work.chats, work.lanes.machines),
      ...pages,
      ...phonesOf(work.phones),
      ...filesOf(layout.files),
    ],
    [pages, work.phones, work.terminals, work.chats, work.runs, work.lanes.lanes, work.lanes.machines, layout.hidden, layout.files],
  );
  const ownerOf = useCallback(
    (t: { key: string; place?: string }) => (id && !t.key.startsWith("file:") ? windowOf(windows, id, t) : here),
    [windows, id],
  );
  const all = useMemo(() => {
    const over = here === MAIN || !id ? undefined : readLayout(localStorage.getItem(`octopus.grid.${id}`)).floating;
    return arrange(
      every.filter((t) => ownerOf(t) === here && t.key !== over),
      layout.order,
    );
  }, [every, ownerOf, layout.order, id]);
  /** Those another window has. */
  const away = useMemo(() => every.filter((t) => ownerOf(t) !== here), [every, ownerOf]);
  const elsewhere = here === MAIN && id ? wholeOf(windows, id) : null;
  const tiles = useMemo(() => withoutFloating(all, layout.floating), [all, layout.floating]);
  const floating = work.terminals.find((t) => `terminal:${t.id}` === layout.floating);
  const [floats, setFloats] = useState(false);
  const opening = useRef(false);
  /** Shows the floating terminal, hides it, or opens the first one. */
  const float = async () => {
    if (floating?.running) return setFloats((on) => !on);
    if (!id || opening.current) return;
    opening.current = true;
    try {
      if (floating) await client.closeTerminal(id, floating.id);
      const { shells } = await client.launchers();
      const last = localStorage.getItem(SHELL_KEY);
      const shell = shells.find((s) => s.id === last)?.id;
      const t = await client.openTerminal(id, { shell, ...START });
      setLayout({ ...layout, floating: `terminal:${t.id}` });
      setFloats(true);
      await work.refresh();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      opening.current = false;
    }
  };

  const choose = (p: string) => {
    if (here !== MAIN && p !== id) return askWindow(MAIN, { project: p });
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
  const latest = useRef<{
    tiles: Tile[];
    active: string | null;
    big: string | null;
    id: string | null;
    floating?: string;
    layout: Layout;
    setLayout: (l: Layout) => void;
    every: Tile[];
    focus: (key: string) => void;
    float: () => Promise<void>;
    openSettings: (id?: string) => void;
  }>({ tiles, every, active, big, id, layout, setLayout, focus: () => {}, float, openSettings: () => {} });
  /** Shows one agent, wherever the user is; `changed` is the grid as it is
   *  to be then. */
  const focus = useCallback((key: string, changed?: Layout) => {
    const now = latest.current;
    if (key === now.floating) return setFloats(true);
    const its = now.id && !key.startsWith("file:") && (now.every.find((t) => t.key === key) ?? { key });
    const at = its && now.id ? windowOf(windowsNow(), now.id, its) : here;
    if (at !== here) return askWindow(at, { tile: key });
    const l = inFront(changed ?? now.layout, key);
    if (l !== now.layout) now.setLayout(l);
    setTab("agents");
    setPage(null);
    setActive(key);
    setBig((b) => (b ? key : null));
    requestAnimationFrame(() => {
      document.querySelector(`[data-tile="${CSS.escape(key)}"]`)?.scrollIntoView({ block: "nearest" });
    });
  }, []);
  const openSettings = (at?: string) => {
    if (here !== MAIN) return askWindow(MAIN, { settings: at ?? null });
    setSetting((s) => ({ id: at, n: s.n + 1 }));
    setPage("settings");
  };
  /** Leads to a setting that is made somewhere else. */
  const openPlace = (p: Place) => {
    switch (p) {
      case "new":
        go("agents");
        return id ? setAsked({}) : undefined;
      case "resources":
      case "report":
        return setDialog(p);
      case "secrets":
        return id ? setDialog(p) : go("agents");
      case "inbox":
      case "providers":
      case "mcp":
      case "usage":
        return setPage(p);
      default:
        return go(p);
    }
  };
  latest.current = {
    tiles,
    every,
    active,
    big,
    id,
    floating: floating && layout.floating,
    layout,
    setLayout,
    focus,
    float,
    openSettings,
  };
  /** Shows a file as a tile, or as a tab of one. */
  const besideAgents = useCallback(
    (path: string, by?: string) => {
      const { layout: l } = latest.current;
      const key = fileKey(path);
      const more = l.files.includes(path) ? l : { ...l, files: [...l.files, path] };
      focus(key, by && more !== l ? asTab(more, by, key) : more);
    },
    [focus],
  );
  /** Shows a new tile where it belongs, once it is there. */
  const { refresh: look } = work;
  const onNext = useCallback(
    (key: string, at: Next) => {
      const { layout: l, tiles: all, setLayout: put } = latest.current;
      put("beside" in at ? asTab(l, at.beside, key) : inPlaceOf(l, all, at.insteadOf, key));
      setStarted([key]);
      void look();
    },
    [look],
  );
  const chatting = useRef(false);
  /** Opens a chat in a workspace of its own, so that no two are in each
   *  other's way: as a tab of the tile `by`, with the agent of that one
   *  unless another is named. */
  const newChat = async (agent?: string, by?: string) => {
    if (!id || chatting.current) return;
    chatting.current = true;
    try {
      const at = tiles.find((t) => t.key === (by ?? active));
      const its = at?.kind === "chat" ? at.chat.agent : at?.kind === "terminal" ? at.terminal.agent : undefined;
      const first = agent ?? its ?? localStorage.getItem(TARGET_KEY) ?? undefined;
      const [one] = chatters((await client.launchers()).agents, first);
      if (!agent && !one) return setAsked({});
      const c = await client.openChat(id, {
        agent: agent ?? one?.id ?? "",
        new_workspace: !work.lanes.unavailable,
      });
      if (at && its) return onNext(`chat:${c.id}`, { beside: at.key });
      setStarted([`chat:${c.id}`]);
      void look();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      chatting.current = false;
    }
  };
  /** Opens what was closed last, as it was. */
  const reopen = async () => {
    if (!id || chatting.current) return;
    chatting.current = true;
    try {
      const [last] = await client.closed(id);
      if (!last) return setError("Nothing was closed that could be opened again.");
      const o = await client.reopen(id, last.key, START);
      setStarted([o.chat ? `chat:${o.chat.id}` : `terminal:${o.terminal!.id}`]);
      void look();
    } catch (e) {
      setError((e as Error).message);
    } finally {
      chatting.current = false;
    }
  };
  const undo = useRef(reopen);
  undo.current = reopen;
  const chat = useRef(newChat);
  chat.current = newChat;
  const onChat = useCallback((agent: string, by: string) => void chat.current(agent, by), []);
  // A link of an agent opens a page beside it.
  const openWeb = useRef<(url: string, at: { place?: string; machine?: string }) => void>(() => {});
  openWeb.current = (url, at) => {
    if (!id) return;
    void client.openWeb(id, { url, ...at }).then(
      (t) => {
        const key = `web:${t.id}`;
        const from = latest.current.active;
        if (LINKS_AS.now() === "tab" && from) return onNext(key, { beside: from });
        setStarted([key]);
        void work.refresh();
      },
      (e: Error) => setError(e.message),
    );
  };
  useEffect(() => {
    setOpener((url, at) => openWeb.current(url, at));
    return () => setOpener(null);
  }, []);
  const onNew = useCallback((o?: Asked) => setAsked(o ?? {}), []);
  const onReview = useCallback((workspace: string, saved: boolean, of?: string) => {
    if (of && here !== MAIN && of !== latest.current.id) return askWindow(MAIN, { project: of });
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
    if (here !== MAIN && p !== latest.current.id) return askWindow(MAIN, { project: p });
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
  const onFile = (path: string, line?: number) => {
    setFile((f) => ({ path, line, n: f.n + 1 }));
    go("files");
  };
  const openEntry = (e: InboxEntry) => {
    // The question is where it always is.
    if (e.source === "computer") return setAgain((n) => n + 1);
    choose(e.project);
    if (e.source === "automation" || e.bot) {
      const picked: Picked = e.bot ? { kind: "bot", name: e.bot, item: e.of } : { kind: "schedule", name: e.of };
      setBot((b) => ({ picked, n: b.n + 1 }));
      return go("bots");
    }
    const key =
      e.source === "terminal" || e.source === "chat"
        ? `${e.source}:${e.of}`
        : e.source === "rsi"
          ? "rsi"
        : e.source === "workspace"
          ? (tiles.find((t) => t.place === e.of)?.key ?? `work:${e.of}`)
          : null;
    if (key) focus(key);
    else go("agents");
  };

  const asks = useRef<(a: Ask) => void>(() => {});
  asks.current = (a) => {
    const named = a.named && projects?.find((p) => p.name === a.named)?.id;
    if (named) {
      choose(named);
      go("agents");
    }
    if (a.project) choose(a.project);
    if (a.tile) focus(a.tile);
    if (a.file) besideAgents(a.file);
    if (a.settings !== undefined) openSettings(a.settings ?? undefined);
  };
  useEffect(() => onAsked((a) => asks.current(a)), []);
  // The main window brings the others back when the app starts.
  const listed = projects !== null;
  const names = useRef(projects);
  names.current = projects;
  useEffect(() => {
    if (here !== MAIN || !listed) return;
    const titleOf = (p: string) => names.current?.find((x) => x.id === p)?.name ?? "Octopus";
    return keepWindows(
      (w) => titleOf(w.project),
      (name, w) => bringFiles(w.project, readLayout(localStorage.getItem(ownKey(`octopus.grid.${w.project}`, name))).files),
      (e) => setError(e.message),
    );
  }, [listed, bringFiles]);
  const own = here === MAIN ? null : windows[here];
  // The lists come one by one, and the slowest is not waited for.
  useEffect(() => {
    const [first] = started;
    if (!first || !started.every((key) => every.some((t) => t.key === key))) return;
    setStarted([]);
    // Started in this window, so it stays in it.
    if (own && !own.whole && id)
      setWindows((w) =>
        started.reduce((all, key) => moved(all, id, every.find((t) => t.key === key) ?? { key }, here), w),
      );
    focus(first);
  }, [started, every, own, id, focus]);
  // One whose tiles went back, or ended, has nothing to show.
  const empty = here !== MAIN && (!own || (!own.whole && work.seen && work.lanes !== NONE && all.length === 0));
  useEffect(() => {
    if (!empty) return;
    // An agent that hands over is gone for a moment.
    const t = setTimeout(() => {
      setWindows((w) => without(w, here));
      closeHere();
    }, 4000);
    if (!own) closeHere();
    return () => clearTimeout(t);
  }, [empty, own]);
  useEffect(() => {
    if (here === MAIN) return;
    const share = () => shareUnsaved(unsaved().map((k) => k.split("\n")[2] ?? k));
    share();
    return onUnsaved(share);
  }, []);
  const called = here !== MAIN && project ? titleFor(own?.whole ? [] : all.map(tileTitle), project.name) : null;
  useEffect(() => {
    if (called) nameHere(called);
  }, [called]);

  /** Shows a tile, or all of the project, in a window of its own. */
  const apart = async (t: Tile | null) => {
    if (!project) return;
    const now = windowsNow();
    const name = freeName(now);
    if (!name) return setError("There are nine windows already");
    if (t?.kind === "file" && unsaved().includes(keyOf(project.id, "", t.path)))
      return setError(`Save ${t.path} first: its changes would not be in the other window`);
    // It begins the way it is here.
    const first: Layout = t ? { ...EMPTY, files: t.kind === "file" ? [t.path] : [] } : { ...layout, floating: undefined };
    localStorage.setItem(ownKey(`octopus.grid.${project.id}`, name), JSON.stringify(first));
    localStorage.removeItem(ownKey(`octopus.spot.${project.id}`, name));
    setWindows((w) =>
      t ? moved(w, project.id, t, name) : { ...w, [name]: { project: project.id, whole: true, tiles: [] } },
    );
    try {
      await openWindow(name, titleFor(t ? [tileTitle(t)] : [], project.name));
    } catch (e) {
      setWindows((w) => without(w, name));
      return setError((e as Error).message);
    }
    if (t?.kind === "file") setLayout({ ...layout, files: layout.files.filter((p) => p !== t.path) });
    setBig(null);
  };
  /** What the menu of a tile offers. */
  const windowed = (t: Tile) =>
    here !== MAIN && own && !own.whole
      ? {
          label: "Move back to the main window",
          run: () => {
            if (!id) return;
            if (t.kind === "file") {
              if (unsaved().includes(keyOf(id, "", t.path))) return setError(`Save ${t.path} first`);
              setLayout({ ...layout, files: layout.files.filter((p) => p !== t.path) });
              askWindow(MAIN, { project: id, file: t.path });
            }
            setWindows((w) => moved(w, id, t, MAIN));
          },
        }
      : { label: "Move to a new window", run: () => void apart(t) };

  const openAgent = (a: AgentNow) => {
    choose(a.project);
    const key = tileOf(a);
    if (key) focus(key);
    else go("bots");
  };
  const next = async () => {
    const all = await client.agentsNow().catch((e: Error) => setError(e.message));
    const a = all && nextOf(all, active, putOff());
    if (a) openAgent(a);
    // There it says that nobody does.
    else if (all) setPage("running");
  };
  const toNext = useRef(next);
  toNext.current = next;

  useEffect(() => {
    const down = (e: KeyboardEvent) => {
      const k = appKey(e, !!(e.target as HTMLElement | null)?.closest?.(".xterm"));
      if (!k) return;
      // Into a field of a dialog as well.
      if (k.do === "dictate") {
        e.preventDefault();
        return e.repeat ? undefined : pressed();
      }
      // Not the find field of an editor, which stays in the page, but a dialog
      // that is open, or what an MCP server shows over everything.
      if (document.querySelector('[role="dialog"][data-state="open"], [data-over-all]')) return;
      e.preventDefault();
      const now = latest.current;
      switch (k.do) {
        case "palette":
          return setFinding("all");
        case "files":
          return now.id ? setFinding("files") : undefined;
        case "new":
          return now.id ? setAsked({}) : undefined;
        case "chat":
          return void chat.current();
        case "reopen":
          return void undo.current();
        case "inbox":
          return here === MAIN ? setPage("inbox") : undefined;
        case "next":
          return here === MAIN ? void toNext.current() : undefined;
        case "settings":
          return now.openSettings();
        case "float":
          return here === MAIN ? void now.float() : undefined;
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

  const views = plugins.flatMap((p) =>
    (p.on ? (p.manifest?.views ?? []) : []).map((v) => ({ tab: tabOf(p, v.id), name: v.name, by: p.manifest?.name })),
  );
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
          { group: "Do", name: "New agent", icon: <Plus />, keys: shortcut("new"), run: () => setAsked({}) },
          { group: "Do", name: "New chat", icon: <MessageSquarePlus />, keys: shortcut("chat"), run: () => void newChat() },
          { group: "Do", name: "Open again what was closed", icon: <Undo2 />, keys: shortcut("reopen"), run: () => void reopen() },
          { group: "Do", name: "Open a web page", icon: <Globe />, run: () => setAsked({ page: true }) },
          { group: "Do", name: "Show a phone", icon: <Smartphone />, run: () => setAsked({ phone: true }) },
          ...(here === MAIN
            ? [
                { group: "Do", name: "Floating terminal", icon: <PictureInPicture2 />, keys: shortcut("float"), run: () => void float() },
                ...(elsewhere
                  ? []
                  : [{ group: "Do", name: `Move ${project.name} to a new window`, icon: <AppWindow />, run: () => void apart(null) }]),
              ]
            : []),
          ...[...TABS, ...MORE].map((v) => ({
            group: "Go to",
            name: v.label,
            icon: <v.icon />,
            run: () => go(v.id),
          })),
          ...views.map((v) => ({ group: "Go to", name: v.name, hint: v.by, icon: <Puzzle />, run: () => go(v.tab) })),
          ...plugins.flatMap((p) =>
            (p.on ? (p.manifest?.commands ?? []) : []).map((c) => ({
              group: "Do",
              name: c.name,
              hint: p.manifest?.name,
              icon: <Puzzle />,
              run: () => {
                go("agents");
                setAsked(c.run ? { command: { name: c.name, line: c.run } } : { task: c.task });
              },
            })),
          ),
          { group: "Go to", name: "Secrets", icon: <KeyRound />, run: () => setDialog("secrets") },
        ]
      : []),
    ...away.map((t) => ({
      group: "Agents",
      name: tileTitle(t),
      hint: "in another window",
      icon: <AppWindow />,
      run: () => focus(t.key),
    })),
  ];
  if (here === MAIN)
    jumps.push(
    { group: "Go to", name: "Running agents", icon: <SquareActivity />, run: () => setPage("running") },
    { group: "Go to", name: "Who needs you", icon: <Bell />, keys: shortcut("next"), run: () => void next() },
    { group: "Go to", name: "Inbox", icon: <InboxIcon />, keys: shortcut("inbox"), run: () => setPage("inbox") },
    { group: "Go to", name: "Sessions", icon: <History />, run: () => setPage("sessions") },
    { group: "Go to", name: "Providers", icon: <PlugZap />, run: () => setPage("providers") },
    { group: "Go to", name: "MCP servers", icon: <Blocks />, run: () => setPage("mcp") },
    { group: "Go to", name: "Usage", icon: <ChartColumn />, run: () => setPage("usage") },
    { group: "Go to", name: "Resources", icon: <Gauge />, run: () => setDialog("resources") },
    { group: "Go to", name: "Settings", icon: <Settings2 />, keys: shortcut("settings"), run: () => openSettings() },
    { group: "Go to", name: "Report a problem", icon: <LifeBuoy />, run: () => setDialog("report") },
    ...SECTIONS.flatMap((s) =>
      s.settings
        .filter((x) => !x.at || x.at === "agents" || x.at === "files" || x.at === "new")
        .map((x) => ({
          group: "Settings",
          name: x.name,
          words: x.words,
          icon: <Settings2 />,
          run: () => (x.at ? openPlace(x.at) : openSettings(x.id)),
        })),
    ),
    ...(projects ?? [])
      .filter((p) => p.id !== id)
      .map((p) => ({
        group: "Projects",
        name: p.name,
        hint: p.repo,
        icon: <FolderOpen />,
        run: () => choose(p.id),
      })),
    );

  const plugged = viewOf(tab, plugins);
  const inMore = plugged ? { label: plugged.view.name } : MORE.find((m) => m.id === tab);
  const shown = page === null;
  return (
    <div className="flex h-full">
      <nav
        aria-label="Projects and agents"
        className={cn("w-56 shrink-0 flex-col border-r border-line bg-surface-1", here === MAIN ? "flex" : "hidden")}
      >
        <div className="flex h-12 shrink-0 items-center gap-2 px-4">
          <Logo height={26} />
          <span className="flex-1 text-[14px] font-semibold text-text-1">Octopus</span>
          {island?.working ? <PixelGlyph tone="thinking" size={14} /> : null}
        </div>
        <div className="flex flex-col gap-0.5 px-2">
          <SideRow icon={Search} label="Search" onClick={() => setFinding("all")}>
            <kbd className="font-mono text-[11px] text-text-3">{shortcut("palette")}</kbd>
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
                  {away.map((t) => (
                    <button
                      key={t.key}
                      type="button"
                      title={`${tileTitle(t)}, in another window`}
                      onClick={() => focus(t.key)}
                      className="flex h-7 w-full items-center gap-2 rounded-[8px] px-2 text-left text-[12px] text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
                    >
                      <LiveDot tone={sideLook(t, work).tone} />
                      <span className="min-w-0 flex-1 truncate">{tileTitle(t)}</span>
                      <AppWindow className="size-3.5 shrink-0" aria-label="In another window" />
                    </button>
                  ))}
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
        <div className="border-t border-line p-2">
          <UpdateRow />
          <ComputerMenu page={page} onPage={setPage} onDialog={setDialog} onSettings={() => openSettings()} />
        </div>
      </nav>

      <main className="flex min-w-0 flex-1 flex-col">
        {error && (
          <div role="alert" className="flex shrink-0 items-center gap-3 border-b border-line px-4 py-2 text-[12px] text-danger">
            <span className="max-h-24 min-w-0 flex-1 overflow-y-auto whitespace-pre-wrap break-words">{error}</span>
            <Button size="sm" variant="ghost" onClick={() => setError(null)}>
              Dismiss
            </Button>
          </div>
        )}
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
                  {views.map((v) => (
                    <DropdownMenuItem key={v.tab} onSelect={() => go(v.tab)}>
                      <Puzzle /> {v.name}
                    </DropdownMenuItem>
                  ))}
                  <DropdownMenuSeparator />
                  <DropdownMenuItem onSelect={() => setDialog("secrets")}>
                    <KeyRound /> Secrets
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
              <span className="flex-1" />
              {here === MAIN && (
                <IconButton
                  label="Floating terminal"
                  keys={shortcut("float")}
                  aria-pressed={!!floating && floats}
                  className={cn("size-8 [&_svg]:size-4", floating && floats && "bg-surface-3 text-text-1")}
                  onClick={() => void float()}
                >
                  <PictureInPicture2 />
                </IconButton>
              )}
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
                      <LayoutItems
                        project={project.id}
                        layout={layout}
                        onLayout={setLayout}
                        onName={() => setDialog("layouts")}
                      />
                      {here === MAIN && !elsewhere && (
                        <>
                          <DropdownMenuSeparator />
                          <DropdownMenuItem onSelect={() => void apart(null)}>
                            <AppWindow /> Move the project to a new window
                          </DropdownMenuItem>
                        </>
                      )}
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
                {elsewhere && tiles.length === 0 && (
                  <div className="grid h-full place-items-center">
                    <div className="text-center">
                      <div className="text-[15px] font-semibold text-text-1">{project.name} is in a window of its own</div>
                      <div className="mt-4 flex justify-center gap-2">
                        <Button variant="ghost" onClick={() => setWindows((w) => without(w, elsewhere))}>
                          Move it back here
                        </Button>
                        <Button onClick={() => askWindow(elsewhere, {})}>Show it</Button>
                      </div>
                    </div>
                  </div>
                )}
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
                  onShow={focus}
                  onFile={besideAgents}
                  onChat={onChat}
                  onNext={onNext}
                  windowed={windowed}
                  seen={shown && tab === "agents"}
                  onFloat={(key) => {
                    setLayout({ ...layout, floating: key });
                    setFloats(true);
                  }}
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
                  <FilesView
                    key={`${project.id}.${file.n}`}
                    client={client}
                    project={project}
                    start={file.path}
                    startLine={file.line}
                    onReview={() => onReview("", false)}
                    onBeside={(path) => besideAgents(path)}
                  />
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
                {plugged && (
                  <PluginPage
                    client={client}
                    project={project}
                    plugin={plugged.plugin}
                    view={plugged.view}
                    onOpen={onFile}
                    onTask={(task) => setAsked({ task })}
                  />
                )}
                {tab.startsWith("plugin:") && !plugged && (
                  <div className="p-6 text-text-2">The plugin of this view is off, or it is gone.</div>
                )}
                {tab === "activity" && <ActivityView client={client} project={project} />}
              </Guard>
            </div>
          </div>
        )}
        {page === "running" && <RunningView client={client} onOpen={openAgent} />}
        {page === "inbox" && <InboxView client={client} onOpen={openEntry} />}
        {page === "providers" && <ProvidersView client={client} />}
        {page === "usage" && (
          <UsageView
            client={client}
            project={id}
            onTerminal={(t) => {
              setPage(null);
              setStarted([`terminal:${t}`]);
              void work.refresh();
            }}
          />
        )}
        {page === "mcp" && <McpView client={client} />}
        {page === "settings" && <SettingsView key={setting.n} client={client} start={setting.id} onPlace={openPlace} />}
        {page === "sessions" && (
          <SessionsView
            client={client}
            project={id}
            onChat={(c) => {
              choose(c.owner);
              setStarted([`chat:${c.id}`]);
              void work.refresh();
            }}
            onSideChat={(ref) => {
              setAttach(ref);
              go("advisor");
            }}
            onOpened={(t) => {
              choose(t.owner);
              setStarted([`terminal:${t.id}`]);
              void work.refresh();
            }}
          />
        )}
        {shown && projects && !project && <Empty onAdd={() => setAdding(true)} />}
      </main>

      {project && floating && (
        <Guard key={floating.id} what="The floating terminal">
          <Floating
            client={client}
            project={project.id}
            terminal={floating}
            shown={floats}
            onHide={() => setFloats(false)}
            onDock={() => {
              setLayout({ ...layout, floating: undefined });
              setTab("agents");
              setPage(null);
              setActive(`terminal:${floating.id}`);
            }}
            onClose={() => {
              setFloats(false);
              void client
                .closeTerminal(project.id, floating.id)
                .then(work.refresh)
                .catch((e: Error) => setError(e.message));
            }}
            onEnded={() => void work.refresh()}
            onAsk={(text) => onAsk(`From the terminal ${floating.title}:\n\n${text}\n\n`)}
            onGive={(text) => onNew({ task: `From the terminal ${floating.title}:\n\n${text}\n\n` })}
            onFail={(e) => setError(e.message)}
          />
        </Guard>
      )}
      {asked && project && (
        <NewAgent
          client={client}
          project={project}
          asked={asked}
          noWorkspaces={work.lanes.unavailable}
          machine={machineOf(work.lanes, asked.workspace)?.host}
          onClose={() => {
            setAsked(null);
            // Of several, some may have started before one failed.
            void work.refresh();
          }}
          onStarted={(keys) => {
            setAsked(null);
            setStarted(keys);
            void work.refresh();
          }}
        />
      )}
      <Words words={words} onOpen={openEntry} onDrop={drop} />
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
      <ListeningPill client={client} onSettings={() => openSettings("dictation")} />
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
      {dialog === "layouts" && project && (
        <LayoutsDialog project={project.id} layout={layout} onClose={() => setDialog(null)} />
      )}
      {dialog === "secrets" && project && (
        <SecretsDialog client={client} project={project} onClose={() => setDialog(null)} />
      )}
      {here === MAIN && <PermissionCard client={client} projects={projects ?? []} again={again} />}
      {here === MAIN && <SshQuestions client={client} />}
      {here === MAIN && <UpdateDialog client={client} />}
      {here === MAIN ? <LeaveReminder client={client} /> : <CloseReminder />}
      {here === MAIN && <Background client={client} />}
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

/** What is about this computer rather than one project. */
function ComputerMenu({
  page,
  onPage,
  onDialog,
  onSettings,
}: {
  page: Page | null;
  onPage: (p: Page) => void;
  onDialog: (d: "report" | "resources") => void;
  onSettings: () => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          className={cn(
            "flex h-8 w-full items-center gap-2.5 rounded-[8px] px-2 text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
            page && HERE[page] && "bg-surface-3 text-text-1",
          )}
        >
          <Computer className="size-4" />
          <span className="flex-1 text-left">
            {(page && HERE[page]) ?? "This computer"}
          </span>
          <ChevronDown className="size-3.5 text-text-3" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" side="top" className="w-56">
        <DropdownMenuItem onSelect={() => onPage("providers")}>
          <PlugZap /> Providers
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onPage("mcp")}>
          <Blocks /> MCP servers
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onPage("sessions")}>
          <History /> Sessions
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onPage("usage")}>
          <ChartColumn /> Usage
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onDialog("resources")}>
          <Gauge /> Resources
        </DropdownMenuItem>
        <DropdownMenuItem onSelect={() => onDialog("report")}>
          <LifeBuoy /> Report a problem
        </DropdownMenuItem>
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={onSettings}>
          <Settings2 /> Settings
          <kbd className="ml-auto font-mono text-[11px] text-text-3">{shortcut("settings")}</kbd>
        </DropdownMenuItem>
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
  const busy = useRef(false);
  const add = () => {
    if (busy.current || !repo.trim()) return;
    busy.current = true;
    client
      .addProject(repo.trim())
      .then(onDone)
      .catch((e: Error) => setError(e.message))
      .finally(() => {
        busy.current = false;
      });
  };
  return (
    <div className="mt-1 px-1">
      <Input
        autoFocus
        value={repo}
        onChange={(e) => setRepo(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.nativeEvent.isComposing) add();
          if (e.key === "Escape") onDone(null);
        }}
        onBlur={() => !repo.trim() && onDone(null)}
        placeholder="Folder path, then Enter"
        aria-label="Folder of the project"
        className="font-mono text-[12px]"
      />
      {error && (
        <div role="alert" className="mt-1 break-words text-[11px] text-danger">
          {error}
        </div>
      )}
    </div>
  );
}

function Empty({ onAdd }: { onAdd: () => void }) {
  return (
    <div className="grid h-full place-items-center">
      <div className="text-center">
        <div className="text-[15px] font-semibold text-text-1">Add a project to start</div>
        <p className="mt-1 text-text-2">Any folder with code. Octopus keeps its state outside it.</p>
        <Button variant="default" className="mt-4" onClick={onAdd}>
          <FolderPlus /> Choose a folder
        </Button>
      </div>
    </div>
  );
}
