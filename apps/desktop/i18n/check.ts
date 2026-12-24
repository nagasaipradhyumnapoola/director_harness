// Whether a translation could reach the program instead of a person: writes
// the source as the build sees it and has TypeScript check that. A word the
// program knows by its type cannot become just any text.
import { spawnSync } from "node:child_process";
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { sources, SRC } from "./list.ts";
import { known } from "./plugin.ts";
import { wrapped } from "./texts.ts";

const root = join(import.meta.dirname, "..");
const out = join(root, "node_modules/.languages");
rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
cpSync(SRC, join(out, "src"), { recursive: true, filter: (f) => !f.endsWith(".test.ts") });
const has = known();
let n = 0;
for (const f of sources()) {
  const text = wrapped(f, readFileSync(join(SRC, f), "utf8"), (k) => has.has(k));
  if (text === null) continue;
  n++;
  writeFileSync(join(out, "src", f), text);
}
const config = JSON.parse(readFileSync(join(root, "tsconfig.json"), "utf8")) as { compilerOptions: object };
writeFileSync(join(out, "tsconfig.json"), JSON.stringify({ ...config, compilerOptions: { ...config.compilerOptions, noEmit: true } }));
const r = spawnSync(process.execPath, [join(root, "node_modules/typescript/bin/tsc"), "-p", out], { stdio: "inherit" });
if (r.status === 0) {
  console.log(`${n} files with ${has.size} texts hold`);
  rmSync(out, { recursive: true, force: true });
}
process.exit(r.status ?? 1);
