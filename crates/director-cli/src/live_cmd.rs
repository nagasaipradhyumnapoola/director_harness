//! `director cloud live`: phones that reach this computer now, through the
//! project's relay (O-I03, O-I07, ADR-086).
//!
//! The app and `director serve` start it for every project with such a
//! phone. It holds the connection to the relay, unseals what each phone
//! says, and asks the server of this computer in its place, for one project
//! and only for what [`allowed`] names. A phone is one the user paired with
//! `director cloud pair NAME --live`, which gave it a secret of its own.

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use director_cloud::live::{self, CLOSED, DATA, OPENED};
use director_providers::keys::KeyStore;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{Mutex, Semaphore, mpsc};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        self,
        client::IntoClientRequest,
        handshake::{client::generate_key, derive_accept_key},
        protocol::{Role, WebSocketConfig},
    },
};

/// What a sealed frame is: this, a number, and the rest.
mod kind {
    /// Output or input of a stream, as bytes and as text.
    pub const BYTES: u8 = 1;
    pub const TEXT: u8 = 2;
    /// A request: the length of its head, the head, the body.
    pub const ASK: u8 = 3;
    /// Its answer: the status, the body.
    pub const ANSWER: u8 = 4;
    /// A stream ends, or is to be opened at a path.
    pub const END: u8 = 5;
    pub const OPEN: u8 = 7;
    /// How many bytes the phone took since it last said so.
    pub const TAKEN: u8 = 6;
    /// The first words of the computer.
    pub const HERE: u8 = 8;
    /// The beginning of a text whose rest follows.
    pub const MORE: u8 = 9;
}

/// What a phone may be behind with, and the most one answer holds.
const WINDOW: usize = 2 * 1024 * 1024;
const MAX_BODY: usize = 1024 * 1024 - 64;
const MAX_STREAMS: usize = 8;
const MAX_ASKED: usize = 8;
const PATIENCE: Duration = Duration::from_secs(120);

