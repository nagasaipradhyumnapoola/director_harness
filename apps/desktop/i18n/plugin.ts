// Puts the languages into the app while it is built (row O-J13).
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import type { Plugin } from "vite";
import { wrapped } from "./texts.ts";

export const LANGUAGES = join(import.meta.dirname, "../src/languages");

/** What at least one language has a translation for. */
export function known(): Set<string> {
  const out = new Set<string>();
  for (const f of readdirSync(LANGUAGES))
    for (const k of Object.keys(JSON.parse(readFileSync(join(LANGUAGES, f), "utf8")) as object)) out.add(k);
  return out;
}

export const isSource = (id: string) => /\/src\/.+\.tsx?$/.test(id) && !/\.test\.ts$|\/lib\/(language|api)\.ts$|\/main\.tsx$/.test(id);

export function languages(): Plugin {
  let has = known();
  return {
    name: "director-languages",
    enforce: "pre",
    configureServer(server) {
      server.watcher.on("change", (f) => {
        if (!f.replaceAll("\\", "/").includes("/src/languages/")) return;
        try {
          has = known();
        } catch {
          return; // Half written; it changes once more when it is whole.
        }
        server.moduleGraph.invalidateAll();
        server.ws.send({ type: "full-reload" });
      });
    },
    transform(code, id) {
      const file = id.split("?")[0]!.replaceAll("\\", "/");
      if (id.includes("?") || file.includes("/node_modules/") || !isSource(file)) return null;
      const out = wrapped(file, code, (k) => has.has(k));
      return out === null ? null : { code: out, map: null };
    },
  };
}
