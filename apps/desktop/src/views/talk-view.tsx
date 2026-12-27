import { AppWindow, Maximize2, Minimize2 } from "lucide-react";
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/tip";
import type { Client } from "@/lib/api";
import { openLink } from "@/lib/app";
import type { Permissions } from "@/lib/chat";
import { type Host, type Mode, type Rpc, type ServerView, HIGH, LOW, answer, seen, styles } from "@/lib/server-view";
import { useSteady } from "@/lib/steady";
import { cn } from "@/lib/utils";

export type Around = {
  client: Client;
  project: string;
  chat: string;
  /** Who is talked to. */
  name: string;
  permissions: Permissions;
  place?: string;
  say: (text: string) => Promise<boolean>;
};
/** The chat a view is in. */
export const ViewsOf = createContext<Around | null>(null);

/** Tools the user let views use, until the app is closed. */
const agreed = new Set<string>();

type Question = { n: number; text: string; detail: string; yes: string; done: (yes: boolean) => void };

let questions = 0;

/** One question of a view. Two clicks on the last one do not answer it. */
function ViewQuestion({ q }: { q: Question }) {
  const steady = useSteady(q.n);
  return (
    <div role="alertdialog" aria-label={q.text} className="flex shrink-0 flex-wrap items-center gap-2 border-t border-line px-3 py-2 text-[12px]">
      <div className="min-w-0 flex-1">
        <div className="text-text-1">{q.text}</div>
        {q.detail && (
          <div tabIndex={0} dir="auto" className="max-h-48 overflow-y-auto whitespace-pre-wrap break-words text-text-3">
            {q.detail}
          </div>
        )}
      </div>
      <Button size="sm" variant="ghost" disabled={!steady} onClick={() => q.done(false)}>
        Not now
      </Button>
      <Button size="sm" disabled={!steady} onClick={() => q.done(true)}>
        {q.yes}
      </Button>
    </div>
  );
}

