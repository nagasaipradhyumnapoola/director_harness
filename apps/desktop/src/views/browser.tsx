import {
  AppWindow,
  ArrowLeft,
  ArrowRight,
  Camera,
  Check,
  ChevronDown,
  ChevronUp,
  Cookie,
  ExternalLink,
  FileText,
  Moon,
  MonitorSmartphone,
  PanelBottom,
  Plus,
  RotateCw,
  SquareDashedMousePointer,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Segments, Shell } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuChoice,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import type { Client } from "@/lib/api";
import { openPage } from "@/lib/app";
import {
  DEVICES,
  type Drawn,
  type Mark,
  type Picked,
  type WebDo,
  type WebFile,
  type WebState,
  type WebTab,
  WebView,
  ZOOMS,
  filling,
  fitted,
  heldBy,
  isFit,
  keyFor,
  notesText,
  onWeb,
  pageName,
  pickedName,
  setFit,
  siteOf,
  within,
  zoomed,
} from "@/lib/browser";
import type { Tile } from "@/lib/grid";
import { usePoll } from "@/lib/hooks";
import { appKey } from "@/lib/keys";
import { cn } from "@/lib/utils";
import { Board, Marks, Notes, useNotes } from "@/views/browser-marks";
import { type Frame, TileFrame, useGrid } from "@/views/tile";

const BUTTONS = ["left", "middle", "right"] as const;

