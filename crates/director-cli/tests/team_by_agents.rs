//! The Orchestrator and RSI for somebody who has no key for a model and is
//! signed in to Claude Code: the agent plans, in its read-only mode, and
//! works, in copies of the project (ADR-101). All of it goes through
//! `director serve`, as the app does.
//!
//! This program also stands in for the agent.

use std::{
    io::{Read as _, Write as _},
    path::Path,
    time::Duration,
};

use serde_json::{Value, json};
use talking::Api;

mod talking;

fn main() {
    let me = std::env::current_exe().expect("exe");
    let args: Vec<String> = std::env::args().skip(1).collect();
    if me.file_stem().is_some_and(|n| n == "claude") {
        return claude(&args);
    }
    if args.iter().any(|a| a == "--list") {
        println!("team_by_agents: test\n\n3 tests, 0 benchmarks");
        return;
    }
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(async {
            tokio::join!(
                a_goal_from_its_first_word_to_the_project(),
                a_login_that_ended_is_told(),
                rsi_improves_the_project(),
            )
        });
    println!("\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
}

fn says(result: &str) {
    let v = json!({"type": "result", "result": result, "num_turns": 1,
                   "usage": {"input_tokens": 900, "output_tokens": 40}});
    println!("{v}");
}

/// `claude -p --output-format stream-json …`, with what is asked on stdin.
fn claude(args: &[String]) {
    let after = |name: &str| {
        let i = args.iter().position(|a| a == name)?;
        args.get(i + 1).cloned()
    };
    let mut told = String::new();
    std::io::stdin().read_to_string(&mut told).expect("stdin");
    if told.contains("Goal: signed out") {
        eprintln!("Invalid API key · Please run /login");
        std::process::exit(1);
    }
    if after("--permission-mode").as_deref() == Some("acceptEdits") {
        return works(&told);
    }
    // It thinks: nothing that could write is allowed.
    assert_eq!(after("--tools").as_deref(), Some("Read,Grep,Glob"));
    assert!(told.contains("End with one JSON object"), "{told}");
    if told.contains("- submit_research:") {
        return says(
            r#"{"say": "", "calls": [{"name": "submit_research",
                "args": {"requires": "A higher number.", "gaps": ["It is low."]}}]}"#,
        );
    }
    if told.contains("- propose:") {
        return says(
            r#"{"calls": [{"name": "propose", "args": {"hypotheses": [
                {"title": "Raise it", "change": "RAISE the number", "expected_gain": 1.0}]}}]}"#,
        );
    }
    let has = |t: &str| told.contains(t);
    if !has(r#""from":"you""#) {
        // The first answer is broken, as it happens; it is asked again.
        if !has("Your last answer was not used") {
            return says(r#"{"say": "Which currency?", "calls": [{"name": "#);
        }
        return says(r#"{"say": "Which currency should the prices be in?", "calls": []}"#);
    }
    if !has(r#""name":"plan_work""#) {
        assert!(has("In euros"), "the answer is there: {told}");
        assert!(has("Which currency should"), "and the question: {told}");
        return says(
            r#"Two files, two workers.
{"say": "Two of us are at it: one writes the prices, one the page.", "calls": [
  {"name": "plan_work", "args": {"items": [
    {"title": "Prices", "objective": "Write prices.txt in euros.", "touches": ["prices.txt"]},
    {"title": "Page", "objective": "Write page.txt.", "touches": ["page.txt"]}]}}]}"#,
        );
    }
    if has("- idle: ") && !has(r#""name":"finish""#) {
        return says(
            r#"{"say": "", "calls": [{"name": "finish", "args": {"summary": "The shop has prices."}}]}"#,
        );
    }
    says(r#"{"say": "", "calls": []}"#);
}

fn works(told: &str) {
    let line = json!({"type": "assistant", "message": {"content": [
        {"type": "text", "text": "I look at the project first."}]}});
    println!("{line}");
    std::io::stdout().flush().expect("flush");
    // Long enough to be seen at work.
    let ms = std::env::var("STAND_IN_MS")
        .ok()
        .and_then(|m| m.parse().ok());
    std::thread::sleep(Duration::from_millis(ms.unwrap_or(1_500)));
    if told.contains("RAISE the number") {
        std::fs::write("score.txt", "score 5\n").expect("write");
    } else if told.contains("prices.txt") {
        let price = if told.contains("two decimals") {
            // It is shown what was there before.
            assert!(told.contains("+tea 2 EUR"), "{told}");
            "tea 2.00 EUR\n"
        } else {
            "tea 2 EUR\n"
        };
        std::fs::write("prices.txt", price).expect("write");
    } else {
        std::fs::write("page.txt", "Shop\n").expect("write");
    }
    says("Done.");
}

async fn until(api: &Api, path: &str, what: &str, is: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..450 {
        last = api.get(path).await;
        if is(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("{what}: {last:#}");
}

fn status<'a>(board: &'a Value, id: &str) -> &'a str {
    board["items"]
        .as_array()
        .and_then(|a| a.iter().find(|i| i["id"] == id))
        .and_then(|i| i["status"].as_str())
        .unwrap_or("")
}

fn said(board: &Value, text: &str) -> bool {
    board["messages"].as_array().is_some_and(|m| {
        m.iter()
            .any(|m| m["to"] == "user" && m["body"].as_str().is_some_and(|b| b.contains(text)))
    })
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

async fn a_goal_from_its_first_word_to_the_project() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["claude"]).await;
    let repo = tmp.path().join("app");
    let o = |rest: &str| api.at(&format!("/orchestrator{rest}"));

    // Only an agent that can be kept from writing plans.
    let l = api.get("/terminals/launchers").await;
    let plans = |id: &str| {
        let a = l["agents"].as_array().expect("agents");
        a.iter().find(|a| a["id"] == id).expect("agent")["plans"].clone()
    };
    assert!(plans("claude") == true && plans("gemini") == false);
    let (code, v) = api
        .send(&o("/settings"), Some(json!({"model": "agent/gemini"})))
        .await;
    assert_eq!(code, 400, "{v}");
    api.post(&o("/settings"), json!({"model": "agent/claude"}))
        .await;
    assert_eq!(api.get(&o("/checks")).await["checks"], json!([]));

    // It asks, and has nothing to do until it is answered.
    api.post(&o("/start"), json!({"goal": "Give the shop prices"}))
        .await;
    let b = until(&api, &o(""), "it asks", |b| {
        b["run"].is_null() && said(b, "Which currency should")
    })
    .await;
    assert_eq!(b["items"], json!([]));

    // The answer goes on with the same goal.
    api.post(&o("/say"), json!({"message": "In euros"})).await;
    api.post(&o("/start"), json!({})).await;
    let b = until(&api, &o(""), "two at work", |b| {
        status(b, "t1") == "running"
            && status(b, "t2") == "running"
            && b["now"]["t1"].as_array().is_some_and(|n| {
                n.iter().any(|e| {
                    e["data"]["line"]
                        .as_str()
                        .is_some_and(|l| l.contains("I look at the project first."))
                })
            })
    })
    .await;
    assert_eq!(b["goal"], "Give the shop prices");
    assert!(said(&b, "Two of us are at it"));

    // Nothing checks the work, so it waits for the user, who sees it.
    let waits = |b: &Value| {
        ["t1", "t2"]
            .iter()
            .all(|t| status(b, t) == "awaiting_approval")
    };
    until(&api, &o(""), "both wait", waits).await;
    assert!(
        !repo.join("prices.txt").exists(),
        "not before the user agrees"
    );
    let look = api.get(&o("/items/t1")).await;
    let diff = look["diff"].as_str().expect("diff");
    assert!(
        diff.contains("diff --git a/prices.txt b/prices.txt"),
        "{diff}"
    );
    assert!(diff.contains("+tea 2 EUR"), "{diff}");
    assert_eq!(look["workers"].as_array().map(Vec::len), Some(1));
    api.post(&o("/items/t2/approve"), json!({})).await;

    // One is sent back with a word about it.
    let words = json!({"guidance": "Prices have two decimals"});
    api.post(&o("/items/t1/retry"), words.clone()).await;
    let (code, v) = api.send(&o("/items/t9/retry"), Some(words)).await;
    assert_eq!(code, 409, "{v}");
    until(&api, &o(""), "it is done again", |b| {
        b["workers"].as_array().map(Vec::len) == Some(3) && status(b, "t1") == "awaiting_approval"
    })
    .await;
    let look = api.get(&o("/items/t1")).await;
    assert!(
        look["diff"]
            .as_str()
            .is_some_and(|d| d.contains("+tea 2.00 EUR")),
        "{look}"
    );
    api.post(&o("/items/t1/approve"), json!({})).await;
    let b = until(&api, &o(""), "it is finished", |b| {
        b["run"].is_null() && b["finished"].is_string()
    })
    .await;
    assert_eq!(b["finished"], "The shop has prices.");
    assert_eq!(read(&repo.join("prices.txt")), "tea 2.00 EUR\n");
    assert_eq!(read(&repo.join("page.txt")), "Shop\n");
    assert_eq!(read(&repo.join("list.txt")), "one\ntwo\nthree\n");
}

/// Trying again does not sign anybody in, but a network that is away for a
/// moment looks the same from here: it is tried a few times, and then the
/// agent's own words are shown.
async fn a_login_that_ended_is_told() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["claude"]).await;
    let o = |rest: &str| api.at(&format!("/orchestrator{rest}"));
    api.post(&o("/settings"), json!({"model": "agent/claude"}))
        .await;
    api.post(&o("/start"), json!({"goal": "signed out"})).await;
    let b = until(&api, &o(""), "it says why", |b| {
        b["events"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e["kind"] == "model_failed"))
    })
    .await;
    assert!(b.to_string().contains("Please run /login"), "{b:#}");
}

