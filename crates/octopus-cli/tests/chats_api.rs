//! Chats with an agent through `octopus serve` (O-A14, ADR-071). The agent
//! is this test program under the name `opencode`: started as
//! `opencode acp`, it runs the one test whose name has `acp` in it, which
//! then talks ACP over its pipes.

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

mod talking;
use talking::{Api, git};

fn write(v: &Value) {
    let mut o = std::io::stdout().lock();
    writeln!(o, "\n{v}").expect("stdout");
    o.flush().expect("flush");
}

fn text(session: &Value, t: &str) {
    write(
        &json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session,
        "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}}}}),
    );
}

/// Not a test of its own: the agent, when it is started as one.
#[test]
fn acp() {
    let me = std::env::current_exe().expect("exe");
    if me.file_stem().is_none_or(|n| n != "opencode") {
        return;
    }
    let mut lines = std::io::stdin().lock().lines();
    while let Some(Ok(l)) = lines.next() {
        let m: Value = serde_json::from_str(&l).expect("JSON");
        let p = &m["params"];
        let result = match m["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true,
                "sessionCapabilities": {"resume": {}, "fork": {}, "list": {}}}}),
            // In two pages; one is of a folder in no project.
            "session/list" if p["cursor"].is_null() => json!({"nextCursor": "2", "sessions": [
                {"sessionId": "ses_8", "cwd": std::env::temp_dir(), "title": "Elsewhere"},
                {"sessionId": "../ses", "cwd": std::env::temp_dir()}]}),
            "session/list" => json!({"sessions": [{"sessionId": "ses_7",
                "cwd": std::env::current_dir().expect("cwd"),
                "title": "Fix the list", "updatedAt": "2026-12-24T10:00:00Z"}]}),
            "session/new" => json!({"sessionId": "ses_1"}),
            "session/fork" => json!({"sessionId": "ses_2"}),
            "session/load" => {
                text(&p["sessionId"], "as I said before");
                json!({})
            }
            "session/resume" => json!({}),
            "session/prompt" => {
                let said = p["prompt"][0]["text"].as_str().unwrap_or_default();
                json!({"stopReason": turn(said, &p["sessionId"], &mut lines)})
            }
            _ => continue,
        };
        write(&json!({"jsonrpc": "2.0", "id": m["id"], "result": result}));
    }
    std::process::exit(0);
}

type Lines = std::io::Lines<std::io::StdinLock<'static>>;

/// `write FILE WORDS`, `ask`, `wait`, or a merge it is told to settle.
fn turn(said: &str, session: &Value, lines: &mut Lines) -> &'static str {
    let mut w = said.splitn(3, ' ');
    match (w.next(), w.next(), w.next()) {
        (Some("write"), Some(file), Some(words)) => {
            let words = words.lines().next().unwrap_or_default();
            std::fs::write(file, format!("one\n{words}\nthree\n")).expect("write");
            text(session, &format!("wrote {file}"));
        }
        (Some("ask"), ..) => {
            write(
                &json!({"jsonrpc": "2.0", "id": 9, "method": "session/request_permission",
                "params": {"sessionId": session,
                    "toolCall": {"toolCallId": "t", "title": "Run the tests", "kind": "execute"},
                    "options": [{"optionId": "y", "name": "Allow", "kind": "allow_once"}]}}),
            );
            let l = lines.next().expect("answer").expect("line");
            text(session, &l);
        }
        (Some("wait"), ..) => {
            text(session, "waiting");
            while let Some(Ok(l)) = lines.next() {
                if l.contains("session/cancel") {
                    return "cancelled";
                }
            }
        }
        _ if said.contains("merge") => {
            let here = Path::new(".");
            let _ = std::process::Command::new("git")
                .args(["merge", "main"])
                .stdin(std::process::Stdio::null())
                .output();
            std::fs::write("list.txt", "one\nboth\nthree\n").expect("write");
            git(here, &["commit", "-qam", "both"]);
            text(session, "settled it");
        }
        _ => text(session, &format!("you said {said}")),
    }
    "end_turn"
}

