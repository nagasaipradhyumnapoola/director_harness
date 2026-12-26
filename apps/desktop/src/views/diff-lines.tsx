import { MessageSquarePlus } from "lucide-react";
import { Fragment, useState } from "react";
import { useRequest } from "@/components/form";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/input";
import type { DiffLine, FileDiff } from "@/lib/review";
import { cn } from "@/lib/utils";

/** The changed lines of one file, with what is said about them. */
export function DiffLines({
  file,
  canComment,
  onComment,
  under,
}: {
  file: FileDiff;
  /** Whether something can be said about this line. */
  canComment?: (l: DiffLine) => boolean;
  onComment?: (l: DiffLine, body: string) => Promise<void> | void;
  /** What stands under a line. */
  under?: (l: DiffLine) => React.ReactNode;
}) {
  const [writing, setWriting] = useState<string | null>(null);
  if (file.binary) return <div className="p-4 text-text-3">Not a text file.</div>;
  if (!file.hunks.length) return <div className="p-4 text-text-3">No lines changed.</div>;
  return (
    <>
      {file.hunks.map((h, i) => (
        <div key={i} className="min-w-fit font-mono text-[12px] leading-5">
          <div className="bg-surface-1 px-4 py-0.5 text-text-3">⋯ {h.head}</div>
          {h.lines.map((l, n) => {
            const at = `${i}:${n}`;
            return (
              <Fragment key={n}>
                <div className={cn("group flex", l.kind === "add" && "bg-success/10", l.kind === "del" && "bg-danger/10")}>
                  <span className="w-10 shrink-0 select-none pr-2 text-right text-text-3">{l.old ?? ""}</span>
                  <span className="w-10 shrink-0 select-none pr-2 text-right text-text-3">{l.new ?? ""}</span>
                  <span className="w-6 shrink-0">
                    {canComment?.(l) && (
                      <button
                        className="text-info opacity-0 focus-visible:opacity-100 group-hover:opacity-100"
                        aria-label={`Comment on line ${l.new ?? l.old} of ${file.path}`}
                        onClick={() => setWriting(at)}
                      >
                        <MessageSquarePlus className="mt-0.5 size-4" />
                      </button>
                    )}
                  </span>
                  <span className={cn("w-3 shrink-0 select-none", l.kind === "add" ? "text-success" : "text-danger")}>
                    {l.kind === "add" ? "+" : l.kind === "del" ? "-" : ""}
                  </span>
                  <span className={cn("whitespace-pre pr-4", l.kind === "note" ? "text-text-3" : "text-text-1")}>{l.text}</span>
                </div>
                {under?.(l)}
                {writing === at && (
                  <CommentBox
                    onClose={() => setWriting(null)}
                    onSave={async (body) => {
                      await onComment?.(l, body);
                      setWriting(null);
                    }}
                  />
                )}
              </Fragment>
            );
          })}
        </div>
      ))}
    </>
  );
}

/** Something said about the line above. */
export function Said({ body, children }: { body: string; children: React.ReactNode }) {
  return (
    <div className="flex items-start gap-2 border-y border-line bg-surface-2 py-2 pl-28 pr-4 font-sans">
      <span className="flex-1 whitespace-pre-wrap text-text-1">{body}</span>
      {children}
    </div>
  );
}

function CommentBox({ onSave, onClose }: { onSave: (body: string) => Promise<void>; onClose: () => void }) {
  const [body, setBody] = useState("");
  const req = useRequest();
  const save = () => {
    if (body.trim() && !req.busy) void req.run(() => onSave(body));
  };
  return (
    <div className="border-y border-line bg-surface-2 py-2 pl-28 pr-4 font-sans">
      <Textarea
        autoFocus
        rows={2}
        value={body}
        placeholder="What should change here?"
        aria-label="Comment"
        onChange={(e) => setBody(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape") onClose();
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) save();
        }}
      />
      {req.error && <div className="mt-1 text-[12px] text-danger">{req.error}</div>}
      <div className="mt-2 flex justify-end gap-2">
        <Button size="sm" variant="ghost" onClick={onClose}>
          Cancel
        </Button>
        <Button size="sm" variant="default" disabled={!body.trim() || req.busy} onClick={save}>
          Add comment
        </Button>
      </div>
    </div>
  );
}
