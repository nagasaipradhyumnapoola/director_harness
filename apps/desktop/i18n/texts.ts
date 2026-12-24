// Finds the texts of the interface in its source (row O-J13). The source is
// written in English as it is shown; the build looks each text up in the
// catalogues and leaves alone what they do not have.
import ts from "typescript";

export type Text = {
  /** What is translated, with {0}, {1} for what is put into it. */
  key: string;
  start: number;
  end: number;
  /** Between two tags, where the parts may be elements. */
  jsx: boolean;
  /** Where the parts are in the source. */
  parts: [number, number][];
  /** Whether it can only be text for people. */
  sure: boolean;
};

const LETTERS = /\p{L}{2,}/u;
/** Addresses, colours and styles, wherever they stand. */
const CODE = /^(https?:|#[\da-f]{6}$|<!doctype|default-src |radial-gradient|\d+px |"Segoe UI")|\brounded-(\[|full)|\bsize-full\b|\bmd-code\b/i;
/** Attributes that are never read by people. */
const DUMB = new Set([
  "className", "id", "type", "role", "href", "src", "key", "name", "value", "variant", "size", "side", "align", "tone",
  "htmlFor", "autoComplete", "inputMode", "rel", "target", "data-tile", "d", "viewBox", "fill", "stroke", "accept", "sandbox", "allow",
  "style",
]);
/** Properties that hold no text. */
const NOT_TEXT = new Set([
  "className", "words", "id", "type", "kind", "animation", "background", "boxShadow", "gridTemplateColumns", "gridTemplateRows",
  "timeZone", "fontFamily", "transform", "mask", "maskImage", "font", "height", "width",
]);
/** Attributes that people read. */
const READ = new Set(["label", "title", "placeholder", "aria-label", "alt", "hint", "about", "description", "aria-description"]);
/** Properties that hold what is shown. */
const SAID = new Set(["verb", "label", "word", "text", "hint", "about", "said", "line1", "line2"]);

/** The text between tags as React shows it. */
function shown(raw: string): string {
  if (!raw.includes("\n")) return entities(raw);
  const lines = raw.split(/\r?\n/);
  const last = lines.length - 1;
  return entities(
    lines
      .map((l, i) => (i === 0 ? l.trimEnd() : i === last ? l.trimStart() : l.trim()))
      .filter((l) => l !== "")
      .join(" "),
  );
}
const NAMED: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'", nbsp: "\u00a0" };
const entities = (s: string) =>
  s.replace(/&(\w+);/g, (all, n: string) => {
    if (!(n in NAMED)) throw new Error(`${all} is not known to i18n/texts.ts`);
    return NAMED[n]!;
  });

const isString = (n: ts.Node): n is ts.StringLiteral | ts.NoSubstitutionTemplateLiteral =>
  ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n);

/** Whether a string where it stands may be shown to someone. */
function mayShow(n: ts.Node): boolean {
  for (let at: ts.Node = n, up = n.parent; up; at = up, up = up.parent) {
    if (ts.isImportDeclaration(up) || ts.isExportDeclaration(up) || ts.isTypeNode(up)) return false;
    if (ts.isPropertyAssignment(up) && up.name === at) return false;
    if (ts.isElementAccessExpression(up) && up.argumentExpression === at) return false;
    // "a b c".split(" ")
    if (ts.isPropertyAccessExpression(up) && at === n) return false;
    if (ts.isCaseClause(up) && up.expression === at) return false;
    if (ts.isBinaryExpression(up)) {
      const op = up.operatorToken.kind;
      if (
        op === ts.SyntaxKind.EqualsEqualsEqualsToken ||
        op === ts.SyntaxKind.ExclamationEqualsEqualsToken ||
        op === ts.SyntaxKind.InKeyword
      )
        return false;
    }
    if (ts.isJsxAttribute(up)) return !DUMB.has(up.name.getText()) && !up.name.getText().startsWith("data-");
    if (ts.isPropertyAssignment(up) && NOT_TEXT.has(up.name.getText())) return false;
    if (ts.isCallExpression(up) && at !== up.expression) {
      const f = up.expression.getText();
      if (/^(cn|cva|import|fetch|require|console\.\w+|expect|it|URL|RegExp|matchMedia|askApp|tell|invoke)$/.test(f)) return false;
      if (/\.(includes|indexOf|startsWith|endsWith|split|getItem|setItem|removeItem|querySelector|querySelectorAll|closest|matches|addEventListener|removeEventListener|getAttribute|setAttribute|call|get|has|replace|replaceAll|createElement|execCommand|getData|setData|listen|set|delete|getContext|normalize|getModifierState|colorize|parseFromString)$/.test(f))
        return false;
    }
    if (ts.isNewExpression(up) && up.expression.getText() !== "Error" && at !== up.expression) return false;
    if (ts.isStatement(up) || ts.isFunctionLike(up) || ts.isJsxElement(up) || ts.isJsxFragment(up)) return true;
  }
  return true;
}

