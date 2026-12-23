import { ArrowDown, ArrowUp, GitBranch, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Segments, Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { TARGET_KEY, WhoField, remember, useKnown } from "@/components/who";
import type { Client, GitAction, GitView, Project } from "@/lib/api";
import { ago } from "@/lib/format";
import { lanes, who } from "@/lib/review";
import { Changes } from "@/views/review-changes";
import { Issues } from "@/views/review-issues";
import { Pulls } from "@/views/review-pulls";

export type Repo = { client: Client; project: string; workspace: string };
type Tab = "changes" | "commits" | "pulls" | "issues";

/** Review (ADR-051): what changed in the project's Git repository, comments
 *  on it that become one task, commits, pull requests and issues. */
export function ReviewView({
  client,
  project,
  start = "",
  saved = false,
}: {
  client: Client;
  project: Project;
  /** The workspace to show first. */
  start?: string;
  /** All of its work is committed: that is where to look. */
  saved?: boolean;
}) {
  const [workspace, setWorkspace] = useState(start);
  const [g, setG] = useState<GitView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tab, setTab] = useState<Tab>(saved ? "commits" : "changes");
  const [forcing, setForcing] = useState(false);
  const act = useRequest();

  const load = useCallback(
    () =>
      client.git(project.id, workspace).then(
        (v) => {
          setG(v);
          setError(null);
        },
        (e: Error) => setError(e.message),
      ),
    [client, project.id, workspace],
  );
  useEffect(() => {
    setG(null);
    void load();
    const i = setInterval(() => void load(), 5000);
    return () => clearInterval(i);
  }, [load]);

  const run = (action: GitAction, o?: Parameters<Client["gitDo"]>[3]) =>
    act.run(async () => {
      try {
        await client.gitDo(project.id, workspace, action, o);
      } finally {
        await load();
      }
    });
  const repo: Repo = { client, project: project.id, workspace };
  const s = g?.status;

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex flex-wrap items-center gap-3 border-b border-line px-5 py-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2 text-[14px] font-semibold text-text-1">
            <GitBranch className="size-4 text-text-3" />
            <span className="truncate">{s ? (s.branch ?? "No branch") : "Review"}</span>
          </div>
          <div className="truncate text-[12px] text-text-3">
            {!s
              ? "Changes, commits, pull requests and issues"
              : s.upstream
                ? `${s.upstream} · ${s.ahead} to push, ${s.behind} to pull`
                : "Not pushed yet"}
            {g?.issue && ` · about ${g.issue.key} ${g.issue.title}`}
          </div>
        </div>
        {g && g.workspaces.length > 0 && (
          <select
            aria-label="Workspace"
            value={workspace}
            onChange={(e) => setWorkspace(e.target.value)}
            className="h-8 rounded-[8px] border border-line bg-surface-3 px-2 text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
          >
            <option value="">{project.name}</option>
            {g.workspaces.map((w) => (
              <option key={w.name} value={w.name}>
                {w.name}
              </option>
            ))}
          </select>
        )}
        {s && (
          <div className="flex items-center gap-2">
            {act.busy && <PixelGlyph tone="shipping" size={12} />}
            <Button variant="ghost" disabled={act.busy} onClick={() => void run("fetch")}>
              <RefreshCw /> Fetch
            </Button>
            <Button disabled={act.busy || !s.behind || s.ahead > 0} onClick={() => void run("pull")}>
              <ArrowDown /> Pull
            </Button>
            {s.ahead > 0 && s.behind > 0 ? (
              <Button variant="danger" disabled={act.busy} onClick={() => setForcing(true)}>
                <ArrowUp /> Replace remote
              </Button>
            ) : (
              <Button
                variant="default"
                disabled={act.busy || !s.head || !s.branch || (!!s.upstream && !s.ahead)}
                onClick={() => void run("push")}
              >
                <ArrowUp /> Push
              </Button>
            )}
          </div>
        )}
      </header>
      {s?.operation && (
        <div className="flex items-center gap-3 border-b border-line px-5 py-2 text-[12px] text-warning">
          <span className="flex-1">
            A {s.operation} is under way. Settle the conflicts below, then continue; or give it up and put everything back.
          </span>
          <Button size="sm" disabled={act.busy} onClick={() => void run("continue")}>
            Continue
          </Button>
          <Button size="sm" variant="danger" disabled={act.busy} onClick={() => void run("abort")}>
            Give up
          </Button>
        </div>
      )}
      <div className="flex items-center gap-3 px-5 pt-3">
        <Segments
          label="Show"
          value={tab}
          onChange={setTab}
          options={[
            ["changes", s?.changes.length ? `Changes ${s.changes.length}` : "Changes"],
            ["commits", "Commits"],
            ["pulls", "Pull requests"],
            ["issues", "Issues"],
          ]}
        />
      </div>
      {(act.error ?? error) && (
        <div role="alert" className="whitespace-pre-wrap px-5 pt-3 text-[12px] text-danger">
          {act.error ?? error}
        </div>
      )}
      <div className="min-h-0 flex-1">
        {tab === "issues" ? (
          <Issues repo={repo} host={g?.host ?? null} onStarted={load} />
        ) : !g ? (
          !error && (
            <div className="flex items-center gap-2 p-5 text-text-3">
              <PixelGlyph tone="analyzing" size={12} /> Reading the repository
            </div>
          )
        ) : tab === "changes" ? (
          <Changes key={workspace} repo={repo} git={g} busy={act.busy} run={run} reload={load} />
        ) : tab === "commits" ? (
          <Commits key={workspace} repo={repo} head={g.status.head} />
        ) : (
          <Pulls key={workspace} repo={repo} git={g} reload={load} />
        )}
      </div>
      {forcing && s && (
        <Shell
          title={`Replace ${s.upstream}?`}
          text={`The remote branch has ${s.behind} commit(s) this one does not, and they would be taken off it. Git refuses if anybody pushed since you last fetched. The default branch is never replaced.`}
          action="Replace"
          danger
          busy={act.busy}
          error={act.error}
          onAction={() => void run("force-push").then(() => setForcing(false))}
          onClose={() => setForcing(false)}
        />
      )}
    </div>
  );
}

