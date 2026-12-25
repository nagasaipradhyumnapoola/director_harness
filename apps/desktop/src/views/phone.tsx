import {
  ArrowLeft,
  Camera,
  Circle,
  Link2,
  PackagePlus,
  Power,
  Rows2,
  Smartphone,
  Square,
  Volume1,
  Volume2,
} from "lucide-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Field, Shell, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { DropdownMenuItem } from "@/components/ui/menu";
import { IconButton } from "@/components/ui/tip";
import type { Client } from "@/lib/api";
import { type Phone, type PhoneDo, PhoneHand, gesture, phoneKey, spotOn } from "@/lib/computer";
import type { Tile } from "@/lib/grid";
import { appKey } from "@/lib/keys";
import { cn } from "@/lib/utils";
import { type Frame, TileFrame, useGrid } from "@/views/tile";

/** Between two pictures while the screen changes, and at rest. */
const QUICK = 200;
const CALM = 1500;

export const phoneKind = (p: Phone) => (p.real ? "Phone" : p.system === "ios" ? "Simulator" : "Emulator");

/** A phone beside those who work on its app (row O-G05). Agents and the user
 *  have the same one. */
export function PhoneTile({ tile, frame }: { tile: Extract<Tile, { kind: "phone" }>; frame: Frame }) {
  const g = useGrid();
  const { client, project } = g;
  const p = tile.phone;
  const [wide, setWide] = useState(false);
  const [giving, setGiving] = useState<"open" | "install" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const soon = useRef<() => void>(() => {});
  const hand = useMemo(
    () =>
      new PhoneHand(
        (what) => client.phoneAct(p.id, { do: what }),
        (e) => {
          setError(e?.message ?? null);
          soon.current();
        },
      ),
    [client, p.id],
  );
  const press = (button: string) => hand.do({ do: "button", button });
  const android = p.system === "android";
  const save = async () => {
    const url = URL.createObjectURL(await client.phonePicture(p.id));
    const a = document.createElement("a");
    a.href = url;
    a.download = `${p.name.replace(/[^\p{L}\p{N}.-]+/gu, "-")}.png`;
    a.click();
    // The download reads it after this returns.
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  };
  return (
    <TileFrame
      frame={frame}
      tone="success"
      title={p.name}
      verb={phoneKind(p)}
      close={{
        label: "Put it away. It stays on",
        run: () => void client.hidePhone(project.id, p.id).then(g.refresh, g.fail),
      }}
      menu={
        <>
          <DropdownMenuItem onSelect={() => setGiving("open")}>
            <Link2 /> Open an address on it
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => setGiving("install")}>
            <PackagePlus /> Install an app on it
          </DropdownMenuItem>
          <DropdownMenuItem onSelect={() => void save().catch(g.fail)}>
            <Camera /> Save a picture of it
          </DropdownMenuItem>
          {android && (
            <>
              <DropdownMenuItem onSelect={() => press("volume_up")}>
                <Volume2 /> Louder
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => press("volume_down")}>
                <Volume1 /> Quieter
              </DropdownMenuItem>
              <DropdownMenuItem onSelect={() => press("power")}>
                <Power /> Screen on or off
              </DropdownMenuItem>
            </>
          )}
          {!p.real && (
            <DropdownMenuItem onSelect={() => void client.phoneAct(p.id, "stop").then(g.refresh, g.fail)}>
              <Power /> {`Switch the ${phoneKind(p).toLowerCase()} off`}
            </DropdownMenuItem>
          )}
        </>
      }
    >
      <div className="flex h-full flex-col">
        <Screen client={client} phone={p} seen={frame.seen} active={frame.active} soon={soon} onDo={(d) => hand.do(d)} />
        {error && (
          <p role="alert" className="shrink-0 border-t border-line px-3 py-1.5 text-[12px] text-danger">
            {error}
          </p>
        )}
        {android ? (
          <div className="flex h-9 shrink-0 items-center justify-center gap-4 border-t border-line">
            <IconButton label="Back" onClick={() => press("back")}>
              <ArrowLeft />
            </IconButton>
            <IconButton label="Home" onClick={() => press("home")}>
              <Circle />
            </IconButton>
            <IconButton label="Open apps" onClick={() => press("recents")}>
              <Square />
            </IconButton>
            <IconButton
              label={wide ? "Turn it upright" : "Turn it on its side"}
              onClick={() => {
                hand.do({ do: "rotate", to: wide ? "portrait" : "landscape" });
                setWide(!wide);
              }}
            >
              <Rows2 className={cn(wide && "rotate-90")} />
            </IconButton>
          </div>
        ) : (
          <div className="flex shrink-0 items-center gap-3 border-t border-line px-3 py-1.5 text-[12px] text-text-3">
            <span className="min-w-0 flex-1">Apple lets others look at it only. Tap in its own window.</span>
            <Button size="sm" variant="ghost" onClick={() => void client.phoneAct(p.id, { start: { window: true } }).catch(g.fail)}>
              Open its window
            </Button>
          </div>
        )}
      </div>
      {giving && (
        <Give
          what={giving}
          phone={p}
          onClose={() => setGiving(null)}
          onGive={(d) => client.phoneAct(p.id, { do: d }).then(() => soon.current())}
        />
      )}
    </TileFrame>
  );
}

