// Client for Director's local API (crates/director-server). Every call
// carries the per-install token; the stream passes it as a WebSocket
// subprotocol because browsers cannot set headers on one.

export type Bucket = "needs_you" | "problem" | "done" | "working";

export interface Project {
  id: string;
  name: string;
  repo: string;
}

export interface TaskRow {
  id: string;
  objective: string;
  state: string;
  updated_at: string;
}

export interface RunInfo {
  id: string;
  project: string;
  task: string;
  pid: number;
  log: string;
  started_at: string;
  status: "running" | "exited" | "cancelled";
  exit_code: number | null;
}

export interface IslandItem {
  project: string;
  task_id: string;
  objective: string;
  state: string;
  bucket: Bucket;
  updated_at: string;
}

export interface Island {
  top: IslandItem | null;
  needs_you: number;
  problems: number;
  done: number;
  working: number;
  items: IslandItem[];
}

export interface DirectorEvent {
  id: string;
  task_id: string;
  run_id: string;
  seq: number;
  at: string;
  kind: string;
  data: Record<string, unknown>;
}

export interface Handoff {
  n: number;
  kind: "copy_prompt" | "save_draft" | "proposal" | "send_to_agent";
  title: string;
  content: string;
  content_sha256: string;
  target: string | null;
  proposed_at: string;
  applied_at: string | null;
  applied_to: string | null;
}

export interface ThreadSummary {
  id: string;
  title: string | null;
  model: string;
  attached: string | null;
  updated_at: string;
  handoffs: number;
}

export interface Thread extends Omit<ThreadSummary, "handoffs"> {
  created_at: string;
  transcript: string;
  handoffs: Handoff[];
  refused: string[];
}

export interface AskReply {
  reply: string;
  new_handoffs: number[];
  refused: string[];
  stopped: string | null;
  thread: Thread;
}

export interface Preset {
  id: string;
  label: string;
  protocol: string;
  base_url: string;
  local: boolean;
  key: string;
}

export interface Account {
  name: string;
  preset: string;
  base_url: string | null;
  default_model: string | null;
  paused: boolean;
}

export interface Agent {
  id: string;
  name: string;
  tier: string;
  verified: boolean;
  installed: boolean;
  path: string | null;
  login: string | null;
}

export interface SessionSummary {
  harness: "claude_code" | "codex" | null;
  native_id: string;
  title?: string;
  cwd?: string;
  git_branch?: string;
  model?: string;
  reasoning?: string;
  harness_version?: string;
  started_at?: string;
  updated_at?: string;
  messages: number;
  path: string;
}

export interface SessionRow {
  reference: string;
  summary: SessionSummary;
  imported: boolean;
}

export type Continuation =
  | { kind: "native"; exe: string; args: string[]; cwd: string | null; model_pinned: boolean; notes: string[] }
  | { kind: "reconstructed"; reason: string };

export interface Connection {
  base: string;
  token: string;
}


/** Native version control (Time Machine). */
export type Changes = { added: string[]; modified: string[]; removed: string[] };
export type VersionVerification = {
  state: "verified" | "partially_verified" | "failed" | "stale" | "unverified";
  runs: [string, string][];
  evidence: number;
  passing: number;
};
export type ProjectVersion = {
  parents: string[];
  kind: string;
  files: number;
  bytes: number;
  created_at: string;
  created_by: string;
  device: string;
  execution_host: string;
  description: string;
  tasks?: string[];
  restored_from?: string;
  state?: string;
};
export type TimelineRow = {
  id: string;
  version: ProjectVersion;
  changes: Changes;
  branches: string[];
  label: string | null;
  pinned: boolean;
  head: boolean;
  unreachable: boolean;
  verification: VersionVerification | null;
  cloud: string;
};
export type Timeline = {
  initialized: boolean;
  branch?: string | null;
  unsaved?: Changes;
  merging?: { theirs_name: string; conflicts: string[] } | null;
  versions: TimelineRow[];
};

/** The Orchestrator's board (spec §50). */
export type WorkStatus =
  | "pending"
  | "running"
  | "awaiting_approval"
  | "approved"
  | "integrated"
  | "failed"
  | "conflict"
  | "rejected"
  | "cancelled"
  | "blocked";