function save(base64: string, type: string, name: string) {
  const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
  const url = URL.createObjectURL(new Blob([bytes], { type }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  // The download reads it after this returns.
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

/** A page of the web beside those who work (rows O-E01 to O-E05). A browser
 *  without a window shows it; here are its picture and what one does to it,
 *  so agents and the user have the same page. */
export function BrowserTile({ tile, frame }: { tile: Extract<Tile, { kind: "web" }>; frame: Frame }) {
  const g = useGrid();
  const { client, project } = g;
  const t = tile.tab;
  const [rested, setRested] = useState(false);
  const [panel, setPanel] = useState<Panel | null>(null);
  const [mark, setMark] = useState<Mark | null>(null);
  const [finding, setFinding] = useState(false);
  const [notes, setNotes] = useNotes(client, project.id, t.id);
  const [drawn, setDrawn] = useState<Drawn | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [leaving, setLeaving] = useState(false);
  const [zoom, setZoom] = useState(1);
  const [wide, setWide] = useState(0);
  const [cookies, setCookies] = useState(false);
  const [asking, setAsking] = useState(false);
  const act = useCallback(
    <T,>(what: WebDo) => client.web<T>(project.id, t.id, what),
    [client, project.id, t.id],
  );
  // A file the page gives is shown when it comes, where the user is.
  const files = useWeb(client)?.downloads.filter((d) => d.profile === t.profile).length;
  const had = useRef(files);
  useEffect(() => {
    if (frame.active && had.current !== undefined && files !== undefined && files > had.current) setPanel("files");
    had.current = files;
  }, [files, frame.active]);
  /** Does something and shows what came of it. */
  const go = useCallback((what: WebDo) => void act(what).then(g.refresh, g.fail), [act, g.refresh, g.fail]);
  // Not shown, nobody draws it, and it can fall asleep.
  const live = frame.seen && !rested && !t.window && (!t.asleep || frame.active);
  // One put to sleep while it is shown rests until the user wants it. One
  // that an agent woke is shown again.
  const slept = useRef(t.asleep);
  useEffect(() => {
    if (slept.current !== t.asleep) setRested(t.asleep && live);
    slept.current = t.asleep;
  }, [t.asleep, live]);
  // Back from its window it goes on where it is looked at.
  const away = useRef(t.window);
  useEffect(() => {
    if (away.current && !t.window) setRested(false);
    away.current = t.window;
  }, [t.window]);
  const site = siteOf(t);
  const [fit, setFits] = useState(() => isFit(site));
  useEffect(() => setFits(isFit(site)), [site]);
  const chooseFit = (on: boolean) => {
    if (!site) return;
    setFit(site, on);
    setFits(on);
    if (!on) setZoom(1);
  };
  // The page says how wide it wants to be only once it is there, and some
  // want more the narrower they are, so it is asked a few times.
  useEffect(() => {
    if (!fit || !live || t.fixed || t.loading || !wide) return;
    let over = false;
    let timer: ReturnType<typeof setTimeout>;
    const look = async (now: number, left: number) => {
      const next = fitted(now, await act<{ has: number; wants: number }>({ do: "widths" }));
      if (over || next === now) return;
      setZoom(next);
      if (left) timer = setTimeout(() => void look(next, left - 1).catch(() => {}), 500);
    };
    setZoom(1);
    timer = setTimeout(() => void look(1, 2).catch(() => {}), 500);
    return () => {
      over = true;
      clearTimeout(timer);
    };
  }, [fit, live, t.fixed, t.loading, t.url, wide, act]);
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(null), 1800);
    return () => clearTimeout(timer);
  }, [copied]);
  const picked = (p: Picked) => {
    if (mark !== "copy")
      return setNotes((all) => [...all, { id: (all.at(-1)?.id ?? 0) + 1, picked: p, text: "" }].slice(-20));
    navigator.clipboard.writeText(notesText([{ id: 1, picked: p, text: "" }], true)).then(
      () => setCopied(pickedName(p)),
      g.fail,
    );
  };
  const name = pageName(t);
  const file = name.replace(/[^\p{L}\p{N}.-]+/gu, "-").slice(0, 60) || "page";
  const where = [t.place, t.via && `through ${t.via}`, t.profile !== "default" && t.profile].filter(Boolean).join(" · ");
  const more = async () => {
    try {
      const n = await client.openWeb(project.id, {
        url: "about:blank",
        place: t.place ?? undefined,
        profile: t.profile,
        machine: t.via ?? undefined,
      });
      await g.refresh();
      g.onShow(`web:${n.id}`);
    } catch (e) {
      g.fail(e as Error);
    }
  };
  const device = DEVICES.find((d) => t.fixed && d.size.width === t.size.width && d.size.height === t.size.height);

  return (
    <TileFrame
      frame={frame}
      tone={t.question ? "warning" : t.failed ? "danger" : t.loading ? "thinking" : t.asleep ? "idle" : "success"}
      title={name}
      verb={t.window ? "In a window" : t.asleep ? "Asleep" : where || undefined}
      asks={t.question ? "The page asks something" : undefined}
      close={{
        label: "Close the page",
        run: () => (notes.length || drawn ? setLeaving(true) : go({ do: "close" })),
      }}
      menu={
        <>
          <DropdownMenuItem disabled={!/^https?:/.test(t.url)} onSelect={() => void openPage(client, t.url).catch(g.fail)}>
            <ExternalLink /> Open in your own browser
          </DropdownMenuItem>
          {!t.window && (
            <DropdownMenuItem onSelect={() => setAsking(true)}>
              <AppWindow /> Go on in a window
            </DropdownMenuItem>
          )}
          <DropdownMenuItem
            onSelect={() =>
              void act<{ png: string }>({ do: "picture", whole: true }).then(
                (r) => save(r.png, "image/png", `${file}.png`),
                g.fail,
              )
            }
          >
            <Camera /> Save the whole page as a picture
          </DropdownMenuItem>
          <DropdownMenuItem
            onSelect={() =>
              void act<{ pdf: string }>({ do: "pdf" }).then((r) => save(r.pdf, "application/pdf", `${file}.pdf`), g.fail)
            }
          >
            <FileText /> Save as PDF
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => setCookies(true)}>
            <Cookie /> Profiles and cookies
          </DropdownMenuItem>
          {!t.asleep && (
            <DropdownMenuItem
              onSelect={() => {
                setRested(true);
                go({ do: "sleep" });
              }}
            >
              <Moon /> Put to sleep
            </DropdownMenuItem>
          )}
        </>
      }
    >
      <div className="flex h-full flex-col">
      <div className="flex h-9 shrink-0 items-center gap-0.5 border-b border-line px-1">
        <IconButton label="Back" disabled={!t.back} onClick={() => go({ do: "back" })}>
          <ArrowLeft />
        </IconButton>
        <IconButton label="Forward" disabled={!t.forward} onClick={() => go({ do: "forward" })}>
          <ArrowRight />
        </IconButton>
        {t.loading ? (
          <IconButton label="Stop loading" onClick={() => go({ do: "stop" })}>
            <X />
          </IconButton>
        ) : (
          <IconButton
            label="Load it again. With Shift, everything anew"
            onClick={(e) => go({ do: "reload", hard: e.shiftKey })}
          >
            <RotateCw />
          </IconButton>
        )}
        <Address key={t.id} tab={t} wanted={frame.active && t.url === "about:blank"} onGo={(url) => go({ do: "go", url })} />
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              aria-label="Size of the page"
              title="Size of the page"
              className={cn(
                "flex h-7 shrink-0 items-center gap-1 rounded-full px-2 text-[11px] text-text-3 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60",
                (t.fixed || zoom !== 1) && "text-text-1",
              )}
            >
              <MonitorSmartphone className="size-3.5" />
              {t.fixed ? t.size.width : (fit || zoom !== 1) && `${Math.round(zoom * 100)}%`}
            </button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="max-h-[60vh] overflow-y-auto">
            <DropdownMenuLabel>Size of the page</DropdownMenuLabel>
            <DropdownMenuChoice
              chosen={!t.fixed}
              onSelect={() => go({ do: "size", fixed: false, ...t.size, mobile: false })}
            >
              As large as its tile
            </DropdownMenuChoice>
            {DEVICES.map((d) => (
              <DropdownMenuChoice
                key={d.id}
                chosen={device?.id === d.id}
                onSelect={() =>
                  go({ do: "size", fixed: true, ...d.size, scale: Math.min(2, window.devicePixelRatio || 1) })
                }
              >
                {d.name} <span className="ml-1 text-text-3">{`${d.size.width} × ${d.size.height}`}</span>
              </DropdownMenuChoice>
            ))}
            {!t.fixed && (
              <>
                <DropdownMenuLabel>Zoom</DropdownMenuLabel>
                <DropdownMenuChoice chosen={fit} disabled={!site} onSelect={() => chooseFit(!fit)}>
                  Fit this site to the width
                </DropdownMenuChoice>
                {ZOOMS.map((z) => (
                  <DropdownMenuChoice
                    key={z}
                    chosen={!fit && z === zoom}
                    onSelect={() => {
                      chooseFit(false);
                      setZoom(z);
                    }}
                  >
                    {`${Math.round(z * 100)}%`}
                  </DropdownMenuChoice>
                ))}
              </>
            )}
          </DropdownMenuContent>
        </DropdownMenu>
        <IconButton
          label={mark ? "Stop marking" : "Mark something for an agent"}
          aria-pressed={!!mark}
          className={cn(mark && "bg-surface-3 text-info")}
          onClick={() => setMark(mark ? null : "note")}
        >
          <SquareDashedMousePointer />
        </IconButton>
        <IconButton
          label="Console, requests and files"
          aria-pressed={!!panel}
          className={cn(panel && "bg-surface-3 text-text-1")}
          onClick={() => setPanel(panel ? null : "console")}
        >
          <PanelBottom />
        </IconButton>
        <IconButton label="Another page" onClick={() => void more()}>
          <Plus />
        </IconButton>
      </div>
      {finding && <FindBar act={act} onClose={() => setFinding(false)} />}
      <div className="relative min-h-0 flex-1 bg-white/[0.02]">
        {live ? (
          <PageView
            key={t.id}
            client={client}
            tab={t}
            active={frame.active}
            zoom={zoom}
            mark={mark}
            act={act}
            onDo={go}
            onZoom={(by) => {
              const next = zoomed(zoom, by);
              chooseFit(false);
              setZoom(next);
            }}
            onUnzoom={() => {
              chooseFit(false);
              setZoom(1);
            }}
            onWide={setWide}
            onFind={() => setFinding(true)}
            onMark={setMark}
            onPicked={picked}
            onDrawn={(png) => {
              if (png) setDrawn({ png, url: t.url, text: drawn?.text ?? "" });
              setMark(null);
            }}
          />
        ) : t.window ? (
          <InWindow onBack={() => client.webWindow(project.id, t.id, false).then(g.refresh, g.fail)} />
        ) : (
          t.asleep && (
            <button
              type="button"
              onClick={() => setRested(false)}
              className="grid h-full w-full place-items-center text-text-3 outline-none hover:text-text-1 focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-info/60"
            >
              <span className="flex flex-col items-center gap-2 text-[13px]">
                <Moon className="size-5" />
                Asleep to free memory. Click to go on.
              </span>
            </button>
          )
        )}
        {copied && (
          <div role="status" className="absolute inset-x-3 bottom-3 mx-auto w-fit max-w-full truncate rounded-full bg-surface-3 px-3 py-1 text-[12px] text-text-1">
            {`Copied: ${copied}`}
          </div>
        )}
        {t.question && <Asked key={t.question.text} question={t.question} onAnswer={(yes, text) => go({ do: "answer", yes, text })} />}
        {t.passkey && !t.question && !t.window && (
          <div role="alert" className="absolute inset-x-3 top-3 flex items-center gap-3 rounded-[10px] border border-line bg-surface-2 p-3 text-[13px] text-text-2">
            <span className="min-w-0 flex-1">This page asks for a passkey. That needs a window.</span>
            <Button size="sm" onClick={() => setAsking(true)}>
              Go on in a window
            </Button>
          </div>
        )}
        {t.failed && !t.question && (
          <div role="alert" className="absolute inset-x-3 top-3 rounded-[10px] border border-line bg-surface-2 p-3 text-[13px] text-text-2">
            {t.failed}
          </div>
        )}
      </div>
      {(notes.length > 0 || drawn) && (
        <Notes
          tab={t}
          notes={notes}
          drawn={drawn}
          onNotes={setNotes}
          onDrawn={setDrawn}
          onDone={() => setMark(null)}
        />
      )}
      {panel && <PanelView panel={panel} onPanel={setPanel} tab={t} act={act} />}
      </div>
      {leaving && (
        <Shell
          title="Close this page?"
          text="What you noted on it was not sent to an agent. It goes with the page."
          action="Close the page"
          danger
          onAction={() => go({ do: "close" })}
          onClose={() => setLeaving(false)}
        />
      )}
      {asking && (
        <WindowDialog
          onOpen={() => client.webWindow(project.id, t.id, true).then(g.refresh)}
          onClose={() => setAsking(false)}
        />
      )}
      {cookies && <ProfilesDialog client={client} project={project.id} onClose={() => setCookies(false)} />}
    </TileFrame>
  );
}

