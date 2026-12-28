// Chats with agents in the app (row O-A14, ADR-071): what the server tells,
// and how it is read.
import type { Client, Launcher } from "./api";
import type { Tone } from "./format";
import type { DiffLine } from "./review";

export type Permissions = "ask" | "edits" | "full";
export type Change = { path: string; old: string | null; new: string };
export type Entry = { n: number; rev: number } & (
  | { kind: "user"; text: string; files: string[]; images: number }
  | { kind: "agent" | "thought"; text: string }
  | Tool
  | { kind: "notice"; text: string; bad: boolean }
  | { kind: "view"; id: string; server: string; title: string }
  | { kind: "asked"; title: string; answer: string }
);
export type Tool = {
  kind: "tool";
  id: string;
  title: string;
  does: string;
  status: string;
  paths: string[];
  command: string | null;
  diffs: Change[];
  output: string;
};
export type Choice = { value: string; name: string; about: string | null; group: string | null };
export type Setting = {
  id: string;
  name: string;
  about: string | null;
  category: string | null;
  now: string | boolean | null;
  /** None of them for one that is on or off. */
  values: Choice[];
};
export type AskField = {
  name: string;
  title: string;
  about: string | null;
  kind: "text" | "number" | "integer" | "boolean" | "one" | "many";
  choices: Choice[];
  required: boolean;
  now: unknown;
};
export type Ask = {
  id: number;
  at: number;
  title: string;
  text: string;
  does: string | null;
  paths: string[];
  command: string | null;
  diffs: Change[];
  answers: { id: string; name: string; kind: string }[];
  fields: AskField[];
  /** A page the user is to open. */
  url: string | null;
};
export type Waiting = { id: number; text: string; files: string[]; images: number };
export type ChatHead = {
  id: string;
  agent: string;
  name: string;
  owner: string;
  place: string | null;
  folder: string;
  permissions: Permissions;
  title: string | null;
  status: "starting" | "idle" | "working" | "waiting" | "asleep" | "needs_sign_in" | "failed";
  stopping: boolean;
  problem: string | null;
  logins: { id: string; name: string; about: string | null; terminal: boolean }[];
  settings: Setting[];
  commands: { name: string; about: string; hint: string | null }[];
  plan: { text: string; status: string }[];
  paused: boolean;
  used: number | null;
  size: number | null;
  cost: number | null;
  can: { images: boolean; resume: boolean; fork: boolean };
  asks: Ask[];
  session: string | null;
  at: number;
  done_at: number | null;
  /** The plan of its account has nothing left. */
  limited: { at: number; until: number | null; goes_on: boolean } | null;
};
export type ChatNow = ChatHead & { rev: number; first: number; whole?: boolean; queue: Waiting[]; entries: Entry[] };

export type Picture = { mime: string; data: string };
export type ChatAct =
  | { act: "say"; text: string; files?: string[]; images?: Picture[]; now?: boolean }
  | { act: "edit"; message: number; text: string }
  | { act: "remove" | "send_now"; message: number }
  | { act: "move"; message: number; to: number }
  | { act: "stop" | "go_on" | "sleep" | "close" | "send_all" }
  | { act: "set"; setting: string; value: string | boolean }
  | { act: "permissions"; mode: Permissions }
  | { act: "sign_in"; method: string }
  | { act: "reply"; ask: number; reply: "decline" | { pick: string } | { fill: Record<string, unknown> } }
  | { act: "rename"; title: string }
  | { act: "account"; account: string | null; always: boolean }
  | { act: "at_new_limit"; on: boolean }
  | { act: "rewind"; entry: number };

/** The agents a chat can be opened with right now, `first` before the
 *  others. */
export function chatters(all: Launcher[], first?: string): Launcher[] {
  const can = all.filter((a) => a.chat?.ready);
  return [...can.filter((a) => a.id === first), ...can.filter((a) => a.id !== first)];
}

/** Why a chat cannot go on in the agent's own terminal now; `said` when
 *  something was said in it. */
