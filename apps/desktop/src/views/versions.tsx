import { GitBranch, GitMerge, History, RotateCcw, Save } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { LiveDot } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import type { Client, Project, Timeline, TimelineRow } from "@/lib/api";
import { ago, verificationLook } from "@/lib/format";

/** The Time Machine (spec §64): every version of the project, newest first,
 *  with who made it, where, what changed and whether it is verified.
 *  Restoring keeps unsaved work in a recovery version first. */
export function VersionsView({ client, project }: { client: Client; project: Project }) {
  const [t, setT] = useState<Timeline | null>(null);
  const [all, setAll] = useState(false);
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [restore, setRestore] = useState<TimelineRow | null>(null);

  const load = useCallback(
    () =>
      client
        .versions(project.id, all)
        .then((v) => {
          setT(v);
          setError(null);
        })
        .catch((e: Error) => setError(e.message)),
    [client, project.id, all],
  );
  useEffect(() => {
    void load();
    const i = setInterval(() => void load(), 5000);
    return () => clearInterval(i);
  }, [load]);

  const save = () => {
    setBusy(true);
    client
      .checkpoint(project.id, message.trim())
      .then((r) => {
        setNote(r.created ? `Saved version ${r.version.slice(0, 12)}.` : "Nothing changed since the last version.");
        setMessage("");
        return load();
      })
      .catch((e: Error) => setError(e.message))
      .finally(() => setBusy(false));
  };

  const unsaved = t?.unsaved ? t.unsaved.added.length + t.unsaved.modified.length + t.unsaved.removed.length : 0;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex items-center gap-3 border-b border-line px-5 py-3">
        <div className="flex-1">
          <div className="text-[14px] font-semibold text-text-1">Time Machine</div>
          <div className="text-[12px] text-text-3">
            {t?.initialized
              ? `${t.branch ? `On ${t.branch}` : "No branch"} · ${unsaved ? `${unsaved} unsaved change(s)` : "no unsaved changes"} · stored locally, no Git needed`
              : "No versions yet. Save one to start the history."}
          </div>
        </div>
        <Input
          value={message}
          onChange={(e) => setMessage(e.target.value)}
          placeholder="Describe this version"
          className="w-64"
          aria-label="Version description"
          onKeyDown={(e) => e.key === "Enter" && !busy && save()}
        />
        <Button variant="default" onClick={save} disabled={busy}>
          <Save /> Save version
        </Button>
      </header>
      {t?.merging && (
        <div className="border-b border-line px-5 py-2 text-[12px] text-warning">
          Merging {t.merging.theirs_name}: resolve {t.merging.conflicts.join(", ")}, then run{" "}
          <span className="font-mono">director versions merge --continue</span>.
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        {error && <div className="p-3 text-danger">{error}</div>}
        {note && <div className="px-3 pb-2 text-[12px] text-text-2">{note}</div>}
        {!t && !error && <div className="p-3 text-text-3">Reading history…</div>}
        {t?.versions.map((r) => (
          <VersionRow key={r.id} r={r} onRestore={() => setRestore(r)} />
        ))}
        {t?.initialized && (
          <button className="mt-2 px-3 text-[12px] text-text-3 hover:text-text-1" onClick={() => setAll((a) => !a)}>
            {all ? "Hide versions no branch reaches" : "Show versions no branch reaches (deleted branches, experiments)"}
          </button>
        )}
      </div>
      <RestoreDialog
        row={restore}
        onClose={() => setRestore(null)}
        onConfirm={(paths) => {
          const r = restore;
          if (!r) return;
          setRestore(null);
          setBusy(true);
          client
            .restoreVersion(project.id, r.id, paths)
            .then((res) => {
              setNote(
                `${res.recovery ? `Kept unsaved work in ${res.recovery.slice(0, 12)}. ` : ""}Restored as new version ${res.version.slice(0, 12)}.`,
              );
              return load();
            })
            .catch((e: Error) => setError(e.message))
            .finally(() => setBusy(false));
        }}
      />
    </div>
  );
}

function VersionRow({ r, onRestore }: { r: TimelineRow; onRestore: () => void }) {
  const v = r.version;
  const look = verificationLook(r.verification?.state ?? "unverified");
  const Icon = v.parents.length > 1 ? GitMerge : v.kind === "restore" ? RotateCcw : History;
  return (
    <div className="group flex items-start gap-3 rounded-[12px] px-3 py-2.5 hover:bg-surface-2">
      <span className="mt-0.5 grid size-8 shrink-0 place-items-center rounded-[8px] bg-surface-3 text-text-2">
        <Icon className="size-4" />
      </span>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <span className="line-clamp-1 text-text-1">{v.description}</span>
          {r.head && <Tag>current</Tag>}
          {r.branches.map((b) => (
            <Tag key={b}>
              <GitBranch className="size-3" /> {b}
            </Tag>
          ))}
          {r.label && <Tag>{r.label}</Tag>}
          {r.unreachable && <Tag>unreachable</Tag>}
        </div>
        <div className="mt-0.5 flex items-center gap-2 font-mono text-[11px] text-text-3">
          <LiveDot tone={look.tone} />
          <span>{look.label}</span>
          <span>· {r.id.slice(0, 12)}</span>
          <span>· {v.kind.replace("_", " ")}</span>
          <span>
            · {v.created_by} on {v.device}
          </span>
          <span>· {ago(v.created_at)}</span>
          <span>
            · +{r.changes.added.length} ~{r.changes.modified.length} -{r.changes.removed.length}
          </span>
        </div>
      </div>
      {!r.head && (
        <Button size="sm" variant="ghost" className="opacity-0 group-hover:opacity-100" onClick={onRestore}>
          <RotateCcw /> Restore
        </Button>
      )}
    </div>
  );
}

function Tag({ children }: { children: React.ReactNode }) {
  return (
    <span className="inline-flex shrink-0 items-center gap-1 rounded-full border border-line px-1.5 text-[10px] text-text-2">
      {children}
    </span>
  );
}

function RestoreDialog({
  row,
  onClose,
  onConfirm,
}: {
  row: TimelineRow | null;
  onClose: () => void;
  onConfirm: (paths: string[]) => void;
}) {
  const [paths, setPaths] = useState("");
  useEffect(() => setPaths(""), [row]);
  return (
    <Dialog open={row !== null} onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogTitle>Restore {row?.id.slice(0, 12)}</DialogTitle>
        <DialogDescription>
          Unsaved work is kept in a recovery version first, and the result is a new version: no history is lost.
          Leave the field empty to restore the whole project, or name files and folders.
        </DialogDescription>
        <Input
          value={paths}
          onChange={(e) => setPaths(e.target.value)}
          placeholder="e.g. src/app.ts, docs/"
          className="mt-3 font-mono"
          aria-label="Paths to restore"
        />
        <div className="mt-4 flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant="primary"
            onClick={() =>
              onConfirm(
                paths
                  .split(",")
                  .map((p) => p.trim())
                  .filter(Boolean),
              )
            }
          >
            <RotateCcw /> Restore
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