/** In place of a page whose profile is in a window. */
function InWindow({ onBack }: { onBack: () => Promise<unknown> }) {
  const [busy, setBusy] = useState(false);
  return (
    <div className="grid h-full place-items-center p-4">
      <div className="flex max-w-[320px] flex-col items-center gap-3 text-center text-[13px] text-text-2">
        <AppWindow className="size-5 text-text-3" />
        <p>This profile is open in a window. Close it when you are done, and the page goes on here.</p>
        <Button
          size="sm"
          variant="ghost"
          disabled={busy}
          onClick={() => {
            setBusy(true);
            void onBack().finally(() => setBusy(false));
          }}
        >
          Close the window
        </Button>
      </div>
    </div>
  );
}

/** Before the pages of a profile go into a window. */
function WindowDialog({ onOpen, onClose }: { onOpen: () => Promise<unknown>; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [bad, setBad] = useState("");
  return (
    <Dialog open onOpenChange={(o) => !o && !busy && onClose()}>
      <DialogContent className="w-[min(440px,92vw)]">
        <DialogTitle>Go on in a window</DialogTitle>
        <DialogDescription>
          Extensions, saved passwords and passkeys need a window of the browser. It opens on the computer Octopus runs on.
        </DialogDescription>
        <p className="text-[13px] text-text-2">
          All pages of this profile rest until you close it. What you typed into them and did not send is lost. Agents cannot see
          the window.
        </p>
        {bad && (
          <p role="alert" className="text-[12px] text-danger">
            {bad}
          </p>
        )}
        <div className="flex justify-end gap-2">
          <Button variant="ghost" onClick={onClose} disabled={busy}>
            Cancel
          </Button>
          <Button
            disabled={busy}
            onClick={() => {
              setBusy(true);
              setBad("");
              onOpen().then(onClose, (e: Error) => {
                setBad(e.message);
                setBusy(false);
              });
            }}
          >
            Open the window
          </Button>
        </div>
      </DialogContent>
    </Dialog>
  );
}

/** Where one is, and where to go. */
function Address({ tab, wanted, onGo }: { tab: WebTab; wanted: boolean; onGo: (url: string) => void }) {
  const [typed, setTyped] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);
  const shown = tab.url === "about:blank" ? "" : tab.url;
  useEffect(() => {
    if (wanted) field.current?.focus();
  }, [wanted]);
  return (
    <form
      className="min-w-0 flex-1"
      onSubmit={(e) => {
        e.preventDefault();
        if (!typed?.trim()) return;
        onGo(typed.trim());
        field.current?.blur();
      }}
    >
      <input
        ref={field}
        data-address=""
        aria-label="Address"
        placeholder="Address, or what to look for"
        spellCheck={false}
        autoComplete="off"
        value={typed ?? shown}
        onFocus={(e) => e.currentTarget.select()}
        onChange={(e) => setTyped(e.target.value)}
        onBlur={() => setTyped(null)}
        onKeyDown={(e) => {
          if (e.key === "Escape") e.currentTarget.blur();
        }}
        className="h-7 w-full rounded-full bg-surface-2 px-3 font-mono text-[12px] text-text-2 outline-none placeholder:font-sans placeholder:text-text-3 focus:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
      />
    </form>
  );
}

