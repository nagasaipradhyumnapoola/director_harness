//! Claude's thinking and its cache over whole conversations, against a
//! server on this computer that refuses what the real one refuses
//! (ADR-108). The real API is not called.

mod strict_claude;

use octopus_contracts::{AcceptanceCriterion, BudgetLimits, GoalContract, Pricing};
use octopus_core::{
    Backend, Journal, Kernel, Profile, RunConfig, RunResult,
    advisor::{self, AdvisorBudget, AdvisorEnv, Thread},
    mask::MaskPolicy,
    run_task,
};
use octopus_providers::{Block, Message, ModelProvider as _, ModelRequest, ModelResponse, Role};
use octopus_tools::{ToolLimits, Toolbox, Workspace};
use serde_json::{Value, json};
use strict_claude::{StrictClaude, provider, thought, uses};
use tokio_util::sync::CancellationToken;

const SONNET: Pricing = Pricing {
    input_per_mtok: 2.0,
    output_per_mtok: 10.0,
    cached_input_per_mtok: Some(0.1),
};

async fn run(claude: &StrictClaude, cfg: RunConfig, limits: BudgetLimits) -> RunResult {
    let dir = tempfile::tempdir().expect("tmp");
    std::fs::write(dir.path().join("big.txt"), "a line of it\n".repeat(400)).expect("write");
    let toolbox = Toolbox::new(
        Workspace::new(dir.path()).expect("ws"),
        ToolLimits::default(),
    );
    let check = if cfg!(windows) {
        "findstr fixed out.txt"
    } else {
        "grep -q fixed out.txt"
    };
    let goal = GoalContract::from_objective(
        "make out.txt say fixed",
        vec![AcceptanceCriterion::deterministic("it says fixed", check)],
    );
    let journal = Journal::in_memory().await.expect("journal");
    let model = claude.provider("claude-sonnet-5-6");
    let mut kernel = Kernel::start(journal, goal, model.model_ref(), limits, None)
        .await
        .expect("kernel");
    run_task(
        &mut kernel,
        &toolbox,
        Backend::Native(&model),
        None,
        &cfg,
        &CancellationToken::new(),
    )
    .await
    .expect("run")
}

/// Thinks before each step, sometimes twice and out of sight, and reads on.
fn step(n: usize) -> Vec<Value> {
    let mut all = vec![thought()];
    if n.is_multiple_of(3) {
        all.push(json!({"type": "redacted_thinking"}));
    }
    if n.is_multiple_of(4) {
        all.push(json!({"type": "text", "text": format!("Step {n}.")}));
        all.push(thought());
    }
    all.push(uses(
        format!("c{n}"),
        "run_command",
        json!({"command": format!("cat big.txt && echo {n}")}),
    ));
    if n.is_multiple_of(5) {
        all.push(uses(
            format!("d{n}"),
            "run_command",
            json!({"command": "echo two"}),
        ));
    }
    all
}

fn thinking_in(blocks: &[Value]) -> usize {
    let is = |b: &&Value| b["type"].as_str().is_some_and(|t| t.ends_with("thinking"));
    blocks.iter().filter(is).count()
}

#[tokio::test]
async fn a_run_sends_all_thinking_back_and_reads_all_it_sent_from_the_cache() {
    for profile in [Profile::Bare, Profile::Standard] {
        let claude = StrictClaude::start(|n, _| match n {
            0..30 => (step(n), "tool_use"),
            30 => (
                vec![
                    thought(),
                    uses(
                        "w",
                        "run_command",
                        json!({"command": "echo fixed > out.txt"}),
                    ),
                ],
                "tool_use",
            ),
            _ => (
                vec![thought(), uses("f", "finish", json!({"summary": "done"}))],
                "tool_use",
            ),
        });
        let cfg = RunConfig {
            profile,
            pricing: Some(SONNET),
            ..RunConfig::default()
        };
        let r = run(&claude, cfg, BudgetLimits::default()).await;
        let s = claude.seen.lock().expect("lock");
        assert_eq!(s.refused, Vec::<String>::new(), "{profile:?}");
        assert_eq!(s.requests.len(), 32, "{profile:?}");
        let mut given = 0;
        for n in 0..32 {
            assert_eq!(
                s.thinking[n], given,
                "{profile:?}: call {n} sends all of it"
            );
            given += if n < 30 { thinking_in(&step(n)) } else { 1 };
        }
        for (n, two) in s.tokens.windows(2).enumerate() {
            let (before, now) = (two[0], two[1]);
            assert_eq!(
                now.0,
                before.0 + before.1,
                "{profile:?}: call {} reads all that the one before it sent",
                n + 1
            );
            assert_eq!(now.2, 0, "nothing is sent outside the cache");
        }
        let spent = r.usage.cost_usd_estimate;
        assert!(
            (spent - s.bill).abs() < 1e-9,
            "{spent} is not the bill, {}",
            s.bill
        );
        let whole = r.usage.tokens_in as f64 * 2.0 / 1_000_000.0;
        assert!(
            s.bill < whole / 3.0,
            "{} with the cache, {whole} without",
            s.bill
        );
    }
}

