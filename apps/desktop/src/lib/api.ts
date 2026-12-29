// Client for Octopus's local API (crates/octopus-server). Every call
// carries the per-install token; the stream passes it as a WebSocket
// subprotocol because browsers cannot set headers on one.

import type { ServerView } from "./server-view";
import type { WebDo, WebNote, WebOpen, WebState, WebTab } from "./browser";
import type { ChatAct, ChatHead } from "./chat";
import type { Answer, ComputerState, Grant, Phone, PhoneDo } from "./computer";
import type { SshAsk } from "./ssh";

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
  what: "task" | "bot" | "rsi" | "orchestrator";
  /** The workspace it works in; without one, the project itself. */
  place?: string;
  model?: string;
  agent?: string;
  started_at: string;
  status: "running" | "exited" | "cancelled";
  exit_code: number | null;
  /** How the task ended, such as `VERIFIED`. */
  end?: string;
  ended_at?: string;
}

/** What a run said since the last look, and where to look on from. */
export interface RunOutput {
  run: RunInfo;
  events: OctopusEvent[];
  text: string[];
  result: { state: string; summary: string; blocker: string | null } | null;
  cursor: number;
}

/** One agent's workspace beside the others (ADR-054). */
export interface Lane {
  name: string;
  path: string;
  branch: string | null;
  ahead: number;
  behind: number;
  files: string[];
  unsaved: boolean;
  /** Files that collide with the project as it is now. */
  clash: string[];
  meets: { with: string; files: string[]; clash: string[] }[];
  trouble?: string;
  /** The task over several repositories it is a part of; the first leads. */
  together?: { name: string; members: { repo: string; folder: string; project?: string; name?: string }[] };
}
/** What an agent said, for another to go on with. */
export interface Handoff {
  from: string;
  /** 0 when what it said could not be read. */
  messages: number;
  /** Ends where the next request goes. */
  text: string;
}
/** An agent at work or lately, in any project (ADR-060). */
export interface PullState {
  number: number;
  title: string;
  url: string;
  state: "open" | "draft" | "merged" | "closed";
}
export interface AgentNow {
  kind: "terminal" | "chat" | "task" | "bot" | "orchestrator" | "rsi";
  id: string;
  project: string;
  project_name: string;
  name: string;
  detail: string;
  state: "needs_you" | "working" | "done" | "idle";
  /** The machine it is on; this computer without one. */
  host?: string;
  place?: string;
  at: string;
}
/** What an agent says of where it is: a line, and values by name. */
export type AgentNote = { text: string; at: string; values?: { name: string; value: string }[] };
/** Several workspaces with the same task, of which one is to land. */
export interface Race {
  id: string;
  task: string;
  places: string[];
  started_at: string;
}
export interface LandingStep {
  phase: "landing" | "asked" | "landed" | "nothing" | "clash" | "failed" | "stopped";
  detail: string;
  prompt?: string;
  at: string;
}
export interface Lanes {
  lanes: Lane[];
  landings: Record<string, LandingStep>;
  races?: Race[];
  /** What agents said of where they are, by workspace or terminal. */
  notes?: Record<string, AgentNote>;
  /** Machines workspaces have for themselves; also of ones that are gone. */
  machines?: WorkMachine[];
  /** Why there are none, as in a folder without git. */
  unavailable?: string;
}
/** A machine one workspace has for itself, made by the project's commands. */
export interface WorkMachine {
  workspace: string;
  host: string;
  recipe: { name: string; suspend?: string };
  phase: "creating" | "ready" | "suspending" | "suspended" | "resuming" | "destroying" | "failed";
  detail?: string;
  /** The project's folder there, once the work is in it. */
  folder?: string;
}

/** After how many quiet days a chat is closed, and whether a merge of its
 *  work does it too. */
export type Settles = { after_days: number | null; merged: boolean };

/** The inbox: what needs the user, went wrong or is done. */
export interface InboxEntry {
  id: string;
  project: string;
  project_name: string;
  kind: "needs_you" | "problem" | "done";
  source: "task" | "bot" | "automation" | "terminal" | "chat" | "workspace" | "computer" | "rsi" | "said";
  /** The task, bot, automation, terminal, chat, workspace or question it is about. */
  of: string;
  bot: string | null;
  title: string;
  detail: string;
  at: string;
  read: boolean;
  muted: boolean;
}
export interface InboxSettings {
  muted: string[];
  sound: boolean;
  needs_you: boolean;
  problems: boolean;
  done: boolean;
}
export interface Inbox {
  unread: number;
  needs_you: number;
  entries: InboxEntry[];
  settings: InboxSettings;
}
export type InboxCounts = { unread: number; needs_you: number };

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

