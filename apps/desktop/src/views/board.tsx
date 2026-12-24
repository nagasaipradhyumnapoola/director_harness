import { useState } from "react";
import { type Card, beside, laid } from "@/lib/board";
import { cn } from "@/lib/utils";

/** Cards in columns: dragged, or moved with Alt and an arrow key. */
export function Board<T extends Card>({
  columns,
  cards,
  open,
  onOpen,
  onMove,
}: {
  columns: string[];
  cards: T[];
  open?: string;
  onOpen: (c: T) => void;
  onMove: (c: T, to: string) => void;
}) {
  const [held, setHeld] = useState<T | null>(null);
  const [over, setOver] = useState<string | null>(null);
  const drop = (to: string) => {
    if (held && held.column !== to) onMove(held, to);
    setHeld(null);
    setOver(null);
  };
  return (
    <div className="flex h-full min-h-0 gap-2 overflow-x-auto pb-1">
      {laid(columns, cards).map((c) => (
        <section
          key={c.name}
          aria-label={c.name || "No state"}
          onDragOver={(e) => {
            if (!held || !columns.includes(c.name)) return;
            e.preventDefault();
            setOver(c.name);
          }}
          onDragLeave={(e) => !e.currentTarget.contains(e.relatedTarget as Node | null) && setOver(null)}
          onDrop={(e) => {
            e.preventDefault();
            drop(c.name);
          }}
          className={cn(
            "flex min-h-0 shrink-0 flex-col rounded-[12px] border border-transparent bg-surface-1",
            // An empty one is only a place to put something.
            c.cards.length ? "w-60" : "w-32",
            over === c.name && held?.column !== c.name && "border-info/60",
          )}
        >
          <h3 className="flex shrink-0 gap-2 px-3 pb-1 pt-2.5 text-[12px] font-medium text-text-2">
            <span className="truncate">{c.name || "No state"}</span>
            <span className="text-text-3">{c.cards.length}</span>
          </h3>
          <div className="flex min-h-0 flex-1 flex-col gap-1.5 overflow-y-auto p-2">
            {c.cards.map((x) => (
              <button
                key={x.id}
                type="button"
                draggable
                aria-keyshortcuts="Alt+ArrowLeft Alt+ArrowRight"
                onDragStart={(e) => {
                  e.dataTransfer.effectAllowed = "move";
                  e.dataTransfer.setData("text/plain", x.title);
                  setHeld(x);
                }}
                onDragEnd={() => {
                  setHeld(null);
                  setOver(null);
                }}
                onClick={() => onOpen(x)}
                onKeyDown={(e) => {
                  const step = e.key === "ArrowLeft" ? -1 : e.key === "ArrowRight" ? 1 : 0;
                  const to = e.altKey && step ? beside(columns, x.column, step) : null;
                  if (!to) return;
                  e.preventDefault();
                  onMove(x, to);
                }}
                className={cn(
                  "shrink-0 cursor-grab rounded-[10px] border border-line bg-surface-2 px-2.5 py-2 text-left outline-none hover:bg-surface-3 focus-visible:ring-2 focus-visible:ring-info/60",
                  open === x.id && "border-line-strong bg-surface-3",
                  held?.id === x.id && "opacity-40",
                )}
              >
                <span className="line-clamp-3 text-[13px] text-text-1">{x.title}</span>
                {x.about && <span className="mt-1 block truncate text-[11px] text-text-3">{x.about}</span>}
              </button>
            ))}
          </div>
        </section>
      ))}
    </div>
  );
}