/// What an agent had before is listed by the agent, and goes on in the app.
#[tokio::test(flavor = "multi_thread")]
async fn a_past_conversation_of_any_agent_goes_on_in_the_app() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["opencode"]).await;
    let at = format!("/projects/{}/chats/past", api.id);
    let (code, v) = api.send(&format!("{at}?agent=opencode"), None).await;
    assert_eq!(code, 200, "{v}");
    let ids: Vec<_> = v
        .as_array()
        .expect("list")
        .iter()
        .map(|x| &x["id"])
        .collect();
    assert_eq!(ids, ["ses_8", "ses_7"], "{v}");
    let on = |n: usize| {
        let x = &v[n];
        json!({"agent": "opencode", "session": x["id"], "folder": x["folder"], "title": x["title"]})
    };
    let (code, no) = api.send(&at, Some(on(0))).await;
    assert_eq!(code, 400, "its folder is in no project: {no}");
    let (code, c) = api.send(&at, Some(on(1))).await;
    assert_eq!(code, 200, "{c}");
    assert_eq!(
        (&c["title"], &c["session"]),
        (&json!("Fix the list"), &json!("ses_7"))
    );
    let (_, again) = api.send(&at, Some(on(1))).await;
    assert_eq!(again["id"], c["id"], "one conversation is open once");
    assert_eq!(api.send(&format!("{at}?agent=ante"), None).await.0, 400);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chat_is_talked_to_and_is_there_again_after_a_restart() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["opencode"]).await;
    let l = api.get("/terminals/launchers").await;
    let agents = l["agents"].as_array().expect("agents");
    let of = |id: &str| agents.iter().find(|a| a["id"] == id).expect("agent");
    assert_eq!(of("opencode")["chat"]["ready"], true);
    let more = of("claude")["chat"]["install"].as_str().expect("install");
    assert!(more.starts_with("npm install -g @agentclientprotocol/"));
    assert!(of("ante")["chat"].is_null());

    let c = api
        .open(json!({"agent": "opencode", "prompt": "hello"}))
        .await;
    api.says(&c, "you said hello").await;
    let (code, _) = api
        .send(&api.at("/chats"), Some(json!({"agent": "ante"})))
        .await;
    assert_eq!(code, 400);

    let chat = c["id"].as_str().expect("id");

    // What it asks is in the inbox and on the page of all agents.
    api.act(&c, json!({"act": "say", "text": "ask"})).await;
    let v = api.until(&c, "asks", |v| v["asks"][0]["id"].is_u64()).await;
    let inbox = api.get("/inbox").await;
    let e = &inbox["entries"][0];
    assert_eq!(
        (&e["source"], &e["kind"]),
        (&json!("chat"), &json!("needs_you"))
    );
    assert_eq!(e["detail"], "Run the tests");
    let now = api.get("/agents/now").await;
    assert_eq!(
        (&now[0]["kind"], &now[0]["state"]),
        (&json!("chat"), &json!("needs_you"))
    );
    let reply = json!({"act": "reply", "ask": v["asks"][0]["id"], "reply": {"pick": "y"}});
    api.act(&c, reply).await;
    api.says(&c, "selected").await;

    // What cannot go along is refused.
    let say = |x: Value| {
        let mut v = json!({"act": "say", "text": "look"});
        for (k, y) in x.as_object().expect("object") {
            v[k] = y.clone();
        }
        v
    };
    for f in ["../home/server/token", "nothing.txt"] {
        let why = api.refused(&c, say(json!({"files": [f]}))).await;
        assert!(why.contains("not in its folder"), "{why}");
    }
    let picture = json!({"images": [{"mime": "image/png", "data": "AAAA"}]});
    let why = api.refused(&c, say(picture)).await;
    assert!(why.contains("takes no pictures"), "{why}");
    api.act(&c, say(json!({"files": ["list.txt"]}))).await;
    api.says(&c, "you said look").await;

    // A file of no folder is given to the chat, and to no other.
    let to = api.at(&format!("/chats/{chat}/dropped?name=../notes.txt"));
    let path = api.post(&to, json!("what I noted")).await["path"].clone();
    let file = std::path::PathBuf::from(path.as_str().expect("path"));
    assert_eq!(std::fs::read(&file).expect("kept"), b"\"what I noted\"");
    assert!(
        file.starts_with(tmp.path().join("home/dropped").join(chat)) || cfg!(target_os = "macos")
    );
    api.act(&c, say(json!({"text": "read it", "files": [path]})))
        .await;
    let v = api.says(&c, "you said read it").await;
    assert!(v["entries"].to_string().contains("notes.txt"));

    // Back to an earlier message: what came after it is kept as closed.
    let of = |v: &Value, t: &str| {
        let all = v["entries"].as_array().expect("entries");
        let e = all.iter().find(|e| e["kind"] == "user" && e["text"] == t);
        e.map(|e| e["n"].clone())
    };
    let n = of(&v, "look").expect("said");
    api.act(&c, json!({"act": "rewind", "entry": n})).await;
    let again = api.refused(&c, json!({"act": "rewind", "entry": n})).await;
    assert!(again.contains("not kept any more"), "{again}");
    api.act(&c, json!({"act": "say", "text": "other"})).await;
    let v = api.says(&c, "--- Now the user says").await;
    assert!(of(&v, "hello").is_some() && of(&v, "other").is_some());
    assert!(of(&v, "look").is_none() && of(&v, "read it").is_none());
    let closed = api.get(&api.at("/closed")).await;
    let key = closed[0]["key"].as_str().expect("key").to_owned();
    let path = api.at(&format!("/closed/{key}"));
    let old = api.post(&path, json!({"cols": 80, "rows": 24})).await["chat"].clone();
    assert_ne!(old["id"], c["id"]);
    let v = api
        .until(&old, "kept", |v| {
            v["entries"].to_string().contains("you said read it")
        })
        .await;
    assert!(of(&v, "look").is_some());
    api.act(&old, json!({"act": "close"})).await;

    let named = api.at(&format!("/chats/{chat}/files?q=list"));
    assert_eq!(api.get(&named).await, json!(["list.txt"]));

    // What another agent talks through: its line waits for the user's Enter.
    let b = json!({"agent": "claude", "cols": 120, "rows": 24});
    let t = api.post(&api.at("/chats/install"), b).await;
    assert_eq!(t["kind"], "shell", "{t}");
    let close = format!("/terminals/{}/close", t["id"].as_str().expect("id"));
    api.post(&api.at(&close), json!({})).await;

    // Another goes on with what was said here.
    let h = api.get(&api.at(&format!("/handoff?chat={chat}"))).await;
    assert_eq!(h["from"], "OpenCode");
    assert!(
        h["text"]
            .as_str()
            .is_some_and(|t| t.contains("you said hello"))
    );

    let f = api.act(&c, json!({"act": "fork"})).await;
    assert_ne!(f["id"], c["id"]);
    api.act(&f, json!({"act": "say", "text": "elsewhere"}))
        .await;
    let v = api.says(&f, "you said elsewhere").await;
    assert_eq!(v["session"], "ses_2");
    assert!(v["entries"].to_string().contains("you said hello"));
    api.act(&f, json!({"act": "close"})).await;

    // Written down within a moment, also when Octopus ends without a word.
    tokio::time::sleep(Duration::from_secs(3)).await;
    drop(api);
    let api = Api::start(tmp.path(), &["opencode"]).await;
    let all = api.get(&api.at("/chats")).await;
    assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
    assert_eq!(
        (&all[0]["id"], &all[0]["status"]),
        (&c["id"], &json!("asleep"))
    );
    api.act(&c, json!({"act": "say", "text": "still there"}))
        .await;
    let v = api.says(&c, "you said still there").await;
    let said = v["entries"].to_string();
    assert!(said.contains("you said hello") && !said.contains("as I said before"));

    // It goes on in its own interface, and back in the app.
    let path = api.at(&format!("/chats/{chat}/terminal"));
    let t = api.post(&path, json!({"cols": 80, "rows": 24})).await;
    assert_eq!(
        (&t["agent"], &t["session"]),
        (&json!("opencode"), &json!("ses_1"))
    );
    assert_eq!(api.get(&api.at("/chats")).await, json!([]));
    let file = tmp
        .path()
        .join("home/server/chats")
        .join(format!("{chat}.json"));
    assert!(!file.exists());
    let id = t["id"].as_str().expect("id");
    let c = api
        .post(&api.at(&format!("/terminals/{id}/chat")), json!({}))
        .await;
    let v = api.says(&c, "as I said before").await;
    assert_eq!(v["session"], "ses_1");
    assert_eq!(api.get(&api.at("/terminals")).await, json!([]));
}