export interface OctopusEvent {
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
  harness: "claude_code" | "codex" | "gemini" | null;
  native_id: string;
  /** The session that started it, when it is a subagent's. */
  parent?: string;
  /** What kind of subagent it is. */
  agent?: string;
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

/** A conversation as its agent lists it. */
export interface PastChat {
  id: string;
  title: string | null;
  folder: string;
  at: string | null;
  project: { id: string; name: string } | null;
}

export interface SessionRow {
  /** Whose folder it was in; machines of the user's do not say. */
  project?: { id: string; name: string } | null;
  reference: string;
  summary: SessionSummary;
  imported: boolean;
}

export interface SessionTurn {
  role: "user" | "assistant" | "tool" | "tool_result";
  text: string;
  tool?: string;
  at?: string;
}

export interface SessionDetail {
  session: { summary: SessionSummary; turns: SessionTurn[]; files: string[] };
  /** The agents it started. */
  subagents: { reference: string; summary: SessionSummary }[];
  continuation: Continuation;
}

/** One limit of an account, and how much of it is gone. */
export interface LimitWindow {
  minutes: number;
  used_percent: number;
  /** Seconds since 1970. */
  resets_at?: number;
}
export interface AccountLimits {
  agent: string;
  account?: string;
  windows: LimitWindow[];
  plan?: string;
  credits?: string;
  /** When the agent said so. */
  at: string;
}
export interface AgentUse {
  agent: string;
  account?: string;
  day: string;
  model: string;
  tokens: { input: number; output: number; cached: number; kept: number };
  /** The name its price is kept under. */
  price_of: string | null;
  price: ModelPrice | null;
  cost_usd: number | null;
}
export type Closed = { key: string; kind: "chat" | "agent" | "shell"; title: string; place: string | null; at: number };
export interface UsageReport {
  since: string;
  now: string;
  used: AgentUse[];
  limits: AccountLimits[];
}

export type Continuation =
  /** On another machine, with this command there. */
  | { kind: "there"; command: string | null }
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

/** RSI (spec §47–50, ADR-048). */
export type RsiMeasurement = { metric: string; values: number[]; ok: boolean[]; tail: string };
export type RsiVerdict =
  | { verdict: "preserve"; gain: number; notes: string[] }
  | { verdict: "reject"; reason: string }
  | { verdict: "escalate"; reason: string; gain: number };
export type RsiMetric = {
  name: string;
  command: string;
  primary: boolean;
  mandatory: boolean;
  kind: { type: "pass" } | { type: "number"; pattern?: string | null };
  direction: "higher" | "lower";
};
export type RsiSetup = {
  objective: string;
  model: string;
  measure: string;
  number: boolean;
  lower: boolean;
  must_pass: string[];
  protect: string[];
  max_iterations?: number;
  max_minutes?: number;
};
export type RsiConfig = {
  enabled: boolean;
  objective: string;
  metrics: RsiMetric[];
  protected: string[];
  model: string | null;
  web_research: boolean;
  /** Persistent mode: it is given goals it keeps at by itself. */
  persistent: boolean;
  held_out: { task: string; checks: string[] }[];
  budget: { max_iterations: number; max_generations: number; concurrency: number; max_minutes: number };
};
export type RsiCandidate = {
  id: string;
  cycle: string;
  generation: number;
  parent: string | null;
  kind: "project" | "skill" | "profile" | "strategy";
  hypothesis: string;
  status: string;
  changed: string[];
  measurements: RsiMeasurement[];
  verdict: RsiVerdict | null;
  started_at: string;
};
/** A candidate with all it would change, as git writes it. */
export type CandidateLook = { candidate: RsiCandidate; before: RsiMeasurement[]; diff: string; cut: boolean };
export type RsiStrategy = { id: string; text: string; since: string };
/** A goal RSI keeps at by itself, for up to 24 hours (ADR-104). */
export type RsiGoal = {
  id: string;
  objective: string;
  state: "working" | "resting" | "paused" | "asks" | "finished" | "incomplete";
  /** What it waits for, asks or answers. */
  why: string | null;
  rest_until: string | null;
  /** Seconds it was at it, and seconds it still has. */
  worked: number;
  left: number;
  rounds: number;
  best: string | null;
  said: { at: string; who: "user" | "rsi"; text: string; taken: boolean }[];
};
export type RsiState = {
  config: RsiConfig | null;
  valid?: string | null;
  baseline?: { at: string; version: string; measurements: RsiMeasurement[] } | null;
  fresh?: boolean;
  candidates: RsiCandidate[];
  lessons: { at: string; candidate: string | null; positive: boolean; statement: string }[];
  /** The newest first; one that still runs has not ended. */
  cycles: { id: string; started_at: string; ended_at?: string | null; stop?: string | null }[];
  strategy: { current: RsiStrategy | null; trial: { strategy: RsiStrategy; cycles: number } | null };
  mode?: "independent" | "orchestrated";
  running: boolean;
  goal?: RsiGoal | null;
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
  /** The paths it was planned to change. */
  touches: string[];
  /** How often it was done again because other work landed first. */
  redone: number;
  /** The work it was last done again for. */
  beside: string[];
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
  /** The machine it runs on; null is this computer. */
  machine: string | null;
  /** The model or agent that did it. */
  who: string | null;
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
  /** A model, or an agent of this computer as `agent/codex:model@effort`. */
  worker_model: string | null;
  /** Who else it may give work to, written the same way. */
  other_workers: string[];
  max_workers: number;
  machines: string[];
  work_here: boolean;
  max_attempts: number;
  max_depth: number;
  integration_checks: string[];
  allowed_checks: string[];
  require_approval: boolean;
};
export type OrchestratorBoard = {
  settings: OrchestratorSettings;
  goal: string | null;
  goal_at: string | null;
  finished: string | null;
  /** The run that carries it, when this Octopus started it. */
  run: string | null;
  items: WorkItem[];
  workers: WorkerRow[];
  events: BoardEvent[];
  messages: BoardMessage[];
  /** What the workers of this computer do now, by work item. */
  now: Record<string, OctopusEvent[]>;
};
/** One work item with its attempts, changes and last steps. */
export type WorkLook = {
  item: WorkItem;
  workers: WorkerRow[];
  /** As git writes it. */
  diff: string;
  cut: boolean;
  steps: OctopusEvent[];
};

/** Cloud, hosts and machines (spec Part X). */
export type CloudStorage =
  | { kind: "folder"; path: string }
  | { kind: "relay"; url: string }
  | { kind: "s3"; endpoint: string; bucket: string; region: string; path_style: boolean };
/** When a project is uploaded besides by hand: never, every so many minutes,
 *  or each time work verifies. */
/** Manual, minutes, or after: verified work, any agent work, significant changes. */
export type SyncWhen = null | number | "verified" | "done" | "changes";
export type CloudRelation = "cloud empty" | "in sync" | "ahead" | "behind" | "diverged";
export type CloudRuntime = {
  holder: string;
  state: string;
  job: string | null;
  jobs_today: number;
  usd_today: number;
  at?: string;
};
export type CloudStatus = {
  local_version: string | null;
  cloud_version: string | null;
  cloud_seq: number | null;
  cloud_pushed_by: string | null;
  relation: CloudRelation;
  unsaved_changes: number;
  jobs: number;
  runtimes: CloudRuntime[];
};
export type Deployment = { host: string; id: string; dir: string };
export type CloudView =
  | { connected: false }
  | {
      connected: true;
      config: {
        storage: CloudStorage;
        device: string;
        sync: string;
        every_minutes?: number;
        changes?: { files: number; quiet_minutes: number };
        push_before_handoff?: boolean;
      };
      status: CloudStatus | null;
      error: string | null;
      deployments: Deployment[];
      last_auto_push: { at: string; ok: boolean; message: string } | null;
      /** Phones that may reach this computer, and how their connection stands. */
      live: LivePhones;
    };
export type LivePhones = {
  phones: { device: string; at: string }[];
  now: { state: "connecting" | "ready" | "away" | "failed"; phones: string[]; problem: string | null } | null;
};
export type PushPlan = {
  version: string;
  objects_needed: number;
  objects_missing: number;
  bytes_missing: number;
  versions_missing: number;
  secrets: string[];
  /** What the versions before it hold besides, as `path@content`. */
  secrets_earlier: string[];
};
export type PushReport = { version: string; uploaded: number; bytes: number; head_seq: number; up_to_date: boolean };
export type CatchUpReport = {
  cloud_version: string | null;
  fetched: number;
  up_to_date: boolean;
  outcome: { result: string; conflicts?: string[]; auto_merged?: string[] } | null;
};
export type CloudJob = {
  job: { id: string; objective: string; created_by: string; created_at: string };
  lease: { holder: string; expires_at: string } | null;
  result: {
    holder: string;
    state: string;
    summary: string;
    version: string | null;
    finished_at: string;
    cost_usd: number | null;
  } | null;
};
export type CatalogEntry = {
  id: string;
  name: string;
  uses: ("compute" | "storage")[];
  support: "provisioned" | "over_ssh" | "s3";
  url: string;
  page_said: string;
  check: string;
  read_on: string;
};
export type HostReach =
  | { kind: "ssh"; target: string; port?: number | null; windows?: boolean }
  | { kind: "wsl"; distro: string };
export type HostRow = { name: string } & HostReach;
export type HostList = { hosts: HostRow[]; wsl: string[]; ssh_aliases: string[]; signed_in?: string[] };
export type HostProbe = {
  os: string;
  arch: string;
  cpus: number;
  memory_mb: number;
  disk_free_mb: number;
  octopus: string | null;
  tools: string[];
};
export type RuntimeOnHost = { host: string; dir: string; runtime: { running: boolean; managed: boolean; log: string } };
export type ComputeProvider = "hetzner" | "digitalocean";
export type Price = { hourly: number; monthly: number; currency: string };
export type Offer = {
  provider: string;
  size: string;
  region: string;
  cpus: number;
  memory_mb: number;
  disk_gb: number;
  arch: string;
  price: Price;
};
export type MachineRow = {
  name: string;
  provider: string;
  size: string;
  region: string;
  address: string | null;
  state: string;
  requested_at: string;
  deleted_at: string | null;
  price: Price;
  estimated_cost: number;
  /** When Octopus deletes it, if the user chose a time. */
  delete_at: string | null;
  /** Also with unfinished work on it. */
  delete_anyway: boolean;
  /** Why it was kept after that time, or what deleting it left to do. */
  note: string | null;
};
/** `by_end` is null when there is too little to tell. */
export type Cost = { so_far: number; by_end: number | null };
/** USD per million tokens. */
export type ModelPrice = { input_per_mtok: number; output_per_mtok: number; cached_input_per_mtok: number | null };
export type CostPart = {
  what: "runs" | "advisor" | "orchestrator" | "workers" | "skills" | "rsi";
  so_far: number;
  count: number;
  without_cost: number;
};
export type Costs = {
  month: string;
  ends: string;
  machines: (Cost & { name: string; provider: string; size: string; currency: string; deleted: boolean })[];
  models: Cost & { count: number; without_cost: number; days: number };
  projects: { name: string; so_far: number; count: number; without_cost: number; parts: CostPart[] }[];
  prices: (ModelPrice & { model: string })[];
  unpriced: string[];
  /** `at_least`: some of it has no known cost. */
  totals: (Cost & { currency: string; at_least: boolean })[];
  notes: string[];
};
export type DeployOptions = {
  model?: string;
  base_url?: string;
  binary?: string;
  storage_path?: string;
  env?: string[];
  allowed_checks?: string[];
  max_usd_per_day?: number;
  idle_exit_minutes?: number;
  relay_admin?: string;
};
export type StorageRequest =
  | { kind: "folder"; path: string }
  | { kind: "relay"; url: string; token?: string }
  | {
      kind: "s3";
      endpoint: string;
      bucket: string;
      region?: string;
      path_style?: boolean;
      access_key?: string;
      secret_key?: string;
    };

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

const STORAGE_KEY = "octopus.connection";

/** In the desktop app the Tauri side runs the server and hands over the
 *  connection; in a plain browser (development) it is entered once. */
export async function connect(): Promise<Connection | null> {
  if ("__TAURI_INTERNALS__" in window) {
    const { invoke } = await import("@tauri-apps/api/core");
    // The app moved to another API: nothing is sent to the old one again.
    void import("@tauri-apps/api/event").then((e) => e.listen("connection-changed", () => location.reload()));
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

/** What the administrator of this computer allows; what is left out is. */
export type Managed = {
  active: boolean;
  policy: {
    providers: string[] | null;
    agents: string[] | null;
    other_addresses: boolean | null;
    full_access: boolean | null;
    cloud: boolean | null;
    hosts: boolean | null;
    chat_services: boolean | null;
    plugins?: boolean | null;
    computer?: boolean | null;
    contact: string | null;
  };
  /** Why the policy cannot be used; nothing works until it can. */
  broken?: string;
};
/** What a project's own file does in each new workspace, once the user
 *  allows it. */
export type WorkspaceFile = {
  file: string;
  /** It says something that waits for that. */
  acts: boolean;
  trusted: boolean;
  digest: string;
  setup: string[];
  archive: string[];
  checks: string[];
  terminals: { title?: string; command: string }[];
  machines: { name: string; create: string; destroy: string; suspend?: string; resume?: string }[];
  issue_task: string | null;
};
/** A terminal of the server (spec §86). It goes on when its view closes. */
export type TerminalInfo = {
  id: string;
  /** The project it belongs to. */
  owner: string;
  title: string;
  /** One "beside" came with its workspace and ends with it. */
  kind: "shell" | "agent" | "setup" | "beside" | "wsl";
  /** The machine it is on; this computer without one. */
  host?: string;
  started_at: string;
  running: boolean;
  exit_code: number | null;
  /** Bytes its programs may use together. */
  memory_limit: number | null;
  /** Its programs run on this computer, so what they use is seen. */
  here: boolean;
  /** Why Octopus ended it, when it did so on its own. */
  ended_because?: string;
  ended_at?: string;
  /** The workspace it works in; without one, the project itself. */
  place?: string;
  /** It rang or asked for the user since they last typed. */
  attention?: { at: string; text: string };
  /** It may start others, each with a terminal of its own. */
  team?: boolean;
  /** The terminal of the agent that started it. */
  lead?: string;
  /** The agent in it, by its id. */
  agent?: string;
  /** What the agent calls the conversation in it. */
  session?: string;
  /** The Linux of this computer's WSL it runs in. */
  inside?: string;
  /** The user chose something else for the agent since it was started. */
  news?: boolean;
  /** What the agent last said of itself; nothing when it cannot. */
  stage?: "working" | "done";
  /** Its program was ended to free memory, and goes on when it is woken. */
  asleep?: boolean;
  /** How often it was woken: each time its output starts anew. */
  woken?: number;
};
/** What a terminal's programs use together. */
export type Usage = { memory: number; cpu: number; processes: number };
export type Load = {
  terminals: Record<string, Usage>;
  computer: { memory_total: number; memory_used: number };
  /** The machines and WSLs terminals are on, once they were asked. */
  machines: Record<string, { memory_total: number; memory_used: number } | { error: string }>;
};
/** How an agent starts, as far as it can be told. */
export type AgentHow = {
  /** Its usual one, without it. */
  model?: string;
  /** How long it thinks; its usual effort, without it. */
  effort?: string;
  permissions?: "ask" | "edits" | "full";
  account?: string;
  /** Its terminals use one background server together. */
  shared_server?: boolean;
};
/** What is left on a prepaid account, as its provider says. */
export type Balance = {
  preset: string;
  name: string;
  account?: string;
  left: { amount: number; currency: string }[];
  /** It is what this key may still spend, not what the account has. */
  of_key: boolean;
  problem?: string;
};
/** The user's accounts of an agent CLI; `now` is what it starts as, and
 *  nothing in it the agent's usual sign-in. */
export type AgentAccounts = {
  can: boolean;
  accounts: string[];
  now: string | null;
  switch: boolean;
  limits: AccountLimits[];
};

export type Launcher = {
  id: string;
  name: string;
  installed: boolean;
  /** It can work without somebody at its terminal. */
  runs: boolean;
  /** It can be kept from writing, so it can plan. */
  plans: boolean;
  /** What it can be told, the accounts there are, and what is chosen now. */
  can: {
    model: boolean;
    efforts: string[];
    edits: boolean;
    full: boolean;
    shared: boolean;
    accounts: string[];
    now: AgentHow;
  };
  /** It can be talked to in the app; `install` is what that takes first. */
  chat: { ready: boolean; install: string | null } | null;
};
export type Launchers = {
  shells: { id: string; name: string }[];
  agents: Launcher[];
  /** Whether a shell can be opened as administrator; "off" when only the
   *  settings of Windows are in the way. */
  admin: "ready" | "off" | "none";
};
/** A command or agent launch saved by project (ADR-047). */
export type QuickCommand = {
  name: string;
  command?: string;
  agent?: string;
  prompt?: string;
};

export type NewTerminal = {
  shell?: string;
  /** A quick command's name: a shell that runs it, or its agent. */
  command?: string;
  agent?: string;
  prompt?: string;
  /** The agent's; an empty one is its usual one. */
  model?: string;
  effort?: string;
  permissions?: AgentHow["permissions"];
  /** It may start others, each with a terminal of its own. */
  team?: boolean;
  /** A machine's name; this computer without it. */
  host?: string;
  /** The recipe's setup instead of a shell, on a machine or here. */
  setup?: { host?: string; secrets: string[]; digest: string };
  /** The workspace to work in. */
  workspace?: string;
  /** Make it first; without a name, it gets one. */
  new_workspace?: boolean;
  /** On this branch, which is there already. */
  branch?: string;
  /** And a machine for it, by its name in the workspace file. */
  machine?: string;
  /** Other projects the task is over as well, by id. */
  together?: string[];
  /** The most memory its programs may use together. */
  memory_mb?: number;
  /** With the rights of an administrator, which Windows asks about. */
  admin?: boolean;
  cols: number;
  rows: number;
};

/** A project's environment recipe, `.octopus/environment.toml`. */
export type Recipe = {
  os: string[];
  arch: string[];
  cpus: number;
  memory_mb: number;
  disk_mb: number;
  gpu: boolean;
  ports: number[];
  /** Names of the project's secrets it would like. Never values. */
  secrets: string[];
  setup: string[];
  start: string | null;
  image: string | null;
  tools: Record<string, string>;
  env: Record<string, string>;
};
/** The recipe as written. `recipe` is missing when it does not parse, and
 *  `error` says why. */
export type RecipeFile =
  | { file: string; exists: false }
  | { file: string; exists: true; text: string; digest: string; recipe: Recipe | null; error: string | null };
export type Lack = { what: string; needs: string; has: string; fixable: boolean };
export type RecipeExport = { text: string; file: string; note: string | null };

/** What a folder of a project holds. A link is not followed. */
/** What git says about a file, or the most of what is in a folder. */
export type GitState = "ignored" | "untracked" | "added" | "modified" | "conflict";
export type FileEntry = {
  name: string;
  kind: "dir" | "file" | "link" | "other";
  size: number;
  /** Absent where it is as committed, or there is no repository. */
  git?: GitState;
  /** Where a folder leads that holds one folder alone, and so on. */
  through?: string;
};
/** A file whose path holds what was searched for, or a line that does. */
export type Found = { path: string; line?: number; text?: string };

/** A project's environment variable, kept in the OS keychain. Its value
 *  cannot be read back. */
export type Secret = {
  name: string;
  /** Agents in terminals get it. */
  agents: boolean;
  /** The commands that check work get it, also when nobody watches. */
  checks: boolean;
  /** All of that on the user's other machines too. */
  machines: boolean;
};

export type GitChange = {
  path: string;
  from?: string;
  staged?: string;
  unstaged?: string;
  conflict: boolean;
};
export type GitView = {
  status: {
    branch: string | null;
    head: string | null;
    upstream: string | null;
    ahead: number;
    behind: number;
    operation: string | null;
    changes: GitChange[];
  };
  issue: { tracker: Tracker; key: string; title: string; url: string } | null;
  host: "github" | "gitlab" | null;
  /** Whose the repository is there. */
  owner: string | null;
  workspaces: { name: string; path: string; branch: string | null }[];
  /** The repositories the workspace is over, the leading one first; none
   *  when it is over this one alone. */
  together: { project: string; name: string; folder: string }[];
  /** Who works in the workspace, to be sent what is said of it. */
  agent: string | null;
};
/** Projects that tasks are often over, saved by name. */
export type Group = {
  name: string;
  projects: { id: string; name: string }[];
  /** How many of it are no longer among the projects. */
  gone: number;
};
export type GitCommit = {
  id: string;
  parents: string[];
  author: string;
  at: string | null;
  subject: string;
  refs: string[];
};
export type GitAction =
  | "stage"
  | "unstage"
  | "commit"
  | "fetch"
  | "pull"
  | "push"
  | "force-push"
  | "continue"
  | "abort"
  | "resolve";
export type Pull = {
  number: number;
  title: string;
  body?: string;
  url: string;
  state: string;
  draft: boolean;
  head: string;
  base: string;
  author: string;
  review?: string;
  mergeable?: boolean;
  auto_merge: boolean;
  checks: { name: string; state: "passed" | "failed" | "running" | "skipped"; url?: string }[];
};
/** A pull request with its files, as the user looks through it. */
export type PullLook = {
  pull: Pull;
  /** What a review is about; a newer one makes the user look again. */
  commit: string;
  mine: boolean;
  /** What the user said of it last. */
  said?: string;
  files: { path: string; added: number; removed: number; viewed?: boolean }[];
  more: boolean;
  patch: string;
  problem?: string;
};
export type Verdict = "comment" | "approve" | "request_changes";
/** Something said about one line; `old` when it was taken out. */
export type LineRemark = { path: string; line: number; old: boolean; body: string };
export type Tracker = "github" | "gitlab" | "linear" | "jira";
export type Issue = {
  tracker: Tracker;
  key: string;
  title: string;
  body?: string;
  url: string;
  state: string;
  assignee?: string;
  labels: string[];
};
export type LineComment = { id: number; path: string; line: number; end: number; quote: string; body: string };
export type BlameLine = {
  line: number;
  text: string;
  version: string | null;
  by: string | null;
  at: string | null;
  description: string | null;
};
/** Who writes or works: a model, or an installed agent. */
export type Who = { model: string } | { agent: string };

/** A service people can ask a bot on. */
export type Service = "telegram" | "slack" | "discord" | "lark" | "imessage" | "github" | "linear";

export type BotTemplate = {
  id: string;
  name: string;
  purpose: string;
  soul: string;
  edits: boolean;
  gather: string[];
  schedule: [when: string, task: string] | null;
  example: string;
};

/** What a bot has of its owner's Google account. */
export type GoogleUse = {
  /** A Gmail search; empty for the inbox. */
  mail?: string | null;
  days?: number | null;
  drafts?: boolean;
};

export type GoogleState = {
  connected: boolean;
  client: string | null;
  drafts: boolean;
  /** Set while a sign-in waits for the browser. */
  url: string | null;
  /** Why the last one did not work. */
  why: string | null;
};

export type BotFields = {
  name: string;
  purpose: string;
  model?: string | null;
  agent?: string | null;
  /** What its agent is told; the agent's usual ones, without them. */
  agent_model?: string | null;
  effort?: string | null;
  /** Where it is listed. */
  folder?: string | null;
  edits: boolean;
  checks?: string[];
  /** Commands whose output it is shown. */
  gather?: string[];
  google?: GoogleUse;
  who_can_ask: string[];
  max_minutes?: number | null;
  max_cost_usd?: number | null;
  template?: string | null;
  enabled: boolean;
};

export type BotItem = {
  id: string;
  bot: string;
  from: { by: "owner" } | { by: "schedule" | "webhook" | "bot" | "person"; who: string };
  text: string;
  data?: string;
  state: "pending" | "active" | "needs_you" | "completed" | "failed" | "cancelled";
  created_at: string;
  updated_at: string;
  /** The chat with its owner it is in, when not the first. */
  chat?: string;
  /** The request it goes on from. */
  after?: string;
  /** They go with its answer. */
  files?: { name: string; bytes: number }[];
  /** Someone else's words are in it. */
  outside: boolean;
  approved: boolean;
  run_id?: string;
  task_id?: string;
  verified: boolean;
  answer?: string;
  notes?: { at: string; owner: boolean; text: string }[];
  undelivered?: string;
  /** Its answer waits for the user before it goes to who asked. */
  post?: "held" | "due";
  to_remember?: string[];
  /** Mails it wrote. `why` says why one is not in Gmail. */
  drafts?: { to?: string; subject?: string; text: string; why?: string }[];
};

export type Bot = BotFields & {
  channels?: { service: Service; chats?: string[]; url?: string }[];
  created_at: string;
  waiting: number;
  active: BotItem | null;
  needs_you: number;
  last: BotItem | null;
};

export type BotLine = {
  service: Service;
  chats: string[];
  url: string | null;
  read_at: string | null;
  error: string | null;
  /** Who asked without being on its list. */
  wants: { who: string; name: string; at: string }[];
};

export type RoomMember = { project: string; bot: string };
export type Room = { name: string; members: RoomMember[] };

/** A chat of the owner's with a bot, besides the first. */
export type BotChat = { id: string; title: string; created_at: string; closed: boolean };

export type BotDetail = Bot & {
  items: BotItem[];
  chats: BotChat[];
  lines: BotLine[];
  soul: string;
  memory: string;
  neighbours: RoomMember[];
};

export type BroughtBot = {
  soul: string;
  memory: string;
  schedules: { name: string; schedule: string; tz: string | null; task: string }[];
  left_out: string[];
};

/** `due` is there while it can be made up for. */
export type Outcome = { at: string; what: string; run_id?: string; detail?: string; due?: string };

export type AutomationFields = {
  name: string;
  schedule: string;
  tz?: string | null;
  task?: string;
  rsi?: boolean;
  checks?: string[];
  model?: string | null;
  agent?: string | null;
  bot?: string | null;
  reuse_session?: boolean;
  max_minutes?: number | null;
  max_cost_usd?: number | null;
  precheck?: string | null;
  grace_minutes?: number;
  enabled: boolean;
};

export type Automation = AutomationFields & {
  next: string | null;
  last?: Outcome;
  history?: Outcome[];
  hook?: { id: string; url?: string };
};

/** The secret is shown this once. */
export type NewHook = { secret: string; url: string | null; no_relay: string | null; local: string };

export type McpServer = {
  command?: string;
  args?: string[];
  env?: string[];
  url?: string;
  /** Names of the values the keychain holds for it. */
  private?: string[];
  sign_in?: boolean;
  client?: string;
} & Partial<McpWho>;
/** Agents and projects that do not get it; or the only projects that do. */
export type McpWho = { not_for: string[]; not_in: string[]; only_in?: string[] | null };
export type McpState = "ready" | "needs_sign_in" | "needs_value" | "not_found" | "failed";
export type McpRow = McpServer & { name: string; state: McpState; why?: string; tools?: number; missing?: string[] };
export type McpRead = McpServer & { name: string; missing: string[] };
export type McpFound = McpServer & { agent: string; file: string; project?: string; name: string };
export type McpAgent = { id: string; name: string; at_start: boolean; own_file: string | null; kept: boolean };
export type McpList = {
  servers: McpRow[];
  agents: McpAgent[];
  /** Sign-ins that wait for the user: the address of each. */
  signing: Record<string, string>;
  projects: { id: string; name: string }[];
  keychain: string;
};

export class Client {
  constructor(readonly conn: Connection) {}

  /** A file's bytes, out or in. `host` is empty for this computer. */
  private async content(project: string, at: Record<string, string>, body?: Blob): Promise<Response> {
    const query = new URLSearchParams(at);
    const r = await fetch(`${this.conn.base}/projects/${project}/files/content?${query}`, {
      method: body ? "POST" : "GET",
      headers: {
        Authorization: `Bearer ${this.conn.token}`,
        ...(body ? { "Content-Type": "application/octet-stream" } : {}),
      },
      body,
    });
    if (!r.ok) {
      const json = (await r.json().catch(() => ({}))) as { error?: string };
      const large = r.status === 413 ? "That file is too large to send there." : undefined;
      throw new ApiError(r.status, json.error ?? large ?? r.statusText);
    }
    return r;
  }
  files = (project: string, path: string, host: string) =>
    this.call<FileEntry[]>(
      "GET",
      `/projects/${project}/files?${new URLSearchParams({ path, ...(host && { host }) })}`,
    );
  readFile = async (project: string, path: string, host: string) =>
    new Uint8Array(await (await this.content(project, { path, ...(host && { host }) })).arrayBuffer());
  writeFile = async (project: string, path: string, host: string, body: Blob, replace: boolean) => {
    await this.content(project, { path, ...(host && { host }), replace: String(replace) }, body);
  };
  /** Only over the content with that SHA-256; over nothing, only where no
   *  file is. */
  saveFile = async (project: string, path: string, host: string, body: Blob, over: string | null) => {
    const how: Record<string, string> = over === null ? { replace: "false" } : { replace: "true", over };
    await this.content(project, { path, ...(host && { host }), ...how }, body);
  };
  plugins = () => this.call<import("./plugins").Plugin[]>("GET", "/plugins");
  /** Fetches one and says what it is; nothing is installed. */
  pluginLook = (from: string | { id: string; catalog: string }) =>
    this.call<import("./plugins").LookedAt>("POST", "/plugins/look", typeof from === "string" ? { from } : from);
  /** The file with the choices one takes along (ADR-096). */
  preferences = () => this.call<Preferences>("GET", "/preferences");
  setPreferences = (changes: Record<string, string | number | boolean>) =>
    this.call<Preferences>("POST", "/preferences", { changes });
  /** The catalogs plugins are listed in, and what is newer in them. */
  catalogs = () => this.call<import("./plugins").Catalogs>("GET", "/plugin-catalogs");
  catalogAdd = (url: string, at: string) =>
    this.call<import("./plugins").Catalogs>("POST", "/plugin-catalogs", { url, at });
  catalogRefresh = (url?: string) =>
    this.call<import("./plugins").Catalogs>("POST", "/plugin-catalogs/refresh", { url });
  catalogRemove = (url: string) => this.call<import("./plugins").Catalogs>("POST", "/plugin-catalogs/remove", { url });
  catalogNewer = (newer: import("./plugins").Newer) =>
    this.call<import("./plugins").Catalogs>("POST", "/plugin-catalogs/newer", { newer });
  /** Installs what was looked at, by its digest. */
  pluginAdd = (digest: string) => this.call("POST", "/plugins/add", { digest });
  pluginOn = (id: string, on: boolean) => this.call("POST", `/plugins/${id}/on`, { on });
  pluginBack = (id: string) => this.call("POST", `/plugins/${id}/back`, {});
  pluginRemove = (id: string) => this.call("POST", `/plugins/${id}/remove`, {});
  dictation = () => this.call<import("./dictation").DictationNow>("GET", "/dictation");
  dictationSet = (c: { model?: string; language?: string; words?: string }) =>
    this.call<import("./dictation").DictationNow>("POST", "/dictation/settings", c);
  /** Begins to fetch a model, and the program with the first one. */
  dictationGet = (model: string) => this.call("POST", "/dictation/get", { model });
  dictationRemove = (model: string) =>
    this.call<import("./dictation").DictationNow>("POST", "/dictation/remove", { model });
  /** What is said in a WAV file. */
  hear = async (sound: Blob): Promise<{ text: string }> => {
    const r = await fetch(`${this.conn.base}/dictation/hear`, {
      method: "POST",
      headers: { Authorization: `Bearer ${this.conn.token}`, "Content-Type": "audio/wav" },
      body: sound,
    });
    const json = (await r.json().catch(() => ({}))) as { text?: string; error?: string };
    if (!r.ok) throw new ApiError(r.status, json.error ?? r.statusText);
    return { text: json.text ?? "" };
  };
  /** Which content a file on this computer has now. */
  fileVersion = async (project: string, path: string) =>
    (await this.call<{ sha256: string }>("GET", `/projects/${project}/files/version?${new URLSearchParams({ path })}`))
      .sha256;
  /** Its text as the formatter of its language writes it, or null where
   *  none is installed. */
  formatFile = async (project: string, path: string, text: string) =>
    (await this.call<{ text: string | null }>("POST", `/projects/${project}/files/format`, { path, text })).text;
  /** Who wrote its lines, by git. */
  fileBlame = (project: string, path: string) =>
    this.call<import("./doc").Blamed[]>("GET", `/projects/${project}/git/blame?${new URLSearchParams({ path })}`);
  /** In the whole project; names, or with `text` the lines of files. */
  /** What a JSON file may hold: its own schema first, then what that
   *  refers to. */
  schemas = (path: string, said: string | null) =>
    this.call<{ url: string; schema: unknown }[]>("GET", `/schemas?${new URLSearchParams({ path, ...(said && { said }) })}`);
  searchFiles = (project: string, q: string, text: boolean, host: string, pattern = false) =>
    this.call<{ found: Found[]; more: boolean }>(
      "GET",
      `/projects/${project}/files/search?${new URLSearchParams({ q, text: String(text), pattern: String(pattern), ...(host && { host }) })}`,
    );
  renameFile = (project: string, from: string, to: string, host: string) =>
    this.call<unknown>("POST", `/projects/${project}/files/rename`, { from, to, ...(host && { host }) });
  /** A folder goes only with `folder`, and then with all it holds. */
  removeFile = (project: string, path: string, folder: boolean, host: string) =>
    this.call<unknown>("POST", `/projects/${project}/files/remove`, { path, folder, ...(host && { host }) });
  deployments = (project: string) => this.call<{ host: string }[]>("GET", `/projects/${project}/deployments`);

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

  private async bytes(path: string): Promise<Blob> {
    const r = await fetch(this.conn.base + path, { headers: { Authorization: `Bearer ${this.conn.token}` } });
    if (r.ok) return r.blob();
    const json = (await r.json().catch(() => ({}))) as { error?: string };
    throw new ApiError(r.status, json.error ?? r.statusText);
  }

  private at = (q: Record<string, string | undefined>) => {
    const set = Object.entries(q).filter((e): e is [string, string] => !!e[1]);
    return set.length ? `?${new URLSearchParams(set)}` : "";
  };
  git = (project: string, workspace: string) =>
    this.call<GitView>("GET", `/projects/${project}/git${this.at({ workspace })}`);
  gitDiff = (project: string, workspace: string, path: string, staged: boolean, ignoreSpace: boolean) =>
    this.call<{ diff: string }>(
      "GET",
      `/projects/${project}/git/diff${this.at({
        workspace,
        path,
        staged: staged ? "true" : "",
        ignore_space: ignoreSpace ? "true" : "",
      })}`,
    ).then((d) => d.diff);
  /** One copy of a file, or null where it is not there. */
  gitBlob = async (project: string, workspace: string, path: string, side: "head" | "index" | "work") => {
    const r = await fetch(`${this.conn.base}/projects/${project}/git/blob${this.at({ workspace, path, side })}`, {
      headers: { Authorization: `Bearer ${this.conn.token}` },
    });
    if (r.status === 404) return null;
    if (!r.ok) {
      const json = (await r.json().catch(() => ({}))) as { error?: string };
      throw new ApiError(r.status, json.error ?? r.statusText);
    }
    return new Uint8Array(await r.arrayBuffer());
  };
  gitGraph = (project: string, workspace: string) =>
    this.call<GitCommit[]>("GET", `/projects/${project}/git/graph${this.at({ workspace, limit: "200" })}`);
  gitDo = (
    project: string,
    workspace: string,
    action: GitAction,
    o: { paths?: string[]; message?: string; keep?: "ours" | "theirs" | "edited" } = {},
  ) => this.call<unknown>("POST", `/projects/${project}/git/do`, { workspace, action, ...o });
  draftCommit = (project: string, workspace: string, who: Who) =>
    this.call<{ message: string }>("POST", `/projects/${project}/git/draft`, { workspace, ...who });
  /** The open ones; with `search`, whatever the service finds. */
  pulls = (project: string, workspace: string, search?: string) =>
    this.call<{ pulls: Pull[]; stack: Pull[] }>("GET", `/projects/${project}/pulls${this.at({ workspace, search })}`);
  pullLook = (project: string, number: number) => this.call<PullLook>("GET", `/projects/${project}/pulls/${number}/look`);
  pullReview = (project: string, number: number, b: { verdict: Verdict; body: string; commit: string; lines: LineRemark[] }) =>
    this.call<unknown>("POST", `/projects/${project}/pulls/${number}/review`, b);
  pullViewed = (project: string, number: number, path: string, on: boolean) =>
    this.call<unknown>("POST", `/projects/${project}/pulls/${number}/viewed`, { path, on });
  /** The newest one of each workspace's branch; the project's own folder has no name. */
  pullsByPlace = (project: string) =>
    this.call<Record<string, PullState>>("GET", `/projects/${project}/pulls/places`);
  currentPull = (project: string, workspace: string) =>
    this.call<Pull | null>("GET", `/projects/${project}/pulls/current${this.at({ workspace })}`);
  openPull = (
    project: string,
    workspace: string,
    b: { title: string; body: string; base?: string; draft: boolean },
  ) => this.call<Pull>("POST", `/projects/${project}/pulls`, { workspace, ...b });
  draftPull = (project: string, workspace: string, base: string, who: Who) =>
    this.call<{ title: string; body: string }>("POST", `/projects/${project}/pulls/draft`, { workspace, base, ...who });
  pullDo = (
    project: string,
    number: number,
    action: "merge" | "hold" | "retarget",
    b: { method?: string; when_ready?: boolean; base?: string } = {},
  ) => this.call<Pull>("POST", `/projects/${project}/pulls/${number}/${action}`, b);
  issues = (project: string, tracker: Tracker, search: string) =>
    this.call<Issue[]>("GET", `/projects/${project}/issues${this.at({ tracker, search })}`);
  /** The columns of a board of these issues, as work goes through them. */
  issueColumns = (project: string, tracker: Tracker) =>
    this.call<string[]>("GET", `/projects/${project}/issues/columns${this.at({ tracker })}`);
  /** GitHub Projects of an owner; `@me` for the user's own. */
  boards = (project: string, owner: string) =>
    this.call<{ number: number; title: string; url: string }[]>(
      "GET",
      `/projects/${project}/boards${this.at({ owner })}`,
    );
  board = (project: string, owner: string, number: number) =>
    this.call<{ columns: string[]; cards: { id: string; title: string; status: string; url?: string }[] }>(
      "GET",
      `/projects/${project}/boards/${number}${this.at({ owner })}`,
    );
  moveCard = (project: string, owner: string, number: number, card: string, to: string) =>
    this.call<unknown>("POST", `/projects/${project}/boards/${number}`, { owner, card, to });
  issue = (project: string, tracker: Tracker, key: string) =>
    this.call<{ issue: Issue; states: string[] }>(
      "GET",
      `/projects/${project}/issues/${tracker}/${encodeURIComponent(key)}`,
    );
  issueDo = (project: string, i: Issue, action: "comment" | "move", b: { message?: string; state?: string }) =>
    this.call<Issue>("POST", `/projects/${project}/issues/${i.tracker}/${encodeURIComponent(i.key)}/${action}`, b);
  startIssue = (project: string, i: Issue, who: Who | null) =>
    this.call<{ workspace: { workspace: { name: string; path: string } }; run: RunInfo | null }>(
      "POST",
      `/projects/${project}/issues/${i.tracker}/${encodeURIComponent(i.key)}/start`,
      who ?? {},
    );
  comments = (project: string, workspace: string) =>
    this.call<LineComment[]>("GET", `/projects/${project}/comments${this.at({ workspace })}`);
  addComment = (project: string, workspace: string, c: { path: string; line: number; end?: number; body: string }) =>
    this.call<LineComment>("POST", `/projects/${project}/comments`, { workspace, ...c });
  removeComments = (project: string, workspace: string, ids: number[]) =>
    this.call<unknown>("POST", `/projects/${project}/comments/remove`, { workspace, ids });
  sendComments = (project: string, workspace: string, who: Who) =>
    this.call<{ run: RunInfo; comments: number }>("POST", `/projects/${project}/comments/send`, { workspace, ...who });
  /** The comments on all of a workspace's repositories, to its agent. */
  tellAgent = (project: string, workspace: string) =>
    this.call<{ to: string; comments: number }>(
      "POST",
      `/projects/${project}/lanes/${encodeURIComponent(workspace)}/comments`,
      {},
    );
  groups = () => this.call<Group[]>("GET", "/groups");
  saveGroup = (name: string, projects: string[]) => this.call<Group>("POST", "/groups", { name, projects });
  removeGroup = (name: string) => this.call<unknown>("POST", "/groups/remove", { name });
  blame = (project: string, path: string) =>
    this.call<BlameLine[]>("GET", `/projects/${project}/blame${this.at({ path })}`);
  connections = () =>
    this.call<{
      linear: boolean;
      jira: { url: string; email?: string } | null;
      google: GoogleState;
      keychain: string;
    }>("GET", "/connections");
  signInGoogle = (b: { client: string; secret: string; drafts: boolean }) =>
    this.call<{ url: string }>("POST", "/google/sign-in", b);
  answerGoogle = (url: string) => this.call<unknown>("POST", "/google/sign-in/answer", { url });
  stopGoogle = () => this.call<unknown>("POST", "/google/sign-in/stop", {});
  connectTracker = (b: { tracker: "linear" | "jira"; url?: string; email?: string; key: string }) =>
    this.call<unknown>("POST", "/connections", b);
  disconnect = (name: "linear" | "jira" | "google") => this.call<unknown>("POST", `/connections/${name}/remove`, {});

  status = () => this.call<Island>("GET", "/status");
  projects = () => this.call<Project[]>("GET", "/projects");
  agentsNow = () => this.call<AgentNow[]>("GET", "/agents/now");
  addProject = (repo: string) => this.call<Project>("POST", "/projects", { repo });
  tasks = (project: string) => this.call<TaskRow[]>("GET", `/projects/${project}/tasks`);
  startRun = (
    project: string,
    body: {
      task: string;
      model?: string;
      agent?: string;
      agent_model?: string;
      effort?: string;
      permissions?: AgentHow["permissions"];
      checks?: string[];
      workspace?: string;
      new_workspace?: boolean;
    },
  ) => this.call<{ run: string; place: string | null }>("POST", `/projects/${project}/runs`, body);
  runOutput = (project: string, run: string, after: number | null) =>
    this.call<RunOutput>("GET", `/projects/${project}/runs/${run}/output${after === null ? "" : `?after=${after}`}`);
  lanes = (project: string) => this.call<Lanes>("GET", `/projects/${project}/lanes`);
  landLane = (project: string, name: string) =>
    this.call<unknown>("POST", `/projects/${project}/lanes/${encodeURIComponent(name)}/land`, {});
  handoff = (project: string, of: { terminal: string } | { run: string } | { chat: string }) =>
    this.call<Handoff>("GET", `/projects/${project}/handoff?${new URLSearchParams(of).toString()}`);
  /** All it changed, committed or not. */
  laneDiff = async (project: string, name: string) =>
    (await this.call<{ diff: string }>("GET", `/projects/${project}/lanes/${encodeURIComponent(name)}/diff`)).diff;
  startRace = (project: string, task: string, places: string[]) =>
    this.call<Race>("POST", `/projects/${project}/races`, { task, places });
  /** Lands `name`; once it is in, the others are put away. */
  pickRace = (project: string, race: string, name: string) =>
    this.call<unknown>("POST", `/projects/${project}/races/${race}/pick`, { name });
  /** Nobody is compared any more; everybody stays. */
  endRace = (project: string, race: string) =>
    this.call<unknown>("POST", `/projects/${project}/races/${race}/remove`, {});
  /** With `force`, work that never landed goes too. */
  /** The branches a new workspace can go on with, the newest first. */
  branches = (project: string) => this.call<string[]>("GET", `/projects/${project}/branches`);
  workspaceFile = (project: string) => this.call<WorkspaceFile>("GET", `/projects/${project}/workspace-file`);
  trustWorkspaceFile = (project: string, digest: string) =>
    this.call<{ trusted: boolean }>("POST", `/projects/${project}/workspace-file/trust`, { digest });
  removeLane = (project: string, name: string, force: boolean) =>
    this.call<{ branch_deleted: boolean }>("POST", `/projects/${project}/lanes/${encodeURIComponent(name)}/remove`, {
      force,
    });
  botTemplates = () => this.call<BotTemplate[]>("GET", "/bots/templates");
  bots = (project: string) => this.call<Bot[]>("GET", `/projects/${project}/bots`);
  bot = (project: string, name: string) => this.call<BotDetail>("GET", `/projects/${project}/bots/${name}`);
  /** What is not given stays as it was. */
  saveBot = (
    project: string,
    b: Partial<BotFields> & { name: string; soul?: string; new?: boolean; schedule?: boolean },
  ) => this.call<Bot>("POST", `/projects/${project}/bots`, b);
  removeBot = (project: string, name: string) =>
    this.call<unknown>("POST", `/projects/${project}/bots/${name}/remove`, {});
  botPapers = (project: string, name: string, p: { soul?: string; memory?: string }) =>
    this.call<BotDetail>("POST", `/projects/${project}/bots/${name}/papers`, p);
  botPeople = (project: string, name: string, p: { allow: string } | { deny: string }) =>
    this.call<BotDetail>("POST", `/projects/${project}/bots/${name}/people`, p);
  askBot = (project: string, name: string, text: string, chat?: string) =>
    this.call<BotItem>("POST", `/projects/${project}/bots/${name}/ask`, { text, chat });
  /** Makes a chat, or changes the one of that id. */
  botChat = (project: string, name: string, b: { id?: string; title?: string; closed?: boolean }) =>
    this.call<BotChat>("POST", `/projects/${project}/bots/${name}/chats`, b);
  botFile = (project: string, name: string, item: string, n: number) =>
    this.bytes(`/projects/${project}/bots/${name}/items/${item}/files/${n}`);
  botItem = (
    project: string,
    name: string,
    item: string,
    action: "reply" | "approve" | "send" | "cancel" | "remember" | "forget",
    text = "",
  ) => this.call<BotItem>("POST", `/projects/${project}/bots/${name}/items/${item}/${action}`, { text });
  /** What a folder of another assistant holds, without bringing it. */
  lookAtBot = (project: string, from: string) =>
    this.call<{ found: BroughtBot }>("POST", `/projects/${project}/bots/import`, { from, name: "", look: true });
  importBot = (project: string, b: { from: string; name: string; model?: string; agent?: string }) =>
    this.call<{ bot: Bot; found: BroughtBot }>("POST", `/projects/${project}/bots/import`, b);
  /** The key goes to the keychain and is never sent back. */
  connectBot = (project: string, name: string, c: { service: Service; chats: string[]; url?: string; key?: string }) =>
    this.call<{ service: Service; called: string }>("POST", `/projects/${project}/bots/${name}/channels`, c);
  disconnectBot = (project: string, name: string, service: Service) =>
    this.call<unknown>("POST", `/projects/${project}/bots/${name}/channels/${service}/remove`, {});
  rooms = () => this.call<Room[]>("GET", "/rooms");
  /** A room without members is gone. */
  saveRoom = (r: Room) => this.call<Room[]>("POST", "/rooms", r);
  automations = (project: string) => this.call<Automation[]>("GET", `/projects/${project}/automations`);
  saveAutomation = (project: string, a: AutomationFields) =>
    this.call<Automation>("POST", `/projects/${project}/automations`, a);
  removeAutomation = (project: string, name: string) =>
    this.call<unknown>("POST", `/projects/${project}/automations/${encodeURIComponent(name)}/remove`, {});
  runAutomation = (project: string, name: string) =>
    this.call<Outcome>("POST", `/projects/${project}/automations/${encodeURIComponent(name)}/run`, {});
  rerunAutomation = (project: string, name: string, at: string) =>
    this.call<Outcome>("POST", `/projects/${project}/automations/${encodeURIComponent(name)}/rerun`, { at });
  makeHook = (project: string, name: string) =>
    this.call<NewHook>("POST", `/projects/${project}/automations/${encodeURIComponent(name)}/hook`, {});
  removeHook = (project: string, name: string) =>
    this.call<unknown>("POST", `/projects/${project}/automations/${encodeURIComponent(name)}/hook/remove`, {});
  inbox = () => this.call<Inbox>("GET", "/inbox");
  inboxRead = (what: { ids: string[] } | { all: true }) => this.call<Inbox>("POST", "/inbox/read", what);
  inboxSettings = (b: Partial<Omit<InboxSettings, "muted">> & { project?: string; muted?: boolean }) =>
    this.call<InboxSettings>("POST", "/inbox/settings", b);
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
  rsi = (project: string) =>
    this.call<RsiState>("GET", `/projects/${project}/rsi`).then((v) => ({
      ...v,
      candidates: v.candidates ?? [],
      lessons: v.lessons ?? [],
      cycles: v.cycles ?? [],
      strategy: v.strategy ?? { current: null, trial: null },
    }));
  rsiControl = (project: string, action: "enable" | "disable") =>
    this.call<{ enabled: boolean }>("POST", `/projects/${project}/rsi/control`, { action });
  rsiSetup = (project: string, b: RsiSetup) =>
    this.call<{ config: RsiConfig }>("POST", `/projects/${project}/rsi/setup`, b);
  rsiRun = (project: string) => this.call<RunInfo>("POST", `/projects/${project}/rsi/run`, {});
  rsiGoal = (
    project: string,
    b:
      | { act: "mode"; on: boolean }
      | { act: "start" | "edit" | "say"; text: string }
      | { act: "pause" | "resume" | "clear" },
  ) => this.call<unknown>("POST", `/projects/${project}/rsi/goal`, b);
  rsiCandidate = (project: string, candidate: string) =>
    this.call<CandidateLook>("GET", `/projects/${project}/rsi/candidates/${encodeURIComponent(candidate)}`);
  rsiPromote = (project: string, candidate: string, accept_escalated: boolean) =>
    this.call<{ applied: string }>(
      "POST",
      `/projects/${project}/rsi/candidates/${encodeURIComponent(candidate)}/promote`,
      { accept_escalated },
    );
  rsiStrategy = (project: string, action: "trial" | "stop", candidate?: string) =>
    this.call<unknown>("POST", `/projects/${project}/rsi/strategy`, { action, candidate });
  orchestrator = (project: string) => this.call<OrchestratorBoard>("GET", `/projects/${project}/orchestrator`);
  orchestratorControl = (project: string, action: "enable" | "disable" | "pause" | "resume") =>
    this.call<{ settings: OrchestratorSettings }>("POST", `/projects/${project}/orchestrator/control`, { action });
  workerMachines = (project: string, machines: string[], work_here: boolean) =>
    this.call<{ settings: OrchestratorSettings }>("POST", `/projects/${project}/orchestrator/machines`, {
      machines,
      work_here,
    });
  /** With a goal; without one, the work on the board goes on. */
  orchestratorStart = (project: string, goal?: string) =>
    this.call<RunInfo>("POST", `/projects/${project}/orchestrator/start`, goal ? { goal } : {});
  orchestratorSet = (
    project: string,
    b: {
      model?: string;
      worker_model?: string;
      other_workers?: string[];
      max_workers?: number;
      require_approval?: boolean;
      checks?: string[];
      allowed_checks?: string[];
    },
  ) => this.call<{ settings: OrchestratorSettings }>("POST", `/projects/${project}/orchestrator/settings`, b);
  orchestratorSay = (project: string, message: string) =>
    this.call<{ sent: boolean }>("POST", `/projects/${project}/orchestrator/say`, { message });
  /** The commands that test the project, as its own files say. */
  foundChecks = async (project: string) =>
    (await this.call<{ checks: string[] }>("GET", `/projects/${project}/orchestrator/checks`)).checks;
  workLook = (project: string, item: string) =>
    this.call<WorkLook>("GET", `/projects/${project}/orchestrator/items/${encodeURIComponent(item)}`);
  workRetry = (project: string, item: string, guidance: string) =>
    this.call<{ item: string; status: WorkStatus }>(
      "POST",
      `/projects/${project}/orchestrator/items/${encodeURIComponent(item)}/retry`,
      { guidance },
    );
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
  private cloudCall = <T>(project: string, what: string, body?: unknown) =>
    this.call<T>(body === undefined ? "GET" : "POST", `/projects/${project}/cloud${what}`, body);
  cloud = (project: string) => this.cloudCall<CloudView>(project, "");
  cloudConnect = (project: string, to: StorageRequest) => this.cloudCall<unknown>(project, "/connect", to);
  cloudDisconnect = (project: string) => this.cloudCall<unknown>(project, "/disconnect", {});
  cloudPlan = (project: string) => this.cloudCall<PushPlan>(project, "/plan");
  cloudPush = (project: string, o: { allow_secrets?: string[]; without_history?: boolean } = {}) =>
    this.cloudCall<PushReport>(project, "/push", o);
  cloudCatchUp = (project: string) => this.cloudCall<CatchUpReport>(project, "/catch-up", {});
  cloudSync = (project: string, when: SyncWhen) =>
    this.cloudCall<unknown>(project, "/sync", {
      every_minutes: typeof when === "number" ? when : null,
      after_verified: when === "verified",
      mode: when === "done" || when === "changes" ? when : undefined,
    });
  /** Whether queuing work for a machine pushes this copy first. */
  cloudHandoff = (project: string, push: boolean) => this.cloudCall<unknown>(project, "/handoff", { push });
  cloudInvite = (project: string) => this.cloudCall<{ code: string }>(project, "/invite", {});
  cloudPair = (project: string, device: string, relay_admin: string, live: boolean) =>
    this.cloudCall<{ device: string; link: string }>(project, "/pair", { device, relay_admin, live });
  /** Ends a phone's live connection for good; the rest of its pairing stays. */
  removeLive = (project: string, device: string) =>
    this.cloudCall<unknown>(project, `/live/${encodeURIComponent(device)}/remove`, {});
  cloudJobs = (project: string) => this.cloudCall<CloudJob[]>(project, "/jobs");
  cloudQueue = (project: string, task: string) => this.cloudCall<{ id: string }>(project, "/jobs", { task });
  catalog = () => this.call<CatalogEntry[]>("GET", "/cloud/catalog");
  openLink = (url: string) => this.call<{ opened: string }>("POST", "/open-link", { url });
  openCatalogPage = (id: string) => this.call<{ opened: string }>("POST", `/cloud/catalog/${id}/open`, {});
  hosts = () => this.call<HostList>("GET", "/hosts");
  addHost = (h: { kind: "ssh"; name: string; target: string; port?: number; windows?: boolean } | { kind: "wsl"; name: string; distro: string }) =>
    this.call<unknown>("POST", "/hosts", h);
  probeHost = (name: string) => this.call<HostProbe>("POST", `/hosts/${name}/probe`, {});
  removeHost = (name: string) => this.call<unknown>("POST", `/hosts/${name}/remove`, {});
  /** Ends when the user has answered all that `ssh` asked. */
  signInTo = (name: string) => this.call<HostProbe>("POST", `/hosts/${name}/sign-in`, {});
  signOutOf = (name: string) => this.call<unknown>("POST", `/hosts/${name}/sign-out`, {});
  sshAsks = () => this.call<{ asks: SshAsk[] }>("GET", "/ssh");
  /** `null` gives up. */
  answerSsh = (id: number, answer: string | null) => this.call<unknown>("POST", "/ssh/answer", { id, answer });
  runtimeOn = (project: string, host: string) =>
    this.call<RuntimeOnHost>("GET", `/projects/${project}/hosts/${host}`);
  deploy = (project: string, host: string, o: DeployOptions) =>
    this.call<{ host: string; dir: string; sent: string[]; kept: string[] }>("POST", `/projects/${project}/hosts/${host}/deploy`, o);
  stopRuntime = (project: string, host: string) =>
    this.call<unknown>("POST", `/projects/${project}/hosts/${host}/stop`, {});
  undeploy = (project: string, host: string, relay_admin?: string) =>
    this.call<{ token_still_valid: boolean }>("POST", `/projects/${project}/hosts/${host}/undeploy`, { relay_admin });
  machines = () => this.call<MachineRow[]>("GET", "/machines");
  connectCompute = (provider: ComputeProvider, token: string) =>
    this.call<{ offers: number }>("POST", "/machines/connect", { provider, token });
  machineSizes = (provider: ComputeProvider, min_memory_gb: number) =>
    this.call<Offer[]>("GET", `/machines/sizes?provider=${provider}&min_memory_gb=${min_memory_gb}`);
  createMachine = (m: {
    name: string;
    provider: ComputeProvider;
    size: string;
    region: string;
    accept_monthly: number;
    delete_in_hours?: number;
  }) => this.call<{ name: string; address: string }>("POST", "/machines", m);
  costs = () => this.call<Costs>("GET", "/costs");
  /** What a model costs, or nothing to forget it. */
  setPrice = (model: string, price: ModelPrice | null) =>
    this.call<unknown>("POST", "/prices", {
      model,
      price: price && {
        input: price.input_per_mtok,
        output: price.output_per_mtok,
        cached: price.cached_input_per_mtok,
      },
    });
  /** `at` null: it stays until the user deletes it. */
  scheduleMachine = (name: string, at: Date | null, anyway: boolean) =>
    this.call<{ delete_at: string | null }>("POST", `/machines/${name}/schedule`, { delete_at: at, anyway });
  deleteMachine = (name: string) =>
    this.call<{ estimated_cost: number; currency: string }>("POST", `/machines/${name}/delete`, { confirm: name });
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
  /** Those that hold `q`, here or on one of the user's machines. */
  sessions = (o: { q?: string; host?: string; harness?: string } = {}) => {
    const by = new URLSearchParams(Object.entries(o).filter(([, v]) => v) as [string, string][]).toString();
    return this.call<SessionRow[]>("GET", `/sessions${by ? `?${by}` : ""}`);
  };
  session = (ref: string, host?: string) =>
    this.call<SessionDetail>(
      "GET",
      `/sessions/${encodeURIComponent(ref)}${host ? `?host=${encodeURIComponent(host)}` : ""}`,
    );
  /** Goes on with it in a terminal of the project its folder is in. */
  openSession = (ref: string, size: { cols: number; rows: number }) =>
    this.call<TerminalInfo>("POST", `/sessions/${encodeURIComponent(ref)}/open`, size);
  /** The MCP servers agents get. Values go in and never come out. */
  mcp = () => this.call<McpList>("GET", "/mcp");
  /** What a pasted text would add. */
  readMcp = (text: string) => this.call<McpRead[]>("POST", "/mcp/read", { text });
  addMcp = (text: string, replace: boolean) => this.call<{ added: string[] }>("POST", "/mcp", { text, replace });
  foundMcp = () => this.call<McpFound[]>("GET", "/mcp/found");
  copyMcp = (f: McpFound) =>
    this.call<unknown>("POST", "/mcp/found/copy", { agent: f.agent, name: f.name, project: f.project });
  /** Keeps the servers in the file an agent reads itself, or takes them out. */
  keepMcp = (agent: string, keep: boolean) => this.call<unknown>("POST", `/mcp/agents/${agent}`, { keep });
  private mcpOne = <T>(name: string, what: string, body: unknown = {}) =>
    this.call<T>("POST", `/mcp/servers/${encodeURIComponent(name)}/${what}`, body);
  removeMcp = (name: string) => this.mcpOne<unknown>(name, "remove");
  mcpWho = (name: string, who: McpWho) => this.mcpOne<unknown>(name, "who", who);
  mcpValue = (name: string, of: string, value: string) => this.mcpOne<unknown>(name, "value", { name: of, value });
  checkMcp = (name: string) => this.mcpOne<{ tools: string[] }>(name, "check");
  signInMcp = (name: string) => this.mcpOne<{ url: string }>(name, "sign-in");
  /** The address a browser on another device ended at. */
  answerMcp = (name: string, url: string) => this.mcpOne<unknown>(name, "sign-in/answer", { url });
  stopSignInMcp = (name: string) => this.mcpOne<unknown>(name, "sign-in/stop");
  signOutMcp = (name: string) => this.mcpOne<unknown>(name, "sign-out");
  balances = () => this.call<Balance[]>("GET", "/balances");
  agentAccounts = (id: string) => this.call<AgentAccounts>("GET", `/agents/${id}/account`);
  useAccount = (id: string, account: string | null) => this.call<unknown>("POST", `/agents/${id}/account`, { account });
  /** Whether its chats go on as the next account at a limit. */
  switchAccounts = (id: string, on: boolean) => this.call<unknown>("POST", `/agents/${id}/switching`, { on });
  /** A terminal in which the user signs in to an account, made if new. */
  signInAccount = (project: string, agent: string, account: string, size: { cols: number; rows: number }) =>
    this.call<TerminalInfo>("POST", `/projects/${project}/sign-in`, { agent, account, ...size });
  /** What the agent CLIs used, and what is left of their limits. */
  usage = (days: number) => this.call<UsageReport>("GET", `/usage?days=${days}`);
  importSession = (ref: string) => this.call<{ path: string }>("POST", `/sessions/${encodeURIComponent(ref)}/import`);

  /** A stream that reconnects and resumes after the last cursor it saw. */
  secrets = (project: string) =>
    this.call<{ secrets: Secret[]; keychain: string }>("GET", `/projects/${project}/secrets`);
  /** Without a value, only who gets it changes. */
  setSecret = (project: string, s: Secret & { value?: string }) =>
    this.call<unknown>("POST", `/projects/${project}/secrets`, s);
  removeSecret = (project: string, name: string) =>
    this.call<unknown>("POST", `/projects/${project}/secrets/${name}/remove`, {});
  managed = () => this.call<Managed>("GET", "/managed");
  supportReport = () => this.call<{ text: string }>("GET", "/support");
  launchers = () => this.call<Launchers>("GET", "/terminals/launchers");
  /** How it starts from now on; what is left out is its usual. */
  setAgent = (id: string, how: AgentHow) => this.call<Launcher["can"]>("POST", `/agents/${id}/settings`, how);
  agentModels = (id: string) => this.call<string[]>("GET", `/agents/${id}/models`);
  allTerminals = () => this.call<TerminalInfo[]>("GET", "/terminals");
  terminalLoad = () => this.call<Load>("GET", "/terminals/load");
  terminals = (project: string) => this.call<TerminalInfo[]>("GET", `/projects/${project}/terminals`);
  /** What is done with the machine a workspace has for itself. */
  machineDo = (
    project: string,
    workspace: string,
    action: "suspend" | "resume" | "destroy" | "forget",
    force = false,
  ) =>
    this.call<unknown>("POST", `/projects/${project}/lanes/${encodeURIComponent(workspace)}/machine/${action}`, { force });
  openTerminal = (project: string, t: NewTerminal) =>
    this.call<TerminalInfo>("POST", `/projects/${project}/terminals`, t);
  chats = (project: string) => this.call<ChatHead[]>("GET", `/projects/${project}/chats`);
  /** What an agent had before, in any folder: it is started to tell. */
  pastChats = (project: string, agent: string) =>
    this.call<PastChat[]>("GET", `/projects/${project}/chats/past?${new URLSearchParams({ agent })}`);
  /** Goes on with one of them in the app, in the project its folder is of. */
  goOnChat = (project: string, agent: string, c: PastChat) =>
    this.call<ChatHead>("POST", `/projects/${project}/chats/past`, {
      agent,
      session: c.id,
      folder: c.folder,
      title: c.title,
    });
  openChat = (
    project: string,
    b: {
      agent: string;
      prompt?: string;
      permissions?: AgentHow["permissions"];
      workspace?: string;
      new_workspace?: boolean;
      branch?: string;
      together?: string[];
    },
  ) => this.call<ChatHead>("POST", `/projects/${project}/chats`, b);
  chatDo = (project: string, chat: string, b: ChatAct) =>
    this.call<unknown>("POST", `/projects/${project}/chats/${chat}`, b);
  /** What an MCP server shows in a chat. */
  chatView = (project: string, chat: string, view: string) =>
    this.call<ServerView>("GET", `/projects/${project}/chats/${chat}/views/${view}`);
  chatViewAsk = (project: string, chat: string, view: string, method: string, params: unknown) =>
    this.call<unknown>("POST", `/projects/${project}/chats/${chat}/views/${view}`, { method, params });
  /** Its page, for a frame. */
  viewPage = (view: string) => `${this.conn.base}/view/${view}`;
  /** The accounts it could go on as at a limit. */
  chatAccounts = (project: string, chat: string) =>
    this.call<{ now: string | null; others: (string | null)[]; switch: boolean }>(
      "GET",
      `/projects/${project}/chats/${chat}/accounts`,
    );
  /** A second chat that goes on from here. */
  forkChat = (project: string, chat: string) =>
    this.call<ChatHead>("POST", `/projects/${project}/chats/${chat}`, { act: "fork" });
  /** Keeps a file for a chat; its path is what the agent reads it by. */
  chatDrop = async (project: string, chat: string, file: Blob, name: string) => {
    const r = await fetch(`${this.conn.base}/projects/${project}/chats/${chat}/dropped?${new URLSearchParams({ name })}`, {
      method: "POST",
      headers: { Authorization: `Bearer ${this.conn.token}`, "Content-Type": "application/octet-stream" },
      body: file,
    });
    const json = (await r.json().catch(() => ({}))) as { path?: string; error?: string };
    if (!r.ok || !json.path) throw new ApiError(r.status, json.error ?? r.statusText);
    return json.path;
  };
  chatFiles = (project: string, chat: string, q: string) =>
    this.call<string[]>("GET", `/projects/${project}/chats/${chat}/files?${new URLSearchParams({ q })}`);
  /** Goes on in the agent's own interface, and back. */
  chatToTerminal = (project: string, chat: string, size: { cols: number; rows: number }, copy = false) =>
    this.call<TerminalInfo>("POST", `/projects/${project}/chats/${chat}/terminal`, { ...size, copy });
  /** What was closed last, the newest first. */
  closed = (project: string) => this.call<Closed[]>("GET", `/projects/${project}/closed`);
  reopen = (project: string, key: string, size: { cols: number; rows: number }) =>
    this.call<{ chat?: ChatHead; terminal?: TerminalInfo }>("POST", `/projects/${project}/closed/${key}`, size);
  terminalToChat = (project: string, terminal: string) =>
    this.call<ChatHead>("POST", `/projects/${project}/terminals/${terminal}/chat`, {});
  /** A terminal with the command written in it; Enter is the user's. */
  installChat = (project: string, agent: string, size: { cols: number; rows: number }) =>
    this.call<TerminalInfo>("POST", `/projects/${project}/chats/install`, { agent, ...size });
  /** What changed in a chat after revision `since`, as it comes. */
  chatSocket(project: string, chat: string, since: number): WebSocket {
    const url = `${this.conn.base.replace(/^http/, "ws")}/projects/${project}/chats/${chat}/attach?since=${since}`;
    return new WebSocket(url, ["octopus.v1", `octopus-token.${this.conn.token}`]);
  }
  quickCommands = (project: string) => this.call<QuickCommand[]>("GET", `/projects/${project}/commands`);
  saveQuickCommand = (project: string, q: QuickCommand) =>
    this.call<QuickCommand>("POST", `/projects/${project}/commands`, q);
  removeQuickCommand = (project: string, name: string) =>
    this.call<unknown>("POST", `/projects/${project}/commands/${encodeURIComponent(name)}/remove`, {});
  environment = (project: string) => this.call<RecipeFile>("GET", `/projects/${project}/environment`);
  initEnvironment = (project: string) => this.call<{ wrote: string }>("POST", `/projects/${project}/environment/init`, {});
  /** What this computer, or a machine, lacks for the project. */
  checkEnvironment = (project: string, host: string | null) =>
    this.call<{ fits: boolean; lacks: Lack[] }>("POST", `/projects/${project}/environment/check`, host ? { host } : {});
  exportEnvironment = (project: string, format: "dockerfile" | "devcontainer" | "cloud-init") =>
    this.call<RecipeExport>("GET", `/projects/${project}/environment/export/${format}`);
  /** Ends an agent's program and keeps its terminal and conversation. */
  sleepTerminal = (project: string, id: string) =>
    this.call<TerminalInfo>("POST", `/projects/${project}/terminals/${id}/sleep`, {});
  wakeTerminal = (project: string, id: string, size: { cols: number; rows: number }) =>
    this.call<TerminalInfo>("POST", `/projects/${project}/terminals/${id}/wake`, size);
  /** Ends it and has the same conversation go on, with what was changed for
   *  the agent since. */
  restartTerminal = (project: string, id: string, size: { cols: number; rows: number }) =>
    this.call<TerminalInfo>("POST", `/projects/${project}/terminals/${id}/restart`, size);
  /** The ids of the agents installed in a Linux of WSL. */
  agentsInside = (name: string) => this.call<string[]>("GET", `/wsl/${encodeURIComponent(name)}/agents`);
  /** After how many minutes of waiting agents sleep; null is never. */
  sleepAfter = () => this.call<{ after_minutes: number | null }>("GET", "/agents/sleep");
  /** When chats that are over are closed. */
  settles = () => this.call<Settles>("GET", "/agents/settle");
  setSettles = (s: Settles) => this.call<Settles>("POST", "/agents/settle", s);
  setSleepAfter = (after_minutes: number | null) =>
    this.call<{ after_minutes: number | null }>("POST", "/agents/sleep", { after_minutes });
  closeTerminal = (project: string, id: string) =>
    this.call<unknown>("POST", `/projects/${project}/terminals/${id}/close`, {});
  /** Keeps a file for a terminal, and says what to type for it. */
  dropOn = async (project: string, id: string, file: Blob, name: string) => {
    const r = await fetch(
      `${this.conn.base}/projects/${project}/terminals/${id}/dropped?${new URLSearchParams({ name })}`,
      {
        method: "POST",
        headers: { Authorization: `Bearer ${this.conn.token}`, "Content-Type": "application/octet-stream" },
        body: file,
      },
    );
    const json = (await r.json().catch(() => ({}))) as { text?: string; error?: string };
    if (!r.ok || !json.text) throw new ApiError(r.status, json.error ?? r.statusText);
    return json.text;
  };
  webState = () => this.call<WebState>("GET", "/browser");
  setWeb = (b: { idle?: number; profile?: string; project?: string }) => this.call<unknown>("POST", "/browser/settings", b);
  webTabs = (project: string) =>
    this.call<{ tabs: WebTab[]; usual: string }>("GET", `/projects/${project}/browser/tabs`);
  openWeb = (project: string, b: WebOpen) => this.call<WebTab>("POST", `/projects/${project}/browser/tabs`, b);
  web = <T>(project: string, tab: string, b: WebDo) =>
    this.call<T>("POST", `/projects/${project}/browser/tabs/${tab}`, b);
  /** Opens the profile of a page in a window on the computer Octopus runs
   *  on, or closes that window. */
  webWindow = (project: string, tab: string, open: boolean) =>
    this.call<unknown>("POST", `/projects/${project}/browser/tabs/${tab}/${open ? "window" : "back"}`, {});
  /** What was noted on a page and not sent yet. */
  webNotes = (project: string, tab: string) =>
    this.call<{ notes: WebNote[] }>("GET", `/projects/${project}/browser/tabs/${tab}/notes`);
  keepWebNotes = (project: string, tab: string, notes: WebNote[]) =>
    this.call<unknown>("POST", `/projects/${project}/browser/tabs/${tab}/notes`, { notes });
  /** Hands notes on a page to the agent of a tile. */
  sendWeb = (project: string, tab: string, b: { to: string; text: string; picture: boolean; drawn?: string }) =>
    this.call<{ to: string }>("POST", `/projects/${project}/browser/tabs/${tab}/send`, b);
  /** Opens the page that was closed last. */
  webAgain = (project: string) => this.call<WebTab>("POST", `/projects/${project}/browser/again`, {});
  keepWebFile = (project: string, file: string, place: string | null) =>
    this.call<{ path: string }>("POST", `/projects/${project}/browser/downloads/${file}/keep`, { place });
  dropWebFile = (file: string) => this.call<unknown>("POST", `/browser/downloads/${file}/drop`, {});
  addWebProfile = (name: string) => this.call<{ name: string }>("POST", "/browser/profiles", { name });
  removeWebProfile = (name: string) =>
    this.call<unknown>("POST", `/browser/profiles/${encodeURIComponent(name)}/remove`, {});
  webSites = (profile: string) =>
    this.call<Record<string, number>>("GET", `/browser/profiles/${encodeURIComponent(profile)}/sites`);
  forgetWebSite = (profile: string, site: string) =>
    this.call<{ cookies: number }>("POST", `/browser/profiles/${encodeURIComponent(profile)}/forget`, { site });
  importWebCookies = (profile: string, text: string) =>
    this.call<{ cookies: number; sites: number }>("POST", `/browser/profiles/${encodeURIComponent(profile)}/cookies`, {
      text,
    });
  computer = () => this.call<ComputerState>("GET", "/computer");
  answerComputer = (id: string, answer: Answer) => this.call<unknown>("POST", "/computer/answer", { id, answer });
  forgetComputer = ({ project, what, id, front }: Grant) =>
    this.call<unknown>("POST", "/computer/forget", { project, what, id, front });
  /** Fails with what is missing. */
  checkComputer = () => this.call<unknown>("POST", "/computer/check", {});
  /** All phones there are. It asks Android's and Apple's tools, so only when
   *  somebody wants to choose one. */
  phones = () => this.call<Phone[]>("GET", "/phones");
  phonesOf = (project: string) => this.call<Phone[]>("GET", `/projects/${project}/phones`);
  /** Shows it in the project, and switches it on. */
  showPhone = (project: string, phone: string) => this.call<Phone>("POST", `/projects/${project}/phones`, { phone });
  hidePhone = (project: string, phone: string) => this.call<unknown>("POST", `/projects/${project}/phones/hide`, { phone });
  phoneAct = (phone: string, b: "stop" | { do: PhoneDo } | { start: { window: boolean } }) =>
    this.call<unknown>("POST", `/phones/${encodeURIComponent(phone)}/act`, b);
  phonePicture = (phone: string) => this.bytes(`/phones/${encodeURIComponent(phone)}/picture`);
  /** The live picture of a page, which takes what is done to it. */
  webSocket(project: string, tab: string): WebSocket {
    const url = `${this.conn.base.replace(/^http/, "ws")}/projects/${project}/browser/tabs/${tab}/watch`;
    return new WebSocket(url, ["octopus.v1", `octopus-token.${this.conn.token}`]);
  }
  /** Takes the terminal over, from its output after position `after`. */
  terminalSocket(project: string, id: string, after: number): WebSocket {
    const url = `${this.conn.base.replace(/^http/, "ws")}/projects/${project}/terminals/${id}/attach?after=${after}`;
    const ws = new WebSocket(url, ["octopus.v1", `octopus-token.${this.conn.token}`]);
    ws.binaryType = "arraybuffer";
    return ws;
  }

  stream(
    project: string | null,
    on: {
      event?: (cursor: number, e: OctopusEvent) => void;
      status?: (s: Island) => void;
      open?: (up: boolean) => void;
      inbox?: (c: InboxCounts) => void;
      notify?: (e: InboxEntry, sound: boolean) => void;
      /** Pages of the built-in browser changed. */
      browser?: () => void;
      /** An agent asks for an app, was answered, or a phone is shown. */
      computer?: () => void;
      /** `ssh` asks something, or it is settled. */
      ssh?: () => void;
    },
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
      ws = new WebSocket(url, ["octopus.v1", `octopus-token.${this.conn.token}`]);
      ws.onopen = () => {
        retry = 500;
        on.open?.(true);
      };
      ws.onmessage = (m) => {
        const v = JSON.parse(String(m.data)) as
          | { type: "event"; cursor: number; event: OctopusEvent }
          | { type: "status"; status: Island }
          | { type: "inbox"; inbox: InboxCounts }
          | { type: "browser" }
          | { type: "computer" }
          | { type: "ssh" }
          | { type: "notify"; entry: InboxEntry; sound: boolean };
        if (v.type === "event") {
          cursor = nextCursor(cursor, v.cursor);
          on.event?.(v.cursor, v.event);
        } else if (v.type === "status") {
          on.status?.(v.status);
        } else if (v.type === "inbox") {
          on.inbox?.(v.inbox);
        } else if (v.type === "notify") {
          on.notify?.(v.entry, v.sound);
        } else if (v.type === "browser") {
          on.browser?.();
        } else if (v.type === "computer") {
          on.computer?.();
        } else if (v.type === "ssh") {
          on.ssh?.();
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

export type Preferences = { path: string; exists: boolean; values: Record<string, unknown>; problem?: string };

/** Cursors only move forward: a late or repeated message never rewinds. */
export function nextCursor(current: number, seen: number): number {
  return Math.max(current, seen);
}
