/** Finding one's way in code by its text: what a file defines, and where a
 *  name is defined and used in the project. It knows how languages begin a
 *  definition, not what they mean, so it works on every machine and needs no
 *  program of the language there. */

/** Words that a definition begins with, before its name. */
const DEFINES = [
  ..."fn struct enum trait union type const static mod macro_rules!".split(" "),
  ..."class interface namespace function let var".split(" "),
  ..."def func object record module protocol extension package val".split(" "),
];
/** Words that may stand between those and the name. */
const BETWEEN = "mut fn class enum struct object interface function".split(" ");
const escaped = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
const oneOf = (words: string[]) => words.map(escaped).join("|");
const BEGIN = `(?:${oneOf(DEFINES)})\\s*\\*?\\s+(?:(?:${oneOf(BETWEEN)})\\s+)*`;
/** A method of Go says what it is of first. */
const OF = "(?:\\([^)]*\\)\\s*)?";
/** Before a method that has no word of its own. */
const SHOWN = "(?:(?:public|private|protected|internal|static|async|override|final|abstract|virtual|export|default|get|set)\\s+)*";

/** Where `name` is defined, as a pattern for a search of the project. */
export function definition(name: string): string {
  const n = escaped(name);
  return `(^|[^\\w.])${BEGIN}${OF}${n}\\b|^\\s*${SHOWN}(?:[\\w<>\\[\\],:*&]+\\s+)?${n}\\s*\\([^;=]*\\{\\s*$|^\\s*(?:export\\s+)?${n}\\s*\\(\\)\\s*\\{`;
}
/** Wherever `name` is, as a whole word. */
export const mention = (name: string) => `(^|[^\\w$])${escaped(name)}($|[^\\w$])`;

/** Languages that share their names, by the ends of their files. */
const TOGETHER = [
  "ts tsx js jsx mjs cjs mts cts vue svelte".split(" "),
  "c h cc cpp cxx hpp hh hxx m mm".split(" "),
  "java kt kts scala groovy".split(" "),
  "py pyi".split(" "),
  "cs vb".split(" "),
];
const end = (path: string) => /\.([^./]+)$/.exec(path)?.[1]?.toLowerCase() ?? "";
/** Whether what one file defines can be meant in the other. */
export function related(a: string, b: string): boolean {
  const [x, y] = [end(a), end(b)];
  return x === y || TOGETHER.some((t) => t.includes(x) && t.includes(y));
}

type Line = { path: string; line?: number; text?: string };
/** The lines that do define `name`: a search ignores case, and a name does
 *  not. Those of `from` come first, then the nearest. */
export function definitions<T extends Line>(found: T[], name: string, from: string): T[] {
  const is = new RegExp(definition(name));
  const near = (p: string) => {
    const [a, b] = [from.split("/"), p.split("/")];
    let same = 0;
    while (same < a.length && a[same] === b[same]) same++;
    return p === from ? Infinity : same;
  };
  return found
    .filter((f) => f.line !== undefined && related(f.path, from) && is.test(f.text ?? ""))
    .sort((a, b) => near(b.path) - near(a.path));
}

export type Part = { name: string; kind: string; line: number; deep: number };
const PART = new RegExp(`^(\\s*)(?:(?:pub(?:\\([^)]*\\))?|export|default|declare|abstract|async|unsafe|public|private|protected|internal|static|final|override|open|data|sealed|local)\\s+)*(${oneOf(DEFINES)})\\s*\\*?\\s+(?:(?:mut|fn|class|enum|struct|object|function)\\s+)*${OF}([\\w$]+[!?]?)`);
const SHELL = /^(\s*)(?:function\s+)?([\w-]+)\s*\(\)\s*\{/;

/** What a file defines, in order. Values count only at its left edge. */
export function parts(text: string): Part[] {
  const out: Part[] = [];
  text.split(/\r\n|\r|\n/).forEach((l, i) => {
    const m = PART.exec(l);
    const [deep, kind, name] = m ? [m[1]!.length, m[2]!, m[3]!] : [0, "function", SHELL.exec(l)?.[2]];
    if (!name) return;
    if (deep > 0 && /^(let|var|val|const|static)$/.test(kind)) return;
    out.push({ name, kind, line: i + 1, deep });
  });
  return out;
}

/** What a JSON file says its schema is. */
export function schemaOf(text: string): string | null {
  const m = /^\s*(?:(?:\/\/[^\n]*\n|\/\*[\s\S]*?\*\/)\s*)*\{[\s\S]{0,2000}?"\$schema"\s*:\s*"([^"\\]+)"/.exec(text);
  return m?.[1] ?? null;
}

/** Places one was at, for going back and forward. */
export class Trail<T> {
  private past: T[] = [];
  private next: T[] = [];
  constructor(private readonly most = 50) {}
  /** Leaves `from` for somewhere new. */
  leave(from: T) {
    this.past.push(from);
    if (this.past.length > this.most) this.past.shift();
    this.next = [];
  }
  back(from: T): T | undefined {
    const to = this.past.pop();
    if (to !== undefined) this.next.push(from);
    return to;
  }
  forward(from: T): T | undefined {
    const to = this.next.pop();
    if (to !== undefined) this.past.push(from);
    return to;
  }
  get can() {
    return { back: this.past.length > 0, forward: this.next.length > 0 };
  }
}
