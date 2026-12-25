//! The self-hostable relay (spec §66 "connectivity", §155): one small
//! HTTP service the user runs on a home server, a VPS or a laptop that
//! stays on. It stores sealed values for paired devices and serves the
//! mobile web client. It sees ciphertext only and runs no agents.
//!
//! Every device has its own bearer token, kept on the relay only as a
//! SHA-256 hash and limited to one project's keys. The admin token, made
//! when the relay first starts, can add and revoke device tokens. Pairing
//! hands a phone a link whose fragment (never sent to any server) carries
//! the relay address, the phone's token and the project identity.
//!
//! It also passes frames between a phone and a computer that are both
//! connected now ([`crate::live`]). It reads none of them and keeps none.
//!
//! What the relay cannot see, it can still change for a browser: the web
//! client it serves is the code that holds the project key on the phone. A
//! relay operator, or anyone who can rewrite its responses, could serve a
//! client that sends the key away. So the relay must be one the user runs or
//! trusts, reached over https (plain http only on this machine), and
//! [`Pairing::link`] refuses to make a link for anything else. Rust devices
//! never run code from the relay and are not exposed this way.
//!
//! The relay caps each value at [`MAX_VALUE`] but keeps no quota per
//! device: a paired device can fill the relay's disk. Pair only devices you
//! own, and give the relay its own volume when the disk is shared.

use director_contracts::managed::{self, Ability};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path as UrlPath, Query, State, WebSocketUpgrade},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

use crate::{
    folder::FolderStore,
    live,
    store::{Etag, ObjectStore, Put, StoreError, check_key, check_prefix},
};

/// Largest value a device may store: version objects are compressed files.
pub const MAX_VALUE: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TokenEntry {
    name: String,
    /// SHA-256 of the token, hex.
    hash: String,
    /// The one project this token may touch; `None` only for the admin.
    project: Option<String>,
    admin: bool,
    created_at: DateTime<Utc>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Tokens {
    tokens: Vec<TokenEntry>,
}

/// A device token as the admin sees it (never the token itself).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceToken {
    pub name: String,
    pub project: Option<String>,
    pub admin: bool,
    pub created_at: DateTime<Utc>,
}

pub struct Relay {
    store: FolderStore,
    tokens: RwLock<Tokens>,
    tokens_path: PathBuf,
    rooms: live::Rooms,
}