/// The phones with a live connection, in the project's folder of Director.
/// Their secrets are in the keychain.
#[derive(Default, Serialize, Deserialize)]
pub(crate) struct Phones {
    pub phones: Vec<Phone>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Phone {
    pub device: String,
    pub at: chrono::DateTime<chrono::Utc>,
}

fn list_path(state: &Path) -> PathBuf {
    state.join("cloud").join("live.json")
}

pub(crate) fn phones(state: &Path) -> Result<Phones> {
    match std::fs::read(list_path(state)) {
        Ok(b) => serde_json::from_slice(&b).context("cloud/live.json"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Phones::default()),
        Err(e) => Err(e.into()),
    }
}

fn save(state: &Path, p: &Phones) -> Result<()> {
    let to = list_path(state);
    let tmp = to.with_extension("tmp");
    std::fs::create_dir_all(state.join("cloud"))?;
    std::fs::write(&tmp, serde_json::to_vec_pretty(p)?)?;
    std::fs::rename(tmp, to)?;
    Ok(())
}

fn entry(device: &str, project: &str) -> String {
    format!("cloud-live-{device}:{project}")
}

/// Where a test, or a computer without a keychain, gives a phone's secret.
fn variable(device: &str) -> String {
    let up = device.to_ascii_uppercase().replace(['-', '.'], "_");
    format!("DIRECTOR_LIVE_{up}")
}

fn given(device: &str) -> Option<String> {
    let v = std::env::var(variable(device)).ok()?;
    Some(v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn bytes(hex: &str) -> Option<[u8; 32]> {
    let b: Option<Vec<u8>> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
        .collect();
    b?.try_into().ok()
}

/// Makes the secret of a phone and writes down that it may come.
pub(crate) fn admit(
    keys: &dyn KeyStore,
    state: &Path,
    project: &str,
    device: &str,
) -> Result<String> {
    let secret = match given(device) {
        Some(s) if bytes(&s).is_some() => s,
        Some(_) => bail!("{} is not 64 hex digits", variable(device)),
        None => {
            let mut b = [0u8; 32];
            getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
            let s: String = b.iter().map(|x| format!("{x:02x}")).collect();
            keys.set(&entry(device, project), &s).map_err(|e| {
                anyhow::anyhow!("{}: {e} (or set {})", keys.describe(), variable(device))
            })?;
            s
        }
    };
    let mut all = phones(state)?;
    all.phones.retain(|p| p.device != device);
    all.phones.push(Phone {
        device: device.to_owned(),
        at: chrono::Utc::now(),
    });
    save(state, &all)?;
    Ok(secret)
}

/// Whether the phone had a live connection. Its open ones end within
/// [`LOOK`].
pub(crate) fn forget(
    keys: &dyn KeyStore,
    state: &Path,
    project: &str,
    device: &str,
) -> Result<bool> {
    let mut all = phones(state)?;
    let had = all.phones.len();
    all.phones.retain(|p| p.device != device);
    if all.phones.len() == had {
        return Ok(false);
    }
    // First: without its name in the list the secret opens nothing.
    save(state, &all)?;
    if given(device).is_none() {
        keys.delete(&entry(device, project))
            .map_err(|e| anyhow::anyhow!("{}: {e}", keys.describe()))?;
    }
    Ok(true)
}

/// What a phone may ask of this computer, in the paired project. It is no
/// wall against the phone: in a terminal it can do what the user can. It
/// keeps other projects, settings, accounts and keys out of its reach.
const MAY: &[(&str, &str)] = &[
    ("GET", "/terminals"),
    ("POST", "/terminals"),
    ("POST", "/terminals/*/close"),
    ("OPEN", "/terminals/*/attach"),
    ("GET", "/chats"),
    ("POST", "/chats"),
    ("POST", "/chats/*"),
    ("OPEN", "/chats/*/attach"),
    ("GET", "/files"),
    ("GET", "/files/search"),
    ("GET", "/files/content"),
    ("POST", "/files/content"),
    ("GET", "/git"),
    ("GET", "/git/diff"),
    ("GET", "/git/graph"),
    ("POST", "/git/do"),
    // The pages of this project in the built-in browser.
    ("GET", "/browser/tabs"),
    ("POST", "/browser/tabs"),
    ("POST", "/browser/tabs/*"),
    ("OPEN", "/browser/tabs/*/watch"),
    // Which agents and shells there are, and which of its accounts an
    // agent starts as. Their sign-ins cannot be read here either.
    ("GET", "~/terminals/launchers"),
    ("GET", "~/agents/*/account"),
    ("POST", "~/agents/*/account"),
];

/// The address at the server that a phone's request means.
pub(crate) fn allowed(project: &str, method: &str, asked: &str) -> Option<String> {
    let (path, query) = asked.split_once('?').unwrap_or((asked, ""));
    let plain = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b))
    };
    let parts: Vec<&str> = path.split('/').collect();
    let fits = |m: &str| {
        let m: Vec<&str> = m.split('/').collect();
        m.len() == parts.len()
            && m.iter()
                .zip(&parts)
                .all(|(m, p)| m == p || (*m == "*" && plain(p)))
    };
    MAY.iter()
        .find(|(k, m)| *k == method && fits(m))
        .filter(|_| query.bytes().all(|b| b.is_ascii_graphic() && b != b'#'))?;
    let at = match path.strip_prefix('~') {
        Some(rest) => rest.to_owned(),
        None => format!("/projects/{project}{path}"),
    };
    let ask = if query.is_empty() { "" } else { "?" };
    Some(format!("/api/v1{at}{ask}{query}"))
}

pub(crate) struct Computer {
    pub relay: String,
    pub token: String,
    /// As the cloud knows the project, and as this computer's server does.
    pub project: String,
    pub here: String,
    /// What the phone shows.
    pub name: String,
    pub state: PathBuf,
}

type Socket = WebSocketStream<reqwest::Upgraded>;
type Write = Arc<Mutex<futures_util::stream::SplitSink<Socket, tungstenite::Message>>>;

