import type { Client } from "./api";

/** What the server says about a terminal, besides its output. */
export type Told =
  | { type: "start"; at: number; live: number }
  | { type: "gap"; at: number }
  | { type: "ended"; code: number | null }
  | { type: "taken_over" };

export type LinkState = "connecting" | "open" | "lost" | "ended" | "taken_over";

/** Where a client is in a terminal's output. Programs ask the terminal
 *  questions in their output, and it answers as if typing. On a replay those
 *  questions are old, and an answer would land in whatever runs now. */
class Position {
  /** After the last output received. */
  at = 0;
  private live = 0;
  private drawn = 0;

  /** Returns whether what is on screen no longer fits and must go. */
  start(at: number, live: number): boolean {
    const fresh = at !== this.at;
    this.at = at;
    this.drawn = at;
    this.live = live;
    return fresh;
  }
  got(bytes: number): number {
    return (this.at += bytes);
  }
  drew(at: number) {
    this.drawn = Math.max(this.drawn, at);
  }
  /** Whether what the terminal sends now is the user's, or an answer to a
   *  question just asked. */
  get current(): boolean {
    return this.drawn >= this.live;
  }
}

export type Screen = {
  write: (bytes: Uint8Array, done: () => void) => void;
  clear: () => void;
  state: (s: LinkState, code?: number | null) => void;
};

/** The most that is kept of what is typed before a terminal is there. */
const EARLY = 10_000;

/** Keeps a screen attached to a terminal, reconnecting where it left off. */
export class TerminalLink {
  private ws: WebSocket | null = null;
  private pos = new Position();
  private closed = false;
  private retry = 500;
  private size: { cols: number; rows: number } | null = null;
  /** Whether the server has answered. Before that nothing was drawn, so the
   *  terminal has nothing to answer, and all it sends is the user's. */
  private met = false;
  private early = "";

  constructor(
    private client: Pick<Client, "terminalSocket">,
    private project: string,
    private id: string,
    private screen: Screen,
  ) {}

  open() {
    if (this.closed) return;
    this.screen.state("connecting");
    const ws = this.client.terminalSocket(this.project, this.id, this.pos.at);
    this.ws = ws;
    let last = false;
    ws.onmessage = (m: MessageEvent<ArrayBuffer | string>) => {
      if (this.closed) return;
      if (typeof m.data !== "string") {
        const bytes = new Uint8Array(m.data);
        const at = this.pos.got(bytes.length);
        this.screen.write(bytes, () => {
          this.pos.drew(at);
          this.catchUp();
        });
        return;
      }
      const told = JSON.parse(m.data) as Told;
      if (told.type === "start") {
        this.retry = 500;
        if (this.pos.start(told.at, told.live)) this.screen.clear();
        this.screen.state("open");
        if (this.size) this.resize(this.size.cols, this.size.rows);
        this.met = true;
        this.catchUp();
      } else if (told.type === "gap") {
        this.pos.at = told.at;
        this.screen.clear();
      } else {
        last = true;
        if (told.type === "ended") this.screen.state("ended", told.code);
        else this.screen.state("taken_over");
      }
    };
    ws.onclose = () => {
      if (this.closed || last || this.ws !== ws) return;
      this.screen.state("lost");
      setTimeout(() => this.open(), (this.retry = Math.min(this.retry * 2, 8000)));
    };
  }

  /** Whether what is being drawn is new, and not said again. */
  get live(): boolean {
    return this.pos.current;
  }
  type(text: string) {
    if (!this.met) this.early = (this.early + text).slice(0, EARLY);
    else if (this.live) this.send(new TextEncoder().encode(text));
  }
  /** Sends what was typed early, once old output is drawn. */
  private catchUp() {
    if (!this.early || !this.live) return;
    const text = this.early;
    this.early = "";
    this.type(text);
  }
  resize(cols: number, rows: number) {
    this.size = { cols, rows };
    this.send(JSON.stringify(this.size));
  }
  private send(data: string | Uint8Array<ArrayBuffer>) {
    if (this.ws?.readyState === 1) this.ws.send(data);
  }
  close() {
    this.closed = true;
    this.ws?.close();
  }
}

/** The most a program may put on the clipboard. */
const COPY = 1_000_000;
/** The most of a terminal that goes into a prompt. */
const QUOTE = 20_000;

/** What a program asks to have copied (OSC 52), as text only: without what
 *  steers a terminal, and without the line break at the end that would run a
 *  pasted command unread. Asking for what is on the
 *  clipboard gets no answer: a program on another machine could read
 *  whatever was copied last, passwords too. */
export function copied(data: string): string | null {
  const at = data.indexOf(";");
  const coded = data.slice(at + 1);
  if (at < 0 || !coded || coded === "?" || coded.length > COPY * 1.4) return null;
  try {
    const bytes = Uint8Array.from(atob(coded), (c) => c.charCodeAt(0));
    const text = new TextDecoder().decode(bytes);
    return text.replace(/[\0-\x08\x0b-\x1f\x7f-\x9f]/g, "").replace(/\n+$/, "") || null;
  } catch {
    return null;
  }
}

/** The files in what is dropped or pasted. Text that is there as well is
 *  what was meant: a spreadsheet copies its cells as a picture too. */
export function filesIn(d: DataTransfer | null): File[] {
  if (!d || d.getData("text/plain")) return [];
  // A folder has no content to send.
  return [...d.items].flatMap((i) => {
    if (i.kind !== "file" || i.webkitGetAsEntry?.()?.isDirectory) return [];
    const f = i.getAsFile();
    return f ? [f] : [];
  });
}

/** Part of a terminal as it goes into a prompt. */
export function quoted(text: string): string {
  const lines = text.slice(-QUOTE).split(/\r?\n/);
  const body = lines
    .map((l) => l.trimEnd())
    .join("\n")
    .replace(/^\n+|\n+$/g, "");
  const longest = Math.max(2, ...[...body.matchAll(/`+/g)].map((m) => m[0].length));
  const fence = "`".repeat(longest + 1);
  return `${fence}\n${body}\n${fence}`;
}

/** Bytes of memory as people read them. */
export function memory(bytes: number): string {
  const mb = bytes / (1024 * 1024);
  if (mb < 1024) return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
  const gb = mb / 1024;
  return `${gb < 10 ? gb.toFixed(1) : Math.round(gb)} GB`;
}

/** Processor use, where 100 is every core of the computer busy. */
export function cpu(percent: number): string {
  if (percent > 0 && percent < 1) return "<1%";
  return `${Math.round(percent)}%`;
}

/** A memory limit as typed: nothing for none, MB, or why it is not one. */
export function memoryLimit(text: string): { mb?: number; why?: string } {
  const t = text.trim();
  if (!t) return {};
  const m = /^(\d+)\s*(mb|gb)?$/i.exec(t);
  if (!m) return { why: "Write it in MB, or with GB after it." };
  const mb = Number(m[1]) * (m[2]?.toLowerCase() === "gb" ? 1024 : 1);
  if (mb < 32) return { why: "The least is 32 MB." };
  if (mb > 1024 * 1024) return { why: "The most is 1024 GB." };
  return { mb };
}

