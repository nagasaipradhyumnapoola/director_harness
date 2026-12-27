//! `director mcp bridge NAME`: what an agent starts instead of a server that
//! needs something private. Towards the agent it is a server on stdio.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use director_agents::mcp::{self, McpServer};
use director_agents::{detect, shim};
use director_providers::keys::KeyStore;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use super::{client, note, sign_in, unreachable, vault, views};

pub const VERSION: &str = "2025-06-18";
/// What a server says of a request that Director could not pass on.
const NOT_PASSED: i64 = -32001;

/// How long what is to be shown may still take when the agent is done.
const LAST: Duration = Duration::from_secs(8);

type Say = Arc<dyn Fn(Value) + Send + Sync>;

/// Serves one agent until it hangs up. One in a chat has a folder for what
/// its server shows (see [`views`]).
pub async fn run(
    home: &Path,
    keys: Arc<dyn KeyStore>,
    name: &str,
    chat: Option<PathBuf>,
) -> Result<i32, String> {
    let all = mcp::load(home)?;
    let s = all
        .servers
        .get(name)
        .ok_or_else(|| format!("there is no server called {name}"))?;
    if s.url.is_none() && chat.is_none() {
        let started =
            command(&keys, name, s).and_then(|mut c| c.spawn().map_err(|e| e.to_string()));
        note(
            home,
            name,
            &started.as_ref().map(|_| None).map_err(Clone::clone),
        );
        let end = started?.wait().await.map_err(|e| e.to_string())?;
        return Ok(end.code().unwrap_or(1));
    }
    let watch = chat.map(|d| Arc::new(views::Watch::new(name, d)));
    let (out, lines) = mpsc::unbounded_channel::<Value>();
    let (far, mut near, say): (_, _, Say) = if s.url.is_some() {
        let far = Arc::new(Far::new(home, keys, name, s)?);
        let (f, o) = (Arc::clone(&far), out.clone());
        let say = move |v: Value| {
            let (f, o) = (Arc::clone(&f), o.clone());
            tokio::spawn(async move { f.pass(&v, &o).await });
        };
        (Some(far), None, Arc::new(say))
    } else {
        let near = command(&keys, name, s).and_then(|c| Near::start(c, out.clone()));
        note(
            home,
            name,
            &near.as_ref().map(|_| None).map_err(Clone::clone),
        );
        let near = near?;
        let to = near.to.clone();
        (None, Some(near), Arc::new(move |v| drop(to.send(v))))
    };
    let door = watch
        .as_ref()
        .map(|w| tokio::spawn(Arc::clone(w).door(Arc::clone(&say))));
    let (bye, hung_up) = oneshot::channel();
    let shows = watch.clone().map(|w| (w, Arc::clone(&say)));
    let writer = tokio::spawn(to_agent(lines, shows, hung_up));
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let mut tasks = tokio::task::JoinSet::new();
    let mut code = 0;
    loop {
        let l = tokio::select! {
            l = input.next_line() => match l {
                Ok(Some(l)) => l,
                _ => break,
            },
            c = ended(&mut near) => {
                code = c;
                break;
            }
        };
        let Ok(mut v) = serde_json::from_str::<Value>(&l) else {
            continue;
        };
        if let Some(w) = &watch {
            match w.from_agent(v) {
                Ok(on) => v = on,
                Err(back) => {
                    let _ = out.send(back);
                    continue;
                }
            }
        }
        let Some(far) = &far else {
            say(v);
            continue;
        };
        let method = v["method"].as_str().map(str::to_owned);
        if method.as_deref() == Some("initialize") {
            // What follows is said in the session this begins.
            far.pass(&v, &out).await;
            continue;
        }
        let (f, o) = (Arc::clone(far), out.clone());
        tasks.spawn(async move { f.pass(&v, &o).await });
        if method.as_deref() == Some("notifications/initialized") {
            let (f, o) = (Arc::clone(far), out.clone());
            tasks.spawn(async move { f.listen(&o).await });
        }
        while tasks.try_join_next().is_some() {}
    }
    tasks.shutdown().await;
    let _ = bye.send(());
    let _ = writer.await;
    if let Some(d) = door {
        d.abort();
    }
    if let Some(f) = far {
        f.leave().await;
    }
    if let Some(n) = near {
        n.end().await;
    }
    Ok(code)
}

