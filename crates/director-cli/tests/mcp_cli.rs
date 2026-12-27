//! MCP servers from the command line: what agents are given, and the bridge
//! that keeps a private value from them (ADR-070).

use std::path::Path;
use std::process::Output;

use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const KEY: &str = "key-value-51";

fn exe() -> std::ffi::OsString {
    std::env::var_os("DIRECTOR_TEST_BIN").unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into())
}

/// Director with folders of its own. The values come from the environment,
/// so no keychain is written to.
fn director(t: &Path, args: &[&str]) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(exe());
    c.args(args)
        .env("DIRECTOR_HOME", t.join("home"))
        .env("HOME", t)
        .env("USERPROFILE", t)
        .env("CLAUDE_CONFIG_DIR", t.join("claude"))
        .env("CODEX_HOME", t.join("codex"))
        .env("GEMINI_CLI_HOME", t.join("gemini"))
        .env("DIRECTOR_MCP_FAR_X_KEY", KEY)
        .env("DIRECTOR_MCP_NEAR_NEAR_KEY", KEY)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    c
}

async fn run(t: &Path, args: &[&str]) -> Output {
    director(t, args).output().await.expect("director")
}

async fn ok(t: &Path, args: &[&str]) -> String {
    let o = run(t, args).await;
    let (out, err) = (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    );
    assert!(o.status.success(), "{args:?}: {out}{err}");
    assert!(!format!("{out}{err}").contains(KEY), "{args:?} shows it");
    out
}

/// A server that wants a key in a header.
async fn far(h: HeaderMap, Json(v): Json<Value>) -> Response {
    if h.get("x-key").and_then(|k| k.to_str().ok()) != Some(KEY) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let result = match v["method"].as_str() {
        Some("initialize") => json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
        Some("tools/list") => json!({"tools": [{"name": "find"}]}),
        Some("boom") => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        _ => return StatusCode::ACCEPTED.into_response(),
    };
    Json(json!({"jsonrpc": "2.0", "id": v["id"], "result": result})).into_response()
}

#[tokio::test]
async fn an_agent_uses_a_server_whose_key_it_never_sees() {
    let tmp = tempfile::tempdir().expect("tmp");
    let t = tmp.path();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/mcp", l.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(l, Router::new().route("/mcp", post(far))).await });

    ok(
        t,
        &["mcp", "add", "far", "--url", &url, "--private", "X-Key"],
    )
    .await;
    let o = run(t, &["mcp", "add", "far", "--url", &url]).await;
    assert!(!o.status.success(), "there is one of that name");
    assert!(ok(t, &["mcp", "check", "far"]).await.contains("find"));

    // A command is started with its value the same way. This one is
    // Director itself, as the bridge to the other.
    let (exe, home) = (exe(), t.join("home"));
    let (exe, home) = (exe.to_str().expect("exe"), home.to_str().expect("home"));
    let near = ["mcp", "add", "near", "--private", "NEAR_KEY", "--"];
    let near = [&near[..], &[exe, "mcp", "bridge", "--home", home, "far"]].concat();
    ok(t, &near).await;
    assert!(ok(t, &["mcp", "check", "near"]).await.contains("find"));

    let list = ok(t, &["mcp", "list", "--json"]).await;
    let v: Value = serde_json::from_str(&list).expect("json");
    assert_eq!(v["servers"]["far"]["state"], "ready", "{v}");
    assert_eq!(v["servers"]["far"]["tools"], 1, "{v}");

    // As an agent talks to it: every question gets an answer, also when
    // the server fails.
    let mut c = director(t, &["mcp", "bridge", "--home", home, "far"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("bridge");
    let mut to = c.stdin.take().expect("stdin");
    let mut from = BufReader::new(c.stdout.take().expect("stdout")).lines();
    for (id, method, want) in [
        (1, "initialize", "result"),
        (2, "boom", "error"),
        (3, "tools/list", "result"),
    ] {
        let q = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {}});
        to.write_all(format!("{q}\n").as_bytes())
            .await
            .expect("write");
        let line = from.next_line().await.expect("read").expect("line");
        let a: Value = serde_json::from_str(&line).expect("json");
        assert_eq!(a["id"], id);
        assert!(!a[want].is_null(), "{a}");
    }
    drop(to);
    assert!(c.wait().await.expect("ends").success());
}

