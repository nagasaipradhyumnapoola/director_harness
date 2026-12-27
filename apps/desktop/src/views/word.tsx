import { X } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { LiveDot } from "@/components/glyph";
import { IconButton } from "@/components/ui/tip";
import type { InboxEntry } from "@/lib/api";
import { cn } from "@/lib/utils";
import { TONE } from "@/views/inbox";

/** As many as can be read at once. */
const MOST = 3;
const STAYS = 8000;

/** What is new while the user looks at something else in the app: outside of
 *  it the system says so. The inbox keeps it either way. */
export function useWords() {
  const [words, setWords] = useState<InboxEntry[]>([]);
  const say = useCallback((e: InboxEntry) => setWords((w) => [...w.filter((x) => x.of !== e.of || !e.of), e].slice(-MOST)), []);
  const drop = useCallback((id: string) => setWords((w) => w.filter((x) => x.id !== id)), []);
  return { words, say, drop };
}

function Word({ entry: e, onOpen, onDrop }: { entry: InboxEntry; onOpen: () => void; onDrop: () => void }) {
  const [held, setHeld] = useState(false);
  useEffect(() => {
    if (held) return;
    const t = setTimeout(onDrop, STAYS);
    return () => clearTimeout(t);
  }, [held, onDrop]);
  return (
    <div
      onPointerEnter={() => setHeld(true)}
      onPointerLeave={() => setHeld(false)}
      onFocus={() => setHeld(true)}
      onBlur={() => setHeld(false)}
      className={cn(
        "flex w-80 max-w-full items-start gap-1 rounded-[12px] border bg-surface-2 p-1 shadow-xl",
        e.kind === "needs_you" ? "border-warning/40" : "border-line",
      )}
    >
      <button
        type="button"
        onClick={onOpen}
        className="flex min-w-0 flex-1 items-start gap-2.5 rounded-[9px] px-2.5 py-2 text-left outline-none hover:bg-surface-3 focus-visible:ring-2 focus-visible:ring-info/60"
      >
        <LiveDot tone={TONE[e.kind]} className="mt-1.5" />
        <span className="min-w-0 flex-1">
          <span className="block truncate text-[13px] font-medium text-text-1">{e.title}</span>
          {e.detail && <span className="line-clamp-2 text-[12px] text-text-2">{e.detail}</span>}
          <span className="block truncate text-[11px] text-text-3">{e.project_name}</span>
        </span>
      </button>
      <IconButton label="Dismiss" onClick={onDrop}>
        <X />
      </IconButton>
    </div>
  );
}

export function Words({
  words,
  onOpen,
  onDrop,
}: {
  words: InboxEntry[];
  onOpen: (e: InboxEntry) => void;
  onDrop: (id: string) => void;
}) {
  return (
    <div role="status" aria-live="polite" className="fixed bottom-3 right-3 z-40 flex max-w-[calc(100vw-1.5rem)] flex-col gap-2">
      {words.map((e) => (
        <One key={e.id} entry={e} onOpen={onOpen} onDrop={onDrop} />
      ))}
    </div>
  );
}

function One({
  entry,
  onOpen,
  onDrop,
}: {
  entry: InboxEntry;
  onOpen: (e: InboxEntry) => void;
  onDrop: (id: string) => void;
}) {
  const drop = useCallback(() => onDrop(entry.id), [onDrop, entry.id]);
  return (
    <Word
      entry={entry}
      onDrop={drop}
      onOpen={() => {
        drop();
        onOpen(entry);
      }}
    />
  );
}
