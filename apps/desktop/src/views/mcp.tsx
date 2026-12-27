import { Ellipsis, Plus } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Field, Lines, Shell, useRequest } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import type { Client, McpFound, McpList, McpRead, McpRow, McpWho } from "@/lib/api";
import { openPage } from "@/lib/app";
import { same, usePoll } from "@/lib/hooks";
import {
  agentGets,
  leftOut,
  projectGets,
  setAgent,
  setLater,
  setProject,
  stateOf,
  stepOf,
  whatOf,
  whoOf,
  whoText,
} from "@/lib/mcp";

type Open =
  | { what: "add" }
  | { what: "who" | "value" | "sign_in" | "remove"; of: McpRow };

/** The MCP servers every agent gets, from one list (ADR-070). */
export function McpView({ client }: { client: Client }) {
  const [l, setL] = useState<McpList | null>(null);
  const [found, setFound] = useState<McpFound[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Open | null>(null);
  const [checking, setChecking] = useState<string[]>([]);
  const load = useCallback(async () => {
    try {
      const v = await client.mcp();
      setL((old) => (old ? same(old, v) : v));
      setError(null);
    } catch (e) {
      setError((e as Error).message);
    }
  }, [client]);
  usePoll(load, Object.keys(l?.signing ?? {}).length ? 1500 : 10_000);
  const look = useCallback(() => client.foundMcp().then(setFound, () => setFound([])), [client]);
  useEffect(() => void look(), [look]);

  const check = useCallback(
    async (names: string[]) => {
      setChecking((c) => [...c, ...names]);
      // How it went is in the list; what goes wrong is no error of the page.
      await Promise.allSettled(names.map((n) => client.checkMcp(n)));
      setChecking((c) => c.filter((n) => !names.includes(n)));
      await load();
    },
    [client, load],
  );
  const change = async (f: () => Promise<unknown>) => {
    try {
      await f();
      await Promise.all([load(), look()]);
      return true;
    } catch (e) {
      setError((e as Error).message);
      return false;
    }
  };
  const copy = async (f: McpFound) => {
    if (await change(() => client.copyMcp(f))) await check([f.name]);
  };
  const close = () => setOpen(null);
  const done = async () => {
    close();
    await load();
  };
  const own = l?.agents.filter((a) => a.own_file) ?? [];
  const none = leftOut(l?.agents ?? []);
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex min-h-12 shrink-0 items-center gap-3 border-b border-line px-5 py-2">
        <div className="min-w-0 flex-1">
          <h1 className="text-[14px] font-semibold text-text-1">MCP servers</h1>
          <p className="text-[12px] text-text-3">
            Added once, for every agent, from its next start. Sign-ins and values stay in{" "}
            {l?.keychain ?? "the system keychain"}: agents never see them.
          </p>
        </div>
        <Button size="sm" variant="default" onClick={() => setOpen({ what: "add" })}>
          <Plus /> Add server
        </Button>
      </header>
      {error && (
        <div role="alert" className="border-b border-line px-5 py-2 text-[12px] text-danger">
          {error}
        </div>
      )}
      {!l && !error && <div className="p-5 text-text-3">Looking…</div>}
      {l && (
        <div className="flex min-h-0 flex-1 flex-col gap-6 overflow-y-auto p-5">
          {l.servers.length ? (
            <ul aria-label="Servers" className="flex flex-col divide-y divide-line rounded-[12px] border border-line bg-surface-2">
              {l.servers.map((r) => (
                <Row
                  key={r.name}
                  r={r}
                  who={whoText(r, l)}
                  busy={checking.includes(r.name)}
                  signing={r.name in l.signing}
                  onCheck={() => void check([r.name])}
                  onOpen={(what) => setOpen({ what, of: r })}
                  onSignOut={() => void change(() => client.signOutMcp(r.name))}
                />
              ))}
            </ul>
          ) : (
            <div className="flex flex-col items-center gap-1 rounded-[12px] border border-line px-5 py-10 text-center">
              <div className="text-text-1">No servers yet</div>
              <p className="max-w-[46ch] text-[12px] text-text-3">
                A server gives agents more tools: your issues, a database, a browser. Paste its address or the command from its
                documentation.
              </p>
            </div>
          )}

          {found.length > 0 && (
            <section aria-label="In your agents' own settings" className="flex flex-col gap-2">
              <h2 className="text-[12px] font-medium text-text-2">In your agents' own settings</h2>
              <ul className="flex flex-col divide-y divide-line rounded-[12px] border border-line">
                {found.map((f) => (
                  <li key={[f.agent, f.project, f.name].join("/")} className="flex items-center gap-3 px-3 py-2">
                    <div className="min-w-0 flex-1">
                      <div className="text-text-1">
                        {f.name}
                        <span className="ml-2 text-[12px] text-text-3">
                          {l.agents.find((a) => a.id === f.agent)?.name ?? f.agent}
                          {f.project && `, only in ${l.projects.find((p) => p.id === f.project)?.name ?? "one project"}`}
                        </span>
                      </div>
                      <div className="truncate font-mono text-[11px] text-text-3">{whatOf(f)}</div>
                    </div>
                    {l.servers.some((s) => s.name === f.name) ? (
                      <span className="text-[12px] text-text-3">In the list</span>
                    ) : (
                      <Button size="sm" variant="ghost" onClick={() => void copy(f)}>
                        Give to all agents
                      </Button>
                    )}
                  </li>
                ))}
              </ul>
            </section>
          )}

          {(own.length > 0 || none.length > 0) && (
            <section aria-label="Agents that take no servers at their start" className="flex flex-col gap-2 text-[12px]">
              <h2 className="font-medium text-text-2">Agents that take no servers at their start</h2>
              {own.map((a) => (
                <label key={a.id} className="flex items-start gap-2 text-text-2">
                  <input
                    type="checkbox"
                    className="mt-0.5 accent-info"
                    checked={a.kept}
                    onChange={(e) => void change(() => client.keepMcp(a.id, e.target.checked))}
                  />
                  <span>
                    Write them to {a.name}'s own file
                    <span className="block text-text-3">
                      <span className="font-mono">~/{a.own_file}</span>, which it reads in every project. What you wrote there stays;
                      servers that some project does not get are left out.
                    </span>
                  </span>
                </label>
              ))}
              {none.length > 0 && <p className="text-text-3">{none.map((a) => a.name).join(", ")}: set them up in the agent itself.</p>}
            </section>
          )}
        </div>
      )}
      {open?.what === "add" && (
        <AddDialog
          client={client}
          has={(l?.servers ?? []).map((s) => s.name)}
          onClose={close}
          onDone={async (names) => {
            await done();
            await check(names);
          }}
        />
      )}
      {open?.what === "who" && l && <WhoDialog client={client} of={open.of} l={l} onClose={close} onDone={() => void done()} />}
      {open?.what === "value" && (
        <ValueDialog
          client={client}
          of={open.of}
          keychain={l?.keychain}
          onClose={close}
          onDone={async () => {
            await done();
            await check([open.of.name]);
          }}
        />
      )}
      {open?.what === "sign_in" && (
        <SignInDialog
          client={client}
          of={open.of}
          url={l?.signing[open.of.name]}
          now={l?.servers.find((s) => s.name === open.of.name)}
          onLook={load}
          onClose={close}
          onDone={async () => {
            await done();
            await check([open.of.name]);
          }}
        />
      )}
      {open?.what === "remove" && <RemoveDialog client={client} of={open.of} onClose={close} onDone={() => void done()} />}
    </div>
  );
}

