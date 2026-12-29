//! Chats with a stand-in agent: this test program, started once more, talks
//! ACP over its own pipes.

use std::io::{BufRead, Write};

use super::*;

const STAND_IN: &str = "OCTOPUS_TEST_ACP";

/// Not a test of its own: the stand-in agent, when it is started as that.
#[test]
fn stand_in() {
    let Ok(how) = std::env::var(STAND_IN) else {
        return;
    };
    let mut agent = StandIn {
        how,
        lines: std::io::stdin().lock().lines(),
        next: 100,
    };
    while let Some(m) = agent.hear() {
        agent.serve(&m);
    }
    std::process::exit(0);
}

struct StandIn {
    how: String,
    lines: std::io::Lines<std::io::StdinLock<'static>>,
    next: u64,
}

impl StandIn {
    fn is(&self, w: &str) -> bool {
        self.how.split(' ').any(|x| x == w)
    }

    fn hear(&mut self) -> Option<Value> {
        let l = self.lines.next()?.ok()?;
        Some(serde_json::from_str(&l).expect("JSON"))
    }

    fn write(v: &Value) {
        let mut o = std::io::stdout().lock();
        // The test program has begun a line of its own.
        writeln!(o, "\n{v}").expect("stdout");
        o.flush().expect("flush");
    }

    fn update(u: &Value) {
        Self::write(&json!({"jsonrpc": "2.0", "method": "session/update",
            "params": {"sessionId": "s1", "update": u}}));
    }

    fn text(kind: &str, t: &str) {
        Self::update(&json!({"sessionUpdate": kind, "content": {"type": "text", "text": t}}));
    }

