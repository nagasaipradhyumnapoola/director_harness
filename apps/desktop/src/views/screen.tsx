import { FitAddon } from "@xterm/addon-fit";
import { ImageAddon } from "@xterm/addon-image";
import { SearchAddon } from "@xterm/addon-search";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { Bot, ClipboardPaste, Copy, MessageSquare, RotateCcw, Search } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { LiveDot } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import type { Client, TerminalInfo } from "@/lib/api";
import { openPage } from "@/lib/app";
import { Keyboard } from "@/lib/keyboard";
import { appKey } from "@/lib/keys";
import { type LinkState, TerminalLink, copied, quoted } from "@/lib/terminal";
import { cn } from "@/lib/utils";

const THEME = {
  background: "#111113",
  foreground: "#f4f4f5",
  cursor: "#f4f4f5",
  cursorAccent: "#111113",
  selectionBackground: "rgba(59,130,246,0.35)",
  black: "#1f1f23",
  red: "#f87171",
  green: "#34d399",
  yellow: "#fbbf24",
  blue: "#60a5fa",
  magenta: "#f472b6",
  cyan: "#22d3ee",
  white: "#d4d4d8",
  brightBlack: "#71717a",
  brightRed: "#fca5a5",
  brightGreen: "#6ee7b7",
  brightYellow: "#fde68a",
  brightBlue: "#93c5fd",
  brightMagenta: "#f9a8d4",
  brightCyan: "#67e8f9",
  brightWhite: "#fafafa",
};

/** A terminal of the server on screen. The keyboard is only its own while
 *  it is the active one. */
