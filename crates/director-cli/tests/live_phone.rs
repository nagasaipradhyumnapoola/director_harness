//! A phone works on this computer through a relay that reads nothing of it
//! (rows O-I03 and O-I07, ADR-086): the real relay, the real program and
//! its server, and the phone's side in the page's own JavaScript. Needs
//! Node, like the sealing test; CI's runners have it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

/// The phone. It gets the pairing, does what a user would, and prints what
/// it saw as one line of JSON.
const PHONE: &str = r#"
import { readFileSync } from "node:fs";
import { Live } from "./live.mjs";
const { pairing, step, page } = JSON.parse(readFileSync(process.argv[2], "utf8"));
const enc = new TextEncoder();
const dec = new TextDecoder();
const out = {};
const until = async (f, what) => {
  for (let i = 0; i < 300; i++) {
    if (await f()) return;
    await new Promise((r) => setTimeout(r, 100));
  }
  throw new Error("waited for " + what);
};
let gone;
const ended = new Promise((r) => (gone = r));
const here = await new Promise((ok) => {
  const l = new Live(pairing, { here: (i) => ok({ l, i }), gone: (why) => (ok(null), gone(why)) });
  setTimeout(() => ok(null), 20000).unref();
});
if (!here) {
  console.log(JSON.stringify({ gone: await ended }));
  process.exit(0);
}
const { l, i } = here;
out.name = i.name;
const no = async (method, path) => l.bytes(method, path, {}).then(() => "yes", (e) => e.status);
if (step === "wait") {
  console.log(JSON.stringify({ ready: true }));
  console.log(JSON.stringify({ gone: await ended }));
  process.exit(0);
}

// Only this project, and only what a phone may.
out.refused = [];
for (const [m, p] of [["GET", "/secrets"], ["GET", "/../other/files"], ["GET", "~/settings"], ["POST", "/cloud/pair"]])
  out.refused.push(await no(m, p));

// Files: read, written, and not over what changed meanwhile.
out.file = dec.decode(await l.bytes("GET", "/files/content?path=a.txt"));
const hash = async (b) => Buffer.from(await crypto.subtle.digest("SHA-256", b)).toString("hex");
const over = await hash(enc.encode(out.file));
await l.json("POST", `/files/content?path=a.txt&replace=true&over=${over}`, enc.encode("from the phone\n"));
out.stale = await l.bytes("POST", `/files/content?path=a.txt&replace=true&over=${over}`, enc.encode("x")).then(() => "written", () => "refused");
out.large = await l.bytes("GET", "/files/content?path=large.bin").then(() => "sent", (e) => e.status);

// Which account an agent starts as, and nothing else of how it starts.
const [bad, set] = ["other", "work"].map((account) => l.json("POST", "~/agents/claude/account", { account }).then((r) => r.now, (e) => e.status));
out.account = [await bad, await set, (await l.json("GET", "~/agents/claude/account")).now];
out.accounts = (await l.json("GET", "~/agents/claude/account")).accounts;

// A page of the computer's browser: its picture comes here, and a finger
// here presses what is there.
const web = await l.json("POST", "/browser/tabs", { url: page }).catch((e) => ({ why: e.message }));
if (web.id) {
  let picture = "";
  const w = l.open(`/browser/tabs/${web.id}/watch`, { raw: (m) => !m.startsWith("{") && (picture = m) });
  await until(() => picture, "a picture");
  // The first pictures can be from before the page is there.
  const title = async () => (await l.json("GET", "/browser/tabs")).tabs.find((x) => x.id === web.id)?.title;
  await until(async () => (await title()) === "shop", "the page");
  out.picture = Buffer.from(picture, "base64").subarray(0, 2).toString("hex");
  const at = { x: 60, y: 60 };
  for (const more of [{ kind: "move" }, { kind: "down", button: "left", buttons: 1, count: 1 }, { kind: "up", button: "left", count: 1 }])
    w.json({ pass: { mouse: { ...at, ...more } } });
  await until(async () => (await title()) === "pressed", "the press");
  w.close();
  await l.json("POST", `/browser/tabs/${web.id}`, { do: "close" });
  out.page = (await l.json("GET", "/browser/tabs")).tabs.length;
} else out.page = web.why;