    fn call(&mut self, method: &str, params: &Value) -> Value {
        self.next += 1;
        Self::write(
            &json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}),
        );
        loop {
            let m = self.hear().expect("an answer");
            if m["id"] == self.next && m["method"].is_null() {
                return m;
            }
        }
    }

    fn serve(&mut self, m: &Value) {
        let p = &m["params"];
        let ok = |v: Value| Self::write(&json!({"jsonrpc": "2.0", "id": m["id"], "result": v}));
        let no = |c: i64, w: &str| {
            Self::write(
                &json!({"jsonrpc": "2.0", "id": m["id"], "error": {"code": c, "message": w}}),
            );
        };
        let signed_in = || Path::new("signed-in").exists();
        let options = json!([
            {"id": "model", "name": "Model", "category": "model", "type": "select",
             "currentValue": "small",
             "options": [{"value": "small", "name": "Small"}, {"value": "big", "name": "Big"}]},
            {"id": "fast", "name": "Fast", "type": "boolean", "currentValue": false}]);
        match m["method"].as_str().unwrap_or_default() {
            "initialize" if self.is("dies") => {
                eprintln!("no such model here");
                std::process::exit(3);
            }
            "initialize" => {
                let more = if self.is("loads") {
                    json!({})
                } else {
                    json!({"resume": {}, "fork": {}})
                };
                ok(json!({
                    "protocolVersion": if self.is("old") { 9 } else { 1 },
                    "agentCapabilities": {
                        "loadSession": self.is("loads"),
                        "promptCapabilities": {"image": true},
                        "sessionCapabilities": more},
                    "authMethods": [{"id": "web", "name": "In the browser"},
                                    {"id": "tui", "name": "In a terminal", "type": "terminal"}]}));
            }
            "authenticate" => {
                std::fs::write("signed-in", "").expect("write");
                ok(json!({}));
            }
            "session/new" if self.is("locked") && !signed_in() => no(-32000, "Sign in first"),
            "session/new" => ok(json!({"sessionId": "s1", "configOptions": options})),
            "session/resume" if self.is("forgets") => no(-32002, "no such session"),
            "session/resume" => ok(json!({"configOptions": options})),
            "session/load" => {
                Self::text("user_message_chunk", "from before");
                Self::text("agent_message_chunk", "I know");
                ok(json!({"configOptions": options}));
            }
            "session/fork" => ok(json!({"sessionId": "s1", "configOptions": options})),
            "session/set_config_option" => {
                let kept = Path::new("options.json");
                let mut o: Value = std::fs::read(kept)
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or(options);
                for x in o.as_array_mut().expect("list") {
                    if x["id"] == p["configId"] {
                        x["currentValue"] = p["value"].clone();
                    }
                }
                std::fs::write(kept, o.to_string()).expect("write");
                ok(json!({"configOptions": o}));
            }
            "session/prompt" if self.is("spent") => {
                Self::text(
                    "agent_message_chunk",
                    "You've hit your session limit · resets 3pm",
                );
                ok(json!({"stopReason": "end_turn"}));
            }
            "session/prompt" if self.is("half") => {
                Self::text("agent_message_chunk", "I did the first part");
                no(-32603, "Claude AI usage limit reached|1799000000");
            }
            "session/prompt" => {
                let said = p["prompt"][0]["text"].as_str().unwrap_or_default();
                match self.turn(said, p) {
                    Ok(stop) => ok(json!({"stopReason": stop})),
                    Err(w) => no(-32603, w),
                }
            }
            _ => {}
        }
    }

    /// Does what it is told; gives why the turn ended.
    fn turn(&mut self, said: &str, p: &Value) -> Result<&'static str, &'static str> {
        let mut words = said.split(' ');
        match words.next().unwrap_or_default() {
            "fail" => return Err("the model is overloaded"),
            "die" => std::process::exit(4),
            "hang" => {
                Self::text("agent_message_chunk", "working");
                while let Some(m) = self.hear() {
                    if m["method"] == "session/cancel" && !self.is("deaf") {
                        return Ok("cancelled");
                    }
                }
            }
            // may KIND PATH [KIND]: asks whether it may.
            "may" => {
                let kind = words.next().unwrap_or("other");
                let path = words.next().unwrap_or("a.txt");
                Self::update(&json!({"sessionUpdate": "tool_call", "toolCallId": "t1",
                    "title": format!("{kind} {path}"), "kind": kind, "status": "pending",
                    "locations": [{"path": path}]}));
                let mut tc = json!({"toolCallId": "t1"});
                if let Some(k) = words.next() {
                    tc["kind"] = json!(k);
                }
                let options = json!([
                    {"optionId": "y", "name": "Allow", "kind": "allow_once"},
                    {"optionId": "a", "name": "Always", "kind": "allow_always"},
                    {"optionId": "n", "name": "Reject", "kind": "reject_once"}]);
                let a = self.call(
                    "session/request_permission",
                    &json!({"sessionId": "s1", "toolCall": tc, "options": options}),
                );
                let o = &a["result"]["outcome"];
                Self::text(
                    "agent_message_chunk",
                    &format!("got {}", o["optionId"].as_str().unwrap_or("nothing")),
                );
                if o["outcome"] == "cancelled" {
                    return Ok("cancelled");
                }
            }
            "form" => {
                let a = self.call(
                    "elicitation/create",
                    &json!({"sessionId": "s1", "mode": "form", "message": "Which way?",
                        "requestedSchema": {"type": "object", "required": ["way"], "properties": {
                            "way": {"type": "string", "enum": ["left", "right"]}}}}),
                );
                Self::text("agent_message_chunk", &a["result"].to_string());
            }
            "all" => Self::text("agent_message_chunk", &p["prompt"].to_string()),
            _ => {
                Self::text("agent_message_chunk", "you said ");
                Self::text("agent_message_chunk", said);
            }
        }
        Ok("end_turn")
    }
}

fn about(folder: &Path, permissions: Mode) -> About {
    About {
        id: "c1".into(),
        agent: "claude".into(),
        name: "Stand-in".into(),
        owner: "p".into(),
        place: None,
        folder: folder.to_path_buf(),
        permissions,
        account: None,
        started_at: 1,
    }
}

fn launcher(how: &str) -> Launcher {
    let how = how.to_owned();
    Box::new(move |_| {
        Ok(Launch {
            exe: std::env::current_exe().map_err(|e| e.to_string())?,
            args: ["chat::tests::stand_in", "--exact", "--nocapture"]
                .map(str::to_owned)
                .to_vec(),
            env: vec![(STAND_IN.to_owned(), how.clone().into())],
            servers: BTreeMap::new(),
            bridged: false,
        })
    })
}

fn turns() -> Arc<tokio::sync::Mutex<()>> {
    Arc::new(tokio::sync::Mutex::new(()))
}

