//! Chats with agents that do not speak ACP themselves (ADR-092), through
//! `director serve` and `director chat-for`.
//!
//! This program also stands in for the agents, under their names, which is
//! why it has a `main` of its own: they are started with their real options.

use std::io::{Read, Write};
use std::time::Duration;

use serde_json::{Value, json};

mod talking;
use talking::Api;

const FIRST: &str = "11111111-1111-4111-8111-111111111111";
const FORKED: &str = "22222222-2222-4222-8222-222222222222";

fn main() {
    let me = std::env::current_exe().expect("exe");
    let args: Vec<String> = std::env::args().skip(1).collect();
    match me.file_stem().and_then(|n| n.to_str()) {
        Some("claude") => return claude(&args),
        Some("codex") => return codex(&args),
        Some("aider") => return aider(&args),
        _ => {}
    }
    if args.iter().any(|a| a == "--list") {
        println!("chat_for: test\n\n4 tests, 0 benchmarks");
        return;
    }
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(async {
            tokio::join!(
                claude_asks_works_and_moves_to_its_terminal(),
                claude_plans_stops_and_branches_off(),
                codex_and_aider_talk_too(),
                claude_goes_on_as_another_account_at_a_limit(),
            )
        });
    println!("\ntest result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
}

fn say(v: &Value) {
    let mut o = std::io::stdout().lock();
    writeln!(o, "{v}").expect("stdout");
    o.flush().expect("flush");
}

/// What follows the option `name`.
fn after<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let i = args.iter().position(|a| a == name)?;
    args.get(i + 1).map(String::as_str)
}

fn stdin() -> String {
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s).expect("stdin");
    s
}

/// `claude -p --output-format stream-json …`; without `-p` its interface,
/// which stays.
fn claude(args: &[String]) {
    if !args.iter().any(|a| a == "-p") {
        println!("the interface of claude {}", args.join(" "));
        std::thread::sleep(Duration::from_secs(120));
        return;
    }
    let prompt = stdin();
    let resumed = after(args, "--resume");
    let fork = args.iter().any(|a| a == "--fork-session");
    let session = if fork {
        FORKED
    } else {
        resumed.unwrap_or(FIRST)
    };
    let mode = after(args, "--permission-mode").unwrap_or("none");
    say(
        &json!({"type": "system", "subtype": "init", "session_id": session,
                "slash_commands": ["review"]}),
    );
    if prompt.contains("signed out") {
        say(
            &json!({"type": "result", "is_error": true, "result": "Not logged in · Please run /login"}),
        );
        std::process::exit(1);
    }
    // How much of its plan the account has left.
    let account = std::env::var("CLAUDE_CONFIG_DIR").unwrap_or_default();
    let has = |job: &str, enough: &[&str]| {
        !prompt.contains(job) || enough.iter().any(|a| account.ends_with(a))
    };
    if !has("big job", &["work", "zeta"]) || !has("huge job", &["zeta"]) {
        say(
            &json!({"type": "result", "is_error": true, "result": "Claude AI usage limit reached|1999999999"}),
        );
        std::process::exit(1);
    }
    let words = |t: &str| {
        say(&json!({"type": "stream_event", "event":
            {"type": "message_start", "message": {"id": "m1"}}}));
        // In two pieces, as it writes.
        let half = t.len() / 2;
        for p in [&t[..half], &t[half..]] {
            say(
                &json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0,
                "delta": {"type": "text_delta", "text": p}}}),
            );
        }
        say(&json!({"type": "assistant", "message": {"id": "m1",
            "content": [{"type": "text", "text": t}],
            "usage": {"input_tokens": 1200}}}));
    };
    let uses = |name: &str, input: Value| {
        say(&json!({"type": "assistant", "message": {"id": "m2",
            "content": [{"type": "tool_use", "id": "t1", "name": name, "input": input}]}}));
    };
    let mut denied = json!([]);
    let command = "npm test";
    let may_run = args
        .iter()
        .any(|a| *a == format!("--allowedTools=Bash({command})"));
    if prompt.contains("wait") {
        words("waiting for you");
        std::thread::sleep(Duration::from_secs(120));
    } else if mode == "plan" {
        uses("ExitPlanMode", json!({"plan": "1. Write planned.txt"}));
    } else if prompt.contains("agrees to the plan") {
        std::fs::write("planned.txt", mode).expect("write");
        words("carried out");
    } else if let Some(file) = prompt.trim().strip_prefix("write ") {
        if mode == "acceptEdits" {
            uses("Write", json!({"file_path": file, "content": "new\n"}));
            std::fs::write(file, "new\n").expect("write");
            say(&json!({"type": "user", "message": {"content":
                [{"type": "tool_result", "tool_use_id": "t1", "content": "File created"}]}}));
            words("wrote it");
        } else {
            words(&format!("only read, in the mode {mode}"));
        }
    } else if may_run {
        words("the tests pass");
    } else if prompt.contains("run the tests") {
        words("I may not run them");
        denied = json!([{"tool_name": "Bash", "tool_use_id": "t2",
                         "tool_input": {"command": command}}]);
    } else {
        let model = after(args, "--model").unwrap_or("usual");
        let effort = after(args, "--effort").unwrap_or("usual");
        let on = resumed.unwrap_or("new");
        words(&format!(
            "you said {} [{on} {model} {effort}]",
            prompt.trim()
        ));
    }
    say(
        &json!({"type": "result", "is_error": false, "session_id": session, "result": "",
        "permission_denials": denied, "modelUsage": {"m": {"contextWindow": 200_000}}}),
    );
}

