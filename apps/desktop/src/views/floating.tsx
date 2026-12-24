import { LayoutGrid, Minus, X } from "lucide-react";
import { Suspense, lazy, useEffect, useRef, useState } from "react";
import { LiveDot } from "@/components/glyph";
import { IconButton } from "@/components/ui/tip";
import type { Client, TerminalInfo } from "@/lib/api";
import { type Box, FLOATING_KEY, inside, readBox } from "@/lib/floating";
import { shortcut } from "@/lib/keys";
import { cn } from "@/lib/utils";

const Screen = lazy(() => import("@/views/screen"));

/** One shell of the project over whatever else is shown (row O-C06). It is
 *  not in the grid meanwhile: a terminal is shown in one place. */
export function Floating({
  client,
  project,
  terminal,
  shown,
  onHide,
  onDock,
  onClose,
  onEnded,
  onAsk,
  onGive,
  onFail,
}: {
  client: Client;
  project: string;
  terminal: TerminalInfo;
  shown: boolean;
  onHide: () => void;
  onDock: () => void;
  onClose: () => void;
  onEnded: () => void;
  onAsk: (text: string) => void;
  onGive: (text: string) => void;
  onFail: (e: Error) => void;
}) {
  const [box, setBox] = useState<Box>(() => readBox(localStorage.getItem(FLOATING_KEY)));
  const [win, setWin] = useState({ width: window.innerWidth, height: window.innerHeight });
  const [here, setHere] = useState(true);
  const el = useRef<HTMLElement>(null);
  useEffect(() => {
    const size = () => setWin({ width: window.innerWidth, height: window.innerHeight });
    window.addEventListener("resize", size);
    return () => window.removeEventListener("resize", size);
  }, []);
  useEffect(() => localStorage.setItem(FLOATING_KEY, JSON.stringify(box)), [box]);
  useEffect(() => {
    if (shown) setHere(true);
  }, [shown]);
  const at = inside(box, win);

  /** Follows the pointer: the top moves it, the corner sizes it. */
  const drag = (e: React.PointerEvent, to: (dx: number, dy: number) => Box) => {
    if (e.button !== 0 || (e.target as HTMLElement).closest("button")) return;
    e.preventDefault();
    const from = { x: e.clientX, y: e.clientY };
    const go = (m: PointerEvent) => setBox(inside(to(m.clientX - from.x, m.clientY - from.y), win));
    const end = () => {
      window.removeEventListener("pointermove", go);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
    };
    window.addEventListener("pointermove", go);
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
  };
  const byKey = (e: React.KeyboardEvent) => {
    const way = { ArrowLeft: [-24, 0], ArrowRight: [24, 0], ArrowUp: [0, -24], ArrowDown: [0, 24] }[e.key];
    if (!way) return;
    e.preventDefault();
    const [dx = 0, dy = 0] = way;
    setBox(inside({ ...at, width: at.width + dx, height: at.height + dy }, win));
  };

  return (
    <section
      ref={el}
      aria-label={`Floating terminal: ${terminal.title}`}
      onFocusCapture={() => setHere(true)}
      onBlurCapture={(e) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setHere(false)}
      className={cn(
        "fixed z-30 flex flex-col overflow-hidden rounded-[12px] border border-line-strong bg-surface-1 shadow-[var(--shadow-float)]",
        !shown && "hidden",
      )}
      style={{ left: at.x, top: at.y, width: at.width, height: at.height }}
    >
      <header
        onPointerDown={(e) => drag(e, (dx, dy) => ({ ...at, x: at.x + dx, y: at.y + dy }))}
        className="flex h-9 shrink-0 cursor-grab touch-none select-none items-center gap-2 border-b border-line pl-3 pr-1 active:cursor-grabbing"
      >
        <LiveDot tone={terminal.running ? "success" : "idle"} />
        <span className="min-w-0 flex-1 truncate text-[13px] font-medium text-text-1">{terminal.title}</span>
        <IconButton label="Put it in the grid" onClick={onDock}>
          <LayoutGrid />
        </IconButton>
        <IconButton label="Hide it" keys={shortcut("float")} onClick={onHide}>
          <Minus />
        </IconButton>
        <IconButton label={terminal.running ? "End it and close" : "Close"} onClick={onClose}>
          <X />
        </IconButton>
      </header>
      <div className="min-h-0 flex-1">
        <Suspense fallback={null}>
          <Screen
            client={client}
            project={project}
            terminal={terminal}
            active={shown && here}
            onEnded={onEnded}
            onAsk={onAsk}
            onGive={onGive}
            onFail={onFail}
          />
        </Suspense>
      </div>
      <div
        role="separator"
        tabIndex={0}
        aria-label="Size of the floating terminal"
        onKeyDown={byKey}
        onPointerDown={(e) => drag(e, (dx, dy) => ({ ...at, width: at.width + dx, height: at.height + dy }))}
        className="absolute bottom-0 right-0 size-4 cursor-nwse-resize touch-none rounded-tl-[6px] outline-none hover:bg-surface-3 focus-visible:ring-2 focus-visible:ring-info/60"
      />
    </section>
  );
}