/** Names who writes a draft or does the work: the same choice as a new
 *  task's, and remembered with it. */
export function useTarget(client: Client) {
  const known = useKnown(client);
  const [target, set] = useState(() => localStorage.getItem(TARGET_KEY) ?? "");
  const field = (
    <WhoField
      bare
      label="Agent or model"
      known={known}
      value={target}
      className="w-48"
      onChange={(v) => {
        set(v);
        if (v) remember(v);
      }}
    />
  );
  return { who: who(target), field };
}

const STEP = 14;
const ROW = 30;
const COLORS = ["#8B9CFF", "#34D399", "#F472B6", "#F5A524", "#3B82F6", "#FACC15"];

function Commits({ repo, head }: { repo: Repo; head: string | null }) {
  const { client, project, workspace } = repo;
  const [all, setAll] = useState<Awaited<ReturnType<Client["gitGraph"]>> | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    client.gitGraph(project, workspace).then(
      (v) => !gone && setAll(v),
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
    // `head` moves with each commit, pull and merge.
  }, [client, project, workspace, head]);
  if (error) return <div className="p-5 text-danger">{error}</div>;
  if (!all) return <div className="p-5 text-text-3">Reading commits…</div>;
  if (!all.length) return <div className="p-5 text-text-3">No commits yet.</div>;
  const rows = lanes(all);
  const width = Math.min(12, Math.max(...rows.map((r) => r.width))) * STEP + 8;
  const x = (lane: number) => lane * STEP + 8;
  const color = (lane: number) => COLORS[lane % COLORS.length];
  return (
    <div className="h-full overflow-auto p-3">
      {all.map((c, i) => {
        const row = rows[i];
        return (
        <div key={c.id} className="flex items-center gap-3 rounded-[8px] px-2 hover:bg-surface-2" style={{ height: ROW }}>
          <svg width={width} height={ROW} className="shrink-0" aria-hidden>
            {row?.top.map(([a, b], n) => (
              <line key={`t${n}`} x1={x(a)} y1={0} x2={x(b)} y2={ROW / 2} stroke={color(a)} strokeWidth={1.5} />
            ))}
            {row?.bottom.map(([a, b], n) => (
              <line key={`b${n}`} x1={x(a)} y1={ROW / 2} x2={x(b)} y2={ROW} stroke={color(b)} strokeWidth={1.5} />
            ))}
            <circle cx={x(row?.lane ?? 0)} cy={ROW / 2} r={c.id === head ? 5 : 3.5} fill={color(row?.lane ?? 0)} />
          </svg>
          <span className="min-w-0 flex-1 truncate text-text-1">
            {c.refs.map((r) => (
              <span key={r} className="mr-1.5 rounded-full border border-line px-1.5 text-[10px] text-text-2">
                {r}
              </span>
            ))}
            {c.subject}
          </span>
          <span className="shrink-0 font-mono text-[11px] text-text-3">
            {c.author} · {c.at ? ago(c.at) : ""} · {c.id.slice(0, 8)}
          </span>
        </div>
        );
      })}
    </div>
  );
}
