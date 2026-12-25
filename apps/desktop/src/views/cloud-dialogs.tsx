import { ExternalLink } from "lucide-react";
import { useEffect, useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type {
  CatalogEntry,
  Client,
  ComputeProvider,
  DeployOptions,
  HostList,
  MachineRow,
  ModelPrice,
  Offer,
  Project,
  StorageRequest,
} from "@/lib/api";
import { Field, Segments, Shell, useRequest } from "@/components/form";
import { acceptable, forInput, money, monthly, typedPrice, validName } from "@/lib/cloud";

const opt = (s: string) => s.trim() || undefined;

export function StorageDialog({
  client,
  project,
  onClose,
  onDone,
}: {
  client: Client;
  project: Project;
  onClose: () => void;
  onDone: () => void;
}) {
  const [kind, setKind] = useState<StorageRequest["kind"]>("s3");
  const [path, setPath] = useState("");
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [endpoint, setEndpoint] = useState("");
  const [bucket, setBucket] = useState("");
  const [region, setRegion] = useState("auto");
  const [pathStyle, setPathStyle] = useState(false);
  const [access, setAccess] = useState("");
  const [secret, setSecret] = useState("");
  const { busy, error, run } = useRequest();
  const ready =
    kind === "folder" ? !!path.trim() : kind === "relay" ? !!url.trim() : !!endpoint.trim() && !!bucket.trim();
  const connect = () =>
    run(async () => {
      await client.cloudConnect(
        project.id,
        kind === "folder"
          ? { kind, path: path.trim() }
          : kind === "relay"
            ? { kind, url: url.trim(), token: opt(token) }
            : {
                kind,
                endpoint: endpoint.trim(),
                bucket: bucket.trim(),
                region: opt(region),
                path_style: pathStyle,
                access_key: opt(access),
                secret_key: opt(secret),
              },
      );
      onDone();
    });
  return (
    <Shell
      title="Where should this project be kept?"
      text="Storage you own. Director encrypts everything on this device first, so the storage holds only sealed data."
      action="Connect"
      busy={busy}
      error={error}
      disabled={!ready}
      onAction={() => void connect()}
      onClose={onClose}
    >
      <Segments
        label="Kind of storage"
        value={kind}
        onChange={setKind}
        options={[
          ["s3", "S3-compatible"],
          ["relay", "My relay"],
          ["folder", "Folder or NAS"],
        ]}
      />
      {kind === "folder" && (
        <Field
          label="Folder"
          value={path}
          onChange={(e) => setPath(e.target.value)}
          placeholder="Full path, e.g. \\nas\projects\director"
          hint="A disk or a network share. Not a Dropbox, OneDrive or iCloud folder: those can lose one device's work."
          autoFocus
        />
      )}
      {kind === "relay" && (
        <>
          <Field
            label="Relay address"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder="https://relay.example.com"
            hint="A small server you run with: director relay serve. Phones connect through it."
            autoFocus
          />
          <Field
            label="This device's token"
            type="password"
            value={token}
            onChange={(e) => setToken(e.target.value)}
            hint="Kept in the system keychain."
          />
        </>
      )}
      {kind === "s3" && (
        <>
          <Field
            label="Endpoint"
            value={endpoint}
            onChange={(e) => setEndpoint(e.target.value)}
            placeholder="https://<account>.r2.cloudflarestorage.com"
            hint="Cloudflare R2, Backblaze B2, AWS S3, MinIO and others. Director checks that it can be used safely by two devices."
            autoFocus
          />
          <div className="grid grid-cols-2 gap-3">
            <Field label="Bucket" value={bucket} onChange={(e) => setBucket(e.target.value)} />
            <Field label="Region" value={region} onChange={(e) => setRegion(e.target.value)} />
            <Field label="Access key ID" value={access} onChange={(e) => setAccess(e.target.value)} />
            <Field label="Secret access key" type="password" value={secret} onChange={(e) => setSecret(e.target.value)} />
          </div>
          <label className="flex items-center gap-2 text-[12px] text-text-2">
            <input type="checkbox" checked={pathStyle} onChange={(e) => setPathStyle(e.target.checked)} />
            Bucket in the path (MinIO)
          </label>
          <div className="text-[11px] text-text-3">
            Make a key for this one bucket only. It is kept in the system keychain, never in the project.
          </div>
        </>
      )}
    </Shell>
  );
}

/** A push stopped by files that look like secrets. Deleting a file does not
 *  take it out of earlier versions, so those can be left here instead. */
export function SecretsDialog({
  files,
  earlier,
  onClose,
  onConfirm,
}: {
  files: string[];
  earlier: string[];
  onClose: () => void;
  onConfirm: (allow: string[], withoutHistory: boolean) => void;
}) {
  const [allow, setAllow] = useState<string[]>([]);
  const [history, setHistory] = useState<"leave" | "send">("leave");
  const needed = history === "leave" ? files : [...files, ...earlier];
  const tick = (f: string) => (
    <label key={f} className="flex items-center gap-2 font-mono text-[12px] text-text-1">
      <input
        type="checkbox"
        checked={allow.includes(f)}
        onChange={(e) => setAllow((a) => (e.target.checked ? [...a, f] : a.filter((x) => x !== f)))}
      />
      {f}
    </label>
  );
  return (
    <Shell
      title="Some files look like secrets"
      text="Nothing was uploaded. Everything you push can be read by every device and machine you add to this project."
      action={files.length || history === "send" ? "Push with the ticked files" : "Push without earlier versions"}
      disabled={!needed.every((f) => allow.includes(f))}
      onAction={() => onConfirm(allow.filter((f) => needed.includes(f)), earlier.length > 0 && history === "leave")}
      onClose={onClose}
    >
      {files.length > 0 && (
        <>
          <div className="text-[12px] text-text-2">
            In the project now. Tick the ones that are safe to upload. For the others, cancel and list them in
            .gitignore.
          </div>
          {files.map(tick)}
        </>
      )}
      {earlier.length > 0 && (
        <>
          <div className="text-[12px] text-text-2">
            Deleted or changed since, but still in earlier versions:{" "}
            <span className="font-mono">{earlier.join(", ")}</span>. The part after @ tells different contents apart.
          </div>
          <Segments
            label="Earlier versions"
            value={history}
            onChange={setHistory}
            options={[
              ["leave", "Keep those versions here"],
              ["send", "Upload them too"],
            ]}
          />
          {history === "send" && earlier.map(tick)}
        </>
      )}
    </Shell>
  );
}

export function HostDialog({
  client,
  known,
  onClose,
  onDone,
  onMachine,
}: {
  client: Client;
  known: HostList | null;
  onClose: () => void;
  onDone: (name: string) => void;
  onMachine: () => void;
}) {
  const wsl = known?.wsl ?? [];
  const [kind, setKind] = useState<"ssh" | "wsl">("ssh");
  const [name, setName] = useState("");
  const [target, setTarget] = useState("");
  const [port, setPort] = useState("");
  const [distro, setDistro] = useState(wsl[0] ?? "");
  const { busy, error, run } = useRequest();
  const list = useId();
  const ask = async (windows: boolean) => {
    await client.addHost(
      kind === "ssh"
        ? { kind, name, target: target.trim(), port: port ? Number(port) : undefined, windows }
        : { kind, name, distro },
    );
    await client.probeHost(name);
  };
  const add = () =>
    run(async () => {
      try {
        await ask(false).catch((e: unknown) => {
          // It was reached, and answered as a Windows machine does.
          if (kind === "ssh" && String(e).includes("--windows")) return ask(true);
          throw e;
        });
      } catch (e) {
        // Not kept: a machine that never answered is only clutter.
        await client.removeHost(name).catch(() => undefined);
        throw e;
      }
      onDone(name);
    });
  return (
    <Shell
      title="Connect a machine"
      text="Any Linux, macOS or Windows machine you can reach with SSH (Windows needs Git on it), or a WSL distribution on this computer. Nothing is installed until you run a project there."
      action={busy ? "Checking it answers" : "Connect"}
      busy={busy}
      error={error}
      disabled={!validName(name) || (kind === "ssh" ? !target.trim() || !/^\d*$/.test(port) : !distro)}
      onAction={() => void add()}
      onClose={onClose}
    >
      {wsl.length > 0 && (
        <Segments
          label="How it is reached"
          value={kind}
          onChange={setKind}
          options={[
            ["ssh", "SSH"],
            ["wsl", "WSL"],
          ]}
        />
      )}
      <Field
        label="Name"
        value={name}
        onChange={(e) => setName(e.target.value.toLowerCase())}
        placeholder="home-server"
        hint="Lowercase letters, digits and -."
        autoFocus
      />
      {kind === "ssh" ? (
        <div className="grid grid-cols-[1fr_96px] gap-3">
          <Field
            label="SSH address"
            value={target}
            onChange={(e) => setTarget(e.target.value)}
            placeholder="me@192.168.1.20"
            list={list}
            hint="Uses your own SSH keys and settings. Connect once in a terminal first, so its host key is known."
          />
          <Field label="Port" value={port} onChange={(e) => setPort(e.target.value)} placeholder="22" inputMode="numeric" />
          <datalist id={list}>
            {known?.ssh_aliases.map((a) => (
              <option key={a} value={a} />
            ))}
          </datalist>
        </div>
      ) : (
        <label className="text-[12px] text-text-2">
          Distribution
          <select
            value={distro}
            onChange={(e) => setDistro(e.target.value)}
            className="mt-1 block h-8 w-full rounded-[8px] border border-line bg-surface-3 px-2 text-[13px] text-text-1 outline-none"
          >
            {wsl.map((d) => (
              <option key={d}>{d}</option>
            ))}
          </select>
        </label>
      )}
      <button type="button" className="self-start text-[12px] text-text-3 hover:text-text-1" onClick={onMachine}>
        No machine yet? Create one in your own cloud account
      </button>
    </Shell>
  );
}

const PROVIDERS: [ComputeProvider, string][] = [
  ["hetzner", "Hetzner"],
  ["digitalocean", "DigitalOcean"],
];

type Hours = "" | "8" | "24" | "168";
const SOON: [Exclude<Hours, "">, string][] = [
  ["8", "8 hours"],
  ["24", "a day"],
  ["168", "a week"],
];
const ENDING =
  "Director does this while it runs on this computer. If this computer is off then, the machine stays, and is charged, until Director runs again.";

/** When a machine is deleted by itself. */
export function ScheduleDialog({
  machine,
  onClose,
  onSet,
}: {
  machine: MachineRow;
  onClose: () => void;
  onSet: (at: Date | null, anyway: boolean) => void;
}) {
  const [at, setAt] = useState(() => {
    const set = machine.delete_at ? new Date(machine.delete_at) : null;
    return forInput(set && set > new Date() ? set : new Date(Date.now() + 8 * 3_600_000));
  });
  const [anyway, setAnyway] = useState(machine.delete_anyway);
  const when = new Date(at);
  const good = !Number.isNaN(when.getTime()) && when > new Date();
  return (
    <Shell
      title={`Delete ${machine.name} later`}
      text={`The machine and its disk at ${machine.provider} are deleted at the time you choose, which ends its charges. It cannot be undone then. Until then you can change or clear the time.`}
      action="Set time"
      disabled={!good}
      onAction={() => onSet(when, anyway)}
      onClose={onClose}
    >
      <Field
        label="Delete it at"
        type="datetime-local"
        value={at}
        onChange={(e) => setAt(e.target.value)}
        hint={good ? undefined : "Choose a time that has not passed."}
        autoFocus
      />
      <div className="flex flex-wrap gap-1">
        {SOON.map(([h, text]) => (
          <Button
            key={h}
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => setAt(forInput(new Date(Date.now() + Number(h) * 3_600_000)))}
          >
            In {text}
          </Button>
        ))}
      </div>
      <label className="flex items-start gap-2 text-[12px] text-text-2">
        <input type="checkbox" className="mt-0.5" checked={anyway} onChange={(e) => setAnyway(e.target.checked)} />
        <span>
          Delete it even with work on it
          <span className="block text-[11px] text-text-3">
            Otherwise it is kept, and you are told here, while a task, worker or terminal is running there, a project has
            changes that are not in the cloud, or it cannot be checked. Other programs you started there do not keep it.
          </span>
        </span>
      </label>
      <div className="text-[11px] text-text-3">{ENDING}</div>
      {machine.delete_at && (
        <button
          type="button"
          className="self-start text-[12px] text-text-3 hover:text-text-1"
          onClick={() => onSet(null, false)}
        >
          Clear the time and keep it
        </button>
      )}
    </Shell>
  );
}