fn codex(args: &[String]) {
    if args.first().is_some_and(|a| a == "debug") {
        let of = |id: &str| {
            json!({"slug": id, "display_name": id.to_uppercase(), "visibility": "list",
            "supported_reasoning_levels": [{"effort": "low"}, {"effort": "ultra"}]})
        };
        return say(&json!({"models": [of("gpt-a"), of("gpt-b")]}));
    }
    let prompt = stdin();
    let picture = args.iter().find_map(|a| a.strip_prefix("--image="));
    let picture = picture.map(|p| std::fs::read(p).expect("the picture").len());
    let on = after(args, "resume").is_some();
    say(&json!({"type": "thread.started", "thread_id": FIRST}));
    let c = |status: &str| {
        json!({"id": "item_0", "type": "command_execution", "command": "ls",
        "aggregated_output": "list.txt", "status": status})
    };
    say(&json!({"type": "item.started", "item": c("in_progress")}));
    say(&json!({"type": "item.completed", "item": c("completed")}));
    let model = after(args, "-m").unwrap_or("usual");
    let text = format!("you said {} [{on} {model} {picture:?}]", prompt.trim());
    say(&json!({"type": "item.completed", "item":
        {"id": "item_1", "type": "agent_message", "text": text}}));
    say(&json!({"type": "turn.completed", "usage": {}}));
}

fn aider(args: &[String]) {
    let message = after(args, "--message").expect("a message");
    let knows = message.contains("my name is Ada");
    println!("\u{1b}[32mknows the name: {knows}\u{1b}[0m");
}

fn texts(v: &Value) -> Vec<String> {
    let all = v["entries"].as_array().expect("entries").iter();
    all.filter(|e| e["kind"] == "agent")
        .filter_map(|e| e["text"].as_str())
        .map(str::to_owned)
        .collect()
}

/// Answers what the chat asks next, whose title has `title` in it.
async fn answer(api: &Api, chat: &Value, title: &str, pick: &str) {
    let v = api
        .until(chat, title, |v| {
            v["asks"][0]["title"]
                .as_str()
                .is_some_and(|t| t.contains(title))
        })
        .await;
    let reply = json!({"act": "reply", "ask": v["asks"][0]["id"], "reply": {"pick": pick}});
    api.act(chat, reply).await;
}

async fn tell(api: &Api, chat: &Value, text: &str) {
    api.act(chat, json!({"act": "say", "text": text})).await;
}

