import { Check, Copy, Download, Mic, Trash2, X } from "lucide-react";
import { useCallback, useEffect, useRef, useState } from "react";
import { Field, useRequest } from "@/components/form";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/tip";
import { selectLook } from "@/components/who";
import type { Client } from "@/lib/api";
import {
  type DictationNow,
  begin,
  cancel,
  dictateWith,
  finish,
  level,
  released,
  useListening,
} from "@/lib/dictation";
import { usePoll } from "@/lib/hooks";
import { shortcut, useKeys } from "@/lib/keys";
import { language } from "@/lib/language";
import { cn } from "@/lib/utils";

const megabytes = (n: number) => `${Math.max(1, Math.round(n / 1_000_000))} MB`;
const share = (g: { done: number; total: number }) => (g.total ? Math.round((g.done / g.total) * 100) : 0);

/** Speaks into the field beside it. */
export function MicButton({ field }: { field: React.RefObject<HTMLElement | null> }) {
  useKeys();
  return (
    <IconButton
      label="Dictate"
      keys={shortcut("dictate")}
      side="top"
      // The cursor stays where it is.
      onMouseDown={(e) => e.preventDefault()}
      onClick={() => {
        field.current?.focus();
        void begin(field.current);
      }}
    >
      <Mic />
    </IconButton>
  );
}

/** What is seen while it listens, over everything else. */
export function ListeningPill({ client, onSettings }: { client: Client; onSettings: () => void }) {
  const now = useListening();
  useEffect(() => dictateWith(client), [client]);
  const on = now.phase !== "off";
  useEffect(() => {
    if (!on) return;
    const down = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      // Not also the dialog or the program below it.
      e.preventDefault();
      e.stopPropagation();
      cancel();
    };
    window.addEventListener("keydown", down, true);
    window.addEventListener("keyup", released, true);
    return () => {
      window.removeEventListener("keydown", down, true);
      window.removeEventListener("keyup", released, true);
    };
  }, [on]);
  if (!on) return null;
  return (
    <div
      role="status"
      aria-live="polite"
      // A dialog below takes a press beside it as the end of it, and the
      // cursor stays where it was.
      onPointerDown={(e) => e.stopPropagation()}
      onMouseDown={(e) => e.preventDefault()}
      className="pointer-events-auto fixed bottom-6 left-1/2 z-[60] flex min-h-10 max-w-[min(560px,92vw)] -translate-x-1/2 items-center gap-2 rounded-full border border-line-strong bg-surface-2 py-1.5 pl-4 pr-1.5 text-[13px] text-text-1 shadow-[var(--shadow-float)]"
    >
      {now.phase === "starting" && <PixelGlyph tone="analyzing" size={12} />}
      {now.phase === "listening" && (
        <>
          <Level />
          <span>Listening</span>
          <Clock since={now.since} />
          <Button size="sm" variant="default" onClick={() => void finish()}>
            <Check /> Write it
          </Button>
        </>
      )}
      {now.phase === "writing" && (
        <>
          <PixelGlyph tone="thinking" size={12} />
          <span>Writing it down</span>
        </>
      )}
      {now.phase === "setup" && <Setup client={client} first={now.now} onSettings={onSettings} />}
      {now.phase === "said" && (
        <>
          <span className="min-w-0 truncate" title={now.text}>
            {now.text}
          </span>
          <Button size="sm" onClick={() => void navigator.clipboard.writeText(now.text).then(cancel)}>
            <Copy /> Copy
          </Button>
        </>
      )}
      {now.phase === "failed" && <span className="text-text-2">{now.why}</span>}
      <IconButton label="Cancel" keys="Esc" side="top" onClick={cancel}>
        <X />
      </IconButton>
    </div>
  );
}

/** Five bars that move with the voice. */
function Level() {
  const box = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    let frame = 0;
    const draw = () => {
      const l = Math.min(1, level() * 9);
      box.current?.childNodes.forEach((bar, i) => {
        const part = 1 - Math.abs(i - 2) * 0.28;
        (bar as HTMLElement).style.height = `${3 + l * part * 13}px`;
      });
      frame = requestAnimationFrame(draw);
    };
    draw();
    return () => cancelAnimationFrame(frame);
  }, []);
  return (
    <span ref={box} aria-hidden className="flex h-4 items-center gap-[2px]">
      {[0, 1, 2, 3, 4].map((i) => (
        <span key={i} className="w-[3px] rounded-full bg-success" style={{ height: 3 }} />
      ))}
    </span>
  );
}

function Clock({ since }: { since: number }) {
  const [, again] = useState(0);
  useEffect(() => {
    const t = setInterval(() => again((n) => n + 1), 1000);
    return () => clearInterval(t);
  }, []);
  const s = Math.floor((Date.now() - since) / 1000);
  return (
    // Not read out each second.
    <span aria-hidden className="mr-1 font-mono text-[12px] text-text-3">
      {Math.floor(s / 60)}:{String(s % 60).padStart(2, "0")}
    </span>
  );
}

function useDictation(client: Client, first: DictationNow | null = null) {
  const [now, setNow] = useState(first);
  const look = useCallback(async () => setNow(await client.dictation()), [client]);
  usePoll(look, now?.getting ? 700 : 4000);
  return { now, setNow, look };
}

