import { describe, expect, it, vi } from "vitest";
import { type LinkState, TerminalLink } from "./terminal";

type Fake = {
  after: number;
  readyState: number;
  sent: unknown[];
  send: (d: unknown) => void;
  close: () => void;
  onmessage?: (m: { data: unknown }) => void;
  onclose?: () => void;
};

function setup() {
  const sockets: Fake[] = [];
  const states: LinkState[] = [];
  const drawn: (() => void)[] = [];
  let clears = 0;
  const client = {
    terminalSocket: (_p: string, _t: string, after: number) => {
      const s: Fake = { after, readyState: 1, sent: [], send: (d) => void s.sent.push(d), close: () => {} };
      sockets.push(s);
      return s as unknown as WebSocket;
    },
  };
  const link = new TerminalLink(client, "p", "t", {
    write: (_b, done) => void drawn.push(done),
    clear: () => void clears++,
    state: (s) => void states.push(s),
  });
  link.open();
  const say = (v: unknown) => sockets.at(-1)!.onmessage!({ data: JSON.stringify(v) });
  const print = (n: number) => sockets.at(-1)!.onmessage!({ data: new ArrayBuffer(n) });
  return { link, sockets, states, drawn, say, print, clears: () => clears };
}

const typed = (s: Fake) =>
  s.sent.filter((d) => typeof d !== "string").map((d) => new TextDecoder().decode(d as Uint8Array));

describe("a terminal's connection", () => {
  it("answers nothing while old output is drawn again", () => {
    const t = setup();
    t.say({ type: "start", at: 0, live: 10 });
    t.print(10);
    t.link.type("\x1b[1;1R");
    expect(typed(t.sockets[0]!)).toEqual([]);
    t.drawn.shift()!();
    t.link.type("ls\r");
    expect(typed(t.sockets[0]!)).toEqual(["ls\r"]);
  });

  it("goes on where it left off, at its size", () => {
    vi.useFakeTimers();
    const t = setup();
    t.say({ type: "start", at: 0, live: 0 });
    t.link.resize(90, 20);
    t.print(7);
    t.sockets[0]!.onclose!();
    expect(t.states.at(-1)).toBe("lost");
    vi.advanceTimersByTime(1000);
    expect(t.sockets[1]!.after).toBe(7);
    t.say({ type: "start", at: 7, live: 9 });
    expect(t.clears()).toBe(0);
    expect(t.sockets[1]!.sent).toEqual([JSON.stringify({ cols: 90, rows: 20 })]);
    // Output that is no longer kept: what is shown does not join up.
    t.say({ type: "gap", at: 500 });
    expect(t.clears()).toBe(1);
    vi.useRealTimers();
  });

  it("does not fight another window for the terminal", () => {
    vi.useFakeTimers();
    const t = setup();
    t.say({ type: "start", at: 0, live: 0 });
    t.say({ type: "taken_over" });
    t.sockets[0]!.onclose!();
    vi.advanceTimersByTime(60_000);
    expect(t.sockets).toHaveLength(1);
    expect(t.states.at(-1)).toBe("taken_over");
    vi.useRealTimers();
  });
});