function Row(p: {
  r: McpRow;
  who: string | null;
  busy: boolean;
  signing: boolean;
  onCheck: () => void;
  onOpen: (what: "who" | "value" | "sign_in" | "remove") => void;
  onSignOut: () => void;
}) {
  const { r } = p;
  const s = stateOf(r);
  const step = stepOf(r);
  return (
    <li className="flex items-center gap-3 px-3 py-2.5">
      {p.busy ? <PixelGlyph tone="shipping" size={12} /> : <LiveDot tone={s.tone} />}
      <div className="min-w-0 flex-1">
        <div className="flex items-baseline gap-2">
          <span className="text-text-1">{r.name}</span>
          <span className="min-w-0 truncate font-mono text-[11px] text-text-3" title={whatOf(r)}>
            {whatOf(r)}
          </span>
        </div>
        <div className="text-[12px] text-text-3">
          {p.busy ? "Checking…" : p.signing ? "Waits for you in the browser" : s.text}
          {p.who && ` · ${p.who}`}
        </div>
      </div>
      {step === "sign_in" && (
        <Button size="sm" variant="default" onClick={() => p.onOpen("sign_in")}>
          Sign in
        </Button>
      )}
      {step === "value" && (
        <Button size="sm" variant="default" onClick={() => p.onOpen("value")}>
          Give the value
        </Button>
      )}
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button size="icon" variant="ghost" aria-label={`More for ${r.name}`}>
            <Ellipsis />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="end">
          <DropdownMenuItem onSelect={p.onCheck} disabled={p.busy}>
            Check now
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => p.onOpen("who")}>Who gets it…</DropdownMenuItem>
          {!!r.private?.length && step !== "value" && (
            <DropdownMenuItem onSelect={() => p.onOpen("value")}>Change a value…</DropdownMenuItem>
          )}
          {r.sign_in && step !== "sign_in" && <DropdownMenuItem onSelect={p.onSignOut}>Sign out</DropdownMenuItem>}
          <DropdownMenuSeparator />
          <DropdownMenuItem onSelect={() => p.onOpen("remove")} className="text-danger">
            Remove…
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
    </li>
  );
}