fn chat_in(folder: &Path, how: &str, m: Mode) -> Arc<Chat> {
    Chat::open(Talk::new(about(folder, m)), launcher(how), turns(), false)
}

fn msg(text: &str) -> Message {
    Message {
        text: text.into(),
        ..Message::default()
    }
}

async fn until(c: &Chat, what: &str, is: impl Fn(&Talk) -> bool) -> Talk {
    let end = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        let mut seen = c.watch();
        seen.borrow_and_update();
        let t = c.talk();
        if is(&t) {
            return t;
        }
        assert!(
            tokio::time::Instant::now() < end,
            "{what}: {:?} {:?} {:?}",
            t.head.status,
            t.head.problem,
            t.entries
        );
        let _ = tokio::time::timeout(Duration::from_millis(500), seen.changed()).await;
    }
}

async fn idle(c: &Chat) -> Talk {
    until(c, "idle", |t| {
        t.head.status == Status::Idle && (t.queue.is_empty() || t.head.paused)
    })
    .await
}

fn says(t: &Talk, w: &str) -> bool {
    t.entries.iter().any(|e| match &e.entry {
        Entry::Agent { text } | Entry::Notice { text, .. } => text.contains(w),
        Entry::Asked { answer, .. } => answer.contains(w),
        _ => false,
    })
}

#[tokio::test]
async fn it_talks_and_goes_on_after_it_slept() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "", Mode::Ask);
    c.say(msg("hello there"), false).expect("say");
    let t = idle(&c).await;
    assert!(says(&t, "you said hello there"), "{:?}", t.entries);
    assert_eq!(t.head.title.as_deref(), Some("hello there"));
    assert_eq!(t.head.session.as_deref(), Some("s1"));

    c.set("model", json!("big")).await.expect("set");
    assert!(c.set("model", json!("huge")).await.is_err());
    assert!(c.set("fast", json!("yes")).await.is_err());
    c.set("fast", json!(true)).await.expect("set");

    c.sleep().await.expect("sleep");
    assert_eq!(c.head().status, Status::Asleep);
    c.say(msg("again"), false).expect("say");
    let t = idle(&c).await;
    assert!(says(&t, "you said again"));
    // Its new program has what the user set.
    assert_eq!(t.head.settings[0].now, "big");
    assert_eq!(t.head.settings[1].now, true);
    c.close().await;
}

