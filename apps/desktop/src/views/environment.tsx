import { Check, FileCode, Play, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { Segments, Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import type { Client, HostRow, Lack, Project, Recipe, RecipeExport, RecipeFile, Secret } from "@/lib/api";
import { canSetUp, machineNeeds, secretChoices, toolVersion } from "@/lib/environment";
import { cn } from "@/lib/utils";

/** One place work can go: this computer, or one of the user's machines. */
type Place = { host: string | null; label: string };
type Fit = { busy: boolean; lacks?: Lack[]; error?: string };

/** The project's environment recipe: what it needs from a machine, how each
 *  machine compares, its setup and its exports. The file comes with the
 *  repository: nothing it names runs before the user has seen it. */
export function EnvironmentView({
  client,
  project,
  onTerminal,
}: {
  client: Client;
  project: Project;
  /** Setup started in a terminal; show it. */
  onTerminal: () => void;
}) {
  const [file, setFile] = useState<RecipeFile | null>(null);
  const [hosts, setHosts] = useState<HostRow[]>([]);
  const [deployed, setDeployed] = useState<string[]>([]);
  const [fits, setFits] = useState<Record<string, Fit>>({});
  const [setupOn, setSetupOn] = useState<Place | null>(null);
  const [exporting, setExporting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [writing, setWriting] = useState(false);

  const load = useCallback(() => {
    setError(null);
    return client
      .environment(project.id)
      .then((f) => {
        setFile(f);
        // A changed recipe makes earlier comparisons stale.
        setFits({});
      })
      .catch((e: Error) => setError(e.message));
  }, [client, project.id]);
  useEffect(() => {
    void load();
    client
      .hosts()
      .then((h) => setHosts(h.hosts))
      .catch(() => setHosts([]));
    client
      .deployments(project.id)
      .then((d) => setDeployed(d.map((x) => x.host)))
      .catch(() => setDeployed([]));
  }, [client, load, project.id]);

  const places: Place[] = [{ host: null, label: "This computer" }, ...hosts.map((h) => ({ host: h.name, label: h.name }))];
  const key = (p: Place) => p.host ?? "";
  const check = (p: Place) => {
    setFits((f) => ({ ...f, [key(p)]: { busy: true } }));
    client
      .checkEnvironment(project.id, p.host)
      .then((r) => setFits((f) => ({ ...f, [key(p)]: { busy: false, lacks: r.lacks } })))
      .catch((e: Error) => setFits((f) => ({ ...f, [key(p)]: { busy: false, error: e.message } })));
  };
  const init = () => {
    setWriting(true);
    client
      .initEnvironment(project.id)
      .then(load)
      .catch((e: Error) => setError(e.message))
      .finally(() => setWriting(false));
  };

  const recipe = file?.exists ? file.recipe : null;
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex h-12 shrink-0 items-center gap-2 border-b border-line px-5">
        <span className="text-[14px] font-semibold text-text-1">Environment</span>
        {file && <span className="font-mono text-[12px] text-text-3">{file.file}</span>}
        <div className="ml-auto flex items-center gap-1">
          {recipe && (
            <Button variant="ghost" className="h-8" onClick={() => setExporting(true)}>
              <FileCode /> Export
            </Button>
          )}
          <Button variant="ghost" size="icon" aria-label="Read again" title="Read the file again" onClick={() => void load()}>
            <RefreshCw />
          </Button>
        </div>
      </div>
      {error && (
        <div role="alert" className="border-b border-line px-5 py-2 text-danger">
          {error}
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto">
        {file && !file.exists ? (
          <div className="grid h-full place-items-center">
            <div className="max-w-96 text-center">
              <div className="text-[15px] font-semibold text-text-1">No recipe yet</div>
              <p className="mt-1 text-text-2">
                A recipe says what the project needs from a machine. Director compares it with a machine before work goes
                there. A first one is made from the project's files and the tools on this computer.
              </p>
              <Button variant="default" className="mt-4" disabled={writing} onClick={init}>
                {writing && <PixelGlyph tone="thinking" size={12} />} Write a first recipe
              </Button>
            </div>
          </div>
        ) : file?.exists && !recipe ? (
          <div className="p-5">
            <div role="alert" className="text-danger">
              {file.error}
            </div>
            <p className="mt-1 text-text-2">Change the file and read it again.</p>
            <pre className="mt-4 overflow-x-auto rounded-[12px] bg-surface-1 p-4 font-mono text-[12px] text-text-2">
              {file.text}
            </pre>
          </div>
        ) : (
          recipe && (
            <div className="mx-auto flex max-w-3xl flex-col gap-4 p-5">
              <Needs recipe={recipe} />
              <section className="rounded-[18px] border border-line bg-surface-2">
                <div className="px-4 pt-3 text-[12px] font-medium text-text-2">Machines</div>
                <div className="divide-y divide-line">
                  {places.map((p) => (
                    <PlaceRow
                      key={key(p)}
                      place={p}
                      fit={fits[key(p)]}
                      hasSetup={recipe.setup.length > 0}
                      deployed={canSetUp(p.host, deployed)}
                      onCheck={() => check(p)}
                      onSetup={() => setSetupOn(p)}
                    />
                  ))}
                </div>
              </section>
              <p className="text-[12px] text-text-3">
                To change the recipe, edit {file?.file} in the project and read it again.
              </p>
            </div>
          )
        )}
      </div>
      {setupOn && recipe && file?.exists && (
        <SetupDialog
          client={client}
          project={project}
          recipe={recipe}
          digest={file.digest}
          place={setupOn}
          onClose={() => setSetupOn(null)}
          onStarted={() => {
            setSetupOn(null);
            onTerminal();
          }}
        />
      )}
      {exporting && <ExportDialog client={client} project={project} onClose={() => setExporting(false)} />}
    </div>
  );
}

function Needs({ recipe: r }: { recipe: Recipe }) {
  const machine = machineNeeds(r);
  const tools = Object.entries(r.tools);
  const env = Object.entries(r.env);
  return (
    <section className="grid grid-cols-[9rem_1fr] gap-x-4 gap-y-2.5 rounded-[18px] border border-line bg-surface-2 p-4">
      <Row label="Machine">{machine.length ? machine.join(", ") : <span className="text-text-3">any</span>}</Row>
      <Row label="Tools">
        {tools.length ? (
          <div className="flex flex-wrap gap-1.5">
            {tools.map(([t, v]) => (
              <span key={t} className="rounded-full bg-surface-3 px-2 py-0.5 font-mono text-[12px]">
                {t} <span className="text-text-3">{toolVersion(v)}</span>
              </span>
            ))}
          </div>
        ) : (
          <span className="text-text-3">none named</span>
        )}
      </Row>
      {r.ports.length > 0 && <Row label="Ports">{r.ports.join(", ")}</Row>}
      {r.secrets.length > 0 && (
        <Row label="Secrets it asks for">
          <span className="font-mono text-[12px]">{r.secrets.join(", ")}</span>
          <div className="text-[11px] text-text-3">Only those you hand over at setup.</div>
        </Row>
      )}
      {env.length > 0 && (
        <Row label="Variables">
          <Lines lines={env.map(([k, v]) => `${k}=${v}`)} />
        </Row>
      )}
      <Row label="Setup">{r.setup.length ? <Lines lines={r.setup} /> : <span className="text-text-3">none</span>}</Row>
      {r.start && (
        <Row label="Start">
          <Lines lines={[r.start]} />
        </Row>
      )}
      {r.image && (
        <Row label="Image">
          <span className="font-mono text-[12px]">{r.image}</span>
        </Row>
      )}
    </section>
  );
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <>
      <div className="text-[12px] text-text-2">{label}</div>
      <div className="min-w-0 text-text-1">{children}</div>
    </>
  );
}

function Lines({ lines }: { lines: string[] }) {
  return (
    <div className="flex flex-col gap-1">
      {lines.map((l, i) => (
        <code key={i} className="block overflow-x-auto whitespace-pre rounded-[8px] bg-surface-1 px-2 py-1 font-mono text-[12px]">
          {l}
        </code>
      ))}
    </div>
  );
}

function PlaceRow({
  place,
  fit,
  hasSetup,
  deployed,
  onCheck,
  onSetup,
}: {
  place: Place;
  fit: Fit | undefined;
  hasSetup: boolean;
  /** The project is there, so setup has a folder to run in. */
  deployed: boolean;
  onCheck: () => void;
  onSetup: () => void;
}) {
  return (
    <div className="px-4 py-3">
      <div className="flex items-center gap-2">
        <span className="text-text-1">{place.label}</span>
        {fit?.busy && <PixelGlyph tone="thinking" size={12} />}
        {fit?.lacks?.length === 0 && (
          <span className="flex items-center gap-1 text-[12px] text-success">
            <Check className="size-3.5" /> has what the project needs
          </span>
        )}
        <div className="ml-auto flex gap-1">
          <Button variant="ghost" className="h-8" disabled={fit?.busy} onClick={onCheck}>
            Check
          </Button>
          {hasSetup && (
            <Button
              variant="ghost"
              className="h-8"
              disabled={!deployed}
              title={deployed ? undefined : "Deploy the project there first, in the Cloud view"}
              onClick={onSetup}
            >
              <Play /> Set up
            </Button>
          )}
        </div>
      </div>
      {fit?.error && <div className="mt-1 text-[12px] text-danger">{fit.error}</div>}
      {fit?.lacks && fit.lacks.length > 0 && (
        <ul className="mt-2 flex flex-col gap-1">
          {fit.lacks.map((l) => (
            <li key={l.what} className="text-[12px] text-text-2">
              <span className={cn("font-medium", l.fixable ? "text-warning" : "text-danger")}>{l.what}</span>: needs{" "}
              {toolVersion(l.needs)}, has {l.has}
              {l.fixable && <span className="text-text-3"> (setup may install it)</span>}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** Shows everything setup would run, with what, before it runs. */
function SetupDialog({
  client,
  project,
  recipe: r,
  digest,
  place,
  onClose,
  onStarted,
}: {
  client: Client;
  project: Project;
  recipe: Recipe;
  digest: string;
  place: Place;
  onClose: () => void;
  onStarted: () => void;
}) {
  const [mine, setMine] = useState<Secret[]>([]);
  const [handed, setHanded] = useState<string[]>([]);
  const { busy, error, run } = useRequest();
  useEffect(() => {
    if (r.secrets.length)
      client
        .secrets(project.id)
        .then((s) => setMine(s.secrets))
        .catch(() => setMine([]));
  }, [client, project.id, r.secrets.length]);
  const choices = secretChoices(r.secrets, mine, place.host !== null);
  const env = Object.entries(r.env);
  return (
    <Shell
      title={`Set up on ${place.host ?? "this computer"}`}
      text="These commands come with the repository. Read them: they run with your permissions, in the project's folder, one after another until one fails."
      error={error}
      busy={busy}
      action="Run in a terminal"
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          await client.openTerminal(project.id, {
            setup: { ...(place.host ? { host: place.host } : {}), secrets: handed, digest },
            cols: 100,
            rows: 30,
          });
          onStarted();
        })
      }
    >
      {env.length > 0 && (
        <div>
          <div className="text-[12px] text-text-2">With these variables</div>
          <div className="mt-1">
            <Lines lines={env.map(([k, v]) => `${k}=${v}`)} />
          </div>
        </div>
      )}
      <div>
        <div className="text-[12px] text-text-2">Commands</div>
        <div className="mt-1">
          <Lines lines={r.setup} />
        </div>
      </div>
      {choices.length > 0 && (
        <fieldset className="flex flex-col gap-2">
          <legend className="mb-1.5 text-[12px] text-text-2">Secrets it asks for</legend>
          {choices.map((c) => (
            <label key={c.name} className="flex items-start gap-2 text-[12px] text-text-2">
              <input
                type="checkbox"
                className="mt-0.5 accent-info"
                disabled={!c.available || busy}
                checked={handed.includes(c.name)}
                onChange={(e) =>
                  setHanded((h) => (e.target.checked ? [...h, c.name] : h.filter((n) => n !== c.name)))
                }
              />
              <span>
                <span className="font-mono">{c.name}</span>
                {c.why && <span className="block text-[11px] text-text-3">Not given: {c.why}.</span>}
              </span>
            </label>
          ))}
        </fieldset>
      )}
    </Shell>
  );
}

const FORMATS: ["dockerfile" | "devcontainer" | "cloud-init", string][] = [
  ["dockerfile", "Dockerfile"],
  ["devcontainer", "Dev container"],
  ["cloud-init", "Cloud-init"],
];

function ExportDialog({ client, project, onClose }: { client: Client; project: Project; onClose: () => void }) {
  const [format, setFormat] = useState<(typeof FORMATS)[number][0]>("dockerfile");
  const [shown, setShown] = useState<RecipeExport | null>(null);
  const [copied, setCopied] = useState(false);
  const { busy, error, run } = useRequest();
  useEffect(() => {
    setShown(null);
    setCopied(false);
    void run(async () => setShown(await client.exportEnvironment(project.id, format)));
    // `run` is new on each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, project.id, format]);
  return (
    <Shell
      title="Export the recipe"
      text="For a container, a dev container or a new machine. Director does not build or start any of them."
      error={error}
      busy={busy}
      action={copied ? "Copied" : "Copy"}
      leave="Close"
      disabled={!shown}
      onClose={onClose}
      onAction={() => shown && void navigator.clipboard.writeText(shown.text).then(() => setCopied(true))}
    >
      <Segments label="Format" value={format} onChange={setFormat} options={FORMATS} />
      {shown && (
        <>
          <div className="flex items-center gap-1.5 text-[12px] text-text-2">
            <FileCode className="size-3.5" /> Save it as <span className="font-mono text-text-1">{shown.file}</span>
          </div>
          <pre className="max-h-80 overflow-auto rounded-[12px] bg-surface-1 p-3 font-mono text-[12px] text-text-2">
            {shown.text}
          </pre>
          {shown.note && <div className="text-[12px] text-warning">{shown.note}</div>}
        </>
      )}
    </Shell>
  );
}