async fn claude_asks_works_and_moves_to_its_terminal() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["claude"]).await;
    let l = api.get("/terminals/launchers").await;
    let mut agents = l["agents"].as_array().expect("agents").iter();
    let its = &agents.find(|a| a["id"] == "claude").expect("claude")["chat"];
    assert_eq!(its["ready"], true, "it talks without another program");
    assert!(its["install"].is_string(), "which is offered still");

    let c = api
        .open(json!({"agent": "claude", "permissions": "ask"}))
        .await;
    let v = api.until(&c, "is there", |v| v["status"] == "idle").await;
    assert!(v["session"].is_null(), "nothing was said: {v}");
    let set = |id: &str, to: &str| json!({"act": "set", "setting": id, "value": to});
    api.act(&c, set("model", "opus")).await;
    api.act(&c, set("effort", "high")).await;
    tell(&api, &c, "hello").await;
    answer(&api, &c, "change files for this message", "no").await;
    let v = api.says(&c, "you said hello").await;
    assert_eq!(texts(&v), ["you said hello [new opus high]"], "told once");
    assert_eq!(
        (&v["session"], &v["size"]),
        (&json!(FIRST), &json!(200_000))
    );
    assert_eq!(v["commands"][0]["name"], "review");

    // Without a yes it only reads.
    tell(&api, &c, "write a.txt").await;
    answer(&api, &c, "change files", "no").await;
    api.says(&c, "only read, in the mode default").await;
    assert!(!tmp.path().join("app/a.txt").exists());
    tell(&api, &c, "write a.txt").await;
    answer(&api, &c, "change files", "once").await;
    let v = api.says(&c, "wrote it").await;
    let mut all = v["entries"].as_array().expect("entries").iter();
    let edit = all.find(|e| e["does"] == "edit").expect("the edit");
    assert_eq!(edit["status"], "completed");
    assert_eq!(edit["diffs"][0]["new"], "new\n");

    // What it was refused is asked after, and it goes on.
    api.act(&c, json!({"act": "permissions", "mode": "edits"}))
        .await;
    tell(&api, &c, "run the tests").await;
    answer(&api, &c, "npm test", "once").await;
    let v = api.says(&c, "the tests pass").await;
    let title = v["title"].clone();
    assert!(title.is_string());
    assert!(v["asks"].as_array().is_some_and(Vec::is_empty));

    // One conversation, in the app and in its own interface.
    let chat = c["id"].as_str().expect("id");
    let path = api.at(&format!("/chats/{chat}/terminal"));
    let t = api.post(&path, json!({"cols": 80, "rows": 24})).await;
    assert_eq!(t["session"], FIRST, "{t}");
    let id = t["id"].as_str().expect("id");
    let kept = tmp.path().join("home/server/chats/in-terminals");
    let kept = kept.join(format!("{id}.json"));
    assert!(kept.exists());
    let c = api
        .post(&api.at(&format!("/terminals/{id}/chat")), json!({}))
        .await;
    // What was said before is there again, under the same name.
    assert_eq!((&c["title"], &t["title"]), (&title, &title));
    let v = api.says(&c, "It was in its terminal in between").await;
    assert!(v["entries"].to_string().contains("the tests pass"), "{v}");
    assert!(!kept.exists());
    tell(&api, &c, "back again").await;
    api.says(&c, &format!("you said back again [{FIRST}")).await;
}

async fn claude_plans_stops_and_branches_off() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["claude"]).await;
    let c = api
        .open(json!({"agent": "claude", "permissions": "edits"}))
        .await;
    let plan = json!({"act": "set", "setting": "mode", "value": "plan"});
    api.until(&c, "is there", |v| v["status"] == "idle").await;
    api.act(&c, plan).await;
    tell(&api, &c, "think about it").await;
    answer(&api, &c, "Carry out this plan", "once").await;
    let v = api.says(&c, "carried out").await;
    assert!(v["entries"].to_string().contains("1. Write planned.txt"));
    let mode = std::fs::read_to_string(tmp.path().join("app/planned.txt"));
    assert_eq!(mode.expect("the file"), "acceptEdits");
    let mut set = v["settings"].as_array().expect("settings").iter();
    assert_eq!(
        set.find(|s| s["id"] == "mode").expect("mode")["now"],
        "work"
    );

    // Its run ends with a stop, and the chat goes on.
    tell(&api, &c, "wait").await;
    api.until(&c, "waits", |v| {
        v["entries"].to_string().contains("waiting for you")
    })
    .await;
    api.act(&c, json!({"act": "stop"})).await;
    api.says(&c, "Stopped").await;
    tell(&api, &c, "more").await;
    api.says(&c, "you said more").await;

    let f = api.act(&c, json!({"act": "fork"})).await;
    tell(&api, &f, "another way").await;
    let v = api.says(&f, "you said another way").await;
    assert_eq!(v["session"], FORKED);

    tell(&api, &c, "signed out").await;
    let v = api
        .until(&c, "sign in", |v| v["status"] == "needs_sign_in")
        .await;
    assert!(v["entries"].to_string().contains("/login"), "{v}");
}

