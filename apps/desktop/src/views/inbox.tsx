import { Bell, BellOff, CheckCheck, SlidersHorizontal } from "lucide-react";
import { useCallback, useState } from "react";
import { Segments, useRequest } from "@/components/form";
import { LiveDot } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuChoice,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import type { Client, Inbox, InboxEntry } from "@/lib/api";
import { type Tone, ago } from "@/lib/format";
import { same, usePoll } from "@/lib/hooks";
import { cn } from "@/lib/utils";

export const TONE: Record<InboxEntry["kind"], Tone> = { needs_you: "warning", problem: "danger", done: "success" };
const FROM: Record<InboxEntry["source"], string> = {
  task: "Agent",
  bot: "Bot",
  automation: "Schedule",
  chat: "A chat",
  terminal: "Agent",
  workspace: "Workspace",
  computer: "Agent",
  rsi: "RSI",
  said: "A script",
};

/** What needs the user, went wrong or is done, in every project. */
export function InboxView({ client, onOpen }: { client: Client; onOpen: (e: InboxEntry) => void }) {
  const [box, setBox] = useState<Inbox | null>(null);
  const [lost, setLost] = useState<string | null>(null);
  const [show, setShow] = useState<"all" | "needs_you" | "unread">("all");
  const act = useRequest();
  const load = useCallback(async () => {
    try {
      const v = await client.inbox();
      setBox((old) => same(old, v));
      setLost(null);
    } catch (e) {
      setLost((e as Error).message);
    }
  }, [client]);
  usePoll(load, 4000);

  const set = (b: Parameters<Client["inboxSettings"]>[0]) =>
    void act.run(async () => {
      await client.inboxSettings(b);
      await load();
    });
  const s = box?.settings;
  const entries = (box?.entries ?? []).filter(
    (e) => show === "all" || (show === "unread" ? !e.read : e.kind === "needs_you"),
  );
  return (
    <div className="flex h-full min-h-0 flex-col">
      <header className="flex h-12 shrink-0 items-center gap-3 border-b border-line px-4">
        <h1 className="text-[14px] font-semibold text-text-1">Inbox</h1>
        <Segments
          label="Show"
          value={show}
          onChange={setShow}
          options={[
            ["all", "All"],
            ["needs_you", box?.needs_you ? `Needs you ${box.needs_you}` : "Needs you"],
            ["unread", box?.unread ? `Unread ${box.unread}` : "Unread"],
          ]}
        />
        <span className="flex-1" />
        <Button
          variant="ghost"
          disabled={act.busy || !box?.unread}
          onClick={() => void act.run(async () => setBox(await client.inboxRead({ all: true })))}
        >
          <CheckCheck /> Mark all read
        </Button>
        {s && (
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost">
                <SlidersHorizontal /> Notify me
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuLabel>When an agent</DropdownMenuLabel>
              {(
                [
                  ["needs_you", "needs me"],
                  ["problems", "runs into a problem"],
                  ["done", "is done"],
                ] as const
              ).map(([k, label]) => (
                <DropdownMenuChoice key={k} chosen={s[k]} onSelect={() => set({ [k]: !s[k] })}>
                  {label}
                </DropdownMenuChoice>
              ))}
              <DropdownMenuLabel>With</DropdownMenuLabel>
              <DropdownMenuChoice chosen={s.sound} onSelect={() => set({ sound: !s.sound })}>
                a sound
              </DropdownMenuChoice>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
      </header>
      {(act.error ?? lost) && (
        <div role="alert" className="border-b border-line px-4 py-2 text-[12px] text-danger">
          {act.error ?? lost}
        </div>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto p-2">
        {box && entries.length === 0 && (
          <div className="grid h-full place-items-center text-text-3">
            {show === "all" ? "Nothing yet. What agents need or finish shows up here." : "Nothing here."}
          </div>
        )}
        {entries.map((e) => (
          <div key={e.id} className="group flex items-center gap-1 rounded-[12px] pr-2 hover:bg-surface-2">
            <button
              type="button"
              onClick={() => {
                if (!e.read) void client.inboxRead({ ids: [e.id] }).then(setBox, () => {});
                onOpen(e);
              }}
              className="flex min-w-0 flex-1 items-start gap-3 rounded-[12px] px-3 py-2.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-info/60"
            >
              <LiveDot tone={TONE[e.kind]} className={cn("mt-1.5", e.read && "opacity-40")} />
              <span className="min-w-0 flex-1">
                <span className={cn("block truncate", e.read ? "text-text-2" : "font-medium text-text-1")}>
                  {e.title}
                </span>
                {e.detail && <span className="line-clamp-2 text-[12px] text-text-3">{e.detail}</span>}
              </span>
              <span className="shrink-0 text-right text-[11px] text-text-3">
                <span className="block">{ago(e.at)}</span>
                <span className="block">
                  {e.project_name} · {e.bot ?? FROM[e.source]}
                </span>
              </span>
            </button>
            <IconButton
              label={e.muted ? `Let ${e.project_name} notify again` : `Mute ${e.project_name}`}
              className={cn(!e.muted && "opacity-0 focus-visible:opacity-100 group-hover:opacity-100")}
              onClick={() => set({ project: e.project, muted: !e.muted })}
            >
              {e.muted ? <BellOff /> : <Bell />}
            </IconButton>
          </div>
        ))}
      </div>
    </div>
  );
}

let audio: AudioContext | null = null;

/** Two short notes: rising when something is done, falling when it needs
 *  the user. */
export function chime(kind: InboxEntry["kind"]) {
  try {
    audio ??= new AudioContext();
    const t = audio.currentTime + 0.02;
    const notes = kind === "done" ? [660, 880] : kind === "needs_you" ? [880, 660] : [440, 330];
    notes.forEach((f, i) => {
      if (!audio) return;
      const tone = audio.createOscillator();
      const gain = audio.createGain();
      tone.frequency.value = f;
      gain.gain.setValueAtTime(0, t + i * 0.12);
      gain.gain.linearRampToValueAtTime(0.08, t + i * 0.12 + 0.015);
      gain.gain.exponentialRampToValueAtTime(0.0001, t + i * 0.12 + 0.28);
      tone.connect(gain).connect(audio.destination);
      tone.start(t + i * 0.12);
      tone.stop(t + i * 0.12 + 0.3);
    });
  } catch {
    // A computer without sound still shows it.
  }
}