/** Account, size, then the price in full before anything is created. */
export function MachineDialog({
  client,
  onClose,
  onCreate,
}: {
  client: Client;
  onClose: () => void;
  onCreate: (m: {
    name: string;
    provider: ComputeProvider;
    size: string;
    region: string;
    accept_monthly: number;
    delete_in_hours?: number;
  }) => void;
}) {
  const [provider, setProvider] = useState<ComputeProvider>("hetzner");
  const [token, setToken] = useState("");
  const [offers, setOffers] = useState<Offer[] | null>(null);
  const [chosen, setChosen] = useState<Offer | null>(null);
  const [name, setName] = useState("director-box");
  const [hours, setHours] = useState<Hours>("");
  const { busy, error, run } = useRequest();
  const reset = (p: ComputeProvider) => {
    setProvider(p);
    setOffers(null);
    setChosen(null);
    setToken("");
  };
  const look = () =>
    run(async () => {
      if (token.trim()) await client.connectCompute(provider, token.trim());
      setToken("");
      setOffers(await client.machineSizes(provider, 2));
    });
  const label = PROVIDERS.find(([p]) => p === provider)?.[1];
  if (chosen)
    return (
      <Shell
        title={`Create ${chosen.size} in ${chosen.region}`}
        text={`${label} charges your account ${monthly(chosen.price)} (${chosen.price.hourly.toFixed(4)} ${chosen.price.currency} an hour) from now until the machine is deleted, also while it is switched off. Extra traffic, backups and taxes can add to it.`}
        action={`Create for ${money(chosen.price.monthly, chosen.price.currency)} a month`}
        disabled={!validName(name)}
        onAction={() =>
          onCreate({
            name,
            provider,
            size: chosen.size,
            region: chosen.region,
            accept_monthly: acceptable(chosen.price),
            delete_in_hours: hours ? Number(hours) : undefined,
          })
        }
        onClose={onClose}
      >
        <Field
          label="Name"
          value={name}
          onChange={(e) => setName(e.target.value.toLowerCase())}
          hint="Lowercase letters, digits and -."
          autoFocus
        />
        <div>
          <div className="mb-1 text-[12px] text-text-2">Delete it again</div>
          <Segments
            label="Delete it again"
            value={hours}
            onChange={setHours}
            options={[["", "When I say so"], ...SOON.map(([h, t]): [Hours, string] => [h, `In ${t}`])]}
          />
          {hours && <div className="mt-1 text-[11px] text-text-3">{ENDING}</div>}
        </div>
        <div className="text-[12px] text-text-2">
          {chosen.cpus} cpu · {(chosen.memory_mb / 1024).toFixed(0)} GB memory · {chosen.disk_gb} GB disk · {chosen.arch}
        </div>
        <div className="text-[11px] text-text-3">
          If the price rose since this list was loaded, nothing is created. Director sets up its own SSH key and closes
          root login.
        </div>
        <button type="button" className="self-start text-[12px] text-text-3 hover:text-text-1" onClick={() => setChosen(null)}>
          Back to sizes
        </button>
      </Shell>
    );
  return (
    <Shell
      title="Create a machine in your cloud account"
      text="In your account, on your bill. You see the price and confirm it before anything is created."
      action={offers ? "Reload sizes" : "Show sizes and prices"}
      busy={busy}
      error={error}
      onAction={() => void look()}
      onClose={onClose}
    >
      <Segments label="Provider" value={provider} onChange={reset} options={PROVIDERS} />
      <Field
        label={`${label} API token`}
        type="password"
        value={token}
        onChange={(e) => setToken(e.target.value)}
        hint="Leave it empty when you saved one before. It is kept in the system keychain and never sent to a machine."
        autoFocus
      />
      {offers?.length === 0 && <div className="text-text-3">Nothing available with at least 2 GB memory.</div>}
      {offers && offers.length > 0 && (
        <div className="max-h-64 overflow-y-auto rounded-[12px] border border-line">
          {offers.map((o) => (
            <button
              key={`${o.size}/${o.region}`}
              type="button"
              onClick={() => setChosen(o)}
              className="flex w-full items-center gap-3 px-3 py-2 text-left outline-none hover:bg-surface-3 focus-visible:bg-surface-3"
            >
              <span className="w-32 truncate font-mono text-[12px] text-text-1">{o.size}</span>
              <span className="w-12 text-[12px] text-text-3">{o.region}</span>
              <span className="flex-1 text-[12px] text-text-2">
                {o.cpus} cpu · {(o.memory_mb / 1024).toFixed(0)} GB · {o.disk_gb} GB disk · {o.arch}
              </span>
              <span className="text-text-1">
                {money(o.price.monthly, o.price.currency)}
                <span className="text-[11px] text-text-3">/month</span>
              </span>
            </button>
          ))}
        </div>
      )}
    </Shell>
  );
}

