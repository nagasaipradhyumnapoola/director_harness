import { expect, it } from "vitest";
import { fileLook, textLook } from "./looks";

it("knows how a file can be shown", () => {
  expect(["a.md", "A.HTML", "x.mmd", "x.csv", "x.tsv", "x.ipynb", "x.svg", "x.ts", "csv"].map(textLook)).toEqual([
    "markdown",
    "web",
    "diagram",
    "table",
    "table",
    "notebook",
    "drawing",
    null,
    "table",
  ]);
  expect(["a.png", "a.PDF", "a.mp3", "a.webm", "a.svg", "a.html", "a.bin"].map((n) => fileLook(n)?.kind)).toEqual([
    "image",
    "pdf",
    "audio",
    "video",
    undefined,
    undefined,
    undefined,
  ]);
});