export default function Screen({
  client,
  project,
  terminal,
  active,
  onEnded,
  onAsk,
  onGive,
  onFail,
}: {
  client: Client;
  project: string;
  terminal: TerminalInfo;
  active: boolean;
  onEnded: () => void;
  /** Takes a part of it to the Advisor. */
  onAsk: (text: string) => void;
  /** Takes a part of it to a new agent. */
  onGive: (text: string) => void;
  onFail: (e: Error) => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const search = useRef<SearchAddon | null>(null);
  const term = useRef<Terminal | null>(null);
  const [state, setState] = useState<LinkState>("connecting");
  const [code, setCode] = useState<number | null>(null);
  const [finding, setFinding] = useState(false);
  const [round, setRound] = useState(0);
  /** The address under the pointer: what is written there can be anything. */
  const [over, setOver] = useState<{ url: string; low: boolean } | null>(null);
  /** What a program wants copied while the user is elsewhere. */
  const [offer, setOffer] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; text: string } | null>(null);
  const [shown, setShown] = useState(false);
  const keyboard = useRef<Keyboard | null>(null);
  const now = useRef({ active, onEnded, onFail });
  useEffect(() => {
    now.current = { active, onEnded, onFail };
  }, [active, onEnded, onFail]);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    let gone = false;
    let stop = () => {};
    const font = getComputedStyle(document.documentElement).getPropertyValue("--font-mono");
    // Cells are measured once, so the font has to be there first.
    void document.fonts.load('12px "Geist Mono Variable"').finally(() => {
      if (gone) return;
      const follow = (e: MouseEvent, url: string) => {
        if ((e.ctrlKey || e.metaKey) && /^https?:/i.test(url)) void openPage(client, url).catch(now.current.onFail);
      };
      const hover = {
        hover: (e: MouseEvent, url: string) => {
          const b = el.getBoundingClientRect();
          setOver({ url, low: e.clientY > b.top + b.height / 2 });
        },
        leave: () => setOver(null),
      };
      const t = new Terminal({
        fontFamily: font,
        fontSize: 12,
        lineHeight: 1.2,
        scrollback: 10_000,
        theme: THEME,
        linkHandler: { activate: follow, ...hover },
      });
      const fit = new FitAddon();
      const find = new SearchAddon();
      t.loadAddon(fit);
      t.loadAddon(find);
      t.loadAddon(new WebLinksAddon(follow, hover));
      t.loadAddon(new ImageAddon({ storageLimit: 32 }));
      t.open(el);
      term.current = t;
      search.current = find;
      const link = new TerminalLink(client, project, terminal.id, {
        write: (b, done) => t.write(b, done),
        clear: () => {
          t.reset();
          keys.reset();
        },
        state: (s, c) => {
          setState(s);
          if (s === "ended") {
            setCode(c ?? null);
            now.current.onEnded();
          }
        },
      });
      const keys = new Keyboard(() => t.buffer.active.type === "alternate");
      keyboard.current = keys;
      const first = (p: (number | number[])[], or: number) => (typeof p[0] === "number" && p[0] > 0 ? p[0] : or);
      const csi = (prefix: string, run: (p: (number | number[])[]) => void) =>
        t.parser.registerCsiHandler({ prefix, final: "u" }, (p) => {
          run(p);
          return true;
        });
      csi(">", (p) => keys.push(first(p, 0)));
      csi("<", (p) => keys.pop(first(p, 1)));
      csi("=", (p) => keys.set(first(p, 0), typeof p[1] === "number" ? p[1] : 1));
      csi("?", () => link.type(`\x1b[?${keys.flags}u`));
      t.parser.registerOscHandler(52, (data) => {
        const text = copied(data);
        // Said again after a lost connection, it is long since copied.
        if (!text || !link.live) return true;
        // Whoever works elsewhere must not find something else to paste.
        if (now.current.active && document.hasFocus())
          navigator.clipboard.writeText(text).catch(() => setOffer(text));
        else setOffer(text);
        return true;
      });
      t.onData((d) => link.type(d));
      t.onResize(({ cols, rows }) => link.resize(cols, rows));
      t.attachCustomKeyEventHandler((e) => {
        // The app's own shortcuts are not the program's.
        if (appKey(e, true)) return false;
        if (e.type === "keydown" && (e.ctrlKey || e.metaKey) && !e.altKey) {
          const key = e.key.toLowerCase();
          // Left to the browser, which copies the selection and pastes.
          if (key === "v" || (key === "c" && (t.hasSelection() || e.shiftKey))) return false;
          if (key === "f" && e.shiftKey) {
            setFinding(true);
            return false;
          }
        }
        const send = keys.key(e);
        if (send === null) return true;
        e.preventDefault();
        link.type(send);
        return false;
      });
      let waiting: ReturnType<typeof setTimeout> | undefined;
      let opened = false;
      const size = () => {
        // Hidden or not laid out yet: there is nothing to fit.
        if (el.clientWidth <= 40 || el.clientHeight <= 40) return;
        fit.fit();
        if (opened) return;
        // Only now: pictures drawn before anything has a size are lost.
        opened = true;
        link.resize(t.cols, t.rows);
        link.open();
      };
      const watch = new ResizeObserver(() => {
        // A tile being dragged wider would redraw the program each frame.
        clearTimeout(waiting);
        waiting = setTimeout(size, 60);
      });
      watch.observe(el);
      size();
      if (now.current.active) t.focus();
      const right = (e: MouseEvent) => {
        // A program that follows the mouse gets it, unless Shift is held.
        if (t.modes.mouseTrackingMode !== "none" && !e.shiftKey) return;
        e.preventDefault();
        e.stopPropagation();
        setMenu({ x: e.clientX, y: e.clientY, text: t.getSelection() });
        setShown(true);
      };
      el.addEventListener("contextmenu", right, true);
      stop = () => {
        clearTimeout(waiting);
        watch.disconnect();
        el.removeEventListener("contextmenu", right, true);
        link.close();
        t.dispose();
      };
    });
    return () => {
      gone = true;
      stop();
      term.current = null;
      search.current = null;
      keyboard.current = null;
      setOver(null);
    };
  }, [client, project, terminal.id, round]);

  useEffect(() => {
    if (active && !box.current?.parentElement?.contains(document.activeElement)) term.current?.focus();
  }, [active]);

  const copy = (text: string) => navigator.clipboard.writeText(text).catch(onFail);
  const picked = menu?.text.trim() ? menu.text : null;
  return (
    <div className="relative flex h-full flex-col">
      <DropdownMenu open={shown} onOpenChange={setShown}>
        <DropdownMenuTrigger asChild>
          <span
            aria-hidden
            tabIndex={-1}
            className="pointer-events-none fixed size-0"
            style={{ left: menu?.x ?? 0, top: menu?.y ?? 0 }}
          />
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="start"
          sideOffset={2}
          aria-label="What to do in this terminal"
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            if (!finding) term.current?.focus();
          }}
        >
          {picked && (
            <>
              <DropdownMenuItem onSelect={() => void copy(picked)}>
                <Copy /> Copy
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => onAsk(quoted(picked))}>
                <MessageSquare /> Ask the Advisor about it
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => onGive(quoted(picked))}>
                <Bot /> Give it to a new agent
              </DropdownMenuItem>
              <DropdownMenuSeparator />
            </>
          )}
          <DropdownMenuItem
            disabled={state !== "open"}
            onSelect={() => void navigator.clipboard.readText().then((s) => term.current?.paste(s), onFail)}
          >
            <ClipboardPaste /> Paste
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => setFinding(true)}>
            <Search /> Find
          </DropdownMenuItem>
          <DropdownMenuItem
            onSelect={() => {
              term.current?.reset();
              keyboard.current?.reset();
            }}
          >
            <RotateCcw /> Reset what it shows
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {finding && (
        <div className="absolute right-3 top-2 z-10 w-56">
          <Input
            autoFocus
            aria-label="Find in this terminal"
            placeholder="Find"
            onChange={(e) => search.current?.findPrevious(e.target.value, { incremental: true })}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                if (e.shiftKey) search.current?.findNext(e.currentTarget.value);
                else search.current?.findPrevious(e.currentTarget.value);
              }
              if (e.key === "Escape") {
                setFinding(false);
                term.current?.focus();
              }
            }}
          />
        </div>
      )}
      <div ref={box} className="mx-2.5 my-2 min-h-0 flex-1 overflow-hidden" />
      {over && (
        <div
          className={cn(
            "pointer-events-none absolute left-2 right-2 z-10 truncate rounded-[8px] border border-line-strong bg-surface-2 px-2.5 py-1 text-[11px] text-text-2",
            // Not over what the pointer is at.
            over.low ? "top-2" : "bottom-2",
          )}
        >
          Ctrl click opens <span className="font-mono text-text-1">{over.url}</span>
        </div>
      )}
      {offer && (
        <div role="status" className="flex h-8 shrink-0 items-center gap-2 border-t border-line px-3 text-[12px]">
          <span className="min-w-0 flex-1 truncate text-text-2" title={offer.slice(0, 500)}>
            It wants to copy {offer.length === 1 ? "1 character" : `${offer.length} characters`}.
          </span>
          <Button variant="ghost" size="sm" onClick={() => setOffer(null)}>
            Dismiss
          </Button>
          <Button size="sm" onClick={() => void copy(offer).then(() => setOffer(null))}>
            Copy
          </Button>
        </div>
      )}
      {(state === "lost" || state === "ended" || state === "taken_over") && (
        <div role="status" className="flex h-8 shrink-0 items-center gap-2 border-t border-line px-3 text-[12px]">
          <LiveDot tone={state === "lost" ? "analyzing" : "idle"} />
          {state === "lost" && "Connection lost. Trying again."}
          {state === "ended" && `Ended${code === null ? "" : ` with exit code ${code}`}.`}
          {state === "taken_over" && (
            <>
              Open in another window.
              <Button variant="ghost" size="sm" onClick={() => setRound((n) => n + 1)}>
                Use it here
              </Button>
            </>
          )}
        </div>
      )}
    </div>
  );
}