/// `octopus` as an agent or a script calls it, in `folder`: what it returned
/// and what it printed.
fn call(tmp: &Path, folder: &Path, by: Option<&str>, args: &[&str]) -> (i32, String) {
    let bin = std::env::var_os("OCTOPUS_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_octopus").into());
    let mut c = std::process::Command::new(bin);
    c.args(args)
        .current_dir(folder)
        .env("OCTOPUS_HOME", tmp.join("home"))
        .env_remove("OCTOPUS_CHAT")
        .env_remove("OCTOPUS_TERMINAL")
        .env_remove("OCTOPUS_AGENT")
        .stdin(std::process::Stdio::null());
    if let Some(id) = by {
        c.env("OCTOPUS_CHAT", id);
    }
    let o = c.output().expect("octopus");
    let said = [o.stdout, o.stderr].concat();
    let said = String::from_utf8_lossy(&said).into_owned();
    (o.status.code().unwrap_or(-1), said)
}

/// One agent begins others, waits for them and reads what they did, without
/// a terminal's screen.
#[tokio::test(flavor = "multi_thread")]
async fn chats_are_led_from_the_command_line() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["opencode"]).await;
    let repo = tmp.path().join("app");
    let run = |args: &[&str]| call(tmp.path(), &repo, None, args);

    let (code, said) = run(&["chat", "new", "opencode", "hello", "you", "--wait"]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("you said hello you"), "{said}");
    let (_, all) = run(&["chat", "list", "--json"]);
    let all: Value = serde_json::from_str(&all).expect("JSON");
    let id = all[0]["id"].as_str().expect("id").to_owned();
    assert_eq!(all[0]["state"], "idle", "{all}");

    // By the start of its id, and by its title.
    assert_eq!(run(&["chat", "rename", &id[..6], "The", "one"]).0, 0);
    let (code, said) = run(&["chat", "say", "the one", "look", "--wait"]);
    assert_eq!((code, said.trim()), (0, "you said look"));
    let (code, said) = run(&["chat", "say", "another", "look"]);
    assert!(code == 2 && said.contains("there is no chat another"));

    // What it asks is for the user to allow, and for another agent to refuse.
    let (code, said) = run(&["chat", "say", &id, "ask", "--wait"]);
    assert_eq!(code, 3, "{said}");
    assert!(said.contains("Run the tests") && said.contains("1. Allow"));
    let (code, said) = call(
        tmp.path(),
        &repo,
        Some("other"),
        &["chat", "reply", &id, "1"],
    );
    assert!(code == 2 && said.contains("only the user"), "{said}");
    assert_eq!(run(&["chat", "reply", &id, "allow"]).0, 0);
    let (code, said) = run(&["chat", "wait", &id]);
    assert!(code == 0 && said.contains("selected"), "{said}");

    // One that works on, and what ends it.
    let (code, _) = run(&["chat", "say", &id, "wait", "--wait", "--timeout", "1"]);
    assert_eq!(code, 4);
    let (code, said) = call(tmp.path(), &repo, Some(&id), &["chat", "wait", &id]);
    assert!(code == 2 && said.contains("wait for itself"), "{said}");
    assert_eq!(run(&["chat", "stop", &id]).0, 0);
    let (_, said) = run(&["chat", "read", &id, "--last", "2"]);
    assert!(said.contains("waiting"), "{said}");
    assert!(!said.contains("you said look"), "{said}");

    // One in a workspace of its own begins the next in the same.
    let args = ["chat", "new", "opencode", "hi", "--new-workspace", "--wait"];
    let (code, said) = run(&args);
    assert_eq!(code, 0, "{said}");
    let (_, all) = run(&["chat", "list", "--json"]);
    let all: Value = serde_json::from_str(&all).expect("JSON");
    let place = all[1]["place"].as_str().expect("place").to_owned();
    let lanes = api.get(&api.at("/lanes")).await;
    let lane = lanes["lanes"].as_array().expect("lanes");
    let lane = lane.iter().find(|l| l["name"] == *place).expect("lane");
    let there = Path::new(lane["path"].as_str().expect("path")).to_owned();
    let (code, said) = call(tmp.path(), &there, None, &["chat", "new", "opencode"]);
    assert_eq!(code, 0, "{said}");
    let c = api.get(&api.at(&format!("/chats/{}", said.trim()))).await;
    assert_eq!(c["place"], json!(place));

    // What an agent says of itself shows on its tile, and what it tells the
    // user in the inbox.
    let (code, said) = call(tmp.path(), &repo, Some(&id), &["note", "half", "way"]);
    assert_eq!(code, 0, "{said}");
    let lanes = api.get(&api.at("/lanes")).await;
    assert_eq!(lanes["notes"][&id]["text"], "half way");
    let tell = [
        "notify",
        "Look",
        "at it",
        "--body",
        "It is\nready",
        "--needs-you",
    ];
    let (code, said) = call(tmp.path(), &repo, Some(&id), &tell);
    assert_eq!(code, 0, "{said}");
    let inbox = api.get("/inbox").await;
    let e = inbox["entries"].as_array().expect("entries").iter();
    let e = e
        .clone()
        .find(|e| e["title"] == "Look at it")
        .expect("entry");
    assert_eq!(e["detail"], "It is ready");
    assert_eq!((&e["source"], &e["of"]), (&json!("chat"), &json!(id)));
    let (_, said) = run(&["inbox"]);
    assert!(said.contains("Look at it"), "{said}");
    assert_eq!(run(&["inbox", "read", "--all"]).0, 0);
    let inbox = api.get("/inbox").await;
    assert_eq!(inbox["needs_you"], 0, "{inbox}");
    for _ in 0..12 {
        run(&["notify", "again"]);
    }
    let (code, said) = run(&["notify", "again"]);
    assert!(code == 2 && said.contains("enough for now"), "{said}");

    assert_eq!(run(&["chat", "close", &id]).0, 0);
    let (_, said) = run(&["chat", "list"]);
    assert!(!said.contains(&id), "{said}");
}

