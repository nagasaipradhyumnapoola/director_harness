// What helps to read a chat and to write in it (ADR-102).
import { ChevronDown, ChevronUp, Quote, Volume2, VolumeX, X } from "lucide-react";
import { type RefObject, useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { Button } from "@/components/ui/button";
import { IconButton } from "@/components/ui/tip";
import { speakable, stashed, takeBack } from "@/lib/compose";

/** Beside a passage the user marked in the conversation. */
export function QuoteMarked({ within, onQuote }: { within: RefObject<HTMLElement | null>; onQuote: (text: string) => void }) {
  const [at, setAt] = useState<{ text: string; x: number; y: number } | null>(null);
  useEffect(() => {
    const look = () => {
      const s = window.getSelection();
      const text = s && !s.isCollapsed ? s.toString().trim() : "";
      const box = within.current;
      const inside = (n: Node | null) => !!n && !!box?.contains(n);
      if (!text || !s || !box || !inside(s.anchorNode) || !inside(s.focusNode)) return setAt(null);
      const r = s.getRangeAt(0).getBoundingClientRect();
      const b = box.getBoundingClientRect();
      const y = r.bottom - b.top + 6;
      // Below what was marked, or above when that is out of sight.
      setAt({ text, x: Math.min(Math.max(r.left - b.left, 4), Math.max(4, b.width - 96)), y: y + 34 > b.height ? Math.max(4, r.top - b.top - 36) : y });
    };
    // Not while the button is held: it would jump along.
    const later = () => setTimeout(look);
    const gone = () => window.getSelection()?.isCollapsed && setAt(null);
    document.addEventListener("pointerup", later);
    document.addEventListener("keyup", later);
    document.addEventListener("selectionchange", gone);
    return () => {
      document.removeEventListener("pointerup", later);
      document.removeEventListener("keyup", later);
      document.removeEventListener("selectionchange", gone);
    };
  }, [within]);
  if (!at) return null;
  return (
    <Button
      size="sm"
      className="absolute z-10 shadow-[var(--shadow-float)]"
      style={{ left: at.x, top: at.y }}
      // The passage stays marked until it is taken.
      onPointerDown={(e) => e.preventDefault()}
      onClick={() => {
        onQuote(at.text);
        window.getSelection()?.removeAllRanges();
        setAt(null);
      }}
    >
      <Quote /> Quote
    </Button>
  );
}

/** Looks for words in the conversation. */
export function FindIn({
  found,
  at,
  words,
  onWords,
  onStep,
  onClose,
}: {
  found: number;
  /** Which of them is shown, from 0. */
  at: number;
  words: string;
  onWords: (w: string) => void;
  onStep: (by: 1 | -1) => void;
  onClose: () => void;
}) {
  const box = useRef<HTMLInputElement>(null);
  useEffect(() => box.current?.select(), []);
  return (
    <search className="absolute right-3 top-2 z-10 flex items-center gap-0.5 rounded-[12px] border border-line-strong bg-surface-2 py-1 pl-3 pr-1 shadow-[var(--shadow-float)]">
      <input
        ref={box}
        autoFocus
        value={words}
        aria-label="Find in this chat"
        placeholder="Find in this chat"
        onChange={(e) => onWords(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            onStep(e.shiftKey ? -1 : 1);
          }
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            onClose();
          }
        }}
        className="h-7 w-40 bg-transparent text-[13px] text-text-1 outline-none placeholder:text-text-3"
      />
      <span role="status" className="min-w-12 px-1 text-center text-[11px] text-text-3">
        {words.trim() ? (found ? `${at + 1} of ${found}` : "None") : ""}
      </span>
      <IconButton label="The one before" disabled={!found} onClick={() => onStep(-1)}>
        <ChevronUp />
      </IconButton>
      <IconButton label="The next one" disabled={!found} onClick={() => onStep(1)}>
        <ChevronDown />
      </IconButton>
      <IconButton label="Close" onClick={onClose}>
        <X />
      </IconButton>
    </search>
  );
}

/** Messages the user put aside, in any chat. */
export function Aside({ onTake, onClose }: { onTake: (text: string) => void; onClose: () => void }) {
  const [all, setAll] = useState(() => stashed());
  return (
    <section aria-label="Messages put aside" className="relative mb-1.5 max-h-60 overflow-y-auto rounded-[12px] border border-line bg-surface-2 p-1 pr-8">
      {all.length === 0 && <p className="px-2 py-1.5 text-[12px] text-text-3">Nothing is put aside. Ctrl S does that with what you have typed.</p>}
      {all.map((t) => (
        <div key={t} className="flex items-start gap-1">
          <button
            type="button"
            onClick={() => {
              takeBack(t);
              onTake(t);
            }}
            className="line-clamp-2 min-w-0 flex-1 whitespace-pre-wrap break-words rounded-[8px] px-2 py-1.5 text-left text-[12px] text-text-2 outline-none hover:bg-surface-3 hover:text-text-1 focus-visible:ring-2 focus-visible:ring-info/60"
          >
            {t}
          </button>
          <IconButton
            label="Throw it away"
            className="size-6"
            onClick={() => {
              takeBack(t);
              setAll(stashed());
            }}
          >
            <X />
          </IconButton>
        </div>
      ))}
      <IconButton label="Close" className="absolute right-1 top-1 size-6" onClick={onClose}>
        <X />
      </IconButton>
    </section>
  );
}

/** Voices of this computer. Others send what they read to a service. */
const voices = () =>
  typeof speechSynthesis === "undefined" ? [] : speechSynthesis.getVoices().filter((v) => v.localService);
const onVoices = (f: () => void) => {
  if (typeof speechSynthesis === "undefined") return () => {};
  speechSynthesis.addEventListener("voiceschanged", f);
  return () => speechSynthesis.removeEventListener("voiceschanged", f);
};

/** Reads an answer aloud, or stops. Not there when this computer has no
 *  voice of its own. */
export function Aloud({ text, className }: { text: string; className?: string }) {
  const can = useSyncExternalStore(onVoices, () => voices().length > 0);
  const [reads, setReads] = useState(false);
  const mine = useRef(false);
  const stop = useCallback(() => {
    if (mine.current) speechSynthesis.cancel();
    mine.current = false;
    setReads(false);
  }, []);
  useEffect(() => stop, [stop]);
  if (!can) return null;
  const read = () => {
    speechSynthesis.cancel();
    const u = new SpeechSynthesisUtterance(speakable(text));
    const all = voices();
    const like = (l: string) => all.find((v) => v.lang.toLowerCase().startsWith(l.toLowerCase().split("-")[0]!));
    u.voice = all.find((v) => v.default) ?? like(navigator.language) ?? all[0]!;
    u.lang = u.voice.lang;
    u.onend = u.onerror = () => {
      mine.current = false;
      setReads(false);
    };
    mine.current = true;
    setReads(true);
    speechSynthesis.speak(u);
  };
  return (
    <IconButton label={reads ? "Stop reading" : "Read it aloud"} className={className} aria-pressed={reads} onClick={reads ? stop : read}>
      {reads ? <VolumeX /> : <Volume2 />}
    </IconButton>
  );
}