export function staysChat(h: Pick<ChatHead, "status" | "session" | "name">, said: boolean): string | undefined {
  if (isBusy(h)) return "It is at work. Stop it first.";
  if (said && !h.session) return `${h.name} keeps no conversation that its terminal could go on with.`;
}

export const isBusy = (h: Pick<ChatHead, "status">) =>
  h.status === "starting" || h.status === "working" || h.status === "waiting";

export function chatLook(h: ChatHead): { tone: Tone; verb: string } {
  if (h.asks.length) return { tone: "warning", verb: "Needs you" };
  if (h.limited && !isBusy(h))
    return h.limited.goes_on ? { tone: "idle", verb: "Waits for its limit" } : { tone: "warning", verb: "At its limit" };
  switch (h.status) {
    case "starting":
      return { tone: "thinking", verb: "Starting" };
    case "working":
      return { tone: "creating", verb: h.stopping ? "Stopping" : "Working" };
    case "waiting":
      return { tone: "idle", verb: "Waits its turn" };
    case "needs_sign_in":
      return { tone: "warning", verb: "Needs you" };
    case "failed":
      return { tone: "danger", verb: "Did not start" };
    default:
      if (h.paused) return { tone: "warning", verb: "Stopped" };
      if (h.status === "asleep") return { tone: "idle", verb: "Asleep" };
      return h.done_at === null ? { tone: "success", verb: "Ready" } : { tone: "success", verb: "Your turn" };
  }
}

/** What there is with what is new: `now` holds only the changed entries. */
export function merged(old: ChatNow | null, now: ChatNow): ChatNow {
  // Numbers that go back are those of a chat that was read again; it comes
  // whole after the user went back in it.
  if (!old || old.id !== now.id || now.rev < old.rev || now.whole) return now;
  const all = new Map(old.entries.map((e) => [e.n, e]));
  for (const e of now.entries) all.set(e.n, e);
  const entries = [...all.values()].filter((e) => e.n >= now.first).sort((a, b) => a.n - b.n);
  return { ...now, entries };
}

/** Follows a chat, and takes the connection up again where it broke off. */
export function followChat(
  client: Pick<Client, "chatSocket">,
  project: string,
  chat: string,
  show: (c: ChatNow) => void,
  up: (on: boolean) => void,
): () => void {
  let now: ChatNow | null = null;
  let ws: WebSocket | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let retry = 500;
  let gone = false;
  const open = () => {
    ws = client.chatSocket(project, chat, now?.rev ?? 0);
    ws.onmessage = (m) => {
      if (gone) return;
      retry = 500;
      now = merged(now, JSON.parse(String(m.data)) as ChatNow);
      up(true);
      show(now);
    };
    ws.onclose = () => {
      if (gone) return;
      up(false);
      timer = setTimeout(open, (retry = Math.min(retry * 2, 8000)));
    };
  };
  open();
  return () => {
    gone = true;
    clearTimeout(timer);
    ws?.close();
  };
}

export type Row = { key: string; entry: Entry } | { key: string; tools: (Entry & Tool)[] };

const over = (t: Tool) => t.status === "completed";

/** What is shown: three or more things it did in a row are one line, once it
 *  went on after them. */
export function rowsOf(entries: Entry[]): Row[] {
  const out: Row[] = [];
  for (let i = 0; i < entries.length; ) {
    const e = entries[i]!;
    let j = i;
    const tools: (Entry & Tool)[] = [];
    for (let t = entries[j]; t?.kind === "tool" && over(t); t = entries[++j]) tools.push(t);
    if (tools.length >= 3 && j < entries.length) {
      out.push({ key: `t${e.n}`, tools });
      i = j;
    } else {
      out.push({ key: `e${e.n}`, entry: e });
      i++;
    }
  }
  return out;
}

