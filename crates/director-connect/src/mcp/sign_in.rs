//! Signing in to an MCP server as its specification says: OAuth 2.1 in the
//! user's browser, with an answer that comes back to this computer.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use director_agents::mcp::McpServer;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use url::Url;

use super::{client, unreachable};

/// How long the user may take in the browser.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// A token is renewed this long before it ends.
const EARLY: i64 = 60;

/// A sign-in. It is kept in the keychain and nowhere else.
#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub access: String,
    #[serde(default)]
    pub refresh: Option<String>,
    #[serde(default)]
    pub ends: Option<DateTime<Utc>>,
    pub token_url: String,
    pub client_id: String,
    #[serde(default)]
    pub client_secret: Option<String>,
    /// The server it is for. Empty where the sign-in knows of none.
    pub resource: String,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Session({})", self.resource)
    }
}

impl Session {
    /// Whether it is a sign-in to the server at `url`.
    pub fn is_for(&self, url: &str) -> bool {
        let at = |u: &str| Url::parse(u).map(|u| u.origin()).ok();
        at(url).is_some_and(|o| at(&self.resource) == Some(o))
    }

    pub fn is_fresh(&self) -> bool {
        self.ends
            .is_none_or(|t| t > Utc::now() + chrono::Duration::seconds(EARLY))
    }
}

/// Where a server sends its users to sign in.
struct Desk {
    authorize: Url,
    token: Url,
    register: Option<Url>,
    issuer: String,
    resource: String,
    scope: Option<String>,
}

fn is_local(u: &Url) -> bool {
    match u.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => false,
    }
}

/// An address a server names. It is not followed to this computer, unless
/// the server itself is here.
fn named(raw: &str, server: &Url) -> Result<Url, String> {
    let u = Url::parse(raw).map_err(|_| "it names an address that is none".to_owned())?;
    let fine = u.username().is_empty()
        && u.password().is_none()
        && match u.scheme() {
            "https" => !is_local(&u) || is_local(server),
            "http" => is_local(&u) && is_local(server),
            _ => false,
        };
    fine.then_some(u)
        .ok_or_else(|| "it names an address for signing in that is not safe".into())
}

async fn json_at(c: &reqwest::Client, u: Url) -> Option<Value> {
    let r = c
        .get(u)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .ok()?;
    if !r.status().is_success() || r.content_length().is_some_and(|n| n > 1 << 20) {
        return None;
    }
    r.json().await.ok()
}

/// `name="value"` in what a server asks for.
fn param(header: &str, name: &str) -> Option<String> {
    let at = header.find(&format!("{name}=\""))? + name.len() + 2;
    let rest = &header[at..];
    Some(rest[..rest.find('"')?].to_owned())
}

fn well_known(base: &Url, what: &str, with_path: bool) -> Url {
    let mut u = base.clone();
    let path = base.path().trim_end_matches('/').to_owned();
    u.set_query(None);
    u.set_fragment(None);
    let path = if with_path { path } else { String::new() };
    u.set_path(&format!("/.well-known/{what}{path}"));
    u
}