#[tokio::test]
async fn a_run_stops_after_the_call_that_passes_its_limit_by_the_real_bill() {
    for profile in [Profile::Bare, Profile::Standard] {
        let claude = StrictClaude::start(|n, _| (step(n), "tool_use"));
        let cfg = RunConfig {
            profile,
            pricing: Some(SONNET),
            ..RunConfig::default()
        };
        let limits = BudgetLimits {
            max_cost_usd: Some(0.05),
            ..BudgetLimits::default()
        };
        let r = run(&claude, cfg, limits).await;
        let s = claude.seen.lock().expect("lock");
        assert!(s.refused.is_empty(), "{:?}", s.refused);
        assert!((r.usage.cost_usd_estimate - s.bill).abs() < 1e-9);
        assert!(s.bill >= 0.04, "it is the limit that ended it: {}", s.bill);
        assert!(s.bill < 0.06, "{profile:?} went to {}", s.bill);
    }
}

#[tokio::test]
async fn hiding_old_results_costs_the_thinking_behind_them_and_no_request() {
    let claude = StrictClaude::start(|n, _| match n {
        0..40 => (step(n), "tool_use"),
        _ => (
            vec![thought(), uses("f", "finish", json!({"summary": "done"}))],
            "tool_use",
        ),
    });
    let cfg = RunConfig {
        mask: MaskPolicy {
            room: 100_000,
            ..MaskPolicy::default()
        },
        max_repairs: Some(0),
        ..RunConfig::default()
    };
    run(&claude, cfg, BudgetLimits::default()).await;
    let s = claude.seen.lock().expect("lock");
    assert_eq!(s.refused, Vec::<String>::new());
    let lost = s.thinking.windows(2).filter(|w| w[1] < w[0]).count();
    assert!((1..=6).contains(&lost), "{lost} times in 41 calls");
    assert!(s.thinking[40] > 0, "what came after is kept");
}

#[tokio::test]
async fn repairs_with_other_tools_and_answers_cut_off_go_on() {
    // Three false claims of done climb through the profiles; one answer is
    // cut off while it thinks and one ends without a word.
    let claude = StrictClaude::start(|n, _| match n {
        0 => (vec![], "end_turn"),
        1 => (vec![thought()], "max_tokens"),
        // This one is cut off in the middle of its call.
        2 => (
            vec![thought(), uses("cut", "finish", json!({"summary": "do"}))],
            "max_tokens",
        ),
        3..9 => (
            vec![
                thought(),
                uses(format!("f{n}"), "finish", json!({"summary": "done"})),
            ],
            "tool_use",
        ),
        _ => (
            vec![thought(), json!({"type": "text", "text": "I give up."})],
            "end_turn",
        ),
    });
    let cfg = RunConfig {
        profile: Profile::Direct,
        escalate: true,
        max_repairs: Some(5),
        ..RunConfig::default()
    };
    let r = run(&claude, cfg, BudgetLimits::default()).await;
    let s = claude.seen.lock().expect("lock");
    assert_eq!(s.refused, Vec::<String>::new());
    assert!(
        s.requests.len() >= 5,
        "{:?} after {} calls",
        r.ended,
        s.requests.len()
    );
    assert!(s.thinking[2] >= 1, "a thought that was cut off goes back");
}

fn ask(messages: Vec<Message>) -> ModelRequest {
    ModelRequest {
        system: "Be exact.".into(),
        messages,
        tools: Toolbox::specs(),
        max_output_tokens: 1_000,
    }
}

fn result(id: &str, content: &str) -> Message {
    Message {
        role: Role::User,
        content: vec![Block::ToolResult {
            id: id.into(),
            name: "read_file".into(),
            content: content.into(),
            is_error: false,
        }],
    }
}

fn reads() -> StrictClaude {
    StrictClaude::start(|n, _| {
        let read = uses(format!("c{n}"), "read_file", json!({"path": "a", "n": 1.5}));
        (vec![thought(), read], "tool_use")
    })
}

