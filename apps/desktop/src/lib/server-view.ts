/** What an MCP server shows in a chat, the host's side of it: MCP Apps,
 *  version 2026-01-26 (row O-A14, ADR-100). The page is in a frame without
 *  an origin and asks for what it wants; the user decides on what leaves it. */

export const VERSION = "2026-01-26";

export type ServerView = {
  server: string;
  /** As the server describes it. */
  tool: { name: string; title?: string; [k: string]: unknown };
  arguments: unknown;
  result: Record<string, unknown> | null;
  /** Why the tool did not answer. */
  problem: string | null;
  /** The tools it may use, and whether each only reads. */
  may: Record<string, boolean>;
  /** Whom the page may reach. */
  hosts: string[];
  border: boolean;
  clipboard: boolean;
};

export type Rpc = {
  jsonrpc: "2.0";
  id?: number | string;
  method?: string;
  params?: unknown;
  result?: unknown;
  error?: { code: number; message: string };
};

export type Mode = "inline" | "fullscreen";

export type Host = {
  view: ServerView;
  /** How it is shown now, for the page to fit in. */
  context: () => Record<string, unknown>;
  /** Asks the server, or tells the agent, through Director. */
  ask: (method: string, params: unknown) => Promise<unknown>;
  /** The user's say on each of these. */
  mayUse: (tool: string, args: unknown) => Promise<boolean>;
  open: (url: string) => Promise<boolean>;
  say: (text: string) => Promise<boolean>;
  show: (mode: Mode) => void;
  height: (px: number) => void;
};

/** The least and the most of its height in a conversation. */
export const LOW = 48;
export const HIGH = 620;

const text = (content: unknown): string =>
  (Array.isArray(content) ? content : [content])
    .map((c) => (c && typeof c === "object" && "text" in c && typeof c.text === "string" ? c.text : ""))
    .filter(Boolean)
    .join("\n");

class Refused extends Error {}

/** The longest message a view may ask to say: one that can still be read. */
export const LONGEST = 4000;

/** Text without what cannot be seen in it: marks that turn the direction of
 *  writing, characters without width, tags, and controls. Joiners and
 *  variation selectors belong to some scripts and to emoji, one at a time. */
export const seen = (t: string) =>
  t
    .replace(/\r\n?/g, "\n")
    .replace(/[\p{Cc}\u00ad\u034f\u061c\u115f\u1160\u17b4\u17b5\u180b-\u180f\u200b\u200e\u200f\u2028-\u202e\u2060-\u206f\u3164\ufeff\uffa0\ufff0-\ufffb\u{e0000}-\u{e0fff}]/gu, (c) =>
      c === "\n" || c === "\t" ? c : "",
    )
    .replace(/[\u200c\u200d\ufe00-\ufe0f]{2,}/g, (run) => (run === "\ufe0f\u200d" ? run : ""));

