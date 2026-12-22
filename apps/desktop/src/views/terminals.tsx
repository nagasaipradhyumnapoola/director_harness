import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { Bot, Gauge, KeyRound, Plus, SquareTerminal, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Field, Segments, Shell, useRequest } from "@/components/form";
import { LiveDot } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import type { Client, HostRow, Launchers, Load, Project, QuickCommand, TerminalInfo } from "@/lib/api";
import { cpu, type LinkState, memory, memoryLimit, TerminalLink } from "@/lib/terminal";
import { cn } from "@/lib/utils";
import { SecretsDialog } from "@/views/secrets";

/** How often the Resource Manager looks again. */
const LOOK_MS = 3000;

/** The choice that adds a quick command instead of opening a saved one. */
const NEW = "\u0000new";

/** The size a program starts with; the view sends its own at once. */
const START = { cols: 100, rows: 30 };

const THEME = {
  background: "#0a0a0b",
  foreground: "#f4f4f5",
  cursor: "#f4f4f5",
  cursorAccent: "#0a0a0b",
  selectionBackground: "rgba(59,130,246,0.35)",
  black: "#1f1f23",
  red: "#f87171",
  green: "#34d399",
  yellow: "#fbbf24",
  blue: "#60a5fa",
  magenta: "#f472b6",
  cyan: "#22d3ee",
  white: "#d4d4d8",
  brightBlack: "#71717a",
  brightRed: "#fca5a5",
  brightGreen: "#6ee7b7",
  brightYellow: "#fde68a",
  brightBlue: "#93c5fd",
  brightMagenta: "#f9a8d4",
  brightCyan: "#67e8f9",
  brightWhite: "#fafafa",
};

/** Shells and agents, here and on the user's machines. They belong to the
 *  server: leaving this view ends nothing. */
export function TerminalsView({ client, project }: { client: Client; project: Project }) {
  const [tabs, setTabs] = useState<TerminalInfo[] | null>(null);
  const [current, setCurrent] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [secrets, setSecrets] = useState(false);
  const [resources, setResources] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(
    () =>
      client
        .terminals(project.id)
        .then(setTabs)
        .catch((e: Error) => setError(e.message)),
    [client, project.id],
  );
  useEffect(() => void refresh(), [refresh]);

  const shown = tabs?.find((t) => t.id === current) ?? tabs?.at(-1) ?? null;
  const close = (t: TerminalInfo) =>
    client
      .closeTerminal(project.id, t.id)
      .catch((e: Error) => setError(e.message))
      .then(refresh);

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-12 shrink-0 items-center gap-1 border-b border-line px-3">
        <div role="tablist" aria-label="Terminals" className="flex min-w-0 items-center gap-1 overflow-x-auto">
          {tabs?.map((t) => (
            <div
              key={t.id}
              className={cn(
                "flex h-8 shrink-0 items-center rounded-[8px] text-text-2 hover:bg-surface-2 hover:text-text-1",
                t.id === shown?.id && "bg-surface-3 text-text-1",
              )}
            >
              <button
                role="tab"
                aria-selected={t.id === shown?.id}
                onClick={() => setCurrent(t.id)}
                className="flex h-full items-center gap-2 rounded-[8px] pl-2.5 pr-1 text-[12px] outline-none focus-visible:ring-2 focus-visible:ring-info/60"
              >
                {t.kind === "agent" ? <Bot className="size-3.5" /> : <SquareTerminal className="size-3.5" />}
                {t.title}
                {!t.running &&
                  (t.ended_because ? (
                    <span className="text-warning" title={`Director ended it: ${t.ended_because}.`}>
                      over memory
                    </span>
                  ) : (
                    <span className="text-text-3">ended</span>
                  ))}
              </button>
              <button
                aria-label={t.running ? `End ${t.title}` : `Close ${t.title}`}
                title={t.running ? "End it and close" : "Close"}
                onClick={() => void close(t)}
                className="mr-1 rounded-full p-1 text-text-3 hover:bg-surface-3 hover:text-text-1"
              >
                <X className="size-3" />
              </button>
            </div>
          ))}
        </div>
        <button
          aria-label="New terminal"
          title="New terminal"
          onClick={() => setAdding(true)}
          className="rounded-full p-1.5 text-text-3 hover:bg-surface-3 hover:text-text-1"
        >
          <Plus className="size-4" />
        </button>
        <Button variant="ghost" className="ml-auto h-8 shrink-0" onClick={() => setResources(true)}>
          <Gauge /> Resources
        </Button>
        <Button variant="ghost" className="h-8 shrink-0" onClick={() => setSecrets(true)}>
          <KeyRound /> Secrets
        </Button>
      </div>
      {error && (
        <div role="alert" className="border-b border-line px-5 py-2 text-danger">
          {error}
        </div>
      )}
      <div className="min-h-0 flex-1">
        {shown ? (
          <Screen key={shown.id} client={client} project={project.id} terminal={shown} onEnded={refresh} />
        ) : (
          tabs && (
            <div className="grid h-full place-items-center">
              <div className="text-center">
                <div className="text-[15px] font-semibold text-text-1">No terminal open</div>
                <p className="mt-1 max-w-80 text-text-2">
                  Run a shell or an agent in this project. It keeps running while you are in another view.
                </p>
                <Button variant="default" className="mt-4" onClick={() => setAdding(true)}>
                  <Plus /> New terminal
                </Button>
              </div>
            </div>
          )
        )}
      </div>
      {resources && (
        <ResourcesDialog
          client={client}
          onClose={() => {
            setResources(false);
            void refresh();
          }}
        />
      )}
      {secrets && <SecretsDialog client={client} project={project} onClose={() => setSecrets(false)} />}
      {adding && (
        <NewTerminalDialog
          client={client}
          project={project}
          onClose={() => setAdding(false)}
          onOpened={(t) => {
            setAdding(false);
            setError(null);
            setCurrent(t.id);
            void refresh();
          }}
        />
      )}
    </div>
  );
}