/** What an MCP server shows with an answer. */
export function ServerViewCard({ id, server, title }: { id: string; server: string; title: string }) {
  const around = useContext(ViewsOf);
  const [view, setView] = useState<ServerView | null>(null);
  const [gone, setGone] = useState<string | null>(null);
  const [height, setHeight] = useState(160);
  const [mode, setMode] = useState<Mode>("inline");
  const [asks, setAsks] = useState<Question[]>([]);
  const box = useRef<HTMLDivElement>(null);
  const frame = useRef<HTMLIFrameElement>(null);
  const now = useRef({ around, mode });
  now.current = { around, mode };
  const { client, project, chat } = around ?? {};

  useEffect(() => {
    if (!client || !project || !chat) return;
    let on = true;
    client.chatView(project, chat, id).then(
      (v) => on && setView(v),
      (e: Error) => on && setGone(e.message),
    );
    return () => void (on = false);
  }, [client, project, chat, id]);

  const ask = useCallback(
    (q: Omit<Question, "done" | "n">) =>
      new Promise<boolean>((done) =>
        setAsks((all) => {
          // One that asks without end does not fill the chat.
          if (all.length >= 5) {
            done(false);
            return all;
          }
          const mine: Question = {
            ...q,
            n: ++questions,
            done: (yes) => {
              setAsks((x) => x.filter((o) => o !== mine));
              done(yes);
            },
          };
          return [...all, mine];
        }),
      ),
    [],
  );

  const context = useCallback(() => {
    const css = getComputedStyle(document.documentElement);
    const at = box.current?.getBoundingClientRect();
    const full = now.current.mode === "fullscreen";
    return {
      toolInfo: { tool: view?.tool },
      theme: css.colorScheme.includes("light") ? "light" : "dark",
      styles: { variables: styles((n) => css.getPropertyValue(n)) },
      displayMode: now.current.mode,
      availableDisplayModes: ["inline", "fullscreen"],
      containerDimensions: full
        ? { width: Math.round(at?.width ?? 0), height: Math.round((at?.height ?? 0) - 36) }
        : { width: Math.round(at?.width ?? 0), maxHeight: HIGH },
      locale: document.documentElement.lang || navigator.language,
      timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
      userAgent: "Octopus",
      platform: "desktop",
    };
  }, [view]);

  const host = useMemo<Host | null>(() => {
    if (!view) return null;
    const a = () => now.current.around!;
    return {
      view,
      context,
      ask: (method, params) => a().client.chatViewAsk(a().project, a().chat, id, method, params),
      mayUse: async (tool, args) => {
        const key = `${view.server}/${tool}`;
        if (view.may[tool] || a().permissions === "full" || agreed.has(key)) return true;
        const yes = await ask({ text: `It wants to use ${tool} of ${view.server}.`, detail: seen(JSON.stringify(args, null, 1)), yes: "Allow" });
        if (yes) agreed.add(key);
        return yes;
      },
      open: async (url) => {
        const yes = await ask({ text: "It wants to open this page.", detail: url, yes: "Open" });
        if (yes) await openLink(a().client, url, { place: a().place });
        return yes;
      },
      say: async (text) => {
        const yes = await ask({ text: `It wants to say this to ${a().name}.`, detail: text, yes: "Send" });
        return yes && a().say(text);
      },
      show: setMode,
      height: setHeight,
    };
  }, [view, id, ask, context]);

  const tell = useCallback((m: Rpc) => frame.current?.contentWindow?.postMessage(m, "*"), []);
  useEffect(() => {
    if (!host) return;
    const said = (e: MessageEvent) => {
      if (!frame.current || e.source !== frame.current.contentWindow) return;
      const m = e.data as Rpc | null;
      if (m?.jsonrpc !== "2.0") return;
      void answer(host, m).then((all) => all.forEach(tell));
    };
    window.addEventListener("message", said);
    return () => window.removeEventListener("message", said);
  }, [host, tell]);

  // Moving a frame in the page would start it anew. Lifted over everything
  // where it is, it goes on.
  useEffect(() => {
    const el = box.current;
    if (!el || !view) return;
    if (mode === "fullscreen") {
      el.setAttribute("popover", "manual");
      el.showPopover();
    }
    tell({ jsonrpc: "2.0", method: "ui/notifications/host-context-changed", params: context() });
    if (mode === "inline") return;
    const key = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopPropagation();
      setMode("inline");
    };
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("keydown", key, true);
      el.hidePopover();
      el.removeAttribute("popover");
    };
  }, [mode, view, tell, context]);

  if (!around) return null;
  const full = mode === "fullscreen";
  return (
    <div
      ref={box}
      data-over-all={full || undefined}
      className={cn(
        "flex min-w-0 flex-col overflow-hidden text-text-2",
        full
          ? "fixed inset-4 m-0 h-auto w-auto rounded-[16px] border border-line bg-surface-1 p-0 shadow-[var(--shadow-float)] backdrop:bg-black/60"
          : "rounded-[12px] border border-line bg-surface-1",
      )}
    >
      <div className="flex h-8 shrink-0 items-center gap-2 pl-3 pr-1 text-[12px]">
        <AppWindow className="size-3.5 shrink-0 text-text-3" />
        <span className="min-w-0 truncate text-text-1">{title}</span>
        <span
          className="min-w-0 truncate text-text-3"
          title={view?.hosts.length ? `It reaches ${view.hosts.join(", ")}` : undefined}
        >
          {server}
        </span>
        {view && (
          <IconButton label={full ? "Back into the chat" : "Larger"} className="ml-auto size-6" onClick={() => setMode(full ? "inline" : "fullscreen")}>
            {full ? <Minimize2 /> : <Maximize2 />}
          </IconButton>
        )}
      </div>
      {view?.border && <div className="h-px shrink-0 bg-line" />}
      {gone && <p className="px-3 pb-2 text-[12px] text-text-3">{gone}</p>}
      {view && (
        <iframe
          ref={frame}
          title={`${title}, from ${server}`}
          sandbox="allow-scripts allow-forms"
          allow={view.clipboard ? "clipboard-write" : undefined}
          referrerPolicy="no-referrer"
          loading="lazy"
          src={around.client.viewPage(id)}
          style={full ? undefined : { height: Math.max(height, LOW) }}
          className={cn("w-full border-0", full && "min-h-0 flex-1")}
        />
      )}
      {asks[0] && <ViewQuestion key={asks[0].n} q={asks[0]} />}
    </div>
  );
}