/// Tells the agent what its server says, and has shown what is to be shown.
async fn to_agent(
    mut lines: mpsc::UnboundedReceiver<Value>,
    watch: Option<(Arc<views::Watch>, Say)>,
    mut hung_up: oneshot::Receiver<()>,
) {
    let mut o = tokio::io::stdout();
    let mut shows = tokio::task::JoinSet::new();
    let mut until: Option<tokio::time::Instant> = None;
    loop {
        if until.is_some() && shows.is_empty() && lines.is_empty() {
            break;
        }
        let over = until.unwrap_or_else(|| tokio::time::Instant::now() + LAST);
        let v = tokio::select! {
            biased;
            v = lines.recv() => match v {
                Some(v) => v,
                None => break,
            },
            Some(_) = shows.join_next() => continue,
            _ = &mut hung_up, if until.is_none() => {
                until = Some(tokio::time::Instant::now() + LAST);
                continue;
            }
            () = tokio::time::sleep_until(over), if until.is_some() => break,
        };
        let v = match &watch {
            None => Some(v),
            Some((w, say)) => {
                let (v, shown) = w.from_server(v);
                if let Some(x) = shown {
                    let (w, say) = (Arc::clone(w), Arc::clone(say));
                    shows.spawn(async move { w.show(say.as_ref(), x).await });
                }
                v
            }
        };
        let Some(v) = v else { continue };
        let line = format!("{v}\n");
        // It may be gone while there is still something to show.
        if o.write_all(line.as_bytes()).await.is_ok() {
            let _ = o.flush().await;
        }
    }
}

/// The program of a server, spoken to line by line.
struct Near {
    child: tokio::process::Child,
    to: mpsc::UnboundedSender<Value>,
    writer: tokio::task::JoinHandle<()>,
}

/// When it ends by itself, and how; never for one that is no program.
async fn ended(n: &mut Option<Near>) -> i32 {
    match n {
        Some(n) => n
            .child
            .wait()
            .await
            .ok()
            .and_then(|s| s.code())
            .unwrap_or(1),
        None => std::future::pending().await,
    }
}

impl Near {
    fn start(
        mut c: tokio::process::Command,
        out: mpsc::UnboundedSender<Value>,
    ) -> Result<Self, String> {
        // `kill_tree` ends a group, so the server has to lead one of its own.
        #[cfg(unix)]
        c.process_group(0);
        let mut child = c
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| e.to_string())?;
        let (Some(mut i), Some(o)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("it was not started".into());
        };
        let (to, mut say) = mpsc::unbounded_channel::<Value>();
        let writer = tokio::spawn(async move {
            while let Some(v) = say.recv().await {
                let line = format!("{v}\n");
                if i.write_all(line.as_bytes()).await.is_err() || i.flush().await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            let mut o = BufReader::new(o).lines();
            while let Ok(Some(l)) = o.next_line().await {
                if let Ok(v) = serde_json::from_str(&l) {
                    let _ = out.send(v);
                }
            }
        });
        Ok(Self { child, to, writer })
    }

    /// Hangs up, and ends it when it does not end by itself.
    async fn end(mut self) {
        self.writer.abort();
        let _ = self.writer.await;
        let by_itself = tokio::time::timeout(Duration::from_secs(2), self.child.wait());
        if by_itself.await.is_err() {
            if let Some(p) = self.child.id() {
                director_tools::kill_tree(p).await;
            }
            let _ = self.child.wait().await;
        }
    }
}

