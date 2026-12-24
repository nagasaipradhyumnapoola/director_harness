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
use tokio::sync::mpsc;

use super::{client, note, sign_in, unreachable, vault};

pub const VERSION: &str = "2025-06-18";
/// What a server says of a request that Director could not pass on.
const NOT_PASSED: i64 = -32001;

/// Serves one agent until it hangs up.
pub async fn run(home: &Path, keys: Arc<dyn KeyStore>, name: &str) -> Result<i32, String> {
    let all = mcp::load(home)?;
    let s = all
        .servers
        .get(name)
        .ok_or_else(|| format!("there is no server called {name}"))?;
    if s.url.is_none() {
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
    let far = Arc::new(Far::new(home, keys, name, s)?);
    let (out, mut lines) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut o = tokio::io::stdout();
        while let Some(v) = lines.recv().await {
            let line = format!("{v}\n");
            if o.write_all(line.as_bytes()).await.is_err() || o.flush().await.is_err() {
                break;
            }
        }
    });
    let mut input = BufReader::new(tokio::io::stdin()).lines();
    let mut tasks = tokio::task::JoinSet::new();
    while let Ok(Some(l)) = input.next_line().await {
        let Ok(v) = serde_json::from_str::<Value>(&l) else {
            continue;
        };
        let method = v["method"].as_str().map(str::to_owned);
        if method.as_deref() == Some("initialize") {
            // What follows is said in the session this begins.
            far.pass(&v, &out).await;
            continue;
        }
        let (f, o) = (Arc::clone(&far), out.clone());
        tasks.spawn(async move { f.pass(&v, &o).await });
        if method.as_deref() == Some("notifications/initialized") {
            let (f, o) = (Arc::clone(&far), out.clone());
            tasks.spawn(async move { f.listen(&o).await });
        }
        while tasks.try_join_next().is_some() {}
    }
    tasks.shutdown().await;
    far.leave().await;
    drop(out);
    let _ = writer.await;
    Ok(0)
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

/// Starts the server as an agent would and asks for its tools.
pub async fn tools(
    home: &Path,
    keys: Arc<dyn KeyStore>,
    name: &str,
    s: &McpServer,
) -> Result<Vec<String>, String> {
    let ask = async {
        if s.url.is_some() {
            far_tools(&Far::new(home, keys, name, s)?).await
        } else {
            near_tools(command(&keys, name, s)?).await
        }
    };
    let r = tokio::time::timeout(Duration::from_secs(45), ask)
        .await
        .unwrap_or_else(|_| Err("it did not answer in 45 seconds".into()));
    note(
        home,
        name,
        &r.as_ref().map(|t| Some(t.len())).map_err(Clone::clone),
    );
    r
}

fn hello() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": VERSION, "capabilities": {},
        "clientInfo": {"name": "director", "version": env!("CARGO_PKG_VERSION")}}})
}

fn names(m: &Value) -> Result<Vec<String>, String> {
    if let Some(e) = m.get("error") {
        return Err(crate::cut(e["message"].as_str().unwrap_or("it refused"), 300).to_string());
    }
    let all = m["result"]["tools"].as_array().into_iter().flatten();
    Ok(all
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect())
}

async fn far_tools(far: &Far) -> Result<Vec<String>, String> {
    let (out, mut got) = mpsc::unbounded_channel();
    let mut last = Value::Null;
    for v in [
        hello(),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    ] {
        far.pass(&v, &out).await;
        while let Ok(m) = got.try_recv() {
            if m["id"] == v["id"] && m["method"].is_null() {
                names(&m)?;
                last = m;
            }
        }
    }
    far.leave().await;
    names(&last)
}

async fn near_tools(mut c: tokio::process::Command) -> Result<Vec<String>, String> {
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
    let r = async {
        names(&answer(hello()).await?)?;
        answer(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await?;
        names(&answer(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await?)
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