function Screen({
  client,
  project,
  terminal,
  onEnded,
}: {
  client: Client;
  project: string;
  terminal: TerminalInfo;
  onEnded: () => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const search = useRef<SearchAddon | null>(null);
  const term = useRef<Terminal | null>(null);
  const [state, setState] = useState<LinkState>("connecting");
  const [code, setCode] = useState<number | null>(null);
  const [finding, setFinding] = useState(false);
  const [round, setRound] = useState(0);
  const ended = useRef(onEnded);
  useEffect(() => {
    ended.current = onEnded;
  }, [onEnded]);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    let gone = false;
    let stop = () => {};
    const font = getComputedStyle(document.documentElement).getPropertyValue("--font-mono");
    // Cells are measured once, so the font has to be there first.
    void document.fonts.load('13px "Geist Mono Variable"').finally(() => {
      if (gone) return;
      const t = new Terminal({ fontFamily: font, fontSize: 13, lineHeight: 1.2, scrollback: 10_000, theme: THEME });
      const fit = new FitAddon();
      const find = new SearchAddon();
      t.loadAddon(fit);
      t.loadAddon(find);
      t.open(el);
      term.current = t;
      search.current = find;
      const link = new TerminalLink(client, project, terminal.id, {
        write: (b, done) => t.write(b, done),
        clear: () => t.reset(),
        state: (s, c) => {
          setState(s);
          if (s === "ended") {
            setCode(c ?? null);
            ended.current();
          }
        },
      });
      t.onData((d) => link.type(d));
      t.onResize(({ cols, rows }) => link.resize(cols, rows));
      t.attachCustomKeyEventHandler((e) => {
        if (e.type !== "keydown" || !e.ctrlKey || e.altKey) return true;
        const key = e.key.toLowerCase();
        // Left to the browser, which copies the selection and pastes.
        if (key === "v" || (key === "c" && (t.hasSelection() || e.shiftKey))) return false;
        if (key === "f" && e.shiftKey) {
          setFinding(true);
          return false;
        }
        return true;
      });
      const size = () => {
        // Hidden or not laid out yet: there is nothing to fit.
        if (el.clientWidth > 40 && el.clientHeight > 40) fit.fit();
      };
      const watch = new ResizeObserver(size);
      watch.observe(el);
      size();
      link.resize(t.cols, t.rows);
      link.open();
      t.focus();
      stop = () => {
        watch.disconnect();
        link.close();
        t.dispose();
      };
    });
    return () => {
      gone = true;
      stop();
      term.current = null;
      search.current = null;
    };
  }, [client, project, terminal.id, round]);

  return (
    <div className="relative flex h-full flex-col bg-bg">
      {finding && (
        <div className="absolute right-4 top-3 z-10 w-64">
          <Input
            autoFocus
            aria-label="Find in this terminal"
            placeholder="Find"
            onChange={(e) => search.current?.findPrevious(e.target.value, { incremental: true })}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                if (e.shiftKey) search.current?.findNext(e.currentTarget.value);
                else search.current?.findPrevious(e.currentTarget.value);
              }
              if (e.key === "Escape") {
                setFinding(false);
                term.current?.focus();
              }
            }}
          />
        </div>
      )}
      <div ref={box} className="mx-3 mt-3 min-h-0 flex-1 overflow-hidden" />
      {(state === "lost" || state === "ended" || state === "taken_over") && (
        <div role="status" className="flex h-9 shrink-0 items-center gap-2 border-t border-line px-4 text-[12px]">
          <LiveDot tone={state === "lost" ? "analyzing" : "idle"} />
          {state === "lost" && "Connection lost. Trying again."}
          {state === "ended" && `Ended${code === null ? "" : ` with exit code ${code}`}.`}
          {state === "taken_over" && (
            <>
              Open in another window.
              <Button variant="ghost" className="h-7" onClick={() => setRound((n) => n + 1)}>
                Use it here
              </Button>
            </>
          )}
        </div>
      )}
    </div>
  );
}

