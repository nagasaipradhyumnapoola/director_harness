/** Definitions, uses, outlines and JSON schemas in the editor (row O-D02,
 *  ADR-093): `lib/code.ts` finds them, Monaco shows them. */
import type { Found } from "@/lib/api";
import { definition, definitions, mention, parts, related } from "@/lib/code";
import { languageOf, monaco } from "@/lib/monaco";
import { split } from "@/lib/files";

type Model = monaco.editor.ITextModel;
/** What an open file knows of the project it is in. */
export type Around = {
  path: string;
  /** Lines of the project that a pattern matches. */
  search: (pattern: string) => Promise<Found[]>;
  read: (path: string) => Promise<string | null>;
  /** Goes to another file, from this line. */
  open: (path: string, line: number, from: number) => void;
};
const around = new Map<string, Around>();
export function knows(model: Model, a: Around): () => void {
  const key = model.uri.toString();
  around.set(key, a);
  return () => void (around.get(key) === a && around.delete(key));
}

/** Texts of other files, to look into before going there. */
const LOOK = "director-look";
const looks = new Map<string, Model>();
const MOST_LOOKS = 60;
async function lookInto(at: Around, model: Model, path: string): Promise<Model | null> {
  const uri = model.uri.with({ scheme: LOOK, path: `/${path}` });
  const key = uri.toString();
  const text = await at.read(path).catch(() => null);
  if (text === null) return null;
  const old = looks.get(key);
  if (old && !old.isDisposed()) {
    if (old.getValue() !== text) old.setValue(text);
    return old;
  }
  const made = monaco.editor.createModel(text, languageOf(split(path).name), uri);
  looks.set(key, made);
  for (const [k, m] of looks) {
    if (looks.size <= MOST_LOOKS) break;
    if (m.isAttachedToEditor()) continue;
    m.dispose();
    looks.delete(k);
  }
  return made;
}

/** How many files the uses of a name are shown in. */
const MOST_FILES = 30;
async function places(model: Model, at: Around, name: string, found: Found[]): Promise<monaco.languages.Location[]> {
  const files = [...new Set(found.map((f) => f.path))].slice(0, MOST_FILES);
  const models = new Map(
    await Promise.all(files.map(async (f) => [f, f === at.path ? model : await lookInto(at, model, f)] as const)),
  );
  return found.flatMap((f) => {
    const m = models.get(f.path);
    const n = f.line;
    // The file on disk may have other lines than the one being changed.
    if (!m || !n || n > m.getLineCount()) return [];
    const from = m.getLineContent(n).indexOf(name) + 1;
    return from ? [{ uri: m.uri, range: new monaco.Range(n, from, n, from + name.length) }] : [];
  });
}

const CODE = { scheme: "director" };
const SCRIPTS = ["typescript", "javascript"];

/** TypeScript itself knows what a name in one file is: a parameter, or the
 *  nearest of several. Not when that is only where it was imported. */
