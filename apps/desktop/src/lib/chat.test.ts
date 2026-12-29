import { afterEach, describe, expect, it, vi } from "vitest";
import type { Launcher } from "./api";
import {
  type AskField,
  type ChatHead,
  type ChatNow,
  type Entry,
  changed,
  chatLook,
  chatters,
  filled,
  followChat,
  modelsLike,
  fullness,
  merged,
  ownCommands,
  pictureOf,
  readingLook,
  readSendKeys,
  rowsOf,
  type SendKeys,
  type Setting,
  sends,
  startOf,
  staysChat,
  stillNamed,
  summed,
  typing,
  webPage,
  within,
  workMode,
} from "./chat";

export const head = (more: Partial<ChatHead> = {}): ChatHead => ({
  id: "c",
  agent: "claude",
  name: "Claude Code",
  owner: "p",
  place: null,
  folder: "/work",
  permissions: "ask",
  title: null,
  status: "idle",
  stopping: false,
  problem: null,
  logins: [],
  settings: [],
  commands: [],
  plan: [],
  paused: false,
  used: null,
  size: null,
  cost: null,
  can: { images: false, resume: true, fork: false },
  asks: [],
  session: null,
  at: 1,
  done_at: null,
  limited: null,
  ...more,
});
const now = (rev: number, entries: Entry[], more: Partial<ChatNow> = {}): ChatNow => ({
  ...head(),
  rev,
  first: 1,
  queue: [],
  entries,
  ...more,
});
const said = (n: number, text: string): Entry => ({ n, rev: n, kind: "agent", text });
const did = (n: number, does: string, status = "completed"): Entry => ({
  n,
  rev: n,
  kind: "tool",
  id: String(n),
  title: does,
  does,
  status,
  paths: [],
  command: null,
  diffs: [],
  output: "",
});

describe("what comes of a chat", () => {
  it("puts what is new to what is there", () => {
    const a = now(2, [said(1, "one"), said(2, "tw")]);
    const b = merged(a, now(4, [said(2, "two"), said(3, "three")]));
    expect(b.entries.map((e) => (e.kind === "agent" ? e.text : ""))).toEqual(["one", "two", "three"]);
    // The oldest go once there are too many.
    expect(merged(b, now(5, [], { first: 3 })).entries.map((e) => e.n)).toEqual([3]);
    // Went back to an earlier message: what came after it is gone.
    expect(merged(b, now(6, [said(1, "one"), said(9, "back")], { whole: true })).entries.map((e) => e.n)).toEqual([1, 9]);
    // The server was started again and tells all of it.
    expect(merged(b, now(1, [said(1, "one")])).entries).toHaveLength(1);
    expect(merged(b, now(9, [said(1, "x")], { id: "other" })).entries).toHaveLength(1);
  });

  it("goes on where the connection broke off", () => {
    vi.useFakeTimers();
    const asked: number[] = [];
    const sockets: { onmessage?: (m: { data: string }) => void; onclose?: () => void; close: () => void }[] = [];
    const chatSocket = (_p: string, _c: string, since: number) => {
      asked.push(since);
      const s = { close: vi.fn() };
      sockets.push(s);
      return s as unknown as WebSocket;
    };
    const seen: number[] = [];
    const up: boolean[] = [];
    const stop = followChat({ chatSocket }, "p", "c", (c) => seen.push(c.entries.length), (on) => up.push(on));
    sockets[0]!.onmessage!({ data: JSON.stringify(now(7, [said(1, "one")])) });
    sockets[0]!.onclose!();
    vi.advanceTimersByTime(1000);
    sockets[1]!.onmessage!({ data: JSON.stringify(now(8, [said(2, "two")])) });
    expect(asked).toEqual([0, 7]);
    expect(seen).toEqual([1, 2]);
    expect(up).toEqual([true, false, true]);
    stop();
    sockets[1]!.onclose!();
    vi.advanceTimersByTime(20_000);
    expect(asked).toHaveLength(2);
  });
  afterEach(() => void vi.useRealTimers());

  it("says how it stands", () => {
    const ask = { id: 1, at: 1, title: "?", text: "", does: null, paths: [], command: null, diffs: [], answers: [], fields: [], url: null };
    expect(chatLook(head({ status: "working", asks: [ask] })).tone).toBe("warning");
    expect(chatLook(head({ status: "working", stopping: true })).verb).toBe("Stopping");
    expect(chatLook(head({ paused: true })).verb).toBe("Stopped");
    expect(chatLook(head({ done_at: 5 })).verb).toBe("Your turn");
    expect(chatLook(head({ status: "failed" })).tone).toBe("danger");
  });
});