/** The two or three prices of a model, as its provider lists them. */
function PriceFields(p: {
  input: string;
  output: string;
  cached: string;
  onInput: (v: string) => void;
  onOutput: (v: string) => void;
  onCached: (v: string) => void;
  focus?: boolean;
}) {
  return (
    <div className="grid grid-cols-3 gap-3">
      <Field
        label="Input ($)"
        value={p.input}
        onChange={(e) => p.onInput(e.target.value)}
        inputMode="decimal"
        autoFocus={p.focus}
      />
      <Field label="Output ($)" value={p.output} onChange={(e) => p.onOutput(e.target.value)} inputMode="decimal" />
      <Field
        label="Cached input ($)"
        value={p.cached}
        onChange={(e) => p.onCached(e.target.value)}
        inputMode="decimal"
        placeholder="as input"
      />
    </div>
  );
}

export function PriceDialog({
  model,
  price,
  onClose,
  onConfirm,
}: {
  model: string;
  price: ModelPrice | undefined;
  onClose: () => void;
  onConfirm: (p: ModelPrice | null) => void;
}) {
  const [input, setInput] = useState(price ? String(price.input_per_mtok) : "");
  const [output, setOutput] = useState(price ? String(price.output_per_mtok) : "");
  const [cached, setCached] = useState(price?.cached_input_per_mtok != null ? String(price.cached_input_per_mtok) : "");
  const typed = typedPrice(input, output, cached);
  return (
    <Shell
      title={`What ${model} costs`}
      text="Per million tokens, as your provider lists it. Director knows no prices itself. Earlier use without a known cost is counted too."
      action="Save"
      disabled={!typed}
      onAction={() => typed && onConfirm(typed)}
      onClose={onClose}
    >
      <PriceFields
        input={input}
        output={output}
        cached={cached}
        onInput={setInput}
        onOutput={setOutput}
        onCached={setCached}
        focus
      />
      <div className="text-[11px] text-text-3">A model that runs on your own computer costs 0.</div>
      {price && (
        <button
          type="button"
          className="self-start text-[12px] text-text-3 hover:text-text-1"
          onClick={() => onConfirm(null)}
        >
          Forget this price
        </button>
      )}
    </Shell>
  );
}

