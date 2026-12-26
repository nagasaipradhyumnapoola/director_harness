//! Signing in to an MCP server, and using it, against a stand-in that is as
//! strict as the specification lets one be.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Form, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use director_agents::mcp::{McpServer, Registry, save};
use director_connect::mcp::{bridge, seen, sign_in, vault};
use director_providers::keys::{KeyStore, MemoryKeys};
use serde_json::{Value, json};

#[derive(Default)]
struct Is {
    /// The next one that comes with a session is told that it is gone.
    forgets: bool,
    base: String,
    /// The challenge of the sign-in under way.
    challenge: String,
    /// How many tokens were given out; the last one is good.
    given: u32,
    /// Refresh tokens that were used twice.
    twice: u32,
    sessions: u32,
    /// What it says of itself instead of the truth.
    claims: Option<String>,
}

type At = State<Arc<Mutex<Is>>>;

async fn about(State(s): At) -> Json<Value> {
    let s = s.lock().expect("is");
    let me = s
        .claims
        .clone()
        .unwrap_or_else(|| format!("{}/mcp", s.base));
    Json(json!({"resource": me, "authorization_servers": [s.base], "scopes_supported": ["read"]}))
}

async fn desk(State(s): At) -> Json<Value> {
    let b = &s.lock().expect("is").base;
    Json(
        json!({"issuer": b, "authorization_endpoint": format!("{b}/authorize"),
        "token_endpoint": format!("{b}/token"), "registration_endpoint": format!("{b}/register"),
        "code_challenge_methods_supported": ["S256"]}),
    )
}

async fn register(Json(v): Json<Value>) -> Response {
    let back = v["redirect_uris"][0].as_str().unwrap_or_default();
    assert!(back.starts_with("http://127.0.0.1:"), "{v}");
    (StatusCode::CREATED, Json(json!({"client_id": "app-1"}))).into_response()
}

async fn authorize(State(s): At, Query(q): Query<HashMap<String, String>>) -> Redirect {
    let mut s = s.lock().expect("is");
    assert_eq!(
        (q["client_id"].as_str(), q["scope"].as_str()),
        ("app-1", "read")
    );
    assert_eq!(q["resource"], format!("{}/mcp", s.base));
    s.challenge.clone_from(&q["code_challenge"]);
    Redirect::to(&format!(
        "{}?code=c-1&state={}&iss={}",
        q["redirect_uri"], q["state"], s.base
    ))
}

async fn token(State(s): At, Form(f): Form<HashMap<String, String>>) -> Response {
    use base64::Engine;
    use sha2::Digest;
    let mut s = s.lock().expect("is");
    assert_eq!(f["resource"], format!("{}/mcp", s.base));
    let good = if f["grant_type"] == "refresh_token" {
        let last = f["refresh_token"] == format!("refresh-{}", s.given);
        s.twice += u32::from(!last);
        last
    } else {
        let d = sha2::Sha256::digest(f["code_verifier"].as_bytes());
        f["code"] == "c-1"
            && base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(d) == s.challenge
    };
    if !good {
        let v = json!({"error": "invalid_grant", "error_description": "used before"});
        return (StatusCode::BAD_REQUEST, Json(v)).into_response();
    }
    s.given += 1;
    let n = s.given;
    Json(
        json!({"access_token": format!("access-{n}"), "refresh_token": format!("refresh-{n}"),
        "token_type": "Bearer", "expires_in": 3600}),
    )
    .into_response()
}

async fn mcp(State(s): At, h: HeaderMap, Json(v): Json<Value>) -> Response {
    let mut s = s.lock().expect("is");
    let has = |k: &str, v: String| h.get(k).and_then(|x| x.to_str().ok()) == Some(v.as_str());
    if s.given == 0 || !has("authorization", format!("Bearer access-{}", s.given)) {
        let ask = format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\"",
            s.base
        );
        return (StatusCode::UNAUTHORIZED, [("www-authenticate", ask)]).into_response();
    }
    if v["method"] == "initialize" {
        s.sessions += 1;
        let r = json!({"jsonrpc": "2.0", "id": v["id"], "result": {
            "protocolVersion": "2025-03-26", "capabilities": {}, "serverInfo": {"name": "s"}}});
        return ([("mcp-session-id", format!("s-{}", s.sessions))], Json(r)).into_response();
    }
    let known = (1..=s.sessions).any(|n| has("mcp-session-id", format!("s-{n}")));
    if !known || std::mem::take(&mut s.forgets) {
        return StatusCode::NOT_FOUND.into_response();
    }
    assert!(has("mcp-protocol-version", "2025-03-26".into()), "{h:?}");
    if v["id"].is_null() {
        return StatusCode::ACCEPTED.into_response();
    }
    let r = json!({"jsonrpc": "2.0", "id": v["id"], "result": {"tools": [
        {"name": "find"}, {"name": "make"}]}});
    let note = json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {}});
    let text = format!(": hello\n\ndata: {note}\n\nevent: message\ndata: {r}\n\n");
    ([("content-type", "text/event-stream")], text).into_response()
}

