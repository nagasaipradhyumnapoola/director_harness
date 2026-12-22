//! `director costs` and the app's costs: this month from the records of
//! machines, runs and model calls, with what is unknown said and not counted
//! as free.

use std::{path::Path, process::Command};

use chrono::{DateTime, Duration, Utc};
use director_cloud::{
    forecast,
    provision::{Machine, Machines, Offer, Price, Provider},
};
use director_contracts::{
    Event, EventId, EventKind, GoalContract, RunId, TaskId, TaskState, Usage,
};
use director_core::Journal;
use serde_json::Value;

fn costs(home: &Path, json: bool) -> String {
    let bin = std::env::var_os("DIRECTOR_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into());
    let mut c = Command::new(bin);
    c.arg("costs").env("DIRECTOR_HOME", home);
    if json {
        c.arg("--json");
    }
    let out = c.output().expect("director");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    String::from_utf8(out.stdout).expect("text")
}

/// Records a run that ended at each of `ends`, costing that much so far.
async fn run(j: &Journal, run: RunId, ends: &[(DateTime<Utc>, f64)]) {
    let task = TaskId::new();
    j.begin_run(run, task, "m", Utc::now()).await.expect("run");
    let goal = GoalContract::from_objective("x", vec![]);
    let mut kinds = vec![(ends[0].0, EventKind::TaskCreated { goal })];
    kinds.extend(ends.iter().map(|(at, cost)| {
        let usage = Usage {
            cost_usd_estimate: *cost,
            ..Usage::default()
        };
        let kind = EventKind::RunFinished {
            state: TaskState::Verified,
            summary: String::new(),
            usage,
            content_digest: None,
        };
        (*at, kind)
    }));
    for (seq, (at, kind)) in (1..).zip(kinds) {
        let e = Event {
            id: EventId::new(),
            task_id: task,
            run_id: run,
            seq,
            at,
            kind,
        };
        j.append(&e).await.expect("append");
    }
}

fn near(v: &Value, want: f64) {
    let got = v.as_f64().expect("number");
    assert!((got - want).abs() < 1e-6, "{got} is not {want}");
}

#[tokio::test]
async fn costs_come_from_the_records_and_unknown_ones_are_said() {
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path();
    assert!(costs(home, false).starts_with("No costs recorded"));

    // "Now" is the program's: use times that are this month whenever it is.
    let now = Utc::now();
    let (start, _) = forecast::month(now);
    let a = home.join("projects").join("a");
    let b = home.join("projects").join("b");
    std::fs::create_dir_all(&a).expect("mkdir");
    std::fs::create_dir_all(&b).expect("mkdir");
    std::fs::create_dir_all(home.join("projects").join("empty")).expect("mkdir");
    let shared = RunId::new();
    let j = Journal::open(&a.join("director.db")).await.expect("open");
    // Taken up again, so it ended twice: the last cost is the whole one.
    run(&j, shared, &[(start, 1.0), (now, 2.5)]).await;
    run(&j, RunId::new(), &[(now, 0.0)]).await;
    // Long ago: neither spent this month nor part of the pace.
    run(&j, RunId::new(), &[(now - Duration::days(90), 500.0)]).await;
    j.close().await;
    // A copy of the project knows the same run.
    let j = Journal::open(&b.join("director.db")).await.expect("open");
    run(&j, shared, &[(now, 2.5)]).await;
    run(&j, RunId::new(), &[(now, 1.0)]).await;
    j.close().await;

    let v: Value = serde_json::from_str(&costs(home, true)).expect("json");
    near(&v["models"]["so_far"], 3.5);
    assert_eq!(
        (
            v["models"]["count"].as_u64(),
            v["models"]["without_cost"].as_u64()
        ),
        (Some(3), Some(1))
    );
    assert!(
        v["models"]["by_end"].is_null(),
        "one day is too little: {v}"
    );
    assert_eq!(v["projects"].as_array().map(Vec::len), Some(2));
    assert!(
        v["notes"]
            .to_string()
            .contains("The cost of 1 of 3 runs and model calls is not known")
    );

    let offer = Offer {
        provider: Provider::Hetzner,
        size: "cx23".into(),
        region: "fsn1".into(),
        cpus: 2,
        memory_mb: 4096,
        disk_gb: 40,
        arch: "x86_64".into(),
        price: Price {
            hourly: 0.01,
            monthly: 5.0,
            currency: "EUR".into(),
        },
    };
    let box_ = Machine {
        name: "box".into(),
        offer,
        label: "l".into(),
        id: Some(1),
        address: None,
        requested_at: now - Duration::days(400),
        deleted_at: None,
        ends: None,
    };
    Machines::update(home, |all| all.machines = vec![box_]).expect("save");
    let v: Value = serde_json::from_str(&costs(home, true)).expect("json");
    // Every month has at least 672 hours, so a kept machine costs its
    // monthly price. Currencies stay apart.
    near(&v["machines"][0]["by_end"], 5.0);
    assert_eq!(v["totals"][0]["currency"], "EUR");
    near(&v["totals"][0]["by_end"], 5.0);
    assert_eq!(v["totals"][1]["currency"], "USD");
    near(&v["totals"][1]["so_far"], 3.5);
    let text = costs(home, false);
    assert!(
        text.contains("about 5.00 EUR by the end of the month"),
        "{text}"
    );
    assert!(
        text.contains("3.50 USD so far, too early to tell"),
        "{text}"
    );

    // One project that cannot be read is named; the rest still counts.
    // A write-ahead log left by the journal would still hold page 1, and
    // SQLite reads that before the file itself.
    for side in ["director.db-wal", "director.db-shm"] {
        let _ = std::fs::remove_file(b.join(side));
    }
    std::fs::write(b.join("director.db"), b"not a database, only some text").expect("write");
    let v: Value = serde_json::from_str(&costs(home, true)).expect("json");
    near(&v["models"]["so_far"], 2.5);
    assert!(v["notes"].to_string().contains("could not be read"), "{v}");
}

/// What the Advisor and runs use is recorded without a price, costs what
/// the price says once there is one, and can then be limited.
#[tokio::test(flavor = "multi_thread")]
async fn a_price_makes_calls_count_and_limits_work() {
    use axum::{Json, routing::post};
    use serde_json::json;

    let tmp = tempfile::tempdir().expect("tmp");
    let (home, repo) = (tmp.path().join("home"), tmp.path().join("app"));
    std::fs::create_dir_all(&repo).expect("repo");
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", l.local_addr().expect("addr"));
    tokio::spawn(async move {
        // Every answer is 100,000 tokens in, 60,000 of them from the cache,
        // and 10,000 out.
        let answer = || async {
            Json(json!({
                "choices": [{"message": {"role": "assistant", "content": "ok"},
                    "finish_reason": "stop"}],
                "usage": {"prompt_tokens": 100_000, "completion_tokens": 10_000,
                    "prompt_tokens_details": {"cached_tokens": 60_000}}
            }))
        };
        let app = axum::Router::new().route("/v1/chat/completions", post(answer));
        axum::serve(l, app).await.expect("model");
    });
    let bin = std::env::var_os("DIRECTOR_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into());
    let director = |args: &[&str]| {
        let mut c = tokio::process::Command::new(&bin);
        c.args(args)
            .env("DIRECTOR_HOME", &home)
            .stdin(std::process::Stdio::null());
        async move {
            let o = c.output().await.expect("director");
            let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
            (o.status.success(), text(&o.stdout), text(&o.stderr))
        }
    };
    let at = repo.to_str().expect("path");
    let model = [
        "--model",
        "ollama/scripted",
        "--base-url",
        &url,
        "--repo",
        at,
    ];
    let ask = [&["advisor", "ask", "hello"][..], &model].concat();
    let run = [
        &[
            "run",
            "--task",
            "x",
            "--check",
            "exit 1",
            "--max-repairs",
            "0",
        ][..],
        &model,
    ]
    .concat();
    let costs = || async {
        let (ok, out, err) = director(&["costs", "--json"]).await;
        assert!(ok, "{err}");
        serde_json::from_str::<Value>(&out).expect("json")
    };

    let (ok, _, err) = director(&ask).await;
    assert!(ok && !err.contains('$'), "{err}");
    let (ok, _, _) = director(&run).await;
    assert!(!ok, "its check cannot pass");
    let v = costs().await;
    let (count, unknown) = (&v["models"]["count"], &v["models"]["without_cost"]);
    assert_eq!((count, unknown), (&json!(2), &json!(2)), "{v}");
    assert_eq!(v["unpriced"], json!(["ollama/scripted"]), "{v}");
    assert_eq!(v["totals"][0]["at_least"], true, "{v}");
    let limited = [&run[..], &["--max-cost-usd", "0.2"]].concat();
    let (ok, _, err) = director(&limited).await;
    assert!(
        !ok && err.contains("providers price ollama/scripted"),
        "{err}"
    );

    // 0.04 M at 1 USD, 0.06 M at 0.5 and 0.01 M at 10: 0.17 a call.
    let set = "providers price ollama/scripted --in 1 --out 10 --cached 0.5";
    let (ok, out, err) = director(&set.split(' ').collect::<Vec<_>>()).await;
    assert!(ok && out.contains("ollama/scripted"), "{out}{err}");
    let v = costs().await;
    assert_eq!(v["models"]["without_cost"], 0, "{v}");
    assert_eq!(v["unpriced"], json!([]), "{v}");
    assert_eq!(v["totals"][0]["at_least"], false, "{v}");
    let parts = v["projects"][0]["parts"].as_array().expect("parts");
    let of = |what: &str| parts.iter().find(|p| p["what"] == what).expect("part");
    near(&of("advisor")["so_far"], 0.17);
    let runs = of("runs")["so_far"].as_f64().expect("number");
    let calls = runs / 0.17;
    assert!(calls >= 1.0 && (calls - calls.round()).abs() < 1e-6, "{v}");
    near(&v["models"]["so_far"], 0.17 + runs);

    // From now on the answer says what it cost, and a limit is measured.
    let (ok, _, err) = director(&ask).await;
    assert!(ok && err.contains("about $0.1700"), "{err}");
    let (ok, out, err) = director(&limited).await;
    assert!(
        !ok && !err.contains("needs the model's price"),
        "{out}{err}"
    );
    let v = costs().await;
    near(&v["projects"][0]["parts"][1]["so_far"], 0.34);

    // A new price does not change what is known; forgetting it neither.
    let (ok, _, err) = director(&["providers", "price", "ollama/scripted", "--remove"]).await;
    assert!(ok, "{err}");
    let v = costs().await;
    let advisor = &v["projects"][0]["parts"][1];
    near(&advisor["so_far"], 0.17);
    assert_eq!(advisor["without_cost"], 1, "{v}");
    let (ok, _, err) = director(&["providers", "price", "nope/x", "--in", "1", "--out", "1"]).await;
    assert!(!ok && err.contains("unknown provider"), "{err}");
}