fn sha_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn new_token() -> Result<String, StoreError> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| StoreError::Io(e.to_string()))?;
    Ok(format!(
        "drt_{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    ))
}

fn valid_name(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl Relay {
    /// Opens the relay's folder. On first start it makes the admin token
    /// and returns it: the only time it is shown.
    pub fn open(dir: &Path) -> Result<(Arc<Self>, Option<String>), StoreError> {
        std::fs::create_dir_all(dir)?;
        let store = FolderStore::new(dir.join("store"))?;
        let tokens_path = dir.join("tokens.json");
        let (tokens, admin) = match std::fs::read(&tokens_path) {
            Ok(b) => (
                serde_json::from_slice(&b).map_err(|e| StoreError::Protocol(e.to_string()))?,
                None,
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let t = new_token()?;
                let tokens = Tokens {
                    tokens: vec![TokenEntry {
                        name: "admin".into(),
                        hash: sha_hex(&t),
                        project: None,
                        admin: true,
                        created_at: Utc::now(),
                    }],
                };
                save_tokens(&tokens_path, &tokens)?;
                (tokens, Some(t))
            }
            Err(e) => return Err(e.into()),
        };
        Ok((
            Arc::new(Self {
                store,
                tokens: RwLock::new(tokens),
                tokens_path,
                rooms: live::Rooms::default(),
            }),
            admin,
        ))
    }

    /// Adds a device token limited to `project`, replacing one of the same name.
    pub async fn add_device(&self, name: &str, project: &str) -> Result<String, StoreError> {
        if !valid_name(name) || name == "admin" {
            return Err(StoreError::BadKey(name.to_owned()));
        }
        check_key(&format!("p/{project}"))?;
        let t = new_token()?;
        let mut guard = self.tokens.write().await;
        // Change a copy and save it first: a failed save must not leave a
        // token working that the file does not know about.
        let mut tokens = Tokens {
            tokens: guard.tokens.clone(),
        };
        tokens.tokens.retain(|e| e.name != name);
        tokens.tokens.push(TokenEntry {
            name: name.to_owned(),
            hash: sha_hex(&t),
            project: Some(project.to_owned()),
            admin: false,
            created_at: Utc::now(),
        });
        save_tokens(&self.tokens_path, &tokens)?;
        *guard = tokens;
        // Whoever is connected with the one before is not that device now.
        self.rooms.end(name);
        Ok(t)
    }

    /// Revokes a device: its token stops working at once.
    ///
    /// Revoking does not change the project key: a device that was paired
    /// still holds it and can read any sealed value it obtains elsewhere.
    /// Rotating the key means starting a new project in the cloud.
    pub async fn revoke(&self, name: &str) -> Result<bool, StoreError> {
        let mut guard = self.tokens.write().await;
        // It gets no more notifications either. First, so that a revoke that
        // reports success has done this too.
        for e in guard.tokens.iter().filter(|e| e.name == name && !e.admin) {
            if let Some(p) = &e.project {
                self.store.delete(&format!("p/{p}/push/{name}")).await?;
            }
        }
        let mut tokens = Tokens {
            tokens: guard.tokens.clone(),
        };
        tokens.tokens.retain(|e| e.name != name || e.admin);
        let removed = tokens.tokens.len() != guard.tokens.len();
        if removed {
            // Saved before it takes effect here, so a revoke that reports
            // success also survives a restart.
            save_tokens(&self.tokens_path, &tokens)?;
            *guard = tokens;
            self.rooms.end(name);
        }
        Ok(removed)
    }

    pub async fn devices(&self) -> Vec<DeviceToken> {
        self.tokens
            .read()
            .await
            .tokens
            .iter()
            .map(|e| DeviceToken {
                name: e.name.clone(),
                project: e.project.clone(),
                admin: e.admin,
                created_at: e.created_at,
            })
            .collect()
    }

    async fn caller(&self, headers: &HeaderMap) -> Option<TokenEntry> {
        let t = headers
            .get(header::AUTHORIZATION)?
            .to_str()
            .ok()?
            .strip_prefix("Bearer ")?;
        self.whose(t).await
    }

    async fn whose(&self, token: &str) -> Option<TokenEntry> {
        let h = sha_hex(token.trim());
        self.tokens
            .read()
            .await
            .tokens
            .iter()
            .find(|e| e.hash == h)
            .cloned()
    }
}

fn save_tokens(path: &Path, tokens: &Tokens) -> Result<(), StoreError> {
    let json =
        serde_json::to_vec_pretty(tokens).map_err(|e| StoreError::Protocol(e.to_string()))?;
    let tmp = path.with_extension("tmp");
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create(true).truncate(true);
    // Hashes only, but still nobody else's to read on a shared machine.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    std::io::Write::write_all(&mut open.open(&tmp)?, &json)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn may_touch(who: &TokenEntry, key: &str) -> bool {
    who.admin
        || who
            .project
            .as_deref()
            .is_some_and(|p| key.starts_with(&format!("p/{p}/")) || key == format!("p/{p}/"))
}

/// What a device may write, by the shape of the key inside its project.
/// Values other devices rely on are created once (objects, jobs, messages,
/// results) or moved only from the version the writer read (the head, a
/// lease); only a runtime's own status line may be overwritten freely.
fn device_may_write(key: &str, cond: &Put) -> bool {
    let rest: Vec<&str> = key.splitn(3, '/').nth(2).unwrap_or("").split('/').collect();
    let create_only = matches!(cond, Put::IfAbsent);
    let cas = matches!(cond, Put::IfAbsent | Put::IfMatch(_));
    match rest.as_slice() {
        // What a phone reads to look at files (ADR-042) is written once too.
        ["o" | "b" | "t", _] | ["j", _, "job" | "result"] | ["j", _, "m", _] | ["vapid"] => {
            create_only
        }
        ["head"] | ["j", _, "lease"] => cas,
        ["rt", _] | ["hook", _] | ["push", _] => true,
        _ => false,
    }
}

/// What a device may take away: a webhook, and the calls it has read.
fn device_may_delete(key: &str) -> bool {
    let rest: Vec<&str> = key.splitn(3, '/').nth(2).unwrap_or("").split('/').collect();
    matches!(
        rest.as_slice(),
        ["hook", _] | ["hook-in", _, _] | ["push", _]
    )
}

fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(serde_json::json!({ "error": msg }))).into_response()
}

fn store_error(e: &StoreError) -> Response {
    match e {
        StoreError::Conflict => error(StatusCode::PRECONDITION_FAILED, "condition failed"),
        StoreError::BadKey(_) => error(StatusCode::BAD_REQUEST, "invalid key"),
        _ => error(StatusCode::INTERNAL_SERVER_ERROR, "storage failed"),
    }
}

fn tag_header(tag: &Etag) -> HeaderValue {
    HeaderValue::from_str(&format!("\"{}\"", tag.0)).unwrap_or(HeaderValue::from_static("\"\""))
}

fn unquote(v: &str) -> String {
    v.trim().trim_matches('"').to_owned()
}

