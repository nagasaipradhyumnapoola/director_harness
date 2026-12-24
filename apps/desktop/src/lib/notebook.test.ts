import { expect, it } from "vitest";
import { readNotebook } from "./notebook";

const book = {
  nbformat: 4,
  metadata: { language_info: { name: "python" } },
  cells: [
    { cell_type: "markdown", source: ["# Sales\n", "By month"] },
    {
      cell_type: "code",
      execution_count: 3,
      source: "print(1)",
      outputs: [
        { output_type: "stream", name: "stdout", text: ["10%\r", "100%\n"] },
        { output_type: "stream", name: "stdout", text: "done\n" },
        { output_type: "execute_result", data: { "text/html": "<table></table>", "text/plain": "a b" } },
        { output_type: "display_data", data: { "image/png": "iVBO\nRw0K", "text/plain": "<Figure>" } },
        { output_type: "display_data", data: { "image/png": '"><script>', "text/plain": "words" } },
        { output_type: "error", ename: "E", evalue: "v", traceback: ["\u001b[0;31mE\u001b[0m: v"] },
      ],
    },
    { cell_type: "raw", source: "as it is" },
  ],
};

it("reads the cells of a notebook and what they gave", () => {
  const n = readNotebook(JSON.stringify(book));
  expect(n).toEqual({
    language: "python",
    parts: [
      { kind: "markdown", source: "# Sales\nBy month", count: null, out: [] },
      {
        kind: "code",
        source: "print(1)",
        count: 3,
        out: [
          { kind: "text", text: "100%\ndone\n", bad: false },
          { kind: "html", html: "<table></table>", text: "a b" },
          { kind: "image", url: "data:image/png;base64,iVBORw0K" },
          { kind: "text", text: "words", bad: false },
          { kind: "text", text: "E: v", bad: true },
        ],
      },
      { kind: "raw", source: "as it is", count: null, out: [] },
    ],
  });
});

it("says why a file is not shown as a notebook", () => {
  expect(readNotebook("{")).toHaveProperty("why");
  expect(readNotebook("[]")).toHaveProperty("why");
  expect(readNotebook('{"worksheets":[]}')).toHaveProperty("why");
  expect(readNotebook('{"cells":[null, 3, {"cell_type":"code","outputs":[null]}]}')).toHaveProperty("parts");
});