function AddDialog({
  client,
  has,
  onClose,
  onDone,
}: {
  client: Client;
  has: string[];
  onClose: () => void;
  onDone: (names: string[]) => Promise<void>;
}) {
  const [text, setText] = useState("");
  const [read, setRead] = useState<{ all: McpRead[]; error: string | null }>({ all: [], error: null });
  const { busy, error, run } = useRequest();
  useEffect(() => {
    let gone = false;
    const t = setTimeout(() => {
      if (!text.trim()) return setRead({ all: [], error: null });
      client.readMcp(text).then(
        (all) => gone || setRead({ all, error: null }),
        (e: Error) => gone || setRead({ all: [], error: e.message }),
      );
    }, 250);
    return () => {
      gone = true;
      clearTimeout(t);
    };
  }, [client, text]);
  const there = read.all.filter((r) => has.includes(r.name)).map((r) => r.name);
  return (
    <Shell
      title="Add a server"
      text="Paste its address, the command that starts it, its JSON settings, or the line its documentation has for an agent, such as claude mcp add."
      action={there.length ? "Replace" : "Add"}
      danger={there.length > 0}
      busy={busy}
      error={error}
      disabled={!read.all.length}
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          const { added } = await client.addMcp(text, there.length > 0);
          await onDone(added);
        })
      }
    >
      <Lines label="Address, command or settings" rows={5} value={text} onChange={setText} placeholder="https://mcp.example.com/mcp" />
      {read.error && <div className="text-[12px] text-text-3">Not understood yet: {read.error}</div>}
      {read.all.map((r) => (
        <div key={r.name} className="rounded-[8px] border border-line px-3 py-2 text-[12px]">
          <div className="text-text-1">{r.name}</div>
          <div className="break-all font-mono text-[11px] text-text-3">{whatOf(r)}</div>
          {!r.url && <div className="mt-1 text-text-2">Agents start this command on this computer, with your rights.</div>}
          {!!r.private?.length && (
            <div className="mt-1 text-text-2">
              Kept in the keychain: {r.private.join(", ")}
              {!!r.missing.length && `. Still to give: ${r.missing.join(", ")}`}
            </div>
          )}
          {!!r.env?.length && <div className="mt-1 text-text-2">Taken from your environment: {r.env.join(", ")}</div>}
          {there.includes(r.name) && <div className="mt-1 text-danger">Replaces the server of that name, with its values and sign-in.</div>}
        </div>
      ))}
    </Shell>
  );
}

function Check({ on, set, children }: { on: boolean; set: (on: boolean) => void; children: React.ReactNode }) {
  return (
    <label className="flex items-center gap-2 text-[12px] text-text-2">
      <input type="checkbox" className="accent-info" checked={on} onChange={(e) => set(e.target.checked)} />
      {children}
    </label>
  );
}

function WhoDialog(p: { client: Client; of: McpRow; l: McpList; onClose: () => void; onDone: () => void }) {
  const [w, setW] = useState<McpWho>(() => whoOf(p.of));
  const { busy, error, run } = useRequest();
  const agents = p.l.agents.filter((a) => a.at_start || a.kept);
  return (
    <Shell
      title={`Who gets ${p.of.name}`}
      text="It holds from an agent's next start."
      action="Save"
      busy={busy}
      error={error}
      onClose={p.onClose}
      onAction={() =>
        void run(async () => {
          await p.client.mcpWho(p.of.name, w);
          p.onDone();
        })
      }
    >
      <fieldset className="flex flex-col gap-1.5">
        <legend className="mb-1.5 text-[12px] font-medium text-text-1">Agents</legend>
        {agents.map((a) => (
          <Check key={a.id} on={agentGets(w, a.id)} set={(on) => setW(setAgent(w, a.id, on))}>
            {a.name}
          </Check>
        ))}
        {!agents.length && <span className="text-[12px] text-text-3">No agent that takes servers is installed here.</span>}
      </fieldset>
      <fieldset className="flex flex-col gap-1.5">
        <legend className="mb-1.5 text-[12px] font-medium text-text-1">Projects</legend>
        {p.l.projects.map((x) => (
          <Check key={x.id} on={projectGets(w, x.id)} set={(on) => setW(setProject(w, x.id, on))}>
            {x.name}
          </Check>
        ))}
        <Check on={!w.only_in} set={(on) => setW(setLater(w, p.l.projects.map((x) => x.id), on))}>
          Projects added later
        </Check>
      </fieldset>
    </Shell>
  );
}

