import {
  ArrowDown,
  ArrowUp,
  Check,
  ChevronDown,
  ChevronRight,
  Circle,
  CircleDot,
  Copy,
  CornerDownLeft,
  FileText,
  Globe,
  Paperclip,
  Pencil,
  Search,
  Shield,
  Square,
  SquareTerminal,
  Trash2,
  Wrench,
  X,
  Zap,
} from "lucide-react";
import { memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { Shell } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Markdown } from "@/components/markdown";
import { Button } from "@/components/ui/button";
import { DropdownMenu, DropdownMenuChoice, DropdownMenuContent, DropdownMenuLabel, DropdownMenuTrigger } from "@/components/ui/menu";
import { IconButton, Tip } from "@/components/ui/tip";
import type { AccountLimits, Client } from "@/lib/api";
import { openLink, openPage, opensHere } from "@/lib/app";
import {
  type ChatAct,
  type ChatNow,
  type Entry,
  type Permissions,
  type Picture,
  type Row,
  type Setting,
  type Tool,
  type Waiting,
  SENDS,
  changed,
  followChat,
  fullness,
  isBusy,
  ownCommands,
  pictureOf,
  planMode,
  readingLook,
  onSendKeys,
  modelsLike,
  sendKeys,
  rowsOf,
  sends,
  stillNamed,
  summed,
  typing,
  within,
  workMode,
} from "@/lib/chat";
import { CHAT_CONTRAST, CHAT_LETTERS, CHAT_SIZE, CHAT_STEPS, CHAT_WIDTH, type Choice } from "@/lib/choice";
import { LONG_PASTE, holding, isGiven, named, plainName, putAside, quoted, recall, saidBefore, shownOf } from "@/lib/compose";
import { cn } from "@/lib/utils";
import { MicButton } from "@/views/dictation";
import { AtLimit } from "@/views/accounts";
import { LimitCard } from "@/views/limits";
import { AskCard, Changed, Folder } from "@/views/talk-ask";
import { Aloud, Aside, FindIn, QuoteMarked } from "@/views/talk-more";
import { type Around, ServerViewCard, ViewsOf } from "@/views/talk-view";

const useChoice = <T extends string>(c: Choice<T>) => useSyncExternalStore(c.on, c.now);

/** How many rows are drawn before the user asks for earlier ones. */
const DRAWN = 150;
const PICTURES = 6;
const FILES = 50;
const draftKey = (chat: string) => `octopus.chat.draft.${chat}`;
/** What is typed for a chat that is gone is of no use. */
export const forgetDraft = (chat: string) => localStorage.removeItem(draftKey(chat));

const MAY: [Permissions, string, string][] = [
  ["ask", "Asks first", "It asks before it changes or runs anything"],
  ["edits", "Edits files", "It changes files in its folder; it asks for the rest"],
  ["full", "Asks nothing", "It does everything without asking"],
];

/** A conversation with an agent (row O-A14): what was said, what it asks,
 *  and what is said next. */
