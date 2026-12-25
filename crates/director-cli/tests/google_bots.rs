//! The owner's Gmail and calendar for bots (row O-H02, ADR-085), through the
//! real server and the real `director run`, against a stand-in for Google
//! and a model that answers from a script.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Form, Path as UrlPath, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Json, Router, routing::get, routing::post};
use base64::Engine as _;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use director_core::bots::{self, Asker, Request};
use director_providers::keys::{KeyStore, MemoryKeys};
use director_server::{Config, bind, serve};
use serde_json::{Value, json};
use sha2::Digest as _;

#[derive(Default)]
struct Is {
    /// When the calendar was made.
    began: chrono::DateTime<chrono::Utc>,
    challenge: String,
    scope: String,
    /// How many access tokens were given out; the last one is good.
    given: u32,
    ended: Vec<String>,
    /// Id, sender, subject, text, and when it came in milliseconds.
    mail: Vec<(String, String, String, String, i64)>,
    searches: Vec<String>,
    drafts: Vec<Value>,
    /// What the model was sent.
    told: Vec<String>,
}

type At = State<Arc<Mutex<Is>>>;

async fn authorize(State(s): At, Query(q): Query<HashMap<String, String>>) -> Redirect {
    let mut s = s.lock().expect("is");
    assert_eq!(q["client_id"], "app-1");
    assert_eq!(q["prompt"], "consent");
    assert!(!q.contains_key("resource"), "Google knows no such thing");
    s.challenge = q["code_challenge"].clone();
    s.scope = q["scope"].clone();
    let (back, state) = (&q["redirect_uri"], &q["state"]);
    Redirect::to(&format!("{back}?code=c-1&state={state}"))
}

async fn token(State(s): At, Form(f): Form<HashMap<String, String>>) -> Json<Value> {
    let mut s = s.lock().expect("is");
    assert_eq!(f["client_secret"], "shh");
    if f["grant_type"] == "authorization_code" {
        let made = URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(&f["code_verifier"]));
        assert_eq!(made, s.challenge);
    } else {
        assert_eq!(f["refresh_token"], "again");
    }
    s.given += 1;
    Json(
        json!({"access_token": format!("access-{}", s.given), "expires_in": 3600,
        "refresh_token": "again", "token_type": "Bearer", "scope": s.scope}),
    )
}

async fn revoke(State(s): At, Form(f): Form<HashMap<String, String>>) {
    s.lock().expect("is").ended.push(f["token"].clone());
}

fn may(s: &Is, h: &HeaderMap) -> Result<(), Response> {
    let good = format!("Bearer access-{}", s.given);
    if h.get("authorization").is_some_and(|v| v == good.as_str()) {
        return Ok(());
    }
    let e = json!({"error": {"code": 401, "message": "Invalid Credentials"}});
    Err((StatusCode::UNAUTHORIZED, Json(e)).into_response())
}

