import { Plus, SquareTerminal } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Field, Shell } from "@/components/form";
import type { AccountLimits, AgentAccounts, Balance, Client } from "@/lib/api";
import type { ChatAct, ChatNow } from "@/lib/chat";
import { usePoll } from "@/lib/hooks";
import { locale } from "@/lib/language";
import { agentName, untilThen } from "@/lib/usage";
import { LimitCard } from "@/views/limits";

const START = { cols: 100, rows: 30 };
/** Those that can keep several sign-ins (ADR-044). */
const MANY = ["claude", "codex"];

const nameOf = (account: string | null) => account ?? "its own account";

/** The accounts of the agents on this computer: what is left of each, and
 *  which one an agent starts as. */
export function AccountCards({
  client,
  project,
  limits,
  onTerminal,
}: {
  client: Client;
  project: string | null;
  limits: AccountLimits[];
  onTerminal: (id: string) => void;
}) {
  const [all, setAll] = useState<Record<string, AgentAccounts>>({});
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const load = useCallback(async () => {
    const { agents } = await client.launchers();
    const here = MANY.filter((id) => agents.some((a) => a.id === id && a.installed));
    const got = await Promise.all(here.map(async (id) => [id, await client.agentAccounts(id)] as const));
    setAll(Object.fromEntries(got));
  }, [client]);
  useEffect(() => {
    load().catch((e: Error) => setError(e.message));
  }, [load]);
  const act = (f: () => Promise<unknown>) => {
    setError(null);
    f()
      .then(load)
      .catch((e: Error) => setError(e.message));
  };
  const others = limits.filter((l) => !all[l.agent]);
  return (
    <section aria-label="Accounts and limits" className="flex flex-col gap-4">
      {error && (
        <p role="alert" className="text-[12px] text-danger">
          {error}
        </p>
      )}
      {Object.entries(all).map(([id, a]) => (
        <div key={id} className="flex flex-col gap-2">
          <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
            <h2 className="text-[12px] font-medium text-text-2">{agentName(id)}</h2>
            {a.accounts.length > 0 && (
              <label className="flex items-center gap-1.5 text-[12px] text-text-2">
                <input
                  type="checkbox"
                  checked={a.switch}
                  onChange={(e) => {
                    const on = e.target.checked;
                    act(() => client.switchAccounts(id, on));
                  }}
                  className="accent-info"
                />
                At a limit, chats go on as the next account
              </label>
            )}
            <Button size="sm" variant="ghost" className="ml-auto" disabled={!project} onClick={() => setAdding(id)}>
              <Plus /> Add an account
            </Button>
          </div>
          <div className="grid grid-cols-[repeat(auto-fill,minmax(280px,1fr))] gap-3">
            {[null, ...a.accounts].map((account) => {
              const l = limits.find((x) => x.agent === id && (x.account ?? null) === account);
              return (
                <LimitCard
                  key={account ?? ""}
                  l={{ windows: [], at: "", ...l, agent: id, account: account ?? "its own account" }}
                >
                  {!l && <p className="text-[12px] text-text-3">It says what is left as it works, on plans with limits.</p>}
                  {a.accounts.length > 0 && (
                    <div className="mt-auto flex items-center gap-1.5">
                      {a.now === account ? (
                        <span className="text-[12px] text-success">Agents start as this one</span>
                      ) : (
                        <Button size="sm" onClick={() => act(() => client.useAccount(id, account))}>
                          Start as this one
                        </Button>
                      )}
                      {account && (
                        <Button
                          size="sm"
                          variant="ghost"
                          disabled={!project}
                          onClick={() => act(async () => onTerminal((await client.signInAccount(project!, id, account, START)).id))}
                        >
                          <SquareTerminal /> Sign in again
                        </Button>
                      )}
                    </div>
                  )}
                </LimitCard>
              );
            })}
          </div>
        </div>
      ))}
      {others.length > 0 && (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(280px,1fr))] gap-3">
          {others.map((l) => (
            <LimitCard key={`${l.agent}@${l.account ?? ""}`} l={l} />
          ))}
        </div>
      )}
      {adding && project && (
        <Add
          agent={adding}
          taken={all[adding]?.accounts ?? []}
          onClose={() => setAdding(null)}
          onAdd={(name) => {
            const agent = adding;
            setAdding(null);
            act(async () => onTerminal((await client.signInAccount(project, agent, name, START)).id));
          }}
        />
      )}
    </section>
  );
}