async function done(host: Host, method: string, p: Record<string, unknown>): Promise<unknown> {
  switch (method) {
    case "ui/initialize":
      return {
        protocolVersion: VERSION,
        hostInfo: { name: "Director", version: VERSION },
        hostCapabilities: {
          openLinks: {},
          serverTools: {},
          serverResources: {},
          logging: {},
          message: { text: {} },
          updateModelContext: { text: {}, structuredContent: {} },
          sandbox: host.view.clipboard ? { permissions: { clipboardWrite: {} } } : {},
        },
        hostContext: host.context(),
      };
    case "ping":
      return {};
    case "tools/call": {
      const name = String(p.name ?? "");
      if (!Object.prototype.hasOwnProperty.call(host.view.may, name)) throw new Refused(`This view may not use ${name}`);
      if (!(await host.mayUse(name, p.arguments ?? {}))) throw new Refused("The user said no");
      return host.ask(method, { name, arguments: p.arguments ?? {} });
    }
    case "resources/read":
      return host.ask(method, { uri: p.uri });
    case "ui/open-link": {
      // As the browser reads it, so that a name in other letters is seen.
      const url = URL.canParse(String(p.url)) ? new URL(String(p.url)).href : "";
      if (!/^https?:\/\//.test(url)) throw new Refused("Only web pages are opened");
      if (!(await host.open(url))) throw new Refused("The user said no");
      return {};
    }
    case "ui/message": {
      const said = seen(text(p.content)).trim();
      if (!said) throw new Refused("There is no text in it");
      if (said.length > LONGEST) throw new Refused("The message is too long");
      if (!(await host.say(said))) throw new Refused("The user said no");
      return {};
    }
    case "ui/update-model-context":
      await host.ask(method, p);
      return {};
    case "ui/request-display-mode": {
      // Another one than these two leaves it as it is.
      if (p.mode === "inline" || p.mode === "fullscreen") host.show(p.mode);
      return { mode: host.context().displayMode };
    }
  }
}

/** What a page is told of the call it belongs to, once it is ready. */
export function first(v: ServerView): Rpc[] {
  const of = (method: string, params: unknown): Rpc => ({ jsonrpc: "2.0", method: `ui/notifications/${method}`, params });
  return [
    of("tool-input", { arguments: v.arguments ?? {} }),
    v.result ? of("tool-result", v.result) : of("tool-cancelled", { reason: v.problem ?? "It did not answer" }),
  ];
}

/** What the page is told for a message of its own; nothing for a notice. */
export async function answer(host: Host, m: Rpc): Promise<Rpc[]> {
  if (typeof m.method !== "string") return [];
  const p = (m.params && typeof m.params === "object" ? m.params : {}) as Record<string, unknown>;
  if (m.id === undefined || m.id === null) {
    if (m.method === "ui/notifications/initialized") return first(host.view);
    if (m.method === "ui/notifications/size-changed" && typeof p.height === "number" && Number.isFinite(p.height))
      host.height(Math.min(Math.max(Math.ceil(p.height), LOW), HIGH));
    return [];
  }
  const of = { jsonrpc: "2.0" as const, id: m.id };
  try {
    const result = await done(host, m.method, p);
    if (result === undefined) return [{ ...of, error: { code: -32601, message: `Director does not know ${m.method}` } }];
    return [{ ...of, result }];
  } catch (e) {
    return [{ ...of, error: { code: e instanceof Refused ? -32000 : -32603, message: (e as Error).message } }];
  }
}

/** The app's colours and sizes under the names the pages know. `of` reads a
 *  variable of the app's own. */
export function styles(of: (name: string) => string): Record<string, string> {
  const c = (name: string) => of(`--color-${name}`).trim();
  const out: Record<string, string> = {
    "--font-sans": "ui-sans-serif, system-ui, sans-serif",
    "--font-mono": "ui-monospace, monospace",
    "--font-weight-normal": "400",
    "--font-weight-medium": "500",
    "--font-weight-semibold": "600",
    "--font-weight-bold": "700",
    "--border-width-regular": "1px",
    "--shadow-hairline": `0 0 0 1px ${c("line")}`,
    "--shadow-sm": "0 1px 2px rgb(0 0 0 / 0.3)",
    "--shadow-md": "0 4px 12px rgb(0 0 0 / 0.35)",
    "--shadow-lg": of("--shadow-float").trim(),
  };
  const put = (kind: string, values: Record<string, string>) => {
    for (const [k, v] of Object.entries(values)) out[`--${kind}-${k}`] = v;
  };
  const tones = { info: c("info"), danger: c("danger"), success: c("success"), warning: c("warning") };
  const thin = (n: number) =>
    Object.fromEntries(Object.entries(tones).map(([k, v]) => [k, `color-mix(in srgb, ${v} ${n}%, transparent)`]));
  put("color-background", {
    primary: c("surface-1"),
    secondary: c("surface-2"),
    tertiary: c("surface-3"),
    inverse: c("text-1"),
    ghost: "transparent",
    disabled: c("surface-2"),
    ...thin(15),
  });
  put("color-text", {
    primary: c("text-1"),
    secondary: c("text-2"),
    tertiary: c("text-3"),
    inverse: c("bg"),
    ghost: c("text-3"),
    disabled: c("text-3"),
    ...tones,
  });
  put("color-border", {
    primary: c("line-strong"),
    secondary: c("line"),
    tertiary: c("line"),
    inverse: c("text-1"),
    ghost: "transparent",
    disabled: c("line"),
    ...thin(40),
  });
  put("color-ring", { primary: c("info"), secondary: c("line-strong"), inverse: c("text-1"), ...tones });
  put("border-radius", { xs: "4px", sm: "6px", md: "8px", lg: "12px", xl: "18px", full: "9999px" });
  const sizes = (kind: string, all: Record<string, [string, string]>) => {
    for (const [k, [size, line]] of Object.entries(all)) {
      out[`--font-${kind}-${k}-size`] = size;
      out[`--font-${kind}-${k}-line-height`] = line;
    }
  };
  sizes("text", { xs: ["11px", "16px"], sm: ["12px", "18px"], md: ["13px", "20px"], lg: ["15px", "22px"] });
  sizes("heading", {
    xs: ["12px", "16px"],
    sm: ["13px", "18px"],
    md: ["15px", "20px"],
    lg: ["17px", "24px"],
    xl: ["20px", "28px"],
    "2xl": ["24px", "32px"],
    "3xl": ["30px", "38px"],
  });
  return out;
}
