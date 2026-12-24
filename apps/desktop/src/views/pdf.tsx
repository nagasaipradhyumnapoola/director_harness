import { Maximize, ZoomIn, ZoomOut } from "lucide-react";
import * as pdfjs from "pdfjs-dist";
import worker from "pdfjs-dist/build/pdf.worker.min.mjs?url";
import { useEffect, useRef, useState } from "react";
import { PixelGlyph } from "@/components/glyph";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { IconButton } from "@/components/ui/tip";

pdfjs.GlobalWorkerOptions.workerSrc = worker;

/** Letters and picture formats that a PDF may use without having them in it.
 *  They are part of the app. */
const PARTS: Record<string, string> = import.meta.glob(
  [
    "/node_modules/pdfjs-dist/cmaps/*.bcmap",
    "/node_modules/pdfjs-dist/standard_fonts/*.{pfb,ttf}",
    "/node_modules/pdfjs-dist/wasm/{jbig2,openjpeg,qcms_bg}.wasm",
  ],
  { query: "?url&no-inline", import: "default", eager: true },
);
const parts = new Map(Object.entries(PARTS).map(([k, url]) => [k.slice(k.lastIndexOf("/") + 1), url]));
class Parts {
  async fetch({ filename }: { filename: string }): Promise<Uint8Array> {
    const url = parts.get(filename);
    const r = url && (await fetch(url));
    if (!r || !r.ok) throw new Error(`The app has no ${filename}.`);
    return new Uint8Array(await r.arrayBuffer());
  }
}

const GAP = 12;
type Size = { w: number; h: number };

/** A PDF, drawn by the app itself: no page of it runs scripts or opens links. */
export default function Pdf({ bytes, name }: { bytes: Uint8Array<ArrayBuffer>; name: string }) {
  const [doc, setDoc] = useState<pdfjs.PDFDocumentProxy | null>(null);
  const [sizes, setSizes] = useState<Size[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [ask, setAsk] = useState<{ wrong: boolean; give: (password: string) => void } | null>(null);
  const [word, setWord] = useState("");
  const [zoom, setZoom] = useState<number | null>(null);
  const [page, setPage] = useState(1);
  const box = useRef<HTMLDivElement>(null);
  const [room, setRoom] = useState(600);

  useEffect(() => {
    let gone = false;
    // The worker takes the bytes away with it: it gets a copy.
    const task = pdfjs.getDocument({
      data: bytes.slice(),
      BinaryDataFactory: Parts,
      useWorkerFetch: false,
      cMapPacked: true,
      enableXfa: false,
    });
    task.onPassword = (give: (p: string) => void, reason: number) =>
      setAsk({ give, wrong: reason === pdfjs.PasswordResponses.INCORRECT_PASSWORD });
    task.promise.then(
      async (d) => {
        const all: Size[] = [];
        for (let i = 1; i <= d.numPages && !gone; i++) {
          // The first pages at once, the rest of a long one as they come.
          const v = (await d.getPage(i)).getViewport({ scale: 1 });
          all.push({ w: v.width, h: v.height });
          if (i === 1 || i === d.numPages || i % 50 === 0) {
            if (gone) return;
            setSizes([...all]);
            setDoc(d);
          }
        }
      },
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
      void task.destroy();
    };
  }, [bytes]);
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const o = new ResizeObserver(() => setRoom(el.clientWidth - 2 * GAP));
    o.observe(el);
    return () => o.disconnect();
  }, [doc]);

  if (error)
    return (
      <div role="alert" className="p-4 text-text-2">
        This PDF cannot be shown: {error}
      </div>
    );
  if (!doc)
    return ask ? (
      <form
        className="flex flex-col gap-2 p-4"
        onSubmit={(e) => {
          e.preventDefault();
          setAsk(null);
          ask.give(word);
          setWord("");
        }}
      >
        <label htmlFor="pdf-word" className="text-text-2">
          {ask.wrong ? "That was not its password. Try again." : "This PDF is locked with a password."}
        </label>
        <div className="flex max-w-80 gap-2">
          <Input id="pdf-word" type="password" autoFocus autoComplete="off" value={word} onChange={(e) => setWord(e.target.value)} />
          <Button type="submit" disabled={!word}>
            Open
          </Button>
        </div>
      </form>
    ) : (
      <div className="p-4">
        <PixelGlyph tone="analyzing" size={14} />
      </div>
    );
  const widest = Math.max(...sizes.map((s) => s.w));
  const scale = zoom ?? Math.min(2, Math.max(0.2, room / widest));
  return (
    <div className="flex h-full min-h-0 flex-col">
      <div
        ref={box}
        tabIndex={0}
        role="document"
        aria-label={name}
        className="min-h-0 flex-1 overflow-auto outline-none [scrollbar-gutter:stable]"
        onScroll={(e) => {
          // The page in the middle of what is seen.
          const mid = e.currentTarget.scrollTop + e.currentTarget.clientHeight / 2;
          let y = GAP;
          let n = 0;
          while (n < sizes.length - 1 && (y += sizes[n]!.h * scale + GAP) < mid) n++;
          setPage(n + 1);
        }}
      >
        <div className="mx-auto flex w-max min-w-full flex-col items-center" style={{ gap: GAP, padding: GAP }}>
          {sizes.map((s, i) => (
            <Sheet key={i} doc={doc} n={i + 1} size={s} scale={scale} root={box} />
          ))}
        </div>
      </div>
      <div className="flex h-9 shrink-0 items-center gap-1 border-t border-line pl-3 pr-1.5 text-[11px] text-text-3">
        <span className="flex-1">
          Page {page} of {doc.numPages}
        </span>
        <IconButton label="Smaller" side="top" disabled={scale <= 0.25} onClick={() => setZoom(Math.max(0.25, scale / 1.25))}>
          <ZoomOut />
        </IconButton>
        <span className="w-10 text-center font-mono">{Math.round(scale * 100)}%</span>
        <IconButton label="Larger" side="top" disabled={scale >= 5} onClick={() => setZoom(Math.min(5, scale * 1.25))}>
          <ZoomIn />
        </IconButton>
        <IconButton label="Fit the window" side="top" disabled={zoom === null} onClick={() => setZoom(null)}>
          <Maximize />
        </IconButton>
      </div>
    </div>
  );
}

