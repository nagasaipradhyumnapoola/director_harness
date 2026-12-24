/** The kitty keyboard protocol, as far as programs in a terminal need it to
 *  tell keys apart that otherwise send the same (row O-C03): Shift+Enter from
 *  Enter, Ctrl+I from Tab, Escape from the start of a sequence. xterm.js has
 *  none of its own yet.
 *  https://sw.kovidgoyal.net/kitty/keyboard-protocol/ */

type Pressed = Pick<KeyboardEvent, "type" | "key" | "code" | "ctrlKey" | "metaKey" | "shiftKey" | "altKey" | "isComposing"> & {
  getModifierState?: (key: string) => boolean;
};

/** The one part that is supported, "disambiguate escape codes". A program
 *  that asks for more is told that it got this. */
const PLAIN = 1;
/** What a program may leave behind without end. */
const DEEPEST = 32;

const NAMED: Record<string, number> = { Enter: 13, Tab: 9, Backspace: 127 };

/** The character of a key without its modifiers. */
function bare(e: Pressed): number | null {
  if (/^Digit\d$/.test(e.code)) return e.code.charCodeAt(5);
  const one = [...e.key];
  if (one.length !== 1 || !one[0]) return null;
  return one[0].toLowerCase().codePointAt(0) ?? null;
}

export class Keyboard {
  /** The normal screen and the one full-screen programs draw on. */
  private stacks: [number[], number[]] = [[0], [0]];

  /** `full` says which of the two screens is shown. */
  constructor(private full: () => boolean) {}

  private get stack(): number[] {
    return this.stacks[this.full() ? 1 : 0];
  }
  get flags(): number {
    return this.stack.at(-1) ?? 0;
  }
  push(flags: number) {
    this.stack.push(flags & PLAIN);
    if (this.stack.length > DEEPEST) this.stack.shift();
  }
  pop(n: number) {
    this.stack.splice(-Math.min(Math.max(n, 1), this.stack.length));
    if (this.stack.length === 0) this.stack.push(0);
  }
  /** 1 takes these flags, 2 adds them, 3 takes them away. */
  set(flags: number, how: number) {
    const now = this.flags;
    this.stack[this.stack.length - 1] = (how === 2 ? now | flags : how === 3 ? now & ~flags : flags) & PLAIN;
  }
  reset() {
    this.stacks = [[0], [0]];
  }

  /** What a key sends if it is not what it always sent. */
  key(e: Pressed): string | null {
    if (!(this.flags & PLAIN) || e.type !== "keydown" || e.isComposing) return null;
    // It writes a character of the layout, and no program is meant.
    if (e.getModifierState?.("AltGraph")) return null;
    const mods = 1 + (e.shiftKey ? 1 : 0) + (e.altKey ? 2 : 0) + (e.ctrlKey ? 4 : 0) + (e.metaKey ? 8 : 0);
    const send = (code: number) => `\x1b[${code}${mods > 1 ? `;${mods}` : ""}u`;
    if (e.key === "Escape") return send(27);
    const named = NAMED[e.key];
    if (named) return mods > 1 ? send(named) : null;
    if (!e.ctrlKey && !e.altKey) return null;
    const code = bare(e);
    return code === null ? null : send(code);
  }
}

const isMac = typeof navigator !== "undefined" && /^Mac/.test(navigator.platform);
const isWindows = typeof navigator !== "undefined" && /^Win/.test(navigator.platform);

/** What edits the line in a program, for keys that do so everywhere else on
 *  this system and that a terminal would pass on as nothing, or as less. */
export function lineKey(e: Pressed, on: { mac: boolean; posix: boolean }): string | null {
  if (e.type !== "keydown" || e.isComposing || e.shiftKey) return null;
  const only = (k: "ctrlKey" | "metaKey" | "altKey") =>
    e[k] && [e.ctrlKey, e.metaKey, e.altKey].filter(Boolean).length === 1;
  if (on.mac && only("metaKey")) {
    const to: Record<string, string> = { ArrowLeft: "\x01", ArrowRight: "\x05", Backspace: "\x15", Delete: "\x0b" };
    return to[e.key] ?? null;
  }
  if (on.mac && only("altKey")) return e.key === "Delete" ? "\x1bd" : null;
  // The shells of Windows know these keys; others get a plain Backspace.
  if (!on.mac && on.posix && only("ctrlKey"))
    return e.key === "Backspace" ? "\x1b\x7f" : e.key === "Delete" ? "\x1bd" : null;
  return null;
}

/** Where a terminal's program runs, as far as its keys go. */
export const keysOf = (t: { host?: string; kind: string }) => ({
  mac: isMac,
  posix: !isWindows || !!t.host || t.kind === "wsl",
});