/// The write's condition. A condition header that is present but cannot
/// be read refuses the write rather than turning it into an unconditional
/// one.
fn condition(h: &HeaderMap) -> Option<Put> {
    let none = h.get(header::IF_NONE_MATCH);
    let tag = h.get(header::IF_MATCH);
    match (none, tag) {
        (None, None) => Some(Put::Any),
        (Some(v), None) => (v.to_str().ok()?.trim() == "*").then_some(Put::IfAbsent),
        (None, Some(v)) => {
            let t = unquote(v.to_str().ok()?);
            let ok = !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric());
            ok.then_some(Put::IfMatch(Etag(t)))
        }
        (Some(_), Some(_)) => None,
    }
}

type Shared = State<Arc<Relay>>;

async fn get_value(State(r): Shared, UrlPath(key): UrlPath<String>, h: HeaderMap) -> Response {
    let Some(who) = r.caller(&h).await else {
        return error(StatusCode::UNAUTHORIZED, "unknown token");
    };
    if check_key(&key).is_err() || !may_touch(&who, &key) {
        return error(StatusCode::FORBIDDEN, "not this token's project");
    }
    match r.store.get(&key).await {
        Ok(Some((body, tag))) => {
            let mut resp = body.into_response();
            resp.headers_mut().insert(header::ETAG, tag_header(&tag));
            resp
        }
        Ok(None) => error(StatusCode::NOT_FOUND, "not found"),
        Err(e) => store_error(&e),
    }
}

async fn put_value(
    State(r): Shared,
    UrlPath(key): UrlPath<String>,
    h: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(who) = r.caller(&h).await else {
        return error(StatusCode::UNAUTHORIZED, "unknown token");
    };
    if check_key(&key).is_err() || !may_touch(&who, &key) {
        return error(StatusCode::FORBIDDEN, "not this token's project");
    }
    let Some(cond) = condition(&h) else {
        return error(StatusCode::BAD_REQUEST, "unreadable condition header");
    };
    if !who.admin && !device_may_write(&key, &cond) {
        return error(
            StatusCode::FORBIDDEN,
            "devices may only create this value or move it from the version they read",
        );
    }
    // Where a phone is reached goes away with its token, by its name.
    if let Some(p) = who.project.as_deref().filter(|_| !who.admin)
        && let Some(name) = key.strip_prefix(&format!("p/{p}/push/"))
        && name != who.name
    {
        return error(StatusCode::FORBIDDEN, "a device registers itself alone");
    }
    match r.store.put(&key, body.to_vec(), cond).await {
        Ok(tag) => {
            let mut resp = StatusCode::OK.into_response();
            resp.headers_mut().insert(header::ETAG, tag_header(&tag));
            resp
        }
        Err(e) => store_error(&e),
    }
}

async fn delete_value(State(r): Shared, UrlPath(key): UrlPath<String>, h: HeaderMap) -> Response {
    let Some(who) = r.caller(&h).await else {
        return error(StatusCode::UNAUTHORIZED, "unknown token");
    };
    if !who.admin && !device_may_delete(&key) {
        return error(StatusCode::FORBIDDEN, "only the admin token deletes this");
    }
    if check_key(&key).is_err() || !may_touch(&who, &key) {
        return error(StatusCode::FORBIDDEN, "not this token's project");
    }
    match r.store.delete(&key).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => store_error(&e),
    }
}

#[derive(Deserialize)]
struct ListQuery {
    #[serde(default)]
    prefix: String,
}

async fn list_values(State(r): Shared, Query(q): Query<ListQuery>, h: HeaderMap) -> Response {
    let Some(who) = r.caller(&h).await else {
        return error(StatusCode::UNAUTHORIZED, "unknown token");
    };
    if check_prefix(&q.prefix).is_err() || !may_touch(&who, &q.prefix) {
        return error(StatusCode::FORBIDDEN, "not this token's project");
    }
    match r.store.list(&q.prefix).await {
        Ok(keys) => Json(serde_json::json!({ "keys": keys })).into_response(),
        Err(e) => store_error(&e),
    }
}

/// Largest call a webhook takes, and how many wait for a computer that is
/// asleep.
const MAX_CALL: usize = 256 * 1024;
const MAX_CALLS: usize = 200;
/// The headers kept: what the signature needs, and what happened.
const CALL_HEADERS: [&str; 8] = [
    "x-hub-signature-256",
    "x-github-event",
    "linear-signature",
    "x-gitlab-token",
    "x-gitlab-event",
    "x-gitlab-event-uuid",
    "x-director-signature",
    "x-director-timestamp",
];