#[tokio::test]
async fn what_waits_can_be_changed_and_stops_after_a_failure() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "", Mode::Ask);
    c.say(msg("fail now"), false).expect("say");
    for m in ["one", "two", "three"] {
        c.say(msg(m), false).expect("say");
    }
    let t = until(&c, "paused", |t| t.head.paused && !t.head.status.is_busy()).await;
    assert!(says(&t, "overloaded"));
    let ids: Vec<u64> = t.queue.iter().map(|m| m.id).collect();
    assert_eq!(ids.len(), 3);
    c.edit(ids[0], Some("first".into())).expect("edit");
    c.edit(ids[1], None).expect("remove");
    c.move_to(ids[2], 0).expect("move");
    assert!(c.edit(ids[1], None).is_err());
    c.go_on();
    let t = idle(&c).await;
    let said: Vec<&str> = t
        .entries
        .iter()
        .filter_map(|e| match &e.entry {
            Entry::User { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(said, ["fail now", "three", "first"]);
    c.close().await;
}

/// A chat that stops at the limit of one account goes on as another, which
/// is told what was said.
#[tokio::test]
async fn it_goes_on_as_another_account_at_a_limit() {
    let d = tempfile::tempdir().expect("dir");
    let by_account = |first: &'static str| -> Launcher {
        Box::new(move |a| launcher(if a.account.is_none() { first } else { "" })(a))
    };
    let other = || Some(("CODEX_HOME".to_owned(), d.path().join("other")));
    let said = |t: &Talk| {
        let user = |e: &&Kept| matches!(e.entry, Entry::User { .. });
        t.entries.iter().filter(user).count()
    };
    for (how, until, waits) in [
        ("spent", None, "fix it"),
        ("half", Some(1_799_000_000), "Go on where you stopped."),
    ] {
        let t = Talk::new(about(d.path(), Mode::Ask));
        let c = Chat::open(t, by_account(how), turns(), false);
        c.say(msg("fix it"), false).expect("say");
        let t = idle(&c).await;
        let l = t.head.limited.clone().expect("limited");
        assert_eq!((l.until, t.head.paused), (until, true), "{how}");
        assert_eq!(t.queue[0].text, waits);

        assert_eq!(c.at_new_limit(true).is_ok(), until.is_some(), "{how}");
        c.limit_ends(Some(7));
        c.at_new_limit(true).expect("it is known now");
        let l = c.head().limited.expect("limited");
        assert_eq!((l.until, l.goes_on), (until.or(Some(7)), true));

        c.go_as(other(), "work").await.expect("go on");
        let t = until_said(&c, "Now the user says").await;
        assert!(says(&t, "It goes on as work"), "{how}");
        assert!(says(&t, "What was said before"), "{how}");
        assert!(says(&t, waits), "{how}");
        assert_eq!(says(&t, "I did the first part"), how == "half");
        assert_eq!(t.head.limited, None);
        // What is said again is not shown twice.
        assert_eq!(said(&t), if how == "half" { 2 } else { 1 }, "{how}");
        c.say(msg("and now"), false).expect("say");
        let t = until_said(&c, "you said and now").await;
        assert!(!t.retell, "it knows it now");
        c.close().await;
    }
}

/// Whoever watches a chat has to see that it is at a limit again, also when
/// the next account ends within the same second.
#[tokio::test]
async fn one_limit_right_after_another_is_a_new_one() {
    let d = tempfile::tempdir().expect("dir");
    let c = Chat::open(
        Talk::new(about(d.path(), Mode::Ask)),
        Box::new(|a| launcher("spent")(a)),
        turns(),
        false,
    );
    c.say(msg("fix it"), false).expect("say");
    let first = idle(&c).await.head.limited.expect("limited");
    let other = ("CODEX_HOME".to_owned(), d.path().join("other"));
    c.go_as(Some(other), "work").await.expect("go on");
    let t = until(&c, "a limit again", |t| {
        t.head.status == Status::Idle && t.head.limited.is_some()
    })
    .await;
    assert_ne!(t.head.limited.expect("limited").n, first.n);
    c.close().await;
}

/// Whoever follows a chat forgets what the user went back over, although
/// what is said next has higher numbers.
#[tokio::test]
async fn it_goes_back_to_an_earlier_message() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "", Mode::Ask);
    for m in ["one", "two", "three"] {
        c.say(msg(m), false).expect("say");
        until_said(&c, &format!("you said {m}")).await;
    }
    let t = c.talk();
    let is = |e: &&Kept| matches!(&e.entry, Entry::User { text, .. } if text == "two");
    let n = t.entries.iter().find(is).expect("said").n;
    assert!(c.back_to(n + 1).await.is_err(), "that is the agent's");
    let was = c.back_to(n).await.expect("back");
    assert!(says(&was, "you said three") && was.head.session.is_some());

    let seen = c.view(t.rev);
    let all = seen["entries"].to_string();
    assert_eq!(seen["whole"], true);
    assert!(
        all.contains("you said one") && !all.contains("two"),
        "{all}"
    );
    let now = c.talk();
    assert!(now.retell && now.head.session.is_none());
    assert_eq!(c.view(now.rev)["whole"], false);
    let first = now
        .entries
        .iter()
        .find(|e| matches!(e.entry, Entry::User { .. }));
    c.back_to(first.expect("one").n)
        .await
        .expect("to the start");
    assert!(!c.talk().retell, "there is nothing to tell");
    c.close().await;
}

async fn until_said(c: &Chat, w: &str) -> Talk {
    until(c, w, |t| t.head.status == Status::Idle && says(t, w)).await
}