function FindBar({ act, onClose }: { act: <T>(w: WebDo) => Promise<T>; onClose: () => void }) {
  const [text, setText] = useState("");
  const [none, setNone] = useState(false);
  const find = (back: boolean) =>
    void (
      text && act<{ found: boolean }>({ do: "find", text, back }).then(
        (r) => setNone(!r.found),
        () => setNone(true),
      )
    );
  return (
    <form
      role="search"
      className="flex h-9 shrink-0 items-center gap-1 border-b border-line px-2"
      onSubmit={(e) => {
        e.preventDefault();
        find(false);
      }}
      onKeyDown={(e) => e.key === "Escape" && onClose()}
    >
      <Input
        autoFocus
        aria-label="Find on the page"
        placeholder="Find on the page"
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          setNone(false);
        }}
        className="h-7 min-w-0 flex-1 text-[12px]"
      />
      {none && <span className="shrink-0 text-[12px] text-warning">Not on this page</span>}
      <IconButton label="The one before" disabled={!text} onClick={() => find(true)}>
        <ChevronUp />
      </IconButton>
      <IconButton label="The next one" disabled={!text} onClick={() => find(false)}>
        <ChevronDown />
      </IconButton>
      <IconButton label="Close" onClick={onClose}>
        <X />
      </IconButton>
    </form>
  );
}

/** What a page asks in a dialog. It waits until it is answered. */
function Asked({
  question: q,
  onAnswer,
}: {
  question: NonNullable<WebTab["question"]>;
  onAnswer: (yes: boolean, text?: string) => void;
}) {
  const [text, setText] = useState("");
  const form = useRef<HTMLFormElement>(null);
  // It may ask while an agent works on the page and the user writes
  // elsewhere, whose keys it does not take. None of them says yes by itself.
  useEffect(() => {
    const now = document.activeElement;
    const free = !now || now === document.body || form.current?.closest("section")?.contains(now);
    if (free) form.current?.querySelector<HTMLElement>("input, button")?.focus();
  }, []);
  return (
    <div className="absolute inset-0 z-10 grid place-items-center overflow-y-auto bg-black/50 p-4">
      <form
        ref={form}
        role="dialog"
        aria-label="The page asks"
        className="w-full max-w-sm rounded-[14px] border border-line-strong bg-surface-2 p-4"
        onKeyDown={(e) => {
          e.stopPropagation();
          if (e.key !== "Escape") return;
          e.preventDefault();
          onAnswer(q.kind === "alert");
        }}
        onSubmit={(e) => {
          e.preventDefault();
          onAnswer(true, q.kind === "prompt" ? text : undefined);
        }}
      >
        <div className="text-[12px] text-text-3">The page says</div>
        <div className="mt-1 max-h-40 overflow-y-auto whitespace-pre-wrap text-[13px] text-text-1">
          {q.kind === "beforeunload" ? "Leave it? What you typed there may be lost." : q.text}
        </div>
        {q.kind === "prompt" && (
          <Input aria-label="Your answer" value={text} onChange={(e) => setText(e.target.value)} className="mt-3" />
        )}
        <div className="mt-4 flex justify-end gap-2">
          {q.kind !== "alert" && (
            <Button type="button" variant="ghost" size="sm" onClick={() => onAnswer(false)}>
              {q.kind === "beforeunload" ? "Stay" : "Cancel"}
            </Button>
          )}
          <Button type="submit" size="sm">
            {q.kind === "beforeunload" ? "Leave" : "OK"}
          </Button>
        </div>
      </form>
    </div>
  );
}