/// Keeps a webhook's call until the user's computer fetches it. Anyone
/// who knows the address can leave one; the computer checks its signature
/// and drops what is not right. Unlike the project itself a call is not
/// sealed: the service that sends it cannot.
async fn take_call(
    State(r): Shared,
    UrlPath((project, hook)): UrlPath<(String, String)>,
    h: HeaderMap,
    body: Bytes,
) -> Response {
    let place = format!("p/{project}/hook/{hook}");
    let unknown = || error(StatusCode::NOT_FOUND, "not found");
    if check_key(&place).is_err() {
        return unknown();
    }
    match r.store.get(&place).await {
        Ok(Some(_)) => {}
        Ok(None) => return unknown(),
        Err(e) => return store_error(&e),
    }
    let Ok(body) = std::str::from_utf8(&body) else {
        return error(StatusCode::BAD_REQUEST, "the body must be text");
    };
    let queue = format!("p/{project}/hook-in/{hook}/");
    match r.store.list(&queue).await {
        Ok(k) if k.len() >= MAX_CALLS => {
            return error(StatusCode::TOO_MANY_REQUESTS, "too many calls are waiting");
        }
        Ok(_) => {}
        Err(e) => return store_error(&e),
    }
    let headers: BTreeMap<&str, &str> = CALL_HEADERS
        .iter()
        .filter_map(|n| Some((*n, h.get(*n)?.to_str().ok()?)))
        .collect();
    let mut rand = [0u8; 8];
    if getrandom::fill(&mut rand).is_err() {
        return error(StatusCode::INTERNAL_SERVER_ERROR, "no randomness");
    }
    let rand: String = rand.iter().map(|b| format!("{b:02x}")).collect();
    let key = format!("{queue}{:013}-{rand}", Utc::now().timestamp_millis());
    let call = serde_json::json!({ "headers": headers, "body": body }).to_string();
    match r.store.put(&key, call.into_bytes(), Put::IfAbsent).await {
        Ok(_) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "queued": true })),
        )
            .into_response(),
        Err(e) => store_error(&e),
    }
}

#[derive(Deserialize)]
struct NewDevice {
    name: String,
    project: String,
}

async fn add_device(State(r): Shared, h: HeaderMap, Json(d): Json<NewDevice>) -> Response {
    if !r.caller(&h).await.is_some_and(|w| w.admin) {
        return error(StatusCode::FORBIDDEN, "admin token required");
    }
    match r.add_device(&d.name, &d.project).await {
        Ok(token) => Json(serde_json::json!({ "name": d.name, "token": token })).into_response(),
        Err(StoreError::BadKey(_)) => error(StatusCode::BAD_REQUEST, "invalid device or project"),
        Err(e) => store_error(&e),
    }
}

async fn list_devices(State(r): Shared, h: HeaderMap) -> Response {
    if !r.caller(&h).await.is_some_and(|w| w.admin) {
        return error(StatusCode::FORBIDDEN, "admin token required");
    }
    Json(r.devices().await).into_response()
}

async fn revoke_device(State(r): Shared, UrlPath(name): UrlPath<String>, h: HeaderMap) -> Response {
    if !r.caller(&h).await.is_some_and(|w| w.admin) {
        return error(StatusCode::FORBIDDEN, "admin token required");
    }
    match r.revoke(&name).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => error(StatusCode::NOT_FOUND, "no such device"),
        Err(e) => store_error(&e),
    }
}

/// Who the caller is here: a computer learns the name phones find it by.
async fn show_me(State(r): Shared, h: HeaderMap) -> Response {
    match r.caller(&h).await {
        Some(w) => {
            Json(serde_json::json!({ "name": w.name, "project": w.project })).into_response()
        }
        None => error(StatusCode::UNAUTHORIZED, "unknown token"),
    }
}

#[derive(Deserialize)]
struct Whom {
    /// The computer a phone wants; without it the caller is one.
    to: Option<String>,
}

async fn connect(
    State(r): Shared,
    Query(q): Query<Whom>,
    h: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    // A browser cannot set a header here, so it names a second protocol.
    let named = h
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .find_map(|p| p.trim().strip_prefix(live::TOKEN));
    let who = match (r.caller(&h).await, named) {
        (None, Some(t)) => r.whose(t).await,
        (w, _) => w,
    };
    // The admin's token is of no project, and connects nobody.
    let Some((w, project)) = who.and_then(|w| w.project.clone().map(|p| (w, p))) else {
        return error(StatusCode::UNAUTHORIZED, "unknown token");
    };
    ws.protocols([live::PROTOCOL])
        .max_message_size(live::MAX_FRAME + 64)
        .on_upgrade(move |ws| async move {
            let talk = async {
                match q.to {
                    Some(to) => r.rooms.phone(ws, project, to, w.name.clone()).await,
                    None => r.rooms.computer(ws, project, w.name.clone()).await,
                }
            };
            // Its token may have been revoked before it was in a room, where
            // the revoking would have found it.
            let still = async {
                let known = |e: &TokenEntry| e.hash == w.hash;
                if !r.tokens.read().await.tokens.iter().any(known) {
                    r.rooms.end(&w.name);
                }
            };
            tokio::join!(biased; talk, still);
        })
}

