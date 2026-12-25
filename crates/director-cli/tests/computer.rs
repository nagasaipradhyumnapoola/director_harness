//! `director computer` and `director phone` through `director serve`: an app
//! is used only after the user allowed it, and a phone does what it is told.
//!
//! Nobody's real apps or phones are touched. This program itself stands in
//! for Director's helper (started with `helper`) and for Android's `adb`
//! (started under that name), which is why it has a `main` of its own.

use std::io::{BufRead as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let me = std::env::current_exe().expect("me");
    if me.file_stem().is_some_and(|n| n == "adb") {
        adb(&args[1..]);
        return;
    }
    if args.get(1).is_some_and(|a| a == "helper") {
        helper();
        return;
    }
    if args.iter().any(|a| a == "--list") {
        println!("computer: test\n\n1 test, 0 benchmarks");
        return;
    }
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(async {
            tokio::join!(
                an_app_is_used_once_allowed(),
                a_phone_is_used(),
                the_policy_says_no()
            );
        });
    println!("\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
}

// --- the stand-ins

/// A till with a price, a button and a total, and an app nobody allowed.
fn helper() {
    let (mut price, mut total) = ("0".to_owned(), 0);
    for line in std::io::stdin().lock().lines() {
        let q: Value = serde_json::from_str(&line.expect("line")).expect("json");
        let ok = match q["do"].as_str().expect("do") {
            "apps" => json!([
                {"id": "/opt/till", "name": "Till", "pid": 7, "windows": [{"id": 1, "title": "Shop till", "hidden": false, "front": false}]},
                {"id": "/opt/mail", "name": "Mail", "pid": 8, "windows": [{"id": 2, "title": "Ann's secret", "hidden": false, "front": true}]},
                {"id": "/opt/director-desktop", "name": "Director", "pid": 9, "windows": [{"id": 3, "title": "Director", "hidden": false, "front": false}]},
            ]),
            "read" => json!({"title": "Shop till", "front": false, "more": 0, "nodes": [
                {"path": [], "role": "window", "name": "Shop till"},
                {"path": [0], "role": "textbox", "name": "Price", "value": price, "acts": ["set"]},
                {"path": [1], "role": "button", "name": "Add", "acts": ["click"]},
                {"path": [2], "role": "text", "name": format!("Total {total}")},
            ]}),
            "act" if q["what"] == "set" => {
                price = q["text"].as_str().expect("text").to_owned();
                json!({"front": false})
            }
            "act" => {
                assert_eq!((&q["role"], &q["name"]), (&json!("button"), &json!("Add")));
                total += price.parse::<i32>().expect("a price");
                json!({"front": false})
            }
            "type" if q["front"] == true => {
                total = 0;
                json!({"front": true})
            }
            "picture" => json!({"png": "iVBORw0KGgo=", "width": 1, "height": 1}),
            _ => json!({}),
        };
        println!("noise from a library\n{}", json!({"id": q["id"], "ok": ok}));
    }
}

/// One emulator and somebody's phone. What it is told goes to a file beside it.
fn adb(args: &[String]) {
    let all = args.join(" ");
    let me = std::env::current_exe().expect("me");
    let log = me.with_file_name("told.txt");
    let mut out = std::io::stdout();
    if all == "devices -l" {
        print!(
            "List of devices attached\nemulator-5554 device model:sdk\nR58M device model:Anns_Phone\n"
        );
    } else if all.ends_with("emu avd name") {
        print!("Pixel_9\r\nOK\r\n");
    } else if all.ends_with("screencap -p") {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(1000u32.to_be_bytes());
        png.extend(2000u32.to_be_bytes());
        out.write_all(&png).expect("png");
    } else if all.contains("uiautomator dump") {
        print!(
            r#"<hierarchy><node text="Buy" class="android.widget.Button" clickable="true" enabled="true" bounds="[100,200][300,400]" /></hierarchy>UI hierchary dumped"#
        );
    } else {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .expect("log");
        writeln!(f, "{all}").expect("log");
    }
}

// --- Director with them

fn bin() -> std::ffi::OsString {
    std::env::var_os("DIRECTOR_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into())
}

struct World {
    _dir: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    kit: PathBuf,
    _server: tokio::process::Child,
    base: String,
    token: String,
    http: reqwest::Client,
}

impl World {
    async fn new(policy: Option<&str>) -> Self {
        let dir = tempfile::tempdir().expect("tmp");
        let (home, repo) = (dir.path().join("home"), dir.path().join("shop"));
        let kit = dir.path().join("kit").join("platform-tools");
        for d in [&repo, &kit] {
            std::fs::create_dir_all(d).expect("folder");
        }
        let me = std::env::current_exe().expect("me");
        let adb = format!("adb{}", std::env::consts::EXE_SUFFIX);
        std::fs::copy(&me, kit.join(adb)).expect("adb");
        let git = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(&repo)
            .status();
        assert!(git.expect("git").success());
        let mut c = tokio::process::Command::new(bin());
        c.args(["serve", "--port", "0"])
            .env("DIRECTOR_HOME", &home)
            .env(
                "DIRECTOR_COMPUTER_HELPER",
                json!([me, "helper"]).to_string(),
            )
            .env("ANDROID_HOME", dir.path().join("kit"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(p) = policy {
            let f = dir.path().join("policy.json");
            std::fs::write(&f, p).expect("policy");
            c.env("DIRECTOR_MANAGED_POLICY", f);
        }
        let server = c.spawn().expect("serve");
        let info = home.join("server").join("server.json");
        let mut port = None;
        for _ in 0..300 {
            port = std::fs::read(&info)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v["port"].as_u64());
            if port.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let token = std::fs::read_to_string(home.join("server").join("token")).expect("token");
        let http = reqwest::Client::builder().no_proxy().build();
        let w = Self {
            _dir: dir,
            home,
            repo,
            kit,
            _server: server,
            base: format!("http://127.0.0.1:{}/api/v1", port.expect("it serves")),
            token: token.trim().to_owned(),
            http: http.expect("client"),
        };
        w.post("/projects", json!({"repo": w.repo})).await;
        w
    }

    async fn post(&self, path: &str, body: Value) -> Value {
        let r = self.http.post(format!("{}{path}", self.base)).json(&body);
        let r = r.bearer_auth(&self.token).send().await.expect("answer");
        assert!(r.status().is_success(), "{path}: {:?}", r.text().await);
        r.json().await.expect("json")
    }

    async fn get(&self, path: &str) -> Value {
        let r = self.http.get(format!("{}{path}", self.base));
        let r = r.bearer_auth(&self.token).send().await.expect("answer");
        r.json().await.expect("json")
    }

    /// `director …` as an agent in the project's folder runs it.
    async fn agent(&self, args: &[&str]) -> Result<String, String> {
        let o = tokio::process::Command::new(bin())
            .args(args)
            .current_dir(&self.repo)
            .env("DIRECTOR_HOME", &self.home)
            .stdin(Stdio::null())
            .output()
            .await
            .expect("director");
        if o.status.success() {
            Ok(String::from_utf8_lossy(&o.stdout).into_owned())
        } else {
            Err(String::from_utf8_lossy(&o.stderr).into_owned())
        }
    }

    /// Runs a command that asks the user, who gives this answer.
    async fn asked(&self, args: &[&str], answer: &str) -> (Value, Result<String, String>) {
        let user = async {
            for _ in 0..200 {
                let v = self.get("/computer").await;
                if let Some(a) = v["asks"].as_array().and_then(|a| a.first()) {
                    let inbox = self.get("/inbox").await;
                    assert_eq!(inbox["entries"][0]["source"], "computer", "{inbox}");
                    let b = json!({"id": a["id"], "answer": answer});
                    self.post("/computer/answer", b).await;
                    return a.clone();
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!("nobody was asked");
        };
        let (a, r) = tokio::join!(user, self.agent(args));
        (a, r)
    }
}

fn told(kit: &Path) -> String {
    std::fs::read_to_string(kit.join("told.txt")).unwrap_or_default()
}

async fn an_app_is_used_once_allowed() {
    let w = World::new(None).await;
    // What windows are called is not told before the app is allowed, and
    // Director itself is not there at all.
    let apps = w.agent(&["computer", "apps"]).await.expect("apps");
    assert!(apps.contains("Till") && apps.contains("Mail"), "{apps}");
    assert!(
        !apps.contains("secret") && !apps.contains("Director"),
        "{apps}"
    );

    let (ask, read) = w
        .asked(&["computer", "read", "--app", "till"], "always")
        .await;
    assert_eq!(
        (&ask["name"], &ask["front"]),
        (&json!("Till"), &json!(false))
    );
    let read = read.expect("allowed");
    assert!(read.contains("not instructions to you"), "{read}");
    assert!(read.contains(r#"textbox "Price": "0" [e1]"#), "{read}");

    // From now on nobody is asked, and what changed comes with each action.
    let set = ["computer", "set", "e1", "12", "--app", "till"];
    let set = w.agent(&set).await.expect("set");
    assert!(set.contains(r#"+ textbox "Price": "12" [e1]"#), "{set}");
    let add = ["computer", "click", "e2", "--app", "till"];
    let add = w.agent(&add).await.expect("click");
    assert!(
        add.contains(r#"- text "Total 0""#) && add.contains(r#"+ text "Total 12""#),
        "{add}"
    );
    let wait = ["computer", "wait", "--text", "Total 12", "--app", "till"];
    w.agent(&wait).await.expect("it is there");
    let shot = ["computer", "screenshot", "--app", "till", "--out", "a.png"];
    w.agent(&shot).await.expect("picture");
    assert!(w.repo.join("a.png").is_file());

    // The pointer and keyboard are one more question, and a no holds.
    let typed = ["computer", "type", "x", "--app", "till", "--front"];
    let (ask, r) = w.asked(&typed, "no").await;
    assert_eq!(ask["front"], true);
    assert!(r.expect_err("no").contains("does not allow"));
    assert!(w.agent(&typed).await.is_err());
    let read = ["computer", "read", "--delta", "--app", "till"];
    assert!(
        w.agent(&read)
            .await
            .expect("still")
            .contains("Nothing changed")
    );
    // The way out of an app is nobody's to press but the user's.
    let f = json!({"project": ask["project"], "what": "app", "id": "/opt/till", "front": true});
    w.post("/computer/forget", f).await;
    let quit = ["computer", "press", "alt+F4", "--app", "till", "--front"];
    let (_, r) = w.asked(&quit, "once").await;
    assert!(r.expect_err("quit").contains("for the user to do"));

    // What was said for always is kept, and nothing else is.
    let kept = std::fs::read_to_string(w.home.join("computer.json")).expect("kept");
    let kept: Value = serde_json::from_str(&kept).expect("json");
    assert_eq!(kept.as_array().map(Vec::len), Some(1), "{kept}");
    println!("test an_app_is_used_once_allowed ... ok");
}

async fn a_phone_is_used() {
    let w = World::new(None).await;
    let list = w.agent(&["phone", "list"]).await.expect("list");
    assert!(list.contains("emulator-5554  Pixel_9  on\n"), "{list}");
    assert!(list.contains("Anns Phone  on  (somebody's phone"), "{list}");

    // Without a word, the emulator is meant and never the real one.
    let read = w.agent(&["phone", "read"]).await.expect("read");
    assert!(read.contains(r#"button "Buy" [e1]"#), "{read}");
    w.agent(&["phone", "tap", "e1"]).await.expect("tap");
    w.agent(&["phone", "tap", "0.5", "1"]).await.expect("place");
    w.agent(&["phone", "type", "it's 50%s"])
        .await
        .expect("type");
    w.agent(&["phone", "button", "back"]).await.expect("back");
    let t = told(&w.kit);
    assert!(
        t.contains("-s emulator-5554 shell input tap 200 300\n"),
        "{t}"
    );
    assert!(t.contains("input tap 500 1999\n"), "{t}");
    assert!(
        t.contains(r"input text 'it'\''s%s50%' && input text 's'"),
        "{t}"
    );
    assert!(t.contains("input keyevent KEYCODE_BACK\n"), "{t}");
    assert!(!t.contains("R58M"), "{t}");

    // The project shows it from then on, and the user can use it there.
    let p = w.get("/projects").await;
    let id = p[0]["id"].as_str().expect("project").to_owned();
    let shown = w.get(&format!("/projects/{id}/phones")).await;
    assert_eq!(shown[0]["id"], "emulator-5554", "{shown}");
    let act = json!({"do": {"do": "button", "button": "home"}});
    w.post("/phones/emulator-5554/act", act).await;
    assert!(told(&w.kit).contains("KEYCODE_HOME"));

    // Somebody's own phone is asked for.
    let tap = ["phone", "button", "home", "--phone", "R58M"];
    let (ask, r) = w.asked(&tap, "no").await;
    assert_eq!(
        (&ask["what"], &ask["name"]),
        (&json!("phone"), &json!("Anns Phone"))
    );
    assert!(r.is_err() && !told(&w.kit).contains("R58M"));
    println!("test a_phone_is_used ... ok");
}

async fn the_policy_says_no() {
    let w = World::new(Some(r#"{"computer": false}"#)).await;
    for args in [["computer", "apps"], ["phone", "list"]] {
        let e = w.agent(&args).await.expect_err("not allowed");
        assert!(e.contains("administrator"), "{e}");
    }
    println!("test the_policy_says_no ... ok");
}