/// A conversation of `n` calls so far, each answered.
async fn talk(claude: &StrictClaude, n: usize) -> Vec<Message> {
    let p = claude.provider("claude-sonnet-5-6");
    let mut m = vec![Message::user_text("Look at a.")];
    for i in 0..n {
        // As between a remote worker and the computer that asks for it.
        let sent = serde_json::to_vec(&ask(m.clone())).expect("json");
        let sent: ModelRequest = serde_json::from_slice(&sent).expect("json");
        let r = p.complete(&sent).await.expect("answer");
        let r = serde_json::to_vec(&r).expect("json");
        let r: ModelResponse = serde_json::from_slice(&r).expect("json");
        assert_eq!(r.text, "", "thinking is no answer");
        m.push(r.to_message());
        m.push(result(&format!("c{i}"), "one"));
    }
    m
}

#[tokio::test]
async fn whatever_changes_before_it_thinking_is_never_sent_where_it_is_refused() {
    type Change = fn(&mut ModelRequest);
    let changes: [(&str, usize, Change); 7] = [
        ("nothing", 3, |_| {}),
        ("the system prompt", 0, |r| r.system.push('!')),
        ("a tool", 0, |r| r.tools[0].description.push('!')),
        ("the first message", 0, |r| {
            r.messages[0] = Message::user_text("Look at b.")
        }),
        ("a result in the middle", 2, |r| {
            r.messages[4] = result("c1", "two")
        }),
        ("an answer that is gone", 0, |r| {
            r.messages.drain(1..3);
        }),
        ("a thought that is gone", 1, |r| {
            r.messages[3].content.remove(0);
        }),
    ];
    for (what, kept, change) in changes {
        let claude = reads();
        let mut r = ask(talk(&claude, 3).await);
        change(&mut r);
        let p = claude.provider("claude-sonnet-5-6");
        let a = p.complete(&r).await.expect(what);
        r.messages.extend([a.to_message(), result("c3", "one")]);
        p.complete(&r).await.expect(what);
        let s = claude.seen.lock().expect("lock");
        assert_eq!(s.refused, Vec::<String>::new(), "{what}");
        assert_eq!(s.thinking[3], kept, "{what}");
        assert_eq!(s.thinking[4], kept + 1, "{what}: new thinking is kept");
    }
}

#[tokio::test]
async fn the_server_does_refuse_what_is_altered_missing_or_moved() {
    // Without this the tests above would prove nothing.
    let claude = reads();
    let m = talk(&claude, 3).await;
    let p = claude.provider("claude-sonnet-5-6");
    p.complete(&ask(m)).await.expect("answer");
    let good = claude.seen.lock().expect("lock").requests[3].clone();
    type Change = fn(&mut Value);
    let changes: [Change; 5] = [
        |r| r["messages"][1]["content"][0]["thinking"] = json!("better"),
        |r| r["messages"][1]["content"][0]["signature"] = json!("another"),
        |r| {
            r["messages"][3]["content"]
                .as_array_mut()
                .expect("list")
                .remove(0);
        },
        |r| r["messages"][2]["content"][0]["content"] = json!("two"),
        |r| {
            r["messages"][1]["content"]
                .as_array_mut()
                .expect("list")
                .reverse()
        },
    ];
    for (i, change) in changes.into_iter().enumerate() {
        let mut bad = good.clone();
        change(&mut bad);
        let sent = reqwest_post(&claude.url, &bad).await;
        assert_eq!(sent, 400, "change {i}");
    }
    assert_eq!(reqwest_post(&claude.url, &good).await, 200);
}

async fn reqwest_post(url: &str, body: &Value) -> u16 {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let mut c = tokio::net::TcpStream::connect(url.trim_start_matches("http://"))
        .await
        .expect("connect");
    let b = body.to_string();
    let head = format!(
        "POST /v1/messages HTTP/1.1\r\ncontent-length: {}\r\n\r\n",
        b.len()
    );
    c.write_all((head + &b).as_bytes()).await.expect("send");
    let mut out = String::new();
    c.read_to_string(&mut out).await.expect("read");
    out[9..12].parse().expect("a status")
}