const APP_HTML: &str = include_str!("app/index.html");
const APP_JS: &str = include_str!("app/app.js");
const APP_CSS: &str = include_str!("app/app.css");
const SEAL_JS: &str = include_str!("app/seal.js");
const PUSH_JS: &str = include_str!("app/push.js");
const LIVE_JS: &str = include_str!("app/live.js");
const WORK_JS: &str = include_str!("app/work.js");
const WEB_JS: &str = include_str!("app/web.js");
const SAY_JS: &str = include_str!("app/say.js");
/// The words of the page in other languages.
const SAY: [(&str, &str); 10] = [
    ("zh-Hans.json", include_str!("app/say/zh-Hans.json")),
    ("zh-Hant.json", include_str!("app/say/zh-Hant.json")),
    ("ko.json", include_str!("app/say/ko.json")),
    ("ja.json", include_str!("app/say/ja.json")),
    ("es.json", include_str!("app/say/es.json")),
    ("fr.json", include_str!("app/say/fr.json")),
    ("pt-BR.json", include_str!("app/say/pt-BR.json")),
    ("ru.json", include_str!("app/say/ru.json")),
    ("tr.json", include_str!("app/say/tr.json")),
    ("de.json", include_str!("app/say/de.json")),
];
/// The terminal of the desktop app, xterm.js 6.0.0 (MIT, see its folder).
const XTERM_JS: &str = include_str!("app/vendor/xterm.js");
const XTERM_CSS: &str = include_str!("app/vendor/xterm.css");
const SW_JS: &str = include_str!("app/sw.js");
const ICON: &str = include_str!("app/icon.svg");
/// Without it a phone cannot keep the page as an app, which an iPhone
/// needs before it shows notifications.
const MANIFEST: &str = r##"{"name":"Director","short_name":"Director","start_url":"/","display":"standalone","background_color":"#000000","theme_color":"#000000","icons":[{"src":"/icon.svg","sizes":"any","type":"image/svg+xml"}]}"##;

fn asset(body: &'static str, kind: &'static str) -> Response {
    let mut resp = body.into_response();
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            // The terminal writes its colours as a style sheet of its own.
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; \
             img-src 'self' data:; worker-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

/// The relay's routes. Serve them behind TLS (a reverse proxy, or a
/// private network such as Tailscale): tokens travel in headers.
pub fn router(relay: Arc<Relay>) -> Router {
    Router::new()
        .route(
            "/v1/o/{*key}",
            get(get_value).put(put_value).delete(delete_value),
        )
        .route("/v1/list", get(list_values))
        .route("/v1/devices", post(add_device).get(list_devices))
        .route("/v1/devices/{name}", delete(revoke_device))
        .route("/v1/me", get(show_me))
        .route("/v1/live", get(connect))
        .route("/healthz", get(|| async { "ok" }))
        .route(
            "/",
            get(|| async { asset(APP_HTML, "text/html; charset=utf-8") }),
        )
        .route(
            "/app.js",
            get(|| async { asset(APP_JS, "text/javascript; charset=utf-8") }),
        )
        .route(
            "/seal.js",
            get(|| async { asset(SEAL_JS, "text/javascript; charset=utf-8") }),
        )
        .route(
            "/push.js",
            get(|| async { asset(PUSH_JS, "text/javascript; charset=utf-8") }),
        )
        .route(
            "/live.js",
            get(|| async { asset(LIVE_JS, "text/javascript; charset=utf-8") }),
        )
        .route(
            "/work.js",
            get(|| async { asset(WORK_JS, "text/javascript; charset=utf-8") }),
        )
        .route(
            "/web.js",
            get(|| async { asset(WEB_JS, "text/javascript; charset=utf-8") }),
        )
        .route(
            "/say.js",
            get(|| async { asset(SAY_JS, "text/javascript; charset=utf-8") }),
        )
        .route(
            "/say/{language}",
            get(
                async |UrlPath(l): UrlPath<String>| match SAY.iter().find(|(tag, _)| *tag == l) {
                    Some((_, words)) => asset(words, "application/json"),
                    None => StatusCode::NOT_FOUND.into_response(),
                },
            ),
        )
        .route(
            "/xterm.js",
            get(|| async { asset(XTERM_JS, "text/javascript; charset=utf-8") }),
        )
        .route(
            "/xterm.css",
            get(|| async { asset(XTERM_CSS, "text/css; charset=utf-8") }),
        )
        .route(
            "/sw.js",
            get(|| async { asset(SW_JS, "text/javascript; charset=utf-8") }),
        )
        .route("/icon.svg", get(|| async { asset(ICON, "image/svg+xml") }))
        .route(
            "/manifest.webmanifest",
            get(|| async { asset(MANIFEST, "application/manifest+json") }),
        )
        .route(
            "/app.css",
            get(|| async { asset(APP_CSS, "text/css; charset=utf-8") }),
        )
        .layer(DefaultBodyLimit::max(MAX_VALUE))
        .route(
            "/v1/hook/{project}/{hook}",
            post(take_call).layer(DefaultBodyLimit::max(MAX_CALL)),
        )
        .with_state(relay)
}

/// Refuses a relay address that is not https, unless it is this machine.
fn check_transport(base: &str) -> Result<(), StoreError> {
    let url = reqwest::Url::parse(base)
        .map_err(|e| StoreError::Protocol(format!("relay {base}: {e}")))?;
    let loopback = match url.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    };
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return Err(StoreError::Protocol(
            "relays must use https (plain http only on this machine)".into(),
        ));
    }
    Ok(())
}

