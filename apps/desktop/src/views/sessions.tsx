import { ArrowLeft, Bot, Download, MessageSquare, Search, TerminalSquare } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { IconButton } from "@/components/ui/tip";
import type {
  Client,
  HostRow,
  PastChat,
  SessionDetail,
  SessionRow,
  SessionSummary,
  SessionTurn,
  TerminalInfo,
} from "@/lib/api";
import { useRequest } from "@/components/form";
import type { ChatHead } from "@/lib/chat";
import { ago } from "@/lib/format";
import { GROUPS, type Grouping, type Row, grouped, has } from "@/lib/past";
import { cn } from "@/lib/utils";

const harnessLabel = (h: SessionSummary["harness"]) =>
  h === "claude_code" ? "Claude Code" : h === "codex" ? "Codex" : h === "gemini" ? "Gemini CLI" : "Unknown";
/** Those whose files are read. The others are asked. */
const READ = [
  { id: "claude", name: "Claude Code" },
  { id: "codex", name: "Codex" },
  { id: "gemini", name: "Gemini CLI" },
];
/** The end of a long one is what is looked for. */
const TURNS = 60;

type Found = Row & ({ row: SessionRow; past?: undefined } | { past: PastChat; row?: undefined });
const ofFile = (row: SessionRow): Found => ({
  row,
  key: row.reference,
  title: row.summary.title ?? "(untitled)",
  agent: harnessLabel(row.summary.harness),
  folder: row.summary.cwd ?? null,
  project: row.project ?? null,
  at: row.summary.updated_at ?? null,
});

function Choose({
  label,
  value,
  onChange,
  children,
}: {
  label: string;
  value: string;
  onChange: (v: string) => void;
  children: React.ReactNode;
}) {
  return (
    <select
      aria-label={label}
      value={value}
      onChange={(e) => onChange(e.target.value)}
      className="h-8 max-w-40 rounded-full border border-line bg-surface-2 px-3 text-[12px] text-text-2 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
    >
      {children}
    </select>
  );
}

/** Past conversations of the agent CLIs, on this computer or one of the
 *  user's machines: search, read with the agents each one started, go on
 *  in a terminal, or open a side chat about one. Agents whose files are not
 *  read are asked for their list, and go on in the app. */