/** The live picture, and all that is done to the page over it. */
function PageView({
  client,
  tab,
  active,
  zoom,
  mark,
  act,
  onDo,
  onZoom,
  onUnzoom,
  onWide,
  onFind,
  onMark,
  onPicked,
  onDrawn,
}: {
  client: Client;
  tab: WebTab;
  active: boolean;
  zoom: number;
  mark: Mark | null;
  act: <T>(w: WebDo) => Promise<T>;
  onDo: (w: WebDo) => void;
  onZoom: (by: 1 | -1) => void;
  onUnzoom: () => void;
  /** The width it has in the app changed. */
  onWide: (width: number) => void;
  onFind: () => void;
  onMark: (m: Mark | null) => void;
  onPicked: (p: Picked) => void;
  /** The picture with a drawing on it. */
  onDrawn: (png: string | null) => void;
}) {
  const picking = mark === "note" || mark === "copy";
  // What is drawn on stands still.
  const still = useRef(false);
  still.current = mark === "draw";
  const box = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const keys = useRef<HTMLTextAreaElement>(null);
  const view = useRef<WebView | null>(null);
  const [room, setRoom] = useState<{ width: number; height: number } | null>(null);
  const [state, setState] = useState<{ s: "wait" | "open" | "lost"; why?: string }>({ s: "wait" });
  const [round, setRound] = useState(0);
  const [under, setUnder] = useState<{ cursor: string; link: string | null }>({ cursor: "default", link: null });
  const [over, setOver] = useState<Picked | null>(null);
  const asking = useRef(false);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const look = () => el.clientWidth > 0 && setRoom({ width: el.clientWidth, height: el.clientHeight });
    const watch = new ResizeObserver(look);
    watch.observe(el);
    look();
    return () => watch.disconnect();
  }, []);

  useEffect(() => {
    let last = 0;
    let shown = 0;
    const v = new WebView(() => client.webSocket(tab.project, tab.id), {
      picture: (p) => {
        const n = ++last;
        const bytes = Uint8Array.from(atob(p), (c) => c.charCodeAt(0));
        void createImageBitmap(new Blob([bytes], { type: "image/jpeg" })).then(
          (b) => {
            const c = canvas.current;
            // One that took longer to read is older than what is shown.
            if (c && n > shown && !still.current) {
              shown = n;
              if (c.width !== b.width) c.width = b.width;
              if (c.height !== b.height) c.height = b.height;
              c.getContext("2d")?.drawImage(b, 0, 0);
            }
            b.close();
          },
          () => {},
        );
      },
      // A page may name a picture of its own as the cursor.
      under: (u) => setUnder({ ...u, cursor: /^[a-z-]+$/.test(u.cursor) ? u.cursor : "default" }),
      state: (s, why) => setState((old) => (old.s === s && old.why === why ? old : { s, why })),
    });
    view.current = v;
    return () => {
      view.current = null;
      v.end();
    };
  }, [client, tab.project, tab.id, round]);

  useEffect(() => {
    if (!room || tab.fixed) return;
    const t = setTimeout(() => view.current?.fit(filling(room, zoom, window.devicePixelRatio || 1)), 60);
    return () => clearTimeout(t);
  }, [room, zoom, tab.fixed, round]);
  useEffect(() => {
    if (active && tab.url !== "about:blank" && !document.activeElement?.closest("[data-address],[role=dialog]"))
      keys.current?.focus({ preventScroll: true });
  }, [active, tab.url]);
  useEffect(() => {
    if (!picking) setOver(null);
    // The keys that change the tool are heard where the page's keys are.
    if (mark) keys.current?.focus({ preventScroll: true });
  }, [picking, mark]);
  useEffect(() => {
    if (room) onWide(room.width);
  }, [room, onWide]);

  const at = room && (tab.fixed ? within(room, tab.size) : { left: 0, top: 0, ...room });
  /** Where on the page the pointer is. */
  const spot = (e: { clientX: number; clientY: number }) => {
    const r = canvas.current?.getBoundingClientRect();
    if (!r?.width) return { x: 0, y: 0 };
    return {
      x: ((e.clientX - r.left) * tab.size.width) / r.width,
      y: ((e.clientY - r.top) * tab.size.height) / r.height,
    };
  };
  const mouse = (kind: "move" | "down" | "up", e: React.MouseEvent) =>
    view.current?.mouse({
      kind,
      ...spot(e),
      button: kind === "move" ? undefined : BUTTONS[e.button],
      buttons: e.buttons,
      count: kind === "move" ? 0 : Math.max(1, e.detail),
      held: heldBy(e),
    });
  const point = async (e: React.MouseEvent) => {
    if (asking.current) return;
    asking.current = true;
    try {
      setOver(await act<Picked | null>({ do: "at", ...spot(e) }));
    } catch {
      setOver(null);
    } finally {
      asking.current = false;
    }
  };

  // React hears the wheel too late to keep the grid from scrolling.
  const wheel = useRef<(e: WheelEvent) => void>(() => {});
  const turned = useRef({ dx: 0, dy: 0, waits: false });
  wheel.current = (e) => {
    e.preventDefault();
    if (e.ctrlKey) return tab.fixed ? undefined : onZoom(e.deltaY < 0 ? 1 : -1);
    const line = e.deltaMode === 1 ? 32 : e.deltaMode === 2 ? tab.size.height : 1;
    const all = turned.current;
    all.dx += e.deltaX * line;
    all.dy += e.deltaY * line;
    if (all.waits) return;
    all.waits = true;
    const where = { ...spot(e), held: heldBy(e) };
    requestAnimationFrame(() => {
      view.current?.mouse({ kind: "wheel", ...where, dx: all.dx, dy: all.dy });
      turned.current = { dx: 0, dy: 0, waits: false };
    });
  };
  useEffect(() => {
    const el = box.current;
    const f = (e: WheelEvent) => wheel.current(e);
    el?.addEventListener("wheel", f, { passive: false });
    return () => el?.removeEventListener("wheel", f);
  }, []);

  /** What is marked goes to the clipboard of this computer. */
  const copy = async (cut: boolean) => {
    const { text } = await act<{ text: string }>({ do: "selected" });
    if (!text) return;
    await navigator.clipboard.writeText(text);
    if (cut) view.current?.key("Delete");
  };
  const down = (e: React.KeyboardEvent) => {
    if (mark && !e.ctrlKey && !e.metaKey && !e.altKey) {
      const tool = ({ a: "note", g: "copy", d: "draw" } as const)[e.key.toLowerCase()];
      if (tool || e.key === "Escape") {
        e.preventDefault();
        return onMark(tool ?? null);
      }
    }
    // The app's own, which it hears after this.
    if (appKey(e.nativeEvent, false)) return;
    const mod = (e.ctrlKey || e.metaKey) && !e.nativeEvent.getModifierState("AltGraph");
    const k = e.key.toLowerCase();
    const mine: Record<string, () => void> = {
      l: () => box.current?.closest("section")?.querySelector<HTMLElement>("[data-address]")?.focus(),
      f: onFind,
      r: () => onDo({ do: "reload", hard: e.shiftKey }),
      c: () => void copy(false).catch(() => {}),
      x: () => void copy(true).catch(() => {}),
      "0": onUnzoom,
      "+": () => onZoom(1),
      "=": () => onZoom(1),
      "-": () => onZoom(-1),
    };
    const run = mod && !e.altKey ? mine[k] : e.key === "F5" ? mine.r : undefined;
    if (run) {
      e.preventDefault();
      return run();
    }
    if (e.altKey && !mod && (e.key === "ArrowLeft" || e.key === "ArrowRight")) {
      e.preventDefault();
      return onDo({ do: e.key === "ArrowLeft" ? "back" : "forward" });
    }
    // The text of a paste comes with an event of its own.
    if (mod && k === "v") return;
    const key = keyFor(e.nativeEvent);
    if (!key) return;
    e.preventDefault();
    view.current?.key(key);
  };

  const [x, y, w, h] = over?.box ?? [0, 0, 0, 0];
  const scale = at ? at.width / tab.size.width : 1;
  return (
    <div
      ref={box}
      className="absolute inset-0 overflow-hidden"
      style={{ cursor: picking ? "crosshair" : under.cursor }}
      onContextMenu={(e) => e.preventDefault()}
      onPointerDown={(e) => {
        e.currentTarget.setPointerCapture(e.pointerId);
        keys.current?.focus({ preventScroll: true });
      }}
      onMouseDown={(e) => {
        e.preventDefault();
        if (picking) {
          if (e.button === 0) void act<Picked | null>({ do: "at", ...spot(e) }).then((p) => p && onPicked(p), () => {});
          return;
        }
        if (!mark) mouse("down", e);
      }}
      onMouseUp={(e) => !mark && mouse("up", e)}
      onMouseMove={(e) => (picking ? void point(e) : !mark && mouse("move", e))}
      onMouseLeave={() => {
        setUnder({ cursor: "default", link: null });
        setOver(null);
      }}
    >
      <textarea
        ref={keys}
        aria-label={`The page ${pageName(tab)}. Keys go to it`}
        className="absolute left-0 top-0 size-px resize-none opacity-0"
        autoComplete="off"
        spellCheck={false}
        onKeyDown={down}
        onPaste={(e) => {
          e.preventDefault();
          const text = e.clipboardData.getData("text/plain");
          if (text) view.current?.text(text);
        }}
        onCompositionEnd={(e) => {
          if (e.data) view.current?.text(e.data);
          e.currentTarget.value = "";
        }}
      />
      <canvas
        ref={canvas}
        className={cn("absolute bg-white", tab.fixed && "rounded-[6px] ring-1 ring-line-strong", state.s === "wait" && "invisible")}
        style={at ? { left: at.left, top: at.top, width: at.width, height: at.height } : undefined}
      />
      {picking && over && at && (
        <div
          className="pointer-events-none absolute rounded-[3px] border-2 border-info bg-info/15"
          style={{ left: at.left + x * scale, top: at.top + y * scale, width: w * scale, height: h * scale }}
        >
          <span className="absolute left-0 top-full mt-1 max-w-64 truncate whitespace-nowrap rounded-[6px] bg-surface-3 px-1.5 py-0.5 text-[11px] text-text-1">
            {pickedName(over)}
          </span>
        </div>
      )}
      {mark && state.s === "open" && <Marks mark={mark} onMark={onMark} />}
      {mark === "draw" && at && state.s === "open" && (
        <Board at={at} page={() => canvas.current} onDone={onDrawn} />
      )}
      {!mark && under.link && (
        <div className="pointer-events-none absolute bottom-1.5 left-1.5 max-w-[80%] truncate rounded-[6px] bg-surface-3 px-2 py-0.5 font-mono text-[11px] text-text-2">
          {under.link}
        </div>
      )}
      {state.s === "wait" && (
        <div role="status" className="absolute inset-0 flex items-center justify-center gap-2 text-[13px] text-text-3">
          <PixelGlyph tone="thinking" size={11} /> Opening the page
        </div>
      )}
      {state.s === "lost" && (
        <div className="absolute inset-x-3 bottom-3 flex items-center gap-3 rounded-[10px] border border-line bg-surface-2 p-3 text-[13px] text-text-2">
          <span className="min-w-0 flex-1">{state.why ?? "The connection to the page was lost."}</span>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              setState({ s: "wait" });
              setRound(round + 1);
            }}
          >
            Try again
          </Button>
        </div>
      )}
    </div>
  );
}

