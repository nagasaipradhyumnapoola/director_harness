import { Maximize, ZoomIn, ZoomOut } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { IconButton } from "@/components/ui/tip";
import { cn } from "@/lib/utils";

const STEPS = [0.1, 0.25, 0.5, 0.75, 1, 1.5, 2, 3, 4, 6, 8];
/** The next size up or down from `now`. */
const next = (now: number, up: boolean) =>
  up ? (STEPS.find((s) => s > now * 1.01) ?? now) : (STEPS.filter((s) => s < now * 0.99).at(-1) ?? now);

/** A picture, as large as there is room for, or at a chosen size. */
export function Picture({ url, alt, dark = false }: { url: string; alt: string; dark?: boolean }) {
  const box = useRef<HTMLDivElement>(null);
  const [own, setOwn] = useState<{ w: number; h: number } | null>(null);
  const [zoom, setZoom] = useState<number | null>(null);
  const [failed, setFailed] = useState(false);
  const [room, setRoom] = useState({ w: 0, h: 0 });
  useEffect(() => setFailed(false), [url]);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const o = new ResizeObserver(() => setRoom({ w: el.clientWidth - 34, h: el.clientHeight - 34 }));
    o.observe(el);
    return () => o.disconnect();
  }, []);
  const fit = own && own.w && own.h ? Math.min(1, room.w / own.w, room.h / own.h) : 1;
  const size = zoom ?? Math.max(0.02, fit);
  const latest = useRef(size);
  latest.current = size;
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const wheel = (e: WheelEvent) => {
      if (!e.ctrlKey) return;
      e.preventDefault();
      setZoom(Math.min(8, Math.max(0.05, latest.current * (e.deltaY < 0 ? 1.15 : 1 / 1.15))));
    };
    el.addEventListener("wheel", wheel, { passive: false });
    return () => el.removeEventListener("wheel", wheel);
  }, []);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div ref={box} className="flex min-h-0 flex-1 overflow-auto p-4">
        {failed ? (
          <div role="alert" className="text-text-2">
            This picture cannot be shown.
          </div>
        ) : (
          <img
            src={url}
            alt={alt}
            onLoad={(e) => setOwn({ w: e.currentTarget.naturalWidth, h: e.currentTarget.naturalHeight })}
            onError={() => setFailed(true)}
            style={own ? { width: own.w * size, height: own.h * size } : { visibility: "hidden" }}
            className={cn("m-auto max-w-none shrink-0 rounded-[6px]", !dark && "checkered", size >= 3 && "[image-rendering:pixelated]")}
          />
        )}
      </div>
      {own && !failed && (
        <div className="flex h-9 shrink-0 items-center gap-1 border-t border-line pl-3 pr-1.5 text-[11px] text-text-3">
          <span className="flex-1 font-mono">
            {own.w} × {own.h}
          </span>
          <IconButton label="Smaller" side="top" disabled={size <= STEPS[0]!} onClick={() => setZoom(next(size, false))}>
            <ZoomOut />
          </IconButton>
          <span className="w-10 text-center font-mono">{Math.round(size * 100)}%</span>
          <IconButton label="Larger" side="top" disabled={size >= 8} onClick={() => setZoom(next(size, true))}>
            <ZoomIn />
          </IconButton>
          <IconButton label="Fit the window" side="top" disabled={zoom === null} onClick={() => setZoom(null)}>
            <Maximize />
          </IconButton>
        </div>
      )}
    </div>
  );
}