/// A WebSocket to the relay, over the same HTTP client as everything else:
/// it knows the system's certificates and proxies.
async fn connect(c: &Computer) -> Result<Socket> {
    let http = reqwest::Client::builder()
        .http1_only()
        .connect_timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let key = generate_key();
    let r = http
        .get(format!("{}/v1/live", c.relay.trim_end_matches('/')))
        .bearer_auth(&c.token)
        .header("connection", "Upgrade")
        .header("upgrade", "websocket")
        .header("sec-websocket-version", "13")
        .header("sec-websocket-protocol", live::PROTOCOL)
        .header("sec-websocket-key", &key)
        .send();
    let r = tokio::time::timeout(Duration::from_secs(30), r)
        .await
        .context("the relay did not answer in time")?
        .map_err(|e| anyhow::anyhow!("the relay is not reached: {}", e.without_url()))?;
    match r.status().as_u16() {
        101 => {}
        401 => bail!("the relay does not know this computer's token any more"),
        404 => bail!("this relay is of an older version of Director: update it"),
        s => bail!("the relay refused the live connection ({s})"),
    }
    let said = r.headers().get("sec-websocket-accept");
    if said.is_none_or(|v| v.as_bytes() != derive_accept_key(key.as_bytes()).as_bytes()) {
        bail!("what answers at the relay's address does not speak WebSocket");
    }
    let mut cfg = WebSocketConfig::default();
    cfg.max_message_size = Some(live::MAX_FRAME + 64);
    cfg.max_frame_size = cfg.max_message_size;
    Ok(WebSocketStream::from_raw_socket(r.upgrade().await?, Role::Client, Some(cfg)).await)
}