export function SessionsView({
  client,
  project,
  onSideChat,
  onOpened,
  onChat,
}: {
  client: Client;
  /** The one that is open. */
  project: string | null;
  onSideChat: (ref: string) => void;
  onOpened: (t: TerminalInfo) => void;
  onChat: (c: ChatHead) => void;
}) {
  const [rows, setRows] = useState<Found[] | null>(null);
  const [others, setOthers] = useState<{ id: string; name: string }[]>([]);
  const [agent, setAgent] = useState("");
  const [by, setBy] = useState<Grouping>("");
  const [mine, setMine] = useState(false);
  const going = useRequest();
  const [q, setQ] = useState("");
  const [hosts, setHosts] = useState<HostRow[]>([]);
  const [host, setHost] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(null);

  useEffect(() => {
    void client.hosts().then(
      (h) => setHosts(h.hosts),
      () => {},
    );
    void client.launchers().then(
      (l) => setOthers(l.agents.filter((a) => a.chat?.ready && !READ.some((r) => r.id === a.id))),
      () => {},
    );
  }, [client]);
  const other = others.find((a) => a.id === agent);
  // One that was asked has told all it has: a word is looked for in that.
  const words = q.trim();
  const sent = other ? "" : words;
  useEffect(() => {
    let gone = false;
    setRows(null);
    setError(null);
    const find = async (): Promise<Found[]> => {
      if (!other) return (await client.sessions({ q: sent, host, harness: agent })).map(ofFile);
      if (!project) throw new Error("Open a project first");
      const all = await client.pastChats(project, other.id);
      return all.map((past) => ({
        past,
        key: past.id,
        title: past.title ?? "(untitled)",
        agent: other.name,
        folder: past.folder,
        project: past.project,
        at: past.at,
      }));
    };
    const t = setTimeout(() => {
      find().then(
        (r) => !gone && setRows(r),
        (e: Error) => !gone && setError(e.message),
      );
    }, 250);
    return () => {
      gone = true;
      clearTimeout(t);
    };
  }, [client, sent, host, agent, other, project]);
  const groups = grouped(
    (rows ?? []).filter((r) => (!mine || r.project?.id === project) && (!other || !words || has(r, words))),
    by,
  );

  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex items-center gap-3 border-b border-line px-5 py-3">
        <div className="flex-1">
          <div className="text-[14px] font-semibold text-text-1">Session history</div>
          <div className="text-[12px] text-text-3">
            {other
              ? `${other.name} is asked for its own list.`
              : "Conversations of Claude Code, Codex and Gemini CLI. They are read where they are and sent nowhere."}
          </div>
        </div>
        {hosts.length > 0 && !agent && (
          <Choose label="Which computer" value={host} onChange={setHost}>
            <option value="">This computer</option>
            {hosts.map((h) => (
              <option key={h.name} value={h.name}>
                {h.name}
              </option>
            ))}
          </Choose>
        )}
        {!host && (
          <>
            <Choose label="Which agent" value={agent} onChange={setAgent}>
              <option value="">All read here</option>
              {[...READ, ...others].map((a) => (
                <option key={a.id} value={a.id}>
                  {a.name}
                </option>
              ))}
            </Choose>
            {project && (
              <Choose label="Which projects" value={mine ? "mine" : ""} onChange={(v) => setMine(v === "mine")}>
                <option value="">All projects</option>
                <option value="mine">This project</option>
              </Choose>
            )}
          </>
        )}
        <Choose label="In which groups" value={by} onChange={(v) => setBy(v as Grouping)}>
          {GROUPS.filter((g) => !host || g.id !== "project").map((g) => (
            <option key={g.id} value={g.id}>
              {g.label}
            </option>
          ))}
        </Choose>
        <div className="relative w-56">
          <Search className="absolute left-2.5 top-2 size-4 text-text-3" />
          <Input value={q} onChange={(e) => setQ(e.target.value)} aria-label="Search" placeholder="Search" className="pl-8" />
        </div>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto p-3">
        {(error ?? going.error) && (
          <div role="alert" className="p-3 text-danger">
            {error ?? going.error}
          </div>
        )}
        {!rows && !error && (
          <div className="p-3 text-text-3">{other ? `Asking ${other.name}…` : "Reading sessions…"}</div>
        )}
        {rows && !groups.length && <div className="p-3 text-text-3">No sessions found.</div>}
        {groups.map((g) => (
          <section key={g.rows[0]?.key} aria-label={g.name || "Sessions"}>
            {g.name && <h3 className="px-3 pb-1 pt-3 text-[12px] font-medium text-text-2">{g.name}</h3>}
            {g.rows.map((r) => {
              const about = [
                by !== "agent" && r.agent,
                r.row && `${r.row.summary.messages} messages`,
                by !== "folder" && r.folder,
              ];
              const inside = (
                <>
                  <span className="grid size-8 shrink-0 place-items-center rounded-[8px] bg-surface-3 text-text-2">
                    {r.past ? <MessageSquare className="size-4" /> : <TerminalSquare className="size-4" />}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="line-clamp-1 text-text-1">{r.title}</span>
                    <span className="line-clamp-1 font-mono text-[11px] text-text-3">
                      {about.filter(Boolean).join(" · ")}
                    </span>
                  </span>
                  <span className="shrink-0 text-[11px] text-text-3">
                    {r.row?.imported && <span className="mr-2 text-success">imported</span>}
                    {r.at && ago(r.at)}
                  </span>
                </>
              );
              const look = "flex w-full items-center gap-3 rounded-[12px] px-3 py-2.5 text-left hover:bg-surface-2";
              return r.past ? (
                <div key={r.key} className={look}>
                  {inside}
                  {r.project && project && (
                    <Button
                      size="sm"
                      disabled={going.busy}
                      onClick={() => going.run(async () => onChat(await client.goOnChat(project, agent, r.past)))}
                    >
                      Go on in the app
                    </Button>
                  )}
                </div>
              ) : (
                <button key={r.key} onClick={() => setOpen(r.key)} className={look}>
                  {inside}
                </button>
              );
            })}
          </section>
        ))}
      </div>
      {open && (
        <SessionDialog
          client={client}
          reference={open}
          host={host || undefined}
          onClose={() => setOpen(null)}
          onOpened={onOpened}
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
  host,
  onClose,
  onSideChat,
  onOpened,
}: {
  client: Client;
  reference: string;
  host?: string;
  onClose: () => void;
  onSideChat: (ref: string) => void;
  onOpened: (t: TerminalInfo) => void;
}) {
  // The way to the subagent that is shown, from the session down.
  const [path, setPath] = useState([reference]);
  const shown = path.at(-1) ?? reference;
  const [data, setData] = useState<{ of: string; d: SessionDetail } | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let gone = false;
    setNote(null);
    client.session(shown, host).then(
      (d) => !gone && setData({ of: shown, d }),
      (e: Error) => !gone && setNote(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, shown, host]);
  const d = data?.of === shown ? data.d : null;
  const s = d?.session.summary;
  const c = d?.continuation;
  const facts = s
    ? ([
        ["Folder", s.cwd],
        ["Branch", s.git_branch],
        ["Model", s.model],
        ["Reasoning", s.reasoning],
        ["Files", d.session.files.length ? d.session.files.slice(0, 6).join(", ") : undefined],
      ] as const)
    : [];
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="h-[85vh] w-[min(820px,94vw)]">
        <div className="flex items-start gap-2 pr-8">
          {path.length > 1 && (
            <IconButton label="Back to the agent that started it" onClick={() => setPath(path.slice(0, -1))}>
              <ArrowLeft />
            </IconButton>
          )}
          <div className="min-w-0">
            <DialogTitle className="truncate">{s?.title ?? "Session"}</DialogTitle>
            <DialogDescription>
              {s
                ? [
                    s.parent ? `Subagent${s.agent ? `, ${s.agent}` : ""}` : harnessLabel(s.harness),
                    `${s.messages} messages`,
                    host ? `on ${host}` : "",
                    ago(s.updated_at),
                  ]
                    .filter(Boolean)
                    .join(" · ")
                : note
                  ? ""
                  : "Loading…"}
            </DialogDescription>
          </div>
        </div>
        {facts.some(([, v]) => v) && (
          <dl className="grid shrink-0 grid-cols-[90px_1fr] gap-x-3 gap-y-1 text-[12px]">
            {facts
              .filter(([, v]) => v)
              .map(([k, v]) => (
                <div key={k} className="contents">
                  <dt className="text-text-3">{k}</dt>
                  <dd className="truncate font-mono text-text-1">{v}</dd>
                </div>
              ))}
          </dl>
        )}
        {!!d?.subagents.length && (
          <section aria-label="Agents it started" className="flex max-h-36 shrink-0 flex-col gap-0.5 overflow-y-auto">
            <h3 className="px-2 text-[12px] text-text-3">Agents it started</h3>
            {d.subagents.map((b) => (
              <button
                key={b.reference}
                type="button"
                onClick={() => setPath([...path, b.reference])}
                className="flex items-center gap-2 rounded-[8px] px-2 py-1.5 text-left text-[12px] text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
              >
                <Bot className="size-3.5 shrink-0 text-text-3" />
                <span className="min-w-0 flex-1 truncate">{b.summary.title ?? "(untitled)"}</span>
                {b.summary.agent && <span className="text-text-3">{b.summary.agent}</span>}
                <span className="text-text-3">{b.summary.messages} messages</span>
              </button>
            ))}
          </section>
        )}
        <Transcript key={shown} turns={d?.session.turns ?? []} />
        {c && c.kind !== "native" && !s?.parent && (
          <div className="shrink-0 text-[12px] text-text-3">
            {c.kind === "there" ? (
              c.command && (
                <>
                  Goes on there with <code className="font-mono text-text-2">{c.command}</code> in its folder.
                </>
              )
            ) : (
              <>It cannot go on exactly: {c.reason}. A side chat carries the transcript to another model.</>
            )}
          </div>
        )}
        {note && (
          <div role="status" className="shrink-0 break-all text-[12px] text-text-2">
            {note}
          </div>
        )}
        {!host && !s?.parent && (
          <div className="flex shrink-0 justify-end gap-2">
            <Button
              variant="ghost"
              onClick={() =>
                client
                  .importSession(reference)
                  .then((r) => setNote(`Kept in ${r.path}`))
                  .catch((e: Error) => setNote(e.message))
              }
            >
              <Download /> Keep a copy
            </Button>
            <Button onClick={() => onSideChat(reference)}>
              <MessageSquare /> Side chat about it
            </Button>
            {c?.kind === "native" && (
              <Button
                variant="primary"
                disabled={busy}
                onClick={() => {
                  setBusy(true);
                  client
                    .openSession(reference, { cols: 100, rows: 30 })
                    .then(onOpened)
                    .catch((e: Error) => {
                      setNote(e.message);
                      setBusy(false);
                    });
                }}
              >
                <TerminalSquare /> Go on in a terminal
              </Button>
            )}
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}

function Transcript({ turns }: { turns: SessionTurn[] }) {
  const [all, setAll] = useState(false);
  const last = all ? turns : turns.slice(-TURNS);
  return (
    <div
      tabIndex={0}
      role="region"
      aria-label="Transcript"
      className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto rounded-[12px] border border-line bg-bg p-4 text-[13px] outline-none focus-visible:ring-2 focus-visible:ring-info/60"
    >
      {last.length < turns.length && (
        <button type="button" onClick={() => setAll(true)} className="self-start text-[12px] text-text-3 hover:text-text-1">
          Show the {turns.length - last.length} before
        </button>
      )}
      {last.map((t, i) => {
        const tool = t.role === "tool" || t.role === "tool_result";
        return (
          <div key={turns.length - last.length + i} className="min-w-0">
            <div className="text-[11px] text-text-3">
              {t.role === "user" ? "Asked" : t.role === "assistant" ? "Answered" : t.role === "tool" ? (t.tool ?? "Tool") : "Result"}
            </div>
            <div
              className={cn(
                "whitespace-pre-wrap break-words",
                tool ? "line-clamp-4 font-mono text-[12px] text-text-3" : t.role === "user" ? "text-text-1" : "text-text-2",
              )}
            >
              {t.text.trim()}
            </div>
          </div>
        );
      })}
    </div>
  );
}