function ValueDialog(p: { client: Client; of: McpRow; keychain?: string; onClose: () => void; onDone: () => Promise<void> }) {
  const names = p.of.missing?.length ? p.of.missing : (p.of.private ?? []);
  const [values, setValues] = useState<Record<string, string>>({});
  const { busy, error, run } = useRequest();
  const given = names.filter((n) => values[n]);
  return (
    <Shell
      title={`Values for ${p.of.name}`}
      text={`Kept in ${p.keychain ?? "the system keychain"} and handed to the server only. They are not shown again.`}
      action="Save"
      busy={busy}
      error={error}
      disabled={!given.length}
      onClose={p.onClose}
      onAction={() =>
        void run(async () => {
          for (const n of given) await p.client.mcpValue(p.of.name, n, values[n]!);
          await p.onDone();
        })
      }
    >
      {names.map((n) => (
        <Field key={n} label={n} type="password" value={values[n] ?? ""} onChange={(e) => setValues({ ...values, [n]: e.target.value })} />
      ))}
    </Shell>
  );
}

function SignInDialog(p: {
  client: Client;
  of: McpRow;
  /** Set while it waits for the browser. */
  url?: string;
  now?: McpRow;
  onLook: () => Promise<void>;
  onClose: () => void;
  onDone: () => Promise<void>;
}) {
  const [began, setBegan] = useState(false);
  const [answer, setAnswer] = useState("");
  const { busy, error, run } = useRequest();
  const waits = p.url !== undefined;
  const over = began && !waits && !busy;
  const worked = over && p.now?.state === "ready";
  const { onDone } = p;
  useEffect(() => {
    if (worked) void onDone();
    // Once it worked, whatever is new by then.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [worked]);
  const begin = () =>
    run(async () => {
      const { url } = await p.client.signInMcp(p.of.name);
      await openPage(p.client, url);
      await p.onLook();
      setBegan(true);
    });
  return (
    <Shell
      title={`Sign in to ${p.of.name}`}
      text="Your browser opens the server's own page. Octopus keeps the sign-in for every agent, and renews it."
      action={waits ? "Use this address" : "Open the browser"}
      leave={waits ? "Stop" : "Cancel"}
      keep={waits && "beside"}
      busy={busy}
      disabled={waits && !answer.trim()}
      error={error ?? (over && !worked ? (p.now?.why ?? "It did not work") : null)}
      onClose={() => {
        if (waits) void p.client.stopSignInMcp(p.of.name).then(p.onLook, () => {});
        p.onClose();
      }}
      onAction={() =>
        waits
          ? void run(async () => {
              await p.client.answerMcp(p.of.name, answer.trim());
              setBegan(true);
              setAnswer("");
              await p.onLook();
            })
          : void begin()
      }
    >
      {waits && (
        <>
          <div role="status" className="flex items-center gap-2 text-[12px] text-text-2">
            <PixelGlyph tone="shipping" size={12} /> Waits for you in the browser
          </div>
          <Field
            label="Is the browser on another device?"
            hint="It ends at a page that cannot be shown. Paste that page's address here."
            placeholder="http://127.0.0.1:…/callback?code=…"
            value={answer}
            onChange={(e) => setAnswer(e.target.value)}
          />
        </>
      )}
    </Shell>
  );
}

function RemoveDialog(p: { client: Client; of: McpRow; onClose: () => void; onDone: () => void }) {
  const { busy, error, run } = useRequest();
  return (
    <Shell
      title={`Remove ${p.of.name}?`}
      text={
        p.of.sign_in || p.of.private?.length
          ? "Its values and its sign-in are deleted from the keychain. Agents that run keep it until they end."
          : "Agents that run keep it until they end."
      }
      action="Remove"
      danger
      busy={busy}
      error={error}
      onClose={p.onClose}
      onAction={() =>
        void run(async () => {
          await p.client.removeMcp(p.of.name);
          p.onDone();
        })
      }
    />
  );
}