/// Revokes a device on a relay, with its admin token. Whether the relay
/// had it. See [`Relay::revoke`] for what this does not do.
pub async fn revoke_device_remote(base: &str, admin: &str, name: &str) -> Result<bool, StoreError> {
    check_transport(base)?;
    // The name becomes part of the address.
    if !valid_name(name) {
        return Err(StoreError::BadKey(name.to_owned()));
    }
    let resp = admin_client()?
        .delete(format!("{}/v1/devices/{name}", base.trim_end_matches('/')))
        .bearer_auth(admin)
        .send()
        .await
        .map_err(|e| StoreError::Io(e.to_string()))?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(false);
    }
    if !resp.status().is_success() {
        return Err(RelayStore::fail(resp).await);
    }
    Ok(true)
}

/// A client for the admin token: it never follows a redirect with it.
fn admin_client() -> Result<reqwest::Client, StoreError> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| StoreError::Io(e.to_string()))
}

/// Storage through a relay, for devices.
pub struct RelayStore {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for RelayStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayStore")
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl RelayStore {
    pub fn new(base: &str, token: &str) -> Result<Self, StoreError> {
        managed::check(Ability::Cloud).map_err(StoreError::Managed)?;
        check_transport(base)?;
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            token: token.to_owned(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                // A redirect would carry the bearer token, or the request,
                // to whatever host the relay names.
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| StoreError::Io(e.to_string()))?,
        })
    }

    fn req(&self, m: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        self.http
            .request(m, format!("{}{path}", self.base))
            .bearer_auth(&self.token)
    }

    async fn fail(resp: reqwest::Response) -> StoreError {
        match resp.status() {
            StatusCode::PRECONDITION_FAILED => StoreError::Conflict,
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                StoreError::Unauthorized(format!("relay refused: {}", resp.status()))
            }
            StatusCode::BAD_REQUEST => StoreError::BadKey("refused by relay".into()),
            s => StoreError::Protocol(format!("relay: {s}")),
        }
    }
}

fn io(e: reqwest::Error) -> StoreError {
    StoreError::Io(format!("relay: {e}"))
}

#[async_trait]
impl ObjectStore for RelayStore {
    async fn get(&self, key: &str) -> Result<Option<(Vec<u8>, Etag)>, StoreError> {
        check_key(key)?;
        let resp = self
            .req(reqwest::Method::GET, &format!("/v1/o/{key}"))
            .send()
            .await
            .map_err(io)?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !resp.status().is_success() {
            return Err(Self::fail(resp).await);
        }
        let tag = resp
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|v| Etag(unquote(v)))
            .ok_or_else(|| StoreError::Protocol("relay sent no ETag".into()))?;
        Ok(Some((resp.bytes().await.map_err(io)?.to_vec(), tag)))
    }

    async fn put(&self, key: &str, body: Vec<u8>, cond: Put) -> Result<Etag, StoreError> {
        check_key(key)?;
        let mut rb = self.req(reqwest::Method::PUT, &format!("/v1/o/{key}"));
        rb = match &cond {
            Put::Any => rb,
            Put::IfAbsent => rb.header(header::IF_NONE_MATCH, "*"),
            Put::IfMatch(t) => rb.header(header::IF_MATCH, format!("\"{}\"", t.0)),
        };
        let resp = rb.body(body).send().await.map_err(io)?;
        if !resp.status().is_success() {
            return Err(Self::fail(resp).await);
        }
        resp.headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(|v| Etag(unquote(v)))
            .ok_or_else(|| StoreError::Protocol("relay sent no ETag".into()))
    }

    async fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        check_prefix(prefix)?;
        let mut url = reqwest::Url::parse(&format!("{}/v1/list", self.base))
            .map_err(|e| StoreError::Protocol(e.to_string()))?;
        url.query_pairs_mut().append_pair("prefix", prefix);
        let resp = self
            .http
            .get(url)
            .bearer_auth(&self.token)
            .send()
            .await
            .map_err(io)?;
        if !resp.status().is_success() {
            return Err(Self::fail(resp).await);
        }
        #[derive(Deserialize)]
        struct Keys {
            keys: Vec<String>,
        }
        let k: Keys = resp.json().await.map_err(io)?;
        Ok(k.keys)
    }

    async fn delete(&self, key: &str) -> Result<(), StoreError> {
        check_key(key)?;
        let resp = self
            .req(reqwest::Method::DELETE, &format!("/v1/o/{key}"))
            .send()
            .await
            .map_err(io)?;
        if resp.status().is_success() || resp.status() == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(Self::fail(resp).await)
        }
    }

    fn describe(&self) -> String {
        format!("relay {}", self.base)
    }
}

