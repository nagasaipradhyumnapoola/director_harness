import { ShieldAlert, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { useRequest } from "@/components/form";
import { ManagedNote } from "@/components/managed";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/tip";
import type { Client, Project } from "@/lib/api";
import { type Answer, type ComputerState, type Grant, askRisk, askTitle, grantText, onComputer } from "@/lib/computer";
import { useSteady } from "@/lib/steady";
import { cn } from "@/lib/utils";

function useComputer(client: Client): ComputerState | null {
  const [now, setNow] = useState<ComputerState | null>(null);
  useEffect(() => {
    let gone = false;
    const look = () =>
      void client.computer().then(
        (v) => !gone && setNow(v),
        () => {},
      );
    look();
    const stop = onComputer(look);
    return () => {
      gone = true;
      stop();
    };
  }, [client]);
  return now;
}

/** Asks whether an agent may use an app (ADR-082). It lies beside the work
 *  and takes no keys, so nobody allows something while typing. */
export function PermissionCard({
  client,
  projects,
  again,
}: {
  client: Client;
  projects: Project[];
  /** Rises when the user wants to see it once more. */
  again: number;
}) {
  const state = useComputer(client);
  const [later, setLater] = useState<string[]>([]);
  const [tried, setTried] = useState<string | null>(null);
  const card = useRef<HTMLElement>(null);
  const { busy, error, run } = useRequest();
  useEffect(() => setLater([]), [again]);
  const asks = (state?.asks ?? []).filter((a) => !later.includes(a.id));
  const a = asks[0];
  const id = a?.id;
  const steady = useSteady(id);
  // Over everything there is, a view of an MCP server too, and there again
  // for each question.
  useEffect(() => {
    const el = card.current;
    if (!id || !el?.showPopover) return;
    el.showPopover();
    return () => {
      if (el.matches(":popover-open")) el.hidePopover();
    };
  }, [id]);
  if (!a) return null;
  const risk = askRisk(a);
  const project = projects.find((p) => p.id === a.project)?.name;
  const off = busy || !steady;
  const say = (answer: Answer) => {
    setTried(a.id);
    void run(async () => void (await client.answerComputer(a.id, answer)));
  };
  return (
    <section
      ref={card}
      popover="manual"
      role="alertdialog"
      aria-live="polite"
      aria-label={askTitle(a)}
      // A dialog below takes a press beside it as the end of it, and the
      // cursor stays where it was.
      onPointerDown={(e) => e.stopPropagation()}
      onMouseDown={(e) => e.preventDefault()}
      className="pointer-events-auto fixed bottom-4 left-auto right-4 top-auto z-[55] m-0 max-h-[92vh] w-[min(380px,92vw)] overflow-y-auto rounded-[18px] border border-warning/40 bg-surface-2 p-4 text-text-1 shadow-[var(--shadow-float)]"
    >
      <div className="flex items-start gap-3">
        <ShieldAlert className="mt-0.5 size-4 shrink-0 text-warning" />
        <div className="min-w-0 flex-1">
          <h2 className="break-words text-[13px] font-medium text-text-1">{askTitle(a)}</h2>
          <p className="mt-1 break-words text-[12px] text-text-2">
            {a.place ? `It works in ${a.place} of ${project ?? "a project"}.` : `It works in the folder of ${project ?? "a project"}.`}{" "}
            {a.what === "phone"
              ? "It could see the screen, tap and type."
              : a.what === "launch"
                ? "It asks once more before it uses the app."
                : a.front
                  ? "The app comes to the front and gets clicks and keys as if they were yours."
                  : "It could read its windows, press its buttons and take pictures of them."}
          </p>
          {risk && <p className="mt-1.5 text-[12px] text-warning">{risk}</p>}
          {a.what !== "phone" && (
            <p className="mt-1.5 truncate font-mono text-[11px] text-text-3" title={a.of}>
              {a.of}
            </p>
          )}
        </div>
        <IconButton label="Later" className="-mr-1 -mt-1" onClick={() => setLater([...later, a.id])}>
          <X />
        </IconButton>
      </div>
      {error && tried === a.id && (
        <p role="alert" className="mt-2 text-[12px] text-danger">
          {error}
        </p>
      )}
      <div className={cn("mt-3 flex flex-wrap items-center justify-end gap-1.5", off && "opacity-60")}>
        {asks.length > 1 && <span className="mr-auto text-[11px] text-text-3">{`${asks.length - 1} more`}</span>}
        <Button size="sm" variant="ghost" disabled={off} onClick={() => say("no")}>
          Do not allow
        </Button>
        <Button size="sm" variant="ghost" disabled={off} onClick={() => say("always")}>
          Always allow
        </Button>
        <Button size="sm" disabled={off} onClick={() => say("once")}>
          Allow until Octopus closes
        </Button>
      </div>
    </section>
  );
}

/** What was said about apps, by project, and whether it works here. */
export function AppsSetting({ client }: { client: Client }) {
  const state = useComputer(client);
  const [projects, setProjects] = useState<Project[]>([]);
  const [works, setWorks] = useState<{ ok: boolean; text: string } | null>(null);
  const { busy, error, run } = useRequest();
  useEffect(() => void client.projects().then(setProjects, () => {}), [client]);
  const check = useCallback(
    () =>
      client.checkComputer().then(
        () => setWorks({ ok: true, text: "It works on this computer." }),
        (e: Error) => setWorks({ ok: false, text: e.message }),
      ),
    [client],
  );
  if (!state) return null;
  if (state.why) return <ManagedNote client={client} part="computer" />;
  const by = new Map<string, Grant[]>();
  for (const g of state.grants) by.set(g.project, [...(by.get(g.project) ?? []), g]);
  return (
    <div className="flex flex-col gap-3">
      <div className="flex items-center gap-3">
        <p role="status" className={cn("min-w-0 flex-1 text-[12px]", works && !works.ok ? "text-warning" : "text-text-3")}>
          {works?.text ?? "An agent asks before it uses an app. macOS and Linux may want a permission of their own first."}
        </p>
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => void run(check)}>
          Try it
        </Button>
      </div>
      {error && (
        <p role="alert" className="text-[12px] text-danger">
          {error}
        </p>
      )}
      {state.grants.length === 0 && <p className="text-[12px] text-text-3">No agent has asked for an app yet.</p>}
      {[...by].map(([project, all]) => (
        <section key={project} aria-label={projects.find((p) => p.id === project)?.name}>
          <h3 className="mb-1 text-[11px] text-text-3">{projects.find((p) => p.id === project)?.name ?? "A project that is gone"}</h3>
          <ul className="flex flex-col gap-1">
            {all.map((g) => (
              <li
                key={`${g.what}:${g.id}:${g.front}`}
                className="flex items-center gap-2 rounded-[10px] bg-surface-3/50 py-1.5 pl-3 pr-1.5"
              >
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-[13px] text-text-1" title={g.id}>
                    {g.name}
                  </span>
                  <span className={cn("block text-[12px]", g.may ? "text-text-3" : "text-warning")}>{grantText(g)}</span>
                </span>
                <IconButton
                  label={`Forget it, so that agents ask for ${g.name} again`}
                  disabled={busy}
                  onClick={() => void run(async () => void (await client.forgetComputer(g)))}
                >
                  <Trash2 />
                </IconButton>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}
