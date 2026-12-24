import { isMarkdown } from "./markdown";
import { preview } from "./review";

/** What a file can be shown as, besides its text (row O-D04). */
export type TextLook = "markdown" | "web" | "diagram" | "table" | "notebook" | "drawing";
export type FileLook = { kind: "image" | "audio" | "video" | "pdf"; type: string };

/** How each is called where the user chooses between it and the text. */
export const LOOKS: Record<TextLook, string> = {
  markdown: "Page",
  web: "Page",
  diagram: "Diagram",
  table: "Table",
  notebook: "Notebook",
  drawing: "Picture",
};

const end = (name: string) => name.slice(name.lastIndexOf(".") + 1).toLowerCase();

/** The other view of a file of text. */
export function textLook(name: string): TextLook | null {
  if (isMarkdown(name)) return "markdown";
  switch (end(name)) {
    case "html":
    case "htm":
      return "web";
    case "mmd":
    case "mermaid":
      return "diagram";
    case "csv":
    case "tsv":
    case "tab":
      return "table";
    case "ipynb":
      return "notebook";
    case "svg":
      return "drawing";
    default:
      return null;
  }
}

const MEDIA: Record<string, FileLook> = {
  pdf: { kind: "pdf", type: "application/pdf" },
  mp3: { kind: "audio", type: "audio/mpeg" },
  wav: { kind: "audio", type: "audio/wav" },
  ogg: { kind: "audio", type: "audio/ogg" },
  oga: { kind: "audio", type: "audio/ogg" },
  opus: { kind: "audio", type: "audio/ogg" },
  flac: { kind: "audio", type: "audio/flac" },
  m4a: { kind: "audio", type: "audio/mp4" },
  aac: { kind: "audio", type: "audio/aac" },
  mp4: { kind: "video", type: "video/mp4" },
  m4v: { kind: "video", type: "video/mp4" },
  mov: { kind: "video", type: "video/quicktime" },
  webm: { kind: "video", type: "video/webm" },
  ogv: { kind: "video", type: "video/ogg" },
};

/** A file that is not text, and can be shown. */
export function fileLook(name: string): FileLook | null {
  const own = MEDIA[end(name)];
  if (own) return own;
  const p = preview(name);
  return p?.kind === "image" && end(name) !== "svg" ? p : null;
}

/** The largest file of a kind that is shown: all of it is held in memory. */
export const most = (l: FileLook | null) =>
  (l === null ? 8 : l.kind === "image" || l.kind === "pdf" ? 64 : 256) * 1024 * 1024;
