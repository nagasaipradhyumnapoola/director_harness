// Lists the texts of the interface: `npm run texts [file]`.
import { readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import { textsOf } from "./texts.ts";

export const SRC = join(import.meta.dirname, "../src");

/** The source files that have texts. */
export const sources = () =>
  readdirSync(SRC, { recursive: true, encoding: "utf8" })
    .map((f) => f.replaceAll("\\", "/"))
    .filter((f) => /\.tsx?$/.test(f) && !/\.test\.ts$|^lib\/(language|api)\.ts$/.test(f))
    .sort();

/** Each text, and where it is. */
export function all(): Map<string, { sure: boolean; at: string[] }> {
  const out = new Map<string, { sure: boolean; at: string[] }>();
  for (const f of sources()) {
    const text = readFileSync(join(SRC, f), "utf8");
    for (const t of textsOf(f, text)) {
      const key = t.key.trim();
      const e = out.get(key) ?? { sure: false, at: [] };
      e.sure ||= t.sure;
      e.at.push(`${f}:${text.slice(0, t.start).split("\n").length}`);
      out.set(key, e);
    }
  }
  return out;
}

if (process.argv[1] && relative(process.argv[1], import.meta.filename) === "") {
  const lines = [...all()].map(([key, e]) => JSON.stringify([key, e.sure, e.at[0]]));
  if (process.argv[2]) writeFileSync(process.argv[2], `${lines.join("\n")}\n`);
  else console.log(lines.join("\n"));
}
