import { FileDiff, GitMerge, Search, Sparkles } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Field, Segments, Shell, useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input, Textarea } from "@/components/ui/input";
import type { GitView, Pull } from "@/lib/api";
import type { Tone } from "@/lib/format";
import { type Repo, useTarget } from "@/views/review";
import { PullLook } from "@/views/review-look";

const CHECK: Record<Pull["checks"][number]["state"], Tone> = {
  passed: "success",
  failed: "danger",
  running: "shipping",
  skipped: "idle",
};

/** The branch's pull request with its checks, the stack it is in, and the
 *  other open ones. Through `gh` or `glab`, with their own logins. */
export function Pulls({ repo, git, reload }: { repo: Repo; git: GitView; reload: () => Promise<void> }) {
  const { client, project, workspace } = repo;
  const [mine, setMine] = useState<Pull | null | undefined>(undefined);
  const [all, setAll] = useState<{ pulls: Pull[]; stack: Pull[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [merging, setMerging] = useState(false);
  /** The one that is looked through. */
  const [look, setLook] = useState<number | null>(null);
  const [text, setText] = useState("");
  const [found, setFound] = useState<Pull[] | null>(null);
  const search = useRequest();
  const act = useRequest();

  const load = useCallback(
    () =>
      Promise.all([client.currentPull(project, workspace), client.pulls(project, workspace)]).then(
        ([m, a]) => {
          setMine(m);
          setAll(a);
          setError(null);
        },
        (e: Error) => setError(e.message),
      ),
    [client, project, workspace],
  );
  useEffect(() => {
    void load();
    // Each look costs part of the service's allowance.
    const i = setInterval(() => void load(), 60_000);
    return () => clearInterval(i);
  }, [load]);

  if (error && !all) {
    return (
      <div className="p-5">
        <div role="alert" className="whitespace-pre-wrap text-danger">
          {error}
        </div>
        <Button className="mt-3" onClick={() => void load()}>
          Try again
        </Button>
      </div>
    );
  }
  if (mine === undefined || !all) {
    return (
      <div className="flex items-center gap-2 p-5 text-text-3">
        <PixelGlyph tone="analyzing" size={12} /> Asking {git.host === "gitlab" ? "GitLab" : "GitHub"}
      </div>
    );
  }
  if (look !== null) {
    return (
      <PullLook
        repo={repo}
        number={look}
        host={git.host}
        onClose={() => {
          setLook(null);
          void load();
        }}
      />
    );
  }
  const open = mine?.state === "open";
  const under = all.pulls.find((p) => p.head === mine?.base);
  const others = all.pulls.filter((p) => !all.stack.some((s) => s.number === p.number));
  return (
    <div className="h-full overflow-y-auto p-5">
      {error && <div className="mb-3 text-[12px] text-danger">{error}</div>}
      {mine && (mine.state !== "closed" || !git.status.ahead) ? (
        <section className="rounded-[18px] border border-line bg-surface-2 p-4">
          <div className="flex items-start gap-3">
            <div className="min-w-0 flex-1">
              <div className="text-[14px] font-semibold text-text-1">
                {mine.title} <span className="font-normal text-text-3">#{mine.number}</span>
              </div>
              <div className="mt-0.5 text-[12px] text-text-2">
                {mine.head} into {mine.base} · {mine.draft ? "draft" : mine.state}
                {mine.review ? ` · ${mine.review}` : ""}
                {mine.mergeable === false ? " · conflicts with its base" : ""}
              </div>
              <div className="mt-0.5 select-all font-mono text-[11px] text-text-3">{mine.url}</div>
            </div>
            <Button onClick={() => setLook(mine.number)}>
              <FileDiff /> Look through
            </Button>
            {open &&
              (mine.auto_merge ? (
                <Button
                  disabled={act.busy}
                  onClick={() => void act.run(async () => setMine(await client.pullDo(project, mine.number, "hold")))}
                >
                  Stop merging when ready
                </Button>
              ) : (
                <Button variant="default" disabled={act.busy || mine.draft} onClick={() => setMerging(true)}>
                  <GitMerge /> Merge
                </Button>
              ))}
          </div>
          {act.error && <div className="mt-2 text-[12px] text-danger">{act.error}</div>}
          <div className="mt-3 flex flex-col gap-1">
            {mine.checks.length === 0 && <div className="text-text-3">No checks.</div>}
            {mine.checks.map((c, i) => (
              <div key={i} className="flex items-center gap-2" title={c.url}>
                {c.state === "running" ? <PixelGlyph tone="shipping" size={11} /> : <LiveDot tone={CHECK[c.state]} />}
                <span className="text-text-1">{c.name}</span>
                <span className="text-text-3">{c.state}</span>
              </div>
            ))}
          </div>
        </section>
      ) : (
        <NewPull
          repo={repo}
          git={git}
          onOpened={async (p) => {
            setMine(p);
            await Promise.all([load(), reload()]);
          }}
        />
      )}
      {all.stack.length > 1 && (
        <Rows title="This stack, first to merge on top" rows={all.stack} here={mine?.number} onOpen={setLook} />
      )}
      <form
        className="mt-5 flex max-w-md items-center gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          const q = text.trim();
          if (!q) return setFound(null);
          void search.run(async () => setFound((await client.pulls(project, workspace, q)).pulls));
        }}
      >
        <Input
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            if (!e.target.value) setFound(null);
          }}
          placeholder="Search pull requests"
          aria-label="Search pull requests"
        />
        <Button type="submit" variant="ghost" size="icon" aria-label="Search" disabled={search.busy}>
          <Search />
        </Button>
      </form>
      {search.error && <div className="mt-2 text-[12px] text-danger">{search.error}</div>}
      {found ? (
        found.length ? (
          <Rows title="Found" rows={found} onOpen={setLook} />
        ) : (
          <p className="mt-3 text-text-3">Nothing found.</p>
        )
      ) : (
        others.length > 0 && <Rows title="Other open pull requests" rows={others} onOpen={setLook} />
      )}
      {merging && mine && (
        <Merge
          pull={mine}
          under={under}
          onClose={() => setMerging(false)}
          onMerge={async (method, when_ready) => {
            setMine(await client.pullDo(project, mine.number, "merge", { method, when_ready }));
            setMerging(false);
            await load();
          }}
        />
      )}
    </div>
  );
}

