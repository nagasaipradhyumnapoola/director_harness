/** A Jupyter notebook (row O-D04), as the file has it. Nothing in it is run
 *  and no HTML in it is used as HTML. */

export type Out =
  | { kind: "text"; text: string; bad: boolean }
  | { kind: "image"; url: string }
  /** `text` says the same without markup. */
  | { kind: "html"; html: string; text: string }
  | { kind: "markdown"; text: string };
export type Part = { kind: "markdown" | "code" | "raw"; source: string; count: number | null; out: Out[] };
export type Notebook = { language: string; parts: Part[] };

type Json = Record<string, unknown>;
const obj = (v: unknown): Json => (v && typeof v === "object" && !Array.isArray(v) ? (v as Json) : {});
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);
/** Text is one string, or a list of its lines. */
const text = (v: unknown): string =>
  typeof v === "string" ? v : list(v).filter((x) => typeof x === "string").join("");

/** Colours and cursor moves of a terminal, which a notebook keeps. */
// oxlint-disable-next-line no-control-regex
const plain = (s: string) => s.replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, "").replace(/^.*\r(?!\n)/gm, "");

const PICTURES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

/** The best of the forms in which one result is kept. */
function shown(data: Json): Out | null {
  for (const type of PICTURES) {
    const b = text(data[type]).replace(/\s/g, "");
    if (b && /^[A-Za-z0-9+/]+=*$/.test(b)) return { kind: "image", url: `data:${type};base64,${b}` };
  }
  const svg = text(data["image/svg+xml"]);
  if (svg) return { kind: "image", url: `data:image/svg+xml,${encodeURIComponent(svg)}` };
  const words = plain(text(data["text/plain"]));
  const html = text(data["text/html"]);
  if (html) return { kind: "html", html, text: words };
  const md = text(data["text/markdown"]);
  if (md) return { kind: "markdown", text: md };
  if (words) return { kind: "text", text: words, bad: false };
  const json = data["application/json"];
  return json === undefined ? null : { kind: "text", text: JSON.stringify(json, null, 2), bad: false };
}

export function readNotebook(source: string): Notebook | { why: string } {
  let all: Json;
  try {
    all = obj(JSON.parse(source));
  } catch (e) {
    return { why: `This notebook cannot be read: ${(e as Error).message}` };
  }
  if (!Array.isArray(all.cells))
    return { why: all.worksheets ? "This notebook is of an old form. Jupyter can convert it." : "This is not a notebook." };
  const meta = obj(all.metadata);
  const language = text(obj(meta.language_info).name) || text(obj(meta.kernelspec).language) || "python";
  const parts = all.cells.map((c): Part => {
    const cell = obj(c);
    const kind = cell.cell_type === "code" || cell.cell_type === "markdown" ? cell.cell_type : "raw";
    const out: Out[] = [];
    for (const o of kind === "code" ? list(cell.outputs) : []) {
      const x = obj(o);
      if (x.output_type === "stream") {
        const bad = x.name === "stderr";
        const last = out.at(-1);
        // One print after the other is one output.
        if (last?.kind === "text" && last.bad === bad) last.text += plain(text(x.text));
        else out.push({ kind: "text", text: plain(text(x.text)), bad });
      } else if (x.output_type === "error") {
        const trace = plain(list(x.traceback).map(text).join("\n"));
        out.push({ kind: "text", text: trace || `${text(x.ename)}: ${text(x.evalue)}`, bad: true });
      } else {
        const s = shown(obj(x.data));
        if (s) out.push(s);
      }
    }
    const count = typeof cell.execution_count === "number" ? cell.execution_count : null;
    return { kind, source: text(cell.source), count, out };
  });
  return { language, parts };
}
