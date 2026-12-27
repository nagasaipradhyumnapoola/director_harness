import { expect, test, vi } from "vitest";
import { type Host, type Rpc, type ServerView, HIGH, LOW, answer, styles } from "./server-view";

const view: ServerView = {
  server: "shop",
  tool: { name: "cart", title: "Cart" },
  arguments: { user: 1 },
  result: { content: [], structuredContent: { n: 2 } },
  problem: null,
  may: { add: false, list: true },
  hosts: [],
  border: true,
  clipboard: false,
};

function host(over: Partial<Host> = {}) {
  let mode = "inline";
  return {
    view,
    context: () => ({ displayMode: mode }),
    ask: vi.fn(async (method: string, params: unknown) => ({ method, params })),
    mayUse: vi.fn(async () => true),
    open: vi.fn(async () => true),
    say: vi.fn(async () => true),
    show: vi.fn((m: string) => void (mode = m)),
    height: vi.fn(),
    ...over,
  };
}
const ask = (method: string, params?: unknown): Rpc => ({ jsonrpc: "2.0", id: 1, method, params });
const tell = (method: string, params?: unknown): Rpc => ({ jsonrpc: "2.0", method: `ui/notifications/${method}`, params });

test("a page gets the call it belongs to once it is ready", async () => {
  const [hi] = await answer(host(), ask("ui/initialize", {}));
  expect(hi).toMatchObject({ id: 1, result: { protocolVersion: "2026-01-26", hostContext: { displayMode: "inline" } } });
  expect(await answer(host(), tell("initialized"))).toEqual([
    tell("tool-input", { arguments: { user: 1 } }),
    tell("tool-result", view.result),
  ]);
  const failed = { ...view, result: null, problem: "no such user" };
  expect((await answer(host({ view: failed }), tell("initialized")))[1]).toEqual(tell("tool-cancelled", { reason: "no such user" }));
});

test("it uses only its own tools, and what changes something when the user agrees", async () => {
  const h = host();
  expect(await answer(h, ask("tools/call", { name: "add", arguments: { id: 3 } }))).toMatchObject([
    { result: { method: "tools/call", params: { name: "add", arguments: { id: 3 } } } },
  ]);
  expect(await answer(h, ask("tools/call", { name: "delete_all" }))).toMatchObject([{ error: { code: -32000 } }]);
  expect(await answer(h, ask("tools/call", { name: "toString" }))).toMatchObject([{ error: {} }]);
  const no = host({ mayUse: async () => false });
  expect(await answer(no, ask("tools/call", { name: "add" }))).toMatchObject([{ error: { message: "The user said no" } }]);
  expect(no.ask).not.toHaveBeenCalled();
});

test("only web pages are opened, and only text is said", async () => {
  const h = host();
  for (const url of ["file:///etc/passwd", "javascript:alert(1)", "vscode://x", ""])
    expect(await answer(h, ask("ui/open-link", { url }))).toMatchObject([{ error: {} }]);
  expect(h.open).not.toHaveBeenCalled();
  expect(await answer(h, ask("ui/open-link", { url: "https://a.example" }))).toMatchObject([{ result: {} }]);
  await answer(h, ask("ui/message", { role: "user", content: [{ type: "text", text: "buy it" }] }));
  await answer(h, ask("ui/message", { role: "user", content: { type: "text", text: "now" } }));
  expect(vi.mocked(h.say).mock.calls).toEqual([["buy it"], ["now"]]);
  expect(await answer(h, ask("ui/message", { content: [{ type: "image" }] }))).toMatchObject([{ error: {} }]);
});

test("it asks for its size and place, within bounds", async () => {
  const h = host();
  for (const height of [300.2, 5, 90000, Number.NaN, "7"]) expect(await answer(h, tell("size-changed", { height }))).toEqual([]);
  expect(vi.mocked(h.height).mock.calls).toEqual([[301], [LOW], [HIGH]]);
  expect(await answer(h, ask("ui/request-display-mode", { mode: "fullscreen" }))).toMatchObject([{ result: { mode: "fullscreen" } }]);
  expect(await answer(h, ask("ui/request-display-mode", { mode: "pip" }))).toMatchObject([{ result: { mode: "fullscreen" } }]);
});

test("what it does not know gets an answer too", async () => {
  expect(await answer(host(), ask("sampling/createMessage"))).toMatchObject([{ id: 1, error: { code: -32601 } }]);
  expect(await answer(host({ ask: async () => Promise.reject(new Error("gone")) }), ask("resources/read", { uri: "ui://x" }))).toMatchObject([
    { error: { code: -32603, message: "gone" } },
  ]);
  expect(await answer(host(), { jsonrpc: "2.0", id: 4, result: {} })).toEqual([]);
});

test("the app's look has the names the pages know", () => {
  const s = styles((n) => ` ${n} `);
  expect(s["--color-text-primary"]).toBe("--color-text-1");
  expect(s["--color-background-danger"]).toContain("--color-danger 15%");
  expect(s["--font-heading-2xl-size"]).toBe("24px");
  expect(Object.values(s).every(Boolean)).toBe(true);
});
