import { Suspense, lazy, useEffect, useRef, useState } from "react";
import { PixelGlyph } from "@/components/glyph";
import type { Client } from "@/lib/api";
import { sha256 } from "@/lib/doc";
import type { FileLook } from "@/lib/looks";
import { usePoll } from "@/lib/hooks";
import { Picture } from "@/views/picture";

const Pdf = lazy(() => import("@/views/pdf"));

/** How often a file on this computer is looked at, and up to which size: an
 *  agent may draw a picture anew while it is shown. */
const LOOK_MS = 4000;
const LOOK_MAX = 8 * 1024 * 1024;

/** A picture, sound, film or PDF of the project (row O-D04). */
export default function Viewer({
  client,
  project,
  host,
  path,
  name,
  look,
}: {
  client: Client;
  project: string;
  host: string;
  path: string;
  name: string;
  look: FileLook;
}) {
  const [bytes, setBytes] = useState<Uint8Array<ArrayBuffer> | null>(null);
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [tick, setTick] = useState(0);
  const sum = useRef<string | null>(null);
  useEffect(() => {
    let gone = false;
    client.readFile(project, path, host).then(
      async (b) => {
        const s = b.length <= LOOK_MAX ? await sha256(b) : null;
        if (gone) return;
        sum.current = s;
        setBytes(b);
        setError(null);
      },
      (e: Error) => !gone && setError(e.message),
    );
    return () => {
      gone = true;
    };
  }, [client, project, path, host, tick]);
  useEffect(() => {
    if (!bytes || look.kind === "pdf") return;
    const u = URL.createObjectURL(new Blob([bytes], { type: look.type }));
    setUrl(u);
    return () => URL.revokeObjectURL(u);
  }, [bytes, look.kind, look.type]);
  usePoll(
    async () => {
      if (!sum.current) return;
      const now = await client.fileVersion(project, path).catch(() => sum.current);
      if (now !== sum.current) setTick((n) => n + 1);
    },
    LOOK_MS,
    !host,
  );

  const waits = (
    <div className="p-4">
      <PixelGlyph tone="analyzing" size={14} />
    </div>
  );
  if (error)
    return (
      <div role="alert" className="p-4 text-text-2">
        {error}
      </div>
    );
  if (look.kind === "pdf")
    return bytes ? (
      <Suspense fallback={waits}>
        <Pdf key={tick} bytes={bytes} name={name} />
      </Suspense>
    ) : (
      waits
    );
  if (!url) return waits;
  if (look.kind === "image") return <Picture url={url} alt={name} />;
  const failed = () => setError("This file cannot be played here. Download it to open it elsewhere.");
  return (
    <div className="flex h-full items-center justify-center p-4">
      {look.kind === "audio" ? (
        <audio key={url} controls src={url} aria-label={name} onError={failed} className="w-full max-w-[520px]" />
      ) : (
        <video key={url} controls src={url} aria-label={name} onError={failed} className="max-h-full max-w-full rounded-[8px] bg-black" />
      )}
    </div>
  );
}