export type WorkItem = {
  id: string;
  parent: string | null;
  created_by: string;
  title: string;
  objective: string;
  checks: string[];
  depends_on: string[];
  status: WorkStatus;
  attempts: number;
  depth: number;
  worker: string | null;
  base_version: string | null;
  version: string | null;
  note: string | null;
  guidance: string | null;
  created_at: string;
  updated_at: string;
};
export type WorkerRow = {
  id: string;
  item: string;
  status: string;
  started_at: string;
  ended_at: string | null;
  lease_until: string;
  summary: string | null;
  task_id: string | null;
};
export type BoardEvent = { seq: number; at: string; kind: string; item: string | null; detail: Record<string, unknown> };
export type BoardMessage = {
  id: number;
  at: string;
  from: string;
  to: string;
  kind: string;
  body: string;
  item: string | null;
  read: boolean;
};
export type OrchestratorSettings = {
  enabled: boolean;
  paused: boolean;
  model: string | null;
  worker_model: string | null;
  max_workers: number;
  max_attempts: number;
  max_depth: number;
  integration_checks: string[];
  allowed_checks: string[];
  require_approval: boolean;
};
export type OrchestratorBoard = {
  settings: OrchestratorSettings;
  goal: string | null;
  finished: string | null;
  items: WorkItem[];
  workers: WorkerRow[];
  events: BoardEvent[];
  messages: BoardMessage[];
};

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

const STORAGE_KEY = "director.connection";

/** In the desktop app the Tauri side runs the server and hands over the
 *  connection; in a plain browser (development) it is entered once. */
export async function connect(): Promise<Connection | null> {
  if ("__TAURI_INTERNALS__" in window) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<Connection>("connection");
  }
  const saved = localStorage.getItem(STORAGE_KEY);
  return saved ? (JSON.parse(saved) as Connection) : null;
}

export function saveManualConnection(port: number, token: string): Connection {
  const c = { base: `http://127.0.0.1:${port}/api/v1`, token: token.trim() };
  localStorage.setItem(STORAGE_KEY, JSON.stringify(c));
  return c;
}

export class Client {
  constructor(readonly conn: Connection) {}

