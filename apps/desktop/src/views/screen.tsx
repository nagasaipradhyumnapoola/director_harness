import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { useEffect, useRef, useState } from "react";
import { LiveDot } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { Client, TerminalInfo } from "@/lib/api";
import { appKey } from "@/lib/keys";
import { type LinkState, TerminalLink } from "@/lib/terminal";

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
}: {
  client: Client;
  project: string;
  terminal: TerminalInfo;
  active: boolean;
  onEnded: () => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const search = useRef<SearchAddon | null>(null);
  const term = useRef<Terminal | null>(null);
  const [state, setState] = useState<LinkState>("connecting");
  const [code, setCode] = useState<number | null>(null);
  const [finding, setFinding] = useState(false);
  const [round, setRound] = useState(0);
  const now = useRef({ active, onEnded });
  useEffect(() => {
    now.current = { active, onEnded };
  }, [active, onEnded]);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    let gone = false;
    let stop = () => {};
    const font = getComputedStyle(document.documentElement).getPropertyValue("--font-mono");
    // Cells are measured once, so the font has to be there first.
    void document.fonts.load('12px "Geist Mono Variable"').finally(() => {
      if (gone) return;
      const t = new Terminal({ fontFamily: font, fontSize: 12, lineHeight: 1.2, scrollback: 10_000, theme: THEME });
      const fit = new FitAddon();
      const find = new SearchAddon();
      t.loadAddon(fit);
      t.loadAddon(find);
      t.open(el);
      term.current = t;
      search.current = find;
      const link = new TerminalLink(client, project, terminal.id, {
        write: (b, done) => t.write(b, done),
        clear: () => t.reset(),
        state: (s, c) => {
          setState(s);
          if (s === "ended") {
            setCode(c ?? null);
            now.current.onEnded();
          }
        },
      });
      t.onData((d) => link.type(d));
      t.onResize(({ cols, rows }) => link.resize(cols, rows));
      t.attachCustomKeyEventHandler((e) => {
        // The app's own shortcuts are not the program's.
        if (appKey(e, true)) return false;
        if (e.type !== "keydown" || !e.ctrlKey || e.altKey) return true;
        const key = e.key.toLowerCase();
        // Left to the browser, which copies the selection and pastes.
        if (key === "v" || (key === "c" && (t.hasSelection() || e.shiftKey))) return false;
        if (key === "f" && e.shiftKey) {
          setFinding(true);
          return false;
        }
        return true;
      });
      let waiting: ReturnType<typeof setTimeout> | undefined;
      const size = () => {
        // Hidden or not laid out yet: there is nothing to fit.
        if (el.clientWidth > 40 && el.clientHeight > 40) fit.fit();
      };
      const watch = new ResizeObserver(() => {
        // A tile being dragged wider would redraw the program each frame.
        clearTimeout(waiting);
        waiting = setTimeout(size, 60);
      });
      watch.observe(el);
      size();
      link.resize(t.cols, t.rows);
      link.open();
      if (now.current.active) t.focus();
      stop = () => {
        clearTimeout(waiting);
        watch.disconnect();
        link.close();
        t.dispose();
      };
    });
    return () => {
      gone = true;
      stop();
      term.current = null;
      search.current = null;
    };
  }, [client, project, terminal.id, round]);

  useEffect(() => {
    if (active && !box.current?.parentElement?.contains(document.activeElement)) term.current?.focus();
  }, [active]);

  return (
    <div className="relative flex h-full flex-col">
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
