import { Bot, KeyRound, Plug, Server } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { LiveDot } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { ManagedNote } from "@/components/managed";
import { Input } from "@/components/ui/input";
import type { Account, Agent, Client, Preset } from "@/lib/api";

/** What Director can talk to: model presets and accounts (keys are never
 *  sent here, only where each comes from) and the agent CLIs installed. */
export function ProvidersView({ client }: { client: Client }) {
  const [p, setP] = useState<{ presets: Preset[]; accounts: Account[]; keychain: string } | null>(null);
  const [agents, setAgents] = useState<Agent[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(() => client.providers().then(setP).catch((e: Error) => setError(e.message)), [client]);
  useEffect(() => {
    void load();
    client.agents().then(setAgents).catch((e: Error) => setError(e.message));
  }, [client, load]);
  return (
    <div className="h-full overflow-y-auto">
      <ManagedNote client={client} part="providers" />
      <div className="px-6 py-5">
        <div className="text-[14px] font-semibold text-text-1">Providers and agents</div>
        <div className="text-[12px] text-text-3">
          Keys live in {p?.keychain ?? "the system keychain"} or the environment. Add them with{" "}
          <code className="font-mono">director providers</code>.
        </div>
        {error && <div className="mt-3 text-danger">{error}</div>}

        {p && <ConnectModel client={client} presets={p.presets} onDone={() => void load()} />}

        <Section icon={Bot} title="Agent CLIs">
          {!agents && <div className="px-3 py-2 text-text-3">Checking installed CLIs and logins…</div>}
          {agents?.length === 0 && <div className="px-3 py-2 text-text-3">No agent CLIs known.</div>}
          {agents?.map((a) => (
            <Row
              key={a.id}
              tone={a.installed ? (a.login === "SignedIn" ? "success" : a.login === "SignedOut" ? "warning" : "idle") : "idle"}
              title={a.name}
              meta={a.installed ? `${a.tier}${a.verified ? " · verified" : ""} · ${loginLabel(a.login)}` : "not installed"}
              right={a.id}
            />
          ))}
        </Section>

        <Section icon={KeyRound} title="Model presets">
          {p?.presets.map((x) => (
            <Row
              key={x.id}
              tone={x.local ? "idle" : x.key.startsWith("missing") ? "warning" : "success"}
              title={x.label}
              meta={`${x.protocol} · ${x.local ? "local, no key" : x.key}`}
              right={x.base_url}
            />
          ))}
        </Section>

        <Section icon={Server} title="Accounts">
          {p?.accounts.length === 0 && <div className="px-3 py-2 text-text-3">No named accounts.</div>}
          {p?.accounts.map((a) => (
            <Row
              key={a.name}
              tone={a.paused ? "idle" : "success"}
              title={`${a.name}@${a.preset}`}
              meta={[a.default_model, a.paused ? "paused" : null].filter(Boolean).join(" · ") || "no default model"}
              right={a.base_url ?? ""}
            />
          ))}
        </Section>
      </div>
    </div>
  );
}

function Section({ icon: Icon, title, children }: { icon: typeof Bot; title: string; children: React.ReactNode }) {
  return (
    <section className="mt-5 rounded-[18px] border border-line bg-surface-2 p-2">
      <div className="flex items-center gap-2 px-3 py-2 text-[12px] font-medium text-text-2">
        <Icon className="size-4 text-text-3" /> {title}
      </div>
      {children}
    </section>
  );
}

function Row(props: { tone: "success" | "warning" | "idle"; title: string; meta: string; right: string }) {
  return (
    <div className="flex items-center gap-3 rounded-[8px] px-3 py-2 hover:bg-surface-3">
      <LiveDot tone={props.tone} />
      <div className="min-w-0 flex-1">
        <div className="truncate text-text-1">{props.title}</div>
        <div className="truncate text-[11px] text-text-3">{props.meta}</div>
      </div>
      <div className="max-w-[40%] truncate font-mono text-[11px] text-text-3">{props.right}</div>
    </div>
  );
}

function loginLabel(l: string | null): string {
  switch (l) {
    case "SignedIn":
      return "signed in";
    case "SignedOut":
      return "signed out";
    default:
      return "login unknown";
  }
}

const MODEL_KEY = "director.advisor.model";

/** "Connect a model": pick a provider, paste a key (or a local server's
 *  address), name the model. The key goes to the keychain. */
function ConnectModel({ client, presets, onDone }: { client: Client; presets: Preset[]; onDone: () => void }) {
  const [preset, setPreset] = useState(presets[0]?.id ?? "anthropic");
  const [model, setModel] = useState("");
  const [key, setKey] = useState("");
  const [baseUrl, setBaseUrl] = useState("");
  const [note, setNote] = useState<{ ok: boolean; text: string } | null>(null);
  const chosen = presets.find((x) => x.id === preset);
  const save = async () => {
    try {
      const r = await client.connectProvider({
        preset,
        default_model: model.trim() || undefined,
        key: key.trim() || undefined,
        base_url: baseUrl.trim() || undefined,
      });
      setKey("");
      if (r.model_ref) localStorage.setItem(MODEL_KEY, r.model_ref);
      setNote({ ok: true, text: r.model_ref ? `Connected. Use ${r.model_ref}.` : `Saved. Key: ${r.key}.` });
      onDone();
    } catch (e) {
      setNote({ ok: false, text: (e as Error).message });
    }
  };
  return (
    <section className="mt-5 rounded-[18px] border border-line bg-surface-2 p-4">
      <div className="flex items-center gap-2 text-[12px] font-medium text-text-2">
        <Plug className="size-4 text-text-3" /> Connect a model
      </div>
      <div className="mt-3 grid grid-cols-2 gap-2">
        <select
          value={preset}
          onChange={(e) => setPreset(e.target.value)}
          className="h-8 rounded-[8px] border border-line bg-surface-3 px-2 text-[13px] text-text-1 outline-none"
          aria-label="Provider"
        >
          {presets.map((x) => (
            <option key={x.id} value={x.id}>
              {x.label}
            </option>
          ))}
        </select>
        <Input value={model} onChange={(e) => setModel(e.target.value)} placeholder="model, e.g. claude-opus-5-5" className="font-mono text-[12px]" />
        {chosen?.local ? (
          <Input
            value={baseUrl}
            onChange={(e) => setBaseUrl(e.target.value)}
            placeholder={chosen.base_url}
            className="col-span-2 font-mono text-[12px]"
            aria-label="Server address"
          />
        ) : (
          <Input
            type="password"
            value={key}
            onChange={(e) => setKey(e.target.value)}
            placeholder="API key (stored in the keychain)"
            className="col-span-2 font-mono text-[12px]"
            autoComplete="off"
          />
        )}
      </div>
      <div className="mt-3 flex items-center gap-3">
        <Button variant="default" onClick={() => void save()}>
          Connect
        </Button>
        {note && <span className={note.ok ? "text-[12px] text-text-3" : "text-[12px] text-danger"}>{note.text}</span>}
      </div>
    </section>
  );
}
