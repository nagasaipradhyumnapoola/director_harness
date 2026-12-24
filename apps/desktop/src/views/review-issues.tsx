import { Play, PlugZap, Search } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Field, Segments, Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input, Textarea } from "@/components/ui/input";
import type { Client, GitView, Issue, Tracker } from "@/lib/api";
import { openPage } from "@/lib/app";
import type { Card } from "@/lib/board";
import { cn } from "@/lib/utils";
import { Board } from "@/views/board";
import { type Repo, useTarget } from "@/views/review";

const NAMES: Record<Tracker, string> = { github: "GitHub", gitlab: "GitLab", linear: "Linear", jira: "Jira" };
type Connections = Awaited<ReturnType<Client["connections"]>>;

/** Issues where the team keeps them. Starting one makes a workspace on its
 *  own branch, linked to it. */
export function Issues({
  repo,
  host,
  owner,
  onStarted,
}: {
  repo: Repo;
  host: GitView["host"];
  /** Whose the repository is, on GitHub. */
  owner: string | null;
  onStarted: () => Promise<void>;
}) {
  const { client, project } = repo;
  const [tracker, setTracker] = useState<Tracker>(host ?? "github");
  const [text, setText] = useState("");
  const [search, setSearch] = useState("");
  const [rows, setRows] = useState<Issue[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Issue | null>(null);
  const [connections, setConnections] = useState<Connections | null>(null);
  const [connecting, setConnecting] = useState(false);
  const [asBoard, setAsBoard] = useState(false);
  const [columns, setColumns] = useState<string[]>([]);

  const loadConnections = useCallback(() => client.connections().then(setConnections, () => {}), [client]);
  useEffect(() => void loadConnections(), [loadConnections]);

  const external = tracker === "linear" || tracker === "jira";
  const connected = !external || !connections || !!connections[tracker];
  /** GitHub's boards are its Projects; the others have one of their states. */
  const projects = asBoard && tracker === "github";
  const states = asBoard && external;
  useEffect(() => {
    let gone = false;
    if (!states || !connected) return;
    client.issueColumns(project, tracker).then(
      (v) => !gone && setColumns(v),
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, project, tracker, states, connected]);
  const move = (i: Issue, state: string) => {
    const put = (s: string) => setRows((r) => r && r.map((x) => (x.key === i.key ? { ...x, state: s } : x)));
    setError(null);
    put(state);
    client.issueDo(project, i, "move", { state }).catch((e: Error) => {
      put(i.state);
      setError(e.message);
    });
  };
  useEffect(() => {
    let gone = false;
    setRows(null);
    setError(null);
    setOpen(null);
    if (!connected || projects) return;
    client.issues(project, tracker, search).then(
      (v) => !gone && setRows(v),
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, project, tracker, search, connected, projects]);

  return (
    <div className="flex h-full min-h-0">
      <div className="flex min-w-0 flex-1 flex-col p-5">
        <div className="flex flex-wrap items-center gap-3">
          <Segments
            label="Issues on"
            value={tracker}
            onChange={setTracker}
            options={(["github", "gitlab", "linear", "jira"] as const).map((t) => [t, NAMES[t]])}
          />
          {tracker !== "gitlab" && connected && (
            <Segments
              label="Shown as"
              value={asBoard ? "board" : "list"}
              onChange={(v) => setAsBoard(v === "board")}
              options={[
                ["list", "List"],
                ["board", "Board"],
              ]}
            />
          )}
          <form
            hidden={projects}
            className="flex min-w-40 flex-1 items-center gap-2 [&[hidden]]:hidden"
            onSubmit={(e) => {
              e.preventDefault();
              setSearch(text.trim());
            }}
          >
            <Input value={text} onChange={(e) => setText(e.target.value)} placeholder="Search issues" aria-label="Search issues" />
            <Button type="submit" variant="ghost" size="icon" aria-label="Search">
              <Search />
            </Button>
          </form>
          {external && connected && (
            <Button variant="ghost" onClick={() => setConnecting(true)}>
              <PlugZap /> Connection
            </Button>
          )}
        </div>
        <div className="mt-3 min-h-0 flex-1 overflow-y-auto">
          {!connected ? (
            <div>
              <p className="text-text-2">
                {NAMES[tracker]} is not connected. Director uses your own key and keeps it in {connections?.keychain}.
              </p>
              <Button variant="default" className="mt-3" onClick={() => setConnecting(true)}>
                <PlugZap /> Connect {NAMES[tracker]}
              </Button>
            </div>
          ) : projects ? (
            <Projects repo={repo} owner={owner} />
          ) : states && rows ? (
            <div className="flex h-full min-h-0 flex-col gap-2">
              {error && (
                <div role="alert" className="text-danger">
                  {error}
                </div>
              )}
              <div className="min-h-0 flex-1">
                <Board
                  columns={columns}
                  cards={rows.map((i) => ({
                    id: i.key,
                    title: i.title,
                    column: i.state,
                    about: [i.key, i.assignee].filter(Boolean).join(" · "),
                    issue: i,
                  }))}
                  open={open?.key}
                  onOpen={(c) => setOpen(c.issue)}
                  onMove={(c, to) => move(c.issue, to)}
                />
              </div>
            </div>
          ) : error ? (
            <div role="alert" className="whitespace-pre-wrap text-danger">
              {error}
            </div>
          ) : !rows ? (
            <PixelGlyph tone="analyzing" size={14} />
          ) : rows.length === 0 ? (
            <div className="text-text-3">
              {external && !search ? "Nothing open is assigned to you. Search to find others." : "No open issues found."}
            </div>
          ) : (
            rows.map((i) => (
              <button
                key={i.key}
                onClick={() => setOpen(i)}
                className={cn(
                  "flex w-full items-center gap-3 rounded-[8px] px-2 py-2 text-left hover:bg-surface-2",
                  open?.key === i.key && "bg-surface-2",
                )}
              >
                <span className="w-20 shrink-0 truncate font-mono text-[11px] text-text-3">{i.key}</span>
                <span className="min-w-0 flex-1 truncate text-text-1">{i.title}</span>
                <span className="shrink-0 text-[12px] text-text-3">{i.state}</span>
              </button>
            ))
          )}
        </div>
      </div>
      {open && <Detail key={`${open.tracker}:${open.key}`} repo={repo} row={open} onStarted={onStarted} />}
      {connecting && (tracker === "linear" || tracker === "jira") && (
        <Connect
          client={client}
          tracker={tracker}
          now={connections}
          onClose={() => setConnecting(false)}
          onDone={async () => {
            await loadConnections();
            setConnecting(false);
          }}
        />
      )}
    </div>
  );
}

/** GitHub Projects of the user or of the repository's owner. */
function Projects({ repo, owner }: { repo: Repo; owner: string | null }) {
  const { client, project } = repo;
  const [whose, setWhose] = useState(owner ?? "@me");
  const [all, setAll] = useState<{ number: number; title: string; url: string }[] | null>(null);
  const [number, setNumber] = useState<number | null>(null);
  const [data, setData] = useState<{ columns: string[]; cards: (Card & { url?: string })[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    setAll(null);
    setNumber(null);
    setError(null);
    client.boards(project, whose).then(
      (v) => {
        if (gone) return;
        setAll(v);
        setNumber(v[0]?.number ?? null);
      },
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, project, whose]);
  useEffect(() => {
    let gone = false;
    setData(null);
    if (number === null) return;
    client.board(project, whose, number).then(
      (v) =>
        !gone && setData({ columns: v.columns, cards: v.cards.map(({ status, ...c }) => ({ ...c, column: status })) }),
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
    // The board is of the owner whose list it came from.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, project, number]);
  const put = (id: string, column: string) =>
    setData((d) => d && { ...d, cards: d.cards.map((c) => (c.id === id ? { ...c, column } : c)) });
  const look =
    "h-8 max-w-60 rounded-full border border-line bg-surface-2 px-3 text-[12px] text-text-2 outline-none focus-visible:ring-2 focus-visible:ring-info/60";
  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        {owner && (
          <select aria-label="Whose projects" value={whose} onChange={(e) => setWhose(e.target.value)} className={look}>
            <option value={owner}>{owner}</option>
            <option value="@me">Mine</option>
          </select>
        )}
        {!!all?.length && (
          <select
            aria-label="Which project"
            value={number ?? ""}
            onChange={(e) => setNumber(Number(e.target.value))}
            className={look}
          >
            {all.map((b) => (
              <option key={b.number} value={b.number}>
                {b.title}
              </option>
            ))}
          </select>
        )}
      </div>
      {error && (
        <div role="alert" className="whitespace-pre-wrap text-danger">
          {error}
        </div>
      )}
      {all?.length === 0 && <div className="text-text-3">No GitHub Projects there.</div>}
      {!error && (!all || (number !== null && !data)) && <PixelGlyph tone="analyzing" size={14} />}
      {data && number !== null && (
        <div className="min-h-0 flex-1">
          <Board
            columns={data.columns}
            cards={data.cards}
            onOpen={(c) => void (c.url && openPage(client, c.url))}
            onMove={(c, to) => {
              setError(null);
              put(c.id, to);
              client.moveCard(project, whose, number, c.id, to).catch((e: Error) => {
                put(c.id, c.column);
                setError(e.message);
              });
            }}
          />
        </div>
      )}
    </div>
  );
}

function Detail({ repo, row, onStarted }: { repo: Repo; row: Issue; onStarted: () => Promise<void> }) {
  const { client, project } = repo;
  const [issue, setIssue] = useState(row);
  const [states, setStates] = useState<string[]>([]);
  const [comment, setComment] = useState("");
  const [note, setNote] = useState<string | null>(null);
  const target = useTarget(repo.client);
  const req = useRequest();
  const load = useCallback(
    () =>
      client.issue(project, row.tracker, row.key).then((v) => {
        setIssue(v.issue);
        setStates(v.states);
      }),
    [client, project, row],
  );
  const { run } = req;
  useEffect(() => {
    void run(load);
    // Only when another issue is opened.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [load]);
  const start = (withAgent: boolean) =>
    req.run(async () => {
      const r = await client.startIssue(project, issue, withAgent ? target.who : null);
      const w = r.workspace.workspace;
      setNote(`${w.name} is ready at ${w.path}${r.run ? `, and run ${r.run.id} works on it.` : "."}`);
      await onStarted();
    });
  return (
    <aside aria-label={issue.key} className="flex w-[420px] shrink-0 flex-col gap-3 overflow-y-auto border-l border-line p-5">
      <div>
        <div className="text-[14px] font-semibold text-text-1">{issue.title}</div>
        <div className="mt-0.5 text-[12px] text-text-3">
          {issue.key} · {issue.assignee ?? "nobody assigned"}
          {issue.labels.length > 0 && ` · ${issue.labels.join(", ")}`}
        </div>
        <div className="mt-0.5 select-all break-all font-mono text-[11px] text-text-3">{issue.url}</div>
      </div>
      <label className="flex items-center gap-2 text-[12px] text-text-2">
        State
        <select
          value={issue.state}
          disabled={req.busy || !states.length}
          onChange={(e) => {
            const state = e.target.value;
            void req.run(async () => {
              await client.issueDo(project, issue, "move", { state });
              await load();
            });
          }}
          className="h-8 rounded-[8px] border border-line bg-surface-3 px-2 text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
        >
          {[...new Set([issue.state, ...states])].map((s) => (
            <option key={s}>{s}</option>
          ))}
        </select>
      </label>
      <div className="whitespace-pre-wrap break-words text-text-2">{issue.body || "No description."}</div>
      <div className="rounded-[12px] border border-line p-3">
        <div className="text-text-1">Work on it</div>
        <p className="mt-0.5 text-[12px] text-text-3">In a workspace of its own, on a new branch linked to this issue.</p>
        <div className="mt-2 flex flex-wrap items-center gap-2">
          <Button disabled={req.busy} onClick={() => void start(false)}>
            Workspace only
          </Button>
          {target.field}
          <Button variant="default" disabled={req.busy || !target.who} onClick={() => void start(true)}>
            <Play /> Start
          </Button>
        </div>
        {note && <div className="mt-2 break-all text-[12px] text-text-2">{note}</div>}
      </div>
      <div>
        <Textarea rows={3} value={comment} onChange={(e) => setComment(e.target.value)} placeholder="Comment" aria-label="Comment" />
        <Button
          className="mt-2"
          disabled={req.busy || !comment.trim()}
          onClick={() =>
            void req.run(async () => {
              await client.issueDo(project, issue, "comment", { message: comment });
              setComment("");
              setNote("Your comment was posted.");
            })
          }
        >
          Post under your name
        </Button>
      </div>
      {req.error && (
        <div role="alert" className="whitespace-pre-wrap text-[12px] text-danger">
          {req.error}
        </div>
      )}
    </aside>
  );
}

function Connect(p: {
  client: Client;
  tracker: "linear" | "jira";
  now: Connections | null;
  onClose: () => void;
  onDone: () => Promise<void>;
}) {
  const jira = p.tracker === "jira";
  const has = !!p.now?.[p.tracker];
  const [url, setUrl] = useState(p.now?.jira?.url ?? "");
  const [email, setEmail] = useState(p.now?.jira?.email ?? "");
  const [key, setKey] = useState("");
  const req = useRequest();
  return (
    <Shell
      title={`${has ? "Change" : "Connect"} ${NAMES[p.tracker]}`}
      text={
        jira
          ? "Jira Cloud takes your email and an API token; Jira Server and Data Center take a personal access token alone."
          : "Make a personal API key in Linear, under Settings, Security & access."
      }
      action="Connect"
      busy={req.busy}
      error={req.error}
      disabled={!key.trim() || (jira && !url.trim())}
      onClose={p.onClose}
      onAction={() =>
        void req.run(async () => {
          await p.client.connectTracker({ tracker: p.tracker, key, ...(jira && { url, email }) });
          await p.onDone();
        })
      }
    >
      {jira && (
        <>
          <Field label="Address" value={url} onChange={(e) => setUrl(e.target.value)} placeholder="https://team.atlassian.net" />
          <Field label="Email (Cloud only)" value={email} onChange={(e) => setEmail(e.target.value)} />
        </>
      )}
      <Field
        label="Key"
        type="password"
        value={key}
        onChange={(e) => setKey(e.target.value)}
        hint={`Kept in ${p.now?.keychain ?? "the keychain"}, and sent only to ${jira ? "that address" : "Linear"}.`}
      />
      {has && (
        <Button
          type="button"
          variant="danger"
          className="self-start"
          disabled={req.busy}
          onClick={() =>
            void req.run(async () => {
              await p.client.disconnectTracker(p.tracker);
              await p.onDone();
            })
          }
        >
          Disconnect and forget the key
        </Button>
      )}
    </Shell>
  );
}