#[tokio::test]
async fn thinking_goes_to_nobody_but_the_endpoint_that_sealed_it() {
    let (one, two) = (reads(), reads());
    let r = ask(talk(&one, 2).await);
    // Another Claude at the same endpoint: the API says what it can read.
    let same = one.provider("claude-opus-5-6");
    same.complete(&r).await.expect("same endpoint");
    assert_eq!(one.seen.lock().expect("lock").thinking[2], 2);
    // Another vendor that speaks the same protocol.
    let other = two.provider("claude-sonnet-5-6");
    other.complete(&r).await.expect("another endpoint");
    {
        let s = two.seen.lock().expect("lock");
        assert_eq!(s.thinking, [0]);
        assert!(!s.requests[0].to_string().contains("sealed-"));
    }
    // Other protocols. What comes back is not in their form, which is all
    // the same here: the request has been seen.
    for (preset, model) in [("openai", "gpt"), ("gemini", "gemini-x")] {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let url = format!("http://{}", l.local_addr().expect("address"));
        let p = provider(preset, model, &url);
        let got = async {
            use tokio::io::AsyncReadExt as _;
            let (mut c, _) = l.accept().await.expect("accept");
            let mut b = vec![0; 200_000];
            let mut n = 0;
            while !String::from_utf8_lossy(&b[..n]).contains("Look at a.")
                || !String::from_utf8_lossy(&b[..n]).trim_end().ends_with('}')
            {
                n += c.read(&mut b[n..]).await.expect("read");
            }
            String::from_utf8_lossy(&b[..n]).into_owned()
        };
        let got = tokio::select! {
            g = got => g,
            _ = p.complete(&r) => panic!("nobody answered"),
        };
        assert!(got.contains("read_file"), "{preset}: the calls are there");
        for word in ["sealed-", "signature", "thinking"] {
            assert!(!got.contains(word), "{preset} was sent {word}");
        }
    }
}

#[tokio::test]
async fn if_the_api_refuses_thinking_all_the_same_the_run_goes_on_and_says_so() {
    let claude = StrictClaude::start(|n, _| {
        (
            vec![thought(), uses(format!("c{n}"), "read_file", json!({}))],
            "tool_use",
        )
    });
    let mut m = talk(&claude, 2).await;
    // As if it had been sealed for something else than this side believes.
    {
        let mut s = claude.seen.lock().expect("lock");
        s.forget();
    }
    let p = claude.provider("claude-sonnet-5-6");
    let a = p.complete(&ask(m.clone())).await.expect("it goes on");
    assert!(
        a.note
            .as_deref()
            .is_some_and(|n| n.contains("refused its own earlier thinking"))
    );
    m.extend([a.to_message(), result("c2", "one")]);
    let b = p.complete(&ask(m)).await.expect("and on");
    assert_eq!(b.note, None, "said once");
    let s = claude.seen.lock().expect("lock");
    assert_eq!(s.refused.len(), 1, "it is not tried again and again");
    assert_eq!(s.thinking[2..], [0, 0]);
}

#[tokio::test]
async fn an_advisor_chat_keeps_its_thinking_when_it_is_saved_and_an_old_one_still_opens() {
    let tmp = tempfile::tempdir().expect("tmp");
    std::fs::write(tmp.path().join("a.txt"), "one\n").expect("write");
    let env = AdvisorEnv {
        repo: tmp.path().to_path_buf(),
        memory: Vec::new(),
        tasks: Vec::new(),
        attached: None,
    };
    let claude = StrictClaude::start(|n, _| {
        if n % 2 == 0 {
            let read = uses(
                format!("c{n}"),
                "read_file",
                json!({"path": "a.txt", "x": 0.1}),
            );
            (vec![thought(), read], "tool_use")
        } else {
            let mut t = thought();
            t["thinking"] = json!("secret musing");
            (
                vec![t, json!({"type": "text", "text": "It says one."})],
                "end_turn",
            )
        }
    });
    let mut thread = Thread::new("anthropic/claude-sonnet-5-6", None);
    for said in ["What is in a.txt?", "Sure?", "Really?"] {
        let p = claude.provider("claude-sonnet-5-6");
        let r = advisor::converse(&p, &mut thread, said, &env, AdvisorBudget::default()).await;
        assert_eq!((r.stopped, r.text.as_str()), (None, "It says one."));
        advisor::save(tmp.path(), &thread).expect("save");
        thread = advisor::load(tmp.path(), &thread.id).expect("load");
    }
    {
        let s = claude.seen.lock().expect("lock");
        assert_eq!(s.refused, Vec::<String>::new());
        assert_eq!(s.thinking, [0, 1, 2, 3, 4, 5]);
    }
    let shown = advisor::transcript(&thread);
    assert!(shown.contains("It says one."));
    assert!(
        !shown.contains("musing") && !shown.contains("sealed-"),
        "{shown}"
    );

    // Saved by an earlier version: no thinking, and no count of writes.
    let mut old = serde_json::to_value(&thread).expect("json");
    for m in old["messages"].as_array_mut().expect("list") {
        let all = m["content"].as_array_mut().expect("list");
        all.retain(|b| b["type"] != "thinking");
    }
    old["usage"]
        .as_object_mut()
        .expect("usage")
        .remove("tokens_written");
    let mut old: Thread = serde_json::from_value(old).expect("it opens");
    let p = claude.provider("claude-sonnet-5-6");
    let r = advisor::converse(&p, &mut old, "And now?", &env, AdvisorBudget::default()).await;
    assert_eq!(r.stopped, None);
    assert_eq!(
        claude.seen.lock().expect("lock").refused,
        Vec::<String>::new()
    );
}