#[tokio::test]
async fn it_is_stopped_and_steered() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "", Mode::Ask);
    c.say(msg("hang"), false).expect("say");
    until(&c, "works", |t| says(t, "working")).await;
    c.say(msg("later"), false).expect("say");
    // What is said now comes first, and the rest after it.
    c.say(msg("now"), true).expect("say");
    let t = idle(&c).await;
    assert!(says(&t, "you said now") && says(&t, "you said later"));
    c.say(msg("hang"), false).expect("say");
    until(&c, "works", |t| t.head.status == Status::Working).await;
    c.say(msg("kept"), false).expect("say");
    c.stop().await;
    let t = until(&c, "stopped", |t| !t.head.status.is_busy()).await;
    assert!(t.head.paused && t.queue.len() == 1);
    c.close().await;

    // One that does not listen is ended the second time.
    let c = chat_in(d.path(), "deaf", Mode::Ask);
    c.say(msg("hang"), false).expect("say");
    until(&c, "works", |t| says(t, "working")).await;
    c.stop().await;
    assert!(c.head().stopping);
    c.stop().await;
    let t = until(&c, "ended", |t| t.head.status == Status::Asleep).await;
    assert!(says(&t, "its program ended"));
    c.close().await;
}

#[tokio::test]
async fn it_asks_unless_it_was_allowed() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "", Mode::Ask);
    c.say(msg("may edit a.txt"), false).expect("say");
    let t = until(&c, "asks", |t| !t.head.asks.is_empty()).await;
    let a = &t.head.asks[0];
    assert_eq!(
        (a.title.as_str(), a.does.as_deref()),
        ("edit a.txt", Some("edit"))
    );
    assert!(c.reply(a.id, Reply::Pick("zz".into())).is_err());
    c.reply(a.id, Reply::Pick("n".into())).expect("reply");
    assert!(c.reply(a.id, Reply::Pick("n".into())).is_err());
    let t = idle(&c).await;
    assert!(says(&t, "got n") && says(&t, "Reject"));

    // Edits of the folder need no answer; anything else does.
    c.set_permissions(Mode::Edits);
    c.say(msg("may edit a.txt"), false).expect("say");
    until(&c, "allowed", |t| says(t, "got y")).await;
    let outside = if cfg!(windows) {
        "C:/other.txt"
    } else {
        "/other.txt"
    };
    for m in [
        format!("may edit {outside}"),
        "may execute a.txt".into(),
        // It said one kind first and asks with another.
        "may execute a.txt edit".into(),
        "may switch_mode a.txt".into(),
    ] {
        idle(&c).await;
        c.say(msg(&m), false).expect("say");
        let t = until(&c, &m, |t| !t.head.asks.is_empty()).await;
        c.reply(t.head.asks[0].id, Reply::Pick("n".into()))
            .expect("reply");
    }
    idle(&c).await;
    c.set_permissions(Mode::Full);
    c.say(msg("may execute a.txt"), false).expect("say");
    idle(&c).await;
    c.say(msg("may switch_mode a.txt"), false).expect("say");
    until(&c, "its plan is the user's", |t| !t.head.asks.is_empty()).await;
    // A question has no answer once it was stopped.
    c.stop().await;
    let t = idle(&c).await;
    assert!(says(&t, "got nothing") && says(&t, "Stopped before an answer"));
    c.close().await;
}

#[tokio::test]
async fn it_has_a_question_with_a_form() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "", Mode::Full);
    c.say(msg("form"), false).expect("say");
    let t = until(&c, "asks", |t| !t.head.asks.is_empty()).await;
    let id = t.head.asks[0].id;
    let e = c.reply(id, Reply::Fill(Map::new())).expect_err("empty");
    assert!(e.contains("way"), "{e}");
    let v = json!({"way": "left"}).as_object().cloned().expect("object");
    c.reply(id, Reply::Fill(v)).expect("reply");
    let t = idle(&c).await;
    assert!(says(&t, r#""way":"left""#) && says(&t, "way: left"));
    c.close().await;
}

#[tokio::test]
async fn it_signs_in_first() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "locked", Mode::Ask);
    c.say(msg("hello"), false).expect("say");
    let t = until(&c, "sign-in", |t| t.head.status == Status::NeedsSignIn).await;
    assert_eq!(t.head.problem.as_deref(), Some("Sign in first"));
    assert_eq!(t.head.logins.len(), 2);
    assert_eq!(t.queue.len(), 1, "what was said is kept");
    assert!(c.sign_in("tui").is_err() && c.sign_in("none").is_err());
    c.sign_in("web").expect("sign in");
    let t = idle(&c).await;
    assert!(says(&t, "you said hello"));
    c.close().await;
}

