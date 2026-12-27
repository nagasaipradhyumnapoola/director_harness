// Puts the scripts and pictures into each sample, so that one file is the whole page. The
// logo is read from the app, so a sample cannot show a different one.
import { readFileSync, readdirSync, writeFileSync } from "node:fs";

const read = (name) => readFileSync(new URL(name, import.meta.url), "utf8");
const svg = read("../../../../apps/desktop/src/octopus.svg");
const logo = { box: svg.match(/viewBox="([^"]+)"/)[1], d: svg.match(/ d="([^"]+)"/)[1] };
const code = (name) => (name === "logo" ? `const LOGO = ${JSON.stringify(logo)};\n` : read(`${name}.js`));
for (const page of readdirSync(new URL(".", import.meta.url)).filter((n) => /^\d-.*\.html$/.test(n))) {
  const text = read(page).replace(/<script src="(logo|content|art)\.js"><\/script>/g, (_, name) => `<script>\n${code(name)}</script>`)
    .replace(/baked\/([a-z]+)\.webp/g, (_, name) => `data:image/webp;base64,${readFileSync(new URL(`baked/${name}.webp`, import.meta.url), "base64")}`);
  writeFileSync(new URL(`../${page}`, import.meta.url), text);
}
