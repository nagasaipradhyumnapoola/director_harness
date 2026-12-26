import { FitAddon } from "@xterm/addon-fit";
import { ImageAddon } from "@xterm/addon-image";
import { SearchAddon } from "@xterm/addon-search";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { Bot, ClipboardPaste, Copy, MessageSquare, Palette, RotateCcw, Search } from "lucide-react";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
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
import { openLink } from "@/lib/app";
import { GUESS } from "@/lib/choice";
import { Guess, type View } from "@/lib/guess";
import { Keyboard, keysOf, lineKey } from "@/lib/keyboard";
import { appKey } from "@/lib/keys";
import { type LinkState, TerminalLink, copied, filesIn, quoted } from "@/lib/terminal";
import { CONTRAST, colours, current, onLook } from "@/lib/theme";
import { cn } from "@/lib/utils";
import { LookDialog } from "@/views/look";

/** Shows what is typed over the terminal until its machine has said it too. */
function guessing(t: Terminal, el: HTMLElement) {
  const guess = new Guess();
  const layer = document.createElement("div");
  layer.ariaHidden = "true";
  Object.assign(layer.style, { position: "absolute", left: "0", top: "0", pointerEvents: "none" });
  let hidden = false;
  const cursor = (shows: boolean) => (p: (number | number[])[]) => {
    if (p.includes(25)) hidden = !shows;
    return false;
  };
  t.parser.registerCsiHandler({ prefix: "?", final: "h" }, cursor(true));
  t.parser.registerCsiHandler({ prefix: "?", final: "l" }, cursor(false));
  const view = (): View => {
    const b = t.buffer.active;
    return {
      cols: t.cols,
      cursor: { x: b.cursorX, y: b.baseY + b.cursorY },
      hidden,
      full: b.type === "alternate",
      cell: ({ x, y }) => b.getLine(y)?.getCell(x)?.getChars() ?? "",
    };
  };
  let later: ReturnType<typeof setTimeout> | undefined;
  const show = () => {
    clearTimeout(later);
    const all = guess.shown(GUESS.now(), performance.now());
    const screen = el.querySelector<HTMLElement>(".xterm-screen");
    if (!all.length || !screen) return layer.replaceChildren();
    if (layer.parentElement !== screen) screen.append(layer);
    const wide = screen.clientWidth / t.cols;
    const high = screen.clientHeight / t.rows;
    const { foreground, background } = t.options.theme ?? {};
    layer.replaceChildren(
      ...all.map((p) => {
        const s = document.createElement("span");
        s.textContent = p.char;
        s.dataset.guess = "";
        Object.assign(s.style, {
          position: "absolute",
          left: `${p.x * wide}px`,
          top: `${(p.y - t.buffer.active.viewportY) * high}px`,
          width: `${wide}px`,
          height: `${high}px`,
          lineHeight: `${high}px`,
          whiteSpace: "pre",
          textDecoration: "underline",
          fontFamily: t.options.fontFamily,
          fontSize: `${t.options.fontSize}px`,
          color: foreground,
          background,
        });
        return s;
      }),
    );
    // One that never comes true goes away by itself.
    later = setTimeout(show, 3100);
  };
  const scrolled = t.onScroll(show);
  return {
    typed: (text: string) => {
      guess.typed(text, view(), performance.now());
      show();
    },
    drawn: () => {
      guess.drawn(view(), performance.now());
      show();
    },
    clear: () => {
      hidden = false;
      guess.clear();
      show();
    },
    close: () => {
      clearTimeout(later);
      scrolled.dispose();
      layer.remove();
    },
  };
}

/** A terminal of the server on screen. The keyboard is only its own while
 *  it is the active one. */