const HERE = "";

function NewTerminalDialog({
  client,
  project,
  onClose,
  onOpened,
}: {
  client: Client;
  project: Project;
  onClose: () => void;
  onOpened: (t: TerminalInfo) => void;
}) {
  const [found, setFound] = useState<Launchers | null>(null);
  const [hosts, setHosts] = useState<HostRow[]>([]);
  const [host, setHost] = useState(HERE);
  const [kind, setKind] = useState<"shell" | "agent" | "saved">("shell");
  const [saved, setSaved] = useState<QuickCommand[]>([]);
  const [pickSaved, setPickSaved] = useState("");
  const [newName, setNewName] = useState("");
  const [newCommand, setNewCommand] = useState("");
  const [shell, setShell] = useState("");
  const [agent, setAgent] = useState("");
  const [prompt, setPrompt] = useState("");
  const [limit, setLimit] = useState("");
  const { busy, error, run } = useRequest();
  const capped = memoryLimit(limit);

  useEffect(() => {
    void client
      .launchers()
      .then(setFound)
      .catch(() => setFound({ shells: [], agents: [] }));
    void client
      .quickCommands(project.id)
      .then(setSaved)
      .catch(() => setSaved([]));
    // Without them there is still this computer.
    void client
      .hosts()
      .then((h) => setHosts(h.hosts))
      .catch(() => {});
  }, [client, project.id]);

  // The first saved one, or a new one when there is none.
  const savedName = saved.some((q) => q.name === pickSaved) ? pickSaved : (saved[0]?.name ?? NEW);
  const adding = kind === "saved" && savedName === NEW;
  const newReady = newName.trim() !== "" && newCommand.trim() !== "";

  // What a machine has is not known until it is tried.
  const agents = found?.agents.filter((a) => host !== HERE || a.installed) ?? [];
  const chosen = agents.some((a) => a.id === agent) ? agent : (agents[0]?.id ?? "");
  const pick =
    "mt-1 block h-8 w-full rounded-[8px] border border-line bg-surface-3 px-2 text-[13px] text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60";
  return (
    <Shell
      title="New terminal"
      text={`${
        host === HERE
          ? "It starts in this project's folder, with your own permissions,"
          : `It starts in this project's folder on ${host}, or your home folder if the project is not there,`
      } and keeps running until you end it or quit Director.`}
      error={error ?? capped.why}
      busy={busy}
      disabled={!found || (kind === "agent" && !chosen) || (adding && !newReady) || capped.why !== undefined}
      action="Open"
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          let what: { agent?: string; prompt?: string; shell?: string; command?: string };
          if (kind === "saved") {
            let name = savedName;
            if (adding) {
              name = newName.trim();
              await client.saveQuickCommand(project.id, { name, command: newCommand.trim() });
            }
            what = { command: name };
          } else if (kind === "agent") {
            what = { agent: chosen, prompt: prompt.trim() || undefined };
          } else {
            what = { shell: host === HERE ? shell || undefined : undefined };
          }
          onOpened(
            await client.openTerminal(project.id, {
              ...what,
              host: host || undefined,
              memory_mb: capped.mb,
              ...START,
            }),
          );
        })
      }
    >
      <Segments
        label="What to run"
        value={kind}
        onChange={setKind}
        options={[
          ["shell", "Shell"],
          ["agent", "Agent"],
          ["saved", "Saved"],
        ]}
      />
      {hosts.length > 0 && (
        <label className="block text-[12px] text-text-2">
          Where
          <select value={host} onChange={(e) => setHost(e.target.value)} className={pick}>
            <option value={HERE}>This computer</option>
            {hosts.map((h) => (
              <option key={h.name}>{h.name}</option>
            ))}
          </select>
        </label>
      )}
      {kind === "shell" && host === HERE && (
        <label className="block text-[12px] text-text-2">
          Shell
          <select value={shell} onChange={(e) => setShell(e.target.value)} className={pick}>
            {found?.shells.map((s, i) => (
              <option key={s.id} value={i === 0 ? "" : s.id}>
                {s.name}
              </option>
            ))}
          </select>
        </label>
      )}
      {kind === "agent" &&
        (agents.length > 0 ? (
          <>
            <label className="block text-[12px] text-text-2">
              Agent
              <select value={chosen} onChange={(e) => setAgent(e.target.value)} className={pick}>
                {agents.map((a) => (
                  <option key={a.id} value={a.id}>
                    {a.name}
                  </option>
                ))}
              </select>
            </label>
            <Field
              label="First prompt (optional)"
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              hint="Some agents start on it at once. Others get it typed in, and you press Enter."
            />
          </>
        ) : (
          found && <div className="text-text-2">None of the agents Director knows is installed on this computer.</div>
        ))}
      {kind === "saved" && (
        <>
          <label className="block text-[12px] text-text-2">
            Quick command
            <select value={savedName} onChange={(e) => setPickSaved(e.target.value)} className={pick}>
              {saved.map((q) => (
                <option key={q.name} value={q.name}>
                  {q.name}: {q.command ?? `${q.agent ?? ""}${q.prompt ? `, "${q.prompt}"` : ""}`}
                </option>
              ))}
              <option value={NEW}>New quick command</option>
            </select>
          </label>
          {adding && (
            <>
              <Field label="Name" value={newName} onChange={(e) => setNewName(e.target.value)} placeholder="test" />
              <Field
                label="Command"
                value={newCommand}
                onChange={(e) => setNewCommand(e.target.value)}
                placeholder="cargo test"
                hint="Saved for this project. It runs in a shell in the project's folder each time you open it."
              />
            </>
          )}
        </>
      )}
      <Field
        label="Memory limit (optional)"
        placeholder="No limit"
        value={limit}
        onChange={(e) => setLimit(e.target.value)}
        hint={
          host === HERE
            ? "In MB, or with GB after it. Director ends the terminal, with all it started, when they use more."
            : `In MB, or with GB after it. ${host} holds it to the limit; that needs systemd there.`
        }
      />
    </Shell>
  );
}

/** Every terminal of every project, with what its programs use. */
function ResourcesDialog({ client, onClose }: { client: Client; onClose: () => void }) {
  const [all, setAll] = useState<TerminalInfo[] | null>(null);
  const [load, setLoad] = useState<Load | null>(null);
  const [error, setError] = useState<string | null>(null);
  const look = useCallback(
    () =>
      Promise.all([client.allTerminals(), client.terminalLoad()])
        .then(([a, l]) => {
          setAll(a);
          setLoad(l);
          setError(null);
        })
        .catch((e: Error) => setError(e.message)),
    [client],
  );
  useEffect(() => {
    void look();
    const t = setInterval(() => void look(), LOOK_MS);
    return () => clearInterval(t);
  }, [look]);
  const running = all?.filter((t) => t.running) ?? [];
  const c = load?.computer;
  return (
    <Shell
      title="Resources"
      text="What the programs in each terminal use, with all they started. Processor use is of the whole computer."
      error={error}
      action="Look again"
      leave="Close"
      onAction={() => void look()}
      onClose={onClose}
    >
      {!all ? (
        <div className="text-text-2">Looking…</div>
      ) : running.length === 0 ? (
        <div className="text-text-2">No terminal is running.</div>
      ) : (
        <table className="w-full text-[12px]">
          <thead className="text-left text-text-3">
            <tr>
              <th className="pb-1 font-normal">Terminal</th>
              <th className="pb-1 text-right font-normal">Memory</th>
              <th className="pb-1 text-right font-normal">Processor</th>
              <th className="pb-1 text-right font-normal">Limit</th>
              <th />
            </tr>
          </thead>
          <tbody>
            {running.map((t) => {
              const u = load?.terminals[t.id];
              const near = u && t.memory_limit && u.memory > t.memory_limit * 0.8;
              return (
                <tr key={t.id} className="border-t border-line">
                  <td className="py-1.5 pr-2 text-text-1">
                    {t.title}
                    {u && u.processes > 1 && <span className="text-text-3"> · {u.processes} programs</span>}
                  </td>
                  <td className={cn("py-1.5 text-right font-mono", near ? "text-warning" : "text-text-2")}>
                    {u ? memory(u.memory) : t.here ? "…" : "elsewhere"}
                  </td>
                  <td className="py-1.5 text-right font-mono text-text-2">{u ? cpu(u.cpu) : ""}</td>
                  <td className="py-1.5 text-right font-mono text-text-3">
                    {t.memory_limit ? memory(t.memory_limit) : "none"}
                  </td>
                  <td className="py-1.5 pl-2 text-right">
                    <button
                      aria-label={`End ${t.title}`}
                      title="End it"
                      onClick={() =>
                        void client
                          .closeTerminal(t.owner, t.id)
                          .then(look)
                          .catch((e: Error) => setError(e.message))
                      }
                      className="rounded-full p-1 text-text-3 hover:bg-surface-3 hover:text-danger"
                    >
                      <X className="size-3" />
                    </button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      {c && c.memory_total > 0 && (
        <div className="text-[11px] text-text-3">
          This computer: {memory(c.memory_used)} of {memory(c.memory_total)} memory in use.
        </div>
      )}
    </Shell>
  );
}

