import { Boxes, Clock, Cloud, FlaskConical, FolderPlus, History, MessageSquare, Network, PlugZap, FolderOpen, GitPullRequest, SquareTerminal } from "lucide-react";
import { Suspense, lazy, useCallback, useEffect, useMemo, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Client, type Connection, type Island, type Project, connect, saveManualConnection } from "@/lib/api";
import { ISLAND_MODE_KEY, type IslandMode, bucketLook, islandLines, readIslandMode } from "@/lib/format";
import { cn } from "@/lib/utils";
import { ChatView } from "@/views/chat";
import { CloudView } from "@/views/cloud";
import { EnvironmentView } from "@/views/environment";
import { LeaveReminder } from "@/views/leave";
import { OrchestratorView } from "@/views/orchestrator";
import { RsiView } from "@/views/rsi";
import { ProvidersView } from "@/views/providers";
import { FilesView } from "@/views/files";
import { ReviewView } from "@/views/review";
import { SessionsView } from "@/views/sessions";
import { TaskPanel } from "@/views/tasks";
import { VersionsView } from "@/views/versions";

// The terminal emulator is as big as the rest of the app.
const TerminalsView = lazy(() => import("@/views/terminals").then((m) => ({ default: m.TerminalsView })));

type View = "chat" | "orchestrator" | "rsi" | "files" | "review" | "terminals" | "environment" | "versions" | "cloud" | "sessions" | "providers";
const PROJECT_KEY = "director.project";

