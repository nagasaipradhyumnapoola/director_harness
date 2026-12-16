import { useEffect, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { Client, CloudView, Project, TerminalInfo } from "@/lib/api";
import { relationLook, unsynced } from "@/lib/cloud";

type Row = { project: Project; view: Extract<CloudView, { connected: true }> };

/** How long closing may wait for storage that does not answer. */
const PATIENCE = 4000;

const inApp = "__TAURI_INTERNALS__" in window;

async function tell(command: "quit" | "stay") {
  if (!inApp) return console.info(`desktop app: ${command}`);
  const { invoke } = await import("@tauri-apps/api/core");
  await invoke(command);
}

/** Connected projects with work only this computer has. One whose storage
 *  does not answer in time is left out: closing is not held up for it. */
async function waiting(client: Client): Promise<Row[]> {
  const late = new Promise<null>((r) => setTimeout(() => r(null), PATIENCE));
  const rows = await Promise.all(
    (await client.projects()).map(async (project): Promise<Row | null> => {
      const view = await Promise.race([client.cloud(project.id).catch(() => null), late]);
      return view?.connected && unsynced(view) ? { project, view } : null;
    }),
  );
  return rows.filter((r) => r !== null);
}

/** Asked when the window is closed (spec §73): work the cloud does not have
 *  can be pushed first. It is never pushed without this click, and closing
 *  the window again quits whatever this shows. */
export function LeaveReminder({ client }: { client: Client }) {
  const [rows, setRows] = useState<Row[] | null>(null);
  const [agents, setAgents] = useState<TerminalInfo[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const ask = () => {
      setError(null);
      Promise.all([waiting(client), client.allTerminals()])
        .then(([r, all]) => {
          const busy = all.filter((t) => t.running && t.kind === "agent");
          setAgents(busy);
          return r.length || busy.length ? setRows(r) : tell("quit");
        })
        .catch(() => tell("quit"));
    };
    if (!inApp) {
      // For looking at it during development; nothing else sends this.
      window.addEventListener("director:closing", ask);
      return () => window.removeEventListener("director:closing", ask);
    }
    let off: (() => void) | undefined;
    let gone = false;
    void import("@tauri-apps/api/event")
      .then((e) => e.listen("closing", ask))
      .then((f) => (gone ? f() : (off = f)));
    return () => {
      gone = true;
      off?.();
    };
  }, [client]);

  if (!rows) return null;
  const stay = () => {
    setRows(null);
    void tell("stay");
  };
  const push = async () => {
    for (const { project } of rows) {
      setBusy(project.name);
      try {
        await client.cloudPush(project.id);
      } catch (e) {
        setBusy(null);
        setError(`${project.name}: ${(e as Error).message}`);
        return;
      }
    }
    setBusy(null);
    void tell("quit");
  };
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && stay()}>
      <DialogContent>
        <DialogTitle>{rows.length ? "Some work is only on this computer" : "Agents are still open"}</DialogTitle>
        <DialogDescription>
          {rows.length > 0 &&
            "Your other machines and your phone cannot continue it until it is pushed. It stays on this computer either way. "}
          {agents.length > 0 && `Quitting ends ${agents.map((a) => a.title).join(", ")} in the Terminal view.`}
        </DialogDescription>
        <div className="flex max-h-60 flex-col gap-2 overflow-y-auto">
          {rows.map(({ project, view }) => {
            const l = relationLook(view);
            return (
              <div key={project.id} className="flex items-start gap-3">
                <LiveDot tone={l.tone} className="mt-1.5" />
                <div className="min-w-0">
                  <div className="text-text-1">{project.name}</div>
                  <div className="text-[12px] text-text-3">
                    {l.label}. {l.hint}
                    {view.status?.runtimes.some((r) => r.state === "working") && " A machine is working on it now."}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
        {error && (
          <div role="alert" className="max-h-32 overflow-y-auto whitespace-pre-wrap text-[12px] text-danger">
            {error}
          </div>
        )}
        <div className="flex items-center justify-end gap-2">
          {busy && (
            <span className="mr-auto flex items-center gap-2 text-[12px] text-text-1" role="status">
              <PixelGlyph tone="shipping" size={12} /> Pushing {busy}
            </span>
          )}
          <Button variant="ghost" onClick={stay} disabled={!!busy}>
            Cancel
          </Button>
          <Button onClick={() => void tell("quit")}>{rows.length ? "Quit, keep it here" : "Quit"}</Button>
          {rows.length > 0 && (
            <Button variant="default" onClick={() => void push()} disabled={!!busy}>
              Push and quit
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
