import { useEffect, useRef, useState } from "react";
import { type Drawn, diagram, svgUrl } from "@/lib/diagram";
import type { LookProps } from "@/views/text-look";
import { useText } from "@/views/text-look";
import { Picture } from "@/views/picture";
import { sealed } from "@/lib/web";

/** While typing: long enough to not draw every letter. */
const PAUSE = 300;

/** The other views of text that end in something to look at. */
export default function LookPicture(p: LookProps & { kind: "web" | "diagram" | "drawing" }) {
  if (p.kind === "web") return <WebPage {...p} />;
  return p.kind === "diagram" ? <Diagram {...p} /> : <Drawing {...p} />;
}

function Drawing(p: LookProps) {
  return <Picture url={svgUrl(useText(p, PAUSE))} alt={p.name} />;
}

function Diagram(p: LookProps) {
  const text = useText(p, PAUSE);
  const [now, setNow] = useState<Drawn | null>(null);
  const [last, setLast] = useState<string | null>(null);
  useEffect(() => {
    let gone = false;
    void diagram(text).then((d) => {
      if (gone) return;
      setNow(d);
      if ("svg" in d) setLast(d.svg);
    });
    return () => {
      gone = true;
    };
  }, [text]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {now && "why" in now && (
        <div role="alert" className="max-h-24 overflow-auto whitespace-pre-wrap border-b border-line px-3 py-2 font-mono text-[11px] text-warning">
          {now.why}
        </div>
      )}
      {/* While something is wrong with it, the last one that was right. */}
      <div className="min-h-0 flex-1">{last && <Picture dark url={svgUrl(last)} alt={p.name} />}</div>
    </div>
  );
}

/** A web page without its scripts, and without anything from other places. */
function WebPage(p: LookProps) {
  const text = useText(p, PAUSE);
  const [page, setPage] = useState<{ html: string; scripts: boolean; far: number } | null>(null);
  const look = useRef(p);
  look.current = p;
  useEffect(() => {
    let gone = false;
    const { client, project, host, path } = look.current;
    void sealed(text, path, (f) => client.readFile(project, f, host)).then((r) => !gone && setPage(r));
    return () => {
      gone = true;
    };
  }, [text]);
  if (!page) return <div className="min-h-0 flex-1" />;
  const without = [
    page.scripts && "its scripts",
    page.far > 0 && (page.far === 1 ? "1 thing from the web" : `${page.far} things from the web`),
  ].filter(Boolean);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {without.length > 0 && (
        <div role="status" className="border-b border-line px-3 py-1.5 text-[12px] text-text-2">
          Shown without {without.join(" and ")}.
        </div>
      )}
      <iframe title={p.name} sandbox="" srcDoc={page.html} className="min-h-0 w-full flex-1 bg-white" />
    </div>
  );
}