async fn desk(c: &reqwest::Client, server: &Url) -> Result<Desk, String> {
    let hello = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": super::bridge::VERSION, "capabilities": {},
        "clientInfo": {"name": "director", "version": env!("CARGO_PKG_VERSION")}}});
    let r = c
        .post(server.clone())
        .timeout(Duration::from_secs(30))
        .header("accept", "application/json, text/event-stream")
        .json(&hello)
        .send()
        .await
        .map_err(unreachable)?;
    if r.status().is_success() {
        return Err("it can be used without signing in".into());
    }
    let asks = r
        .headers()
        .get("www-authenticate")
        .and_then(|h| h.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let mut places = Vec::new();
    if let Some(u) = param(&asks, "resource_metadata") {
        places.push(named(&u, server)?);
    }
    places.push(well_known(server, "oauth-protected-resource", true));
    places.push(well_known(server, "oauth-protected-resource", false));
    let mut about = Value::Null;
    for u in places {
        if let Some(v) = json_at(c, u).await.filter(Value::is_object) {
            about = v;
            break;
        }
    }
    let resource = match about["resource"].as_str() {
        // It would ask for a token of another server.
        Some(x) if Url::parse(x).map(|u| u.origin()) != Ok(server.origin()) => {
            return Err("what it says about itself is about another server".into());
        }
        Some(x) => x.to_owned(),
        None => server.as_str().to_owned(),
    };
    let issuer = match about["authorization_servers"][0].as_str() {
        Some(x) => named(x, server)?,
        None => {
            let mut u = server.clone();
            u.set_path("/");
            u.set_query(None);
            u
        }
    };
    let mut at = vec![
        well_known(&issuer, "oauth-authorization-server", true),
        well_known(&issuer, "openid-configuration", true),
    ];
    let mut after = issuer.clone();
    after.set_path(&format!(
        "{}/.well-known/openid-configuration",
        issuer.path().trim_end_matches('/')
    ));
    at.push(after);
    let mut v = Value::Null;
    for u in at {
        if let Some(x) = json_at(c, u)
            .await
            .filter(|x| x["token_endpoint"].is_string())
        {
            v = x;
            break;
        }
    }
    let of = |k: &str| v[k].as_str().map(|x| named(x, server)).transpose();
    let (Some(authorize), Some(token)) = (of("authorization_endpoint")?, of("token_endpoint")?)
    else {
        return Err("it asks for a sign-in and does not say where".into());
    };
    let said = v["issuer"].as_str().unwrap_or_default();
    if said.trim_end_matches('/') != issuer.as_str().trim_end_matches('/') {
        return Err("the one that signs users in calls itself by another address".into());
    }
    let ways = v["code_challenge_methods_supported"].as_array();
    if !ways.is_some_and(|w| w.iter().any(|x| x == "S256")) {
        return Err("its sign-in lacks the protection MCP demands (PKCE)".into());
    }
    let scope = param(&asks, "scope").or_else(|| {
        let all = about["scopes_supported"].as_array()?;
        let all: Vec<&str> = all.iter().filter_map(Value::as_str).collect();
        (!all.is_empty()).then(|| all.join(" "))
    });
    Ok(Desk {
        authorize,
        token,
        register: of("registration_endpoint")?,
        issuer: said.to_owned(),
        resource,
        scope,
    })
}

fn random() -> Result<String, String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(URL_SAFE_NO_PAD.encode(b))
}

/// A sign-in that waits for the user.
pub struct Begun {
    /// For the user's browser.
    pub url: String,
    listener: TcpListener,
    back: String,
    state: String,
    verifier: String,
    desk: Desk,
    client_id: String,
    client_secret: Option<String>,
    client: reqwest::Client,
}

/// A place to sign in at that is known, and an app that is known there.
pub(crate) struct Way {
    pub authorize: Url,
    pub token: Url,
    pub issuer: String,
    pub scope: String,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub more: &'static [(&'static str, &'static str)],
}

pub(crate) async fn begin_at(w: Way) -> Result<Begun, String> {
    let (listener, back) = listen().await?;
    let desk = Desk {
        authorize: w.authorize,
        token: w.token,
        register: None,
        issuer: w.issuer,
        resource: String::new(),
        scope: Some(w.scope),
    };
    let mut b = send_off(
        client()?,
        desk,
        (listener, back),
        (w.client_id, w.client_secret),
    )?;
    let mut u = Url::parse(&b.url).map_err(|e| e.to_string())?;
    u.query_pairs_mut().extend_pairs(w.more);
    b.url = u.into();
    Ok(b)
}

/// Where the answer comes back to.
async fn listen() -> Result<(TcpListener, String), String> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| format!("nothing can listen for the answer: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    Ok((listener, format!("http://127.0.0.1:{port}")))
}