const lines = (s: string) =>
  s
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);

export function DeployDialog({
  host,
  storage,
  priced,
  onClose,
  onConfirm,
}: {
  host: string;
  storage: "folder" | "relay" | "s3";
  /** Models that have a price. */
  priced: string[];
  onClose: () => void;
  /** With the model's price when it had none and the daily limit needs it. */
  onConfirm: (o: DeployOptions, price: ModelPrice | null) => void;
}) {
  const [model, setModel] = useState("");
  const [env, setEnv] = useState("");
  const [checks, setChecks] = useState("");
  const [budget, setBudget] = useState("5");
  const [idle, setIdle] = useState("");
  const [share, setShare] = useState("");
  const [admin, setAdmin] = useState("");
  const [binary, setBinary] = useState("");
  const [input, setInput] = useState("");
  const [output, setOutput] = useState("");
  const [cached, setCached] = useState("");
  const checksId = useId();
  const unpriced = !!budget.trim() && !!model.trim() && !priced.includes(model.trim().replace(/^[^/@]+@/, ""));
  const price = unpriced ? typedPrice(input, output, cached) : null;
  const number = (s: string) => (s.trim() ? Number(s) : undefined);
  const bad =
    Number.isNaN(number(budget) ?? 0) ||
    Number.isNaN(number(idle) ?? 0) ||
    (unpriced && !price) ||
    (storage === "folder" && !share.trim()) ||
    (storage === "relay" && !admin.trim());
  return (
    <Shell
      title={`Run this project on ${host}`}
      text="Installs Director there, gives it the cloud version of this project and starts a runtime that takes the tasks you send."
      action="Start"
      disabled={bad}
      onAction={() =>
        onConfirm(
          {
            model: opt(model),
            env: env.split(/[\s,]+/).filter(Boolean),
            allowed_checks: lines(checks),
            max_usd_per_day: number(budget),
            idle_exit_minutes: number(idle),
            storage_path: opt(share),
            relay_admin: opt(admin),
            binary: opt(binary),
          },
          price,
        )
      }
      onClose={onClose}
    >
      <Field
        label="Model"
        value={model}
        onChange={(e) => setModel(e.target.value)}
        placeholder="anthropic/claude-opus-5-5"
        hint="What tasks use there. The machine needs its key: name the variable below."
        autoFocus
      />
      <Field
        label="Variables of this computer to send there"
        value={env}
        onChange={(e) => setEnv(e.target.value)}
        placeholder="ANTHROPIC_API_KEY"
        hint="Only the ones you name are sent. The machine keeps them in a file only its user can read."
      />
      <div>
        <label htmlFor={checksId} className="text-[12px] text-text-2">
          Checks tasks may run, one per line
        </label>
        <textarea
          id={checksId}
          value={checks}
          onChange={(e) => setChecks(e.target.value)}
          rows={2}
          placeholder="cargo test"
          className="mt-1 w-full rounded-[8px] border border-line bg-surface-3 px-2.5 py-1.5 font-mono text-[12px] text-text-1 outline-none placeholder:text-text-3 focus-visible:ring-2 focus-visible:ring-info/60"
        />
      </div>
      <div className="grid grid-cols-2 gap-3">
        <Field
          label="Most to spend on models a day ($)"
          value={budget}
          onChange={(e) => setBudget(e.target.value)}
          inputMode="decimal"
          hint="Estimated. It stops taking tasks after that."
        />
        <Field
          label="Stop when idle for (minutes)"
          value={idle}
          onChange={(e) => setIdle(e.target.value)}
          inputMode="numeric"
          hint="Empty: never. This stops the runtime, not the machine's bill."
        />
      </div>
      {unpriced && (
        <div>
          <div className="mb-1 text-[12px] text-text-2">
            What {model.trim()} costs per million tokens, so the daily limit can be measured
          </div>
          <PriceFields
            input={input}
            output={output}
            cached={cached}
            onInput={setInput}
            onOutput={setOutput}
            onCached={setCached}
          />
        </div>
      )}
      {storage === "folder" && (
        <Field
          label="Where that machine mounts the shared folder"
          value={share}
          onChange={(e) => setShare(e.target.value)}
          placeholder="/mnt/nas/director"
          hint="Both machines must use the same network share."
        />
      )}
      {storage === "relay" && (
        <Field
          label="Relay admin token"
          type="password"
          value={admin}
          onChange={(e) => setAdmin(e.target.value)}
          hint="Used once, to give the machine a token of its own that you can revoke. Not saved."
        />
      )}
      <Field
        label="Director program for that machine (optional)"
        value={binary}
        onChange={(e) => setBinary(e.target.value)}
        placeholder="Full path on this computer"
        hint="Needed when it runs another system than this computer and has no Director yet."
      />
    </Shell>
  );
}