  private async call<T>(method: "GET" | "POST", path: string, body?: unknown): Promise<T> {
    const r = await fetch(this.conn.base + path, {
      method,
      headers: {
        Authorization: `Bearer ${this.conn.token}`,
        ...(body === undefined ? {} : { "Content-Type": "application/json" }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const json = (await r.json().catch(() => ({}))) as { error?: string };
    if (!r.ok) throw new ApiError(r.status, json.error ?? r.statusText);
    return json as T;
  }

  status = () => this.call<Island>("GET", "/status");
  projects = () => this.call<Project[]>("GET", "/projects");
  addProject = (repo: string) => this.call<Project>("POST", "/projects", { repo });
  tasks = (project: string) => this.call<TaskRow[]>("GET", `/projects/${project}/tasks`);
  startRun = (project: string, body: { task: string; model?: string; agent?: string; checks?: string[] }) =>
    this.call<{ run: string; pid: number; log: string }>("POST", `/projects/${project}/runs`, body);
  runs = (project: string) => this.call<RunInfo[]>("GET", `/projects/${project}/runs`);
  cancelRun = (project: string, run: string) =>
    this.call<{ cancelled: string }>("POST", `/projects/${project}/runs/${run}/cancel`, {});
  versions = (project: string, all = false) =>
    this.call<Timeline>("GET", `/projects/${project}/versions${all ? "?all=true" : ""}`);
  checkpoint = (project: string, message: string) =>
    this.call<{ version: string; created: boolean; changes: Changes }>("POST", `/projects/${project}/versions`, {
      message,
    });
  restoreVersion = (project: string, version: string, paths: string[] = []) =>
    this.call<{ recovery: string | null; version: string; changes: Changes }>(
      "POST",
      `/projects/${project}/versions/${version}/restore`,
      { paths },
    );
  orchestrator = (project: string) => this.call<OrchestratorBoard>("GET", `/projects/${project}/orchestrator`);
  orchestratorControl = (project: string, action: "enable" | "disable" | "pause" | "resume") =>
    this.call<{ settings: OrchestratorSettings }>("POST", `/projects/${project}/orchestrator/control`, { action });
  orchestratorSay = (project: string, message: string) =>
    this.call<{ sent: boolean }>("POST", `/projects/${project}/orchestrator/say`, { message });
  workItem = (project: string, item: string, action: "approve" | "cancel") =>
    this.call<{ item: string; status: WorkStatus }>(
      "POST",
      `/projects/${project}/orchestrator/items/${encodeURIComponent(item)}/${action}`,
      {},
    );
  threads = (project: string) => this.call<ThreadSummary[]>("GET", `/projects/${project}/advisor/threads`);
  thread = (project: string, id: string) => this.call<Thread>("GET", `/projects/${project}/advisor/threads/${id}`);
  ask = (project: string, body: { message: string; model?: string; thread?: string; attach?: string }) =>
    this.call<AskReply>("POST", `/projects/${project}/advisor/ask`, body);
  apply = (
    project: string,
    thread: string,
    n: number,
    body: { confirm?: boolean; content_sha256?: string; agent?: string; model?: string; worktree?: boolean } = {},
  ) =>
    this.call<{ applied: string; text?: string; path?: string; pid?: number }>(
      "POST",
      `/projects/${project}/advisor/threads/${thread}/handoffs/${n}/apply`,
      body,
    );
  providers = () => this.call<{ presets: Preset[]; accounts: Account[]; keychain: string }>("GET", "/providers");
  /** Creates or updates an account; the key goes to the keychain and is
   *  never sent back. */
  connectProvider = (body: {
    preset: string;
    account?: string;
    base_url?: string;
    default_model?: string;
    key?: string;
  }) => this.call<{ model_ref: string | null; key: string; keychain: string }>("POST", "/providers/connect", body);
  agents = () => this.call<Agent[]>("GET", "/agents");
  sessions = (q?: string) =>
    this.call<SessionRow[]>("GET", `/sessions${q ? `?q=${encodeURIComponent(q)}` : ""}`);
  session = (ref: string) =>
    this.call<{ session: { summary: SessionSummary; files: string[] }; continuation: Continuation }>(
      "GET",
      `/sessions/${encodeURIComponent(ref)}`,
    );
  importSession = (ref: string) => this.call<{ path: string }>("POST", `/sessions/${encodeURIComponent(ref)}/import`);

  /** A stream that reconnects and resumes after the last cursor it saw. */
  stream(
    project: string | null,
    on: { event?: (cursor: number, e: DirectorEvent) => void; status?: (s: Island) => void; open?: (up: boolean) => void },
  ): () => void {
    let cursor = 0;
    let closed = false;
    let ws: WebSocket | null = null;
    let retry = 500;
    const open = () => {
      if (closed) return;
      const url = new URL(this.conn.base.replace(/^http/, "ws") + "/stream");
      if (project) url.searchParams.set("project", project);
      url.searchParams.set("after", String(cursor));
      ws = new WebSocket(url, ["director.v1", `director-token.${this.conn.token}`]);
      ws.onopen = () => {
        retry = 500;
        on.open?.(true);
      };
      ws.onmessage = (m) => {
        const v = JSON.parse(String(m.data)) as
          | { type: "event"; cursor: number; event: DirectorEvent }
          | { type: "status"; status: Island };
        if (v.type === "event") {
          cursor = nextCursor(cursor, v.cursor);
          on.event?.(v.cursor, v.event);
        } else {
          on.status?.(v.status);
        }
      };
      ws.onclose = () => {
        on.open?.(false);
        if (!closed) setTimeout(open, (retry = Math.min(retry * 2, 8000)));
      };
    };
    open();
    return () => {
      closed = true;
      ws?.close();
    };
  }
}

/** Cursors only move forward: a late or repeated message never rewinds. */
export function nextCursor(current: number, seen: number): number {
  return Math.max(current, seen);
}
