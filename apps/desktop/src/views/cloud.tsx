import {
  ArrowDownToLine,
  ArrowUpFromLine,
  Check,
  ChartLine,
  ExternalLink,
  HardDrive,
  ListTodo,
  Plus,
  Server,
  Smartphone,
  Wallet,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Errand } from "@/components/form";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { ManagedNote, useManaged } from "@/components/managed";
import { Input } from "@/components/ui/input";
import type { CloudJob, CloudView as View, Client, Costs, HostList, HostProbe, MachineRow, Project, PushPlan } from "@/lib/api";
import { ending, heading, jobLook, known, money, phoneLook, relationLook, setupSteps, runsOn, shownPath, size, spentOn, split, type StepId, syncChoice, syncValue } from "@/lib/cloud";
import { ago } from "@/lib/format";
import { locale } from "@/lib/language";
import { wantsSignIn } from "@/lib/ssh";
import { cn } from "@/lib/utils";
import {
  CatalogDialog,
  ConfirmDialog,
  DeployDialog,
  DevicesDialog,
  HostDialog,
  MachineDialog,
  PriceDialog,
  ScheduleDialog,
  SecretsDialog,
  StorageDialog,
} from "@/views/cloud-dialogs";

type Open =
  | { what: "storage" | "host" | "machine" | "catalog" | "devices" }
  | { what: "deploy"; host: string }
  | { what: "secrets"; files: string[]; earlier: string[] }
  | { what: "delete"; machine: MachineRow }
  | { what: "schedule"; machine: MachineRow }
  | { what: "undeploy"; host: string }
  | { what: "price"; model: string }
  | { what: "disconnect" };

/** Of a dialog that waits for the user. */
const HERE = { away: false, error: null as string | null };

/** Cloud and infrastructure (spec Part X): where this project is kept and
 *  where it runs, all on storage and machines the user owns. Nothing is
 *  uploaded, created or deleted here without a click that says so. */