// The working copy.
const git = await l.json("GET", "/git?workspace=");
out.changed = git.status.changes.map((c) => c.path);
await l.json("POST", "/git/do", { workspace: "", action: "stage", paths: ["a.txt"] });
await l.json("POST", "/git/do", { workspace: "", action: "commit", message: "from the phone" });
out.after = (await l.json("GET", "/git?workspace=")).status.changes.map((c) => c.path);

// A terminal, with more output than may wait for the phone at once.
const t = await l.json("POST", "/terminals", { cols: 80, rows: 24 });
let text = "";
let size = 0;
let end = null;
const s = l.open(`/terminals/${t.id}/attach`, {
  bytes: (b) => ((size += b.length), (text = (text + dec.decode(b)).slice(-20000))),
  text: (m) => m.type === "start" && (out.started = true),
  end: (why) => (end = why),
});
await until(() => out.started && size, "the shell");
s.json({ cols: 90, rows: 20 });
s.bytes(enc.encode("echo one$((1+1))two\r"));
await until(() => /one2two|one\$\(\(1\+1\)\)two[^]*one/.test(text), "the echo");
out.echo = true;
out.before = size;
s.bytes(enc.encode(`node "${process.argv[3]}"\r`));
await until(() => text.includes("all of it"), "the long output");
out.long = size - out.before;
const list = await l.json("GET", "/terminals");
out.listed = list.some((x) => x.id === t.id && x.running);
await l.json("POST", `/terminals/${t.id}/close`, {});
await until(() => end !== null, "its end");
out.ended = true;
l.close();
out.gone = await ended;
console.log(JSON.stringify(out));
process.exit(0);
"#;

/// Several times what may wait for a phone.
const LONG: &str = r#"
const line = "x".repeat(79) + "\n";
for (let i = 0; i < 8; i++) process.stdout.write(line.repeat(12800));
console.log("all " + "of it");
"#;

/// A page that says when it is pressed.
fn site() -> String {
    use std::io::{Read as _, Write as _};
    const PAGE: &str = "<!doctype html><title>shop</title><body style='height: 90vh' \
                        onmousedown='document.title = `pressed`'>Press me";
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
    let at = format!("http://{}/", l.local_addr().expect("address"));
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            std::thread::spawn(move || {
                let _ = s.read(&mut [0u8; 8192]);
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\
                     connection: close\r\n\r\n{PAGE}",
                    PAGE.len()
                );
            });
        }
    });
    at
}

struct Setup {
    dir: tempfile::TempDir,
    repo: PathBuf,
    page: String,
}

impl Setup {
    fn director(&self, args: &[&str]) -> tokio::process::Command {
        let bin = std::env::var_os("DIRECTOR_TEST_BIN")
            .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from);
        let mut c = tokio::process::Command::new(bin);
        let home = self.dir.path().join("user");
        c.args(args)
            .current_dir(&self.repo)
            .env("DIRECTOR_HOME", self.dir.path().join("home"))
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("CLAUDE_CONFIG_DIR", home.join("claude"))
            .env("CODEX_HOME", home.join("codex"))
            .env("GEMINI_CLI_HOME", home.join("gemini"))
            .stdin(Stdio::null())
            .kill_on_drop(true);
        c
    }

    fn phone(&self, pairing: &Value, step: &str) -> tokio::process::Command {
        let at = |n: &str| self.dir.path().join("js").join(n);
        let given = at(&format!(
            "{step}-{}.json",
            pairing["device"].as_str().expect("name")
        ));
        std::fs::write(
            &given,
            json!({ "pairing": pairing, "step": step, "page": self.page }).to_string(),
        )
        .expect("given");
        let mut c = tokio::process::Command::new("node");
        c.arg(at("phone.mjs"))
            .arg(given)
            .arg(at("long.mjs"))
            .stdin(Stdio::null())
            .kill_on_drop(true);
        c
    }
}