/** One page. It is drawn when it comes near, and let go when it is far. */
function Sheet(p: {
  doc: pdfjs.PDFDocumentProxy;
  n: number;
  size: Size;
  scale: number;
  root: React.RefObject<HTMLDivElement | null>;
}) {
  const { doc, n, scale } = p;
  const el = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(false);
  useEffect(() => {
    const o = new IntersectionObserver((e) => setNear(e.at(-1)!.isIntersecting), {
      root: p.root.current,
      rootMargin: "800px 0px",
    });
    o.observe(el.current!);
    return () => o.disconnect();
  }, [p.root]);
  useEffect(() => {
    const host = el.current;
    if (!near || !host) return;
    let gone = false;
    let stop = () => {};
    // The old size stays in sight until the new one is drawn.
    const draw = async () => {
      const page = await doc.getPage(n);
      if (gone) return;
      const viewport = page.getViewport({ scale });
      const sharp = Math.min(3, window.devicePixelRatio || 1);
      const canvas = document.createElement("canvas");
      canvas.width = Math.floor(viewport.width * sharp);
      canvas.height = Math.floor(viewport.height * sharp);
      canvas.className = "block size-full";
      const task = page.render({ canvas, viewport, transform: sharp === 1 ? undefined : [sharp, 0, 0, sharp, 0, 0] });
      stop = () => task.cancel();
      await task.promise;
      const words = document.createElement("div");
      words.className = "pdf-words";
      const layer = new pdfjs.TextLayer({ textContentSource: await page.getTextContent(), container: words, viewport });
      stop = () => layer.cancel();
      await layer.render();
      if (!gone) host.replaceChildren(canvas, words);
    };
    // What was stopped halfway is drawn again when it is wanted.
    const wait = setTimeout(() => void draw().catch(() => {}), 60);
    return () => {
      gone = true;
      clearTimeout(wait);
      stop();
    };
  }, [near, doc, n, scale]);
  useEffect(() => {
    if (!near) el.current?.replaceChildren();
  }, [near]);
  return (
    <div
      ref={el}
      aria-label={`Page ${n}`}
      className="relative shrink-0 bg-white"
      style={
        {
          width: p.size.w * scale,
          height: p.size.h * scale,
          "--total-scale-factor": scale,
        } as React.CSSProperties
      }
    />
  );
}
