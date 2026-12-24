import { Trash2, Upload } from "lucide-react";
import { useRef, useState, useSyncExternalStore } from "react";
import { selectLook } from "@/components/who";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { IconButton } from "@/components/ui/tip";
import { DIRECTOR, SIZES, add, choose, colours, current, isOwn, onLook, read, remove, themes } from "@/lib/theme";

/** A theme file is a page of text; anything larger is something else. */
const LARGEST = 256 * 1024;
const SHOWN = ["red", "yellow", "green", "cyan", "blue", "magenta"] as const;

/** How all terminals look, from one of them. */
export function LookDialog({ onClose }: { onClose: () => void }) {
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="w-[min(460px,92vw)]">
        <DialogTitle>How terminals look</DialogTitle>
        <DialogDescription>For every terminal on this computer, at once.</DialogDescription>
        <LookFields />
      </DialogContent>
    </Dialog>
  );
}

/** The choices, with what they do shown at once. */
export function LookFields() {
  const look = useSyncExternalStore(onLook, current);
  const [error, setError] = useState<string | null>(null);
  const picker = useRef<HTMLInputElement>(null);
  const c = colours(look);
  const all = themes();
  const shown = all.some((t) => t.name === look.theme) ? look.theme : DIRECTOR.name;
  const take = async (f: File) => {
    setError(null);
    try {
      if (f.size > LARGEST) throw new Error("That file is too large to be a theme.");
      add(read(f.name, await f.text()));
    } catch (e) {
      setError((e as Error).message);
    }
  };
  return (
    <div className="flex flex-col gap-3">
      <pre
        aria-hidden
        className="overflow-hidden rounded-[10px] border border-line px-3 py-2.5 font-mono leading-[1.35]"
        style={{ background: c.background, color: c.foreground, fontSize: look.size }}
      >
        {"~/project $ git status\n"}
        {SHOWN.map((h) => (
          <span key={h} style={{ color: c[h] }}>
            {h}{" "}
          </span>
        ))}
      </pre>
      <div className="flex items-end gap-2">
        <label className="min-w-0 flex-1 text-[12px] text-text-2">
          Theme
          <select className={`${selectLook} mt-1 w-full`} value={shown} onChange={(e) => choose({ theme: e.target.value })}>
            {all.map((t) => (
              <option key={t.name}>{t.name}</option>
            ))}
          </select>
        </label>
        {isOwn(shown) && (
          <IconButton label={`Remove ${shown}`} onClick={() => remove(shown)}>
            <Trash2 />
          </IconButton>
        )}
        <input
          ref={picker}
          type="file"
          hidden
          onChange={(e) => {
            const f = e.target.files?.[0];
            e.target.value = "";
            if (f) void take(f);
          }}
        />
        <Button onClick={() => picker.current?.click()}>
          <Upload /> Import
        </Button>
      </div>
      <p className="-mt-1 text-[11px] text-text-3">Import takes a theme file of Ghostty or Warp.</p>
      {error && (
        <div role="alert" className="text-[12px] text-danger">
          {error}
        </div>
      )}
      <label className="text-[12px] text-text-2">
        Text size
        <select
          className={`${selectLook} mt-1 w-full`}
          value={look.size}
          onChange={(e) => choose({ size: Number(e.target.value) })}
        >
          {SIZES.map((n) => (
            <option key={n}>{n}</option>
          ))}
        </select>
      </label>
      <label className="flex items-start gap-2 text-[13px] text-text-1">
        <input
          type="checkbox"
          className="mt-0.5 accent-white"
          checked={look.contrast}
          onChange={(e) => choose({ contrast: e.target.checked })}
        />
        <span>
          Keep text readable
          <span className="block text-[11px] text-text-3">
            Colours too close to what is behind them are made lighter or darker.
          </span>
        </span>
      </label>
    </div>
  );
}