export function App() {
  const [conn, setConn] = useState<Connection | null | undefined>(undefined);
  useEffect(() => {
    connect()
      .then(setConn)
      .catch(() => setConn(null));
  }, []);
  if (conn === undefined) return <Splash text="Starting Director" />;
  if (conn === null) return <ConnectForm onDone={setConn} />;
  return <Shell conn={conn} />;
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

function Shell({ conn }: { conn: Connection }) {
  const client = useMemo(() => new Client(conn), [conn]);
  const [projects, setProjects] = useState<Project[]>([]);
  const [current, setCurrent] = useState<string | null>(() => localStorage.getItem(PROJECT_KEY));
  const [view, setView] = useState<View>("chat");
  const [island, setIsland] = useState<Island | null>(null);
  const [attach, setAttach] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(() => client.projects().then(setProjects).catch((e: Error) => setError(e.message)), [client]);
  useEffect(() => {
    void refresh();
    return client.stream(null, { status: setIsland });
  }, [client, refresh]);

  const project = useMemo(
    () => projects.find((p) => p.id === current) ?? projects[0] ?? null,
    [projects, current],
  );
  useEffect(() => {
    if (project) localStorage.setItem(PROJECT_KEY, project.id);
  }, [project]);

  const nav: { id: View; label: string; icon: typeof MessageSquare }[] = [
    { id: "chat", label: "Advisor", icon: MessageSquare },
    { id: "orchestrator", label: "Orchestrator", icon: Network },
    { id: "rsi", label: "RSI", icon: FlaskConical },
    { id: "files", label: "Files", icon: FolderOpen },
    { id: "review", label: "Review", icon: GitPullRequest },
    { id: "terminals", label: "Terminal", icon: SquareTerminal },
    { id: "environment", label: "Environment", icon: Boxes },
    { id: "versions", label: "Time Machine", icon: Clock },
    { id: "cloud", label: "Cloud", icon: Cloud },
    { id: "sessions", label: "Sessions", icon: History },
    { id: "providers", label: "Providers", icon: PlugZap },
  ];

  return (
    <div className="flex h-full">
      <nav className="flex w-56 shrink-0 flex-col border-r border-line bg-surface-1 p-3">
        <div className="flex items-center gap-2 px-2 pb-4 pt-1">
          <PixelGlyph tone={island?.working ? "thinking" : "idle"} size={14} />
          <span className="text-[14px] font-semibold text-text-1">Director</span>
        </div>
        {nav.map((n) => (
          <button
            key={n.id}
            onClick={() => setView(n.id)}
            className={cn(
              "flex h-9 items-center gap-2.5 rounded-[8px] px-2 text-text-2 hover:bg-surface-3 hover:text-text-1",
              view === n.id && "bg-surface-3 text-text-1",
            )}
          >
            <n.icon className="size-4" /> {n.label}
          </button>
        ))}
        <div className="mt-5 flex items-center justify-between px-2">
          <span className="text-[11px] font-medium uppercase tracking-wide text-text-3">Projects</span>
          <button
            className="rounded-full p-1 text-text-3 hover:bg-surface-3 hover:text-text-1"
            onClick={() => setAdding(true)}
            aria-label="Add project"
          >
            <FolderPlus className="size-4" />
          </button>
        </div>
        <div className="mt-1 min-h-0 flex-1 overflow-y-auto">
          {projects.map((p) => (
            <button
              key={p.id}
              title={p.repo}
              onClick={() => setCurrent(p.id)}
              className={cn(
                "flex h-8 w-full items-center gap-2 rounded-[8px] px-2 text-left hover:bg-surface-3",
                project?.id === p.id ? "text-text-1" : "text-text-2",
              )}
            >
              <ProjectMark island={island} name={p.name} />
              <span className="truncate">{p.name}</span>
            </button>
          ))}
          {adding && (
            <AddProject
              client={client}
              onDone={(p) => {
                setAdding(false);
                if (p) {
                  void refresh();
                  setCurrent(p.id);
                }
              }}
            />
          )}
        </div>
        {error && <div className="px-2 text-[11px] text-danger">{error}</div>}
      </nav>

      <main className="flex min-w-0 flex-1 flex-col">
        <div className="min-h-0 flex-1">
        {view === "sessions" ? (
          <SessionsView
            client={client}
            onSideChat={(ref) => {
              setAttach(ref);
              setView("chat");
            }}
          />
        ) : view === "providers" ? (
          <ProvidersView client={client} />
        ) : view === "orchestrator" && project ? (
          <OrchestratorView client={client} project={project} />
        ) : view === "rsi" && project ? (
          <RsiView client={client} project={project} />
        ) : view === "files" && project ? (
          <FilesView key={project.id} client={client} project={project} />
        ) : view === "review" && project ? (
          <ReviewView key={project.id} client={client} project={project} />
        ) : view === "terminals" && project ? (
          <Suspense fallback={null}>
            <TerminalsView key={project.id} client={client} project={project} />
          </Suspense>
        ) : view === "environment" && project ? (
          <EnvironmentView
            key={project.id}
            client={client}
            project={project}
            onTerminal={() => setView("terminals")}
          />
        ) : view === "versions" && project ? (
          <VersionsView client={client} project={project} />
        ) : view === "cloud" && project ? (
          <CloudView client={client} project={project} />
        ) : project ? (
          <ChatView client={client} project={project} attach={attach} onAttachUsed={() => setAttach(null)} />
        ) : (
          <Empty onAdd={() => setAdding(true)} />
        )}
        </div>
        <StatusBar island={island} />
      </main>

      {project && view === "chat" && <TaskPanel client={client} project={project} />}
      <LeaveReminder client={client} />
    </div>
  );
}

function ProjectMark({ island, name }: { island: Island | null; name: string }) {
  const item = island?.items.find((i) => i.project === name);
  if (!item) return <span className="size-1.5 shrink-0 rounded-full bg-surface-3" />;
  return <LiveDot tone={bucketLook(item.bucket).tone} />;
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
    <div className="mt-2 px-1">
      <Input
        autoFocus
        value={repo}
        onChange={(e) => setRepo(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") void add();
          if (e.key === "Escape") onDone(null);
        }}
        placeholder="Folder path"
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
          <FolderPlus /> Add project
        </Button>
      </div>
    </div>
  );
}

/** Bottom right: the same snapshot as the island, for when it is off,
 *  and the island's setting. */
function StatusBar({ island }: { island: Island | null }) {
  const [mode, setMode] = useState<IslandMode>(() => readIslandMode(localStorage.getItem(ISLAND_MODE_KEY)));
  const next: Record<IslandMode, IslandMode> = { always: "needs", needs: "off", off: "always" };
  const label: Record<IslandMode, string> = { always: "Island on", needs: "Island when needed", off: "Island off" };
  const look = island ? islandLines(island) : null;
  return (
    <div className="flex h-9 shrink-0 items-center justify-end gap-3 border-t border-line px-4 text-[12px]">
      <button
        className="rounded-full px-2 py-0.5 text-text-3 hover:bg-surface-3 hover:text-text-1"
        onClick={() => {
          const m = next[mode];
          localStorage.setItem(ISLAND_MODE_KEY, m);
          setMode(m);
        }}
        title="The status island floats above other apps"
      >
        {label[mode]}
      </button>
      {look && (
        <span className="flex max-w-[420px] items-center gap-2">
          {look.tone === "idle" ? <LiveDot tone="idle" /> : <PixelGlyph tone={look.tone} size={11} />}
          <span className="text-text-1">{look.line2}</span>
          {look.line1 && <span className="truncate font-mono text-[11px] text-text-3">{look.line1}</span>}
        </span>
      )}
    </div>
  );
}