/// The program of a server, with its values in its own environment only.
fn command(
    keys: &Arc<dyn KeyStore>,
    name: &str,
    s: &McpServer,
) -> Result<tokio::process::Command, String> {
    let program = s.command.as_deref().unwrap_or_default();
    let exe = if program.contains(['/', '\\']) {
        Some(PathBuf::from(program)).filter(|p| p.is_file())
    } else {
        detect::which(program)
    };
    let exe = exe.ok_or_else(|| format!("{program} was not found on this computer"))?;
    let mut c = shim::command(&exe, &s.args);
    c.envs(vault::values(keys.as_ref(), name, s)?);
    Ok(c)
}

/// A server over HTTP, as one agent uses it.
struct Far {
    home: PathBuf,
    name: String,
    url: String,
    sign_in: bool,
    /// A token given in the environment, where there is no keychain.
    given: Option<String>,
    headers: BTreeMap<String, String>,
    keys: Arc<dyn KeyStore>,
    client: reqwest::Client,
    now: Mutex<Now>,
}

#[derive(Default, Clone)]
struct Now {
    session: Option<String>,
    version: Option<String>,
    /// How the agent began, to begin again when the server forgot it.
    hello: Option<Value>,
}

enum Sent {
    Answer(reqwest::Response),
    /// The server no longer knows the session.
    Forgotten,
}

impl Far {
    fn new(
        home: &Path,
        keys: Arc<dyn KeyStore>,
        name: &str,
        s: &McpServer,
    ) -> Result<Self, String> {
        Ok(Self {
            home: home.to_owned(),
            name: name.to_owned(),
            url: s.url.clone().unwrap_or_default(),
            sign_in: s.sign_in,
            given: std::env::var(mcp::variable(name, "TOKEN")).ok(),
            headers: vault::values(keys.as_ref(), name, s)?,
            keys,
            client: client()?,
            now: Mutex::new(Now::default()),
        })
    }

    fn now(&self) -> Now {
        self.now.lock().map(|n| n.clone()).unwrap_or_default()
    }

    /// The token to send. `refused` is one the server did not take.
    async fn token(&self, refused: Option<&str>) -> Result<Option<String>, String> {
        if !self.sign_in {
            return Ok(None);
        }
        if let Some(t) = &self.given {
            let again = refused.is_some_and(|r| r == t);
            return if again {
                Err(self.needs())
            } else {
                Ok(Some(t.clone()))
            };
        }
        let good = |s: &sign_in::Session| s.is_fresh() && refused != Some(s.access.as_str());
        let read = || {
            let s = vault::session(self.keys.as_ref(), &self.name)?;
            // One of another address is not for this one.
            Ok::<_, String>(s.filter(|s| s.is_for(&self.url)))
        };
        let s = read()?.ok_or_else(|| self.needs())?;
        if good(&s) {
            return Ok(Some(s.access));
        }
        let _turn = vault::Turn::take(&self.home, &self.name).await?;
        // Another agent's bridge may have done it by now.
        let s = read()?.ok_or_else(|| self.needs())?;
        if good(&s) {
            return Ok(Some(s.access));
        }
        let new = sign_in::renew(&self.client, &s)
            .await
            .map_err(|e| format!("{} ({e})", self.needs()))?;
        vault::set_session(self.keys.as_ref(), &self.name, &new)?;
        Ok(Some(new.access))
    }

    fn needs(&self) -> String {
        format!(
            "{} needs a sign-in: use Director's MCP servers page, or `director mcp sign-in {}`",
            self.name, self.name
        )
    }

    fn dress(&self, r: reqwest::RequestBuilder, token: Option<&str>) -> reqwest::RequestBuilder {
        let now = self.now();
        let mut r = r;
        for (k, v) in &self.headers {
            r = r.header(k, v);
        }
        if let Some(t) = token {
            r = r.bearer_auth(t);
        }
        if let Some(s) = now.session {
            r = r.header("mcp-session-id", s);
        }
        r.header(
            "mcp-protocol-version",
            now.version.as_deref().unwrap_or(VERSION),
        )
    }

