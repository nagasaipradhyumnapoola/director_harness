// The app as it is installed (parity rows O-J05, O-J06, O-J07), on a computer
// that is thrown away afterwards: it installs and opens windows, so it is not
// for one's own. .github/workflows/desktop-e2e.yml builds what it needs.
//
//   node app.e2e.mjs <old setup.exe> <new setup.exe> <its .sig> <version> <director.exe>
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { connect, sleep } from "./cdp.mjs";

const [oldSetup, newSetup, sigFile, version, director] = process.argv.slice(2);
if (!process.env.CI) throw new Error("this installs an app and opens its windows: it runs in CI only");
const PORT = 9333;
const RELEASES = 8123;
const shots = join(import.meta.dirname, "shots");
mkdirSync(shots, { recursive: true });
const dir = mkdtempSync(join(tmpdir(), "director-e2e-"));
const home = join(dir, "home");
const env = {
  ...process.env,
  DIRECTOR_HOME: home,
  CLAUDE_CONFIG_DIR: join(dir, "claude"),
  CODEX_HOME: join(dir, "codex"),
  GEMINI_CLI_HOME: join(dir, "gemini"),
  WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${PORT}`,
};
const run = (file, args, more = {}) => execFileSync(file, args, { encoding: "utf8", env, ...more }).trim();
// One run takes long, so it goes on and tells everything that is not so.
const wrong = [];
const say = (what, ok) => {
  if (!ok) wrong.push(what);
  console.log(`${ok ? "yes" : "NOT SO"}: ${what}`);
};

// The releases, as GitHub has them.
let tampered = true;
const at = `http://127.0.0.1:${RELEASES}`;
const setup = readFileSync(newSetup);
const bad = Buffer.from(setup);
bad[bad.length - 100] ^= 1;
createServer((q, r) => {
  const json = (v) => r.setHeader("content-type", "application/json").end(JSON.stringify(v));
  if (q.url === "/releases/latest")
    return json({
      tag_name: `v${version}`,
      body: "What is new in it",
      html_url: `${at}/page`,
      assets: [{ name: "latest.json", browser_download_url: `${at}/latest.json` }],
    });
  if (q.url === "/latest.json")
    return json({
      version,
      platforms: { "windows-x86_64": { signature: readFileSync(sigFile, "utf8").trim(), url: `${at}/setup.exe` } },
    });
  if (q.url === "/setup.exe") return r.setHeader("content-length", setup.length).end(tampered ? bad : setup);
  r.statusCode = 404;
  r.end();
}).listen(RELEASES, "127.0.0.1");

// A project, and a plugin with a page of its own.
const repo = join(dir, "shop");
mkdirSync(join(repo, "src"), { recursive: true });
writeFileSync(join(repo, "src/stock.py"), "def stock():\n    # TODO: read the stock from the warehouse\n    return 3\n");
for (const a of [["init", "-q"], ["add", "."], ["-c", "user.name=Ann", "-c", "user.email=ann@example.invalid", "commit", "-qm", "first"]])
  run("git", a, { cwd: repo });
run(director, ["plugins", "add", join(import.meta.dirname, "../../../examples/plugins/leftovers"), "--yes"]);

run(oldSetup, ["/S"]);
const exe = join(process.env.LOCALAPPDATA, "Director", "director-desktop.exe");
for (let i = 0; i < 60 && !existsSync(exe); i++) await sleep(500);
say("it is installed", existsSync(exe));
say("with director beside it", statSync(join(exe, "../director.exe")).size > 1_000_000);

let app;
let c;
const start = async () => {
  app = spawn(exe, [], { env, stdio: "ignore" });
  c = await connect(PORT);
};
const native = (what = "list", title = "") =>
  run("powershell.exe", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", join(import.meta.dirname, "windows.ps1"), String(app.pid), what, title]);
const main = () => c.at((u, t) => t === "page" && /^https?:\/\/tauri\.localhost\/(index\.html)?$/.test(u), "main window");
const work = () => c.at((u) => u.includes("window=work-1"), "window of its own");
const TILES = "[...document.querySelectorAll('[data-tile]')].map((t) => t.dataset.tile)";
const lost = async (title) => {
  for (let i = 0; i < 50 && native().includes(title); i++) await sleep(300);
  return !native().includes(title);
};

try {
  await start();
  let s = await main();
  await c.until(s, "!!document.querySelector('nav')", "the app");
  await c.js(
    s,
    `window.__TAURI_INTERNALS__.invoke("connection").then(async (k) => {
      const r = await fetch(k.base + "/projects", { method: "POST", headers: { authorization: "Bearer " + k.token, "content-type": "application/json" }, body: JSON.stringify({ repo: ${JSON.stringify(repo)} }) });
      if (!r.ok) throw new Error(await r.text());
      return true;
    })`,
  );
  await c.js(s, "location.reload(); 1");
  await sleep(2000);
  await c.click(s, "shop", "nav button");
  await c.until(s, `${TILES}.includes("orchestrator")`, "the page of agents");
  await c.shot(s, join(shots, "1-main.png"));

  // O-J05: the page of a plugin, with the app's own policy around it.
  await c.click(s, "More");
  await c.click(s, "Leftovers");
  const f = await c.at((u) => u.includes("/plugin/"), "page of the plugin");
  await c.until(f, "document.body.innerText.includes('read the stock')", "what the plugin found");
  say("a plugin's page has no WebRTC", (await c.js(f, "typeof RTCPeerConnection")) === "undefined");
  say("nor the network", (await c.js(f, `fetch("${at}/latest.json").then(() => "got it", () => "refused")`)) === "refused");
  await c.shot(s, join(shots, "2-plugin.png"));
  await c.click(s, "Agents", "[role=tab]");

  // O-J06: an agent in a window of its own.
  await c.click(s, "More for Orchestrator");
  await c.click(s, "Move to a new window");
  let w = await work();
  await c.until(w, `${TILES}.join() === "orchestrator"`, "it alone there");
  await c.until(s, `!${TILES}.includes("orchestrator")`, "it is gone here");
  await sleep(800);
  await c.shot(w, join(shots, "3-window.png"));
  const title = "Orchestrator, shop";
  say("the window has its name", native().includes(title));
  native("close", title);
  await c.until(s, `${TILES}.includes("orchestrator")`, "it is back");
  say("the window is closed", await lost(title));
  say("the main one asks nothing", !(await c.js(s, "!!document.querySelector('[role=dialog]')")));
  await c.click(s, "More for Orchestrator");
  await c.click(s, "Move to a new window");
  w = await work();
  await c.until(w, `${TILES}.join() === "orchestrator"`, "it there again");
  native("place", title);
  await sleep(1000);
  const placed = native().split(/\r?\n/).find((l) => l.startsWith(title));
  native("close", "Director");
  for (let i = 0; i < 100 && app.exitCode === null; i++) await sleep(200);
  say("closing the main window ends the app", app.exitCode !== null);
  c.close();
  await start();
  s = await main();
  w = await work();
  await c.until(w, `${TILES}.join() === "orchestrator"`, "it there after a new start");
  await sleep(1500);
  const now = native().split(/\r?\n/).find((l) => l.startsWith(title));
  await c.shot(w, join(shots, "3-again.png"));
  console.log(`was ${placed}, is ${now}`);
  say("the window is where it was", placed && placed === now);
  await c.click(w, "More for Orchestrator");
  await c.click(w, "Move back to the main window");
  say("a window with nothing left closes itself", await lost(title));

  // O-J07: the update.
  await c.click(s, "This computer");
  await c.click(s, "Settings");
  // It looks by itself some time after it started, so it may know already.
  const seen = "[...document.querySelectorAll('button')].map((b) => b.textContent).find((t) => /^(Look now|See what is new)$/.test(t))";
  if ((await c.until(s, seen, "the setting for updates")) === "Look now") await c.click(s, "Look now").catch(() => {});
  await c.click(s, "See what is new");
  await c.until(s, "document.querySelector('[role=dialog]')?.innerText.includes('What is new in it')", "what is new");
  await c.shot(s, join(shots, "4-update.png"));
  await c.click(s, "Update and start again");
  await c.until(s, "document.querySelector('[role=alert]')?.innerText.includes('was not installed')", "why it refuses a changed file");
  console.log(await c.js(s, "document.querySelector('[role=alert]').innerText"));
  await c.shot(s, join(shots, "5-refused.png"));
  const versionOf = () => run("powershell.exe", ["-NoProfile", "-Command", `(Get-Item '${exe}').VersionInfo.ProductVersion`]);
  say("a changed file is not installed", versionOf() !== version);
  tampered = false;
  await c.click(s, "Update and start again").catch(() => {});
  for (let i = 0; i < 120 && app.exitCode === null; i++) await sleep(500);
  say("the app ends for the installer", app.exitCode !== null);
  let is = "";
  for (let i = 0; i < 120 && is !== version; i++) {
    await sleep(1000);
    is = versionOf();
  }
  say(`the new version is installed: ${is}`, is === version);
  let running = "";
  for (let i = 0; i < 60 && !running; i++) {
    await sleep(1000);
    running = run("powershell.exe", ["-NoProfile", "-Command", "(Get-Process director-desktop -ErrorAction SilentlyContinue).Id; exit 0"]);
  }
  say("and it runs again", !!running);
  if (wrong.length) throw new Error(`not so: ${wrong.join("; ")}`);
  console.log("all of it works");
  process.exit(0);
} catch (e) {
  console.error(e);
  try {
    console.error(native());
    console.error(
      run("powershell.exe", [
        "-NoProfile",
        "-Command",
        "Get-CimInstance Win32_Process -Filter \"name='msedgewebview2.exe'\" | Where-Object { $_.CommandLine -notmatch '--type=' } | ForEach-Object { $_.CommandLine }; Get-NetTCPConnection -State Listen | Where-Object LocalPort -in 9333,8123 | Out-String; exit 0",
      ]),
    );
    let n = 0;
    for (const [s, t] of c.pages) if (t.type === "page") await c.shot(s, join(shots, `failed-${++n}.png`));
  } catch {
    // The app is gone.
  }
  process.exit(1);
}