#[tokio::test(flavor = "multi_thread")]
async fn chats_side_by_side_settle_what_collides() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["opencode"]).await;
    let new = |p: &str| json!({"agent": "opencode", "new_workspace": true, "prompt": p});
    let a = api.open(new("write list.txt by-a")).await;
    assert_eq!(a["place"], "opencode-1", "{a}");
    api.says(&a, "wrote list.txt").await;
    let b = api.open(new("write list.txt by-b")).await;
    assert_eq!(b["place"], "opencode-2", "{b}");
    api.says(&b, "wrote list.txt").await;

    let lanes = api.at("/lanes");
    for name in ["opencode-1", "opencode-2"] {
        api.post(&format!("{lanes}/{name}/land"), json!({})).await;
        let mut step = Value::Null;
        for _ in 0..300 {
            step = api.get(&lanes).await["landings"][name].clone();
            if !matches!(step["phase"].as_str(), Some("landing" | "asked")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        assert_eq!(step["phase"], "landed", "{name}: {step}");
    }
    let list = std::fs::read_to_string(tmp.path().join("app/list.txt")).expect("read");
    assert_eq!(list.replace('\r', ""), "one\nboth\nthree\n");
    api.says(&b, "settled it").await;

    // A workspace stays while its chat works, and takes the chat along.
    let gone = format!("{lanes}/opencode-1/remove");
    api.act(&a, json!({"act": "say", "text": "wait"})).await;
    api.until(&a, "works", |v| v["status"] == "working").await;
    let (code, v) = api.send(&gone, Some(json!({"force": true}))).await;
    assert_eq!(code, 409, "{v}");
    api.act(&a, json!({"act": "stop"})).await;
    api.says(&a, "Stopped").await;
    api.post(&gone, json!({"force": true})).await;
    let all = api.get(&api.at("/chats")).await;
    assert_eq!(all.as_array().map(Vec::len), Some(1), "{all}");
    assert_eq!(all[0]["id"], b["id"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_closed_is_opened_again_with_its_conversation() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["opencode"]).await;
    let size = json!({"cols": 80, "rows": 24});

    // One that was never talked to is no loss.
    let c = api.open(json!({"agent": "opencode"})).await;
    api.until(&c, "idle", |v| v["status"] == "idle").await;
    let empty = c["id"].clone();
    api.act(&c, json!({"act": "close"})).await;

    let c = api
        .open(json!({"agent": "opencode", "new_workspace": true, "prompt": "hello"}))
        .await;
    api.says(&c, "you said hello").await;

    // Two that wait become one.
    api.act(&c, json!({"act": "say", "text": "wait"})).await;
    api.until(&c, "work", |v| v["status"] == "working").await;
    let why = api.refused(&c, json!({"act": "send_all"})).await;
    assert!(why.contains("nothing waits"), "{why}");
    for m in ["first", "second"] {
        api.act(&c, json!({"act": "say", "text": m})).await;
    }
    api.act(&c, json!({"act": "send_all"})).await;
    let v = api.says(&c, "you said first").await;
    assert!(
        v["entries"].to_string().contains("first\\n\\nsecond"),
        "{v}"
    );
    assert_eq!(v["queue"], json!([]));

    // OpenCode's own interface has no way to begin with a copy.
    let path = api.at(&format!(
        "/chats/{}/terminal",
        c["id"].as_str().expect("id")
    ));
    let b = json!({"cols": 80, "rows": 24, "copy": true});
    let (code, why) = api.send(&path, Some(b)).await;
    assert_eq!(code, 400, "{why}");

    // Its workspace goes along, and is there again with it.
    let place = c["place"].as_str().expect("place").to_owned();
    let folder = std::path::PathBuf::from(c["folder"].as_str().expect("folder"));
    api.act(&c, json!({"act": "close"})).await;
    let gone = api.at(&format!("/lanes/{place}/remove"));
    api.post(&gone, json!({"force": true})).await;
    assert!(!folder.exists());
    let l = api.get(&api.at("/closed")).await;
    assert_eq!(l.as_array().map(Vec::len), Some(1), "{l}");
    assert!(!l.to_string().contains(empty.as_str().expect("id")));
    assert_eq!(
        (&l[0]["kind"], &l[0]["place"]),
        (&json!("chat"), &json!(place))
    );
    let key = l[0]["key"].as_str().expect("key");
    let path = api.at(&format!("/closed/{key}"));
    let again = api.post(&path, size.clone()).await;
    assert_eq!(again["chat"]["id"], c["id"]);
    assert!(folder.exists());
    api.act(&c, json!({"act": "say", "text": "back"})).await;
    let v = api.says(&c, "you said back").await;
    assert!(v["entries"].to_string().contains("you said hello"));
    assert_eq!(api.send(&path, Some(size.clone())).await.0, 404);
    assert_eq!(api.get(&api.at("/closed")).await, json!([]));

    // An agent in its terminal goes on as well.
    let path = api.at(&format!(
        "/chats/{}/terminal",
        c["id"].as_str().expect("id")
    ));
    let t = api.post(&path, size.clone()).await;
    let close = format!("/terminals/{}/close", t["id"].as_str().expect("id"));
    api.post(&api.at(&close), json!({})).await;
    let l = api.get(&api.at("/closed")).await;
    let key = l[0]["key"].as_str().expect("key");
    let again = api.post(&api.at(&format!("/closed/{key}")), size).await;
    assert_eq!(again["terminal"]["session"], t["session"]);
    assert_eq!(again["terminal"]["place"], json!(place));
}

/// One nobody touched for days is put away by itself, where the user finds
/// it, and one that is asked something is not.
#[tokio::test(flavor = "multi_thread")]
async fn a_chat_nobody_touches_settles_and_comes_back() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["opencode"]).await;
    let mut chats = Vec::new();
    for said in ["old", "new"] {
        let c = api.open(json!({"agent": "opencode", "prompt": said})).await;
        api.says(&c, &format!("you said {said}")).await;
        api.until(&c, "idle", |v| v["status"] == "idle").await;
        chats.push(c);
    }
    let id = |c: &Value| c["id"].as_str().expect("id").to_owned();
    let file = |c| {
        let name = format!("home/server/chats/{}.json", id(c));
        tmp.path().join(name)
    };
    // Both are written down before the server goes.
    let mut v = Value::Null;
    for (c, said) in chats.iter().zip(["old", "new"]).rev() {
        for _ in 0..100 {
            let b = std::fs::read(file(c)).unwrap_or_default();
            v = serde_json::from_slice(&b).unwrap_or_default();
            let all = v["entries"].to_string();
            if v["status"] == "idle" && all.contains(&format!("you said {said}")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    drop(api);
    // It was eight days ago.
    v["at"] = json!(v["at"].as_u64().expect("at") - 8 * 24 * 60 * 60);
    std::fs::write(file(&chats[0]), v.to_string()).expect("write");

    let api = Api::start(tmp.path(), &["opencode"]).await;
    let open = || async {
        let all = api.get(&api.at("/chats")).await;
        let all = all.as_array().expect("chats").clone();
        all.iter().map(id).collect::<Vec<_>>()
    };
    assert_eq!(open().await.len(), 2, "off until the user wants it");
    let (code, _) = api
        .send("/agents/settle", Some(json!({"after_days": 0})))
        .await;
    assert_eq!(code, 400);
    api.post("/agents/settle", json!({"after_days": 7})).await;
    for _ in 0..100 {
        if open().await.len() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(open().await, [id(&chats[1])]);
    let l = api.get(&api.at("/closed")).await;
    let key = l[0]["key"].as_str().expect("key");
    let size = json!({"cols": 80, "rows": 24});
    api.post(&api.at(&format!("/closed/{key}")), size).await;
    // Looked at once more: it is wanted again, however old it is.
    let v = api.post("/agents/settle", json!({"after_days": 7})).await;
    assert_eq!(v, json!({"after_days": 7, "merged": false}));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(open().await.len(), 2);
}