/// A server on the web whose tool comes with a view.
async fn chart(Json(v): Json<Value>) -> Response {
    let result = match v["method"].as_str() {
        Some("initialize") => json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
        Some("tools/list") => json!({"tools": [{"name": "chart",
            "_meta": {"ui": {"resourceUri": "ui://far/chart"}}}]}),
        Some("tools/call") => json!({"content": []}),
        Some("resources/read") => json!({"contents": [{"text": "<p>chart",
            "mimeType": "text/html;profile=mcp-app"}]}),
        _ => return StatusCode::ACCEPTED.into_response(),
    };
    Json(json!({"jsonrpc": "2.0", "id": v["id"], "result": result})).into_response()
}

#[tokio::test]
async fn what_a_server_shows_is_written_down_before_the_bridge_ends() {
    let tmp = tempfile::tempdir().expect("tmp");
    let t = tmp.path();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/mcp", l.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(l, Router::new().route("/mcp", post(chart))).await });
    ok(t, &["mcp", "add", "far", "--url", &url]).await;
    let (home, views) = (t.join("home"), t.join("views"));
    let (h, v) = (home.to_str().expect("home"), views.to_str().expect("views"));
    let mut c = director(t, &["mcp", "bridge", "--home", h, "--views", v, "far"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("bridge");
    let mut to = c.stdin.take().expect("stdin");
    let mut from = BufReader::new(c.stdout.take().expect("stdout")).lines();
    for (id, method) in [(1, "initialize"), (2, "tools/list"), (3, "tools/call")] {
        let q = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": {"name": "chart"}});
        to.write_all(format!("{q}\n").as_bytes())
            .await
            .expect("write");
        let line = from.next_line().await.expect("read").expect("line");
        let a: Value = serde_json::from_str(&line).expect("json");
        assert_eq!(a["id"], id);
    }
    // The agent is done at once, as one that is started for each message.
    drop(to);
    let rest = from.next_line().await.expect("read");
    assert_eq!(rest, None, "the agent hears nothing of the page");
    assert!(c.wait().await.expect("ends").success());
    let new = director_connect::mcp::views::take(&views);
    assert_eq!(new.len(), 1, "{new:?}");
    assert_eq!(new[0].1.html, "<p>chart");
}

#[tokio::test]
async fn servers_are_pasted_found_and_kept_where_an_agent_reads_them() {
    let tmp = tempfile::tempdir().expect("tmp");
    let t = tmp.path();
    std::fs::create_dir_all(t.join("claude")).expect("mkdir");
    let own = r#"{"mcpServers": {"notes": {"command": "git", "args": ["notes"]}}}"#;
    std::fs::write(t.join("claude/.claude.json"), own).expect("write");
    ok(
        t,
        &[
            "mcp",
            "paste",
            "claude mcp add --transport http docs https://docs.example/mcp",
        ],
    )
    .await;
    assert!(ok(t, &["mcp", "find"]).await.contains("git notes"));
    ok(t, &["mcp", "copy", "claude", "notes"]).await;
    ok(t, &["mcp", "keep", "cursor", "on"]).await;
    let cursor = || -> Value {
        let b = std::fs::read(t.join(".cursor/mcp.json")).expect("file");
        serde_json::from_slice::<Value>(&b).expect("json")["mcpServers"].clone()
    };
    assert_eq!(cursor()["docs"]["url"], "https://docs.example/mcp");
    assert_eq!(cursor()["notes"]["args"], json!(["notes"]));
    ok(t, &["mcp", "switch", "docs", "off", "--agent", "cursor"]).await;
    assert!(cursor()["docs"].is_null() && !cursor()["notes"].is_null());
    ok(t, &["mcp", "remove", "notes"]).await;
    assert!(cursor()["notes"].is_null());
    let theirs = std::fs::read_to_string(t.join("claude/.claude.json")).expect("read");
    assert_eq!(theirs, own, "only read");
}