/** Its picture, again and again, and what the pointer and keys do on it. */
function Screen({
  client,
  phone,
  seen,
  active,
  soon,
  onDo,
}: {
  client: Client;
  phone: Phone;
  seen: boolean;
  active: boolean;
  /** Set to what looks again at once. */
  soon: React.RefObject<() => void>;
  onDo: (d: PhoneDo) => void;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const keys = useRef<HTMLTextAreaElement>(null);
  const box = useRef<HTMLDivElement>(null);
  const [there, setThere] = useState(false);
  const [why, setWhy] = useState<string | null>(null);
  const [touch, setTouch] = useState<{ x: number; y: number; n: number } | null>(null);
  const down = useRef<{ x: number; y: number; at: number } | null>(null);
  const acts = phone.system === "android";

  useEffect(() => {
    if (!seen) return;
    let gone = false;
    let looking = false;
    let again = false;
    let calm = 0;
    let size = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const look = async () => {
      looking = true;
      again = false;
      let wait = CALM;
      try {
        const picture = await client.phonePicture(phone.id);
        const b = await createImageBitmap(picture);
        const c = canvas.current;
        if (!gone && c) {
          if (c.width !== b.width) c.width = b.width;
          if (c.height !== b.height) c.height = b.height;
          c.getContext("2d")?.drawImage(b, 0, 0);
          setThere(true);
          setWhy(null);
        }
        b.close();
        // As many bytes as before are most often the same picture.
        calm = picture.size === size ? calm + 1 : 0;
        size = picture.size;
        wait = Math.min(CALM, QUICK * (1 + calm));
      } catch (e) {
        if (!gone) setWhy((e as Error).message);
      }
      looking = false;
      if (!gone) timer = setTimeout(() => void look(), again ? 0 : wait);
    };
    soon.current = () => {
      calm = 0;
      if (looking) return void (again = true);
      clearTimeout(timer);
      void look();
    };
    void look();
    return () => {
      gone = true;
      clearTimeout(timer);
      soon.current = () => {};
    };
  }, [client, phone.id, seen, soon]);
  useEffect(() => {
    if (active && acts && !document.activeElement?.closest("[role=dialog]")) keys.current?.focus({ preventScroll: true });
  }, [active, acts]);

  const spot = useCallback((e: { clientX: number; clientY: number }) => {
    const r = canvas.current?.getBoundingClientRect();
    return r ? spotOn(r, e) : { x: 0, y: 0 };
  }, []);
  // React hears the wheel too late to keep the grid from scrolling.
  const turned = useRef<{ by: number; timer?: ReturnType<typeof setTimeout> }>({ by: 0 });
  useEffect(() => {
    const el = box.current;
    if (!el || !acts) return;
    const turn = (e: WheelEvent) => {
      e.preventDefault();
      const all = turned.current;
      all.by += e.deltaMode === 0 ? e.deltaY : e.deltaY * 40;
      const from = spot(e);
      all.timer ??= setTimeout(() => {
        const height = canvas.current?.clientHeight || 1;
        const by = Math.max(-0.5, Math.min(0.5, all.by / height));
        turned.current = { by: 0 };
        // From where there is room for all of it.
        const y = Math.max(0.05 + Math.max(0, by), Math.min(0.95 + Math.min(0, by), from.y));
        if (by) onDo({ do: "swipe", from: [from.x, y], to: [from.x, y - by], ms: 200 });
      }, 120);
    };
    el.addEventListener("wheel", turn, { passive: false });
    return () => el.removeEventListener("wheel", turn);
  }, [acts, onDo, spot]);

  return (
    <div ref={box} className="relative min-h-0 flex-1 overflow-hidden bg-white/[0.02]">
      {acts && (
        <textarea
          ref={keys}
          aria-label={`${phone.name}. Keys go to it`}
          className="absolute left-0 top-0 size-px resize-none opacity-0"
          autoComplete="off"
          spellCheck={false}
          onKeyDown={(e) => {
            // The app's own, which it hears after this.
            if (appKey(e.nativeEvent, false) || e.nativeEvent.isComposing) return;
            const what = phoneKey(e.nativeEvent);
            if (!what) return;
            e.preventDefault();
            onDo(what);
          }}
          onPaste={(e) => {
            e.preventDefault();
            const text = e.clipboardData.getData("text/plain").replace(/\s+/g, " ");
            if (text) onDo({ do: "type", text });
          }}
        />
      )}
      <canvas
        ref={canvas}
        // Out of the flow, it keeps its shape and is whole in a tile of any shape.
        className={cn(
          "absolute inset-0 m-auto max-h-[calc(100%-1rem)] max-w-[calc(100%-1rem)] touch-none rounded-[10px] ring-1 ring-line-strong",
          !there && "invisible",
        )}
        onPointerDown={(e) => {
          if (!acts || e.button !== 0) return;
          e.currentTarget.setPointerCapture(e.pointerId);
          keys.current?.focus({ preventScroll: true });
          down.current = { ...spot(e), at: e.timeStamp };
        }}
        onPointerUp={(e) => {
          const from = down.current;
          down.current = null;
          if (!from) return;
          onDo(gesture(from, { ...spot(e), at: e.timeStamp }));
          const r = box.current?.getBoundingClientRect();
          // The phone takes a moment; this says that it was told.
          if (r) setTouch((t) => ({ x: e.clientX - r.left, y: e.clientY - r.top, n: (t?.n ?? 0) + 1 }));
        }}
        onPointerCancel={() => (down.current = null)}
        onMouseDown={(e) => e.preventDefault()}
      />
      {touch && (
        <span
          key={touch.n}
          aria-hidden
          onAnimationEnd={() => setTouch(null)}
          className="pointer-events-none absolute size-8 -translate-x-1/2 -translate-y-1/2 animate-ping rounded-full border-2 border-info [animation-iteration-count:1] motion-reduce:animate-none"
          style={{ left: touch.x, top: touch.y }}
        />
      )}
      {!there && !why && (
        <div role="status" className="absolute inset-0 flex items-center justify-center gap-2 text-[13px] text-text-3">
          <PixelGlyph tone="thinking" size={11} /> Looking at the phone
        </div>
      )}
      {why && (
        <div role="alert" className="absolute inset-x-3 top-3 rounded-[10px] border border-line bg-surface-2 p-3 text-[13px] text-text-2">
          {why}
        </div>
      )}
    </div>
  );
}

function Give({
  what,
  phone,
  onGive,
  onClose,
}: {
  what: "open" | "install";
  phone: Phone;
  onGive: (d: PhoneDo) => Promise<void>;
  onClose: () => void;
}) {
  const [text, setText] = useState("");
  const { busy, error, run } = useRequest();
  const open = what === "open";
  return (
    <Shell
      title={open ? `Open an address on ${phone.name}` : `Install an app on ${phone.name}`}
      text={
        open
          ? "A page of the web, or an address of an app."
          : phone.system === "ios"
            ? "The app as Xcode builds it for the simulator, a folder that ends in .app."
            : "An APK file of this computer. It takes the place of an older one."
      }
      action={open ? "Open" : "Install"}
      busy={busy}
      error={error}
      disabled={!text.trim()}
      onClose={onClose}
      onAction={() =>
        void run(async () => {
          const it = text.trim();
          await onGive(open ? { do: "open", url: it } : { do: "install", file: it });
          onClose();
        })
      }
    >
      <Field
        label={open ? "Address" : "File"}
        autoFocus
        value={text}
        placeholder={open ? "myapp://orders/1" : "app/build/outputs/apk/debug/app-debug.apk"}
        onChange={(e) => setText(e.target.value)}
      />
    </Shell>
  );
}

/** The phones there are, to choose one for the grid. */
export function PhoneField({ client, value, onChange }: { client: Client; value: string; onChange: (id: string) => void }) {
  const [all, setAll] = useState<Phone[] | Error | null>(null);
  useEffect(() => {
    let gone = false;
    client.phones().then(
      (p) => {
        if (gone) return;
        setAll(p);
        if (p[0]) onChange(p[0].id);
      },
      (e: Error) => !gone && setAll(e),
    );
    return () => {
      gone = true;
    };
    // Once: what was chosen since stays.
  }, [client]);
  if (all === null)
    return (
      <p role="status" className="flex items-center gap-2 text-[12px] text-text-3">
        <PixelGlyph tone="thinking" size={11} /> Looking for phones
      </p>
    );
  if (all instanceof Error)
    return (
      <p role="alert" className="text-[12px] text-danger">
        {all.message}
      </p>
    );
  if (!all.length)
    return (
      <p className="text-[12px] text-text-2">
        There is none here yet. Android's emulators come with Android Studio, iPhone's with Xcode on a Mac. A phone on a
        cable is found too, once it allows debugging.
      </p>
    );
  return (
    <div role="radiogroup" aria-label="Phone" className="flex flex-col gap-1">
      {all.map((p) => (
        <button
          key={p.id}
          type="button"
          role="radio"
          aria-checked={p.id === value}
          onClick={() => onChange(p.id)}
          className={cn(
            "flex items-center gap-2.5 rounded-[10px] border border-line px-3 py-2 text-left outline-none hover:bg-surface-3 focus-visible:ring-2 focus-visible:ring-info/60",
            p.id === value && "border-line-strong bg-surface-3",
          )}
        >
          <Smartphone className="size-4 shrink-0 text-text-3" />
          <span className="min-w-0 flex-1 truncate text-[13px] text-text-1">{p.name}</span>
          <span className="shrink-0 text-[12px] text-text-3">{phoneKind(p)}</span>
          <span className="shrink-0 text-[12px] text-text-3">{p.on ? "On" : "Starts, which takes a while"}</span>
        </button>
      ))}
    </div>
  );
}
