/** A file open in the editor (row O-D02): what is on disk, what the user made
 *  of it, and when the two disagree. It knows neither the page nor Monaco, so
 *  text that is not saved outlives the view that showed it. */

export type Opened = { text: string; bom: boolean; mixed: boolean };

/** The largest file the editor opens. */
export const MAX_EDITED = 1024 * 1024;

/** A file's text, or why it is not one. A byte order mark is kept in mind,
 *  not in the text. */
export function readText(bytes: Uint8Array): Opened | { why: string } {
  if (bytes.length > MAX_EDITED) return { why: "This file is too large to show here. Download it to open it." };
  try {
    const all = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
    if (!all.includes("\0")) {
      const bom = all.startsWith("\ufeff");
      const text = bom ? all.slice(1) : all;
      const crlf = text.match(/\r\n/g)?.length ?? 0;
      const any = text.match(/\r\n|\r|\n/g)?.length ?? 0;
      return { text, bom, mixed: crlf > 0 && crlf < any };
    }
  } catch {
    // Not UTF-8.
  }
  return { why: "This is not a text file." };
}

export const toBytes = (text: string, bom: boolean) => new TextEncoder().encode(bom ? `\ufeff${text}` : text);

export async function sha256(bytes: Uint8Array<ArrayBuffer>): Promise<string> {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return [...d].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** The one piece that differs between two texts, so that the cursor and the
 *  view stay where they are when only another place changed. */
export function difference(old: string, now: string): { from: number; to: number; text: string } | null {
  if (old === now) return null;
  const most = Math.min(old.length, now.length);
  let a = 0;
  while (a < most && old[a] === now[a]) a++;
  let z = 0;
  while (z < most - a && old[old.length - 1 - z] === now[now.length - 1 - z]) z++;
  // Not through the middle of a character that takes two places.
  const high = (s: string, i: number) => /[\ud800-\udbff]/.test(s[i] ?? "");
  if (a > 0 && high(old, a - 1)) a--;
  if (z > 0 && /[\udc00-\udfff]/.test(old[old.length - z] ?? "")) z--;
  return { from: a, to: old.length - z, text: now.slice(a, now.length - z) };
}

/** The text being edited. `version` goes back to what it was when the user
 *  undoes a change. */
export type Buffer = { text: () => string; version: () => number; replace: (text: string) => void };
/** Where the file is. `save` writes only over the content with that hash;
 *  over nothing, only where no file is. Its error has the `status` 409 when
 *  something else is there. */
export type Disk = {
  read: () => Promise<Uint8Array<ArrayBuffer>>;
  version: () => Promise<string>;
  save: (bytes: Uint8Array<ArrayBuffer>, over: string | null) => Promise<void>;
};
export type View = {
  /** The text differs from the file as it was opened or saved. */
  dirty: boolean;
  saving: boolean;
  /** What is on disk now, while it is neither what was opened nor what is
   *  here: its text, or null where the file is gone or no longer text. */
  conflict: { disk: string | null; gone: boolean } | null;
  /** The file mixes line endings; saving makes them all the same. */
  mixed: boolean;
  error: string | null;
};

const status = (e: unknown) => (e as { status?: number }).status;

export class Doc {
  private base: string | null;
  private saved: number;
  private text: string;
  private bom: boolean;
  private there: { sum: string | null; opened: Opened | null } | null = null;
  private view: View;
  private listeners = new Set<() => void>();
  private timer: ReturnType<typeof setTimeout> | undefined;
  private busy: Promise<void> | null = null;
  /** Saves by itself after this many milliseconds without typing. */
  auto: number | null = null;

  constructor(
    private buffer: Buffer,
    private disk: Disk,
    first: Opened,
    sum: string,
  ) {
    this.base = sum;
    this.bom = first.bom;
    this.saved = buffer.version();
    this.text = buffer.text();
    this.view = { dirty: false, saving: false, conflict: null, mixed: first.mixed, error: null };
  }

  get = () => this.view;
  on = (f: () => void) => {
    this.listeners.add(f);
    return () => void this.listeners.delete(f);
  };
  private set(v: Partial<View>) {
    const next = { ...this.view, ...v };
    if ((Object.keys(next) as (keyof View)[]).every((k) => next[k] === this.view[k])) return;
    this.view = next;
    for (const f of [...this.listeners]) f();
  }

  private differs() {
    return this.buffer.version() !== this.saved && this.buffer.text() !== this.text;
  }
  /** The user, or a tool of the editor, changed the text. */
  changed = () => {
    this.set({ dirty: this.differs() });
    this.plan();
  };
  private plan() {
    clearTimeout(this.timer);
    if (this.auto === null || !this.view.dirty || this.view.conflict) return;
    this.timer = setTimeout(() => void this.save(), this.auto);
  }
  setAuto(ms: number | null) {
    this.auto = ms;
    this.plan();
  }

  /** One thing with the disk at a time. */
  private async alone(f: () => Promise<void>): Promise<void> {
    while (this.busy) await this.busy;
    const job = f();
    this.busy = job.catch(() => {}).finally(() => (this.busy = null));
    await job;
  }

  save = () =>
    this.alone(async () => {
      clearTimeout(this.timer);
      if (this.view.conflict) return;
      const version = this.buffer.version();
      const text = this.buffer.text();
      const bytes = toBytes(text, this.bom);
      this.set({ saving: true, error: null });
      try {
        const sum = await sha256(bytes);
        await this.disk.save(bytes, this.base);
        this.base = sum;
        this.saved = version;
        this.text = text;
        this.set({ mixed: false });
      } catch (e) {
        if (status(e) === 409) await this.compare();
        else this.set({ error: (e as Error).message });
      } finally {
        // What was typed while it was saved is not in the file yet.
        this.set({ saving: false, dirty: this.differs() });
        if (!this.view.error) this.plan();
      }
    });

  /** Looks whether something else wrote the file. */
  look = () =>
    this.alone(async () => {
      let now: string | null;
      try {
        now = await this.disk.version();
      } catch (e) {
        if (status(e) !== 404) return;
        now = null;
      }
      const known = this.there && this.view.conflict ? this.there.sum : this.base;
      if (now !== known) await this.compare().catch(() => {});
    });

  /** Reads the file: takes it where nothing was changed here, and else asks
   *  the user. */
  private async compare() {
    let bytes: Uint8Array<ArrayBuffer> | null = null;
    try {
      bytes = await this.disk.read();
    } catch (e) {
      if (status(e) !== 404) throw e;
    }
    const sum = bytes && (await sha256(bytes));
    const read = bytes && readText(bytes);
    const opened = read && "text" in read ? read : null;
    this.there = { sum, opened };
    const dirty = this.differs();
    const mine = await sha256(toBytes(this.buffer.text(), this.bom));
    if (sum !== null && (sum === this.base || sum === mine)) {
      this.base = sum;
      if (sum === mine) this.settled();
      this.set({ conflict: null, dirty: this.differs() });
    } else if (!dirty && opened) {
      this.accept(opened, sum);
    } else {
      this.set({ conflict: { disk: opened?.text ?? null, gone: bytes === null } });
    }
  }
  private settled() {
    this.saved = this.buffer.version();
    this.text = this.buffer.text();
  }
  private accept(o: Opened, sum: string | null) {
    this.bom = o.bom;
    this.base = sum;
    this.buffer.replace(o.text);
    this.settled();
    this.set({ conflict: null, dirty: false, mixed: o.mixed, error: null });
  }

  /** The file as it is on disk takes the place of what is here. It can be
   *  undone in the editor. */
  take = () =>
    this.alone(async () => {
      try {
        const bytes = await this.disk.read();
        const read = readText(bytes);
        if (!("text" in read)) throw new Error(read.why);
        this.accept(read, await sha256(bytes));
      } catch (e) {
        this.set({ error: (e as Error).message });
      }
    });

  /** What is here is written over what is on disk now, and over nothing that
   *  comes after that. */
  keep = async () => {
    if (!this.view.conflict || !this.there) return;
    this.base = this.there.sum;
    this.set({ conflict: null, dirty: true });
    await this.save();
  };

  /** The timer goes; what is not saved is lost. */
  end() {
    clearTimeout(this.timer);
    this.listeners.clear();
  }
}

/** What the user chose for the editor, kept on this computer. */
export type Habits = {
  auto: boolean;
  format: boolean;
  wrap: boolean;
  /** Markdown opens as a page, not as text. */
  page: boolean;
  /** The keys of Vim. */
  vim: boolean;
  /** JSON is held to its schema, from SchemaStore. */
  schemas: boolean;
};
export const HABITS_KEY = "director.editor";
export function readHabits(kept: string | null): Habits {
  let h: Partial<Record<keyof Habits, unknown>> = {};
  try {
    h = (JSON.parse(kept ?? "{}") as typeof h | null) ?? {};
  } catch {
    // As if nothing was chosen.
  }
  return {
    auto: h.auto === true,
    format: h.format === true,
    wrap: h.wrap === true,
    page: h.page !== false,
    vim: h.vim === true,
    schemas: h.schemas !== false,
  };
}

export type Blamed = {
  line: number;
  lines: number;
  commit: string | null;
  by: string;
  at: string | null;
  summary: string;
};

/** How long ago, in at most four letters. */
export function age(at: string, now = Date.now()): string {
  const d = Math.max(0, (now - Date.parse(at)) / 86_400_000);
  if (d < 1) return "now";
  if (d < 14) return `${Math.floor(d)}d`;
  if (d < 60) return `${Math.floor(d / 7)}w`;
  return d < 700 ? `${Math.floor(d / 30.4)}mo` : `${Math.floor(d / 365)}y`;
}

const WHO = 12;
/** The width of what [`beside`] writes, in characters. */
export const BESIDE = WHO + 6;
/** Who wrote a line, for the space beside it: at the first line of each
 *  piece. Monaco puts this into the page as HTML, and the name comes from
 *  whoever made the commit. */
export function beside(b: Blamed | undefined, first: boolean, now = Date.now()): string {
  const who = !b || !first ? "" : b.commit === null ? "Uncommitted" : b.by;
  const when = b?.at && first ? age(b.at, now) : "";
  const cut = [...who].length > WHO ? `${[...who].slice(0, WHO - 1).join("")}…` : who;
  const text = cut + " ".repeat(WHO - [...cut].length) + when.padStart(5) + " ";
  return text.replace(/[&<>"' ]/g, (c) => `&#${c === " " ? 160 : c.charCodeAt(0)};`);
}

/** Every file with an open editor, by where it is. */
const open = new Map<string, { doc: Doc; path: string; off: () => void }>();
const watchers = new Set<() => void>();
let names: readonly string[] = [];
const tellAll = () => {
  names = [...open].filter(([, o]) => o.doc.get().dirty).map(([k]) => k);
  for (const f of [...watchers]) f();
};

export const keyOf = (project: string, host: string, path: string) => [project, host, path].join("\n");
export const kept = (key: string) => open.get(key)?.doc;
export function keep(key: string, doc: Doc) {
  let was = doc.get().dirty;
  const off = doc.on(() => {
    if (doc.get().dirty === was) return;
    was = !was;
    tellAll();
  });
  open.set(key, { doc, path: key.split("\n")[2] ?? "", off });
}
export function forget(key: string) {
  const o = open.get(key);
  if (!o) return;
  o.off();
  o.doc.end();
  open.delete(key);
  tellAll();
}
/** The files with changes that are not saved, by key. */
export const unsaved = () => names;
export const onUnsaved = (f: () => void) => {
  watchers.add(f);
  return () => void watchers.delete(f);
};
/** Those at a path or in the folder of that path. */
export const unsavedAt = (all: readonly string[], project: string, host: string, path: string) =>
  all.filter((k) => k === keyOf(project, host, path) || k.startsWith(`${keyOf(project, host, path)}/`));