const DID: Record<string, (n: number) => string> = {
  read: (n) => (n === 1 ? "read a file" : `read ${n} files`),
  search: (n) => (n === 1 ? "searched once" : `searched ${n} times`),
  edit: (n) => (n === 1 ? "made an edit" : `made ${n} edits`),
  execute: (n) => (n === 1 ? "ran a command" : `ran ${n} commands`),
  fetch: (n) => (n === 1 ? "opened a page" : `opened ${n} pages`),
  delete: (n) => (n === 1 ? "deleted a file" : `deleted ${n} files`),
  move: (n) => (n === 1 ? "moved a file" : `moved ${n} files`),
};
export function summed(tools: Tool[]): string {
  const n = new Map<string, number>();
  for (const t of tools) {
    const does = DID[t.does] ? t.does : "";
    n.set(does, (n.get(does) ?? 0) + 1);
  }
  const all = [...n].map(([does, x]) => DID[does]?.(x) ?? (x === 1 ? "did one other thing" : `did ${x} other things`));
  const text = all.length > 1 ? `${all.slice(0, -1).join(", ")} and ${all.at(-1)}` : (all[0] ?? "");
  return text.charAt(0).toUpperCase() + text.slice(1);
}

const AROUND = 3;
const COMPARED = 600;

/** The lines a change replaced and those around them. */
export function changed(c: Change): DiffLine[] {
  const split = (s: string) => (s === "" ? [] : s.replace(/\r\n/g, "\n").replace(/\n$/, "").split("\n"));
  const a = split(c.old ?? "");
  const b = split(c.new);
  let top = 0;
  while (top < a.length && top < b.length && a[top] === b[top]) top++;
  let end = 0;
  while (end < a.length - top && end < b.length - top && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const [x, y] = [a.slice(top, a.length - end), b.slice(top, b.length - end)];
  const lines: DiffLine[] = [];
  const same = (i: number, j: number) => lines.push({ kind: "same", old: i + 1, new: j + 1, text: a[i] ?? "" });
  for (let i = Math.max(0, top - AROUND); i < top; i++) same(i, i);
  let [i, j] = [0, 0];
  if (x.length <= COMPARED && y.length <= COMPARED) {
    // How many lines are the same from here on, at most.
    const w = y.length + 1;
    const most = new Uint16Array((x.length + 1) * w);
    for (let p = x.length - 1; p >= 0; p--)
      for (let q = y.length - 1; q >= 0; q--)
        most[p * w + q] =
          x[p] === y[q] ? most[(p + 1) * w + q + 1]! + 1 : Math.max(most[(p + 1) * w + q]!, most[p * w + q + 1]!);
    while (i < x.length && j < y.length) {
      if (x[i] === y[j]) same(top + i++, top + j++);
      else if (most[(i + 1) * w + j]! >= most[i * w + j + 1]!) lines.push({ kind: "del", old: top + i + 1, text: x[i++]! });
      else lines.push({ kind: "add", new: top + j + 1, text: y[j++]! });
    }
  }
  while (i < x.length) lines.push({ kind: "del", old: top + i + 1, text: x[i++]! });
  while (j < y.length) lines.push({ kind: "add", new: top + j + 1, text: y[j++]! });
  for (let k = 0; k < Math.min(AROUND, end); k++) same(a.length - end + k, b.length - end + k);
  return lines;
}

/** The mode of the agent in which it plans and changes nothing. */
export function planMode(settings: Setting[]): { setting: Setting; value: string } | null {
  for (const setting of settings) {
    if (setting.category !== "mode") continue;
    const v = setting.values.find((x) => /^plan\b/i.test(x.name) || /(^|[#/_-])plan$/i.test(x.value));
    if (v) return { setting, value: v.value };
  }
  return null;
}

/** The mode to go back to from planning; nothing while it does not plan. */
export function workMode(settings: Setting[]): { setting: Setting; value: string } | null {
  const plan = planMode(settings);
  if (!plan || plan.setting.now !== plan.value) return null;
  const others = plan.setting.values.filter((v) => v.value !== plan.value);
  const usual = others.find((v) => /(^|[#/_-])(default|build|agent|code|auto)$/i.test(v.value)) ?? others[0];
  return usual ? { setting: plan.setting, value: usual.value } : null;
}

/** The models an agent can go on with whose name has `word` in it. */
export function modelsLike(settings: Setting[], word: string): { setting: string; value: string; name: string }[] {
  const q = word.toLowerCase();
  const its = settings.find((s) => s.category === "model");
  if (!its || !q) return [];
  return its.values
    .filter((v) => v.value !== its.now && (v.name.toLowerCase().includes(q) || v.value.toLowerCase().includes(q)))
    .slice(0, 5)
    .map((v) => ({ setting: its.id, value: v.value, name: v.name }));
}

/** The keys that send what is typed; the others begin a new line. */
export type SendKeys = "enter" | "ctrl" | "shift";
export const SEND_KEY = "octopus.chat.send";
export const readSendKeys = (text: string | null): SendKeys => (text === "ctrl" || text === "shift" ? text : "enter");
export const sendKeys = () => readSendKeys(localStorage.getItem(SEND_KEY));
const heard = new Set<() => void>();
export function chooseSendKeys(k: SendKeys) {
  localStorage.setItem(SEND_KEY, k);
  for (const f of heard) f();
}
/** Tells when they are chosen, here or in another window. */
export function onSendKeys(f: () => void) {
  heard.add(f);
  window.addEventListener("storage", f);
  return () => {
    heard.delete(f);
    window.removeEventListener("storage", f);
  };
}
/** As they are shown: what sends, and what sends at once, before all that
 *  waits. */
export const SENDS: Record<SendKeys, [send: string, now: string]> = {
  enter: ["Enter", "Ctrl+Enter"],
  ctrl: ["Ctrl+Enter", "Ctrl+Alt+Enter"],
  shift: ["Shift+Enter", "Ctrl+Enter"],
};

type Pressed = Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey">;
/** What Enter does with these keys held; null for a new line. */
export function sends(e: Pressed, how: SendKeys): "send" | "now" | null {
  if (e.key !== "Enter") return null;
  const mod = e.ctrlKey || e.metaKey;
  if (how === "ctrl") return mod ? (e.altKey ? "now" : "send") : null;
  if (mod) return "now";
  return !e.altKey && e.shiftKey === (how === "shift") ? "send" : null;
}

/** The agents whose own terminal can begin with a copy of a conversation. */
export const copies = (h: Pick<ChatHead, "agent" | "session">) => !!h.session && ["claude", "codex"].includes(h.agent);

export type Own = { name: string; about: string; hint: string | null };
/** The commands Octopus adds to those of the agent. */
export function ownCommands(h: ChatHead): Own[] {
  const own: Own[] = [];
  if (h.can.fork && h.session) own.push({ name: "fork", about: "Go on in a second chat from here", hint: "what to do there" });
  if (planMode(h.settings)) own.push({ name: "plan", about: "Have it plan first, and change nothing", hint: "what to plan" });
  if (workMode(h.settings)) own.push({ name: "default", about: "Let it work again instead of planning", hint: "what to do" });
  own.push({ name: "usage", about: "What is left of its limits", hint: null });
  own.push({ name: "stash", about: "Messages you put aside", hint: null });
  // One of the agent's own is what the user knows by that name.
  return own.filter((o) => !h.commands.some((c) => c.name === o.name));
}

/** What is being typed before the caret: a command, which is all there is
 *  so far, the name of a file or a chat, or an issue. */
export function typing(text: string, caret: number): { what: "command" | "file" | "issue"; word: string; from: number } | null {
  const before = text.slice(0, caret);
  const command = /^\/(\S*)$/.exec(before);
  if (command) return { what: "command", word: command[1]!, from: 0 };
  const named = /(?:^|\s)([@#])([^\s@#]*)$/.exec(before);
  return named ? { what: named[1] === "@" ? "file" : "issue", word: named[2]!, from: caret - named[2]!.length - 1 } : null;
}

/** Those of the picked files that the message still names. */
export const stillNamed = (text: string, picked: string[]) =>
  [...new Set(picked)].filter((f) => {
    for (let i = text.indexOf(`@${f}`); i >= 0; i = text.indexOf(`@${f}`, i + 1)) {
      const next = text[i + f.length + 1];
      if (next === undefined || !/[\w/\\-]/.test(next)) return true;
    }
    return false;
  });

/** What a form starts with. */
export function startOf(fields: AskField[]): Record<string, unknown> {
  const v: Record<string, unknown> = {};
  for (const f of fields) {
    if (f.now !== null && f.now !== undefined) v[f.name] = f.now;
    else if (f.kind === "boolean") v[f.name] = false;
    else if (f.kind === "many") v[f.name] = [];
  }
  return v;
}

/** What is filled in, as the agent asked for it; or what is wrong. */
export function filled(fields: AskField[], v: Record<string, unknown>): { fill: Record<string, unknown> } | { why: string } {
  const fill: Record<string, unknown> = {};
  for (const f of fields) {
    let x = v[f.name];
    if (x === undefined || x === null || x === "") {
      if (f.required) return { why: `${f.title} is missing.` };
      continue;
    }
    if (f.kind === "number" || f.kind === "integer") {
      x = Number(x);
      if (!Number.isFinite(x) || (f.kind === "integer" && !Number.isInteger(x)))
        return { why: f.kind === "integer" ? `${f.title} is a whole number.` : `${f.title} is a number.` };
    }
    fill[f.name] = x;
  }
  return { fill };
}

/** Only pages of the web are opened for an agent. */
export function webPage(url: string): { url: string; host: string } | null {
  try {
    const u = new URL(url);
    return u.protocol === "https:" || u.protocol === "http:" ? { url: u.href, host: u.host } : null;
  } catch {
    return null;
  }
}

export const PICTURES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
export const PICTURE_SIZE = 6 * 1024 * 1024;

export async function pictureOf(file: Blob): Promise<Picture> {
  if (!PICTURES.includes(file.type) || file.size > PICTURE_SIZE)
    throw new Error("A picture is a PNG, JPEG, GIF or WebP of up to 6 MB.");
  const bytes = new Uint8Array(await file.arrayBuffer());
  let text = "";
  for (let i = 0; i < bytes.length; i += 0x8000) text += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return { mime: file.type, data: btoa(text) };
}

const short = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1000 ? `${Math.round(n / 1000)}k` : String(n));
/** How full its context is; nothing when the agent does not say. */
export function fullness(h: Pick<ChatHead, "used" | "size" | "cost">): { part: number; text: string } | null {
  if (h.used === null || !h.size) return null;
  const part = Math.min(1, h.used / h.size);
  const cost = h.cost ? `. $${h.cost.toFixed(2)} so far` : "";
  return { part, text: `${Math.round(part * 100)}% of its context is used: ${short(h.used)} of ${short(h.size)}${cost}` };
}

/** A path as it is named from a folder; whole when it is not in it, for
 *  that is what a user should notice. */
export function within(path: string, folder: string) {
  const plain = (s: string) => s.replace(/\\/g, "/").replace(/\/+$/, "");
  const [p, f] = [plain(path), plain(folder)];
  // Windows does not tell capitals apart, and drives come in both.
  const same = (s: string) => (/^[a-z]:/i.test(f) ? s.toLowerCase() : s);
  if (!f || !same(p).startsWith(`${same(f)}/`)) return path;
  const rest = p.slice(f.length + 1);
  return rest.split("/").includes("..") ? path : rest;
}

const WIDTHS = { narrow: "640px", usual: "820px", full: "100%" };
/** What the user chose for chats, as the stylesheet reads it. */
export function readingLook(size: string, width: keyof typeof WIDTHS, letters: "app" | "terminal", contrast: "usual" | "high") {
  return {
    "--chat-size": `${size}px`,
    "--chat-width": WIDTHS[width],
    ...(letters === "terminal" && { "--chat-letters": "var(--font-mono)" }),
    ...(contrast === "high" && { "--color-text-2": "#e4e4e7", "--color-text-3": "#b4b4bd" }),
  } as Record<string, string>;
}