/// At the limit of one account it goes on as another, first when the user
/// says so and then by itself.
async fn claude_goes_on_as_another_account_at_a_limit() {
    let tmp = tempfile::tempdir().expect("tmp");
    for a in ["work", "zeta"] {
        let d = tmp.path().join("home/accounts/claude").join(a);
        std::fs::create_dir_all(d).expect("account");
    }
    let api = Api::start(tmp.path(), &["claude"]).await;
    let c = api
        .open(json!({"agent": "claude", "permissions": "edits"}))
        .await;
    tell(&api, &c, "hello").await;
    api.says(&c, "you said hello").await;
    tell(&api, &c, "a big job").await;
    let v = api.until(&c, "a limit", |v| v["paused"] == true).await;
    assert_eq!(v["limited"]["until"], 1_999_999_999_u64, "{v}");
    assert_eq!(v["queue"][0]["text"], "a big job");
    let chat = c["id"].as_str().expect("id");
    let at = api.at(&format!("/chats/{chat}/accounts"));
    let a = api.get(&at).await;
    assert_eq!(
        a,
        json!({"now": null, "others": ["work", "zeta"], "switch": false})
    );
    api.act(&c, json!({"act": "at_new_limit", "on": true}))
        .await;

    let to = |a: &str| json!({"act": "account", "account": a, "always": true});
    let why = api.refused(&c, to("nobody")).await;
    assert!(why.contains("no Claude Code account nobody"), "{why}");
    api.act(&c, to("work")).await;
    // It has none of the conversation there, and is told.
    let v = api.says(&c, "Now the user says").await;
    let last = texts(&v).pop().expect("words");
    assert!(last.contains("you said hello [new"), "{last}");
    assert!(last.contains("a big job [new"), "{last}");
    assert!(v["limited"].is_null());
    let now = api.get("/agents/claude/account").await;
    assert_eq!(
        (&now["now"], &now["switch"]),
        (&json!("work"), &json!(true)),
        "others start as it too: {now}"
    );
    tell(&api, &c, "thanks").await;
    api.says(&c, &format!("you said thanks [{FIRST}")).await;

    // By itself, and past the one that has nothing left.
    tell(&api, &c, "a huge job").await;
    let v = api.says(&c, "It goes on as zeta").await;
    assert!(v["entries"].to_string().contains("It goes on as work"));
    let v = api
        .until(&c, "done", |v| {
            let done = |t: &String| t.contains("a huge job [new");
            v["status"] == "idle" && texts(v).last().is_some_and(done)
        })
        .await;
    assert_eq!(v["paused"], false);
    assert!(api.get(&at).await["others"] == json!([]), "nobody is left");
    // How it starts is another matter.
    let how = json!({"permissions": "edits"});
    api.post("/agents/claude/settings", how).await;
    let now = api.get("/agents/claude/account").await;
    assert_eq!(now["switch"], true);
    let off = json!({"on": false});
    api.post("/agents/claude/switching", off.clone()).await;
    let (code, _) = api.send("/agents/aider/switching", Some(off)).await;
    assert_eq!(code, 400);

    // One more is signed in to with the agent itself, once the user says so.
    let who = |a: &str, n: &str| json!({"agent": a, "account": n, "cols": 90, "rows": 20});
    let at = api.at("/sign-in");
    let t = api.post(&at, who("claude", "home")).await;
    assert_eq!(t["running"], true, "{t}");
    for (a, n) in [
        ("claude", "x & calc"),
        ("claude", "../x"),
        ("aider", "home"),
    ] {
        let (code, v) = api.send(&at, Some(who(a, n))).await;
        assert_eq!(code, 400, "{a} {n}: {v}");
    }
}

async fn codex_and_aider_talk_too() {
    let tmp = tempfile::tempdir().expect("tmp");
    let agents = ["codex", "aider"];
    let api = Api::start(tmp.path(), &agents).await;
    let c = api
        .open(json!({"agent": "codex", "permissions": "edits"}))
        .await;
    let v = api.until(&c, "is there", |v| v["status"] == "idle").await;
    let said = v["settings"].to_string();
    assert!(said.contains("GPT-B"), "{said}");
    let model = json!({"act": "set", "setting": "model", "value": "gpt-b"});
    api.act(&c, model).await;
    let picture = json!([{"mime": "image/png", "data": "aGVsbG8="}]);
    api.act(&c, json!({"act": "say", "text": "look", "images": picture}))
        .await;
    let v = api.says(&c, "you said look [false gpt-b Some(5)]").await;
    let mut all = v["entries"].as_array().expect("entries").iter();
    let ran = all.find(|e| e["kind"] == "tool").expect("the command");
    assert_eq!(
        (&ran["command"], &ran["output"]),
        (&json!("ls"), &json!("list.txt"))
    );
    tell(&api, &c, "on").await;
    api.says(&c, "you said on [true gpt-b None]").await;

    // It keeps nothing itself, and is told, also by a new program.
    let a = api
        .open(json!({"agent": "aider", "permissions": "full", "new_workspace": true}))
        .await;
    tell(&api, &a, "my name is Ada").await;
    api.says(&a, "knows the name: true").await;
    api.act(&a, json!({"act": "sleep"})).await;
    tell(&api, &a, "who am I").await;
    let v = api.until(&a, "answers", |v| {
        v["status"] == "idle" && texts(v).len() == 2
    });
    let v = v.await;
    assert_eq!(texts(&v)[1].trim(), "knows the name: true");
    let chat = a["id"].as_str().expect("id");
    let path = api.at(&format!("/chats/{chat}/terminal"));
    let (code, v) = api.send(&path, Some(json!({"cols": 80, "rows": 24}))).await;
    assert_eq!(code, 400, "its terminal does not know the talk: {v}");
}