#[tokio::test]
async fn why_it_did_not_start_is_said() {
    let d = tempfile::tempdir().expect("dir");
    for (how, why) in [("dies", "no such model here"), ("old", "version 9")] {
        let c = chat_in(d.path(), how, Mode::Ask);
        c.say(msg("hello"), false).expect("say");
        let t = until(&c, how, |t| t.head.status == Status::Failed).await;
        let p = t.head.problem.unwrap_or_default();
        assert!(p.contains(why), "{p}");
        assert_eq!(t.queue.len(), 1);
        c.close().await;
    }
    // One that dies at work goes on with the next message.
    let c = chat_in(d.path(), "", Mode::Ask);
    c.say(msg("die"), false).expect("say");
    let t = until(&c, "died", |t| says(t, "It failed")).await;
    assert_eq!(t.head.status, Status::Asleep);
    c.say(msg("hello"), false).expect("say");
    assert!(says(&idle(&c).await, "you said hello"));
    c.close().await;
}

#[tokio::test]
async fn chats_of_a_folder_take_turns() {
    let d = tempfile::tempdir().expect("dir");
    let turn = turns();
    let open = || {
        let t = Talk::new(about(d.path(), Mode::Ask));
        Chat::open(t, launcher(""), Arc::clone(&turn), false)
    };
    let (a, b) = (open(), open());
    a.say(msg("hang"), false).expect("say");
    until(&a, "works", |t| says(t, "working")).await;
    b.say(msg("me too"), false).expect("say");
    until(&b, "waits", |t| t.head.status == Status::Waiting).await;
    // One that waits can be told not to.
    b.stop().await;
    let t = until(&b, "stopped", |t| !t.head.status.is_busy()).await;
    assert!(t.head.paused && t.entries.is_empty());
    b.go_on();
    until(&b, "waits", |t| t.head.status == Status::Waiting).await;
    a.stop().await;
    assert!(says(&idle(&b).await, "you said me too"));
    a.close().await;
    b.close().await;
}

#[tokio::test]
async fn it_is_read_again_and_branches_off() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "", Mode::Ask);
    assert!(c.branch(about(d.path(), Mode::Ask)).is_err());
    c.say(msg("hello"), false).expect("say");
    idle(&c).await;
    let b = c.branch(about(d.path(), Mode::Ask)).expect("branch");
    assert_eq!((b.from.as_deref(), &b.head.session), (Some("s1"), &None));
    let file = serde_json::to_string(&c.talk()).expect("write");
    c.close().await;

    let read = |s: &str| serde_json::from_str::<Talk>(s).expect("read");
    for (talk, how, notice) in [
        (read(&file), "", false),
        (read(&file), "loads", false),
        (read(&file), "forgets", true),
        (read(&serde_json::to_string(&b).expect("write")), "", false),
    ] {
        let before = talk.entries.len();
        let c = Chat::open(talk, launcher(how), turns(), false);
        assert_eq!(c.head().status, Status::Asleep);
        c.say(msg("more"), false).expect("say");
        let t = idle(&c).await;
        let words = if notice {
            "Now the user says\nmore"
        } else {
            "you said more"
        };
        assert!(says(&t, words), "{how}");
        assert!(!says(&t, "I know"), "it is here already");
        assert_eq!(says(&t, "does not remember"), notice, "{how}");
        assert_eq!(t.entries.len(), before + 2 + usize::from(notice), "{how}");
        c.close().await;
    }
    // One that was only named, as another program had it, is told whole.
    let mut t = Talk::new(about(d.path(), Mode::Ask));
    t.head.session = Some("s1".into());
    let c = Chat::open(t, launcher("loads"), turns(), true);
    let t = idle(&c).await;
    assert!(says(&t, "I know"));
    c.close().await;
}

#[tokio::test]
async fn files_and_pictures_go_with_it() {
    let d = tempfile::tempdir().expect("dir");
    let c = chat_in(d.path(), "", Mode::Ask);
    let m = Message {
        text: "all of it".into(),
        files: vec!["a b.txt".into()],
        images: vec![Image {
            mime: "image/png".into(),
            data: "AAAA".into(),
        }],
        ..Message::default()
    };
    c.say(m, false).expect("say");
    let t = idle(&c).await;
    assert!(says(&t, "a%20b.txt") && says(&t, "file:///") && says(&t, "image/png"));
    assert!(matches!(&t.entries[0].entry, Entry::User { images: 1, .. }));
    c.close().await;
}