export default function Screen({
  client,
  project,
  terminal,
  active,
  onEnded,
  onWake,
  onRestart,
  onAsk,
  onGive,
  onFail,
}: {
  client: Client;
  project: string;
  terminal: TerminalInfo;
  active: boolean;
  onEnded: () => void;
  /** Has an agent that sleeps go on, on a screen of this size. */
  onWake?: (size: { cols: number; rows: number }) => Promise<unknown>;
  /** The same for one that ended by itself. */
  onRestart?: (size: { cols: number; rows: number }) => Promise<unknown>;
  /** Takes a part of it to the Advisor. */
  onAsk: (text: string) => void;
  /** Takes a part of it to a new agent. */
  onGive: (text: string) => void;
  onFail: (e: Error) => void;
}) {
  const { host, kind } = terminal;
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
  /** What a program copied just now: never without a word. */
  const [done, setCopied] = useState<string | null>(null);
  useEffect(() => {
    if (done === null) return;
    const t = setTimeout(() => setCopied(null), 5000);
    return () => clearTimeout(t);
  }, [done]);
  const [menu, setMenu] = useState<{ x: number; y: number; text: string } | null>(null);
  const [shown, setShown] = useState(false);
  /** Files are held over it. */
  const [held, setHeld] = useState(false);
  const [sending, setSending] = useState(false);
  const [looking, setLooking] = useState(false);
  const look = useSyncExternalStore(onLook, current);
  const keyboard = useRef<Keyboard | null>(null);
  const [waking, setWaking] = useState(false);
  const wake = () => {
    const t = term.current;
    const again = terminal.asleep ? onWake : onRestart;
    if (!again || !t || waking) return;
    setWaking(true);
    void again({ cols: t.cols, rows: t.rows })
      .catch(onFail)
      .finally(() => setWaking(false));
  };
  const now = useRef({ active, onEnded, onFail, wake });
  const asleep = useRef(false);
  useEffect(() => {
    now.current = { active, onEnded, onFail, wake };
    asleep.current = !!terminal.asleep;
  });

  /** Keeps the files where the program can read them and types their paths.
   *  Enter stays with the user. */
  const take = useRef(async (_: File[]) => {});
  useEffect(() => {
    take.current = async (files) => {
      setSending(true);
      try {
        for (const f of files) {
          const text = await client.dropOn(project, terminal.id, f, f.name || "picture.png");
          term.current?.paste(`${text} `);
        }
        term.current?.focus();
      } catch (e) {
        onFail(e as Error);
      } finally {
        setSending(false);
      }
    };
  }, [client, project, terminal.id, onFail]);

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
        if ((e.ctrlKey || e.metaKey) && /^https?:/i.test(url)) 
          void openLink(client, url, { place: terminal.place, machine: host }).catch(now.current.onFail);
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
        fontSize: current().size,
        minimumContrastRatio: current().contrast ? CONTRAST : 1,
        lineHeight: 1.2,
        scrollback: 10_000,
        theme: colours(current()),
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
      // On this computer the answer is there before anybody sees the guess.
      const guess = host ? guessing(t, el) : null;
      const link = new TerminalLink(client, project, terminal.id, {
        write: (b, done) =>
          t.write(b, () => {
            done();
            guess?.drawn();
          }),
        clear: () => {
          t.reset();
          keys.reset();
          guess?.clear();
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
      const on = keysOf({ host, kind });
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
          navigator.clipboard.writeText(text).then(
            () => setCopied(text),
            () => setOffer(text),
          );
        else setOffer(text);
        return true;
      });
      t.onData((d) => {
        if (link.live) guess?.typed(d);
        link.type(d);
        if (asleep.current) now.current.wake();
      });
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
        // A program that draws the whole screen has its own use for them.
        const edits = t.buffer.active.type === "normal" && !keys.flags;
        const send = (edits ? lineKey(e, on) : null) ?? keys.key(e);
        if (send === null) return true;
        e.preventDefault();
        guess?.typed(send);
        link.type(send);
        return false;
      });
      let waiting: ReturnType<typeof setTimeout> | undefined;
      let opened = false;
      let away = false;
      // Hidden or not laid out yet: there is nothing to fit.
      const small = () => el.clientWidth <= 40 || el.clientHeight <= 40;
      const size = () => {
        if (small()) return;
        fit.fit();
        if (opened) return;
        // Only now: pictures drawn before anything has a size are lost.
        opened = true;
        link.resize(t.cols, t.rows);
        link.open();
      };
      const watch = new ResizeObserver(() => {
        // What was drawn in the moment it was hidden found letters without a
        // width, and stands spread out until it is drawn again.
        if (small()) away = true;
        else if (away) {
          away = false;
          t.refresh(0, t.rows - 1);
        }
        // A tile being dragged wider would redraw the program each frame.
        clearTimeout(waiting);
        waiting = setTimeout(size, 60);
      });
      watch.observe(el);
      const unlook = onLook(() => {
        const l = current();
        t.options.theme = colours(l);
        t.options.fontSize = l.size;
        t.options.minimumContrastRatio = l.contrast ? CONTRAST : 1;
        size();
      });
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
      const paste = (e: ClipboardEvent) => {
        const files = filesIn(e.clipboardData);
        if (!files.length) return;
        e.preventDefault();
        e.stopPropagation();
        void take.current(files);
      };
      el.addEventListener("paste", paste, true);
      stop = () => {
        clearTimeout(waiting);
        watch.disconnect();
        unlook();
        el.removeEventListener("contextmenu", right, true);
        el.removeEventListener("paste", paste, true);
        link.close();
        guess?.close();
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
  }, [client, project, terminal.id, terminal.woken, host, kind, round]);

  useEffect(() => {
    if (active && !box.current?.parentElement?.contains(document.activeElement)) term.current?.focus();
  }, [active]);

  const copy = (text: string) => navigator.clipboard.writeText(text).catch(onFail);
  const picked = menu?.text.trim() ? menu.text : null;
  return (
    <div
      className="relative flex h-full flex-col"
      onDragOver={(e) => {
        if (state !== "open" || !e.dataTransfer.types.includes("Files")) return;
        e.preventDefault();
        setHeld(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setHeld(false);
      }}
      onDrop={(e) => {
        setHeld(false);
        if (state !== "open" || !e.dataTransfer.types.includes("Files")) return;
        e.preventDefault();
        const files = filesIn(e.dataTransfer);
        if (files.length) void take.current(files);
        else onFail(new Error("A folder cannot be dropped here. Drop files."));
      }}
    >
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
          <DropdownMenuItem onSelect={() => setLooking(true)}>
            <Palette /> How terminals look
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
      {looking && <LookDialog onClose={() => setLooking(false)} />}
      <div className="flex min-h-0 flex-1 flex-col" style={{ background: colours(look).background }}>
        <div ref={box} className="mx-2.5 my-2 min-h-0 flex-1 overflow-hidden" />
      </div>
      {(held || sending) && (
        <div
          role="status"
          className="pointer-events-none absolute inset-2 z-10 grid place-items-center rounded-[10px] border border-dashed border-line-strong bg-surface-1/85 text-[12px] text-text-1"
        >
          {sending ? "Copying" : "Drop to give it the file's path"}
        </div>
      )}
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
      {done && !offer && (
        <div role="status" className="flex h-8 shrink-0 items-center gap-2 border-t border-line px-3 text-[12px]">
          <span className="min-w-0 flex-1 truncate text-text-2" title={done.slice(0, 500)}>
            It copied: <span className="font-mono text-text-1">{done.slice(0, 200)}</span>
          </span>
        </div>
      )}
      {offer && (
        <div role="status" className="flex h-8 shrink-0 items-center gap-2 border-t border-line px-3 text-[12px]">
          <span className="min-w-0 flex-1 truncate text-text-2" title={offer.slice(0, 500)}>
            It wants to copy: <span className="font-mono text-text-1">{offer.slice(0, 200)}</span>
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
          {terminal.asleep && (
            <>
              {waking ? "Waking up." : "Asleep. Any key wakes it where it was."}
              <Button variant="ghost" size="sm" className="ml-auto" disabled={waking} onClick={wake}>
                Wake
              </Button>
            </>
          )}
          {state === "lost" && "Connection lost. Trying again."}
          {state === "ended" && !terminal.asleep && (
            <>
              {waking ? "Starting again." : `Ended${code === null ? "" : ` with exit code ${code}`}.`}
              {onRestart && (
                <Button variant="ghost" size="sm" className="ml-auto" disabled={waking} onClick={wake}>
                  Start it again
                </Button>
              )}
            </>
          )}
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