/** A word in small letters is a name in the program, unless it stands where
 *  things are shown: between tags, in a text, or as a label. */
function inPlaceOfText(n: ts.Node): boolean {
  // names.join(" and ")
  if (ts.isCallExpression(n.parent) && /\.join$/.test(n.parent.expression.getText())) return true;
  for (let at: ts.Node = n, up = n.parent; up; at = up, up = up.parent) {
    if (ts.isJsxExpression(up)) return ts.isJsxElement(up.parent) || ts.isJsxFragment(up.parent) || (ts.isJsxAttribute(up.parent) && READ.has(up.parent.name.getText()));
    if (ts.isJsxAttribute(up)) return READ.has(up.name.getText());
    if (ts.isPropertyAssignment(up)) return SAID.has(up.name.getText());
    const through =
      (ts.isConditionalExpression(up) && up.condition !== at) ||
      ts.isBinaryExpression(up) ||
      ts.isParenthesizedExpression(up) ||
      ts.isTemplateSpan(up) ||
      ts.isTemplateExpression(up);
    if (!through) return false;
  }
  return false;
}

/** A word before a text tells two meanings apart: `\/* state *\/ "Open"`. */
function meaning(source: string, n: ts.Node): string {
  const from = n.getFullStart();
  const c = (ts.getLeadingCommentRanges(source, from) ?? ts.getTrailingCommentRanges(source, from))?.at(-1);
  const said = c && /^\/\*\s*as (\w+)\s*\*\/$/.exec(source.slice(c.pos, c.end));
  return said ? `|${said[1]}` : "";
}