/** A join code for a computer or a pairing link for a phone. Both hold the
 *  project key, so each is made on request and shown once. */
export function DevicesDialog({
  client,
  project,
  relay,
  onClose,
}: {
  client: Client;
  project: Project;
  relay: boolean;
  onClose: () => void;
}) {
  const [kind, setKind] = useState<"computer" | "phone">("computer");
  const [device, setDevice] = useState("phone");
  const [admin, setAdmin] = useState("");
  const [live, setLive] = useState(false);
  const [code, setCode] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const { busy, error, run } = useRequest();
  const make = () =>
    run(async () => {
      setCopied(false);
      setCode(
        kind === "computer"
          ? (await client.cloudInvite(project.id)).code
          : (await client.cloudPair(project.id, device.trim(), admin.trim(), live)).link,
      );
      setAdmin("");
    });
  return (
    <Shell
      title="Add one of your devices"
      text="The code holds this project's key: whoever has it can read every version. Use it only on a device you own, and do not send it through a chat."
      action={kind === "computer" ? "Make a join code" : "Make a pairing link"}
      busy={busy}
      error={error}
      disabled={kind === "phone" && (!relay || !validName(device.trim()) || !admin.trim())}
      onAction={() => void make()}
      onClose={onClose}
    >
      <Segments
        label="Kind of device"
        value={kind}
        onChange={(k) => {
          setKind(k);
          setCode(null);
        }}
        options={[
          ["computer", "Computer"],
          ["phone", "Phone"],
        ]}
      />
      {kind === "phone" && !relay && (
        <div className="text-[12px] text-warning">
          Phones connect through a relay. This project uses other storage.
        </div>
      )}
      {kind === "phone" && relay && (
        <>
          <Field label="Device name" value={device} onChange={(e) => setDevice(e.target.value.toLowerCase())} />
          <Field
            label="Relay admin token"
            type="password"
            value={admin}
            onChange={(e) => setAdmin(e.target.value)}
            hint="Used once. Not saved."
          />
          <label className="flex items-start gap-2 text-[12px] text-text-2">
            <input
              type="checkbox"
              checked={live}
              onChange={(e) => {
                setLive(e.target.checked);
                setCode(null);
              }}
              className="mt-0.5 accent-info"
            />
            <span>
              Reach this computer from it: terminals, chats, changes and files
              {live && (
                <span className="mt-1 block text-warning">
                  Whoever has the phone or the link can run commands on this computer while Director is open.
                </span>
              )}
            </span>
          </label>
        </>
      )}
      {code && (
        <>
          <textarea
            readOnly
            value={code}
            rows={4}
            aria-label={kind === "computer" ? "Join code" : "Pairing link"}
            onFocus={(e) => e.target.select()}
            className="w-full break-all rounded-[8px] border border-line bg-surface-1 p-2 font-mono text-[11px] text-text-1 outline-none"
          />
          <div className="flex items-center gap-3 text-[12px] text-text-3">
            <Button
              type="button"
              size="sm"
              onClick={() => void navigator.clipboard.writeText(code).then(() => setCopied(true))}
            >
              {copied ? "Copied" : "Copy"}
            </Button>
            {kind === "computer" ? (
              <span>
                There: <span className="font-mono">director cloud join - --repo &lt;empty folder&gt;</span>, then paste it.
              </span>
            ) : (
              "Open it in the phone's browser."
            )}
          </div>
        </>
      )}
    </Shell>
  );
}