async fn rsi_improves_the_project() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["claude"]).await;
    let repo = tmp.path().join("app");
    std::fs::write(repo.join("score.txt"), "score 1\n").expect("write");
    let r = |rest: &str| api.at(&format!("/rsi{rest}"));
    let measure = if cfg!(windows) {
        "type score.txt"
    } else {
        "cat score.txt"
    };
    let set = json!({"objective": "Raise the score", "model": "agent/claude",
                     "measure": measure, "number": true, "max_iterations": 1});
    api.post(&r("/setup"), set).await;
    api.post(&r("/run"), json!({})).await;
    let v = until(&api, &r(""), "a candidate is kept", |v| {
        v["candidates"]
            .as_array()
            .is_some_and(|c| c.iter().any(|c| c["status"] == "preserved"))
    })
    .await;
    assert_eq!(read(&repo.join("score.txt")), "score 1\n", "only a copy");
    let id = v["candidates"][0]["id"].as_str().expect("id").to_owned();
    until(&api, &r(""), "the cycle ends", |v| v["running"] != true).await;
    let seen = api.get(&r(&format!("/candidates/{id}"))).await;
    let diff = seen["diff"].as_str().expect("diff");
    assert!(
        diff.contains("-score 1") && diff.contains("+score 5"),
        "{diff}"
    );
    api.post(&r(&format!("/candidates/{id}/promote")), json!({}))
        .await;
    until(&api, &r(""), "it is applied", |_| {
        read(&repo.join("score.txt")) == "score 5\n"
    })
    .await;
}