/// How the connection stands, for the app: one line of JSON each time.
fn tell(state: &str, phones: &BTreeSet<String>, problem: Option<&str>) {
    use std::io::Write as _;
    let line = json!({ "state": state, "phones": phones, "problem": problem });
    let mut out = std::io::stdout().lock();
    // Nobody may listen any more.
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

/// How often the list of phones is read again.
const LOOK: Duration = Duration::from_secs(5);

/// Serves the project's phones until there are none, or another computer
/// takes this one's name at the relay.
pub(crate) async fn serve(c: Computer, keys: Arc<dyn KeyStore>) -> Result<()> {
    const FIRST: Duration = Duration::from_secs(2);
    const LAST: Duration = Duration::from_secs(60);
    let c = Arc::new(c);
    let mut wait = FIRST;
    loop {
        if phones(&c.state)?.phones.is_empty() {
            return Ok(());
        }
        tell("connecting", &BTreeSet::new(), None);
        let began = tokio::time::Instant::now();
        let why = match connect(&c).await {
            Ok(ws) => match once(&c, &keys, ws).await? {
                live::REPLACED => bail!(
                    "another computer uses this one's name at the relay; give each its own with \
                     `director cloud connect --device NAME`"
                ),
                live::REVOKED => bail!("the relay does not know this computer's token any more"),
                _ => "the connection to the relay ended".to_owned(),
            },
            Err(e) => format!("{e:#}"),
        };
        tell("away", &BTreeSet::new(), Some(&why));
        if began.elapsed() > LAST {
            wait = FIRST;
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(LAST);
    }
}

struct Open {
    device: String,
    to: mpsc::UnboundedSender<Vec<u8>>,
    task: tokio::task::JoinHandle<()>,
}

/// One connection to the relay, until it ends. Its closing code.
async fn once(c: &Arc<Computer>, keys: &Arc<dyn KeyStore>, ws: Socket) -> Result<u16> {
    let (write, mut read) = ws.split();
    let write: Write = Arc::new(Mutex::new(write));
    let mut open: HashMap<u32, Open> = HashMap::new();
    let (gone_to, mut gone) = mpsc::unbounded_channel::<u32>();
    let mut look = tokio::time::interval(LOOK);
    let names = |open: &HashMap<u32, Open>| open.values().map(|o| o.device.clone()).collect();
    tell("ready", &BTreeSet::new(), None);
    let code = loop {
        tokio::select! {
            m = read.next() => {
                let b = match m {
                    Some(Ok(tungstenite::Message::Binary(b))) => b,
                    Some(Ok(tungstenite::Message::Close(f))) => {
                        break f.map_or(live::AWAY, |f| f.code.into());
                    }
                    Some(Ok(_)) => continue,
                    _ => break live::AWAY,
                };
                let Some((id, kind, what)) = live::unframed(&b) else { continue };
                match kind {
                    OPENED => {
                        let device = String::from_utf8_lossy(what).into_owned();
                        let known = phones(&c.state)?.phones.iter().any(|p| p.device == device);
                        let secret = known.then(|| secret(keys.as_ref(), &c.project, &device));
                        let Some(secret) = secret.flatten() else {
                            send(&write, live::frame(id, CLOSED, b"")).await;
                            continue;
                        };
                        let (to, from) = mpsc::unbounded_channel();
                        let line = Line { id, write: Arc::clone(&write) };
                        let (c, name, done) = (Arc::clone(c), device.clone(), gone_to.clone());
                        let task = tokio::spawn(async move {
                            // How it ended is of no use to anybody: the phone
                            // connects again, or was none.
                            let _ = phone(c, &name, secret, &line, from).await;
                            send(&line.write, live::frame(id, CLOSED, b"")).await;
                            let _ = done.send(id);
                        });
                        open.insert(id, Open { device, to, task });
                        tell("ready", &names(&open), None);
                    }
                    DATA => {
                        if let Some(o) = open.get(&id) {
                            let _ = o.to.send(what.to_vec());
                        }
                    }
                    _ => {
                        if let Some(o) = open.remove(&id) {
                            o.task.abort();
                            tell("ready", &names(&open), None);
                        }
                    }
                }
            }
            Some(id) = gone.recv() => {
                if open.remove(&id).is_some() {
                    tell("ready", &names(&open), None);
                }
            }
            _ = look.tick() => {
                let now = phones(&c.state)?.phones;
                let not: Vec<u32> = open
                    .iter()
                    .filter(|(_, o)| now.iter().all(|p| p.device != o.device))
                    .map(|(id, _)| *id)
                    .collect();
                for id in not {
                    if let Some(o) = open.remove(&id) {
                        o.task.abort();
                        send(&write, live::frame(id, CLOSED, b"")).await;
                    }
                }
                if now.is_empty() {
                    break live::AWAY;
                }
            }
        }
    };
    for o in open.into_values() {
        o.task.abort();
    }
    Ok(code)
}

fn secret(keys: &dyn KeyStore, project: &str, device: &str) -> Option<[u8; 32]> {
    let kept = || keys.get(&entry(device, project)).ok().flatten();
    bytes(&given(device).or_else(kept)?)
}

async fn send(w: &Write, frame: Vec<u8>) -> bool {
    let sent = async { w.lock().await.send(frame.into()).await.is_ok() };
    tokio::time::timeout(PATIENCE, sent).await == Ok(true)
}

struct Line {
    id: u32,
    write: Write,
}

/// What a phone is told: sealed in the order it is sent, and never more
/// than it took.
struct Told {
    line: Line,
    seal: Mutex<live::Sealing>,
    room: Semaphore,
}

impl Told {
    async fn say(&self, kind: u8, n: u32, what: &[u8]) -> bool {
        let mut b = Vec::with_capacity(5 + what.len() + 16);
        b.push(kind);
        b.extend_from_slice(&n.to_be_bytes());
        b.extend_from_slice(what);
        let size = u32::try_from(b.len()).unwrap_or(u32::MAX);
        let Ok(room) = self.room.acquire_many(size).await else {
            return false;
        };
        room.forget();
        let mut seal = self.seal.lock().await;
        let Ok(b) = seal.seal(b) else { return false };
        // Still holding the seal: the next one has the next number.
        send(&self.line.write, live::frame(self.line.id, DATA, &b)).await
    }
}

enum Input {
    Bytes(Vec<u8>),
    Text(String),
}

/// One phone, from its first words to its last.
async fn phone(
    c: Arc<Computer>,
    device: &str,
    secret: [u8; 32],
    line: &Line,
    mut from: mpsc::UnboundedReceiver<Vec<u8>>,
) -> Result<()> {
    let first = Duration::from_secs(20);
    let hello = tokio::time::timeout(first, from.recv()).await?;
    let (said, seal, mut open) = live::answer(&secret, device, &hello.context("nothing said")?)?;
    send(&line.write, live::frame(line.id, DATA, &said)).await;
    // Until it seals something with the same secret it is nobody.
    let proof = tokio::time::timeout(first, from.recv()).await?;
    open.open(proof.context("nothing said")?)?;
    let told = Arc::new(Told {
        line: Line {
            id: line.id,
            write: Arc::clone(&line.write),
        },
        seal: Mutex::new(seal),
        room: Semaphore::new(WINDOW),
    });
    let here = json!({ "name": c.name, "version": env!("CARGO_PKG_VERSION") });
    told.say(kind::HERE, 0, here.to_string().as_bytes()).await;
    let mut streams: HashMap<u32, mpsc::Sender<Input>> = HashMap::new();
    let mut tasks = tokio::task::JoinSet::new();
    let asked = Arc::new(Semaphore::new(MAX_ASKED));
    while let Some(b) = from.recv().await {
        let b = open.open(b)?;
        let Some((id, k, what)) = parts(&b) else {
            bail!("not a frame");
        };
        while tasks.try_join_next().is_some() {}
        match k {
            kind::TAKEN => {
                let free = WINDOW.saturating_sub(told.room.available_permits());
                told.room.add_permits((id as usize).min(free));
            }
            kind::ASK => {
                let (c, told, asked) = (Arc::clone(&c), Arc::clone(&told), Arc::clone(&asked));
                let what = what.to_vec();
                tasks.spawn(async move {
                    let _one = asked.acquire().await;
                    let (status, body) = match ask(&c, &what).await {
                        Ok(r) => r,
                        Err(e) => (502, json!({ "error": format!("{e:#}") }).to_string().into()),
                    };
                    let answer = [&status.to_be_bytes()[..], &body].concat();
                    told.say(kind::ANSWER, id, &answer).await;
                });
            }
            kind::OPEN => {
                streams.retain(|_, s| !s.is_closed());
                let at = std::str::from_utf8(what).ok();
                let at = at.and_then(|p| allowed(&c.here, "OPEN", p));
                let (Some(at), true) = (at, streams.len() < MAX_STREAMS) else {
                    let told = Arc::clone(&told);
                    tasks.spawn(async move {
                        told.say(kind::END, id, b"not allowed").await;
                    });
                    continue;
                };
                let (to, input) = mpsc::channel(256);
                streams.insert(id, to);
                let told = Arc::clone(&told);
                tasks.spawn(async move {
                    let why = match stream(&told, id, &at, input).await {
                        Ok(()) => String::new(),
                        Err(e) => format!("{e:#}"),
                    };
                    told.say(kind::END, id, why.as_bytes()).await;
                });
            }
            kind::END => {
                streams.remove(&id);
            }
            kind::BYTES | kind::TEXT => {
                if let Some(s) = streams.get(&id) {
                    let i = if k == kind::BYTES {
                        Input::Bytes(what.to_vec())
                    } else {
                        Input::Text(String::from_utf8_lossy(what).into_owned())
                    };
                    // A program that reads nothing gets no more.
                    if s.try_send(i).is_err() {
                        streams.remove(&id);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parts(b: &[u8]) -> Option<(u32, u8, &[u8])> {
    let (kind, rest) = b.split_first()?;
    let (n, rest) = rest.split_first_chunk::<4>()?;
    Some((u32::from_be_bytes(*n), *kind, rest))
}

/// Where this computer's server is, and its token. It may have started
/// again since the last time.
fn server() -> Result<(u16, String)> {
    let home = director_core::home::director_home().context("no home folder")?;
    let dir = director_server::server_dir(&home);
    let info = std::fs::read(dir.join("server.json")).context("Director is not running")?;
    let info: serde_json::Value = serde_json::from_slice(&info)?;
    let port = info["port"].as_u64().and_then(|p| u16::try_from(p).ok());
    let token = std::fs::read_to_string(dir.join("token"))?;
    Ok((
        port.context("Director is not running")?,
        token.trim().to_owned(),
    ))
}

#[derive(Deserialize)]
struct Head {
    method: String,
    path: String,
}

async fn ask(c: &Computer, what: &[u8]) -> Result<(u16, Vec<u8>)> {
    let bad = || anyhow::anyhow!("not a request");
    let (n, rest) = what.split_first_chunk::<2>().ok_or_else(bad)?;
    let (head, body) = rest
        .split_at_checked(u16::from_be_bytes(*n).into())
        .ok_or_else(bad)?;
    let head: Head = serde_json::from_slice(head)?;
    let Some(at) = allowed(&c.here, &head.method, &head.path) else {
        return Ok((
            403,
            json!({ "error": "a phone cannot do this" })
                .to_string()
                .into(),
        ));
    };
    let (port, token) = server()?;
    let http = reqwest::Client::builder()
        .no_proxy()
        .timeout(PATIENCE)
        .build()?;
    let url = format!("http://127.0.0.1:{port}{at}");
    let r = match head.method.as_str() {
        "GET" => http.get(url),
        _ => http
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_vec()),
    };
    let mut r = r
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| anyhow::anyhow!("Director does not answer: {}", e.without_url()))?;
    let status = r.status().as_u16();
    let mut all = Vec::new();
    while let Some(b) = r.chunk().await? {
        if all.len() + b.len() > MAX_BODY {
            let e = json!({ "error": "This is larger than a phone gets: 1 MB." });
            return Ok((413, e.to_string().into()));
        }
        all.extend_from_slice(&b);
    }
    Ok((status, all))
}

/// A long text goes in parts, which may cut a character: the phone joins
/// them before it reads them.
const PART: usize = 64 * 1024;

fn split(t: &[u8]) -> (&[u8], &[u8]) {
    t.split_at(t.len().saturating_sub(1) / PART * PART)
}

/// Joins a stream of the server with one of the phone, until either ends.
async fn stream(told: &Told, id: u32, at: &str, mut input: mpsc::Receiver<Input>) -> Result<()> {
    let (port, token) = server()?;
    let mut req = format!("ws://127.0.0.1:{port}{at}").into_client_request()?;
    let protocols = format!(
        "{}, {}{token}",
        director_server::PROTOCOL,
        director_server::TOKEN_PROTOCOL
    );
    req.headers_mut()
        .insert("sec-websocket-protocol", protocols.parse()?);
    let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
    let (ws, _) = tokio_tungstenite::client_async(req, tcp)
        .await
        .map_err(|e| match e {
            tungstenite::Error::Http(r) if r.status() == 404 => anyhow::anyhow!("it is gone"),
            e => anyhow::anyhow!("Director does not answer: {e}"),
        })?;
    let (mut write, mut read) = ws.split();
    loop {
        tokio::select! {
            m = read.next() => {
                let sent = match m {
                    Some(Ok(tungstenite::Message::Binary(b))) => {
                        let mut all = true;
                        for part in b.chunks(PART) {
                            all = all && told.say(kind::BYTES, id, part).await;
                        }
                        all
                    }
                    Some(Ok(tungstenite::Message::Text(t))) => {
                        let (first, last) = split(t.as_bytes());
                        let mut all = true;
                        for part in first.chunks(PART) {
                            all = all && told.say(kind::MORE, id, part).await;
                        }
                        all && told.say(kind::TEXT, id, last).await
                    }
                    Some(Ok(tungstenite::Message::Close(_))) | None => return Ok(()),
                    Some(Ok(_)) => true,
                    Some(Err(e)) => return Err(e.into()),
                };
                if !sent {
                    return Ok(());
                }
            }
            i = input.recv() => {
                let m = match i {
                    Some(Input::Bytes(b)) => tungstenite::Message::Binary(b.into()),
                    Some(Input::Text(t)) => tungstenite::Message::Text(t.into()),
                    None => {
                        let _ = write.close().await;
                        return Ok(());
                    }
                };
                write.send(m).await?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_reaches_one_project_and_nothing_else() {
        let ok = |m: &str, p: &str| allowed("shop-1", m, p);
        assert_eq!(
            ok("GET", "/files?path=a%20b").as_deref(),
            Some("/api/v1/projects/shop-1/files?path=a%20b")
        );
        assert_eq!(
            ok("OPEN", "/terminals/t-1/attach?after=3").as_deref(),
            Some("/api/v1/projects/shop-1/terminals/t-1/attach?after=3")
        );
        assert_eq!(
            ok("GET", "~/terminals/launchers").as_deref(),
            Some("/api/v1/terminals/launchers")
        );
        assert_eq!(
            ok("OPEN", "/browser/tabs/t3/watch").as_deref(),
            Some("/api/v1/projects/shop-1/browser/tabs/t3/watch")
        );
        assert_eq!(
            ok("POST", "~/agents/claude/account").as_deref(),
            Some("/api/v1/agents/claude/account")
        );
        for (m, p) in [
            ("GET", "/secrets"),
            ("POST", "/git"),
            ("GET", "/terminals/t-1/attach"),
            ("GET", "~/settings"),
            // Other projects' profiles and cookies, and how agents ask.
            ("GET", "~/browser"),
            ("POST", "~/browser/settings"),
            ("GET", "/browser/downloads"),
            // It opens on the computer, where the phone's owner is not.
            ("POST", "/browser/tabs/t3/window"),
            ("POST", "~/agents/claude/settings"),
            ("GET", "/../other/files"),
            ("POST", "/chats/.."),
            ("POST", "/chats/a%2Fb"),
            ("POST", "/chats/a/terminal"),
            ("POST", "/chats//"),
            ("GET", "/files?a b"),
            ("GET", "/files?a#b"),
            ("GET", "files"),
            ("GET", ""),
        ] {
            assert_eq!(ok(m, p), None, "{m} {p}");
        }
    }

    #[test]
    fn a_long_text_goes_in_whole_parts_and_a_last_one() {
        for n in [0, 1, PART - 1, PART, PART + 1, 3 * PART] {
            let t = vec![7; n];
            let (first, last) = split(&t);
            assert_eq!(first.len() % PART, 0, "{n}");
            assert!(last.len() <= PART && (n == 0 || !last.is_empty()), "{n}");
            assert_eq!(first.len() + last.len(), n);
        }
    }

    #[test]
    fn a_phone_is_let_in_and_forgotten() {
        let dir = tempfile::tempdir().expect("dir");
        let keys = director_providers::keys::MemoryKeys::default();
        let s = admit(&keys, dir.path(), "p1", "phone").expect("admit");
        assert!(bytes(&s).is_some());
        assert_eq!(secret(&keys, "p1", "phone"), bytes(&s));
        assert_eq!(secret(&keys, "p2", "phone"), None);
        // Paired again, the secret is another one.
        assert_ne!(admit(&keys, dir.path(), "p1", "phone").expect("again"), s);
        assert_eq!(phones(dir.path()).expect("list").phones.len(), 1);
        assert!(forget(&keys, dir.path(), "p1", "phone").expect("forget"));
        assert!(!forget(&keys, dir.path(), "p1", "phone").expect("again"));
        assert_eq!(secret(&keys, "p1", "phone"), None);
        assert!(phones(dir.path()).expect("list").phones.is_empty());
    }
}