/// What a pairing link carries, in its fragment.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Pairing {
    pub relay: String,
    pub token: String,
    pub project: String,
    /// The project key (hex): it decrypts everything, so the link is
    /// shown only on the device that pairs and never sent anywhere.
    pub key: String,
    pub device: String,
    /// What it needs to reach a computer now, when it may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live: Option<Reach>,
}

/// A computer a phone may connect to, and the secret only the two have.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Reach {
    pub computer: String,
    /// Hex.
    pub key: String,
}

/// Leaves out the token and the key, which unlock the project.
impl std::fmt::Debug for Pairing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pairing")
            .field("relay", &self.relay)
            .field("project", &self.project)
            .field("device", &self.device)
            .finish_non_exhaustive()
    }
}

impl Pairing {
    /// `https://relay/#pair=<base64url json>`: opening it on a phone loads
    /// the web client, which keeps the fragment on the phone. Refused for a
    /// relay reached over plain http from elsewhere: the page that link loads
    /// is handed the key, and over http anyone on the way could replace it.
    pub fn link(&self) -> Result<String, StoreError> {
        check_transport(&self.relay)?;
        let json = serde_json::to_vec(self).map_err(|e| StoreError::Protocol(e.to_string()))?;
        Ok(format!(
            "{}/#pair={}",
            self.relay.trim_end_matches('/'),
            b64url(&json)
        ))
    }

    pub fn from_link(link: &str) -> Option<Self> {
        let frag = link.split_once("#pair=")?.1;
        serde_json::from_slice(&b64url_decode(frag)?).ok()
    }
}

/// What `director cloud invite` hands another device of the same user: the
/// project's identity and where its storage is. Never credentials: each
/// device brings its own. The key reads every version, so the code is shown
/// only on the device that invites.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Invite {
    pub project: String,
    pub key: String,
    /// The storage settings, as `director cloud connect` records them.
    pub storage: serde_json::Value,
}

/// Leaves out the key.
impl std::fmt::Debug for Invite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Invite")
            .field("project", &self.project)
            .field("storage", &self.storage)
            .finish_non_exhaustive()
    }
}

const INVITE_PREFIX: &str = "director-invite:";

impl Invite {
    pub fn code(&self) -> String {
        let json = serde_json::to_vec(self).unwrap_or_default();
        format!("{INVITE_PREFIX}{}", b64url(&json))
    }

    pub fn from_code(code: &str) -> Option<Self> {
        let body = code.trim().strip_prefix(INVITE_PREFIX)?;
        serde_json::from_slice(&b64url_decode(body)?).ok()
    }
}

/// Asks the relay at `base` for a device token limited to `project`, with
/// the relay's admin token. Returns the new device token.
pub async fn add_device_remote(
    base: &str,
    admin: &str,
    name: &str,
    project: &str,
) -> Result<String, StoreError> {
    check_transport(base)?;
    let resp = admin_client()?
        .post(format!("{}/v1/devices", base.trim_end_matches('/')))
        .bearer_auth(admin)
        .json(&serde_json::json!({ "name": name, "project": project }))
        .send()
        .await
        .map_err(|e| StoreError::Io(e.to_string()))?;
    if !resp.status().is_success() {
        return Err(RelayStore::fail(resp).await);
    }
    #[derive(Deserialize)]
    struct Made {
        token: String,
    }
    let made: Made = resp
        .json()
        .await
        .map_err(|e| StoreError::Protocol(e.to_string()))?;
    Ok(made.token)
}

/// The name and the project of a device's token.
#[derive(Debug, Deserialize)]
pub struct Me {
    pub name: String,
    pub project: Option<String>,
}

/// Asks the relay at `base` whose `token` is.
pub async fn me(base: &str, token: &str) -> Result<Me, StoreError> {
    check_transport(base)?;
    let resp = admin_client()?
        .get(format!("{}/v1/me", base.trim_end_matches('/')))
        .bearer_auth(token)
        .send()
        .await
        .map_err(io)?;
    if resp.status() == StatusCode::NOT_FOUND {
        return Err(StoreError::Protocol(
            "this relay is of an older version of Director; update it for live connections".into(),
        ));
    }
    if !resp.status().is_success() {
        return Err(RelayStore::fail(resp).await);
    }
    resp.json()
        .await
        .map_err(|e| StoreError::Protocol(e.to_string()))
}

