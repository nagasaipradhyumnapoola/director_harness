import { ArrowLeft, ChevronDown, ChevronRight, MessageSquareText, X } from "lucide-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { Segments, Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/input";
import type { LineRemark, PullLook as Looked, Verdict } from "@/lib/api";
import { type DiffLine, parseDiff } from "@/lib/review";
import { cn } from "@/lib/utils";
import { DiffLines, Said } from "@/views/diff-lines";
import type { Repo } from "@/views/review";

const placeOf = (l: DiffLine) => ({ line: l.new ?? l.old ?? 0, old: l.new === undefined });

/** One pull request, file by file, and the user's review of it. */
export function PullLook({
  repo,
  number,
  host,
  onClose,
}: {
  repo: Repo;
  number: number;
  host: "github" | "gitlab" | null;
  onClose: () => void;
}) {
  const { client, project } = repo;
  const [look, setLook] = useState<Looked | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [folded, setFolded] = useState<ReadonlySet<string>>(new Set());
  const [remarks, setRemarks] = useState<LineRemark[]>([]);
  const [sending, setSending] = useState(false);
  const [note, setNote] = useState<string | null>(null);

  const load = useCallback(
    () =>
      client.pullLook(project, number).then(
        (v) => {
          setLook(v);
          setFolded(new Set(v.files.filter((f) => f.viewed).map((f) => f.path)));
          setError(null);
        },
        (e: Error) => setError(e.message),
      ),
    [client, project, number],
  );
  useEffect(() => void load(), [load]);
  const patch = look?.patch;
  const changes = useMemo(() => new Map(parseDiff(patch ?? "").map((f) => [f.path, f])), [patch]);

  const fold = (path: string, on: boolean) =>
    setFolded((old) => {
      const next = new Set(old);
      if (on) next.add(path);
      else next.delete(path);
      return next;
    });
  const mark = (path: string, on: boolean) => {
    setError(null);
    client.pullViewed(project, number, path, on).then(
      () => {
        setLook((l) => l && { ...l, files: l.files.map((f) => (f.path === path ? { ...f, viewed: on } : f)) });
        fold(path, on);
      },
      (e: Error) => setError(e.message),
    );
  };

  const p = look?.pull;
  const seen = look?.files.filter((f) => f.viewed).length ?? 0;
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex shrink-0 items-center gap-3 border-b border-line px-5 py-3">
        <Button size="icon" variant="ghost" aria-label="Back to the pull requests" onClick={onClose}>
          <ArrowLeft />
        </Button>
        <div className="min-w-0 flex-1">
          <div className="truncate text-[14px] font-semibold text-text-1">
            {p?.title} <span className="font-normal text-text-3">#{number}</span>
          </div>
          {p && look && (
            <div className="truncate text-[12px] text-text-2">
              {p.head} into {p.base} · {p.author} · {p.draft ? "draft" : p.state}
              {look.said && ` · you: ${look.said}`}
              {look.files.some((f) => f.viewed !== undefined) && ` · ${seen} of ${look.files.length} files viewed`}
            </div>
          )}
        </div>
        {look && p?.state === "open" && (
          <Button variant="default" onClick={() => setSending(true)}>
            <MessageSquareText /> {remarks.length ? `Review ${remarks.length}` : "Review"}
          </Button>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-auto">
        {error && (
          <div role="alert" className="whitespace-pre-wrap px-5 pt-3 text-[12px] text-danger">
            {error}
          </div>
        )}
        {note && <div role="status" className="px-5 pt-3 text-[12px] text-success">{note}</div>}
        {!look && !error && (
          <div className="p-5">
            <PixelGlyph tone="analyzing" size={14} />
          </div>
        )}
        {p?.body && <p className="max-w-3xl whitespace-pre-wrap px-5 pt-4 text-text-2">{p.body}</p>}
        {look?.problem && <p className="px-5 pt-4 text-[12px] text-warning">{look.problem}</p>}
        {look?.more && <p className="px-5 pt-4 text-[12px] text-warning">There are more files. See them on its own page.</p>}
        {look && (
          <div className="flex flex-col gap-3 p-5">
            {look.files.map((f) => {
              const shut = folded.has(f.path);
              const Icon = shut ? ChevronRight : ChevronDown;
              const change = changes.get(f.path);
              return (
                <section key={f.path} aria-label={f.path} className="rounded-[12px] border border-line bg-surface-2">
                  <div className="flex items-center gap-2 px-3 py-2">
                    <button
                      className="flex min-w-0 flex-1 items-center gap-2 text-left"
                      aria-expanded={!shut}
                      onClick={() => fold(f.path, !shut)}
                    >
                      <Icon className="size-3.5 shrink-0 text-text-3" />
                      <span className={cn("truncate font-mono text-[12px]", f.viewed ? "text-text-3" : "text-text-1")}>{f.path}</span>
                      <span className="shrink-0 font-mono text-[11px] text-success">+{f.added}</span>
                      <span className="shrink-0 font-mono text-[11px] text-danger">-{f.removed}</span>
                    </button>
                    {f.viewed !== undefined && (
                      <label className="flex shrink-0 items-center gap-1.5 text-[12px] text-text-2">
                        <input
                          type="checkbox"
                          className="accent-info"
                          checked={f.viewed}
                          onChange={(e) => mark(f.path, e.target.checked)}
                        />
                        Viewed
                      </label>
                    )}
                  </div>
                  {!shut && !change && (
                    <p className="border-t border-line px-3 py-2 text-[12px] text-text-3">
                      There are no lines to show.
                    </p>
                  )}
                  {!shut && change && (
                    <div className="overflow-x-auto border-t border-line pb-1">
                      <DiffLines
                        file={change}
                        canComment={(l) => host === "github" && p?.state === "open" && l.kind !== "note"}
                        onComment={(l, body) => setRemarks((r) => [...r, { path: f.path, ...placeOf(l), body: body.trim() }])}
                        under={(l) => {
                          const at = placeOf(l);
                          return remarks.map(
                            (r, i) =>
                              r.path === f.path &&
                              l.kind !== "note" &&
                              r.line === at.line &&
                              r.old === at.old && (
                                <Said key={i} body={r.body}>
                                  <button
                                    className="text-text-3 hover:text-text-1"
                                    aria-label="Remove comment"
                                    onClick={() => setRemarks((all) => all.filter((x) => x !== r))}
                                  >
                                    <X className="size-4" />
                                  </button>
                                </Said>
                              ),
                          );
                        }}
                      />
                    </div>
                  )}
                </section>
              );
            })}
          </div>
        )}
      </div>
      {sending && look && (
        <Send
          look={look}
          host={host}
          remarks={remarks.length}
          onClose={() => setSending(false)}
          onSend={async (verdict, body) => {
            await client.pullReview(project, number, { verdict, body, commit: look.commit, lines: remarks });
            setSending(false);
            setRemarks([]);
            setNote("Your review is sent.");
            await load();
          }}
        />
      )}
    </div>
  );
}

function Send({
  look,
  host,
  remarks,
  onSend,
  onClose,
}: {
  look: Looked;
  host: "github" | "gitlab" | null;
  remarks: number;
  onSend: (v: Verdict, body: string) => Promise<void>;
  onClose: () => void;
}) {
  const [verdict, setVerdict] = useState<Verdict>("comment");
  const [body, setBody] = useState("");
  const req = useRequest();
  const options: [Verdict, string][] = [["comment", "Comment"]];
  // Nobody approves their own work.
  if (!look.mine) {
    options.push(["approve", "Approve"]);
    if (host === "github") options.push(["request_changes", "Request changes"]);
  }
  const said = !!body.trim();
  const ready = verdict === "approve" || said || (verdict === "comment" && remarks > 0);
  const send = () => void req.run(() => onSend(verdict, body));
  return (
    <Shell
      title={`Review #${look.pull.number}`}
      text={
        remarks
          ? `Sent with ${remarks} comment(s) on lines. Everybody who can see the repository sees it.`
          : "Everybody who can see the repository sees it."
      }
      action="Send"
      busy={req.busy}
      error={req.error}
      disabled={!ready}
      onAction={send}
      onClose={onClose}
    >
      <Segments label="What you think of it" value={verdict} onChange={setVerdict} options={options} />
      <Textarea
        autoFocus
        rows={5}
        value={body}
        aria-label="Summary"
        placeholder={verdict === "approve" ? "A few words, if you like" : "What you think of it"}
        onChange={(e) => setBody(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && ready && !req.busy) send();
        }}
      />
    </Shell>
  );
}