export function CloudView({ client, project }: { client: Client; project: Project }) {
  const [v, setV] = useState<View | null>(null);
  const [hosts, setHosts] = useState<HostList | null>(null);
  const [machines, setMachines] = useState<MachineRow[]>([]);
  const [costs, setCosts] = useState<Costs | null>(null);
  const [jobs, setJobs] = useState<CloudJob[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Open | null>(null);

  const policy = useManaged(client)?.policy;
  const load = useCallback(async () => {
    try {
      const c = await client.cloud(project.id);
      setV(c);
      setJobs(c.connected && c.status && c.status.jobs > 0 ? await client.cloudJobs(project.id) : []);
    } catch (e) {
      setError((e as Error).message);
    }
  }, [client, project.id]);
  const loadMachines = useCallback(async () => {
    try {
      const [h, m] = await Promise.all([client.hosts(), client.machines()]);
      setHosts(h);
      setMachines(m);
      setCosts(await client.costs());
    } catch (e) {
      setError((e as Error).message);
    }
  }, [client]);
  useEffect(() => {
    setV(null);
    setNote(null);
    setError(null);
    void load();
    void loadMachines();
    const i = setInterval(() => void load(), 15_000);
    // A machine can be deleted at its time while this is open.
    const j = setInterval(() => void loadMachines(), 60_000);
    return () => {
      clearInterval(i);
      clearInterval(j);
    };
  }, [load, loadMachines]);

  /** One action at a time, with its result or its error in words. */
  const act = async (what: string, run: () => Promise<string | null>): Promise<string | null> => {
    setBusy(what);
    setError(null);
    setNote(null);
    try {
      setNote(await run());
      return null;
    } catch (e) {
      const why = (e as Error).message;
      setError(why);
      return why;
    } finally {
      setBusy(null);
      void load();
      void loadMachines();
    }
  };
  const [errand, setErrand] = useState(HERE);
  const asked = useRef(open);
  asked.current = open;
  useEffect(() => setErrand(HERE), [open]);
  /** The same for a dialog, which is away while it runs. What was filled in
   *  is there again when it failed. */
  const send = async (what: string, run: () => Promise<string | null>) => {
    const mine = open;
    setErrand({ away: true, error: null });
    const why = await act(what, run);
    if (asked.current !== mine) return;
    if (!why) return setOpen(null);
    setError(null);
    setErrand({ away: false, error: why });
  };

  const push = (allow: string[] = [], withoutHistory = false) =>
    act("Pushing", async () => {
      try {
        const r = await client.cloudPush(project.id, { allow_secrets: allow, without_history: withoutHistory });
        return r.up_to_date
          ? "The cloud already has this version."
          : `Pushed ${r.version.slice(0, 12)}: ${r.uploaded} object(s), ${size(r.bytes)}.`;
      } catch (e) {
        // Stopped by files that look like secrets: the user decides by name.
        const plan = await client.cloudPlan(project.id).catch(() => null as PushPlan | null);
        if (!plan || plan.secrets.length + plan.secrets_earlier.length === 0) throw e;
        setOpen({ what: "secrets", files: plan.secrets, earlier: plan.secrets_earlier });
        return null;
      }
    });
  const catchUp = () =>
    act("Catching up", async () => {
      const r = await client.cloudCatchUp(project.id);
      const clash = r.outcome?.conflicts ?? [];
      if (clash.length)
        return `Both sides changed the same lines in ${clash.join(", ")}. They are marked in the files; resolve them, then run: octopus versions merge --continue`;
      return r.up_to_date ? "Nothing new in the cloud." : `Caught up: ${r.fetched} object(s) fetched.`;
    });

  if (!v)
    return (
      <div className="grid h-full place-items-center text-text-2">
        {error ? (
          <span className="text-danger">{error}</span>
        ) : (
          <span className="flex items-center gap-2">
            <PixelGlyph tone="analyzing" /> Asking the cloud
          </span>
        )}
      </div>
    );

  const look = v.connected ? relationLook(v) : null;
  const steps = setupSteps(v);
  // What is not allowed is not offered; what is connected already still shows.
  const next = policy?.cloud === false && !v.connected ? undefined : steps.find((s) => !s.done);
  const doStep = (id: StepId) => {
    if (id === "storage") setOpen({ what: "storage" });
    else if (id === "push") void push();
    else if (id === "runtime") setOpen({ what: "host" });
    else document.getElementById("cloud-task")?.focus();
  };

  return (
    <div className="flex h-full min-h-0 flex-col">
      <ManagedNote client={client} part="cloud" />
      <header className="flex items-center gap-3 border-b border-line px-5 py-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2 text-[14px] font-semibold text-text-1">
            {look && <LiveDot tone={look.tone} />} {look ? look.label : "This project is only on this computer"}
          </div>
          <div className="truncate text-[12px] text-text-3">
            {look ? look.hint : next && "Connect storage you own to continue it on another machine or from your phone."}
          </div>
        </div>
        {busy && (
          <span className="flex items-center gap-2 text-[12px] text-text-1" role="status">
            <PixelGlyph tone="shipping" size={12} /> {busy}
          </span>
        )}
        {/* Until the first push, the steps below have the button for it. */}
        {v.connected && next?.id !== "push" && (
          <>
            <Button onClick={() => void catchUp()} disabled={!!busy}>
              <ArrowDownToLine /> Catch Up
            </Button>
            <Button variant="default" onClick={() => void push()} disabled={!!busy}>
              <ArrowUpFromLine /> Push to Cloud
            </Button>
          </>
        )}
      </header>

      {/* Outside the scrolling part: the button that caused it may be far down. */}
      {error && (
        <div role="alert" className="max-h-40 overflow-y-auto whitespace-pre-wrap border-b border-line px-5 py-2 text-danger">
          {error}
        </div>
      )}
      {note && (
        <div role="status" className="border-b border-line px-5 py-2 text-text-1">
          {note}
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto px-6 py-5">
        {next && (
          <Panel icon={ListTodo} title="Set up" aside={`${steps.filter((s) => s.done).length}/${steps.length}`}>
            {steps.map((s) => (
              <div key={s.id} className="flex items-center gap-3 rounded-[8px] px-3 py-2">
                <span
                  className={cn(
                    "grid size-5 shrink-0 place-items-center rounded-full border",
                    s.done ? "border-transparent bg-success/15 text-success" : "border-line-strong text-text-3",
                  )}
                >
                  {s.done && <Check className="size-3" aria-label="Done" />}
                </span>
                <div className="min-w-0 flex-1">
                  <div className={s.done ? "text-text-3" : "text-text-1"}>{s.title}</div>
                  {!s.done && <div className="text-[11px] text-text-3">{s.detail}</div>}
                </div>
                {s.id === next.id && (
                  <Button size="sm" variant="default" onClick={() => doStep(s.id)} disabled={!!busy}>
                    {s.id === "storage" ? "Connect" : s.id === "push" ? "Push" : s.id === "runtime" ? "Add" : "Write it"}
                  </Button>
                )}
              </div>
            ))}
            <button
              className="mx-3 mb-2 mt-1 flex items-center gap-1.5 text-[12px] text-text-3 hover:text-text-1"
              onClick={() => setOpen({ what: "catalog" })}
            >
              <ExternalLink className="size-3.5" /> Providers, free tiers and what to check before signing up
            </button>
          </Panel>
        )}

        {v.connected && (
          <StoragePanel
            v={v}
            busy={!!busy}
            onSync={(value) =>
              void act("Saving", async () => {
                const { when, said } = syncChoice(value);
                await client.cloudSync(project.id, when);
                return said;
              })
            }
            onHandoff={(push) =>
              void act("Saving", async () => {
                await client.cloudHandoff(project.id, push);
                return push
                  ? "Work queued for a machine pushes this copy first."
                  : "Work is queued as the cloud has it, unless you push first.";
              })
            }
            onDevices={() => setOpen({ what: "devices" })}
            onRemovePhone={(device) =>
              void act(`Removing ${device}`, async () => {
                await client.removeLive(project.id, device);
                return `${device} no longer reaches this computer.`;
              })
            }
            onDisconnect={() => setOpen({ what: "disconnect" })}
          />
        )}

        <MachinesPanel
          v={v}
          hosts={hosts}
          machines={machines}
          busy={!!busy}
          client={client}
          project={project}
          onAdd={policy?.hosts === false || next?.id === "runtime" ? undefined : () => setOpen({ what: "host" })}
          onCreate={policy?.hosts === false ? undefined : () => setOpen({ what: "machine" })}
          onDeploy={(host) => setOpen({ what: "deploy", host })}
          onUndeploy={(host) => setOpen({ what: "undeploy", host })}
          onStop={(host) =>
            void act("Stopping", async () => {
              await client.stopRuntime(project.id, host);
              return `Stopped on ${host}. Its files stay there.`;
            })
          }
          onForget={(host) =>
            void act("Forgetting", async () => {
              await client.removeHost(host);
              return `${host} is no longer listed. Anything running on it still runs.`;
            })
          }
          onSigned={() => void loadMachines()}
          onDelete={(machine) => setOpen({ what: "delete", machine })}
          onSchedule={(machine) => setOpen({ what: "schedule", machine })}
        />

        {costs && costs.totals.length > 0 && <CostsPanel c={costs} onPrice={(model) => setOpen({ what: "price", model })} />}

        {v.connected && (
          <JobsPanel
            jobs={jobs}
            busy={!!busy}
            onQueue={(task) =>
              act("Sending", async () => {
                await client.cloudQueue(project.id, task);
                return "Sent. The next free machine takes it.";
              })
            }
          />
        )}
      </div>

      <Errand.Provider value={errand}>
      {open?.what === "storage" && (
        <StorageDialog
          client={client}
          project={project}
          onClose={() => setOpen(null)}
          onDone={() => {
            setOpen(null);
            setNote("Connected. Nothing is uploaded until you push.");
            void load();
          }}
        />
      )}
      {open?.what === "secrets" && (
        <SecretsDialog
          files={open.files}
          earlier={open.earlier}
          onClose={() => setOpen(null)}
          onConfirm={(allow, withoutHistory) => {
            setOpen(null);
            void push(allow, withoutHistory);
          }}
        />
      )}
      {open?.what === "host" && (
        <HostDialog
          client={client}
          known={hosts}
          onClose={() => setOpen(null)}
          onMachine={() => setOpen({ what: "machine" })}
          onDone={(name) => {
            setOpen(v.connected && v.status?.cloud_version ? { what: "deploy", host: name } : null);
            void loadMachines();
          }}
        />
      )}
      {open?.what === "machine" && (
        <MachineDialog
          client={client}
          onClose={() => setOpen(null)}
          onCreate={(m) => {
            void send(`Creating ${m.name}`, async () => {
              const r = await client.createMachine(m);
              return `${r.name} is ready at ${r.address}. It is charged until ${m.delete_in_hours ? "Octopus deletes it" : "you delete it"}.`;
            });
          }}
        />
      )}
      {open?.what === "deploy" && v.connected && (
        <DeployDialog
          host={open.host}
          storage={v.config.storage.kind}
          priced={costs?.prices.map((p) => p.model) ?? []}
          onClose={() => setOpen(null)}
          onConfirm={(o, price) => {
            const host = open.host;
            void send(`Starting on ${host}`, async () => {
              if (price && o.model) await client.setPrice(o.model, price);
              const r = await client.deploy(project.id, host, o);
              const holds = r.sent.length ? ` It now holds: ${r.sent.join(", ")}.` : "";
              const kept = r.kept.length ? ` Its checks do not get ${r.kept.join(", ")}: not allowed on your machines.` : "";
              return `Running on ${r.host}, in ${r.dir}.${holds}${kept}`;
            });
          }}
        />
      )}
      {open?.what === "price" && (
        <PriceDialog
          model={open.model}
          price={costs?.prices.find((p) => p.model === open.model)}
          onClose={() => setOpen(null)}
          onConfirm={(price) => {
            const model = open.model;
            void send("Saving", async () => {
              await client.setPrice(model, price);
              return price ? `${model} counts at that price from now on.` : `${model} has no price any more.`;
            });
          }}
        />
      )}
      {open?.what === "devices" && v.connected && (
        <DevicesDialog
          client={client}
          project={project}
          relay={v.config.storage.kind === "relay"}
          onClose={() => setOpen(null)}
        />
      )}
      {open?.what === "catalog" && <CatalogDialog client={client} onClose={() => setOpen(null)} />}
      {open?.what === "schedule" && (
        <ScheduleDialog
          machine={open.machine}
          onClose={() => setOpen(null)}
          onSet={(at, anyway) => {
            const { name } = open.machine;
            void send("Setting the time", async () => {
              await client.scheduleMachine(name, at, anyway);
              return at ? `${name} will be deleted ${at.toLocaleString(locale())}.` : `${name} stays until you delete it.`;
            });
          }}
        />
      )}
      {open?.what === "delete" && (
        <ConfirmDialog
          title={`Delete ${open.machine.name}`}
          text={`This deletes the machine and its disk at ${open.machine.provider}, and ends its charges. It cannot be undone. Work that was not pushed from it is lost.`}
          typed={open.machine.name}
          action="Delete machine"
          onClose={() => setOpen(null)}
          onConfirm={() => {
            const { name } = open.machine;
            void send(`Deleting ${name}`, async () => {
              const r = await client.deleteMachine(name);
              return `${name} is deleted. It cost about ${money(r.estimated_cost, r.currency)}.`;
            });
          }}
        />
      )}
      {open?.what === "undeploy" && (
        <ConfirmDialog
          title={`Remove this project's runtime from ${open.host}`}
          text="It stops, and its settings, credentials and log are removed. The project's files on the machine stay."
          secret={v.connected && v.config.storage.kind === "relay" ? "Relay admin token, to revoke the machine's access" : undefined}
          action="Remove"
          onClose={() => setOpen(null)}
          onConfirm={(admin) => {
            const { host } = open;
            void send("Removing", async () => {
              const r = await client.undeploy(project.id, host, admin || undefined);
              return r.token_still_valid
                ? `Removed from ${host}, but its relay token still works. Revoke it: octopus cloud unpair ${host}`
                : `Removed from ${host}.`;
            });
          }}
        />
      )}
      {open?.what === "disconnect" && (
        <ConfirmDialog
          title="Disconnect this project"
          text="Octopus forgets the storage and its saved credentials on this device. What is in the cloud stays there."
          action="Disconnect"
          onClose={() => setOpen(null)}
          onConfirm={() => {
            void send("Disconnecting", async () => {
              await client.cloudDisconnect(project.id);
              return "Disconnected. The cloud copy is unchanged.";
            });
          }}
        />
      )}
      </Errand.Provider>
    </div>
  );
}

function Panel({
  icon: Icon,
  title,
  aside,
  children,
}: {
  icon: typeof Server;
  title: string;
  aside?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <section className="mb-5 rounded-[18px] border border-line bg-surface-2 p-2">
      <div className="flex items-center gap-2 px-3 py-2 text-[12px] font-medium text-text-2">
        <Icon className="size-4 text-text-3" /> <span className="flex-1">{title}</span>
        {typeof aside === "string" ? <span className="text-text-3">{aside}</span> : aside}
      </div>
      {children}
    </section>
  );
}

const INTERVALS: [string, string][] = [
  ["", "Only when I push"],
  ["verified", "When work verifies"],
  ["done", "When an agent finishes"],
  ["changes", "After significant changes"],
  ["5", "Every 5 minutes"],
  ["15", "Every 15 minutes"],
  ["30", "Every 30 minutes"],
  ["60", "Every hour"],
];

function StoragePanel({
  v,
  busy,
  onSync,
  onHandoff,
  onDevices,
  onRemovePhone,
  onDisconnect,
}: {
  v: Extract<View, { connected: true }>;
  busy: boolean;
  onSync: (value: string) => void;
  onHandoff: (push: boolean) => void;
  onDevices: () => void;
  onRemovePhone: (device: string) => void;
  onDisconnect: () => void;
}) {
  const s = v.config.storage;
  const where = s.kind === "folder" ? shownPath(s.path) : s.kind === "relay" ? s.url : `${s.bucket} at ${s.endpoint}`;
  const every = syncValue(v.config);
  const known = INTERVALS.some(([m]) => m === every);
  const auto = v.last_auto_push;
  return (
    <Panel
      icon={HardDrive}
      title="Storage"
      aside={
        <span className="flex gap-1">
          <Button size="sm" variant="ghost" onClick={onDevices} disabled={busy}>
            <Smartphone /> Add a device
          </Button>
          <Button size="sm" variant="ghost" onClick={onDisconnect} disabled={busy}>
            Disconnect
          </Button>
        </span>
      }
    >
      <dl className="grid grid-cols-[120px_1fr] gap-x-4 gap-y-1.5 px-3 pb-3 pt-1">
        <Fact label="Where">
          <span className="break-all font-mono text-[12px]">{where}</span>
        </Fact>
        <Fact label="This device">{v.config.device}</Fact>
        {v.status && (
          <Fact label="Cloud version">
            {v.status.cloud_version ? (
              <>
                <span className="font-mono text-[12px]">{v.status.cloud_version.slice(0, 12)}</span>
                <span className="text-text-3"> · pushed by {v.status.cloud_pushed_by}</span>
              </>
            ) : (
              "none yet"
            )}
          </Fact>
        )}
        <Fact label="Upload">
          <select
            value={every}
            disabled={busy}
            onChange={(e) => onSync(e.target.value)}
            className="h-7 rounded-[8px] border border-line bg-surface-3 px-2 text-[12px] text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
            aria-label="When this project is uploaded"
          >
            {INTERVALS.map(([m, label]) => (
              <option key={m} value={m}>
                {label}
              </option>
            ))}
            {!known && <option value={every}>Every {every} minutes</option>}
          </select>
          {auto && (
            <span className={cn("ml-2 text-[12px]", auto.ok ? "text-text-3" : "text-danger")}>
              Last automatic push {ago(auto.at)}: {auto.message}
            </span>
          )}
        </Fact>
        <Fact label="Handing off">
          <label className="flex items-center gap-2 text-[12px] text-text-2">
            <input
              type="checkbox"
              checked={!!v.config.push_before_handoff}
              disabled={busy}
              onChange={(e) => onHandoff(e.target.checked)}
              className="accent-info"
            />
            Push this copy's work before a machine is given a task
          </label>
        </Fact>
        {v.live.phones.length > 0 && (
          <Fact label="Phones that reach this computer">
            <ul className="flex flex-col gap-1">
              {v.live.phones.map((p) => {
                const look = phoneLook(p.device, v.live.now);
                return (
                  <li key={p.device} className="flex items-center gap-2 text-[12px]">
                    <LiveDot tone={look.tone} />
                    <span className="text-text-1">{p.device}</span>
                    <span className="text-text-3">{look.label}</span>
                    <Button size="sm" variant="ghost" onClick={() => onRemovePhone(p.device)} disabled={busy} aria-label={`Keep ${p.device} from this computer`}>
                      Remove
                    </Button>
                  </li>
                );
              })}
            </ul>
            {v.live.now?.problem && <div className="mt-1 text-[12px] text-danger">{v.live.now.problem}</div>}
          </Fact>
        )}
      </dl>
    </Panel>
  );
}

function Fact({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <>
      <dt className="py-1 text-text-3">{label}</dt>
      <dd className="m-0 py-1 text-text-1">{children}</dd>
    </>
  );
}

function MachinesPanel({
  v,
  hosts,
  machines: all,
  busy,
  client,
  project,
  onAdd,
  onCreate,
  onDeploy,
  onUndeploy,
  onStop,
  onForget,
  onSigned,
  onDelete,
  onSchedule,
}: {
  v: View;
  hosts: HostList | null;
  machines: MachineRow[];
  busy: boolean;
  client: Client;
  project: Project;
  /** Nothing where it is offered elsewhere on the page, or not allowed. */
  onAdd?: () => void;
  onCreate?: () => void;
  onDeploy: (host: string) => void;
  onUndeploy: (host: string) => void;
  onStop: (host: string) => void;
  onForget: (host: string) => void;
  onSigned: () => void;
  onDelete: (m: MachineRow) => void;
  onSchedule: (m: MachineRow) => void;
}) {
  const { live: machines, ended } = split(all);
  const ready = v.connected && !!v.status?.cloud_version;
  const runtimes = (v.connected && v.status?.runtimes) || [];
  // A machine that failed half-way has no host, and must still be deletable.
  const alone = machines.filter((m) => !hosts?.hosts.some((h) => h.name === m.name));
  const spent = machines.reduce<Record<string, number>>((a, m) => {
    a[m.price.currency] = (a[m.price.currency] ?? 0) + m.estimated_cost;
    return a;
  }, {});
  return (
    <Panel
      icon={Server}
      title="Machines"
      aside={
        <span className="flex gap-1">
          {onAdd && (
            <Button size="sm" variant="ghost" onClick={onAdd} disabled={busy}>
              <Plus /> Connect one
            </Button>
          )}
          {onCreate && (
            <Button size="sm" variant="ghost" onClick={onCreate} disabled={busy}>
              <Wallet /> Create in my cloud
            </Button>
          )}
        </span>
      }
    >
      {hosts && hosts.hosts.length + alone.length === 0 && (
        <div className="px-3 pb-3 pt-1 text-text-3">
          None yet. A machine that stays on is what lets work continue while this computer is off.
        </div>
      )}
      {hosts?.hosts.map((h) => {
        const m = machines.find((x) => x.name === h.name);
        const here = v.connected && v.deployments.some((d) => d.host === h.name);
        return (
          <HostCard
            key={h.name}
            name={h.name}
            where={h.kind === "ssh" ? h.target : `WSL ${h.distro}`}
            machine={m}
            deployed={here}
            canDeploy={ready}
            runtime={runtimes.find((r) => runsOn(r.holder, h.name))}
            busy={busy}
            client={client}
            project={project}
            onDeploy={() => onDeploy(h.name)}
            onUndeploy={() => onUndeploy(h.name)}
            onStop={() => onStop(h.name)}
            onForget={() => onForget(h.name)}
            signedIn={!!hosts.signed_in?.includes(h.name)}
            onSigned={onSigned}
            onDelete={m && (() => onDelete(m))}
            onSchedule={m && (() => onSchedule(m))}
          />
        );
      })}
      {alone.map((m) => (
        <div key={m.name} className="flex items-center gap-3 rounded-[8px] px-3 py-2 hover:bg-surface-3">
          <LiveDot tone="warning" />
          <div className="min-w-0 flex-1">
            <div className="text-text-1">{m.name}</div>
            <div className="text-[11px] text-text-3">
              {m.provider}: {m.state}. It was not set up; delete it unless you still need it · {money(m.price.monthly, m.price.currency)} a month
            </div>
            <Ends m={m} busy={busy} onSchedule={() => onSchedule(m)} />
          </div>
          <Button size="sm" variant="danger" onClick={() => onDelete(m)} disabled={busy}>
            Delete
          </Button>
        </div>
      ))}
      {ended.map((m) => (
        <div key={`${m.name} ${m.requested_at}`} className="flex items-center gap-3 px-3 py-2">
          <LiveDot tone={m.note ? "warning" : "idle"} />
          <div className="min-w-0 flex-1 text-text-3">
            {m.name}
            <div className="text-[11px]">
              Deleted at the time you chose; it cost about {money(m.estimated_cost, m.price.currency)}.{m.note && ` ${m.note}`}
            </div>
          </div>
        </div>
      ))}
      {machines.length > 0 && (
        <div className="px-3 pb-2 pt-1 text-[11px] text-text-3">
          About{" "}
          {Object.entries(spent)
            .map(([c, n]) => money(n, c))
            .join(" and ")}{" "}
          since they were created, estimated from hourly prices. Your provider&apos;s bill is what counts, and a machine that is switched
          off is still charged.
        </div>
      )}
    </Panel>
  );
}

/** When this machine is deleted by itself, and the way to choose it. */
function Ends({ m, busy, onSchedule }: { m: MachineRow; busy: boolean; onSchedule: () => void }) {
  const e = ending(m);
  return (
    <div className="text-[11px] text-text-3">
      {e && <span className={e.tone === "warning" ? "text-warning" : undefined}>{e.text} · </span>}
      <button
        type="button"
        onClick={onSchedule}
        disabled={busy}
        aria-label={e ? `Change when ${m.name} is deleted` : `Delete ${m.name} later`}
        className="rounded text-text-2 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60 disabled:opacity-50"
      >
        {e ? "Change" : "Delete it later"}
      </button>
    </div>
  );
}

/** This month over all projects and machines. Estimates, and said to be. */
function CostsPanel({ c, onPrice }: { c: Costs; onPrice: (model: string) => void }) {
  const rows = [
    ...c.machines.map((m) => ({
      key: `m:${m.name}:${m.so_far}`,
      name: m.name,
      what: `${m.provider} ${m.size}`,
      so_far: money(m.so_far, m.currency),
      next: m.deleted ? "deleted" : heading(m, m.currency),
    })),
    ...c.projects.map((p, i) => ({
      key: `p:${i}`,
      name: p.name,
      what: spentOn(p.parts),
      so_far: known(p),
      next: "",
    })),
  ];
  return (
    <Panel icon={ChartLine} title="Costs this month" aside="Estimates, all projects">
      <div className="flex flex-wrap gap-x-10 gap-y-3 px-3 pb-3 pt-1">
        {c.totals.map((t) => (
          <div key={t.currency}>
            <div className="text-[20px] font-medium tabular-nums text-text-1">{money(t.so_far, t.currency)}</div>
            <div className="text-[12px] text-text-3">{t.at_least ? "known so far" : "so far"}, {heading(t, t.currency, t.at_least)}</div>
          </div>
        ))}
      </div>
      {rows.map((r) => (
        <div key={r.key} className="flex flex-wrap items-baseline gap-x-3 px-3 py-1 text-[13px]">
          <span className="text-text-1">{r.name}</span>
          <span className="min-w-0 flex-1 text-[12px] text-text-3">{r.what}</span>
          {r.next && <span className="text-[12px] text-text-3">{r.next}</span>}
          <span className="tabular-nums text-text-2">{r.so_far}</span>
        </div>
      ))}
      {(c.unpriced.length > 0 || c.prices.length > 0) && (
        <div className="mt-2 border-t border-line pt-2">
          {[...c.unpriced.map((model) => ({ model, price: undefined })), ...c.prices.map((p) => ({ model: p.model, price: p }))].map(
            ({ model, price }) => (
              <div key={model} className="flex flex-wrap items-center gap-x-3 px-3 py-0.5 text-[13px]">
                <span className="min-w-0 truncate font-mono text-[12px] text-text-1">{model}</span>
                <span className={cn("min-w-0 flex-1 text-[12px]", price ? "text-text-3" : "text-warning")}>
                  {price ? `$${price.input_per_mtok} in, $${price.output_per_mtok} out per million tokens` : "no price, so not counted"}
                </span>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => onPrice(model)}
                  aria-label={`${price ? "Change" : "Set"} the price of ${model}`}
                >
                  {price ? "Change" : "Set price"}
                </Button>
              </div>
            ),
          )}
        </div>
      )}
      <ul className="m-0 list-none space-y-1 px-3 pb-2 pt-2 text-[12px] text-text-3">
        {c.notes.map((n) => (
          <li key={n}>{n}</li>
        ))}
      </ul>
    </Panel>
  );
}

function HostCard(p: {
  name: string;
  where: string;
  machine: MachineRow | undefined;
  deployed: boolean;
  canDeploy: boolean;
  runtime: { state: string; jobs_today: number; usd_today: number } | undefined;
  busy: boolean;
  client: Client;
  project: Project;
  onDeploy: () => void;
  onUndeploy: () => void;
  onStop: () => void;
  onForget: () => void;
  signedIn: boolean;
  /** The user signed in or out. */
  onSigned: () => void;
  onDelete: (() => void) | undefined;
  onSchedule: (() => void) | undefined;
}) {
  const [probe, setProbe] = useState<HostProbe | string | null>(null);
  const [checking, setChecking] = useState(false);
  const [log, setLog] = useState<{ running: boolean; managed: boolean; log: string } | null>(null);
  const check = async (signIn = false) => {
    setChecking(true);
    try {
      setProbe(await (signIn ? p.client.signInTo(p.name) : p.client.probeHost(p.name)));
      if (signIn) p.onSigned();
      if (p.deployed) setLog((await p.client.runtimeOn(p.project.id, p.name)).runtime);
    } catch (e) {
      setProbe((e as Error).message);
    } finally {
      setChecking(false);
    }
  };
  const signOut = async () => {
    setChecking(true);
    try {
      await p.client.signOutOf(p.name);
      setProbe(null);
      p.onSigned();
    } catch (e) {
      setProbe((e as Error).message);
    } finally {
      setChecking(false);
    }
  };
  const refused = typeof probe === "string" && wantsSignIn(probe);
  const working = p.runtime?.state === "working";
  const tone = typeof probe === "string" ? "danger" : working ? "creating" : p.deployed ? "success" : "idle";
  return (
    <div className="rounded-[8px] px-3 py-2 hover:bg-surface-3">
      <div className="flex items-center gap-3">
        {working ? <PixelGlyph tone="creating" size={12} /> : <LiveDot tone={tone} />}
        <div className="min-w-0 flex-1">
          <div className="text-text-1">{p.name}</div>
          <div className="truncate text-[11px] text-text-3">
            <span className="font-mono">{p.where}</span>
            {p.signedIn ? " · signed in" : ""}
            {p.deployed ? " · runs this project" : ""}
            {p.runtime ? ` · ${p.runtime.state}, ${p.runtime.jobs_today} job(s) and $${p.runtime.usd_today.toFixed(2)} today` : ""}
            {p.machine ? ` · ${money(p.machine.price.monthly, p.machine.price.currency)} a month` : ""}
          </div>
          {p.machine && p.onSchedule && <Ends m={p.machine} busy={p.busy} onSchedule={p.onSchedule} />}
        </div>
        {p.signedIn && (
          <Button size="sm" variant="ghost" onClick={() => void signOut()} disabled={checking}>
            Sign out
          </Button>
        )}
        {refused ? (
          <Button size="sm" variant="default" onClick={() => void check(true)} disabled={checking}>
            {checking ? "Signing in" : "Sign in"}
          </Button>
        ) : (
          <Button size="sm" variant="ghost" onClick={() => void check()} disabled={checking}>
            {checking ? "Checking" : "Check"}
          </Button>
        )}
        {p.deployed ? (
          <>
            <Button size="sm" variant="ghost" onClick={p.onStop} disabled={p.busy}>
              Stop
            </Button>
            <Button size="sm" variant="ghost" onClick={p.onUndeploy} disabled={p.busy}>
              Remove
            </Button>
          </>
        ) : (
          <Button
            size="sm"
            onClick={p.onDeploy}
            disabled={p.busy || !p.canDeploy}
            title={p.canDeploy ? undefined : "Push to Cloud first: the machine starts from the cloud version"}
          >
            Run this project here
          </Button>
        )}
        {p.onDelete ? (
          <Button size="sm" variant="danger" onClick={p.onDelete} disabled={p.busy || p.deployed}>
            Delete
          </Button>
        ) : (
          !p.deployed && (
            <Button size="sm" variant="ghost" onClick={p.onForget} disabled={p.busy}>
              Forget
            </Button>
          )
        )}
      </div>
      {typeof probe === "string" && <div className="mt-1 whitespace-pre-wrap pl-5 text-[12px] text-danger">{probe}</div>}
      {probe && typeof probe !== "string" && (
        <div className="mt-1 pl-5 text-[12px] text-text-2">
          {probe.os} {probe.arch} · {probe.cpus} cpu · {size(probe.memory_mb * 1024 * 1024)} memory ·{" "}
          {size(probe.disk_free_mb * 1024 * 1024)} free · {probe.octopus ? "Octopus installed" : "Octopus not installed"}
          {log && ` · runtime ${log.running ? "running" : "stopped"}${log.managed ? ", starts at boot" : ""}`}
        </div>
      )}
      {log?.log.trim() && (
        <pre className="mt-1 max-h-32 overflow-auto rounded-[8px] bg-surface-1 p-2 pl-5 font-mono text-[11px] text-text-2">
          {log.log.trim()}
        </pre>
      )}
    </div>
  );
}

function JobsPanel({
  jobs,
  busy,
  onQueue,
}: {
  jobs: CloudJob[];
  busy: boolean;
  onQueue: (task: string) => Promise<string | null>;
}) {
  const [task, setTask] = useState("");
  const now = Date.now();
  const send = () => {
    const t = task.trim();
    if (t) void onQueue(t).then((why) => why ?? setTask(""));
  };
  return (
    <Panel icon={ListTodo} title="Remote work">
      <div className="flex gap-2 px-3 pb-2 pt-1">
        <Input
          id="cloud-task"
          value={task}
          onChange={(e) => setTask(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && !busy && send()}
          placeholder="What should your machines do?"
          aria-label="Task for your machines"
        />
        <Button onClick={send} disabled={busy || !task.trim()}>
          Send
        </Button>
      </div>
      {[...jobs].reverse().map((j) => {
        const l = jobLook(j, now);
        return (
          <div key={j.job.id} className="flex items-start gap-3 rounded-[8px] px-3 py-2 hover:bg-surface-3">
            <span className="mt-1.5">
              {l.tone === "creating" ? <PixelGlyph tone="creating" size={11} /> : <LiveDot tone={l.tone} />}
            </span>
            <div className="min-w-0 flex-1">
              <div className="line-clamp-2 text-text-1">{j.job.objective}</div>
              <div className="text-[11px] text-text-3">
                {l.label} · from {j.job.created_by} {ago(j.job.created_at)}
                {j.result?.cost_usd != null && ` · about $${j.result.cost_usd.toFixed(2)}`}
              </div>
              {j.result?.summary && (
                <div className="mt-1 line-clamp-4 whitespace-pre-wrap text-[12px] text-text-2">{j.result.summary}</div>
              )}
            </div>
          </div>
        );
      })}
    </Panel>
  );
}