export function CatalogDialog({ client, onClose }: { client: Client; onClose: () => void }) {
  const [list, setList] = useState<CatalogEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    client
      .catalog()
      .then(setList)
      .catch((e: Error) => setError(e.message));
  }, [client]);
  const how: Record<CatalogEntry["support"], string> = {
    provisioned: "Director can create machines here",
    over_ssh: "Create the machine there, then connect it with SSH",
    s3: "Connect it as S3-compatible storage",
  };
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent>
        <DialogTitle>Providers</DialogTitle>
        <DialogDescription>
          Offers change and depend on you and your country. The provider&apos;s own page is what counts; below is what it
          said on the day it was read. A free machine is enough to start, not a promise that it stays free.
        </DialogDescription>
        {error && <div className="text-danger">{error}</div>}
        <div className="-mx-2 min-h-0 overflow-y-auto">
          {list?.map((e) => (
            <div key={e.id} className="rounded-[12px] px-3 py-2.5 hover:bg-surface-3">
              <div className="flex items-center gap-2">
                <span className="flex-1 text-text-1">{e.name}</span>
                <span className="text-[11px] text-text-3">{e.uses.join(" and ")}</span>
                <Button size="sm" variant="ghost" onClick={() => void client.openCatalogPage(e.id).catch((x: Error) => setError(x.message))}>
                  <ExternalLink /> Official page
                </Button>
              </div>
              {e.page_said && (
                <div className="text-[12px] text-text-2">
                  {e.page_said} <span className="text-text-3">Read on {e.read_on}.</span>
                </div>
              )}
              <div className="mt-0.5 text-[12px] text-text-3">Check: {e.check}</div>
              <div className="mt-0.5 text-[11px] text-text-3">{how[e.support]}.</div>
            </div>
          ))}
        </div>
      </DialogContent>
    </Dialog>
  );
}

export function ConfirmDialog({
  title,
  text,
  typed,
  secret,
  action,
  onClose,
  onConfirm,
}: {
  title: string;
  text: string;
  /** Must be typed before the action is possible. */
  typed?: string;
  /** Asks for an optional secret with this label. */
  secret?: string;
  action: string;
  onClose: () => void;
  onConfirm: (secret: string) => void;
}) {
  const [word, setWord] = useState("");
  const [value, setValue] = useState("");
  return (
    <Shell
      title={title}
      text={text}
      action={action}
      danger
      disabled={typed !== undefined && word !== typed}
      onAction={() => onConfirm(value.trim())}
      onClose={onClose}
    >
      {typed !== undefined && (
        <Field label={`Type ${typed} to confirm`} value={word} onChange={(e) => setWord(e.target.value)} autoFocus />
      )}
      {secret && <Field label={secret} type="password" value={value} onChange={(e) => setValue(e.target.value)} />}
    </Shell>
  );
}
