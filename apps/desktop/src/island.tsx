import { ArrowUpRight } from "lucide-react";
import { StrictMode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Client, type Island, connect } from "@/lib/api";
import {
  ISLAND_MODE_KEY,
  type IslandMode,
  type Tone,
  ago,
  bucketLook,
  islandLines,
  islandShape,
  readIslandMode,
  stateLook,
  toneColor,
} from "@/lib/format";
import { cn } from "@/lib/utils";
import "./styles.css";

// The status island (ADR-009): its own always-on-top window, a black
// capsule pinned to the top centre of the screen like a notch.

const isTauri = "__TAURI_INTERNALS__" in window;

async function invoke(cmd: string, args?: Record<string, unknown>) {
  if (!isTauri) return;
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke(cmd, args);
}

function IslandApp() {
  const [snap, setSnap] = useState<Island | null>(null);
  const [mode, setMode] = useState<IslandMode>(() => readIslandMode(localStorage.getItem(ISLAND_MODE_KEY)));
  const [open, setOpen] = useState(false);
  const [doneSince, setDoneSince] = useState<number | null>(null);
  const [now, setNow] = useState(Date.now());
  const doneKey = useRef<string | null>(null);
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let stop = () => {};
    connect()
      .then((c) => {
        if (c) stop = new Client(c).stream(null, { status: setSnap });
      })
      .catch(() => {});
    const onStorage = (e: StorageEvent) => {
      if (e.key === ISLAND_MODE_KEY) setMode(readIslandMode(e.newValue));
    };
    window.addEventListener("storage", onStorage);
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => {
      stop();
      window.removeEventListener("storage", onStorage);
      clearInterval(t);
    };
  }, []);

  // A new finished task restarts the done timer.
  useEffect(() => {
    const top = snap?.top;
    const key = top?.bucket === "done" ? `${top.task_id}@${top.updated_at}` : null;
    if (key !== doneKey.current) {
      doneKey.current = key;
      setDoneSince(key ? Date.now() : null);
    }
  }, [snap]);

  const shape = islandShape(snap, mode, doneSince, now);
  const visible = shape !== "hidden";

  // The window hugs the capsule; the Rust side keeps it centred.
  useLayoutEffect(() => {
    if (!visible) {
      void invoke("island_fit", { width: 0, height: 0 });
      return;
    }
    const el = box.current;
    if (!el) return;
    const fit = () => {
      const r = el.getBoundingClientRect();
      void invoke("island_fit", { width: Math.ceil(r.width) + 48, height: Math.ceil(r.height) + 24 });
    };
    fit();
    const ro = new ResizeObserver(fit);
    ro.observe(el);
    return () => ro.disconnect();
  }, [visible, open, shape]);

  if (!visible || !snap) return null;
  const { tone, line1, line2 } = islandLines(snap);
  const shown: Tone =
    shape === "needs" ? "warning" : shape === "problem" ? "danger" : shape === "done" ? "success" : shape === "idle" ? "idle" : tone;

  return (
    <div className="flex justify-center">
      <div
        ref={box}
        onMouseEnter={() => setOpen(true)}
        onMouseLeave={() => setOpen(false)}
        className={cn(
          "island relative mt-0 rounded-b-[22px] bg-black text-text-1 shadow-[var(--shadow-float)] transition-[width,padding] duration-200 ease-out",
          shape === "idle" && !open ? "px-4 py-2" : "px-5 py-3",
          shape === "needs" && "animate-[breathe_2.4s_ease-in-out_infinite]",
        )}
        style={{ maxWidth: 420, minWidth: shape === "idle" && !open ? 72 : 260 }}
      >
        <Shoulders />
        {shape === "idle" && !open ? (
          <div className="flex items-center justify-center gap-2">
            <PixelGlyph tone="idle" size={12} />
            {snap.working > 0 && <span className="text-[12px] text-text-2">{snap.working}</span>}
          </div>
        ) : (
          <div>
            {line1 && <div className="truncate font-mono text-[11px] text-text-3">{line1}</div>}
            <div className="mt-0.5 flex items-center gap-2">
              {shape === "done" ? <LiveDot tone="success" /> : <PixelGlyph tone={shown} size={13} />}
              <span className="text-[13px] font-medium" style={{ color: shape === "working" ? undefined : toneColor[shown] }}>
                {shape === "idle" ? "Nothing running" : line2}
              </span>
              <span className="ml-auto flex items-center gap-2 text-[11px] text-text-3">
                {snap.needs_you > 0 && <Count n={snap.needs_you} tone="warning" />}
                {snap.problems > 0 && <Count n={snap.problems} tone="danger" />}
                {snap.working > 0 && <Count n={snap.working} tone="thinking" />}
              </span>
            </div>
            {(shape === "needs" || shape === "problem") && (
              <div className="mt-2 flex gap-2">
                <button
                  className="h-7 rounded-full bg-text-1 px-3 text-[12px] font-medium text-bg hover:bg-white"
                  onClick={() => void invoke("show_main")}
                >
                  {shape === "needs" ? "Review" : "Open"}
                </button>
              </div>
            )}
            {open && snap.items.length > 0 && (
              <div className="mt-3 border-t border-line pt-2">
                {snap.items.slice(0, 6).map((i) => {
                  const look = i.bucket === "working" ? stateLook(i.state) : bucketLook(i.bucket);
                  const t = "tone" in look ? look.tone : "idle";
                  return (
                    <button
                      key={`${i.project}/${i.task_id}`}
                      onClick={() => void invoke("show_main")}
                      className="flex w-full items-center gap-2.5 rounded-[8px] px-1.5 py-1.5 text-left hover:bg-surface-3"
                    >
                      <PixelGlyph tone={t} size={11} />
                      <span className="min-w-0 flex-1">
                        <span className="line-clamp-1 text-[12px] text-text-1">{i.objective}</span>
                        <span className="font-mono text-[11px] text-text-3">
                          {i.project} · {ago(i.updated_at)}
                        </span>
                      </span>
                      <ArrowUpRight className="size-3.5 text-text-3" />
                    </button>
                  );
                })}
                <ModeSwitch
                  mode={mode}
                  onChange={(m) => {
                    localStorage.setItem(ISLAND_MODE_KEY, m);
                    setMode(m);
                  }}
                />
              </div>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

/** The concave corners that fuse the capsule to the top edge. */
function Shoulders() {
  const curve = "radial-gradient(circle at 0 100%, transparent 11px, black 11.5px)";
  return (
    <>
      <span aria-hidden className="absolute -left-3 top-0 size-3" style={{ background: curve, transform: "scaleX(-1)" }} />
      <span aria-hidden className="absolute -right-3 top-0 size-3" style={{ background: curve }} />
    </>
  );
}

function Count({ n, tone }: { n: number; tone: Tone }) {
  return (
    <span className="flex items-center gap-1 tabular-nums">
      <LiveDot tone={tone} />
      {n}
    </span>
  );
}

function ModeSwitch({ mode, onChange }: { mode: IslandMode; onChange: (m: IslandMode) => void }) {
  const opts: [IslandMode, string][] = [
    ["always", "Always"],
    ["needs", "When needed"],
    ["off", "Off"],
  ];
  return (
    <div className="mt-2 flex rounded-full bg-surface-1 p-0.5 text-[11px]">
      {opts.map(([m, label]) => (
        <button
          key={m}
          onClick={() => onChange(m)}
          className={cn(
            "flex-1 rounded-full px-2 py-1 text-text-3",
            mode === m && "bg-surface-3 text-text-1",
          )}
        >
          {label}
        </button>
      ))}
    </div>
  );
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <IslandApp />
  </StrictMode>,
);
