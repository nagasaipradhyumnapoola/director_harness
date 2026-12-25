/** Other apps of the computer and phones, for agents (rows O-G04 and O-G05). */

export type Ask = {
  id: string;
  project: string;
  /** The workspace the agent works in; none for the project's folder. */
  place: string | null;
  what: "app" | "launch" | "phone";
  of: string;
  name: string;
  /** With the user's own pointer and keyboard. */
  front: boolean;
  risk: "terminal" | "secrets" | "system" | "phone" | null;
  at: string;
};
export type Grant = {
  project: string;
  what: Ask["what"];
  id: string;
  name: string;
  front: boolean;
  may: boolean;
  /** Also after Director was closed. */
  always: boolean;
};
export type ComputerState = {
  /** Why no agent can use an app here, if none can. */
  why: string | null;
  grants: Grant[];
  asks: Ask[];
};
export type Answer = "once" | "always" | "no";

export type Phone = {
  id: string;
  name: string;
  system: "android" | "ios";
  on: boolean;
  /** Somebody's own, on a cable. */
  real: boolean;
};
/** Places go from 0 to 1, from the top left. */
export type PhoneDo =
  | { do: "tap"; x: number; y: number }
  | { do: "swipe"; from: [number, number]; to: [number, number]; ms: number }
  | { do: "type"; text: string }
  | { do: "button"; button: string }
  | { do: "rotate"; to: "portrait" | "landscape" }
  | { do: "open"; url: string }
  | { do: "install"; file: string }
  | { do: "launch"; app: string };

const heard = new Set<() => void>();
/** Tells when a question came or was answered, or a phone is shown. */
export function onComputer(f: () => void): () => void {
  heard.add(f);
  return () => void heard.delete(f);
}
export function computerChanged() {
  for (const f of heard) f();
}

export function askTitle(a: Ask): string {
  if (a.what === "launch") return `An agent wants to start ${a.name}`;
  if (a.front) return `An agent wants your pointer and keyboard for ${a.name}`;
  return `An agent wants to use ${a.name}`;
}

/** What it could do with it, as far as that is more than one would think. */
export function askRisk(a: Ask): string | null {
  switch (a.risk) {
    case "terminal":
      return "In a terminal it can run any command as you.";
    case "secrets":
      return "It could read the passwords and keys that are open there.";
    case "system":
      return "It could change how this computer is set up.";
    case "phone":
      return "This is somebody's own phone, with their messages and accounts.";
    default:
      return null;
  }
}

/** What is known about a grant beside its name. */
export function grantText(g: Grant): string {
  const what = g.what === "launch" ? "Start it" : g.front ? "With your pointer and keyboard" : "Read and use it";
  if (!g.may) return `${what}: not allowed until Director closes`;
  return g.always ? `${what}: always allowed` : `${what}: allowed until Director closes`;
}

type Spot = { x: number; y: number; at: number };
/** How far a finger moves, as a part of the screen, before it is a swipe. */
const STILL = 0.015;
/** Held as long as this, a tap is a long press. */
const LONG = 500;

/** What the pointer did on the picture of a phone, from where it went down to
 *  where it came up. */
export function gesture(from: Spot, to: Spot): PhoneDo {
  const ms = to.at - from.at;
  const moved = Math.hypot(to.x - from.x, to.y - from.y) > STILL;
  if (!moved && ms < LONG) return { do: "tap", x: from.x, y: from.y };
  const end: [number, number] = moved ? [to.x, to.y] : [from.x, from.y];
  return { do: "swipe", from: [from.x, from.y], to: end, ms: Math.round(Math.min(3000, Math.max(80, ms))) };
}

/** Where on a picture somebody pointed. */
export function spotOn(r: { left: number; top: number; width: number; height: number }, e: { clientX: number; clientY: number }) {
  const part = (v: number, all: number) => (all > 0 ? Math.min(1, Math.max(0, v / all)) : 0);
  return { x: part(e.clientX - r.left, r.width), y: part(e.clientY - r.top, r.height) };
}

const KEYS: Record<string, string> = {
  Enter: "enter",
  Backspace: "delete",
  Tab: "tab",
  Escape: "back",
};

/** What a pressed key is on a phone; nothing for one it does not have. */
export function phoneKey(e: Pick<KeyboardEvent, "key" | "ctrlKey" | "metaKey" | "altKey">): PhoneDo | null {
  if (e.ctrlKey || e.metaKey || e.altKey) return null;
  if ([...e.key].length === 1) return { do: "type", text: e.key };
  const button = KEYS[e.key];
  return button ? { do: "button", button } : null;
}

/** Does one thing after the other, in their order. Each takes a program of
 *  its own on the way to the phone, so letters that come meanwhile go
 *  together. */
export class PhoneHand {
  private waiting: PhoneDo[] = [];
  private busy = false;

  constructor(
    private readonly act: (what: PhoneDo) => Promise<unknown>,
    private readonly after: (e: Error | null) => void,
  ) {}

  do(what: PhoneDo) {
    const last = this.waiting.at(-1);
    if (what.do === "type" && last?.do === "type")
      this.waiting[this.waiting.length - 1] = { do: "type", text: last.text + what.text };
    else this.waiting.push(what);
    void this.run();
  }

  private async run() {
    if (this.busy) return;
    this.busy = true;
    for (let next = this.waiting.shift(); next; next = this.waiting.shift()) {
      try {
        await this.act(next);
        this.after(null);
      } catch (e) {
        // What was to follow was meant for what did not happen.
        this.waiting = [];
        this.after(e as Error);
      }
    }
    this.busy = false;
  }
}