async fn list(
    State(s): At,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, Response> {
    let mut s = s.lock().expect("is");
    may(&s, &h)?;
    let after = q["q"].split("after:").nth(1);
    let after: i64 = after.map_or(0, |t| t.trim().parse().expect("seconds"));
    s.searches.push(q["q"].clone());
    let all: Vec<Value> = (s.mail.iter().rev())
        .filter(|m| m.4 >= after * 1000)
        .map(|m| json!({"id": m.0}))
        .collect();
    Ok(Json(json!({ "messages": all })))
}

async fn message(
    State(s): At,
    h: HeaderMap,
    UrlPath(id): UrlPath<String>,
) -> Result<Json<Value>, Response> {
    let s = s.lock().expect("is");
    may(&s, &h)?;
    let m = s.mail.iter().find(|m| m.0 == id).expect("the mail");
    Ok(Json(json!({
        "id": m.0, "threadId": "t-1", "internalDate": m.4.to_string(),
        "payload": {"mimeType": "text/plain", "body": {"data": URL_SAFE.encode(&m.3)}, "headers": [
            {"name": "From", "value": m.1}, {"name": "To", "value": "me@example.com"},
            {"name": "Subject", "value": m.2}, {"name": "Message-ID", "value": "<1@example.com>"}]}
    })))
}

async fn draft(State(s): At, h: HeaderMap, Json(v): Json<Value>) -> Result<Json<Value>, Response> {
    let mut s = s.lock().expect("is");
    may(&s, &h)?;
    s.drafts.push(v);
    Ok(Json(json!({"id": "d-1"})))
}

async fn events(State(s): At, h: HeaderMap) -> Result<Json<Value>, Response> {
    let s = s.lock().expect("is");
    may(&s, &h)?;
    let at = |m: i64| (s.began + chrono::Duration::minutes(m)).to_rfc3339();
    Ok(Json(json!({"items": [
        {"id": "e1", "summary": "Standup", "start": {"dateTime": at(5)}, "end": {"dateTime": at(20)}},
        {"id": "e2", "summary": "Party I declined", "start": {"dateTime": at(6)},
         "end": {"dateTime": at(9)}, "attendees": [{"self": true, "responseStatus": "declined"}]}
    ]})))
}

/// The model: it answers the mail it was shown, whoever asks.
async fn model(State(s): At, Json(req): Json<Value>) -> Json<Value> {
    let all: Vec<&str> = (req["messages"].as_array().into_iter().flatten())
        .filter_map(|m| m["content"].as_str())
        .collect();
    s.lock().expect("is").told.push(all.join("\n"));
    let text = "Ann asks for lunch.\n\nDRAFT\nREPLY: m1\n\nDear Ann,\n\nyes, gladly.\nEND DRAFT\nThat is all.";
    Json(json!({
        "choices": [{"message": {"role": "assistant", "content": text}, "finish_reason": "stop"}],
        "usage": {"prompt_tokens": 10, "completion_tokens": 5}
    }))
}

struct World {
    api: String,
    token: String,
    /// `/projects/<id>`.
    at: String,
    model: String,
    state: PathBuf,
    home: PathBuf,
    is: Arc<Mutex<Is>>,
    keys: Arc<MemoryKeys>,
    http: reqwest::Client,
    _tmp: tempfile::TempDir,
}

impl World {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tmp");
        let (home, repo) = (tmp.path().join("home"), tmp.path().join("app"));
        std::fs::create_dir_all(&repo).expect("repo");
        std::fs::create_dir_all(&home).expect("home");
        std::fs::write(repo.join("README.md"), "# App\n").expect("readme");
        let l = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}", l.local_addr().expect("addr"));
        let is = Arc::new(Mutex::new(Is {
            began: chrono::Utc::now(),
            ..Is::default()
        }));
        let app = Router::new()
            .route("/auth", get(authorize))
            .route("/token", post(token))
            .route("/revoke", post(revoke))
            .route("/gmail/v1/users/me/messages", get(list))
            .route("/gmail/v1/users/me/messages/{id}", get(message))
            .route("/gmail/v1/users/me/drafts", post(draft))
            .route("/calendar/v3/calendars/primary/events", get(events))
            .route("/v1/chat/completions", post(model))
            .with_state(is.clone());
        tokio::spawn(async move { axum::serve(l, app).await.expect("Google") });
        // Another address than Google's own, before anybody has signed in.
        let saved = json!({"google": {"client": "", "url": base}});
        std::fs::write(home.join("connections.json"), saved.to_string()).expect("write");

        let keys = Arc::new(MemoryKeys::default());
        let (listener, state) = bind(Config {
            home: home.clone(),
            exe: std::env::var_os("DIRECTOR_TEST_BIN")
                .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from),
            addr: "127.0.0.1:0".parse().expect("addr"),
            keys: Some(keys.clone()),
        })
        .await
        .expect("api");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(serve(listener, state, std::future::pending()));
        let mut w = Self {
            api: format!("http://127.0.0.1:{port}/api/v1"),
            token: std::fs::read_to_string(home.join("server").join("token")).expect("token"),
            at: String::new(),
            model: String::new(),
            state: director_core::home::project_state_dir(&home, &repo),
            home,
            is,
            keys,
            http: reqwest::Client::new(),
            _tmp: tmp,
        };
        let p = w.post("/projects", json!({ "repo": repo })).await;
        w.at = format!("/projects/{}", p["id"].as_str().expect("id"));
        let m = json!({"preset": "openai-compatible", "account": "local",
            "base_url": format!("{base}/v1"), "default_model": "scripted"});
        let m = w.post("/providers/connect", m).await;
        w.model = m["model_ref"].as_str().expect("ref").to_owned();
        w
    }

    async fn send(&self, r: reqwest::RequestBuilder) -> Value {
        let r = r.bearer_auth(&self.token).send().await.expect("request");
        let code = r.status().as_u16();
        let v = r.json().await.unwrap_or(Value::Null);
        assert_eq!(code, 200, "{v}");
        v
    }
    async fn get(&self, path: &str) -> Value {
        self.send(self.http.get(format!("{}{path}", self.api)))
            .await
    }
    async fn post(&self, path: &str, b: Value) -> Value {
        self.send(self.http.post(format!("{}{path}", self.api)).json(&b))
            .await
    }

    fn mail(&self, id: &str, text: &str) {
        let now = chrono::Utc::now().timestamp_millis();
        let from = "Ann <ann@example.com>".to_owned();
        let one = (id.to_owned(), from, "Lunch".into(), text.into(), now);
        self.is.lock().expect("is").mail.push(one);
    }

    async fn sign_in(&self) {
        let b = json!({"client": "app-1", "secret": "shh", "drafts": true});
        let url = self.post("/google/sign-in", b).await["url"].clone();
        let url = url.as_str().expect("url");
        assert_eq!(self.get("/connections").await["google"]["url"], url);
        // The browser follows Google back to this computer.
        let page = reqwest::get(url).await.expect("page");
        assert!(page.text().await.expect("text").contains("Signed in"));
        // Asked all the time, so also in the moment in which it ends.
        let began = std::time::Instant::now();
        while began.elapsed() < Duration::from_secs(20) {
            let g = self.get("/connections").await["google"].clone();
            if g["url"].is_null() {
                assert_eq!(
                    (&g["client"], &g["drafts"]),
                    (&json!("app-1"), &json!(true))
                );
                assert_eq!(g["why"], Value::Null);
                return;
            }
        }
        panic!("the sign-in did not end");
    }

    /// The bot's items once there are `n` and all are over, newest first.
    async fn done(&self, n: usize) -> Vec<Value> {
        let mut all = Vec::new();
        for _ in 0..240 {
            let v = self.get(&format!("{}/bots/mate", self.at)).await;
            all = v["items"].as_array().cloned().unwrap_or_default();
            let over = |i: &Value| i["state"] != "pending" && i["state"] != "active";
            if all.len() >= n && all.iter().all(over) {
                return all;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        panic!("not {n} done: {all:#?}");
    }

    fn told(&self) -> String {
        self.is
            .lock()
            .expect("is")
            .told
            .last()
            .expect("told")
            .clone()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_reads_the_owner_s_mail_for_the_owner_and_drafts() {
    let w = World::new().await;
    w.sign_in().await;
    w.mail("m1", "Lunch on Friday?");
    let bot = json!({"name": "mate", "model": w.model, "new": true, "who_can_ask": ["slack:U1"],
        "google": {"mail": "is:unread", "days": 2, "drafts": true}});
    w.post(&format!("{}/bots", w.at), bot).await;

    // Google took the token back early: it is renewed on the way.
    w.is.lock().expect("is").given += 1;
    w.post(
        &format!("{}/bots/mate/ask", w.at),
        json!({"text": "What is new?"}),
    )
    .await;
    let i = w.done(1).await[0].clone();
    assert_eq!(i["state"], "completed", "{i}");
    assert_eq!(i["answer"], "Ann asks for lunch.\n\nThat is all.", "{i}");
    let told = w.told();
    for x in ["Lunch on Friday?", "Mail m1", "Standup", "END DRAFT"] {
        assert!(told.contains(x), "no {x} in {told}");
    }
    assert!(!told.contains("declined"), "{told}");
    assert_eq!(i["drafts"][0]["to"], "ann@example.com", "{i}");
    assert!(i["drafts"][0].get("why").is_none(), "{i}");
    {
        let is = w.is.lock().expect("is");
        assert_eq!((is.given, is.drafts.len()), (3, 1));
        assert_eq!(is.searches[0], "is:unread");
        let m = &is.drafts[0]["message"];
        assert_eq!(m["threadId"], "t-1");
        let raw = URL_SAFE.decode(m["raw"].as_str().expect("raw"));
        let raw = String::from_utf8(raw.expect("base64")).expect("text");
        for x in [
            "To: ann@example.com",
            "Subject: Re: Lunch",
            "In-Reply-To: <1@example.com>",
        ] {
            assert!(raw.contains(x), "no {x} in {raw}");
        }
    }

    // Somebody who may ask it gets nothing of the owner's, and what the
    // model writes for them is no draft.
    let b = bots::load(&w.state, "mate").expect("bot");
    let theirs = Request::new(Asker::Person("slack:U1".into()), "What is in the mail?");
    bots::ask(&w.state, &b, theirs).expect("ask");
    let i = w.done(2).await[0].clone();
    assert!(i.get("drafts").is_none(), "{i}");
    let told = w.told();
    assert!(told.contains("What is in the mail?"), "{told}");
    for x in ["Lunch on Friday?", "Standup", "END DRAFT", "Ann"] {
        assert!(!told.contains(x), "{x} in {told}");
    }
    assert_eq!(w.is.lock().expect("is").drafts.len(), 1);

    // Forgotten here and at Google.
    w.post("/connections/google/remove", json!({})).await;
    assert_eq!(w.is.lock().expect("is").ended, ["again"]);
    assert_eq!(w.get("/connections").await["google"]["connected"], false);
    let saved = std::fs::read_to_string(w.home.join("connections.json")).expect("saved");
    assert!(!saved.contains("app-1"), "{saved}");
    let kept = w.keys.get("{}:session").expect("keys");
    assert!(kept.is_none(), "it was left");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mail_and_an_event_start_their_automations_once() {
    let w = World::new().await;
    w.sign_in().await;
    w.mail("m0", "From before.");
    w.is.lock().expect("is").mail[0].4 -= 3_600_000;
    let bot = json!({"name": "mate", "model": w.model, "new": true});
    w.post(&format!("{}/bots", w.at), bot).await;
    let auto = |name: &str, when: &str| json!({"name": name, "schedule": when, "task": "Tell me about it.", "bot": "mate"});
    let at = format!("{}/automations", w.at);
    w.post(&at, auto("before-events", "event: 10")).await;
    let i = w.done(1).await[0].clone();
    assert_eq!(i["from"], json!({"by": "schedule", "who": "before-events"}));
    assert_eq!(i["outside"], true, "others wrote it: {i}");
    let data = i["data"].as_str().expect("data");
    assert!(
        data.contains("Standup") && !data.contains("declined"),
        "{data}"
    );

    w.post(&at, auto("on-mail", "mail: from:ann")).await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    w.mail("m1", "Lunch on Friday?");
    // Saved again, it looks at once; twice, and it runs once.
    for _ in 0..2 {
        w.post(&at, auto("on-mail", "mail: from:ann")).await;
        tokio::time::sleep(Duration::from_millis(1500)).await;
    }
    let all = w.done(2).await;
    assert_eq!(all.len(), 2, "{all:#?}");
    let data = all[0]["data"].as_str().expect("data");
    assert!(data.contains("Lunch on Friday?") && !data.contains("From before."));
    let searches = w.is.lock().expect("is").searches.clone();
    assert!(searches[0].starts_with("(from:ann) after:"), "{searches:?}");

    // Without Google it says so, once.
    w.post("/connections/google/remove", json!({})).await;
    for _ in 0..2 {
        w.post(&at, auto("on-mail", "mail: from:ann")).await;
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    let all = w.get(&at).await;
    let mine = all
        .as_array()
        .expect("all")
        .iter()
        .find(|a| a["name"] == "on-mail");
    let past = mine.expect("it")["history"]
        .as_array()
        .expect("history")
        .clone();
    let failed: Vec<&Value> = past.iter().filter(|o| o["what"] == "failed").collect();
    assert_eq!(failed.len(), 1, "{past:#?}");
    assert!(
        failed[0]["detail"]
            .as_str()
            .expect("why")
            .contains("not connected")
    );
}