export default function Talk({
  client,
  project,
  chat,
  active,
  onNow,
  onSignIn,
  onFork,
}: {
  client: Client;
  project: string;
  chat: string;
  active: boolean;
  /** How it stands, sooner than the grid knows; nothing while that is not
   *  known. */
  onNow: (c: ChatNow | null) => void;
  /** Opens the agent's own interface, where the user signs in. */
  onSignIn: () => void;
  onFork: (say?: string) => Promise<void>;
}) {
  const [now, setNow] = useState<ChatNow | null>(null);
  const [up, setUp] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [page, setPage] = useState<string | null>(null);
  const [drawn, setDrawn] = useState(DRAWN);
  const [low, setLow] = useState(true);
  const [left, setLeft] = useState<AccountLimits[] | null>(null);
  /** Too small to show how it is set while nobody writes. */
  const [short, setShort] = useState(false);
  const list = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const look = readingLook(useChoice(CHAT_SIZE), useChoice(CHAT_WIDTH), useChoice(CHAT_LETTERS), useChoice(CHAT_CONTRAST));
  const steps = useChoice(CHAT_STEPS);
  const [find, setFind] = useState<{ words: string; back: number } | null>(null);
  const write = useRef<Write>(() => {});
  const stay = useRef(true);
  const was = useRef({ top: 0, size: "" });
  const tell = useRef(onNow);
  tell.current = onNow;

  useEffect(() => {
    setNow(null);
    return followChat(
      client,
      project,
      chat,
      (c) => {
        setNow(c);
        tell.current(c);
      },
      (on) => {
        setUp(on);
        if (!on) tell.current(null);
      },
    );
  }, [client, project, chat]);

  const act = useCallback(
    async (b: ChatAct) => {
      setError(null);
      try {
        await client.chatDo(project, chat, b);
        return true;
      } catch (e) {
        setError((e as Error).message);
        return false;
      }
    },
    [client, project, chat],
  );

  const busy = !!now && isBusy(now);
  const shown = useMemo(() => shownOf(now?.entries ?? [], steps, busy), [now?.entries, steps, busy]);
  const rows = useMemo(() => rowsOf(shown), [shown]);
  // The newest first, since that is what is looked for most.
  const found = useMemo(() => (find ? holding(shown, find.words).reverse() : []), [shown, find]);
  const foundAt = found.length ? (find?.back ?? 0) % found.length : 0;
  const hit = found.length ? found[foundAt] : undefined;
  const hitRow = hit === undefined ? -1 : rows.findIndex((r) => ("tools" in r ? r.tools.some((t) => t.n === hit) : r.entry.n === hit));
  const hitKey = rows[hitRow]?.key;
  const deep = hitRow < 0 ? 0 : rows.length - hitRow;
  useLayoutEffect(() => {
    if (!hitKey) return;
    stay.current = false;
    if (deep > drawn) return setDrawn(deep + 10);
    inner.current?.querySelector(`[data-row="${hitKey}"]`)?.scrollIntoView({ block: "center" });
    // Not again as more comes: only when another place is looked at.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hitKey, drawn]);
  const workspace = now?.place ?? undefined;
  // One that leaves for the user's browser is shown to them first.
  const onPage = useCallback(
    (url: string) => (opensHere(url) ? void openLink(client, url, { place: workspace }).catch((e: Error) => setError(e.message)) : setPage(url)),
    [client, workspace],
  );
  const onBack = useCallback(
    async (e: Entry & { kind: "user" }) => {
      if (await act({ act: "rewind", entry: e.n })) write.current(e.text, "instead", e.files);
    },
    [act],
  );
  const { name = "", permissions = "ask", place } = now ?? {};
  const around = useMemo<Around>(
    () => ({ client, project, chat, name, permissions, place: place ?? undefined, say: (text) => act({ act: "say", text }) }),
    [client, project, chat, name, permissions, place, act],
  );
  const toEnd = () => {
    const el = list.current;
    if (el) el.scrollTop = el.scrollHeight;
  };
  // Whoever scrolled up is reading; else the newest stays in sight, also
  // when a text grows or the tile changes its size.
  useLayoutEffect(() => {
    const [box, el] = [list.current, inner.current];
    if (!box || !el) return;
    const watch = new ResizeObserver(() => {
      setShort((box.closest("section")?.clientHeight ?? 999) < 300);
      if (stay.current) toEnd();
    });
    watch.observe(el);
    watch.observe(box);
    return () => watch.disconnect();
  }, [now === null]);

  if (!now)
    return (
      <div className="flex h-full items-center justify-center gap-2 text-text-3">
        <PixelGlyph tone="thinking" size={11} /> {up ? "Opening" : "Waiting for Octopus"}
      </div>
    );
  return (
    <Folder value={now.folder}>
    <ViewsOf value={around}>
    <div
      data-short={short || undefined}
      style={look}
      className="chat-look group/talk flex h-full flex-col"
      onKeyDown={(e) => {
        if (!(e.ctrlKey || e.metaKey) || e.shiftKey || e.altKey || e.key.toLowerCase() !== "f") return;
        e.preventDefault();
        e.stopPropagation();
        setFind(find ?? { words: "", back: 0 });
      }}
    >
      {find && (
        <FindIn
          found={found.length}
          at={found.length - 1 - foundAt}
          words={find.words}
          onWords={(words) => setFind({ words, back: 0 })}
          onStep={(by) => found.length && setFind({ ...find, back: (foundAt - by + found.length) % found.length })}
          onClose={() => {
            setFind(null);
            write.current("", "add");
          }}
        />
      )}
      <div className="relative min-h-0 flex-1">
        <QuoteMarked within={list} onQuote={(t) => write.current(quoted(t), "add")} />
        <div
          ref={list}
          tabIndex={-1}
          onScroll={(e) => {
            const el = e.currentTarget;
            const size = `${el.clientWidth} ${el.clientHeight}`;
            // This may tell of a move from before more text came: only
            // going up means that the user reads what was said earlier.
            if (el.scrollHeight - el.scrollTop - el.clientHeight < 40) stay.current = true;
            else if (size !== was.current.size) {
              // Its tile grew or shrank, which can put it at the top.
              if (stay.current) toEnd();
            } else if (el.scrollTop < was.current.top) stay.current = false;
            was.current = { top: el.scrollTop, size };
            setLow(stay.current);
          }}
          className="h-full overflow-y-auto overflow-x-hidden px-3 outline-none"
        >
          <div ref={inner} role="log" aria-label={`Conversation with ${now.name}`} className="mx-auto flex max-w-[var(--chat-width)] flex-col gap-2 py-3">
            {rows.length > drawn && (
              <Button size="sm" variant="ghost" className="self-center" onClick={() => setDrawn(drawn + DRAWN)}>
                Show earlier
              </Button>
            )}
            {rows.length === 0 && !busy && now.status !== "failed" && now.status !== "needs_sign_in" && (
              <p className="py-6 text-center text-text-3">Say what {now.name} should do.</p>
            )}
            {rows.slice(-drawn).map((r) => (
              <div key={r.key} data-row={r.key} className={cn("flex min-w-0 flex-col", r.key === hitKey && "rounded-[8px] outline outline-2 outline-offset-4 outline-info/60")}>
                <RowView row={r} onPage={onPage} onBack={busy ? undefined : onBack} />
              </div>
            ))}
            {now.asks.map((a) => (
              <AskCard
                key={a.id}
                ask={a}
                name={now.name}
                onReply={(reply) => act({ act: "reply", ask: a.id, reply })}
                onOpen={(url) => openPage(client, url)}
              />
            ))}
            {busy && !now.asks.length && (
              <div role="status" className="flex items-center gap-2 py-1 text-text-2">
                <PixelGlyph tone={now.status === "working" ? "creating" : "thinking"} size={10} />
                {now.status === "starting"
                  ? `Starting ${now.name}`
                  : now.status === "waiting"
                    ? "Another chat works in this folder. It is next."
                    : now.stopping
                      ? "Stopping"
                      : "Working"}
              </div>
            )}
            {now.status === "needs_sign_in" && <SignIn now={now} act={act} onSignIn={onSignIn} />}
            {now.limited && !busy && <AtLimit client={client} project={project} now={now} act={act} />}
            {now.status === "failed" && (
              <Card>
                <p className="whitespace-pre-wrap break-words text-danger">{now.problem ?? `${now.name} did not start.`}</p>
                <Button size="sm" className="mt-2" onClick={() => void act({ act: "go_on" })}>
                  Try again
                </Button>
              </Card>
            )}
          </div>
        </div>
        {!low && (
          <Button
            size="sm"
            className="absolute bottom-2 left-1/2 -translate-x-1/2 shadow-[var(--shadow-float)]"
            onClick={() => {
              stay.current = true;
              toEnd();
            }}
          >
            <ArrowDown /> {now.asks.length ? "It asks you something" : "Newest"}
          </Button>
        )}
      </div>
      <div className="mx-auto w-full max-w-[calc(var(--chat-width)+24px)] shrink-0 px-2 pb-2">
        {!up && (
          <div role="status" className="px-1.5 pb-1.5 text-[12px] text-warning">
            Lost Octopus. Trying again.
          </div>
        )}
        {error && (
          <div role="alert" className="flex items-start gap-2 px-1.5 pb-1.5 text-[12px] text-danger">
            <span className="min-w-0 flex-1 whitespace-pre-wrap break-words">{error}</span>
            <IconButton label="Dismiss" className="size-5" onClick={() => setError(null)}>
              <X />
            </IconButton>
          </div>
        )}
        {left && <Left limits={left.filter((l) => l.agent === now.agent)} now={now} onClose={() => setLeft(null)} />}
        {now.plan.length > 0 && <Plan steps={now.plan} />}
        <Queue now={now} act={act} />
        <Composer client={client} project={project} now={now} active={active} act={act} write={write} onFork={onFork} onLeft={setLeft} onError={setError} />
      </div>
      {page && (
        <Shell
          title="Open this page?"
          text={`${now.name} wrote this link. It opens in your browser.`}
          action="Open"
          onAction={() => {
            setPage(null);
            void openPage(client, page).catch((e: Error) => setError(e.message));
          }}
          onClose={() => setPage(null)}
        >
          <p className="break-all rounded-[8px] border border-line bg-surface-1 p-2 font-mono text-[12px] text-text-1">{page}</p>
        </Shell>
      )}
    </div>
    </ViewsOf>
    </Folder>
  );
}

const Card = ({ children, warn }: { children: React.ReactNode; warn?: boolean }) => (
  <div className={cn("rounded-[12px] border bg-surface-2 px-3 py-2.5", warn ? "border-warning/40" : "border-line")}>{children}</div>
);

function SignIn({ now, act, onSignIn }: { now: ChatNow; act: (b: ChatAct) => Promise<boolean>; onSignIn: () => void }) {
  const here = now.logins.filter((l) => !l.terminal);
  return (
    <Card warn>
      <p className="text-text-1">{now.name} asks you to sign in.</p>
      {now.problem && <p className="mt-0.5 break-words text-[12px] text-text-3">{now.problem}</p>}
      <div className="mt-2 flex flex-wrap gap-1.5">
        {here.map((l) => (
          <Tip key={l.id} text={l.about ?? `Sign in with ${l.name}`}>
            <Button size="sm" onClick={() => void act({ act: "sign_in", method: l.id })}>
              {l.name}
            </Button>
          </Tip>
        ))}
        <Button size="sm" onClick={onSignIn}>
          <SquareTerminal /> Sign in in its terminal
        </Button>
        <Button size="sm" variant="ghost" onClick={() => void act({ act: "go_on" })}>
          I am signed in
        </Button>
      </div>
    </Card>
  );
}

type Said = Entry & { kind: "user" };
/** Puts words into the message that is written: after what is there, or
 *  instead of it. */
type Write = (text: string, how: "add" | "instead", files?: string[]) => void;
type OfRow = { onPage: (url: string) => void; onBack?: (e: Said) => void };

const RowView = memo(
  function RowView({ row, ...of }: { row: Row } & OfRow) {
    if ("tools" in row) return <Tools tools={row.tools} />;
    return <EntryView entry={row.entry} {...of} />;
  },
  (a, b) =>
    a.onPage === b.onPage &&
    a.onBack === b.onBack &&
    ("tools" in a.row
      ? "tools" in b.row && a.row.tools.length === b.row.tools.length && a.row.tools.every((t, i) => "tools" in b.row && t === b.row.tools[i])
      : "entry" in b.row && a.row.entry === b.row.entry),
);

function EntryView({ entry: e, onPage, onBack }: { entry: Entry } & OfRow) {
  switch (e.kind) {
    case "user":
      return (
        <div className="group mt-1.5 flex max-w-[92%] items-end gap-1 self-end">
          {onBack && (
            <IconButton
              label="Go back to here and say it differently"
              className="opacity-0 focus-visible:opacity-100 group-hover:opacity-100"
              onClick={() => onBack(e as Said)}
            >
              <Pencil />
            </IconButton>
          )}
          <div className="min-w-0 rounded-[14px] bg-surface-3 px-3 py-2 text-text-1">
            <div className="whitespace-pre-wrap break-words">{e.text}</div>
            {e.files.filter(isGiven).map((f) => (
              <div key={f} className="mt-1 flex items-center gap-1 text-[11px] text-text-3">
                <FileText className="size-3 shrink-0" /> <span className="min-w-0 truncate">{plainName(f)}</span>
              </div>
            ))}
            {e.images > 0 && <div className="mt-1 text-[11px] text-text-3">{e.images === 1 ? "1 picture" : `${e.images} pictures`}</div>}
          </div>
        </div>
      );
    case "agent":
      return (
        <div className="group relative">
          <Markdown text={e.text} className="md-chat" onPage={onPage} />
          <div className="absolute -bottom-1 right-0 flex rounded-full bg-surface-1 opacity-0 focus-within:opacity-100 group-hover:opacity-100 has-[[aria-pressed=true]]:opacity-100">
            <Aloud text={e.text} />
            <IconButton label="Copy" onClick={() => void navigator.clipboard.writeText(e.text)}>
              <Copy />
            </IconButton>
          </div>
        </div>
      );
    case "thought":
      return (
        <Fold label="Thought">
          <div className="whitespace-pre-wrap break-words text-[12px] text-text-3">{e.text}</div>
        </Fold>
      );
    case "tool":
      return <ToolRow tool={e} />;
    case "notice":
      return (
        <div className={cn("whitespace-pre-wrap break-words text-[12px]", e.bad ? "text-warning" : "text-text-3")}>{e.text}</div>
      );
    case "view":
      return <ServerViewCard id={e.id} server={e.server} title={e.title} />;
    case "asked":
      return (
        <div className="flex items-start gap-2 text-[12px] text-text-3">
          <Check className="mt-0.5 size-3.5 shrink-0" />
          <span className="min-w-0 break-words">
            {/[?.!:]$/.test(e.title) ? e.title : `${e.title}:`} <span className="text-text-2">{e.answer}</span>
          </span>
        </div>
      );
  }
}

/** A line that opens to more. What is in it is made when it is opened. */
function Fold({
  label,
  icon,
  end,
  children,
}: {
  label: React.ReactNode;
  icon?: React.ReactNode;
  end?: React.ReactNode;
  children: React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className="min-w-0">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="flex w-full items-center gap-2 rounded-[8px] py-0.5 text-left text-[12px] text-text-3 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60 [&_svg]:size-3.5 [&_svg]:shrink-0"
      >
        {icon}
        <span className="min-w-0 truncate">{label}</span>
        {end}
        <ChevronRight className={cn("transition-transform", open && "rotate-90")} />
      </button>
      {open && <div className="ml-[7px] mt-1 flex min-w-0 flex-col gap-1.5 border-l border-line pl-3">{children}</div>}
    </div>
  );
}

const ICONS: Record<string, typeof Wrench> = {
  read: FileText,
  edit: Pencil,
  delete: Trash2,
  search: Search,
  execute: SquareTerminal,
  fetch: Globe,
};

const Tools = ({ tools }: { tools: (Entry & Tool)[] }) => (
  <Fold icon={<Check />} label={summed(tools)}>
    {tools.map((t) => (
      <ToolRow key={t.n} tool={t} />
    ))}
  </Fold>
);

function ToolRow({ tool: t }: { tool: Tool }) {
  const Icon = ICONS[t.does] ?? Wrench;
  const runs = t.status === "pending" || t.status === "in_progress";
  const lines = useMemo(() => t.diffs.flatMap(changed), [t.diffs]);
  const count = (kind: string) => lines.filter((l) => l.kind === kind).length;
  const [added, gone] = [count("add"), count("del")];
  const state = t.status === "failed" ? "Failed" : t.status === "stopped" ? "Stopped" : null;
  const empty = !t.command && !t.diffs.length && !t.output && !t.paths.length;
  const label = <span className={runs ? "text-text-2" : undefined}>{t.title || "Working"}</span>;
  const end = (
    <>
      {added > 0 && <span className="shrink-0 font-mono text-success">+{added}</span>}
      {gone > 0 && <span className="shrink-0 font-mono text-danger">-{gone}</span>}
      {state && <span className={cn("shrink-0", t.status === "failed" ? "text-danger" : "text-text-3")}>{state}</span>}
    </>
  );
  const icon = runs ? <PixelGlyph tone="creating" size={9} className="mx-[2px]" /> : <Icon />;
  if (empty)
    return (
      <div className="flex items-center gap-2 py-0.5 text-[12px] text-text-3 [&_svg]:size-3.5 [&_svg]:shrink-0">
        {icon}
        <span className="min-w-0 truncate">{label}</span>
        {end}
      </div>
    );
  return (
    <Fold icon={icon} label={label} end={end}>
      {t.command && <Text>{`$ ${t.command}`}</Text>}
      {!t.diffs.length && !t.command && t.paths.map((p) => <PathOf key={p} path={p} />)}
      {t.diffs.map((d, i) => (
        <Changed key={i} change={d} />
      ))}
      {t.output && <Text dim>{t.output}</Text>}
    </Fold>
  );
}

const PathOf = ({ path }: { path: string }) => (
  <span className="truncate font-mono text-[11px] text-text-3" title={path}>
    {within(path, useContext(Folder))}
  </span>
);

const Text = ({ children, dim }: { children: string; dim?: boolean }) => (
  <pre
    tabIndex={0}
    className={cn(
      "max-h-64 overflow-auto whitespace-pre-wrap break-words rounded-[8px] border border-line bg-bg px-2.5 py-1.5 font-mono text-[11px] leading-relaxed outline-none focus-visible:ring-2 focus-visible:ring-info/60",
      dim ? "text-text-2" : "text-text-1",
    )}
  >
    {children}
  </pre>
);

function Plan({ steps }: { steps: ChatNow["plan"] }) {
  const done = steps.filter((s) => s.status === "completed").length;
  const at = steps.find((s) => s.status === "in_progress") ?? steps.find((s) => s.status !== "completed");
  return (
    <div className="mb-1.5 max-h-48 overflow-y-auto rounded-[12px] border border-line bg-surface-2 px-2.5 py-1">
      <Fold label={at ? <span className="text-text-2">{at.text}</span> : "The plan is done"} end={<span className="ml-auto shrink-0">{done} of {steps.length}</span>}>
        <ol className="flex flex-col gap-1 pb-1 text-[12px]">
          {steps.map((s, i) => (
            <li key={i} className={cn("flex items-start gap-2", s.status === "completed" ? "text-text-3" : "text-text-1")}>
              <span aria-label={s.status === "completed" ? "Done" : s.status === "in_progress" ? "Now" : "To do"} className="mt-0.5 shrink-0 [&_svg]:size-3">
                {s.status === "completed" ? <Check /> : s.status === "in_progress" ? <CircleDot /> : <Circle />}
              </span>
              <span className="min-w-0 break-words">{s.text}</span>
            </li>
          ))}
        </ol>
      </Fold>
    </div>
  );
}

/** What is left to it, where it was asked for. */
function Left({ limits, now, onClose }: { limits: AccountLimits[]; now: ChatNow; onClose: () => void }) {
  const full = fullness(now);
  return (
    <section aria-label="What is left of its limits" className="relative mb-1.5 flex max-h-72 flex-col gap-2 overflow-y-auto">
      {limits.map((l) => (
        <LimitCard key={l.account ?? ""} l={l} />
      ))}
      {!limits.length && (
        <p className="rounded-[12px] border border-line bg-surface-2 px-3 py-2.5 pr-9 text-[12px] text-text-3">
          Nothing is known of its limits yet. Some agents tell them only as they work, and some never do.
        </p>
      )}
      {full && <p className="px-1.5 text-[12px] text-text-3">{full.text}</p>}
      <IconButton label="Close" className="absolute right-1.5 top-1.5 size-6" onClick={onClose}>
        <X />
      </IconButton>
    </section>
  );
}

/** Messages that wait for it to be done. */
function Queue({ now, act }: { now: ChatNow; act: (b: ChatAct) => Promise<boolean> }) {
  if (!now.queue.length) return null;
  return (
    <div className="mb-1.5 flex max-h-52 flex-col gap-1 overflow-y-auto">
      {now.paused && (
        <div className="flex items-center gap-2 px-1.5 text-[12px] text-warning">
          <span className="min-w-0 flex-1">It stopped. {now.queue.length === 1 ? "This message waits." : "These messages wait."}</span>
          <Button size="sm" onClick={() => void act({ act: "go_on" })}>
            Go on
          </Button>
        </div>
      )}
      {now.queue.length > 1 && (
        <Button size="sm" variant="ghost" className="h-6 shrink-0 self-end" onClick={() => void act({ act: "send_all" })}>
          <Zap /> {now.status === "working" ? "Stop what it does and send all as one" : "Send all as one"}
        </Button>
      )}
      <ol aria-label="Messages that wait" className="flex flex-col gap-1">
        {now.queue.map((m, i) => (
          <QueueCard key={m.id} message={m} at={i} working={now.status === "working"} act={act} />
        ))}
      </ol>
    </div>
  );
}

function QueueCard({
  message: m,
  at,
  working,
  act,
}: {
  message: Waiting;
  at: number;
  working: boolean;
  act: (b: ChatAct) => Promise<boolean>;
}) {
  const [text, setText] = useState<string | null>(null);
  const save = async () => {
    if (text?.trim() && (text === m.text || (await act({ act: "edit", message: m.id, text })))) setText(null);
  };
  return (
    <li className="flex items-start gap-1 rounded-[12px] border border-line bg-surface-2 py-1 pl-2.5 pr-1 text-[12px]">
      {text === null ? (
        <span className="line-clamp-2 min-w-0 flex-1 whitespace-pre-wrap break-words py-1 text-text-2">
          {m.text}
          {m.images > 0 && <span className="text-text-3"> ({m.images === 1 ? "1 picture" : `${m.images} pictures`})</span>}
        </span>
      ) : (
        <textarea
          autoFocus
          aria-label="Change the message"
          rows={Math.min(5, text.split("\n").length)}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape") setText(null);
            if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
              e.preventDefault();
              void save();
            }
          }}
          className="min-w-0 flex-1 resize-none bg-transparent py-1 text-text-1 outline-none"
        />
      )}
      {text === null ? (
        <>
          {at > 0 && (
            <IconButton label="Before the one above" className="size-6" onClick={() => void act({ act: "move", message: m.id, to: at - 1 })}>
              <ArrowUp />
            </IconButton>
          )}
          <IconButton
            label={working ? "Stop what it does and send this now" : "Send this next"}
            className="size-6"
            onClick={() => void act({ act: "send_now", message: m.id })}
          >
            <Zap />
          </IconButton>
          <IconButton label="Change it" className="size-6" onClick={() => setText(m.text)}>
            <Pencil />
          </IconButton>
          <IconButton label="Take it out" className="size-6" onClick={() => void act({ act: "remove", message: m.id })}>
            <X />
          </IconButton>
        </>
      ) : (
        <IconButton label="Keep the change" className="size-6" disabled={!text.trim()} onClick={() => void save()}>
          <Check />
        </IconButton>
      )}
    </li>
  );
}