async function inScript(model: Model, position: monaco.Position): Promise<monaco.languages.Location[]> {
  if (!SCRIPTS.includes(model.getLanguageId())) return [];
  const ask =
    model.getLanguageId() === "typescript" ? monaco.typescript.getTypeScriptWorker : monaco.typescript.getJavaScriptWorker;
  const worker = await (await ask())(model.uri);
  const all = (await worker.getDefinitionAtPosition(model.uri.toString(), model.getOffsetAt(position))) ?? [];
  if (model.isDisposed()) return [];
  return all.flatMap((d: { fileName: string; textSpan: { start: number; length: number } }) => {
    if (d.fileName !== model.uri.toString()) return [];
    const [a, b] = [model.getPositionAt(d.textSpan.start), model.getPositionAt(d.textSpan.start + d.textSpan.length)];
    const line = model.getLineContent(a.lineNumber);
    return /^\s*import\b|\bfrom\s*["']/.test(line) || a.lineNumber === position.lineNumber
      ? []
      : [{ uri: model.uri, range: monaco.Range.fromPositions(a, b) }];
  });
}

for (const d of [monaco.typescript.typescriptDefaults, monaco.typescript.javascriptDefaults])
  d.setModeConfiguration({ ...d.modeConfiguration, definitions: false, references: false });

monaco.languages.registerDefinitionProvider(CODE, {
  async provideDefinition(model, position) {
    const at = around.get(model.uri.toString());
    const name = model.getWordAtPosition(position)?.word;
    if (!at || !name) return [];
    const near = await inScript(model, position).catch(() => []);
    if (near.length) return near;
    const found = definitions(await at.search(definition(name)), name, at.path);
    const best = found.filter((f) => f.path === at.path && f.line !== position.lineNumber);
    return places(model, at, name, best.length ? best : found);
  },
});

monaco.languages.registerReferenceProvider(CODE, {
  async provideReferences(model, position) {
    const at = around.get(model.uri.toString());
    const name = model.getWordAtPosition(position)?.word;
    if (!at || !name) return [];
    const found = await at.search(mention(name));
    return places(model, at, name, found.filter((f) => related(f.path, at.path)));
  },
});

const S = monaco.languages.SymbolKind;
const KINDS: Record<string, monaco.languages.SymbolKind> = {
  struct: S.Struct,
  enum: S.Enum,
  trait: S.Interface,
  interface: S.Interface,
  protocol: S.Interface,
  class: S.Class,
  object: S.Class,
  record: S.Class,
  type: S.Class,
  mod: S.Module,
  module: S.Module,
  namespace: S.Module,
  package: S.Module,
  const: S.Constant,
  static: S.Constant,
  let: S.Variable,
  var: S.Variable,
  val: S.Variable,
};
/** These have an outline of their own. */
const OUTLINED = [...SCRIPTS, "json", "css", "scss", "less", "html", "handlebars", "razor", "markdown", "plaintext"];
monaco.languages.registerDocumentSymbolProvider(
  monaco.languages
    .getLanguages()
    .map((l) => l.id)
    .filter((id) => !OUTLINED.includes(id)),
  {
    displayName: "Director",
    provideDocumentSymbols(model) {
      return parts(model.getValue()).map((p) => {
        const range = new monaco.Range(p.line, 1, p.line, model.getLineMaxColumn(p.line));
        return { name: p.name, detail: p.kind, kind: KINDS[p.kind] ?? S.Function, tags: [], range, selectionRange: range };
      });
    },
  },
);

// Another file is opened where this one is shown.
monaco.editor.registerEditorOpener({
  openCodeEditor(source, resource, where) {
    if (resource.scheme !== LOOK) return false;
    const from = source.getModel();
    // From the small view of the uses, the file itself is its surrounding.
    const at = (from && around.get(from.uri.toString())) ?? [...around.values()].at(-1);
    if (!at) return false;
    const line = !where ? 1 : "lineNumber" in where ? where.lineNumber : where.startLineNumber;
    at.open(resource.path.slice(1), line, source.getPosition()?.lineNumber ?? 1);
    return true;
  },
});

type Schema = { url: string; schema: unknown };
const schemas = new Map<string, Schema[]>();
const json = monaco.json.jsonDefaults;
// Many settings files have them, and their programs allow it.
json.setDiagnosticsOptions({ ...json.diagnosticsOptions, comments: "ignore" });
function tell() {
  const all = new Map<string, { uri: string; schema: unknown; fileMatch: string[] }>();
  for (const [model, list] of schemas)
    list.forEach((s, i) => {
      const one = all.get(s.url) ?? { uri: s.url, schema: s.schema, fileMatch: [] };
      // The others are only what the first refers to.
      if (i === 0) one.fileMatch.push(model);
      all.set(s.url, one);
    });
  json.setDiagnosticsOptions({
    ...json.diagnosticsOptions,
    validate: true,
    enableSchemaRequest: false,
    schemas: [...all.values()],
  });
}
/** Holds a JSON file to these, until the answer is called. */
export function holdTo(model: Model, list: Schema[]): () => void {
  const key = model.uri.toString();
  schemas.set(key, list);
  tell();
  return () => {
    schemas.delete(key);
    tell();
  };
}
