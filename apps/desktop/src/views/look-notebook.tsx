import { useEffect, useMemo, useState } from "react";
import { Markdown } from "@/components/markdown";
import { monaco } from "@/lib/monaco";
import { type Out, type Part, readNotebook } from "@/lib/notebook";
import { cn } from "@/lib/utils";
import { type LookProps, useText } from "@/views/text-look";

/** A Jupyter notebook to read. It is changed in its text view: running it is
 *  the matter of Jupyter. */
export default function LookNotebook(p: LookProps) {
  const text = useText(p, 300);
  const book = useMemo(() => readNotebook(text), [text]);
  if ("why" in book)
    return (
      <div role="alert" className="min-h-0 flex-1 p-4 text-text-2">
        {book.why}
      </div>
    );
  if (!book.parts.length) return <div className="min-h-0 flex-1 p-4 text-text-3">This notebook is empty.</div>;
  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto grid max-w-[860px] gap-4 px-6 py-5">
        {book.parts.map((c, i) => (
          <Cell key={i} cell={c} language={book.language} />
        ))}
      </div>
    </div>
  );
}

function Cell({ cell, language }: { cell: Part; language: string }) {
  if (cell.kind === "markdown") return <Markdown text={cell.source} />;
  return (
    <section aria-label={cell.count === null ? "Code" : `Code, run ${cell.count}`} className="min-w-0">
      <div className="flex min-w-0 rounded-card border border-line bg-surface-1">
        {cell.kind === "code" && (
          <span className="w-10 shrink-0 select-none pt-2.5 text-right font-mono text-[11px] text-text-3">
            {cell.count ?? ""}
          </span>
        )}
        <Code text={cell.source} language={cell.kind === "code" ? language : "plaintext"} />
      </div>
      {cell.out.map((o, i) => (
        <div key={i} className="mt-2 max-h-[480px] overflow-auto pl-10">
          <Output out={o} />
        </div>
      ))}
    </section>
  );
}

function Output({ out }: { out: Out }) {
  if (out.kind === "image")
    return <img src={out.url} alt="Output" className="max-w-full rounded-[8px] bg-white" />;
  if (out.kind === "markdown") return <Markdown text={out.text} />;
  if (out.kind === "html") return <Html html={out.html} text={out.text} />;
  return (
    <pre className={cn("whitespace-pre-wrap font-mono text-[12px] leading-[1.6]", out.bad ? "text-danger" : "text-text-2")}>
      {out.text}
    </pre>
  );
}

/** Tables are what most HTML in notebooks is. Their words are taken out of
 *  it; other HTML is shown as the words that came with it. */
function Html({ html, text }: { html: string; text: string }) {
  const rows = useMemo(() => {
    const table = new DOMParser().parseFromString(html, "text/html").querySelector("table");
    return [...(table?.rows ?? [])].slice(0, 500).map((r) =>
      [...r.cells].map((c) => ({ head: c.tagName === "TH", text: c.textContent?.trim() ?? "", span: c.colSpan })),
    );
  }, [html]);
  if (!rows.length) return <Output out={{ kind: "text", text: text || "This output is HTML, which is not shown.", bad: false }} />;
  return (
    <table className="border-collapse text-[12px]">
      <tbody>
        {rows.map((r, i) => (
          <tr key={i} className="border-b border-line">
            {r.map((c, j) =>
              c.head ? (
                <th key={j} colSpan={c.span} className="px-3 py-1 text-right font-medium text-text-1">
                  {c.text}
                </th>
              ) : (
                <td key={j} colSpan={c.span} className="px-3 py-1 text-right font-mono text-text-2">
                  {c.text}
                </td>
              ),
            )}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

type Piece = { look: string; text: string };
/** The editor's own colours for a piece of code. It gives HTML: only the
 *  names of its classes and its words are taken from it. */
async function coloured(text: string, language: string): Promise<Piece[]> {
  const doc = new DOMParser().parseFromString(await monaco.editor.colorize(text, language, { tabSize: 4 }), "text/html");
  return [...doc.querySelectorAll("br, span[class]")].map((e) =>
    e.tagName === "BR"
      ? { look: "", text: "\n" }
      : { look: e.className, text: (e.textContent ?? "").replace(/\u00a0/g, " ") },
  );
}

function Code({ text, language }: { text: string; language: string }) {
  const [pieces, setPieces] = useState<Piece[] | null>(null);
  useEffect(() => {
    let gone = false;
    setPieces(null);
    coloured(text, language).then(
      (h) => !gone && setPieces(h),
      () => {},
    );
    return () => {
      gone = true;
    };
  }, [text, language]);
  return (
    <pre className="min-w-0 flex-1 overflow-x-auto whitespace-pre px-4 py-2.5 font-mono text-[12px] leading-[1.6] text-text-1">
      {pieces?.map((x, i) => (
        <span key={i} className={x.look}>
          {x.text}
        </span>
      )) ?? text}
    </pre>
  );
}