function Rows({
  title,
  rows,
  here,
  onOpen,
}: {
  title: string;
  rows: Pull[];
  here?: number;
  onOpen: (number: number) => void;
}) {
  return (
    <section className="mt-5" aria-label={title}>
      <div className="text-[11px] font-medium uppercase tracking-wide text-text-3">{title}</div>
      {rows.map((p) => (
        <button
          key={p.number}
          className="flex w-full items-center gap-3 border-b border-line py-2 text-left hover:bg-surface-2"
          title={p.url}
          onClick={() => onOpen(p.number)}
        >
          <LiveDot tone={p.number === here ? "thinking" : "idle"} />
          <span className="min-w-0 flex-1 truncate text-text-1">
            {p.title} <span className="text-text-3">#{p.number}</span>
          </span>
          <span className="shrink-0 text-[12px] text-text-3">
            {p.head} into {p.base} · {p.author}
            {p.state !== "open" && ` · ${p.state}`}
          </span>
        </button>
      ))}
    </section>
  );
}

function Merge(p: {
  pull: Pull;
  under?: Pull;
  onClose: () => void;
  onMerge: (method: string, whenReady: boolean) => Promise<void>;
}) {
  const waits = p.pull.checks.some((c) => c.state === "running");
  const [method, setMethod] = useState<"merge" | "squash" | "rebase">("merge");
  const [ready, setReady] = useState(waits);
  const req = useRequest();
  return (
    <Shell
      title={`Merge #${p.pull.number} into ${p.pull.base}?`}
      text={
        p.under
          ? `It is stacked on #${p.under.number}: this merges into ${p.pull.base}, not into the main branch.`
          : `This changes ${p.pull.base} for everybody who uses the repository.`
      }
      action={ready ? "Merge when ready" : "Merge now"}
      busy={req.busy}
      error={req.error}
      onAction={() => void req.run(() => p.onMerge(method, ready))}
      onClose={p.onClose}
    >
      <Segments
        label="How"
        value={method}
        onChange={setMethod}
        options={[
          ["merge", "Merge commit"],
          ["squash", "Squash"],
          ["rebase", "Rebase"],
        ]}
      />
      <label className="flex items-center gap-2 text-text-2">
        <input type="checkbox" checked={ready} onChange={(e) => setReady(e.target.checked)} /> Wait until its checks have
        passed
      </label>
    </Shell>
  );
}

function NewPull({ repo, git, onOpened }: { repo: Repo; git: GitView; onOpened: (p: Pull) => Promise<void> }) {
  const { client, project, workspace } = repo;
  const [title, setTitle] = useState("");
  const [body, setBody] = useState(git.issue ? `${git.issue.title}: ${git.issue.url}` : "");
  const [base, setBase] = useState("");
  const [draft, setDraft] = useState(false);
  const target = useTarget(repo.client);
  const req = useRequest();
  const branch = git.status.branch;
  return (
    <section className="max-w-2xl rounded-[18px] border border-line bg-surface-2 p-4">
      <div className="text-[14px] font-semibold text-text-1">Open a pull request</div>
      <p className="mt-0.5 text-[12px] text-text-2">
        {branch ? `Pushes ${branch} first. Everybody who can see the repository sees it.` : "Switch to a branch first."}
      </p>
      <form
        className="mt-3 flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          void req.run(async () =>
            onOpened(await client.openPull(project, workspace, { title, body, base: base.trim() || undefined, draft })),
          );
        }}
      >
        <Field
          label="Into"
          value={base}
          onChange={(e) => setBase(e.target.value)}
          placeholder="the default branch"
          hint="Another pull request's branch stacks this one on it."
        />
        <Field label="Title" value={title} onChange={(e) => setTitle(e.target.value)} />
        <Textarea rows={6} value={body} onChange={(e) => setBody(e.target.value)} aria-label="Description" placeholder="Description" />
        <div className="flex flex-wrap items-center gap-2">
          {target.field}
          <Button
            type="button"
            variant="ghost"
            title="Name the branch it goes into first"
            disabled={req.busy || !target.who || !base.trim()}
            onClick={() =>
              void req.run(async () => {
                if (!target.who) return;
                const d = await client.draftPull(project, workspace, base.trim(), target.who);
                setTitle(d.title);
                setBody(d.body);
              })
            }
          >
            <Sparkles /> Draft
          </Button>
          <label className="ml-auto flex items-center gap-2 text-text-2">
            <input type="checkbox" checked={draft} onChange={(e) => setDraft(e.target.checked)} /> As a draft
          </label>
          {req.busy && <PixelGlyph tone="shipping" size={12} />}
          <Button type="submit" variant="default" disabled={req.busy || !branch || !title.trim()}>
            Open
          </Button>
        </div>
        {req.error && (
          <div role="alert" className="whitespace-pre-wrap text-[12px] text-danger">
            {req.error}
          </div>
        )}
      </form>
    </section>
  );
}
