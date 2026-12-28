import { ArrowDownToLine } from "lucide-react";
import { useEffect, useState } from "react";
import { useChosenElsewhere } from "@/lib/hooks";
import { Segments } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import type { Client } from "@/lib/api";
import { inApp, openPage } from "@/lib/app";
import {
  type Choice,
  CHOICE,
  choiceNow,
  choose,
  installUpdate,
  keepLooking,
  lookForUpdate,
  showUpdate,
  useUpdate,
  waitForAgents,
} from "@/lib/update";
import { askLeave } from "@/views/leave";

/** Above the menu of this computer, only when there is something new. */
export function UpdateRow() {
  const { look, waits } = useUpdate();
  useEffect(keepLooking, []);
  if (!look?.newer) return null;
  return (
    <button
      type="button"
      onClick={() => showUpdate(true)}
      className="mb-1 flex h-8 w-full items-center gap-2.5 rounded-[8px] px-2 text-text-1 outline-none hover:bg-surface-3 focus-visible:ring-2 focus-visible:ring-info/60"
    >
      <ArrowDownToLine className="size-4 text-info" />
      <span className="flex-1 truncate text-left">
        {waits ? "Updates when agents are done" : `Update to ${look.newer.version}`}
      </span>
    </button>
  );
}

export function UpdateDialog({ client }: { client: Client }) {
  const { look, busy, percent, error, open, waits } = useUpdate();
  const newer = look?.newer;
  if (!open || !look || !newer) return null;
  const working = busy === "installing";
  return (
    <Dialog open onOpenChange={(o) => !o && !working && showUpdate(false)}>
      <DialogContent>
        <DialogTitle>Octopus {newer.version}</DialogTitle>
        <DialogDescription>
          You have {look.current}.{" "}
          {newer.installs
            ? "Octopus fetches the new version, checks who signed it and starts again with it."
            : "This one is not installed by itself: get it from its page."}
        </DialogDescription>
        {newer.notes.trim() && (
          <div className="max-h-72 overflow-y-auto whitespace-pre-wrap break-words rounded-[8px] border border-line bg-surface-1 p-3 text-[12px] text-text-2">
            {newer.notes.trim()}
          </div>
        )}
        {error && (
          <div role="alert" className="whitespace-pre-wrap break-words text-[12px] text-danger">
            {error}
          </div>
        )}
        {waits && (
          <div role="status" className="flex items-center gap-3 text-[12px] text-text-1">
            <span className="min-w-0 flex-1">It begins by itself once the agents on this computer are done.</span>
            <Button size="sm" onClick={() => waitForAgents(false)}>
              Do not wait
            </Button>
          </div>
        )}
        <div className="flex items-center justify-end gap-2">
          {working && (
            <span className="mr-auto flex items-center gap-2 text-[12px] text-text-1" role="status">
              <PixelGlyph tone="shipping" size={12} /> {percent < 100 ? `Fetching it, ${percent}%` : "Installing it"}
            </span>
          )}
          <Button variant="ghost" onClick={() => showUpdate(false)} disabled={working}>
            Later
          </Button>
          {newer.installs ? (
            <Button variant="default" 
              onClick={() => {
                // One question at a time; it comes back with how far it is.
                showUpdate(false);
                askLeave(() => void installUpdate());
              }}
              disabled={working}
            >
              Update and start again
            </Button>
          ) : (
            newer.page && (
              <Button variant="default" onClick={() => void openPage(client, newer.page!)}>
                Open its page
              </Button>
            )
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}

export function UpdatesSetting() {
  const { look, busy, error } = useUpdate();
  const [choice, setChoice] = useState<Choice>(choiceNow);
  useChosenElsewhere(CHOICE, () => setChoice(choiceNow()));
  if (!inApp)
    return (
      <p className="text-[12px] text-text-3">
        This page comes from a computer that runs Octopus. There, <code className="font-mono">octopus update</code> gets
        the new version.
      </p>
    );
  const says = error
    ? null
    : busy === "looking"
      ? "Looking for a new version"
      : !look
        ? null
        : !look.looks
          ? `This is ${look.current}, a build that does not know where new versions are.`
          : look.newer
            ? `This is ${look.current}. Octopus ${look.newer.version} is out.`
            : `This is ${look.current}, and there is nothing newer.`;
  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-3">
        <Segments
          label="Which new versions"
          value={choice}
          onChange={(c) => {
            setChoice(c);
            choose(c);
          }}
          options={[
            ["releases", "Releases"],
            ["candidates", "Candidates too"],
            ["off", "Do not look"],
          ]}
        />
        {look?.newer ? (
          <Button size="sm" onClick={() => showUpdate(true)}>
            See what is new
          </Button>
        ) : (
          <Button size="sm" onClick={() => void lookForUpdate()} disabled={busy !== null}>
            Look now
          </Button>
        )}
      </div>
      {says && (
        <p className="text-[12px] text-text-3" role="status">
          {says}
        </p>
      )}
      {error && (
        <p role="alert" className="whitespace-pre-wrap break-words text-[12px] text-danger">
          {error}
        </p>
      )}
    </div>
  );
}
