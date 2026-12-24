// What a release needs beside its files. Used by .github/workflows/release.yml:
//
//   node scripts/release.mjs set <version>          (before the tag)
//   node scripts/release.mjs check <tag>
//   node scripts/release.mjs conf <file>            (how installers are built)
//   node scripts/release.mjs files <dist> <tag> <repository>
//
// `files` writes latest.json, from which the desktop app updates itself, and
// a Homebrew formula and cask, next to what was built.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const root = join(import.meta.dirname, "..");
const versionOf = (tag) => tag.replace(/^v/, "");

/** Every place that says which version this is. */
export function versions(at = root) {
  const json = (f) => JSON.parse(readFileSync(join(at, f), "utf8")).version;
  const toml = (f) => /^version = "(.+)"$/m.exec(readFileSync(join(at, f), "utf8"))?.[1];
  return {
    "Cargo.toml": toml("Cargo.toml"),
    "apps/desktop/package.json": json("apps/desktop/package.json"),
    "apps/desktop/src-tauri/tauri.conf.json": json("apps/desktop/src-tauri/tauri.conf.json"),
    "apps/desktop/src-tauri/Cargo.toml": toml("apps/desktop/src-tauri/Cargo.toml"),
  };
}

export function wrong(tag, found) {
  return Object.entries(found)
    .filter(([, v]) => v !== versionOf(tag))
    .map(([f, v]) => `${f} says ${v}, not ${versionOf(tag)}`);
}

/** A Cargo.toml with another version: its own, and that of the project's
 *  crates it uses. */
export const cargoWith = (text, version) =>
  text
    .replace(/^version = ".+"$/m, `version = "${version}"`)
    .replace(/^(director-[\w-]+ = \{ version = )"[^"]+"/gm, `$1"${version}"`);

function set(version) {
  if (!/^\d+\.\d+\.\d+(-rc\.\d+)?$/.test(version)) throw new Error("a version is 1.2.3 or 1.2.3-rc.1");
  const change = (f, how) => writeFileSync(join(root, f), how(readFileSync(join(root, f), "utf8")));
  const crates = readdirSync(join(root, "crates")).map((c) => `crates/${c}/Cargo.toml`);
  for (const f of ["Cargo.toml", "apps/desktop/src-tauri/Cargo.toml", ...crates]) change(f, (t) => cargoWith(t, version));
  // The first "version" of each is its own.
  for (const f of ["apps/desktop/package.json", "apps/desktop/src-tauri/tauri.conf.json"])
    change(f, (t) => t.replace(/"version": "[^"]+"/, `"version": "${version}"`));
  console.log(`now run: cargo update --workspace, the same in apps/desktop/src-tauri, and npm install in apps/desktop`);
}

/** On top of tauri.conf.json, for installers: `director` comes with the app,
 *  and with a key the app can update itself. */
export function conf({ key, certificate }) {
  return {
    bundle: {
      externalBin: ["binaries/director"],
      createUpdaterArtifacts: !!key,
      // Apple silicon runs nothing without a signature; "-" is one that names
      // nobody. With a certificate, Tauri takes the name from that.
      ...(certificate ? {} : { macOS: { signingIdentity: "-" } }),
    },
    ...(key ? { plugins: { updater: { pubkey: key, endpoints: [], requireSignedVersion: true } } } : {}),
  };
}

/** Which computers a file is the update for. The plain name is what an app
 *  gets that does not know how it was installed. */
const UPDATES = [
  [/_x64-setup\.exe$/, ["windows-x86_64", "windows-x86_64-nsis"]],
  [/_x64_[\w-]+\.msi$/, ["windows-x86_64-msi"]],
  [/\.app\.tar\.gz$/, ["darwin-aarch64", "darwin-x86_64"]],
  [/_amd64\.AppImage$/, ["linux-x86_64", "linux-x86_64-appimage"]],
  [/_amd64\.deb$/, ["linux-x86_64-deb"]],
];

/** latest.json, or null when nothing is signed. `files` is each name and
 *  what its .sig says. */
export function manifest(files, tag, base, date) {
  const platforms = {};
  for (const [name, signature] of Object.entries(files)) {
    const its = UPDATES.find(([is]) => is.test(name))?.[1] ?? [];
    for (const p of its) platforms[p] = { signature: signature.trim(), url: `${base}/${encodeURIComponent(name)}` };
  }
  if (!Object.keys(platforms).length) return null;
  return { version: versionOf(tag), pub_date: date, platforms };
}

export function formula({ version, base, home, sums }) {
  const at = (name) => `      url "${base}/${name}"\n      sha256 "${sums[name]}"`;
  return `class Director < Formula
  desc "Orchestrates coding agents side by side"
  homepage "${home}"
  version "${version}"
  license "Apache-2.0"

  on_macos do
    on_arm do
${at("director-aarch64-macos")}
    end
    on_intel do
${at("director-x86_64-macos")}
    end
  end

  on_linux do
    on_arm do
${at("director-aarch64-linux")}
    end
    on_intel do
${at("director-x86_64-linux")}
    end
  end

  def install
    bin.install Dir["director-*"].first => "director"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/director --version")
  end
end
`;
}

export function cask({ version, base, home, sums }) {
  const dmg = Object.keys(sums).find((n) => n.endsWith(".dmg"));
  if (!dmg) return null;
  return `cask "director-app" do
  version "${version}"
  sha256 "${sums[dmg]}"

  url "${base}/${dmg}"
  name "Director"
  desc "Coding agents side by side"
  homepage "${home}"

  auto_updates true
  depends_on macos: ">= :big_sur"

  app "Director.app"

  zap trash: [
    "~/Library/Application Support/dev.director.desktop",
    "~/Library/Caches/dev.director.desktop",
    "~/Library/WebKit/dev.director.desktop",
  ]
end
`;
}

function files(dist, tag, repository) {
  const home = `https://github.com/${repository}`;
  const base = `${home}/releases/download/${tag}`;
  const names = readdirSync(dist);
  const signed = {};
  for (const n of names) {
    const sig = join(dist, `${n}.sig`);
    if (existsSync(sig)) signed[n] = readFileSync(sig, "utf8");
  }
  const write = (name, text) => {
    writeFileSync(join(dist, name), text);
    console.log(`wrote ${name}`);
  };
  const latest = manifest(signed, tag, base, new Date().toISOString());
  if (latest) write("latest.json", `${JSON.stringify(latest, null, 2)}\n`);
  else console.log("nothing is signed: no latest.json, and the app does not update itself");
  const sums = Object.fromEntries(
    names.map((n) => [n, createHash("sha256").update(readFileSync(join(dist, n))).digest("hex")]),
  );
  const of = { version: versionOf(tag), base, home, sums };
  write("director.rb", formula(of));
  const app = cask(of);
  if (app) write("director-app.rb", app);
  // Among the signed checksums it says which version was signed.
  write("VERSION", versionOf(tag));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [what, ...args] = process.argv.slice(2);
  if (what === "check") {
    const not = wrong(args[0], versions());
    if (not.length) {
      console.error(not.join("\n"));
      process.exit(1);
    }
  } else if (what === "set") set(args[0] ?? "");
  else if (what === "conf") {
    const c = conf({ key: process.env.DIRECTOR_UPDATE_KEY, certificate: process.env.APPLE_CERTIFICATE });
    writeFileSync(args[0], `${JSON.stringify(c, null, 2)}\n`);
  } else if (what === "files") files(...args);
  else {
    console.error("release.mjs set | check | conf | files");
    process.exit(2);
  }
}