pub async fn begin(s: &McpServer) -> Result<Begun, String> {
    let raw = s
        .url
        .as_deref()
        .ok_or("only a server with a URL is signed in to")?;
    let server = Url::parse(raw).map_err(|e| e.to_string())?;
    let c = client()?;
    let desk = desk(&c, &server).await?;
    let (listener, back) = listen().await?;
    let back = format!("{back}/callback");
    let (client_id, client_secret) = match (&s.client, &desk.register) {
        (Some(id), _) => (id.clone(), None),
        (None, Some(at)) => register(&c, at.clone(), &back).await?,
        (None, None) => {
            return Err(
                "it takes only apps it knows: register one there, and give its client id".into(),
            );
        }
    };
    send_off(c, desk, (listener, back), (client_id, client_secret))
}

fn send_off(
    c: reqwest::Client,
    desk: Desk,
    (listener, back): (TcpListener, String),
    (client_id, client_secret): (String, Option<String>),
) -> Result<Begun, String> {
    let (state, verifier) = (random()?, random()?);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = desk.authorize.clone();
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code")
            .append_pair("client_id", &client_id)
            .append_pair("redirect_uri", &back)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256");
        if !desk.resource.is_empty() {
            q.append_pair("resource", &desk.resource);
        }
        if let Some(x) = &desk.scope {
            q.append_pair("scope", x);
        }
    }
    Ok(Begun {
        url: url.into(),
        listener,
        back,
        state,
        verifier,
        desk,
        client_id,
        client_secret,
        client: c,
    })
}

async fn register(
    c: &reqwest::Client,
    at: Url,
    back: &str,
) -> Result<(String, Option<String>), String> {
    let r = c
        .post(at)
        .timeout(Duration::from_secs(30))
        .json(&json!({
            "client_name": "Director",
            "redirect_uris": [back],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": "none",
        }))
        .send()
        .await
        .map_err(unreachable)?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or_default();
    match v["client_id"].as_str() {
        Some(id) if status.is_success() => Ok((
            id.to_owned(),
            v["client_secret"].as_str().map(str::to_owned),
        )),
        _ => Err(format!(
            "it does not let Director register ({status}){}",
            why(&v)
        )),
    }
}

/// What it says itself of a refusal. Never what was sent to it.
fn why(v: &Value) -> String {
    let x = v["error_description"]
        .as_str()
        .or_else(|| v["error"].as_str());
    x.map(|x| format!(": {}", crate::cut(x, 200)))
        .unwrap_or_default()
}

const DONE: &str = "<!doctype html><meta charset=utf-8><title>Director</title>\
<body style=\"background:#111;color:#eee;font:16px system-ui;display:grid;place-items:center;height:90vh\">\
<p>";

impl Begun {
    /// Waits for the browser to come back, or for the address it ended at,
    /// which a user on another device pastes.
    pub async fn wait(self, mut pasted: mpsc::Receiver<String>) -> Result<Session, String> {
        let code = tokio::time::timeout(PATIENCE, async {
            let mut open = true;
            loop {
                tokio::select! {
                    r = self.listener.accept() => {
                        let Ok((io, _)) = r else { continue };
                        if let Some(r) = self.visit(io).await {
                            return r;
                        }
                    }
                    p = pasted.recv(), if open => match p {
                        Some(p) => {
                            let u = Url::parse(p.trim()).map_err(|_| "that is not an address")?;
                            return self.code(&u).unwrap_or_else(|| Err("that address holds no answer".into()));
                        }
                        None => open = false,
                    }
                }
            }
        })
        .await
        .map_err(|_| "nobody signed in for ten minutes".to_owned())??;
        let form = [
            ("grant_type", "authorization_code"),
            ("code", code.as_str()),
            ("redirect_uri", self.back.as_str()),
            ("code_verifier", self.verifier.as_str()),
        ];
        let session = Session {
            access: String::new(),
            refresh: None,
            ends: None,
            token_url: self.desk.token.to_string(),
            client_id: self.client_id.clone(),
            client_secret: self.client_secret.clone(),
            resource: self.desk.resource.clone(),
        };
        token(&self.client, &session, &form).await
    }