type Idea = { key: string; name: string; about?: string; put: string; file?: boolean; run?: () => void };

function Composer({
  client,
  project,
  now,
  active,
  act,
  write,
  onFork,
  onLeft,
  onError,
}: {
  client: Client;
  project: string;
  now: ChatNow;
  active: boolean;
  act: (b: ChatAct) => Promise<boolean>;
  write: React.RefObject<Write>;
  onFork: (say?: string) => Promise<void>;
  onLeft: (limits: AccountLimits[]) => void;
  onError: (why: string | null) => void;
}) {
  const [text, setText] = useState(() => localStorage.getItem(draftKey(now.id)) ?? "");
  const [caret, setCaret] = useState(0);
  const [picked, setPicked] = useState<string[]>([]);
  const [pictures, setPictures] = useState<Picture[]>([]);
  const [found, setFound] = useState<Idea[]>([]);
  /** Files it is given that are not of its folder, by path. */
  const [given, setGiven] = useState<string[]>([]);
  const [recalled, setRecalled] = useState<number | null>(null);
  const [aside, setAside] = useState(false);
  /** Ctrl Shift V puts a long text into the message as it is. */
  const whole = useRef(false);
  const host = useRef<Promise<"github" | "gitlab" | null> | null>(null);
  const [idea, setIdea] = useState(0);
  const [hushed, setHushed] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const box = useRef<HTMLTextAreaElement>(null);
  const choose = useRef<HTMLInputElement>(null);
  const working = now.status === "working" || now.status === "waiting";
  const keys = useSyncExternalStore(onSendKeys, sendKeys);

  useEffect(() => {
    if (text) localStorage.setItem(draftKey(now.id), text);
    else forgetDraft(now.id);
  }, [now.id, text]);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const fit = () => {
      el.style.height = "0";
      el.style.height = `${Math.min(el.scrollHeight, 180)}px`;
    };
    fit();
    // Other lines at another width, and none while the grid is hidden.
    let width = el.clientWidth;
    const watch = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      fit();
    });
    watch.observe(el);
    return () => watch.disconnect();
  }, [text]);
  useEffect(() => {
    const el = box.current;
    // What is typed into a dialog over it stays there.
    const at = document.activeElement;
    if (active && el && !el.closest("section")?.contains(at) && !at?.closest("[role=dialog]")) el.focus({ preventScroll: true });
  }, [active]);

  const at = typing(text, caret);
  const what = at && at.what !== "command" && at.word ? at.what : null;
  const word = what ? at!.word : "";
  useEffect(() => {
    if (!what) return setFound([]);
    let gone = false;
    const look = async (): Promise<Idea[]> => {
      if (what === "file") {
        const [files, chats, projects] = await Promise.all([
          client.chatFiles(project, now.id, word),
          client.chats(project).catch(() => []),
          client.projects().catch(() => []),
        ]);
        const has = (s?: string | null) => !!s?.toLowerCase().includes(word.toLowerCase());
        const like = chats.filter((c) => c.id !== now.id && has(c.title));
        const others = projects.filter((p) => p.id !== project && has(p.name));
        return [
          ...files.map((f) => ({ key: f, name: f, put: `@${f} `, file: true })),
          ...like.slice(0, 5).map((c) => ({
            key: `chat:${c.id}`,
            name: c.title!,
            about: `Chat with ${c.name}`,
            put: `the chat "${c.title}" (octopus chat read ${c.id}) `,
          })),
          ...others.slice(0, 5).map((p) => ({
            key: `project:${p.id}`,
            name: p.name,
            about: `Project in ${p.repo}`,
            put: `the project "${p.name}" (${p.repo}) `,
          })),
        ];
      }
      host.current ??= client.git(project, now.place ?? "").then(
        (g) => g.host,
        () => null,
      );
      const at = await host.current;
      if (!at) return [];
      const [issues, pulls] = await Promise.all([
        client.issues(project, at, word).catch(() => []),
        client.pulls(project, now.place ?? "", word).then(
          (p) => p.pulls,
          () => [],
        ),
      ]);
      return [
        ...issues.slice(0, 10).map((i) => ({ key: i.url, name: i.key, about: i.title, put: named(i) })),
        ...pulls.slice(0, 10).map((p) => ({ key: p.url, name: `#${p.number}`, about: p.title, put: named({ ...p, key: `#${p.number}` }) })),
      ];
    };
    const timer = setTimeout(
      () =>
        look().then(
          (f) => !gone && setFound(f),
          () => {},
        ),
      what === "file" ? 120 : 350,
    );
    return () => {
      gone = true;
      clearTimeout(timer);
    };
  }, [client, project, now.id, now.place, what, word]);

  const put = (next: string) => {
    setText(next);
    setCaret(next.length);
    requestAnimationFrame(() => {
      box.current?.focus();
      box.current?.setSelectionRange(next.length, next.length);
    });
  };
  write.current = (t, how, files) => {
    // What is there already is not lost for it.
    if (how === "instead") {
      if (text.trim()) putAside(text);
      setPicked(files?.filter((f) => !isGiven(f)) ?? []);
      setGiven(files?.filter(isGiven) ?? []);
      return put(t);
    }
    put(t && text.trim() ? `${text.trimEnd()}\n\n${t}` : text + t);
  };

  const own = ownCommands(now);
  const ideas: Idea[] = !at
    ? []
    : at.what !== "command"
      ? [
          ...found,
          // One of its models is not named to it: it goes on with that one.
          ...(what === "file" ? modelsLike(now.settings, word) : []).map(({ setting, value, name }) => ({
            key: `model:${value}`,
            name,
            about: "Go on with this model",
            put: "",
            run: () => void act({ act: "set", setting, value }),
          })),
        ]
      : [...own, ...now.commands]
          .filter((c) => c.name.toLowerCase().includes(at.word.toLowerCase()))
          .sort((a, b) => Number(b.name.startsWith(at.word)) - Number(a.name.startsWith(at.word)))
          .slice(0, 50)
          .map((c) => ({ key: c.name, name: `/${c.name}`, about: c.about, put: `/${c.name} ` }));
  const token = at ? `${at.what}:${at.word}` : null;
  const offers = ideas.length > 0 && hushed !== token;
  const chosen = Math.min(idea, ideas.length - 1);
  const list = useRef<HTMLUListElement>(null);
  const [room, setRoom] = useState(224);
  // A low tile cuts off what is higher than it.
  useLayoutEffect(() => {
    const over = list.current?.parentElement;
    const tile = over?.closest("section");
    if (!offers || !over || !tile) return;
    setRoom(Math.max(64, Math.min(224, over.getBoundingClientRect().top - tile.getBoundingClientRect().top - 8)));
  }, [offers, text]);
  useEffect(() => {
    if (offers) document.getElementById(`idea-${now.id}-${chosen}`)?.scrollIntoView({ block: "nearest" });
  }, [offers, chosen, now.id]);
  useEffect(() => setIdea(0), [token]);

  const take = (i: Idea) => {
    if (!at) return;
    const next = text.slice(0, at.from) + i.put + text.slice(caret);
    if (i.file) setPicked([...picked, i.key]);
    i.run?.();
    setText(next);
    const end = at.from + i.put.length;
    setCaret(end);
    requestAnimationFrame(() => {
      box.current?.focus();
      box.current?.setSelectionRange(end, end);
    });
  };

  const add = async (all: Iterable<File>) => {
    onError(null);
    const seen = (f: File) => now.can.images && /^image\/(png|jpeg|gif|webp)$/.test(f.type);
    const shown = [...all].filter(seen);
    const others = [...all].filter((f) => !seen(f));
    if (pictures.length + shown.length > PICTURES) return onError(`At most ${PICTURES} pictures go with a message.`);
    if (given.length + others.length > FILES) return onError(`At most ${FILES} files go with a message.`);
    try {
      const read = await Promise.all(shown.map(pictureOf));
      setPictures((p) => [...p, ...read].slice(0, PICTURES));
      for (const f of others) {
        const path = await client.chatDrop(project, now.id, f, f.name);
        setGiven((g) => [...g, path]);
      }
    } catch (e) {
      onError((e as Error).message);
    }
  };

  const empty = !text.trim() && !pictures.length && !given.length;
  const say = async (first: boolean) => {
    const said = text.trim();
    if (sending || empty) return;
    setSending(true);
    onError(null);
    const was = { text, pictures, picked, given };
    setText("");
    setPictures([]);
    setPicked([]);
    setGiven([]);
    setRecalled(null);
    let sent = false;
    try {
      const command = /^\/(fork|plan|default|usage|stash)(?:\s+([\s\S]*))?$/.exec(said);
      const mine = command && own.some((o) => o.name === command[1]) ? command[1] : null;
      const rest = command?.[2]?.trim() ?? "";
      const images = was.pictures;
      if (mine === "fork") {
        await onFork(rest || undefined);
        sent = true;
      } else if (mine === "usage") {
        onLeft((await client.usage(1)).limits);
        sent = true;
      } else if (mine === "stash") {
        if (rest) putAside(rest);
        setAside(true);
        sent = true;
      } else {
        const mode = mine === "plan" ? planMode(now.settings) : mine === "default" ? workMode(now.settings) : null;
        const words = mode ? rest : said;
        const set = !mode || (await act({ act: "set", setting: mode.setting.id, value: mode.value }));
        sent =
          set &&
          ((!words && !images.length && !was.given.length) ||
            (await act({ act: "say", text: words, files: [...stillNamed(words, was.picked), ...was.given], images, now: first })));
      }
    } catch (e) {
      onError((e as Error).message);
    }
    if (!sent) {
      // What was typed since stays too.
      setText((t) => (t ? `${was.text}\n${t}` : was.text));
      setPictures(was.pictures);
      setPicked(was.picked);
      setGiven(was.given);
    }
    setSending(false);
  };

  const full = fullness(now);
  const roomy = (full?.part ?? 0) > 0.7 && !isBusy(now) && now.commands.some((c) => c.name === "compact");
  const order = ["model", "mode", "thought_level"];
  const rank = (s: Setting) => (order.indexOf(s.category ?? "") + order.length + 1) % (order.length + 1);
  const settings = [...now.settings].sort((a, b) => rank(a) - rank(b));
  const may = MAY.find(([m]) => m === now.permissions);
  return (
    <div
      className="group/say relative flex flex-wrap items-end rounded-[14px] border border-line bg-surface-3 focus-within:border-line-strong"
      onDragOver={(e) => {
        if (!e.dataTransfer.types.includes("Files")) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = "copy";
      }}
      onDrop={(e) => {
        if (!e.dataTransfer.files.length) return;
        e.preventDefault();
        void add(e.dataTransfer.files);
      }}
    >
      {offers && (
        <ul
          ref={list}
          id={`ideas-${now.id}`}
          role="listbox"
          aria-label={at?.what === "file" ? "Files and chats" : at?.what === "issue" ? "Issues and pull requests" : "Commands"}
          className="absolute inset-x-0 bottom-full z-20 mb-1 overflow-y-auto rounded-[12px] border border-line-strong bg-surface-2 p-1 shadow-[var(--shadow-float)]"
          style={{ maxHeight: room }}
        >
          {ideas.map((i, n) => (
            <li
              key={i.key}
              id={`idea-${now.id}-${n}`}
              role="option"
              aria-selected={n === chosen}
              onPointerDown={(e) => {
                e.preventDefault();
                take(i);
              }}
              className={cn(
                "flex cursor-default items-baseline gap-2.5 rounded-[8px] px-2.5 py-1.5 text-[12px]",
                n === chosen ? "bg-surface-3 text-text-1" : "text-text-2 hover:bg-surface-3",
              )}
            >
              <span className={cn("font-mono", i.about ? "shrink-0" : "min-w-0 truncate")}>{i.name}</span>
              {i.about && <span className="min-w-0 truncate text-text-3">{i.about}</span>}
            </li>
          ))}
        </ul>
      )}
      {aside && (
        <div className="w-full px-1.5 pt-1.5">
          <Aside
            onTake={(t) => {
              setAside(false);
              put(text.trim() ? `${text.trimEnd()}\n\n${t}` : t);
            }}
            onClose={() => {
              setAside(false);
              box.current?.focus();
            }}
          />
        </div>
      )}
      {given.length > 0 && (
        <ul aria-label="Files that go along" className="flex w-full flex-wrap gap-1.5 px-2.5 pt-2.5">
          {given.map((f) => (
            <li key={f} className="flex h-7 max-w-full items-center gap-1.5 rounded-[8px] border border-line bg-surface-2 pl-2 text-[12px] text-text-2">
              <FileText className="size-3.5 shrink-0 text-text-3" />
              <span className="min-w-0 truncate">{plainName(f)}</span>
              <IconButton label="Leave this file out" className="size-6" onClick={() => setGiven(given.filter((x) => x !== f))}>
                <X />
              </IconButton>
            </li>
          ))}
        </ul>
      )}
      {pictures.length > 0 && (
        <div className="flex w-full flex-wrap gap-1.5 px-2.5 pt-2.5">
          {pictures.map((p, i) => (
            <span key={i} className="group relative">
              <img src={`data:${p.mime};base64,${p.data}`} alt={`Picture ${i + 1}`} className="size-14 rounded-[8px] border border-line object-cover" />
              <IconButton
                label="Leave this picture out"
                className="absolute -right-1.5 -top-1.5 size-5 border border-line bg-surface-2"
                onClick={() => setPictures(pictures.filter((_, k) => k !== i))}
              >
                <X />
              </IconButton>
            </span>
          ))}
        </div>
      )}
      <textarea
        ref={box}
        rows={1}
        value={text}
        aria-label={`Message to ${now.name}`}
        aria-autocomplete="list"
        aria-controls={offers ? `ideas-${now.id}` : undefined}
        aria-activedescendant={offers ? `idea-${now.id}-${chosen}` : undefined}
        placeholder={working ? "Say what comes next" : `Message ${now.name}`}
        onChange={(e) => {
          setText(e.target.value);
          setCaret(e.target.selectionStart);
          setHushed(null);
        }}
        onSelect={(e) => setCaret(e.currentTarget.selectionStart)}
        onPaste={(e) => {
          const long = e.clipboardData.getData("text/plain");
          if (long.length > LONG_PASTE && !whole.current) {
            e.preventDefault();
            return void add([new File([long], "pasted.txt", { type: "text/plain" })]);
          }
          if (!e.clipboardData.files.length || e.clipboardData.types.includes("text/plain")) return;
          e.preventDefault();
          void add(e.clipboardData.files);
        }}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing) return;
          whole.current = e.shiftKey && e.key.toLowerCase() === "v";
          const send = sends(e, keys);
          if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "s") {
            e.preventDefault();
            e.stopPropagation();
            if (!text.trim()) return setAside(!aside);
            putAside(text);
            return put("");
          }
          if (offers) {
            const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
            if (step) {
              e.preventDefault();
              return setIdea((chosen + step + ideas.length) % ideas.length);
            }
            if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              return setHushed(token);
            }
            // A command that is all there is sent as it is.
            const whole = ideas[chosen]?.name === text;
            const enter = e.key === "Enter" && (send === "send" || !send) && !e.shiftKey && !e.ctrlKey && !e.metaKey;
            if ((enter && !whole) || e.key === "Tab") {
              e.preventDefault();
              return ideas[chosen] && take(ideas[chosen]);
            }
          }
          const last = now.queue.at(-1);
          if (e.key === "ArrowUp" && e.altKey && !text.trim() && last && !last.images) {
            e.preventDefault();
            return void act({ act: "remove", message: last.id }).then((ok) => ok && write.current(last.text, "instead", last.files));
          }
          const step = { ArrowUp: 1, ArrowDown: -1 }[e.key] as 1 | -1 | undefined;
          if (step && !e.shiftKey && !e.ctrlKey && !e.altKey && !e.metaKey) {
            const el = e.currentTarget;
            // Within several lines the arrows move as they always do.
            const edge = el.selectionStart === el.selectionEnd && (step > 0 ? !text.slice(0, el.selectionStart).includes("\n") : !text.slice(el.selectionEnd).includes("\n"));
            const r = edge ? recall(saidBefore(now.entries), recalled, text, step) : null;
            if (r) {
              e.preventDefault();
              setRecalled(r.at < 0 ? null : r.at);
              return put(r.text);
            }
          }
          if (send) {
            e.preventDefault();
            void say(send === "now");
          } else if (e.key === "Enter" && (e.ctrlKey || e.altKey || e.metaKey)) {
            // With these a field begins no line by itself.
            e.preventDefault();
            document.execCommand("insertText", false, "\n");
          }
        }}
        className="block min-w-0 flex-[1_0_60%] resize-none bg-transparent px-3 pb-1 pt-2.5 group-data-[short]/talk:pb-2 leading-relaxed text-text-1 outline-none placeholder:text-text-3"
      />
      <div className="flex w-full items-end gap-0.5 px-1.5 pb-1.5 group-data-[short]/talk:w-auto group-data-[short]/talk:group-focus-within/say:w-full">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-0.5 group-data-[short]/talk:hidden group-data-[short]/talk:group-focus-within/say:flex">
          <input
            ref={choose}
            type="file"
            hidden
            multiple
            onChange={(e) => {
              // The list empties with the field.
              const all = [...(e.target.files ?? [])];
              e.target.value = "";
              void add(all);
            }}
          />
          <IconButton label="Add files or pictures" onClick={() => choose.current?.click()}>
            <Paperclip />
          </IconButton>
          <Pill
            name="What it may do without asking"
            icon={<Shield />}
            slim
            now={may?.[1] ?? now.permissions}
            warn={now.permissions === "full"}
          >
            {MAY.map(([m, name, about]) => (
              <DropdownMenuChoice key={m} chosen={m === now.permissions} title={about} onSelect={() => void act({ act: "permissions", mode: m })}>
                {name}
              </DropdownMenuChoice>
            ))}
          </Pill>
          {settings.map((s) => (
            <SettingPill key={s.id} setting={s} onSet={(value) => void act({ act: "set", setting: s.id, value })} />
          ))}
        </div>
        <MicButton field={box} />
        {roomy && (
          <Tip text="Have it sum up what was said, to go on with room" side="top">
            <Button size="sm" variant="ghost" className="h-7 shrink-0" onClick={() => void act({ act: "say", text: "/compact" })}>
              Make room
            </Button>
          </Tip>
        )}
        {full && (
          <Tip text={full.text} side="top">
            <span tabIndex={0} role="img" aria-label={full.text} className="grid size-7 shrink-0 place-items-center rounded-full">
              <svg viewBox="0 0 16 16" className="size-4 -rotate-90">
                <circle cx="8" cy="8" r="6" fill="none" strokeWidth="2.5" className="stroke-line-strong" />
                <circle
                  cx="8"
                  cy="8"
                  r="6"
                  fill="none"
                  strokeWidth="2.5"
                  pathLength={100}
                  strokeDasharray={`${full.part * 100} 100`}
                  className={full.part > 0.85 ? "stroke-warning" : "stroke-text-2"}
                />
              </svg>
            </span>
          </Tip>
        )}
        {isBusy(now) && (
          <IconButton label={now.stopping ? "End its program" : "Stop"} side="top" onClick={() => void act({ act: "stop" })}>
            <Square className="fill-current" />
          </IconButton>
        )}
        <Tip text={working ? `Send it after this. ${SENDS[keys][1]} stops what it does and sends it now` : "Send"} keys={SENDS[keys][0]} side="top">
          <Button
            size="icon"
            variant="default"
            className="size-7 shrink-0"
            aria-label="Send"
            disabled={sending || empty}
            onClick={() => void say(false)}
          >
            <CornerDownLeft className="size-3.5" />
          </Button>
        </Tip>
      </div>
    </div>
  );
}

