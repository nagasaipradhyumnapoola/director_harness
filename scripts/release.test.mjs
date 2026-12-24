import assert from "node:assert/strict";
import { test } from "node:test";
import { cargoWith, cask, conf, formula, manifest, versions, wrong } from "./release.mjs";

test("every place says the same version", () => {
  const all = versions();
  const [first] = Object.values(all);
  assert.match(first, /^\d+\.\d+\.\d+/);
  assert.deepEqual(wrong(`v${first}`, all), []);
  assert.equal(wrong("v99.0.0", all).length, 4);
});

test("a new version is set for the project's crates and no other", () => {
  const text = `[package]
name = "director-cli"
version = "0.1.0"

[dependencies]
clap = { version = "4.6.10" }
director-core = { version = "0.1.0", path = "../director-core" }
`;
  const now = cargoWith(text, "0.2.0-rc.1");
  assert.equal(now.match(/0\.2\.0-rc\.1/g).length, 2);
  assert.ok(now.includes('clap = { version = "4.6.10" }'));
});

test("the app finds the update for how it was installed", () => {
  const files = {
    "Director_1.2.0_x64-setup.exe": "one\n",
    "Director_1.2.0_x64_en-US.msi": "two",
    "Director.app.tar.gz": "three",
    "Director_1.2.0_amd64.AppImage": "four",
    "Director_1.2.0_amd64.deb": "five",
    "director-x86_64-linux": "not an app",
  };
  const m = manifest(files, "v1.2.0", "https://example.com/d/v1.2.0", "2026-12-24T00:00:00Z");
  assert.equal(m.version, "1.2.0");
  assert.deepEqual(Object.keys(m.platforms).sort(), [
    "darwin-aarch64",
    "darwin-x86_64",
    "linux-x86_64",
    "linux-x86_64-appimage",
    "linux-x86_64-deb",
    "windows-x86_64",
    "windows-x86_64-msi",
    "windows-x86_64-nsis",
  ]);
  assert.deepEqual(m.platforms["windows-x86_64"], {
    signature: "one",
    url: "https://example.com/d/v1.2.0/Director_1.2.0_x64-setup.exe",
  });
  assert.equal(manifest({}, "v1.2.0", "x", "y"), null);
});

test("without a key nothing says it can update itself", () => {
  assert.equal(conf({}).plugins, undefined);
  assert.equal(conf({}).bundle.createUpdaterArtifacts, false);
  assert.equal(conf({}).bundle.macOS.signingIdentity, "-");
  const c = conf({ key: "k", certificate: "c" });
  assert.equal(c.plugins.updater.pubkey, "k");
  assert.equal(c.plugins.updater.requireSignedVersion, true);
  assert.equal(c.bundle.macOS, undefined);
});

test("Homebrew gets each file with its checksum", () => {
  const names = ["aarch64-macos", "x86_64-macos", "aarch64-linux", "x86_64-linux"].map((n) => `director-${n}`);
  const sums = Object.fromEntries([...names, "Director_1.2.0_universal.dmg"].map((n, i) => [n, String(i).repeat(64)]));
  const of = { version: "1.2.0", base: "https://example.com/d", home: "https://example.com", sums };
  const f = formula(of);
  for (const n of names) assert.ok(f.includes(`url "https://example.com/d/${n}"\n      sha256 "${sums[n]}"`), n);
  assert.ok(!f.includes("undefined"));
  assert.ok(cask(of).includes(`sha256 "${"4".repeat(64)}"`));
  assert.equal(cask({ ...of, sums: {} }), null);
});
