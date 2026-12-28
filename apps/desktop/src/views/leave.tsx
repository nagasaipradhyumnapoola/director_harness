import { useEffect, useRef, useState } from "react";
import { LiveDot, PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { Client, CloudView, Project, TerminalInfo } from "@/lib/api";
import { inApp, tell } from "@/lib/app";
import { relationLook, unsynced } from "@/lib/cloud";
import { unsaved } from "@/lib/doc";
import { afterWork, installUpdate, useUpdate, waitForAgents } from "@/lib/update";
import { closeHere, unsavedElsewhere } from "@/lib/windows";

type Row = { project: Project; view: Extract<CloudView, { connected: true }> };

const pathOf = (key: string) => key.split("\n")[2] ?? key;

/** Asked when a window beside the main one is closed with files that are not
 *  saved. What works in it goes on in the main window. */
export function CloseReminder() {
  const [files, setFiles] = useState<string[]>([]);
  useEffect(() => {
    if (!inApp) return;
    let off: (() => void) | undefined;
    let gone = false;
    const ask = () => {
      const open = unsaved().map(pathOf);
      if (open.length) setFiles(open);
      else closeHere();
    };
    void import("@tauri-apps/api/webviewWindow")
      .then((w) => w.getCurrentWebviewWindow().listen("closing", ask))
      .then((f) => (gone ? f() : (off = f)));
    return () => {
      gone = true;
      off?.();
    };
  }, []);
  const stay = () => {
    setFiles([]);
    void tell("stay");
  };
  if (!files.length) return null;
  return (
    <Dialog open onOpenChange={(o) => !o && stay()}>
      <DialogContent>
        <DialogTitle>Some files are not saved</DialogTitle>
        <DialogDescription>Closing this window loses what you changed in {files.join(", ")}.</DialogDescription>
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={stay}>
            Cancel
          </Button>
          <Button onClick={closeHere}>Close it</Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

/** Whether an agent is there again with its conversation after a restart. */
const goesOn = (a: TerminalInfo) => a.here && !!a.session && !a.lead;
/** How often an update that waits looks whether the agents are done. */
const LOOK_MS = 10_000;

/** How long closing may wait for storage that does not answer. */
const PATIENCE = 4000;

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

const quit = (): void => void tell("quit");
let asks: ((then: () => void) => void) | null = null;
/** Asks the same before something else that ends the app, such as an update,
 *  and then does that. */
export const askLeave = (then: () => void) => (asks ? asks(then) : then());

/** Asked when the window is closed (spec §73): work the cloud does not have
 *  can be pushed first. It is never pushed without this click, and closing
 *  the window again quits whatever this shows. */
export function LeaveReminder({ client }: { client: Client }) {
  const [rows, setRows] = useState<Row[] | null>(null);
  const [agents, setAgents] = useState<TerminalInfo[]>([]);
  const [chats, setChats] = useState<string[]>([]);
  const [files, setFiles] = useState<string[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [updating, setUpdating] = useState(false);
  const then = useRef(quit);
  const { waits } = useUpdate();
  /** The agents the user knows an update ends. */
  const told = useRef<string[]>([]);

  useEffect(() => {
    const go = () => {
      setRows(null);
      then.current();
    };
    const ask = () => {
      setError(null);
      const open = [...unsaved().map(pathOf), ...unsavedElsewhere()];
      setFiles(open);
      Promise.all([waiting(client), client.allTerminals(), client.agentsNow()])
        .then(([r, all, now]) => {
          // Those at rest are there again as they are.
          const talks = now.filter((a) => a.kind === "chat" && a.state === "working").map((a) => a.name);
          setChats(talks);
          const busy = all.filter((t) => t.running && t.kind === "agent");
          setAgents(busy);
          return r.length || busy.length || talks.length || open.length ? setRows(r) : go();
        })
        .catch(() => (open.length ? setRows([]) : go()));
    };
    const closing = () => {
      then.current = quit;
      setUpdating(false);
      ask();
    };
    asks = (f) => {
      then.current = f;
      setUpdating(true);
      ask();
    };
    if (!inApp) {
      // For looking at it during development; nothing else sends this.
      window.addEventListener("octopus:closing", closing);
      return () => window.removeEventListener("octopus:closing", closing);
    }
    let off: (() => void) | undefined;
    let gone = false;
    // Only its own: the other windows are asked by the same name.
    void import("@tauri-apps/api/webviewWindow")
      .then((w) => w.getCurrentWebviewWindow().listen("closing", closing))
      .then((f) => (gone ? f() : (off = f)));
    return () => {
      gone = true;
      off?.();
    };
  }, [client]);

  useEffect(() => {
    if (!waits) return;
    let quiet = 0;
    let gone = false;
    const look = async () => {
      const [all, now] = await Promise.all([client.allTerminals(), client.agentsNow()]);
      if (gone) return;
      const ends = all.filter((t) => t.running && t.kind === "agent" && !goesOn(t)).map((t) => t.id);
      const next = afterWork(now, ends, told.current, unsaved().length + unsavedElsewhere().length);
      // Between two turns an agent is at rest for a moment.
      quiet = next === "wait" ? 0 : quiet + 1;
      if (quiet < 2) return;
      waitForAgents(false);
      if (next === "ask") askLeave(() => void installUpdate());
      else void installUpdate();
    };
    // One that got no answer is made up for by the next.
    const timer = setInterval(() => void look().catch(() => (quiet = 0)), LOOK_MS);
    return () => {
      gone = true;
      clearInterval(timer);
    };
  }, [client, waits]);

  if (!rows) return null;
  const ends = agents.filter((a) => !goesOn(a)).map((a) => a.title);
  const sleeps = [...agents.filter(goesOn).map((a) => a.title), ...chats];
  const stay = () => {
    setRows(null);
    if (!updating) void tell("stay");
  };
  const leave = () => {
    setRows(null);
    then.current();
  };
  const wait = () => {
    told.current = agents.filter((a) => !goesOn(a)).map((a) => a.id);
    setRows(null);
    waitForAgents(true);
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
    leave();
  };
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && stay()}>
      <DialogContent>
        <DialogTitle>{files.length ? "Some files are not saved" : rows.length ? "Some work is only on this computer" : "Agents are still open"}</DialogTitle>
        <DialogDescription>
          {files.length > 0 && (updating ? `Updating loses what you changed in ${files.join(", ")}. ` : `Quitting loses what you changed in ${files.join(", ")}. `)}
          {rows.length > 0 &&
            "Your other machines and your phone cannot continue it until it is pushed. It stays on this computer either way. "}
          {ends.length > 0 && (updating ? `Updating ends ${ends.join(", ")}. ` : `Quitting ends ${ends.join(", ")}. `)}
          {sleeps.length > 0 && `${sleeps.join(", ")} can go on with the same conversation when Octopus is back.`}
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
          {updating && agents.length + chats.length > 0 && (
            <Button onClick={wait} disabled={!!busy}>
              Update when they are done
            </Button>
          )}
          <Button onClick={leave}>{updating ? (rows.length ? "Update, keep it here" : "Update") : rows.length ? "Quit, keep it here" : "Quit"}</Button>
          {rows.length > 0 && (
            <Button variant="default" onClick={() => void push()} disabled={!!busy}>
              {updating ? "Push and update" : "Push and quit"}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