    /// One visit of a browser. `None`: it wanted something else.
    async fn visit(&self, mut io: tokio::net::TcpStream) -> Option<Result<String, String>> {
        let read = async {
            let (mut got, mut b) = (Vec::new(), [0u8; 2048]);
            while !got.windows(4).any(|w| w == b"\r\n\r\n") && got.len() < 32 * 1024 {
                match io.read(&mut b).await {
                    Ok(n) if n > 0 => got.extend_from_slice(&b[..n]),
                    _ => break,
                }
            }
            got
        };
        let got = tokio::time::timeout(Duration::from_secs(5), read)
            .await
            .ok()?;
        let text = String::from_utf8_lossy(&got);
        let path = text.strip_prefix("GET ")?.split(' ').next()?;
        let u = Url::parse(&format!("http://127.0.0.1{path}")).ok()?;
        let back = Url::parse(&self.back).ok()?;
        let r = (u.path() == back.path()).then(|| self.code(&u)).flatten();
        let (status, says) = match &r {
            Some(Ok(_)) => ("200 OK", "Signed in. You can close this page."),
            Some(Err(_)) => ("400 Bad Request", "That did not work. Director says why."),
            None => ("404 Not Found", "There is nothing here."),
        };
        let page = format!("{DONE}{says}");
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-type: text/html\r\ncontent-length: {}\r\n\
             cache-control: no-store\r\nreferrer-policy: no-referrer\r\nconnection: close\r\n\r\n",
            page.len()
        );
        let _ = io.write_all(format!("{head}{page}").as_bytes()).await;
        let _ = io.shutdown().await;
        r
    }

    /// The code in an address the browser was sent back to. One with another
    /// state is not an answer to this sign-in, and is passed over.
    fn code(&self, u: &Url) -> Option<Result<String, String>> {
        let get = |k: &str| {
            u.query_pairs()
                .find(|(n, _)| n == k)
                .map(|(_, v)| v.into_owned())
        };
        if get("state").as_deref() != Some(self.state.as_str()) {
            return None;
        }
        if get("iss").is_some_and(|i| i != self.desk.issuer) {
            return Some(Err(
                "the answer comes from another place than the question".into()
            ));
        }
        Some(match (get("code"), get("error")) {
            (Some(c), None) => Ok(c),
            (_, Some(e)) => {
                let v = json!({"error": e, "error_description": get("error_description")});
                Err(format!("it was not allowed{}", why(&v)))
            }
            _ => Err("the answer is empty".into()),
        })
    }
}

/// Asks for tokens. What the server leaves out stays as it was.
async fn token(
    c: &reqwest::Client,
    was: &Session,
    form: &[(&str, &str)],
) -> Result<Session, String> {
    let mut form = form.to_vec();
    form.push(("client_id", &was.client_id));
    if !was.resource.is_empty() {
        form.push(("resource", &was.resource));
    }
    if let Some(s) = &was.client_secret {
        form.push(("client_secret", s));
    }
    let r = c
        .post(&was.token_url)
        .timeout(Duration::from_secs(30))
        .header("accept", "application/json")
        .form(&form)
        .send()
        .await
        .map_err(unreachable)?;
    let status = r.status();
    let v: Value = r.json().await.unwrap_or_default();
    let Some(access) = v["access_token"].as_str().filter(|_| status.is_success()) else {
        return Err(format!("the sign-in was refused ({status}){}", why(&v)));
    };
    let ends = v["expires_in"]
        .as_i64()
        .map(|s| Utc::now() + chrono::Duration::seconds(s.clamp(0, 10 * 365 * 86_400)));
    Ok(Session {
        access: access.to_owned(),
        refresh: v["refresh_token"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| was.refresh.clone()),
        ends,
        ..was.clone()
    })
}

pub(crate) async fn renew(c: &reqwest::Client, was: &Session) -> Result<Session, String> {
    let r = was.refresh.as_deref().ok_or("the sign-in has ended")?;
    token(
        c,
        was,
        &[("grant_type", "refresh_token"), ("refresh_token", r)],
    )
    .await
}