async fn ok(mut c: tokio::process::Command) -> String {
    let o = c.output().await.expect("start");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(o.status.success(), "{err}");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn git(repo: &Path, args: &[&str]) {
    let o = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(repo)
        .output()
        .expect("git");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn pairing(printed: &str) -> Value {
    let v: Value = serde_json::from_str(printed).expect("json");
    let p = director_cloud::Pairing::from_link(v["link"].as_str().expect("link"));
    json!(p.expect("a pairing link"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_works_on_this_computer_until_it_is_removed() {
    let node = Command::new("node").arg("--version").output();
    // `WebSocket` is there from version 22 on.
    let version = node.map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let major = version.ok().and_then(|v| {
        let v = v
            .trim()
            .trim_start_matches('v')
            .split('.')
            .next()?
            .parse::<u32>();
        v.ok()
    });
    if major.is_none_or(|v| v < 22) {
        eprintln!("node 22 not found; skipped");
        return;
    }
    let dir = tempfile::tempdir().expect("tmp");
    let repo = dir.path().join("app");
    let js = dir.path().join("js");
    for d in [&repo, &js, &dir.path().join("user")] {
        std::fs::create_dir_all(d).expect("dir");
    }
    std::fs::write(repo.join("a.txt"), "hello\n").expect("file");
    std::fs::write(repo.join("large.bin"), vec![b'x'; 2_000_000]).expect("file");
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "t"]);
    git(&repo, &["config", "user.email", "t@example.com"]);
    git(&repo, &["config", "core.autocrlf", "false"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../director-cloud/src/app");
    let live = std::fs::read_to_string(app.join("live.js")).expect("live.js");
    let live = live
        .replace("./seal.js", "./seal.mjs")
        .replace("./say.js", "./say.mjs");
    std::fs::write(js.join("live.mjs"), live).expect("copy");
    std::fs::copy(app.join("say.js"), js.join("say.mjs")).expect("copy");
    std::fs::copy(app.join("seal.js"), js.join("seal.mjs")).expect("copy");
    std::fs::write(js.join("phone.mjs"), PHONE).expect("script");
    std::fs::write(js.join("long.mjs"), LONG).expect("script");

    let (relay, admin) = director_cloud::Relay::open(&dir.path().join("relay")).expect("relay");
    let admin = admin.expect("admin");
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(director_cloud::relay::serve(relay.clone(), l));

    std::fs::create_dir_all(dir.path().join("home/accounts/claude/work")).expect("account");
    // Edge waits for ever in a user's folder without these.
    for f in ["Local", "LocalLow", "Roaming"] {
        std::fs::create_dir_all(dir.path().join("user/AppData").join(f)).expect("folder");
    }
    let s = Setup {
        page: site(),
        repo: repo.canonicalize().expect("repo"),
        dir,
    };
    ok(s.director(&["versions", "init"])).await;
    let state = director_core::home::project_state_dir(&s.dir.path().join("home"), &s.repo);
    let vcs = director_vcs::Vcs::open(&state.join("vcs")).expect("vcs");
    let (project, _) = vcs.identity().expect("identity");
    let token = relay.add_device("laptop", &project).await.expect("token");
    // The secrets of the phones come from here, not from the keychain.
    let (one, two) = ("11".repeat(32), "22".repeat(32));
    let with = |args: &[&str]| {
        let mut c = s.director(args);
        c.env("DIRECTOR_RELAY_TOKEN", &token)
            .env("DIRECTOR_RELAY_ADMIN", &admin)
            .env("DIRECTOR_LIVE_PHONE", &one)
            .env("DIRECTOR_LIVE_TABLET", &two);
        c
    };
    ok(with(&[
        "cloud", "connect", "--device", "desk", "relay", &base,
    ]))
    .await;
    let own = with(&["cloud", "pair", "laptop", "--live"]).output().await;
    let own = own.expect("pair");
    assert!(!own.status.success(), "its own name");
    let phone = pairing(&ok(with(&["cloud", "--json", "pair", "phone", "--live"])).await);
    assert_eq!(phone["live"], json!({ "computer": "laptop", "key": one }));
    let tablet = pairing(&ok(with(&["cloud", "--json", "pair", "tablet", "--live"])).await);
    // One that is paired as before reaches no computer.
    let plain = pairing(&ok(with(&["cloud", "--json", "pair", "old"])).await);
    assert!(plain.get("live").is_none());

    // Nobody is there yet.
    let v = ok(s.phone(&phone, "wait")).await;
    assert_eq!(v.trim(), r#"{"gone":"away"}"#);

    let log = std::fs::File::create(s.dir.path().join("serve.log")).expect("log");
    let mut serve = with(&["serve", "--port", "0"])
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .expect("serve");
    let mut seen = Value::Null;
    for _ in 0..240 {
        let v = ok(s.phone(&phone, "work")).await;
        seen = serde_json::from_str(v.trim()).expect("json");
        if seen["gone"] != "away" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert_eq!(seen["name"], "desk", "{seen}");
    assert_eq!(seen["refused"], json!([403, 403, 403, 403]), "{seen}");
    assert_eq!(seen["file"], "hello\n", "{seen}");
    assert_eq!(seen["stale"], "refused", "{seen}");
    assert_eq!(seen["large"], 413, "{seen}");
    assert_eq!(seen["account"], json!([400, "work", "work"]), "{seen}");
    assert_eq!(seen["accounts"], json!(["work"]), "{seen}");
    if director_browser::find::browser().is_ok() {
        assert_eq!(seen["picture"], "ffd8", "{seen}");
        assert_eq!(seen["page"], 0, "{seen}");
    }
    assert_eq!(seen["changed"], json!(["a.txt"]), "{seen}");
    assert_eq!(seen["after"], json!([]), "{seen}");
    assert_eq!(
        (&seen["echo"], &seen["listed"]),
        (&json!(true), &json!(true))
    );
    assert!(
        seen["long"].as_u64().is_some_and(|n| n > 4_000_000),
        "{seen}"
    );
    let now = std::fs::read_to_string(s.repo.join("a.txt")).expect("file");
    assert_eq!(now, "from the phone\n");

    // The secret is what opens it: neither the project's key nor another
    // phone's secret does.
    let mut wrong = phone.clone();
    wrong["live"]["key"] = json!(two);
    let v = ok(s.phone(&wrong, "wait")).await;
    assert!(v.contains("gone") && !v.contains("ready"), "{v}");

    // Removed here, an open connection ends, and the phone's token still
    // reads the cloud version. Unpaired, it ends at the relay as well.
    for (p, how, why) in [
        (&phone, &["cloud", "live", "--remove", "phone"][..], "away"),
        (&tablet, &["cloud", "unpair", "tablet"][..], "revoked"),
    ] {
        let mut c = s.phone(p, "wait");
        let mut c = c.stdout(Stdio::piped()).spawn().expect("phone");
        let out = c.stdout.take().expect("out");
        let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(out));
        let first = lines.next_line().await.expect("line").expect("ready");
        assert_eq!(first, r#"{"ready":true}"#);
        ok(with(how)).await;
        let last = tokio::time::timeout(Duration::from_secs(20), lines.next_line()).await;
        let last = last.expect("it stayed connected").expect("line");
        assert_eq!(last, Some(json!({ "gone": why }).to_string()));
    }
    let left = std::fs::read_to_string(state.join("cloud").join("live.json")).expect("list");
    assert!(
        !left.contains("phone") || left.contains(r#""phones": []"#),
        "{left}"
    );
    serve.kill().await.expect("kill");
}
