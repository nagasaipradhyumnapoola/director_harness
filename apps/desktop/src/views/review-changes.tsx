import { ChevronDown, ChevronRight, MessageSquarePlus, Minus, Plus, Send, Sparkles, X } from "lucide-react";
import { Fragment, useCallback, useEffect, useMemo, useState } from "react";
import { Segments, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/input";
import type { BlameLine, Client, GitChange, LineComment } from "@/lib/api";
import { ago } from "@/lib/format";
import { type FileDiff, fileTree, parseDiff, preview } from "@/lib/review";
import { cn } from "@/lib/utils";
import { type Part, type Repo, useTarget } from "@/views/review";

type Picked = { path: string; staged: boolean };
type Run = (action: Parameters<Client["gitDo"]>[2], where: Part[], o?: Parameters<Client["gitDo"]>[3]) => Promise<void>;

const isStaged = (c: GitChange) => !!c.staged;

/** What changed in each repository of the work, committed with one message
 *  and spoken of in one go. */
export function Changes(p: { parts: Part[]; busy: boolean; run: Run; reload: () => Promise<void> }) {
  const first = p.parts[0] as Part;
  const { client, workspace } = first.repo;
  const many = p.parts.length > 1;
  const conflicts = p.parts.some((x) => x.git.status.changes.some((c) => c.conflict));
  const staged = p.parts.filter((x) => x.git.status.changes.some(isStaged));
  const stagedFiles = p.parts.reduce((n, x) => n + x.git.status.changes.filter(isStaged).length, 0);
  // An empty path is every file of that list. The first that has something
  // to look at is shown.
  const [picked, setPicked] = useState<Picked & { of: string }>(() => ({
    path: "",
    staged: false,
    of: (p.parts.find((x) => x.git.status.changes.length) ?? first).repo.project,
  }));
  const seen = p.parts.find((x) => x.repo.project === picked.of) ?? first;
  const [message, setMessage] = useState("");
  const [said, setSaid] = useState<Record<string, LineComment[]>>({});
  const comments = p.parts.flatMap((x) => said[x.repo.project] ?? []);
  /** Who did the work, and hears what is said of it. */
  const agent = first.git.agent;
  const [note, setNote] = useState<string | null>(null);
  const target = useTarget(client);
  const ask = useRequest();

  const ids = p.parts.map((x) => x.repo.project).join(" ");
  const loadComments = useCallback(
    () =>
      Promise.all(ids.split(" ").map(async (id) => [id, await client.comments(id, workspace)] as const)).then(
        (all) => setSaid(Object.fromEntries(all)),
        () => {},
      ),
    [client, ids, workspace],
  );
  useEffect(() => void loadComments(), [loadComments]);

  const list = (x: Part, title: string, items: GitChange[], isStaged: boolean) => {
    const of = x.repo.project;
    return (
      items.length > 0 && (
        <FileList
          title={title}
          items={items}
          staged={isStaged}
          busy={p.busy}
          picked={picked.of === of ? picked : null}
          onPick={(path) => setPicked({ of, path, staged: isStaged })}
          onMove={(paths) => {
            // What is being read is followed to the other list.
            const moved = picked.path ? paths.includes(picked.path) : paths.length === items.length;
            if (picked.of === of && picked.staged === isStaged && moved) {
              setPicked({ of, path: picked.path, staged: !isStaged });
            }
            void p.run(isStaged ? "unstage" : "stage", [x], { paths });
          }}
        />
      )
    );
  };
  const now = seen.git.status.changes.find((c) => c.path === picked.path);

  return (
    <div className="flex h-full min-h-0">
      <div className="flex w-72 shrink-0 flex-col border-r border-line">
        <div className="min-h-0 flex-1 overflow-y-auto p-3">
          {p.parts.map((x) => {
            const changes = x.git.status.changes;
            return (
              <Fragment key={x.repo.project}>
                {many && <h3 className="px-1 pb-1 pt-0.5 text-[12px] font-semibold text-text-1">{x.name}</h3>}
                {changes.length === 0 && (
                  <div className="p-2 text-text-3">Nothing changed since the last commit.</div>
                )}
                {changes.filter((c) => c.conflict).map((c) => (
            <div key={c.path} className="mb-2 rounded-[12px] border border-danger/30 p-2">
              <button className="w-full truncate text-left text-danger" onClick={() => setPicked({ of: x.repo.project, path: c.path, staged: false })}>
                {c.path}
              </button>
              <div className="mt-1.5 flex gap-1">
                {(
                  [
                    ["ours", "Ours"],
                    ["theirs", "Theirs"],
                    ["edited", "As edited"],
                  ] as const
                ).map(([keep, label]) => (
                  <Button
                    key={keep}
                    size="sm"
                    disabled={p.busy}
                    onClick={() => void p.run("resolve", [x], { paths: [c.path], keep })}
                  >
                    {label}
                  </Button>
                ))}
              </div>
            </div>
          ))}
                {list(x, "Staged", changes.filter(isStaged), true)}
                {list(x, "Not staged", changes.filter((c) => c.unstaged && !c.conflict), false)}
              </Fragment>
            );
          })}
        </div>
        <div className="border-t border-line p-3">
          <Textarea
            rows={3}
            value={message}
            onChange={(e) => setMessage(e.target.value)}
            placeholder="Commit message"
            aria-label="Commit message"
          />
          <div className="mt-2 flex items-center gap-2">
            {target.field}
            <Button
              variant="ghost"
              title="Write the message from what is staged. You commit it yourself."
              disabled={ask.busy || !staged.length || !target.who}
              onClick={() =>
                void ask.run(async () => {
                  const texts: string[] = [];
                  for (const x of staged) {
                    if (target.who) texts.push((await client.draftCommit(x.repo.project, workspace, target.who)).message);
                  }
                  setMessage(texts.join("\n\n"));
                })
              }
            >
              {ask.busy ? <PixelGlyph tone="thinking" size={12} /> : <Sparkles />} Draft
            </Button>
          </div>
          <Button
            variant="default"
            className="mt-2 w-full"
            disabled={p.busy || !staged.length || conflicts || !message.trim()}
            onClick={() =>
              void ask.run(async () => {
                try {
                  for (const x of staged) {
                    await client.gitDo(x.repo.project, workspace, "commit", { message }).catch((e: Error) => {
                      // What is committed is no longer staged: the next
                      // press is about the rest.
                      throw many ? new Error(`${x.name}: ${e.message}`) : e;
                    });
                  }
                  setMessage("");
                } finally {
                  await p.reload();
                }
              })
            }
          >
            Commit {stagedFiles || ""}
            {staged.length > 1 && ` in ${staged.length} repositories`}
          </Button>
          {ask.error && (
            <div role="alert" className="mt-2 max-h-32 overflow-auto whitespace-pre-wrap text-[12px] text-danger">
              {ask.error}
            </div>
          )}
        </div>
      </div>

      <div className="flex min-w-0 flex-1 flex-col">
        <DiffPane
          key={`${picked.of}:${picked.path}:${picked.staged}`}
          repo={seen.repo}
          name={many ? seen.name : undefined}
          picked={picked}
          change={now}
          // The list says when a file moved; its text may change without it.
          tick={seen.git}
          comments={said[seen.repo.project] ?? []}
          onComment={async (c) => {
            await client.addComment(seen.repo.project, workspace, c);
            await loadComments();
          }}
          onRemove={(id) => void client.removeComments(seen.repo.project, workspace, [id]).then(loadComments)}
        />
        {(comments.length > 0 || note) && (
          <div className="flex items-center gap-3 border-t border-line px-4 py-2.5">
            <span className="min-w-0 flex-1 truncate text-text-2">
              {!comments.length
                ? note
                : many && !agent
                  ? `${comments.length} comment${comments.length > 1 ? "s" : ""}. Start an agent in ${workspace} to send them to.`
                  : `${comments.length} comment${comments.length > 1 ? "s" : ""}, sent together as one task`}
            </span>
            {comments.length > 0 && (
              <>
                {!agent && !many && target.field}
                <Button
                  variant="default"
                  disabled={ask.busy || (!agent && (many || !target.who))}
                  onClick={() =>
                    void ask.run(async () => {
                      const { project } = first.repo;
                      if (agent) {
                        const r = await client.tellAgent(project, workspace);
                        setNote(`Sent. ${r.to} works on them.`);
                      } else if (target.who) {
                        const r = await client.sendComments(project, workspace, target.who);
                        setNote(`Sent. Run ${r.run.id} works on them.`);
                      }
                      await loadComments();
                    })
                  }
                >
                  <Send /> {agent ? `Send to ${agent}` : "Send"}
                </Button>
              </>
            )}
          </div>
        )}
      </div>
    </div>
  );
}

const LETTER: Record<string, [string, string]> = {
  added: ["A", "text-success"],
  untracked: ["N", "text-success"],
  modified: ["M", "text-warning"],
  deleted: ["D", "text-danger"],
  renamed: ["R", "text-info"],
  copied: ["C", "text-info"],
  type: ["T", "text-warning"],
};

function FileList(p: {
  title: string;
  items: GitChange[];
  staged: boolean;
  busy: boolean;
  /** What is shown, when it is of this repository. */
  picked: Picked | null;
  onPick: (path: string) => void;
  onMove: (paths: string[]) => void;
}) {
  const [closed, setClosed] = useState<ReadonlySet<string>>(new Set());
  const rows = useMemo(() => fileTree(p.items, closed), [p.items, closed]);
  const on = (path: string) => p.picked?.staged === p.staged && p.picked.path === path;
  const Move = p.staged ? Minus : Plus;
  const verb = p.staged ? "Unstage" : "Stage";
  const row = "group flex h-7 w-full items-center gap-1.5 rounded-[8px] pr-1 hover:bg-surface-3";
  return (
    <section className="mb-3" aria-label={p.title}>
      <div className={cn(row, "px-1", on("") && "bg-surface-3")}>
        <button className="min-w-0 flex-1 text-left text-[12px] text-text-2" onClick={() => p.onPick("")}>
          {p.title} <span className="text-text-3">{p.items.length}</span>
        </button>
        <Button
          size="sm"
          variant="ghost"
          disabled={p.busy}
          aria-label={`${verb} all`}
          onClick={() => p.onMove(p.items.map((c) => c.path))}
        >
          <Move />
        </Button>
      </div>
      {rows.map((r) => {
        const pad = { paddingLeft: 6 + r.depth * 12 };
        if (!r.item) {
          const shut = closed.has(r.dir);
          const Icon = shut ? ChevronRight : ChevronDown;
          return (
            <button
              key={`${r.dir}/`}
              style={pad}
              aria-expanded={!shut}
              className={cn(row, "text-text-3")}
              onClick={() =>
                setClosed((old) => {
                  const next = new Set(old);
                  if (!next.delete(r.dir)) next.add(r.dir);
                  return next;
                })
              }
            >
              <Icon className="size-3 shrink-0" /> <span className="truncate">{r.name}</span>
            </button>
          );
        }
        const c = r.item;
        const [letter, tone] = LETTER[(p.staged ? c.staged : c.unstaged) ?? ""] ?? ["?", "text-text-3"];
        return (
          <div key={c.path} style={pad} className={cn(row, on(c.path) && "bg-surface-3")}>
            <button
              className="flex min-w-0 flex-1 items-center gap-1.5 text-left"
              title={c.from ? `${c.from} → ${c.path}` : c.path}
              onClick={() => p.onPick(c.path)}
            >
              <span className={cn("w-3 shrink-0 font-mono text-[11px]", tone)}>{letter}</span>
              <span className="truncate text-text-1">{r.name}</span>
            </button>
            <button
              className="rounded-full p-1 text-text-3 opacity-0 hover:text-text-1 focus-visible:opacity-100 group-hover:opacity-100"
              disabled={p.busy}
              aria-label={`${verb} ${c.path}`}
              onClick={() => p.onMove([c.path])}
            >
              <Move className="size-3.5" />
            </button>
          </div>
        );
      })}
    </section>
  );
}

type Mode = "lines" | "look" | "authors";

function DiffPane(p: {
  repo: Repo;
  /** Of which repository, when there are several. */
  name?: string;
  picked: Picked;
  change: GitChange | undefined;
  tick: unknown;
  comments: LineComment[];
  onComment: (c: { path: string; line: number; body: string }) => Promise<void>;
  onRemove: (id: number) => void;
}) {
  const { client, project, workspace } = p.repo;
  const { path, staged } = p.picked;
  const [files, setFiles] = useState<FileDiff[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [noSpace, setNoSpace] = useState(false);
  const [mode, setMode] = useState<Mode>("lines");
  const [writing, setWriting] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    client.gitDiff(project, workspace, path, staged, noSpace).then(
      (d) => {
        if (gone) return;
        setFiles(parseDiff(d));
        setError(null);
      },
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, project, workspace, path, staged, noSpace, p.tick]);

  const look = path ? preview(path) : null;
  const options: [Mode, string][] = [["lines", "Lines"]];
  if (look) options.push(["look", look.kind === "image" ? "Pictures" : "Page"]);
  // Who wrote a line is known from the project's own versions.
  if (path && !workspace && !path.startsWith("../")) options.push(["authors", "Authors"]);
  // A comment names a line of the file as it is on disk, which a staged
  // diff shows only when nothing changed since.
  const canComment = !staged || (!!p.change && !p.change.unstaged);

  return (
    <>
      <div className="flex h-11 shrink-0 items-center gap-3 border-b border-line px-4">
        <span className="min-w-0 flex-1 truncate font-mono text-[12px] text-text-1">
          {p.name && <span className="text-text-3">{p.name} · </span>}
          {path || (staged ? "Everything staged" : "Everything not staged")}
        </span>
        {options.length > 1 && <Segments label="Show the file as" value={mode} onChange={setMode} options={options} />}
        {mode === "lines" && (
          <label className="flex items-center gap-1.5 text-[12px] text-text-2">
            <input type="checkbox" checked={noSpace} onChange={(e) => setNoSpace(e.target.checked)} /> Ignore spaces
          </label>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-auto">
        {mode === "look" && look ? (
          <Look repo={p.repo} picked={p.picked} look={look} />
        ) : mode === "authors" ? (
          <Authors client={client} project={project} path={path} />
        ) : error ? (
          <div role="alert" className="p-4 text-danger">
            {error}
          </div>
        ) : !files ? (
          <div className="p-4">
            <PixelGlyph tone="analyzing" size={14} />
          </div>
        ) : files.length === 0 ? (
          <div className="p-4 text-text-3">
            {noSpace ? "Only spaces changed, or nothing did." : "Nothing to show here."}
          </div>
        ) : (
          files.map((f) => (
            <div key={f.path} className="pb-4">
              {!path && (
                <div className="sticky top-0 border-b border-line bg-surface-2 px-4 py-1.5 font-mono text-[12px] text-text-1">
                  {f.path}
                </div>
              )}
              {f.binary && <div className="p-4 text-text-3">Not a text file.</div>}
              {!f.binary && !f.hunks.length && <div className="p-4 text-text-3">No lines changed.</div>}
              {f.hunks.map((h, i) => (
                <div key={i} className="min-w-fit font-mono text-[12px] leading-5">
                  <div className="bg-surface-1 px-4 py-0.5 text-text-3">⋯ {h.head}</div>
                  {h.lines.map((l, n) => {
                    const at = `${f.path}:${l.new}`;
                    const here = l.new ? p.comments.filter((c) => c.path === f.path && c.line === l.new) : [];
                    return (
                      <Fragment key={n}>
                        <div
                          className={cn(
                            "group flex",
                            l.kind === "add" && "bg-success/10",
                            l.kind === "del" && "bg-danger/10",
                          )}
                        >
                          <span className="w-10 shrink-0 select-none pr-2 text-right text-text-3">{l.old ?? ""}</span>
                          <span className="w-10 shrink-0 select-none pr-2 text-right text-text-3">{l.new ?? ""}</span>
                          <span className="w-6 shrink-0">
                            {l.new && canComment && !f.path.startsWith("../") && (
                              <button
                                className="text-info opacity-0 focus-visible:opacity-100 group-hover:opacity-100"
                                aria-label={`Comment on line ${l.new} of ${f.path}`}
                                onClick={() => setWriting(at)}
                              >
                                <MessageSquarePlus className="mt-0.5 size-4" />
                              </button>
                            )}
                          </span>
                          <span className={cn("w-3 shrink-0 select-none", l.kind === "add" ? "text-success" : "text-danger")}>
                            {l.kind === "add" ? "+" : l.kind === "del" ? "-" : ""}
                          </span>
                          <span className={cn("whitespace-pre pr-4", l.kind === "note" ? "text-text-3" : "text-text-1")}>
                            {l.text}
                          </span>
                        </div>
                        {here.map((c) => (
                          <div key={c.id} className="flex items-start gap-2 border-y border-line bg-surface-2 py-2 pl-28 pr-4 font-sans">
                            <span className="flex-1 whitespace-pre-wrap text-text-1">{c.body}</span>
                            <button
                              className="text-text-3 hover:text-text-1"
                              aria-label="Remove comment"
                              onClick={() => p.onRemove(c.id)}
                            >
                              <X className="size-4" />
                            </button>
                          </div>
                        ))}
                        {writing === at && l.new && (
                          <CommentBox
                            onClose={() => setWriting(null)}
                            onSave={async (body) => {
                              await p.onComment({ path: f.path, line: l.new ?? 0, body });
                              setWriting(null);
                            }}
                          />
                        )}
                      </Fragment>
                    );
                  })}
                </div>
              ))}
            </div>
          ))
        )}
      </div>
    </>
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

/** A picture or a page before and after. A page is shown without its
 *  scripts and cannot reach anything. */
function Look(p: { repo: Repo; picked: Picked; look: NonNullable<ReturnType<typeof preview>> }) {
  const { client, project, workspace } = p.repo;
  const { path, staged } = p.picked;
  const [sides, setSides] = useState<(string | null)[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const type = p.look.kind === "image" ? p.look.type : null;
  useEffect(() => {
    let gone = false;
    const read = async (side: "head" | "index" | "work") => {
      const bytes = await client.gitBlob(project, workspace, path, side);
      if (!bytes) return null;
      if (!type) return new TextDecoder().decode(bytes);
      // The app's own rules let pictures in as `data:` only.
      return new Promise<string>((done, fail) => {
        const r = new FileReader();
        r.onload = () => done(String(r.result));
        r.onerror = () => fail(new Error("The picture could not be read."));
        r.readAsDataURL(new Blob([bytes], { type }));
      });
    };
    Promise.all(staged ? [read("head"), read("index")] : [read("index"), read("work")]).then(
      (v) => !gone && setSides(v),
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, project, workspace, path, staged, type]);
  if (error) return <div className="p-4 text-danger">{error}</div>;
  if (!sides) return <div className="p-4 text-text-3">Reading both…</div>;
  return (
    <div className="grid h-full grid-cols-2 gap-3 p-4">
      {sides.map((v, i) => (
        <figure key={i} className="flex min-h-0 min-w-0 flex-col gap-2">
          <figcaption className="text-[12px] text-text-3">{i ? "After" : "Before"}</figcaption>
          {v === null ? (
            <div className="text-text-3">The file was not there.</div>
          ) : type ? (
            <img src={v} alt={`${path} ${i ? "after" : "before"}`} className="max-h-full self-start rounded-[8px] bg-white/90 object-contain" />
          ) : (
            <iframe title={i ? "After" : "Before"} sandbox="" srcDoc={v} className="min-h-0 flex-1 rounded-[8px] bg-white" />
          )}
        </figure>
      ))}
    </div>
  );
}

/** Who wrote each line, a person or an agent, from the project's versions. */
function Authors({ client, project, path }: { client: Client; project: string; path: string }) {
  const [lines, setLines] = useState<BlameLine[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    client.blame(project, path).then(setLines, (e: Error) => setError(e.message));
  }, [client, project, path]);
  if (error) return <div className="p-4 text-text-2">{error}</div>;
  if (!lines) return <div className="p-4 text-text-3">Reading versions…</div>;
  return (
    <div className="min-w-fit py-2 font-mono text-[12px] leading-5">
      {lines.map((l, i) => {
        const same = i > 0 && lines[i - 1]?.version === l.version;
        const agent = l.by?.startsWith("agent:");
        return (
          <div key={l.line} className={cn("flex", agent && "bg-thinking/10")} title={l.description ?? undefined}>
            <span className={cn("w-52 shrink-0 truncate pl-4", agent ? "text-thinking" : "text-text-3")}>
              {same ? "" : `${l.by ?? "not saved yet"}${l.at ? ` · ${ago(l.at)}` : ""}`}
            </span>
            <span className="w-12 shrink-0 select-none pr-3 text-right text-text-3">{l.line}</span>
            <span className="whitespace-pre pr-4 text-text-1">{l.text}</span>
          </div>
        );
      })}
    </div>
  );
}