function Add({
  agent,
  taken,
  onClose,
  onAdd,
}: {
  agent: string;
  taken: string[];
  onClose: () => void;
  onAdd: (name: string) => void;
}) {
  const [name, setName] = useState("");
  const n = name.trim();
  const fine = /^[A-Za-z0-9_-][A-Za-z0-9._-]{0,63}$/.test(n) && !taken.includes(n);
  return (
    <Shell
      title={`Another account of ${agentName(agent)}`}
      text="A terminal opens with the command to sign in. Press Enter there. Director never sees your password."
      action="Open the terminal"
      disabled={!fine}
      onAction={() => onAdd(n)}
      onClose={onClose}
    >
      <Field autoFocus label="A name for it" value={name} onChange={(e) => setName(e.target.value)} />
      {n !== "" && !fine && (
        <p className="text-[12px] text-warning">
          {taken.includes(n) ? "There is one with this name." : "Use letters, digits, dots, dashes and underscores."}
        </p>
      )}
    </Shell>
  );
}

const money = (m: { amount: number; currency: string }) =>
  m.amount.toLocaleString(locale(), { style: "currency", currency: m.currency });

/** What is left on prepaid accounts, asked for only while this is shown. */
export function Balances({ client }: { client: Client }) {
  const [all, setAll] = useState<Balance[]>([]);
  const load = useCallback(() => client.balances().then(setAll, () => {}), [client]);
  usePoll(load, 300_000);
  if (!all.length) return null;
  return (
    <section aria-label="Balances" className="flex flex-col gap-2">
      <h2 className="text-[12px] font-medium text-text-2">Balances</h2>
      <div className="grid grid-cols-[repeat(auto-fill,minmax(280px,1fr))] gap-3">
        {all.map((b) => (
          <div key={`${b.preset}@${b.account ?? ""}`} className="rounded-[12px] border border-line bg-surface-1 p-4">
            <div className="flex items-baseline gap-2">
              <span className="text-[13px] font-medium text-text-1">{b.name}</span>
              <span className="min-w-0 flex-1 truncate text-[12px] text-text-3">{b.account}</span>
              <span className="text-[13px] tabular-nums text-text-1">{b.left.map(money).join(", ")}</span>
            </div>
            <p className="mt-1 break-words text-[12px] text-text-3">
              {b.problem ??
                (b.of_key
                  ? b.left.length
                    ? "What this key may still spend."
                    : "This key has no limit of its own."
                  : "Left on the account.")}
            </p>
          </div>
        ))}
      </div>
    </section>
  );
}

/** A chat whose account has nothing left: who can go on instead, or when. */
export function AtLimit({
  client,
  project,
  now,
  act,
}: {
  client: Client;
  project: string;
  now: ChatNow;
  act: (b: ChatAct) => Promise<boolean>;
}) {
  const [can, setCan] = useState<{ others: (string | null)[]; switch: boolean } | null>(null);
  const [always, setAlways] = useState(false);
  const at = now.limited?.at;
  useEffect(() => {
    let here = true;
    client.chatAccounts(project, now.id).then(
      (c) => here && setCan(c),
      () => {},
    );
    return () => {
      here = false;
    };
  }, [client, project, now.id, at]);
  const l = now.limited;
  if (!l) return null;
  const then = l.until !== null && l.until * 1000 > Date.now() ? untilThen(l.until) : null;
  return (
    <div role="status" className="rounded-[12px] border border-warning/40 bg-surface-2 px-3 py-2.5">
      <p className="text-text-1">The plan of this account has nothing left.</p>
      <p className="mt-0.5 text-[12px] text-text-3">
        {then && (l.goes_on ? `It goes on by itself in ${then}.` : `It begins anew in ${then}.`)}
        {!!can?.others.length && " Another account is told what was said here, and goes on."}
      </p>
      <div className="mt-2 flex flex-wrap items-center gap-1.5">
        {can?.others.map((a) => (
          <Button key={a ?? ""} size="sm" onClick={() => void act({ act: "account", account: a, always })}>
            {`Go on as ${nameOf(a)}`}
          </Button>
        ))}
        {then && (
          <Button size="sm" variant="ghost" onClick={() => void act({ act: "at_new_limit", on: !l.goes_on })}>
            {l.goes_on ? "Do not go on by itself" : "Go on by itself then"}
          </Button>
        )}
        {!!can?.others.length && !can.switch && (
          <label className="ml-1 flex items-center gap-1.5 text-[12px] text-text-2">
            <input type="checkbox" checked={always} onChange={(e) => setAlways(e.target.checked)} className="accent-info" />
            Always, without asking
          </label>
        )}
      </div>
    </div>
  );
}