describe("what it did", () => {
  it("is one line once it went on after it", () => {
    const three = [did(1, "read"), did(2, "read"), did(3, "execute")];
    expect(rowsOf(three)).toHaveLength(3);
    const rows = rowsOf([...three, said(4, "so"), did(5, "edit"), did(6, "edit", "failed"), did(7, "edit"), said(8, "end")]);
    expect(rows.map((r) => r.key)).toEqual(["t1", "e4", "e5", "e6", "e7", "e8"]);
    expect("tools" in rows[0]! && summed(rows[0].tools)).toBe("Read 2 files and ran a command");
  });

  it("shows a change with the lines around it", () => {
    const lines = changed({ path: "a", old: "1\n2\n3\n4\n5\n6\n7\n8\n", new: "1\n2\n3\n4\nfive\n6\nnew\n7\n8\n" });
    expect(lines.map((l) => `${{ add: "+", del: "-", same: " ", note: "" }[l.kind]}${l.text}`)).toEqual([
      " 2",
      " 3",
      " 4",
      "-5",
      "+five",
      " 6",
      "+new",
      " 7",
      " 8",
    ]);
    expect(lines.at(-1)).toMatchObject({ old: 8, new: 9 });
    expect(changed({ path: "a", old: null, new: "x\ny\n" }).map((l) => l.kind)).toEqual(["add", "add"]);
    expect(changed({ path: "a", old: "x\r\n", new: "x\n" })).toEqual([{ kind: "same", old: 1, new: 1, text: "x" }]);
  });
});

describe("what is typed", () => {
  it("is a command or a file", () => {
    expect(typing("/pl", 3)).toEqual({ what: "command", word: "pl", from: 0 });
    expect(typing("/plan it", 8)).toBeNull();
    expect(typing("see @src/a", 10)).toEqual({ what: "file", word: "src/a", from: 4 });
    expect(typing("me@home", 7)).toBeNull();
    expect(typing("fix #12", 7)).toEqual({ what: "issue", word: "12", from: 4 });
    expect(typing("# Title", 7)).toBeNull();
    expect(typing("see @src/a now", 10)?.word).toBe("src/a");
  });

  it("names the files that are still in it", () => {
    expect(stillNamed("see @src/a.ts and @b", ["src/a.ts", "b", "b", "c"])).toEqual(["src/a.ts", "b"]);
    expect(stillNamed("see @src/a.tsx", ["src/a.ts"])).toEqual([]);
    expect(stillNamed("see @src/a.ts.", ["src/a.ts"])).toEqual(["src/a.ts"]);
  });

  it("has Octopus's commands where the agent has none by that name", () => {
    const values = [
      { value: "https://agent.example/modes#plan", name: "Plan", about: null, group: null },
      { value: "code", name: "Code", about: null, group: null },
    ];
    const mode = { id: "mode", name: "Mode", about: null, category: "mode", now: "code", values };
    const h = head({ settings: [mode], can: { images: false, resume: true, fork: true }, session: "s" });
    expect(ownCommands(h).map((c) => c.name)).toEqual(["fork", "plan", "usage", "stash"]);
    expect(ownCommands({ ...h, session: null, commands: [{ name: "plan", about: "", hint: null }] }).map((c) => c.name)).toEqual(["usage", "stash"]);
  });
});

describe("the keys that send", () => {
  const key = (held: string) => ({
    key: "Enter",
    ctrlKey: held.includes("ctrl"),
    metaKey: false,
    shiftKey: held.includes("shift"),
    altKey: held.includes("alt"),
  });
  const with_ = (how: SendKeys) => ["", "shift", "alt", "ctrl", "ctrl alt"].map((held) => sends(key(held), how));

  it("leaves a way to begin a new line, and one to send at once", () => {
    expect(with_("enter")).toEqual(["send", null, null, "now", "now"]);
    expect(with_("ctrl")).toEqual([null, null, null, "send", "now"]);
    expect(with_("shift")).toEqual([null, "send", null, "now", "now"]);
    expect(sends({ ...key("ctrl"), key: "a" }, "ctrl")).toBeNull();
    expect(readSendKeys("else")).toBe("enter");
  });
});

describe("what it asks", () => {
  const field = (name: string, kind: AskField["kind"], more: Partial<AskField> = {}): AskField => ({
    name,
    title: name,
    about: null,
    kind,
    choices: [],
    required: false,
    now: null,
    ...more,
  });

  it("is filled in as it wants it", () => {
    const fields = [field("n", "integer"), field("s", "text", { required: true }), field("b", "boolean"), field("m", "many")];
    const start = startOf(fields);
    expect(start).toEqual({ b: false, m: [] });
    expect(filled(fields, start)).toEqual({ why: "s is missing." });
    expect(filled(fields, { ...start, s: "x", n: "1.5" })).toEqual({ why: "n is a whole number." });
    expect(filled(fields, { ...start, s: "x", n: "2" })).toEqual({ fill: { n: 2, s: "x", b: false, m: [] } });
  });

  it("opens only pages of the web", () => {
    expect(webPage("https://a.example/x?y=1")).toEqual({ url: "https://a.example/x?y=1", host: "a.example" });
    for (const bad of ["file:///etc/passwd", "javascript:alert(1)", "vscode://x", "nothing"]) expect(webPage(bad)).toBeNull();
  });
});