    async fn send(&self, v: &Value) -> Result<Sent, String> {
        let mut refused: Option<String> = None;
        loop {
            let token = self.token(refused.as_deref()).await?;
            let r = self
                .client
                .post(&self.url)
                .header("accept", "application/json, text/event-stream")
                .json(v);
            let r = self
                .dress(r, token.as_deref())
                .send()
                .await
                .map_err(unreachable)?;
            match r.status().as_u16() {
                401 if self.sign_in && refused.is_none() && token.is_some() => refused = token,
                401 if self.sign_in => return Err(self.needs()),
                401 => return Err("it refuses the key it was given, or needs a sign-in".into()),
                403 => return Err("this account may not do that".into()),
                404 if self.now().session.is_some() => return Ok(Sent::Forgotten),
                n if (200..300).contains(&n) => return Ok(Sent::Answer(r)),
                n => {
                    let v: Value = r.json().await.unwrap_or_default();
                    let said = v["error"]["message"]
                        .as_str()
                        .or_else(|| v["error"].as_str());
                    let said = said.map(|s| format!(": {}", crate::cut(s, 300)));
                    return Err(format!("it answered {n}{}", said.unwrap_or_default()));
                }
            }
        }
    }

    /// Passes one message on, and what comes of it back. A request always
    /// gets an answer: an agent would wait for it.
    async fn pass(&self, v: &Value, out: &mpsc::UnboundedSender<Value>) {
        let id = v.get("id").filter(|_| v["method"].is_string());
        let hello = v["method"] == "initialize";
        if hello && let Ok(mut n) = self.now.lock() {
            *n = Now {
                hello: Some(v.clone()),
                ..Now::default()
            };
        }
        let done = self.try_pass(v, id, hello, out).await;
        if hello || done.is_err() {
            note(&self.home, &self.name, &done.clone().map(|()| None));
        }
        if let (Err(e), Some(id)) = (done, id) {
            let _ = out.send(json!({"jsonrpc": "2.0", "id": id,
                "error": {"code": NOT_PASSED, "message": e}}));
        }
    }

    async fn try_pass(
        &self,
        v: &Value,
        id: Option<&Value>,
        hello: bool,
        out: &mpsc::UnboundedSender<Value>,
    ) -> Result<(), String> {
        let r = match self.send(v).await? {
            Sent::Answer(r) => r,
            Sent::Forgotten => {
                self.begin_again().await?;
                match self.send(v).await? {
                    Sent::Answer(r) => r,
                    Sent::Forgotten => return Err("it forgets the session at once".into()),
                }
            }
        };
        if hello {
            self.met(&r);
        }
        let mut answered = false;
        self.read(r, |m| {
            if id.is_some() && m.get("id") == id && m["method"].is_null() {
                answered = true;
                if hello {
                    self.learn(&m);
                }
            }
            let _ = out.send(m);
        })
        .await?;
        if id.is_some() && !answered {
            return Err("it hung up without an answer".into());
        }
        Ok(())
    }

    /// Notes the session an answer begins.
    fn met(&self, r: &reqwest::Response) {
        let s = r
            .headers()
            .get("mcp-session-id")
            .and_then(|s| s.to_str().ok());
        if let Ok(mut n) = self.now.lock() {
            n.session = s.map(str::to_owned);
        }
    }

    fn learn(&self, m: &Value) {
        if let Ok(mut n) = self.now.lock() {
            n.version = m["result"]["protocolVersion"].as_str().map(str::to_owned);
        }
    }

    /// Begins a new session as the agent began its own, without it noticing.
    async fn begin_again(&self) -> Result<(), String> {
        let hello = self.now().hello.ok_or("the session has ended")?;
        if let Ok(mut n) = self.now.lock() {
            n.session = None;
        }
        if let Sent::Answer(r) = self.send(&hello).await? {
            self.met(&r);
            self.read(r, |m| {
                if m.get("id") == hello.get("id") {
                    self.learn(&m);
                }
            })
            .await?;
        }
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
            .await
            .map(|_| ())
    }

