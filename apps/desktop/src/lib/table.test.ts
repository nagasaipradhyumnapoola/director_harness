import { describe, expect, it } from "vitest";
import {
  addColumn,
  addRow,
  copyCells,
  cutOf,
  pasteCells,
  readTable,
  removeColumns,
  removeRows,
  setCells,
} from "./table";

const odd = 'name, price ,"note"\r\n"Tea, green",3,"says ""hi"""\r\nshort\r\n"two\nlines",,x\r\n';
const values = (text: string, name?: string) => readTable(text, name).rows.map((r) => r.map((c) => c.value));

describe("a table", () => {
  it("is read with its quotes, commas and lines inside cells", () => {
    expect(values(odd)).toEqual([
      ["name", " price ", "note"],
      ["Tea, green", "3", 'says "hi"'],
      ["short"],
      ["two\nlines", "", "x"],
    ]);
    expect(values("")).toEqual([[""]]);
    expect(values("a\n\nb")).toEqual([["a"], [""], ["b"]]);
    expect(values('a,"never closed\nb')).toEqual([["a", "never closed\nb"]]);
    expect(values('"a"b,c')).toEqual([["ab", "c"]]);
  });

  it("knows what divides its columns", () => {
    expect(cutOf("a;b;c\n1,5;2;3\n", "x.csv")).toBe(";");
    expect(cutOf('"a,b,c"\t1\n', "x.csv")).toBe("\t");
    expect(cutOf("a,b\n", "x.tsv")).toBe("\t");
    expect(cutOf("one\ntwo\n", "x.csv")).toBe(",");
  });

  it("changes one cell and nothing beside it", () => {
    const t = readTable(odd);
    expect(setCells(t, [{ row: 1, col: 1, value: "4" }])).toBe(odd.replace(",3,", ",4,"));
    // What was in quotes stays in quotes; what needs them gets them.
    expect(setCells(t, [{ row: 0, col: 2, value: "memo" }])).toBe(odd.replace('"note"', '"memo"'));
    expect(setCells(t, [{ row: 1, col: 1, value: 'a,"b"' }])).toBe(odd.replace(",3,", ',"a,""b""",'));
    expect(setCells(t, [{ row: 1, col: 1, value: "3" }])).toBe(odd);
  });

  it("writes any text so that it is read back", () => {
    for (const v of ['"', "a\nb", "a\r\nb", ",", "", " x ", '""', "é\t|;"]) {
      const text = setCells(readTable("a,b,c\n1,2,3\n"), [{ row: 1, col: 1, value: v }]);
      expect(values(text)).toEqual([
        ["a", "b", "c"],
        ["1", v, "3"],
      ]);
    }
  });

  it("grows for what is written outside it, and only then", () => {
    const t = readTable(odd);
    expect(setCells(t, [{ row: 2, col: 2, value: "" }])).toBe(odd);
    expect(setCells(t, [{ row: 2, col: 2, value: "z" }])).toBe(odd.replace("short\r\n", "short,,z\r\n"));
    expect(setCells(readTable("a,b"), [{ row: 2, col: 0, value: "x" }])).toBe("a,b\n,\nx,");
    expect(setCells(readTable(""), [{ row: 0, col: 1, value: "x" }])).toBe(",x\n");
  });

  it("gains and loses rows and columns", () => {
    const t = readTable("a,b\n1,2\n3,4\n");
    expect(addRow(t, 1)).toBe("a,b\n,\n1,2\n3,4\n");
    expect(addRow(t, 3)).toBe("a,b\n1,2\n3,4\n,\n");
    expect(removeRows(t, 0, 0)).toBe("1,2\n3,4\n");
    expect(removeRows(t, 1, 2)).toBe("a,b\n");
    expect(removeRows(readTable("a,b\n1,2"), 1, 1)).toBe("a,b");
    expect(removeRows(t, 0, 2)).toBe("");
    expect(addColumn(t, 0)).toBe(",a,b\n,1,2\n,3,4\n");
    expect(addColumn(t, 2)).toBe("a,b,\n1,2,\n3,4,\n");
    expect(removeColumns(t, 0, 0)).toBe("b\n2\n4\n");
    expect(removeColumns(t, 1, 1)).toBe("a\n1\n3\n");
    expect(removeColumns(readTable("a,b,c\n1\n"), 1, 2)).toBe("a\n1\n");
  });

  it("takes and gives cells as a spreadsheet does", () => {
    const t = readTable('a,b\n"x\ty",2\n');
    expect(copyCells(t, 0, 1, 0, 1)).toBe('a\tb\n"x\ty"\t2');
    expect(pasteCells(t, 1, 1, "7\t8\n9\t10\n")).toBe('a,b\n"x\ty",7,8\n,9,10\n');
  });

  it("is quick with a large file", () => {
    const text = "12,some words here,3.5\n".repeat(45_000);
    const began = performance.now();
    const t = readTable(text);
    expect(t.rows).toHaveLength(45_000);
    setCells(t, [{ row: 40_000, col: 1, value: "x" }]);
    expect(performance.now() - began).toBeLessThan(1000);
  });
});
