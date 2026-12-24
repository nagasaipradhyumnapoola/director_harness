import { diagram, svgUrl } from "./diagram";
import { sealed } from "./web";

/** What an agent draws in an answer (row O-A14). A diagram and a drawing are
 *  shown as images, where a browser runs nothing and loads nothing; a page
 *  is shown in a frame that may do neither. */
export type Visual = "mermaid" | "svg" | "html";

/** Longer ones are read, not drawn. */
const LONGEST = 300_000;
const KEPT = 40;

export function visualOf(info: string, source: string): Visual | null {
  const name = /^[\w-]+/.exec(info.trim())?.[0].toLowerCase() ?? "";
  if (!source.trim() || source.length > LONGEST) return null;
  if (name === "mermaid" || name === "html") return name;
  // Some call it XML.
  if ((name === "svg" || name === "xml") && /^\s*(?:<\?xml[^>]*\?>\s*)?<svg[\s>]/i.test(source)) return "svg";
  return null;
}

/** Whether a text ends inside a block of code, as while it is written. */
export function isOpen(text: string): boolean {
  let fence = "";
  for (const line of text.split("\n")) {
    const m = /^[ >]*(?:[-*+] +|\d+[.)] +)*(`{3,}|~{3,})(.*)$/.exec(line);
    if (!m) continue;
    const [, mark, rest] = m as unknown as [string, string, string];
    if (!fence) {
      if (mark[0] === "~" || !rest.includes("`")) fence = mark;
    } else if (mark[0] === fence[0] && mark.length >= fence.length && !rest.trim()) fence = "";
  }
  return !!fence;
}

/** An SVG as the address of an image. Alone, it has to say what it is. */
export const drawing = (source: string) =>
  svgUrl(/<svg[^>]*\sxmlns=/i.test(source) ? source : source.replace(/<svg/i, '<svg xmlns="http://www.w3.org/2000/svg"'));

export type Shown = { image: string; width?: number } | { page: string } | { why: string };

const known = new Map<string, Shown>();
const key = (what: Visual, source: string) => `${what}\n${source}`;
/** The same as before, at once: an answer is made anew with every word. */
export const drawnBefore = (what: Visual, source: string) => known.get(key(what, source));

export async function draw(what: Visual, source: string): Promise<Shown> {
  let shown: Shown;
  if (what === "svg") shown = { image: drawing(source) };
  else if (what === "html") {
    const none = () => Promise.reject(new Error("not a file of the project"));
    shown = { page: (await sealed(source, "", none)).html };
  } else {
    const d = await diagram(source);
    shown = "svg" in d ? { image: svgUrl(d.svg), width: d.width } : d;
  }
  for (const old of known.keys()) {
    if (known.size < KEPT) break;
    known.delete(old);
  }
  known.set(key(what, source), shown);
  return shown;
}
