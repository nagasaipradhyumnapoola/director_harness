import { createContext, useContext, useId, useRef, useState } from "react";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";

/** What a dialog asked for can go on without it. It is away meanwhile, and
 *  comes back as it was left, with the error, when that failed. */
export const Errand = createContext<{ away: boolean; error: string | null }>({ away: false, error: null });

/** A dialog that is a form: its fields, one action and Cancel. */
export function Shell(p: {
  title: string;
  text: string;
  error?: string | null;
  action: string;
  /** What leaves the dialog: "Cancel" unless each action is done at once. */
  leave?: string;
  danger?: boolean;
  busy?: boolean;
  disabled?: boolean;
  /** What would end it by mistake does not: a click beside it, as whenever
   *  something was typed, and with "all" Escape as well. */
  keep?: "beside" | "all" | false;
  onAction: () => void;
  onClose: () => void;
  children?: React.ReactNode;
}) {
  const typed = useRef(false);
  const errand = useContext(Errand);
  const error = p.error ?? errand.error;
  return (
    <Dialog open={!errand.away} onOpenChange={(o) => !o && !p.busy && p.onClose()}>
      <DialogContent
        onInteractOutside={(e) => (p.keep || typed.current) && e.preventDefault()}
        onEscapeKeyDown={(e) => p.keep === "all" && e.preventDefault()}
      >
        <DialogTitle>{p.title}</DialogTitle>
        <DialogDescription>{p.text}</DialogDescription>
        <form
          className="flex min-h-0 flex-col gap-3"
          onInput={() => {
            typed.current = true;
          }}
          onSubmit={(e) => {
            e.preventDefault();
            if (!p.busy && !p.disabled) p.onAction();
          }}
        >
          <div className="-mx-1 flex min-h-0 flex-col gap-3 overflow-y-auto px-1 py-0.5">{p.children}</div>
          {error && (
            <div role="alert" className="max-h-32 shrink-0 overflow-y-auto whitespace-pre-wrap break-words text-[12px] text-danger">
              {error}
            </div>
          )}
          <div className="flex items-center justify-end gap-2">
            {p.busy && <PixelGlyph tone="shipping" size={12} />}
            <Button type="button" variant="ghost" onClick={p.onClose} disabled={p.busy}>
              {p.leave ?? "Cancel"}
            </Button>
            <Button type="submit" variant={p.danger ? "danger" : "default"} disabled={p.busy || p.disabled}>
              {p.action}
            </Button>
          </div>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export function Field({
  label,
  hint,
  ...input
}: { label: string; hint?: string } & React.ComponentProps<typeof Input>) {
  const id = useId();
  return (
    <div>
      <label htmlFor={id} className="text-[12px] text-text-2">
        {label}
      </label>
      <Input
        id={id}
        autoComplete="off"
        spellCheck={false}
        {...input}
        className={cn("mt-1 font-mono text-[12px]", input.className)}
      />
      {hint && <div className="mt-1 text-[11px] text-text-3">{hint}</div>}
    </div>
  );
}

/** Several commands or paths, one a line. */
export function Lines({
  label,
  hint,
  value,
  onChange,
  placeholder,
  rows = 2,
}: {
  label: string;
  hint?: string;
  value: string;
  onChange: (v: string) => void;
  placeholder?: string;
  rows?: number;
}) {
  const id = useId();
  return (
    <div>
      <label htmlFor={id} className="text-[12px] text-text-2">
        {label}
      </label>
      <textarea
        id={id}
        rows={rows}
        value={value}
        placeholder={placeholder}
        spellCheck={false}
        onChange={(e) => onChange(e.target.value)}
        className="mt-1 block w-full resize-y rounded-[8px] border border-line bg-surface-3 px-2.5 py-1.5 font-mono text-[12px] text-text-1 outline-none placeholder:text-text-3 focus:border-line-strong"
      />
      {hint && <div className="mt-1 text-[11px] text-text-3">{hint}</div>}
    </div>
  );
}

export function linesOf(text: string): string[] {
  return text
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
}

export function Segments<T extends string>({
  value,
  onChange,
  options,
  label,
}: {
  value: T;
  onChange: (v: T) => void;
  options: [T, string][];
  label: string;
}) {
  return (
    <div role="radiogroup" aria-label={label} className="flex w-fit shrink-0 gap-1 rounded-full bg-surface-1 p-1">
      {options.map(([v, text]) => (
        <button
          key={v}
          type="button"
          role="radio"
          aria-checked={v === value}
          onClick={() => onChange(v)}
          className={cn(
            "h-7 rounded-full px-3 text-[12px] text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
            v === value && "bg-surface-3 text-text-1",
          )}
        >
          {text}
        </button>
      ))}
    </div>
  );
}

/** Runs one request of a dialog, keeping it open with the error when it
 *  fails. `run` says whether it worked. */
export function useRequest() {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = async (f: () => Promise<void>): Promise<boolean> => {
    setBusy(true);
    setError(null);
    try {
      await f();
      return true;
    } catch (e) {
      setError((e as Error).message);
      return false;
    } finally {
      setBusy(false);
    }
  };
  return { busy, error, run, clear: () => setError(null) };
}