export function textsOf(file: string, source: string): Text[] {
  const tree = ts.createSourceFile(file, source, ts.ScriptTarget.ES2022, true, file.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const found: Text[] = [];

  /** The texts among what is between two tags. */
  const between = (children: readonly ts.JsxChild[]) => {
    type Bit = { node: ts.JsxChild; text: string | null };
    const bits: Bit[] = [];
    for (const node of children) {
      if (ts.isJsxText(node)) {
        const text = shown(node.getFullText());
        if (text) bits.push({ node, text });
      } else if (ts.isJsxExpression(node)) {
        if (!node.expression) continue;
        // {" "} is a part of the text around it.
        bits.push({ node, text: isString(node.expression) && !node.expression.text.trim() ? node.expression.text : null });
      } else bits.push({ node, text: null });
    }
    const said = (b: Bit) => b.text !== null && LETTERS.test(b.text);
    if (!bits.some(said)) return;
    // From the first to the last with a letter: "A {0} is under way".
    const letter = (b: Bit) => b.text !== null && /\p{L}/u.test(b.text);
    const first = bits.findIndex(letter);
    const last = bits.findLastIndex(letter);
    const parts: [number, number][] = [];
    let key = "";
    for (const b of bits.slice(first, last + 1)) {
      if (b.text !== null) key += b.text;
      else {
        const n = b.node;
        const inner = ts.isJsxExpression(n) && n.expression ? n.expression : n;
        key += `{${parts.length}}`;
        parts.push([inner.getStart(), inner.getEnd()]);
      }
    }
    const start = bits[first]!.node.getFullStart();
    found.push({ key, start, end: bits[last]!.node.getEnd(), jsx: true, parts, sure: true });
  };

  const see = (n: ts.Node) => {
    if (ts.isJsxElement(n) || ts.isJsxFragment(n)) between(n.children);
    else if (isString(n)) {
      if (LETTERS.test(n.text) && !CODE.test(n.text) && mayShow(n)) {
        const attribute = ts.isJsxAttribute(n.parent) ? n.parent.name.getText() : "";
        const word = !/[\p{L}\d] \p{L}/u.test(n.text) && !/^\P{L}*\p{Lu}/u.test(n.text);
        found.push({
          key: n.text + meaning(source, n),
          start: n.getStart(),
          end: n.getEnd(),
          jsx: false,
          parts: [],
          sure: READ.has(attribute) || !word || inPlaceOfText(n),
        });
      }
    } else if (ts.isTemplateExpression(n) && !ts.isTaggedTemplateExpression(n.parent) && mayShow(n)) {
      const all = [n.head.text, ...n.templateSpans.map((s) => s.literal.text)];
      if (LETTERS.test(all.join(" ")) && !CODE.test(all[0]!)) {
        const key = n.head.text + n.templateSpans.map((s, i) => `{${i}}${s.literal.text}`).join("");
        const parts = n.templateSpans.map((s): [number, number] => [s.expression.getStart(), s.expression.getEnd()]);
        found.push({ key, start: n.getStart(), end: n.getEnd(), jsx: false, parts, sure: / \p{L}{2,}|\p{L}{2,} /u.test(all.join("")) || inPlaceOfText(n) });
      }
    }
    ts.forEachChild(n, see);
  };
  see(tree);
  return found.sort((a, b) => a.start - b.start || b.end - a.end);
}

/** What the program compares with: none of it may be translated. */
export function compared(file: string, source: string): Set<string> {
  const tree = ts.createSourceFile(file, source, ts.ScriptTarget.ES2022, true, file.endsWith("x") ? ts.ScriptKind.TSX : ts.ScriptKind.TS);
  const out = new Set<string>();
  const see = (n: ts.Node) => {
    if (isString(n)) {
      const up = n.parent;
      const op = ts.isBinaryExpression(up) ? up.operatorToken.kind : null;
      if (op === ts.SyntaxKind.EqualsEqualsEqualsToken || op === ts.SyntaxKind.ExclamationEqualsEqualsToken || ts.isCaseClause(up)) out.add(n.text);
      if (ts.isCallExpression(up) && /\.(includes|indexOf|has|startsWith|endsWith)$/.test(up.expression.getText())) out.add(n.text);
      if (ts.isArrayLiteralExpression(up) && ts.isPropertyAccessExpression(up.parent) && /^(includes|indexOf)$/.test(up.parent.name.text)) out.add(n.text);
    }
    ts.forEachChild(n, see);
  };
  see(tree);
  return out;
}

/** The source with each text that `has` says is known looked up when it is
 *  shown. Lines stay where they are. */
export function wrapped(file: string, source: string, has: (key: string) => boolean): string | null {
  const known = textsOf(file, source).filter((t) => t.sure && has(t.key.trim()));
  if (!known.length) return null;
  let next = 0;
  const upTo = (from: number, to: number): string => {
    let out = "";
    let at = from;
    while (next < known.length && known[next]!.start < to) {
      const t = known[next++]!;
      out += source.slice(at, t.start) + one(t);
      at = t.end;
    }
    return out + source.slice(at, to);
  };
  const one = (t: Text): string => {
    const lead = t.key.length - t.key.trimStart().length;
    const trail = t.key.length - t.key.trimEnd().length;
    const parts = t.parts.map(([a, b]) => upTo(a, b));
    const key = JSON.stringify(t.key.trim());
    const lines = source.slice(t.start, t.end).split("\n").length - 1 - parts.join("").split("\n").length + 1;
    const fill = "\n".repeat(Math.max(0, lines));
    const space = (n: number, s: string) => (n && t.jsx ? `{${JSON.stringify(s)}}` : "");
    if (t.jsx)
      return `${space(lead, t.key.slice(0, lead))}{__tx(${key}${parts.length ? `, [${parts.join(", ")}]` : ""}${fill})}${space(trail, t.key.slice(t.key.length - trail))}`;
    // A string between spaces keeps them.
    const call = `__t(${key}${parts.length ? `, [${parts.join(", ")}]` : ""}${fill})`;
    const whole = lead || trail ? `(${JSON.stringify(t.key.slice(0, lead))} + ${call} + ${JSON.stringify(t.key.slice(t.key.length - trail))})` : call;
    // <a title="x"> has no braces around it.
    return attribute(t.start) ? `{${whole}}` : whole;
  };
  const attribute = (start: number) => source[start - 1] === "=";
  const body = upTo(0, source.length);
  return `import { t as __t, tx as __tx } from "@/lib/language";${body}`;
}