/** Fetches what it needs, right where it was asked for. */
function Setup({ client, first, onSettings }: { client: Client; first: DictationNow; onSettings: () => void }) {
  const { now: seen, look } = useDictation(client, first);
  const [asked, setAsked] = useState(false);
  const { error, run } = useRequest();
  const now = seen ?? first;
  const base = now.models.find((m) => m.id === "base");
  if (now.ready) return <span>Dictation is ready. Press {shortcut("dictate") ?? "the microphone"} and speak.</span>;
  if (now.install)
    return (
      <span>
        Dictation needs whisper.cpp: <span className="font-mono text-[12px]">{now.install}</span>
      </span>
    );
  const why = error ?? now.failed;
  if (now.getting || (asked && !why))
    return (
      <>
        <PixelGlyph tone="shipping" size={12} />
        <span>Getting what dictation needs</span>
        <span className="font-mono text-[12px] text-text-3">{now.getting ? `${share(now.getting)}%` : ""}</span>
      </>
    );
  return (
    <>
      <span className={cn("min-w-0", why && "text-danger")}>
        {why ?? "Dictation works on this computer alone, and needs a download first."}
      </span>
      <Button variant="ghost" size="sm" onClick={() => (cancel(), onSettings())}>
        Other models
      </Button>
      <Button
        size="sm"
        variant="default"
        onClick={() =>
          void run(async () => {
            setAsked(true);
            await client.dictationGet("base");
            await look();
          })
        }
      >
        <Download /> Get it{base && `, ${megabytes(base.size)}`}
      </Button>
    </>
  );
}

const LANGUAGES =
  "ar bn cs da de el en es fa fi fr gu he hi hu id it ja kn ko ml mr ms nl no pa pl pt ro ru sv sw ta te th tr uk ur vi zh".split(
    " ",
  );
const named = new Intl.DisplayNames([language()], { type: "language" });
const CHOICES = LANGUAGES.map((l) => [l, named.of(l) ?? l] as const).sort((a, b) => a[1].localeCompare(b[1]));

/** The model, the language and words to expect. */
export function DictationSetting({ client }: { client: Client }) {
  const { now, setNow, look } = useDictation(client);
  const [words, setWords] = useState<string | null>(null);
  const [asked, setAsked] = useState<string | null>(null);
  const { busy, error, run } = useRequest();
  // Its download began, or ended before it was seen.
  const there = now?.models.find((m) => m.id === asked)?.there;
  useEffect(() => {
    if (there || now?.failed) setAsked(null);
  }, [there, now?.failed]);
  if (!now) return <PixelGlyph tone="analyzing" size={12} />;
  const choose = (c: { model?: string; language?: string; words?: string }) =>
    void run(async () => setNow({ ...(await client.dictationSet(c)), failed: null }));
  const own = !now.models.some((m) => m.id === now.model);
  return (
    <div className="flex flex-col gap-3">
      {now.install && (
        <p className="text-[12px] text-warning">
          Install whisper.cpp first: <span className="font-mono">{now.install}</span>
        </p>
      )}
      <div role="radiogroup" aria-label="Model">
        {now.models.map((m) => {
          const on = m.there && m.id === now.model;
          return (
            <div key={m.id} className="flex min-h-11 items-center gap-3 border-t border-line">
              <button
                type="button"
                role="radio"
                aria-checked={on}
                disabled={!m.there || busy}
                onClick={() => choose({ model: m.id })}
                className="flex min-w-0 flex-1 items-center gap-3 rounded-[8px] py-1.5 text-left outline-none focus-visible:ring-2 focus-visible:ring-info/60"
              >
                <Check className={cn("size-4 shrink-0", !on && "invisible")} />
                <span className="min-w-0">
                  <span className={cn("block", m.there ? "text-text-1" : "text-text-2")}>{m.name}</span>
                  <span className="block text-[12px] text-text-3">{m.about}</span>
                </span>
              </button>
              {m.there ? (
                <IconButton
                  label={`Delete ${m.name}`}
                  disabled={busy}
                  onClick={() => void run(async () => setNow({ ...(await client.dictationRemove(m.id)), failed: null }))}
                >
                  <Trash2 />
                </IconButton>
              ) : asked === m.id ? (
                <span className="px-2.5 font-mono text-[12px] text-text-3">
                  {now.getting ? `${share(now.getting)}%` : "Starting"}
                </span>
              ) : (
                <Button
                  size="sm"
                  disabled={!!asked || !!now.getting || !!now.install}
                  onClick={() =>
                    void run(async () => {
                      setAsked(m.id);
                      setNow({ ...now, failed: null });
                      await client.dictationGet(m.id);
                      await look();
                    })
                  }
                >
                  <Download /> {megabytes(m.size)}
                </Button>
              )}
            </div>
          );
        })}
        {own && (
          <div className="flex min-h-11 items-center gap-3 border-t border-line">
            <Check className="size-4 shrink-0" />
            <span className="min-w-0 truncate font-mono text-[12px]">{now.model}</span>
          </div>
        )}
      </div>
      {(error ?? now.failed) && (
        <p role="alert" className="text-[12px] text-danger">
          {error ?? now.failed}
        </p>
      )}
      <label className="text-[12px] text-text-2">
        Language
        <select
          value={now.language}
          onChange={(e) => choose({ language: e.target.value })}
          className={cn(selectLook, "mt-1")}
        >
          <option value="auto">As it is spoken</option>
          {CHOICES.map(([l, name]) => (
            <option key={l} value={l}>
              {name}
            </option>
          ))}
        </select>
      </label>
      <Field
        label="Names and terms"
        hint="Written the way you write them here."
        value={words ?? now.words}
        maxLength={500}
        placeholder="Tauri, Dagre, useEffect"
        onChange={(e) => setWords(e.target.value)}
        onBlur={() => {
          if (words !== null && words !== now.words) choose({ words });
          setWords(null);
        }}
        onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
      />
    </div>
  );
}