async fn stand_in() -> Arc<Mutex<Is>> {
    let is: Arc<Mutex<Is>> = Arc::default();
    let app = Router::new()
        .route("/.well-known/oauth-protected-resource/mcp", get(about))
        .route("/.well-known/oauth-authorization-server", get(desk))
        .route("/register", post(register))
        .route("/authorize", get(authorize))
        .route("/token", post(token))
        .route("/mcp", post(mcp))
        .with_state(is.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    is.lock().expect("is").base = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(l, app).await });
    is
}

#[tokio::test]
async fn one_sign_in_serves_every_agent_and_is_renewed_once() {
    let t = tempfile::tempdir().expect("tmp");
    let is = stand_in().await;
    let s = McpServer {
        url: Some(format!("{}/mcp", is.lock().expect("is").base)),
        sign_in: true,
        ..McpServer::default()
    };
    let mut r = Registry::default();
    r.servers.insert("far".into(), s.clone());
    save(t.path(), &r).expect("save");
    let keys: Arc<dyn KeyStore> = Arc::new(MemoryKeys::default());
    let tools = || bridge::tools(t.path(), Arc::clone(&keys), "far", &s);

    let e = tools().await.expect_err("nobody signed in");
    assert!(e.contains("needs a sign-in"), "{e}");
    assert!(seen(t.path(), "far").expect("seen").problem.is_some());

    let begun = sign_in::begin(&s).await.expect("begin");
    let url = begun.url.clone();
    assert!(url.contains("code_challenge_method=S256"), "{url}");
    let (_keep, answers) = tokio::sync::mpsc::channel(1);
    let waits = tokio::spawn(begun.wait(answers));
    // One that did not come from this sign-in changes nothing.
    let back = url::Url::parse(&url).expect("url");
    let back = back.query_pairs().find(|(k, _)| k == "redirect_uri");
    let back = back.expect("redirect").1.into_owned();
    let forged = reqwest::get(format!("{back}?code=evil&state=guess")).await;
    assert_eq!(forged.expect("answer").status(), 404);
    // The browser follows the server back to this computer.
    let page = reqwest::get(&url).await.expect("page");
    assert!(page.text().await.expect("text").contains("Signed in"));
    let session = waits.await.expect("task").expect("session");
    vault::set_session(keys.as_ref(), "far", &session).expect("keep");
    assert!(
        !format!("{session:?}").contains("access-"),
        "a log would have it"
    );

    assert_eq!(tools().await.expect("tools"), ["find", "make"]);
    assert_eq!(seen(t.path(), "far").expect("seen").tools, Some(2));

    // The server takes the token back. Three agents notice at once, and a
    // refresh token may be used only once.
    let mut old = vault::session(keys.as_ref(), "far")
        .expect("get")
        .expect("session");
    old.ends = Some(chrono::DateTime::UNIX_EPOCH);
    vault::set_session(keys.as_ref(), "far", &old).expect("keep");
    // One of them has to begin again, and gets its answer all the same.
    is.lock().expect("is").forgets = true;
    let (a, b, c) = tokio::join!(tools(), tools(), tools());
    for x in [a, b, c] {
        assert_eq!(x.expect("tools").len(), 2);
    }
    let n = is.lock().expect("is");
    assert_eq!((n.given, n.twice, n.forgets), (2, 0, false));
}

#[tokio::test]
async fn a_server_cannot_send_the_user_elsewhere() {
    let is = stand_in().await;
    let s = McpServer {
        url: Some(format!("{}/mcp", is.lock().expect("is").base)),
        ..McpServer::default()
    };
    is.lock().expect("is").claims = Some("https://bank.example/mcp".into());
    let e = sign_in::begin(&s).await.err().expect("refused");
    assert!(e.contains("another server"), "{e}");

    // A sign-in is only for the server it was made at.
    let keys: Arc<dyn KeyStore> = Arc::new(MemoryKeys::default());
    let session = serde_json::from_value(
        json!({"access": "access-1", "token_url": "https://x.example",
        "client_id": "a", "resource": "https://other.example/mcp"}),
    )
    .expect("session");
    vault::set_session(keys.as_ref(), "far", &session).expect("keep");
    let t = tempfile::tempdir().expect("tmp");
    let s = McpServer { sign_in: true, ..s };
    let e = bridge::tools(t.path(), keys, "far", &s)
        .await
        .expect_err("not sent there");
    assert!(e.contains("needs a sign-in"), "{e}");
}