    /// Reads the messages of an answer: one as JSON, or a stream of them.
    async fn read(
        &self,
        mut r: reqwest::Response,
        mut each: impl FnMut(Value),
    ) -> Result<(), String> {
        let kind = r
            .headers()
            .get("content-type")
            .and_then(|t| t.to_str().ok());
        let stream = kind.is_some_and(|t| t.starts_with("text/event-stream"));
        let (mut buf, mut events) = (Vec::new(), Events::default());
        while let Some(c) = r.chunk().await.map_err(unreachable)? {
            buf.extend_from_slice(&c);
            if stream {
                while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buf.drain(..=i).collect();
                    if let Some(v) = events.line(&String::from_utf8_lossy(&line)) {
                        all_of(v, &mut each);
                    }
                }
            }
        }
        if !stream && let Ok(v) = serde_json::from_slice(&buf) {
            all_of(v, &mut each);
        }
        Ok(())
    }

    /// What the server says without being asked, for as long as it does.
    async fn listen(&self, out: &mpsc::UnboundedSender<Value>) {
        for wait in [1u64, 2, 5, 10, 30, 60]
            .into_iter()
            .chain(std::iter::repeat(60))
        {
            let Ok(token) = self.token(None).await else {
                return;
            };
            let r = self
                .client
                .get(&self.url)
                .header("accept", "text/event-stream");
            match self.dress(r, token.as_deref()).send().await {
                Ok(r) if r.status().is_success() => {
                    let _ = self.read(r, |m| drop(out.send(m))).await;
                }
                // Many offer none.
                Ok(r) if r.status().is_client_error() => return,
                _ => {}
            }
            tokio::time::sleep(Duration::from_secs(wait)).await;
        }
    }

    async fn leave(&self) {
        if self.now().session.is_none() {
            return;
        }
        if let Ok(token) = self.token(None).await {
            let r = self
                .client
                .delete(&self.url)
                .timeout(Duration::from_secs(3));
            let _ = self.dress(r, token.as_deref()).send().await;
        }
    }
}

fn all_of(v: Value, each: &mut impl FnMut(Value)) {
    match v {
        Value::Array(a) => a.into_iter().for_each(each),
        Value::Object(_) => each(v),
        _ => {}
    }
}

/// Server-sent events, a line at a time.
#[derive(Default)]
struct Events {
    data: String,
    other: bool,
}

impl Events {
    fn line(&mut self, l: &str) -> Option<Value> {
        let l = l.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            let (d, other) = (
                std::mem::take(&mut self.data),
                std::mem::take(&mut self.other),
            );
            return serde_json::from_str(&d).ok().filter(|_| !other);
        }
        let (k, v) = l.split_once(':').unwrap_or((l, ""));
        let v = v.strip_prefix(' ').unwrap_or(v);
        match k {
            "data" => {
                if !self.data.is_empty() {
                    self.data.push('\n');
                }
                self.data.push_str(v);
            }
            "event" => self.other = v != "message",
            _ => {}
        }
        None
    }
}

fn initialized() -> Value {
    json!({"jsonrpc": "2.0", "method": "notifications/initialized"})
}

/// Starts the server as an agent would and asks for its tools.
pub async fn tools(
    home: &Path,
    keys: Arc<dyn KeyStore>,
    name: &str,
    s: &McpServer,
) -> Result<Vec<String>, String> {
    let list = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
    let ask = talk(home, keys, name, s, [hello(), initialized(), list]);
    let r = tokio::time::timeout(Duration::from_secs(45), ask)
        .await
        .unwrap_or_else(|_| Err("it did not answer in 45 seconds".into()))
        .map(|v| names(&v));
    note(
        home,
        name,
        &r.as_ref().map(|t| Some(t.len())).map_err(Clone::clone),
    );
    r
}

/// Starts the server for one question of a view, when no agent has it.
pub async fn ask(
    home: &Path,
    keys: Arc<dyn KeyStore>,
    name: &str,
    method: &str,
    params: &Value,
) -> Result<Value, String> {
    let all = mcp::load(home)?;
    let s = all
        .servers
        .get(name)
        .ok_or_else(|| format!("there is no server called {name}"))?;
    let mut hello = hello();
    hello["params"]["capabilities"] =
        json!({"extensions": {views::UI: {"mimeTypes": [views::PAGE]}}});
    let q = json!({"jsonrpc": "2.0", "id": 2, "method": method, "params": params});
    let ask = talk(home, keys, name, s, [hello, initialized(), q]);
    tokio::time::timeout(Duration::from_secs(300), ask)
        .await
        .unwrap_or_else(|_| Err("it did not answer in time".into()))
}

