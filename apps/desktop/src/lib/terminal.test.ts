import { describe, expect, it, vi } from "vitest";
import { filesIn, cpu, type LinkState, memory, memoryLimit, TerminalLink } from "./terminal";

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

  it("keeps what is typed before it is connected", () => {
    const t = setup();
    t.link.type("ls");
    t.link.type("\r");
    expect(typed(t.sockets[0]!)).toEqual([]);
    t.say({ type: "start", at: 0, live: 10 });
    t.print(10);
    // An answer to old output, which is not the user's.
    t.link.type("\x1b[1;1R");
    expect(typed(t.sockets[0]!)).toEqual([]);
    t.drawn.shift()!();
    expect(typed(t.sockets[0]!)).toEqual(["ls\r"]);
    t.print(1);
    t.drawn.shift()!();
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

  it("takes files, but not the picture of a text", () => {
    const item = (name: string, dir = false) => ({
      kind: "file",
      webkitGetAsEntry: () => ({ isDirectory: dir }),
      getAsFile: () => ({ name }),
    });
    const given = (text: string, ...items: unknown[]) =>
      filesIn({ getData: () => text, items } as unknown as DataTransfer).map((f) => f.name);
    expect(given("", item("a.png"), item("src", true), { kind: "string" })).toEqual(["a.png"]);
    expect(given("1\t2", item("cells.png"))).toEqual([]);
    expect(filesIn(null)).toEqual([]);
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

describe("resources", () => {
  it("shows memory and processor use as people read them", () => {
    expect(memory(5 * 1024 * 1024)).toBe("5.0 MB");
    expect(memory(300 * 1024 * 1024)).toBe("300 MB");
    expect(memory(16 * 1024 ** 3)).toBe("16 GB");
    expect(cpu(0)).toBe("0%");
    expect(cpu(0.3)).toBe("<1%");
    expect(cpu(42.6)).toBe("43%");
  });

  it("takes a memory limit in MB or GB, within bounds", () => {
    expect(memoryLimit("")).toEqual({});
    expect(memoryLimit("512")).toEqual({ mb: 512 });
    expect(memoryLimit("2 GB")).toEqual({ mb: 2048 });
    expect(memoryLimit("16").why).toBeDefined();
    expect(memoryLimit("lots").why).toBeDefined();
    expect(memoryLimit("2048 gb").why).toBeDefined();
  });
});