type Panel = "console" | "network" | "files";
type Line = { kind: string; text: string; at?: string | null };
type Request = { id: string; method: string; url: string; kind: string; status: number | null; failed?: string };

function PanelView({
  panel,
  onPanel,
  tab,
  act,
}: {
  panel: Panel;
  onPanel: (p: Panel | null) => void;
  tab: WebTab;
  act: <T>(w: WebDo) => Promise<T>;
}) {
  const g = useGrid();
  const [lines, setLines] = useState<Line[]>([]);
  const [asked, setAsked] = useState<Request[]>([]);
  const web = useWeb(g.client);
  const look = useCallback(async () => {
    if (tab.asleep) return;
    if (panel === "console") setLines(await act<Line[]>({ do: "console" }));
    if (panel === "network") setAsked(await act<Request[]>({ do: "network" }));
  }, [panel, act, tab.asleep]);
  usePoll(look, 1500, panel !== "files");
  const end = useRef<HTMLDivElement>(null);
  const count = panel === "console" ? lines.length : panel === "network" ? asked.length : 0;
  useEffect(() => {
    end.current?.scrollIntoView({ block: "nearest" });
  }, [count, panel]);
  const files = (web?.downloads ?? []).filter((d) => d.profile === tab.profile);
  return (
    <section aria-label="About the page" className="flex h-44 shrink-0 flex-col border-t border-line">
      <div className="flex h-10 shrink-0 items-center gap-2 px-2">
        <Segments
          label="What to show of the page"
          value={panel}
          onChange={onPanel}
          options={[
            ["console", "Console"],
            ["network", "Requests"],
            ["files", "Files"],
          ]}
        />
        <span className="flex-1" />
        <IconButton label="Close" onClick={() => onPanel(null)}>
          <X />
        </IconButton>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-2 font-mono text-[11px] leading-5">
        {panel === "console" &&
          (lines.length ? (
            lines.map((l, i) => (
              <div
                key={i}
                title={l.at ?? undefined}
                className={cn(
                  "whitespace-pre-wrap break-words text-text-2",
                  l.kind === "error" && "text-danger",
                  l.kind === "warning" && "text-warning",
                )}
              >
                {l.text}
              </div>
            ))
          ) : (
            <Nothing text="The page has written nothing." />
          ))}
        {panel === "network" &&
          (asked.length ? (
            asked.map((r) => {
              const bad = !!r.failed || (r.status ?? 0) >= 400;
              return (
                <div key={r.id} title={r.url} className={cn("flex gap-3 text-text-2", bad && "text-danger")}>
                  <span className="w-8 shrink-0">{r.failed ? "—" : (r.status ?? "…")}</span>
                  <span className="w-12 shrink-0">{r.method}</span>
                  <span className="min-w-0 flex-1 truncate">{r.failed ? `${r.url} ${r.failed}` : r.url}</span>
                </div>
              );
            })
          ) : (
            <Nothing text="The page has asked for nothing since it was opened here." />
          ))}
        {panel === "files" &&
          (files.length ? (
            files.map((f) => <FileRow key={f.id} file={f} place={tab.place} />)
          ) : (
            <Nothing text="Files that pages give are kept here until you put them somewhere." />
          ))}
        <div ref={end} />
      </div>
    </section>
  );
}