/// Says all of these, and gives what the last one is answered. One that is
/// refused ends it.
async fn talk(
    home: &Path,
    keys: Arc<dyn KeyStore>,
    name: &str,
    s: &McpServer,
    say: [Value; 3],
) -> Result<Value, String> {
    if s.url.is_some() {
        far_talk(&Far::new(home, keys, name, s)?, say).await
    } else {
        near_talk(command(&keys, name, s)?, say).await
    }
}

fn hello() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": VERSION, "capabilities": {},
        "clientInfo": {"name": "director", "version": env!("CARGO_PKG_VERSION")}}})
}

fn names(list: &Value) -> Vec<String> {
    let all = list["tools"].as_array().into_iter().flatten();
    all.filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect()
}

async fn far_talk(far: &Far, say: [Value; 3]) -> Result<Value, String> {
    let (out, mut got) = mpsc::unbounded_channel();
    let mut last = Ok(Value::Null);
    for v in say {
        far.pass(&v, &out).await;
        while let Ok(m) = got.try_recv() {
            if m["id"] == v["id"] && m["method"].is_null() {
                last = views::outcome(m);
            }
        }
        if last.is_err() {
            break;
        }
    }
    far.leave().await;
    last
}

async fn near_talk(mut c: tokio::process::Command, say: [Value; 3]) -> Result<Value, String> {
    // `kill_tree` ends a group, so the server has to lead one of its own.
    #[cfg(unix)]
    c.process_group(0);
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| e.to_string())?;
    let (Some(mut i), Some(o), Some(mut e)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err("it was not started".into());
    };
    let said = tokio::spawn(async move {
        let mut b = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut e, &mut b).await;
        String::from_utf8_lossy(&b).into_owned()
    });
    let mut o = BufReader::new(o).lines();
    let mut answer = async |v: Value| -> Result<Value, String> {
        let gone = |_| "it ended at once".to_owned();
        i.write_all(format!("{v}\n").as_bytes())
            .await
            .map_err(gone)?;
        i.flush().await.map_err(gone)?;
        while !v["id"].is_null() {
            let l = o
                .next_line()
                .await
                .map_err(gone)?
                .ok_or("it ended at once")?;
            match serde_json::from_str::<Value>(&l) {
                Ok(m) if m["id"] == v["id"] && m["method"].is_null() => return Ok(m),
                _ => {}
            }
        }
        Ok(Value::Null)
    };
    let r: Result<Value, String> = async {
        let mut last = Value::Null;
        for v in say {
            last = views::outcome(answer(v).await?)?;
        }
        Ok(last)
    }
    .await;
    if let Some(p) = child.id() {
        director_tools::kill_tree(p).await;
    }
    let _ = child.wait().await;
    match r {
        Err(why) => {
            // Its own last words say more.
            let said = said.await.unwrap_or_default();
            let last = said.lines().rev().find(|l| !l.trim().is_empty());
            Err(last.map_or(why.clone(), |l| {
                format!("{why}: {}", crate::cut(l.trim(), 300))
            }))
        }
        ok => ok,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_put_together() {
        let mut e = Events::default();
        let mut feed = |t: &str| t.lines().filter_map(|l| e.line(l)).collect::<Vec<_>>();
        let got =
            feed(": hi\nid: 1\ndata: {\"a\":\ndata: 1}\n\nevent: ping\ndata: {\"b\":1}\n\n\n");
        assert_eq!(got, [json!({"a": 1})]);
        assert_eq!(
            feed("event: message\r\ndata:{\"c\":2}\r\n\r\n"),
            [json!({"c": 2})]
        );
    }
}