/// Serves the relay on `listener` until the process ends.
pub async fn serve(relay: Arc<Relay>, listener: tokio::net::TcpListener) -> std::io::Result<()> {
    axum::serve(listener, router(relay)).await
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub(crate) fn b64url(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, b)| acc | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

pub(crate) fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(s.len());
    for c in s.bytes() {
        vals.push(B64.iter().position(|&b| b == c)? as u32);
    }
    let mut out = Vec::new();
    for chunk in vals.chunks(4) {
        if chunk.len() < 2 {
            return None;
        }
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |acc, (i, v)| acc | (v << (18 - 6 * i)));
        for i in 0..chunk.len() - 1 {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

/// Device tokens by name, for status screens.
pub fn names(devices: &[DeviceToken]) -> BTreeMap<String, Option<String>> {
    devices
        .iter()
        .map(|d| (d.name.clone(), d.project.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_write_only_the_way_their_role_needs() {
        let tag = || Put::IfMatch(Etag("ab".into()));
        assert!(device_may_write("p/x/o/abcd", &Put::IfAbsent));
        assert!(device_may_write("p/x/b/abcd", &Put::IfAbsent));
        assert!(device_may_write("p/x/t/abcd", &Put::IfAbsent));
        assert!(!device_may_write("p/x/b/abcd", &Put::Any));
        assert!(!device_may_write("p/x/t/abcd", &tag()));
        assert!(!device_may_write("p/x/o/abcd", &Put::Any));
        assert!(!device_may_write("p/x/o/abcd", &tag()));
        assert!(device_may_write("p/x/head", &tag()));
        assert!(device_may_write("p/x/head", &Put::IfAbsent));
        assert!(!device_may_write("p/x/head", &Put::Any));
        assert!(device_may_write("p/x/j/1/lease", &tag()));
        assert!(!device_may_write("p/x/j/1/result", &tag()));
        assert!(device_may_write("p/x/j/1/m/2", &Put::IfAbsent));
        assert!(device_may_write("p/x/rt/vps", &Put::Any));
        assert!(!device_may_write("p/x/other", &Put::IfAbsent));
        assert!(!device_may_write("p/x/j/1/job/extra", &Put::IfAbsent));
    }

    #[test]
    fn unreadable_conditions_refuse_the_write() {
        let h = |pairs: &[(&str, &[u8])]| {
            let mut m = HeaderMap::new();
            for (k, v) in pairs {
                m.insert(
                    axum::http::HeaderName::from_bytes(k.as_bytes()).expect("name"),
                    HeaderValue::from_bytes(v).expect("value"),
                );
            }
            m
        };
        assert_eq!(condition(&h(&[])), Some(Put::Any));
        assert_eq!(
            condition(&h(&[("if-none-match", b"*")])),
            Some(Put::IfAbsent)
        );
        assert_eq!(
            condition(&h(&[("if-match", b"\"ab12\"")])),
            Some(Put::IfMatch(Etag("ab12".into())))
        );
        for bad in [
            h(&[("if-none-match", b"\"*\"")]),
            h(&[("if-none-match", b"abc")]),
            h(&[("if-match", b"\xff\xfe")]),
            h(&[("if-match", b"\"\"")]),
            h(&[("if-match", b"a,b")]),
            h(&[("if-match", b"ab"), ("if-none-match", b"*")]),
        ] {
            assert_eq!(condition(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn pairing_links_round_trip() {
        for len in 0..7 {
            let d: Vec<u8> = (0..len).map(|i| i * 37).collect();
            assert_eq!(b64url_decode(&b64url(&d)).expect("decode"), d, "{len}");
        }
        let p = Pairing {
            relay: "https://relay.example".into(),
            token: "drt_x".into(),
            project: "abc".into(),
            key: "00".repeat(32),
            device: "phone".into(),
            live: None,
        };
        let link = p.link().expect("link");
        assert!(link.starts_with("https://relay.example/#pair="));
        assert!(!format!("{p:?}").contains("drt_x"));
        let plain = Pairing {
            relay: "http://relay.example".into(),
            ..p.clone()
        };
        assert!(plain.link().is_err());
        let local = Pairing {
            relay: "http://127.0.0.1:8080".into(),
            ..p.clone()
        };
        assert!(local.link().is_ok());
        assert_eq!(Pairing::from_link(&link), Some(p));
        assert_eq!(Pairing::from_link("https://x/#pair=!!"), None);
    }
}