const Nothing = ({ text }: { text: string }) => <p className="py-3 font-sans text-[12px] text-text-3">{text}</p>;

function FileRow({ file: f, place }: { file: WebFile; place: string | null }) {
  const g = useGrid();
  const [kept, setKept] = useState<string | null>(null);
  const part = f.total ? Math.round((f.bytes / f.total) * 100) : 0;
  return (
    <div className="flex h-8 items-center gap-2 font-sans text-[12px] text-text-2">
      <span className="min-w-0 flex-1 truncate" title={f.url}>
        {f.name}
      </span>
      {f.state === "running" && <span className="text-text-3">{f.total ? `${part}%` : "Arriving"}</span>}
      {f.state === "stopped" && <span className="text-warning">It did not arrive</span>}
      {kept ? (
        <span className="flex items-center gap-1 text-success">
          <Check className="size-3.5" /> {kept}
        </span>
      ) : (
        f.state === "done" && (
          <Button
            size="sm"
            variant="ghost"
            onClick={() => void g.client.keepWebFile(g.project.id, f.id, place).then((r) => setKept(r.path), g.fail)}
          >
            {place ? `Put it in ${place}` : "Put it in the project"}
          </Button>
        )
      )}
      <IconButton label={`Remove ${f.name}`} onClick={() => void g.client.dropWebFile(f.id).catch(g.fail)}>
        <Trash2 />
      </IconButton>
    </div>
  );
}

const count = (n: number) => (n === 1 ? "1 cookie" : `${n} cookies`);

/** The browser as a whole, kept up to date. */
export function useWeb(client: Client): WebState | null {
  const [web, setWeb] = useState<WebState | null>(null);
  useEffect(() => {
    let gone = false;
    const look = () =>
      void client.webState().then(
        (w) => !gone && setWeb(w),
        () => {},
      );
    look();
    const stop = onWeb(look);
    return () => {
      gone = true;
      stop();
    };
  }, [client]);
  return web;
}

