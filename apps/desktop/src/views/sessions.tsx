import { Download, MessageSquare, Search, TerminalSquare } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import type { Client, Continuation, SessionRow, SessionSummary } from "@/lib/api";
import { ago } from "@/lib/format";

const harnessLabel = (h: SessionSummary["harness"]) =>
  h === "claude_code" ? "Claude Code" : h === "codex" ? "Codex" : "Unknown";

/** Past Claude Code and Codex conversations on this machine: search,
 *  import, see how each can continue, or open a side chat about one. */
export function SessionsView({ client, onSideChat }: { client: Client; onSideChat: (ref: string) => void }) {
  const [rows, setRows] = useState<SessionRow[] | null>(null);
  const [q, setQ] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);

  useEffect(() => {
    const t = setTimeout(() => {
      setRows(null);
      client
        .sessions(q.trim() || undefined)
        .then(setRows)
        .catch((e: Error) => setError(e.message));
    }, 250);
    return () => clearTimeout(t);
  }, [client, q]);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex items-center gap-3 border-b border-line px-5 py-3">
        <div className="flex-1">
          <div className="text-[14px] font-semibold text-text-1">Session history</div>
          <div className="text-[12px] text-text-3">Conversations from the agent CLIs on this machine. Read locally.</div>
        </div>
        <div className="relative w-72">
          <Search className="absolute left-2.5 top-2 size-4 text-text-3" />
          <Input value={q} onChange={(e) => setQ(e.target.value)} placeholder="Search" className="pl-8" />
        </div>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        {error && <div className="p-3 text-danger">{error}</div>}
        {!rows && !error && <div className="p-3 text-text-3">Reading sessions…</div>}
        {rows?.length === 0 && <div className="p-3 text-text-3">No sessions found.</div>}
        {rows?.map((r) => (
          <button
            key={r.reference}
            onClick={() => setOpen(r.reference)}
            className="flex w-full items-center gap-3 rounded-[12px] px-3 py-2.5 text-left hover:bg-surface-2"
          >
            <span className="grid size-8 shrink-0 place-items-center rounded-[8px] bg-surface-3 text-text-2">
              <TerminalSquare className="size-4" />
            </span>
            <span className="min-w-0 flex-1">
              <span className="line-clamp-1 text-text-1">{r.summary.title ?? "(untitled)"}</span>
              <span className="line-clamp-1 font-mono text-[11px] text-text-3">
                {harnessLabel(r.summary.harness)} · {r.summary.messages} messages
                {r.summary.cwd ? ` · ${r.summary.cwd}` : ""}
              </span>
            </span>
            <span className="shrink-0 text-[11px] text-text-3">
              {r.imported && <span className="mr-2 text-success">imported</span>}
              {ago(r.summary.updated_at)}
            </span>
          </button>
        ))}
      </div>
      {open && (
        <SessionDialog
          client={client}
          reference={open}
          onClose={() => setOpen(null)}
          onSideChat={(ref) => {
            setOpen(null);
            onSideChat(ref);
          }}
        />
      )}
    </div>
  );
}

function SessionDialog({
  client,
  reference,
  onClose,
  onSideChat,
}: {
  client: Client;
  reference: string;
  onClose: () => void;
  onSideChat: (ref: string) => void;
}) {
  const [data, setData] = useState<{ summary: SessionSummary; files: string[]; continuation: Continuation } | null>(
    null,
  );
  const [note, setNote] = useState<string | null>(null);
  useEffect(() => {
    client
      .session(reference)
      .then((r) => setData({ ...r.session, continuation: r.continuation }))
      .catch((e: Error) => setNote(e.message));
  }, [client, reference]);
  const s = data?.summary;
  const c = data?.continuation;
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogTitle>{s?.title ?? "Session"}</DialogTitle>
        <DialogDescription>
          {s ? `${harnessLabel(s.harness)} · ${s.messages} messages · ${ago(s.updated_at)}` : "Loading…"}
        </DialogDescription>
        {s && (
          <dl className="grid grid-cols-[110px_1fr] gap-x-3 gap-y-1.5 text-[12px]">
            {(
              [
                ["Folder", s.cwd],
                ["Branch", s.git_branch],
                ["Model", s.model],
                ["Reasoning", s.reasoning],
                ["Files", data?.files.length ? data.files.slice(0, 6).join(", ") : undefined],
              ] as const
            )
              .filter(([, v]) => v)
              .map(([k, v]) => (
                <div key={k} className="contents">
                  <dt className="text-text-3">{k}</dt>
                  <dd className="truncate font-mono text-text-1">{v}</dd>
                </div>
              ))}
          </dl>
        )}
        {c && (
          <div className="rounded-[12px] border border-line bg-bg p-3 text-[12px]">
            {c.kind === "native" ? (
              <>
                <div className="text-text-1">Continues exactly in its own CLI:</div>
                <code className="mt-1 block break-all font-mono text-text-2">
                  {[c.exe, ...c.args].join(" ")}
                </code>
                {c.notes.map((n) => (
                  <div key={n} className="mt-1 text-text-3">
                    {n}
                  </div>
                ))}
              </>
            ) : (
              <div className="text-text-2">
                Exact continuation is not possible: {c.reason}. A reconstructed continuation carries the transcript
                to another agent and says what is missing.
              </div>
            )}
          </div>
        )}
        {note && <div className="text-[12px] text-text-3">{note}</div>}
        <div className="flex justify-end gap-2">
          <Button
            variant="ghost"
            onClick={() =>
              client
                .importSession(reference)
                .then((r) => setNote(`Imported to ${r.path}`))
                .catch((e: Error) => setNote(e.message))
            }
          >
            <Download /> Import
          </Button>
          <Button variant="primary" onClick={() => onSideChat(reference)}>
            <MessageSquare /> Side chat about it
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}
