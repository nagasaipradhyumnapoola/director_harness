/** Monaco, set up once: its workers, its look, and the formatters of this
 *  computer for the languages it has none for. */
import * as monaco from "monaco-editor";
import EditorWorker from "monaco-editor/editor/editor.worker?worker";
import CssWorker from "monaco-editor/languages/features/css/css.worker?worker";
import HtmlWorker from "monaco-editor/languages/features/html/html.worker?worker";
import JsonWorker from "monaco-editor/languages/features/json/json.worker?worker";
import TsWorker from "monaco-editor/languages/features/typescript/ts.worker?worker";
import type { Buffer } from "@/lib/doc";
import { difference } from "@/lib/doc";

const WORKERS: Record<string, new () => Worker> = {
  css: CssWorker,
  scss: CssWorker,
  less: CssWorker,
  html: HtmlWorker,
  handlebars: HtmlWorker,
  razor: HtmlWorker,
  json: JsonWorker,
  typescript: TsWorker,
  javascript: TsWorker,
};
self.MonacoEnvironment = { getWorker: (_, label) => new (WORKERS[label] ?? EditorWorker)() };

export const THEME = "director";
monaco.editor.defineTheme(THEME, {
  base: "vs-dark",
  inherit: true,
  rules: [
    { token: "comment", foreground: "71717a" },
    { token: "keyword", foreground: "f472b6" },
    { token: "string", foreground: "6ee7b7" },
    { token: "number", foreground: "fbbf24" },
    { token: "type", foreground: "8b9cff" },
  ],
  colors: {
    "editor.background": "#0a0a0b",
    "editor.foreground": "#f4f4f5",
    "editor.lineHighlightBackground": "#17171a",
    "editor.lineHighlightBorder": "#00000000",
    "editor.selectionBackground": "#3b82f659",
    "editorCursor.foreground": "#f4f4f5",
    "editorGutter.background": "#0a0a0b",
    "editorLineNumber.foreground": "#71717a",
    "editorLineNumber.activeForeground": "#a1a1aa",
    "editorWidget.background": "#17171a",
    "editorWidget.border": "#ffffff1a",
    "editorSuggestWidget.background": "#17171a",
    "editorHoverWidget.background": "#17171a",
    "input.background": "#1f1f23",
    "quickInput.background": "#17171a",
    "menu.background": "#17171a",
    "menu.selectionBackground": "#1f1f23",
    "focusBorder": "#3b82f699",
    "scrollbar.shadow": "#00000000",
    "peekView.border": "#ffffff1a",
    "peekViewEditor.background": "#101012",
    "peekViewEditorGutter.background": "#101012",
    "peekViewTitle.background": "#17171a",
    "peekViewTitleLabel.foreground": "#f4f4f5",
    "peekViewTitleDescription.foreground": "#a1a1aa",
    "peekViewResult.background": "#17171a",
    "peekViewResult.fileForeground": "#f4f4f5",
    "peekViewResult.lineForeground": "#a1a1aa",
    "peekViewResult.selectionBackground": "#26262b",
    "peekViewResult.selectionForeground": "#f4f4f5",
    "peekViewResult.matchHighlightBackground": "#3b82f659",
    "peekViewEditor.matchHighlightBackground": "#3b82f659",
    "diffEditor.insertedTextBackground": "#34d39926",
    "diffEditor.removedTextBackground": "#f8717126",
    "diffEditor.insertedLineBackground": "#34d39914",
    "diffEditor.removedLineBackground": "#f8717114",
  },
});

// It sees one file, not the project: an import it cannot find is no mistake.
for (const d of [monaco.typescript.typescriptDefaults, monaco.typescript.javascriptDefaults])
  d.setDiagnosticsOptions({ noSemanticValidation: true, noSuggestionDiagnostics: true });

// Letters are measured when an editor opens, maybe before the font is there.
void document.fonts.ready.then(() => monaco.editor.remeasureFonts());

export const OPTIONS: monaco.editor.IEditorOptions & monaco.editor.IGlobalEditorOptions = {
  theme: THEME,
  fontFamily: '"Geist Mono Variable", ui-monospace, monospace',
  fontSize: 12,
  lineHeight: 20,
  automaticLayout: true,
  minimap: { enabled: false },
  scrollBeyondLastLine: false,
  smoothScrolling: false,
  renderLineHighlight: "line",
  padding: { top: 8, bottom: 8 },
  fixedOverflowWidgets: true,
  stickyScroll: { enabled: false },
  unusualLineTerminators: "off",
  overviewRulerBorder: false,
};

/** Languages formatted by a program on this computer (`files/format`). */
const BY_PROGRAM = ["rust", "go", "python", "c", "cpp", "objective-c", "shell", "hcl", "protobuf", "proto"];
type Ask = (text: string) => Promise<string | null>;
/** How a file's text is formatted, by the address of its model. */
const askers = new Map<string, Ask>();
export const formatWith = (model: monaco.editor.ITextModel, ask: Ask) => void askers.set(model.uri.toString(), ask);
export const formatNoMore = (model: monaco.editor.ITextModel) => void askers.delete(model.uri.toString());
monaco.languages.registerDocumentFormattingEditProvider(BY_PROGRAM, {
  displayName: "This computer",
  async provideDocumentFormattingEdits(model) {
    const text = await askers.get(model.uri.toString())?.(model.getValue());
    // Monaco reduces this to the pieces that differ.
    return text == null ? [] : [{ range: model.getFullModelRange(), text }];
  },
});

/** A model as [`Doc`] sees it. */
export function bufferOf(model: monaco.editor.ITextModel): Buffer {
  return {
    text: () => model.getValue(),
    version: () => model.getAlternativeVersionId(),
    replace(text) {
      const crlf = (text.match(/\r\n/g)?.length ?? 0) * 2 > (text.match(/\r\n|\r|\n/g)?.length ?? 0);
      const eol = crlf ? "\r\n" : "\n";
      if (text.includes("\n") && model.getEOL() !== eol)
        model.pushEOL(crlf ? monaco.editor.EndOfLineSequence.CRLF : monaco.editor.EndOfLineSequence.LF);
      const now = text.replace(/\r\n|\r|\n/g, model.getEOL());
      const d = difference(model.getValue(), now);
      if (!d) return;
      const range = monaco.Range.fromPositions(model.getPositionAt(d.from), model.getPositionAt(d.to));
      model.pushStackElement();
      model.pushEditOperations([], [{ range, text: d.text }], () => null);
      model.pushStackElement();
    },
  };
}

/** The language of a file, by its name. */
export function languageOf(name: string): string {
  const low = name.toLowerCase();
  const all = monaco.languages.getLanguages();
  const whole = all.find((l) => l.filenames?.some((f) => f.toLowerCase() === low));
  const end = all
    .flatMap((l) => (l.extensions ?? []).map((e) => ({ id: l.id, e: e.toLowerCase() })))
    .filter((x) => low.endsWith(x.e))
    .sort((a, b) => b.e.length - a.e.length)[0];
  return whole?.id ?? end?.id ?? (low.endsWith(".toml") || low.endsWith(".lock") ? "ini" : "plaintext");
}

export { monaco };