function ProfilesDialog({ client, project, onClose }: { client: Client; project: string; onClose: () => void }) {
  return (
    <Dialog open onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="w-[min(480px,92vw)]">
        <DialogTitle>Profiles and cookies</DialogTitle>
        <DialogDescription>Each profile has its own cookies and sign-ins. Agents have those of the pages they use.</DialogDescription>
        <ProfileFields client={client} project={project} />
      </DialogContent>
    </Dialog>
  );
}

/** The profiles, what they are signed in to, and which one new pages get. */
export function ProfileFields({ client, project = "" }: { client: Client; project?: string }) {
  const web = useWeb(client);
  const [usual, setUsual] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [open, setOpen] = useState<string | null>(null);
  const [sites, setSites] = useState<Record<string, number> | null>(null);
  const [said, setSaid] = useState<{ text: string; bad?: boolean } | null>(null);
  const [round, setRound] = useState(0);
  const files = useRef<HTMLInputElement>(null);
  const into = useRef("");
  const fail = (e: Error) => setSaid({ text: e.message, bad: true });
  useEffect(() => {
    if (project) void client.webTabs(project).then((r) => setUsual(r.usual), () => {});
  }, [client, project, web]);
  useEffect(() => {
    setSites(null);
    if (!open) return;
    let gone = false;
    client.webSites(open).then((s) => !gone && setSites(s), fail);
    return () => {
      gone = true;
    };
  }, [client, open, round]);
  if (!web) return null;
  if (!web.name) return <p className="text-[13px] text-text-2">{web.why}</p>;
  const now = (project && usual) || web.usual;
  return (
    <div className="flex min-h-0 flex-col gap-2 overflow-y-auto">
      <ul className="flex flex-col gap-1">
        {web.profiles.map((p) => (
          <li key={p} className="rounded-[10px] bg-surface-3/50 px-3 py-1.5">
            <div className="flex items-center gap-2">
              <button
                type="button"
                aria-expanded={open === p}
                onClick={() => setOpen(open === p ? null : p)}
                className="flex min-w-0 flex-1 items-center gap-1.5 text-left text-[13px] text-text-1 outline-none focus-visible:ring-2 focus-visible:ring-info/60"
              >
                <ChevronDown className={cn("size-3.5 text-text-3", open !== p && "-rotate-90")} />
                <span className="truncate">{p === "default" ? "Default" : p}</span>
              </button>
              {now === p ? (
                <span className="text-[12px] text-text-3">{project ? "New pages here" : "New pages"}</span>
              ) : (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() =>
                    void client.setWeb({ profile: p, project }).then(() => setUsual(p), fail)
                  }
                >
                  Use for new pages
                </Button>
              )}
              <IconButton
                label={`Bring cookies into ${p}`}
                onClick={() => {
                  into.current = p;
                  files.current?.click();
                }}
              >
                <Upload />
              </IconButton>
              {p !== "default" && (
                <IconButton
                  label={`Remove ${p}, its cookies and pages`}
                  onClick={() => void client.removeWebProfile(p).then(() => setSaid({ text: `${p} is gone.` }), fail)}
                >
                  <Trash2 />
                </IconButton>
              )}
            </div>
            {open === p && (
              <div className="mt-1 max-h-40 overflow-y-auto pl-5 text-[12px] text-text-2">
                {!sites ? (
                  <PixelGlyph tone="thinking" size={10} />
                ) : Object.keys(sites).length ? (
                  Object.entries(sites).map(([s, n]) => (
                    <div key={s} className="flex h-7 items-center gap-2">
                      <span className="min-w-0 flex-1 truncate">{s}</span>
                      <span className="text-text-3">{count(n)}</span>
                      <IconButton
                        label={`Sign out of ${s}`}
                        onClick={() => void client.forgetWebSite(p, s).then(() => setRound(round + 1), fail)}
                      >
                        <Trash2 />
                      </IconButton>
                    </div>
                  ))
                ) : (
                  <p className="py-1 text-text-3">No cookies yet.</p>
                )}
              </div>
            )}
          </li>
        ))}
      </ul>
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim())
            void client.addWebProfile(name.trim()).then(() => {
              setName("");
              setSaid(null);
            }, fail);
        }}
      >
        <Input aria-label="Name of a new profile" placeholder="Name of a new profile" value={name} onChange={(e) => setName(e.target.value)} />
        <Button type="submit" variant="ghost" disabled={!name.trim()}>
          Add
        </Button>
      </form>
      <input
        ref={files}
        type="file"
        accept=".txt,.json"
        aria-label="A file with cookies"
        className="hidden"
        onChange={(e) => {
          const f = e.target.files?.[0];
          e.target.value = "";
          if (!f) return;
          void f
            .text()
            .then((text) => client.importWebCookies(into.current, text))
            .then((r) => {
              setSaid({ text: `Came in: ${count(r.cookies)} for ${r.sites === 1 ? "1 site" : `${r.sites} sites`}.` });
              setRound((n) => n + 1);
            })
            .catch(fail);
        }}
      />
      <p className="text-[11px] text-text-3">
        Cookies come from a file you exported from your browser, as cookies.txt or JSON. Octopus never reads your browser itself.
      </p>
      {said && (
        <p role="status" className={cn("text-[12px] text-text-2", said.bad && "text-danger")}>
          {said.text}
        </p>
      )}
    </div>
  );
}