function Pill({
  name,
  now,
  icon,
  slim,
  warn,
  children,
}: {
  name: string;
  now: string;
  icon?: React.ReactNode;
  /** Only its icon where there is little room. */
  slim?: boolean;
  warn?: boolean;
  children: React.ReactNode;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          aria-label={`${name}: ${now}`}
          title={name}
          className={cn(
            "flex h-7 min-w-0 max-w-44 items-center gap-1 rounded-full px-2 text-[12px] outline-none hover:bg-surface-2 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60 [&_svg]:size-3 [&_svg]:shrink-0",
            warn ? "text-warning" : "text-text-2",
          )}
        >
          {icon}
          <span className={cn("truncate", slim && !warn && "hidden @md:inline")}>{now}</span>
          <ChevronDown className="hidden @md:block" />
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" side="top" className="max-h-80 max-w-80 overflow-y-auto">
        <DropdownMenuLabel>{name}</DropdownMenuLabel>
        {children}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function SettingPill({ setting: s, onSet }: { setting: Setting; onSet: (v: string | boolean) => void }) {
  if (!s.values.length) {
    const on = s.now === true;
    return (
      <button
        type="button"
        aria-pressed={on}
        title={s.about ?? s.name}
        onClick={() => onSet(!on)}
        className={cn(
          "h-7 max-w-44 truncate rounded-full px-2 text-[12px] outline-none group-data-[short]/talk:hidden hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
          on ? "bg-surface-2 text-text-1" : "text-text-3",
        )}
      >
        {s.name}
      </button>
    );
  }
  const now = s.values.find((v) => v.value === s.now);
  return (
    <Pill name={s.name} now={now?.name ?? String(s.now ?? s.name)}>
      {s.values.map((v, i) => (
        <div key={v.value}>
          {v.group && v.group !== s.values[i - 1]?.group && <DropdownMenuLabel>{v.group}</DropdownMenuLabel>}
          <DropdownMenuChoice chosen={v.value === s.now} title={v.about ?? undefined} onSelect={() => v.value !== s.now && onSet(v.value)}>
            {v.name}
          </DropdownMenuChoice>
        </div>
      ))}
    </Pill>
  );
}
