import { ChevronDown, ChevronRight } from "lucide-react";
import { useState } from "react";
import { type FileDiff, countLines } from "@/lib/review";
import { DiffLines } from "@/views/diff-lines";

/** The changed files of a piece of work, each to fold away. */
export function Changes({ files, cut }: { files: FileDiff[]; cut?: boolean }) {
  const [shut, setShut] = useState<ReadonlySet<string>>(new Set());
  const fold = (path: string) =>
    setShut((s) => {
      const n = new Set(s);
      if (!n.delete(path)) n.add(path);
      return n;
    });
  return (
    <>
      {files.map((f) => {
        const n = countLines([f]);
        const Icon = shut.has(f.path) ? ChevronRight : ChevronDown;
        return (
          <section key={f.path} aria-label={f.path} className="rounded-[12px] border border-line">
            <button
              type="button"
              className="flex w-full min-w-0 items-center gap-2 px-3 py-2 text-left"
              aria-expanded={!shut.has(f.path)}
              onClick={() => fold(f.path)}
            >
              <Icon className="size-3.5 shrink-0 text-text-3" />
              <span className="truncate font-mono text-[12px] text-text-1">{f.path}</span>
              <span className="shrink-0 font-mono text-[11px] text-success">+{n.added}</span>
              <span className="shrink-0 font-mono text-[11px] text-danger">-{n.removed}</span>
            </button>
            {!shut.has(f.path) && (
              <div className="overflow-x-auto border-t border-line pb-1">
                <DiffLines file={f} />
              </div>
            )}
          </section>
        );
      })}
      {cut && <p className="text-[12px] text-warning">There is more than is shown here.</p>}
    </>
  );
}