it("reads a picture and says how full it is", async () => {
  const png = new Blob([new Uint8Array([1, 2, 255])], { type: "image/png" });
  expect(await pictureOf(png)).toEqual({ mime: "image/png", data: "AQL/" });
  await expect(pictureOf(new Blob(["<svg/>"], { type: "image/svg+xml" }))).rejects.toThrow("PNG");
  expect(fullness({ used: 50_000, size: 200_000, cost: 0.123 })).toEqual({
    part: 0.25,
    text: "25% of its context is used: 50k of 200k. $0.12 so far",
  });
  expect(fullness({ used: null, size: 1, cost: null })).toBeNull();
});

it("a file is named from the chat's folder, and whole when it is elsewhere", () => {
  expect(within("C:\\Work\\shop\\src\\cart.py", "c:/work/shop")).toBe("src/cart.py");
  expect(within("/home/sam/shop/src/cart.py", "/home/sam/shop/")).toBe("src/cart.py");
  expect(within("/home/sam/Shop/cart.py", "/home/sam/shop")).toBe("/home/sam/Shop/cart.py");
  expect(within("/home/sam/shop-old/a", "/home/sam/shop")).toBe("/home/sam/shop-old/a");
  expect(within("/home/sam/shop/../.ssh/config", "/home/sam/shop")).toBe("/home/sam/shop/../.ssh/config");
  expect(within("src/cart.py", "/home/sam/shop")).toBe("src/cart.py");
});

describe("a chat and a terminal", () => {
  const agent = (id: string, chat: Launcher["chat"]) => ({ id, name: id, chat }) as Launcher;

  it("offers who can chat now, the same agent first", () => {
    const all = [
      agent("claude", { ready: true, install: "npm install" }),
      agent("pi", { ready: false, install: "npm install" }),
      agent("codex", { ready: true, install: null }),
      agent("ante", null),
    ];
    const ids = (first?: string) => chatters(all, first).map((a) => a.id);
    expect(ids()).toEqual(["claude", "codex"]);
    expect(ids("codex")).toEqual(["codex", "claude"]);
    expect(ids("pi")).toEqual(["claude", "codex"]);
  });

  it("says why it stays a chat", () => {
    expect(staysChat(head({ session: "s" }), true)).toBeUndefined();
    expect(staysChat(head(), false)).toBeUndefined();
    expect(staysChat(head(), true)).toContain("keeps no conversation");
    expect(staysChat(head({ session: "s", status: "working" }), true)).toContain("at work");
  });
});

describe("planning and back", () => {
  const mode = (now: string): Setting => ({
    id: "mode",
    name: "Mode",
    about: null,
    category: "mode",
    now,
    values: [
      { value: "plan", name: "Plan", about: null, group: null },
      { value: "read", name: "Read", about: null, group: null },
      { value: "default", name: "Default", about: null, group: null },
    ],
  });
  it("leads back only from planning, to its usual mode", () => {
    expect(workMode([mode("plan")])?.value).toBe("default");
    expect(workMode([mode("default")])).toBeNull();
    expect(workMode([])).toBeNull();
  });
});

it("gives the stylesheet what the user chose for chats", () => {
  expect(readingLook("13", "usual", "app", "usual")).toEqual({ "--chat-size": "13px", "--chat-width": "820px" });
  const own = readingLook("18", "full", "terminal", "high");
  expect(own["--chat-width"]).toBe("100%");
  expect(own["--chat-letters"]).toBe("var(--font-mono)");
  expect(Object.keys(own)).toHaveLength(5);
});

it("finds the other models of an agent by a part of their name", () => {
  const value = (value: string, name: string) => ({ value, name, about: null, group: null });
  const settings: Setting[] = [
    { id: "m", name: "Model", about: null, category: "model", now: "big", values: [value("big", "Big one"), value("small-1", "Small one")] },
    { id: "e", name: "Effort", about: null, category: "effort", now: "low", values: [value("one", "One")] },
  ];
  expect(modelsLike(settings, "ONE")).toEqual([{ setting: "m", value: "small-1", name: "Small one" }]);
  expect(modelsLike(settings, "")).toEqual([]);
  expect(modelsLike([], "one")).toEqual([]);
});
