//! What a server shows beside its answers: MCP Apps (row O-A14, ADR-100).
//!
//! In a chat every server is reached through `director mcp bridge`, which
//! sees what agent and server say to each other. When a tool comes with a
//! view, the bridge writes view, input and result to the chat's folder, and
//! Director shows them. The agent takes no part in it. While the bridge
//! runs, what the user does in the view reaches the same server.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

/// The extension's name, and the kind of page it is about.
pub const UI: &str = "io.modelcontextprotocol/ui";
pub const PAGE: &str = "text/html;profile=mcp-app";
/// The most of a page, and of what comes with it.
const MOST: usize = 5 * 1024 * 1024;
/// A tool may take long; whoever waits for it can close the view.
const WAIT: Duration = Duration::from_secs(300);
/// What the ids of Director's own requests begin with.
const MINE: &str = "director/view/";

/// A view, as it is written down.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub server: String,
    /// The tool it came with, as its server describes it.
    pub tool: Value,
    pub arguments: Value,
    /// What the tool answered.
    #[serde(default)]
    pub result: Option<Value>,
    /// Why it did not.
    #[serde(default)]
    pub problem: Option<String>,
    pub html: String,
    /// What the page says it needs: hosts, a border and so on.
    #[serde(default)]
    pub ui: Value,
    /// The tools of the server that a view may use, and whether each says
    /// that it changes nothing.
    #[serde(default)]
    pub may: BTreeMap<String, bool>,
}

struct Tool {
    about: Value,
    page: Option<String>,
    for_agents: bool,
    for_views: bool,
}

struct Call {
    tool: String,
    /// None as long as the server's tools are not known.
    page: Option<String>,
    arguments: Value,
}

/// A call that was answered, and whose page is to be read.
pub(super) struct Shown {
    call: Call,
    answer: Value,
}

#[derive(Default)]
struct Now {
    tools: BTreeMap<String, Tool>,
    /// Whether they were listed. An agent that goes on with an earlier
    /// conversation may use one without asking again.
    listed: bool,
    /// The ids of what the agent asked and is of interest here.
    lists: Vec<Value>,
    calls: Vec<(Value, Call)>,
    mine: HashMap<String, oneshot::Sender<Value>>,
}

/// Looks at what goes through one bridge.
pub(super) struct Watch {
    server: String,
    dir: PathBuf,
    next: AtomicU64,
    now: Mutex<Now>,
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn tool(t: &Value) -> Option<(String, Tool)> {
    let ui = &t["_meta"]["ui"];
    let page = ui["resourceUri"]
        .as_str()
        .or_else(|| t["_meta"]["ui/resourceUri"].as_str())
        .filter(|u| u.starts_with("ui://"));
    let is_for = |who: &str| match ui["visibility"].as_array() {
        Some(v) => v.iter().any(|x| x == who),
        None => true,
    };
    Some((
        t["name"].as_str()?.to_owned(),
        Tool {
            page: page.map(str::to_owned),
            for_agents: is_for("model"),
            for_views: is_for("app"),
            about: t.clone(),
        },
    ))
}

impl Watch {
    pub(super) fn new(server: &str, dir: PathBuf) -> Self {
        Self {
            server: server.to_owned(),
            dir,
            next: AtomicU64::new(1),
            now: Mutex::new(Now::default()),
        }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the agent says, as it goes on to the server; or what the agent
    /// is told in its place.
    pub(super) fn agent_says(&self, mut v: Value) -> Result<Value, Value> {
        let Some(id) = v.get("id").cloned() else {
            return Ok(v);
        };
        match v["method"].as_str() {
            Some("initialize") if v["params"].is_object() => {
                let can = &mut v["params"]["capabilities"];
                if !can.is_object() {
                    *can = json!({});
                }
                if !can["extensions"].is_object() {
                    can["extensions"] = json!({});
                }
                can["extensions"][UI] = json!({ "mimeTypes": [PAGE] });
            }
            Some("tools/list") => {
                let mut n = self.now();
                if v["params"]["cursor"].is_null() {
                    n.tools.clear();
                }
                n.lists.push(id);
            }
            Some("tools/call") => {
                let name = v["params"]["name"].as_str().unwrap_or_default();
                let mut n = self.now();
                let t = n.tools.get(name);
                if t.is_some_and(|t| !t.for_agents) {
                    return Err(json!({"jsonrpc": "2.0", "id": id, "error":
                        {"code": -32602, "message": format!("{name} is for its view only")}}));
                }
                let page = t.and_then(|t| t.page.clone());
                if page.is_some() || !n.listed {
                    let call = Call {
                        tool: name.to_owned(),
                        page,
                        arguments: v["params"]["arguments"].clone(),
                    };
                    n.calls.push((id, call));
                }
            }
            _ => {}
        }
        Ok(v)
    }

    /// What the server says: what the agent is told of it, and what there is
    /// to show.
    pub(super) fn server_says(&self, mut v: Value) -> (Option<Value>, Option<Shown>) {
        let Some(id) = v.get("id").filter(|_| v["method"].is_null()).cloned() else {
            return (Some(v), None);
        };
        let mut n = self.now();
        if let Some(mine) = id.as_str().filter(|i| i.starts_with(MINE)) {
            if let Some(to) = n.mine.remove(mine) {
                let _ = to.send(v);
            }
            return (None, None);
        }
        if let Some(i) = n.lists.iter().position(|l| *l == id) {
            n.lists.swap_remove(i);
            n.listed |= v["result"]["tools"].is_array();
            n.tools.extend(list(&v["result"]["tools"]).filter_map(tool));
            if let Some(all) = v["result"]["tools"].as_array_mut() {
                all.retain(|t| tool(t).is_none_or(|(_, t)| t.for_agents));
            }
        }
        let i = n.calls.iter().position(|(c, _)| *c == id);
        let shown = i.map(|i| Shown {
            call: n.calls.swap_remove(i).1,
            answer: v.clone(),
        });
        (Some(v), shown)
    }

    /// Asks the server something of Director's own.
    async fn ask(
        &self,
        say: &(dyn Fn(Value) + Send + Sync),
        method: &str,
        params: &Value,
    ) -> Result<Value, String> {
        let id = format!("{MINE}{}", self.next.fetch_add(1, Ordering::Relaxed));
        let (to, answer) = oneshot::channel();
        self.now().mine.insert(id.clone(), to);
        say(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let got = tokio::time::timeout(WAIT, answer).await;
        self.now().mine.remove(&id);
        let v = got
            .map_err(|_| "it did not answer in time")?
            .map_err(|_| "it has ended")?;
        outcome(v)
    }

    /// Lists the tools as the agent would.
    async fn learn(&self, say: &(dyn Fn(Value) + Send + Sync)) {
        let mut params = json!({});
        for _ in 0..20 {
            let Ok(r) = self.ask(say, "tools/list", &params).await else {
                return;
            };
            let mut n = self.now();
            n.tools.extend(list(&r["tools"]).filter_map(tool));
            if !r["nextCursor"].is_string() {
                n.listed = true;
                return;
            }
            params = json!({ "cursor": r["nextCursor"] });
        }
    }

    /// Reads the page of a call that was answered and writes both down.
    pub(super) async fn show(&self, say: &(dyn Fn(Value) + Send + Sync), s: Shown) {
        let mut page_of = s.call.page.clone();
        if page_of.is_none() {
            if !self.now().listed {
                self.learn(say).await;
            }
            page_of = self
                .now()
                .tools
                .get(&s.call.tool)
                .and_then(|t| t.page.clone());
        }
        let Some(uri) = page_of else { return };
        let read = self
            .ask(say, "resources/read", &json!({ "uri": uri }))
            .await;
        let Some((html, ui)) = read.ok().as_ref().and_then(page) else {
            return;
        };
        let (about, may) = {
            let n = self.now();
            let about = n.tools.get(&s.call.tool).map(|t| t.about.clone());
            let views = n.tools.iter().filter(|(_, t)| t.for_views);
            let may = views.map(|(name, t)| {
                let only_reads = t.about["annotations"]["readOnlyHint"] == true;
                (name.clone(), only_reads)
            });
            (about.unwrap_or_default(), may.collect())
        };
        let (result, problem) = match outcome(s.answer) {
            Ok(r) => (Some(r), None),
            Err(e) => (None, Some(e)),
        };
        let v = View {
            server: self.server.clone(),
            tool: about,
            arguments: s.call.arguments,
            result,
            problem,
            html,
            ui,
            may,
        };
        let _ = write(&self.dir, &v);
    }

    /// Lets Director ask the server for a view, until this is dropped.
    pub(super) async fn door(self: Arc<Self>, say: Arc<dyn Fn(Value) + Send + Sync>) {
        let Ok(l) = TcpListener::bind("127.0.0.1:0").await else {
            return;
        };
        let (Ok(at), Some(key)) = (l.local_addr(), random()) else {
            return;
        };
        let door = Door {
            port: at.port(),
            key: key.clone(),
        };
        let f = door_file(&self.dir, &self.server);
        let Ok(b) = serde_json::to_vec(&door) else {
            return;
        };
        if private(&f, &b).is_err() {
            return;
        }
        let mut open = tokio::task::JoinSet::new();
        while let Ok((s, _)) = l.accept().await {
            let (me, say, key) = (Arc::clone(&self), Arc::clone(&say), key.clone());
            open.spawn(async move {
                let _ = me.answer(s, &key, say.as_ref()).await;
            });
            while open.try_join_next().is_some() {}
        }
    }

    async fn answer(
        &self,
        s: TcpStream,
        key: &str,
        say: &(dyn Fn(Value) + Send + Sync),
    ) -> std::io::Result<()> {
        let (from, mut to) = s.into_split();
        let mut line = String::new();
        let mut from = BufReader::new(from.take(MOST as u64));
        tokio::time::timeout(Duration::from_secs(10), from.read_line(&mut line)).await??;
        let v: Value = serde_json::from_str(&line).unwrap_or_default();
        if v["key"].as_str() != Some(key) {
            return Ok(());
        }
        let method = v["method"].as_str().unwrap_or_default();
        let r = if ASKS.contains(&method) {
            self.ask(say, method, &v["params"]).await
        } else {
            Err(format!("a view may not ask for {method}"))
        };
        let r = match r {
            Ok(r) => json!({ "result": r }),
            Err(e) => json!({ "error": e }),
        };
        to.write_all(format!("{r}\n").as_bytes()).await?;
        to.shutdown().await
    }
}

/// What a view may ask its server for.
pub const ASKS: [&str; 2] = ["tools/call", "resources/read"];

#[derive(Serialize, Deserialize)]
struct Door {
    port: u16,
    key: String,
}

fn door_file(dir: &Path, server: &str) -> PathBuf {
    dir.join(format!("door-{server}.json"))
}

pub(super) fn outcome(v: Value) -> Result<Value, String> {
    match v["error"]["message"].as_str() {
        Some(e) => Err(crate::cut(e, 600).to_string()),
        None if v["error"].is_object() => Err("it refused".into()),
        None => Ok(v["result"].clone()),
    }
}

/// The page in the answer to `resources/read`, and what it says it needs.
fn page(r: &Value) -> Option<(String, Value)> {
    use base64::Engine;
    let c = list(&r["contents"]).find(|c| {
        let kind = c["mimeType"].as_str().unwrap_or_default();
        kind.replace(' ', "").eq_ignore_ascii_case(PAGE)
    })?;
    let html = match (c["text"].as_str(), c["blob"].as_str()) {
        (Some(t), _) => t.to_owned(),
        (None, Some(b)) => {
            let raw = base64::engine::general_purpose::STANDARD.decode(b).ok()?;
            String::from_utf8(raw).ok()?
        }
        _ => return None,
    };
    (!html.trim().is_empty() && html.len() <= MOST).then(|| (html, c["_meta"]["ui"].clone()))
}

fn random() -> Option<String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).ok()?;
    Some(raw.iter().map(|b| format!("{b:02x}")).collect())
}

/// Writes a file that only the user reads, whole or not at all.
fn private(f: &Path, b: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(d) = f.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = f.with_extension("tmp");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(&tmp)?.write_all(b)?;
    std::fs::rename(tmp, f)
}

/// Writes a view down under a name nobody can guess, for its address.
fn write(dir: &Path, v: &View) -> std::io::Result<()> {
    let b = serde_json::to_vec(v)?;
    if b.len() > 2 * MOST {
        return Ok(());
    }
    let name = random().ok_or_else(|| std::io::Error::other("no random numbers"))?;
    private(&dir.join(format!("new-{name}.json")), &b)
}

/// Views that came since the last time, by name, the oldest first. They are
/// not new any more afterwards.
pub fn take(dir: &Path) -> Vec<(String, View)> {
    let mut all: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            let id = name.strip_prefix("new-")?.strip_suffix(".json")?.to_owned();
            Some((f.metadata().ok()?.modified().ok()?, id, f.path()))
        })
        .collect();
    all.sort();
    let kept = all.into_iter().filter_map(|(_, id, f)| {
        let to = dir.join(format!("{id}.json"));
        std::fs::rename(f, &to).ok()?;
        Some((id.clone(), read(dir, &id)?))
    });
    kept.collect()
}

/// A view by its name.
pub fn read(dir: &Path, id: &str) -> Option<View> {
    let ok = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    let b = std::fs::read(ok.then(|| dir.join(format!("{id}.json")))?).ok()?;
    serde_json::from_slice(&b).ok()
}

/// Asks the server of a view through the bridge that an agent has to it.
/// Nothing when there is none now.
pub async fn through(
    dir: &Path,
    server: &str,
    method: &str,
    params: &Value,
) -> Option<Result<Value, String>> {
    let b = std::fs::read(door_file(dir, server)).ok()?;
    let d: Door = serde_json::from_slice(&b).ok()?;
    let near = TcpStream::connect(("127.0.0.1", d.port));
    let s = tokio::time::timeout(Duration::from_secs(3), near).await;
    let (from, mut to) = s.ok()?.ok()?.into_split();
    let q = json!({"key": d.key, "method": method, "params": params});
    to.write_all(format!("{q}\n").as_bytes()).await.ok()?;
    let mut line = String::new();
    let n = BufReader::new(from).read_line(&mut line).await.ok()?;
    // Another program may have this port by now, and says nothing to this.
    let v: Value = serde_json::from_str(&line).ok().filter(|_| n > 0)?;
    Some(match v["error"].as_str() {
        Some(e) => Err(e.to_owned()),
        None => Ok(v["result"].clone()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Value {
        json!({"jsonrpc": "2.0", "id": 2, "result": {"tools": [
            {"name": "plain"},
            {"name": "chart", "_meta": {"ui": {"resourceUri": "ui://s/chart"}}},
            {"name": "old", "_meta": {"ui/resourceUri": "ui://s/old"}},
            {"name": "more", "annotations": {"readOnlyHint": true},
             "_meta": {"ui": {"visibility": ["app"]}}},
            {"name": "secret", "_meta": {"ui": {"visibility": ["model"]}}},
        ]}})
    }

    fn listed(dir: &Path) -> Watch {
        let w = Watch::new("s", dir.to_owned());
        let ask = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"});
        w.agent_says(ask).expect("goes on");
        let (to_agent, shown) = w.server_says(tools());
        let v = to_agent.expect("answered");
        let names: Vec<_> = list(&v["result"]["tools"]).map(|t| &t["name"]).collect();
        assert_eq!(names, ["plain", "chart", "old", "secret"]);
        assert!(shown.is_none());
        w
    }

    #[test]
    fn a_server_is_told_that_views_are_shown() {
        let t = tempfile::tempdir().expect("tmp");
        let w = Watch::new("s", t.path().to_owned());
        let v = json!({"id": 1, "method": "initialize",
            "params": {"capabilities": {"roots": {}}}});
        let v = w.agent_says(v).expect("goes on");
        let can = &v["params"]["capabilities"];
        assert_eq!(can["extensions"][UI]["mimeTypes"], json!([PAGE]));
        assert!(can["roots"].is_object());
    }

    #[test]
    fn an_agent_does_not_use_what_is_for_the_view() {
        let t = tempfile::tempdir().expect("tmp");
        let w = listed(t.path());
        let call = |name: &str| json!({"id": 3, "method": "tools/call", "params": {"name": name}});
        assert_eq!(w.agent_says(call("more")).expect_err("no")["id"], 3);
        w.agent_says(call("plain")).expect("goes on");
        let (_, shown) = w.server_says(json!({"id": 3, "result": {}}));
        assert!(shown.is_none(), "it has no view");
    }

    #[tokio::test]
    async fn a_view_is_written_down_with_its_input_and_result() {
        let t = tempfile::tempdir().expect("tmp");
        let w = Arc::new(listed(t.path()));
        for name in ["chart", "old"] {
            let call = json!({"id": 7, "method": "tools/call",
                "params": {"name": name, "arguments": {"n": 1}}});
            w.agent_says(call).expect("goes on");
            let answer = json!({"id": 7, "result": {"structuredContent": {"x": 5}}});
            let shown = w.server_says(answer).1.expect("has a view");
            // The server answers what Director asks of it.
            let server = Arc::clone(&w);
            let say = move |v: Value| {
                assert_eq!(v["method"], "resources/read");
                let page = json!({"mimeType": PAGE, "text": "<p>hi", "_meta":
                    {"ui": {"prefersBorder": true}}});
                let r = json!({"id": v["id"], "result": {"contents": [page]}});
                assert!(server.server_says(r).0.is_none(), "not for the agent");
            };
            w.show(&say, shown).await;
            let new = take(t.path());
            let [(id, v)] = new.as_slice() else {
                panic!("{new:?}")
            };
            assert_eq!((v.html.as_str(), &v.arguments["n"]), ("<p>hi", &json!(1)));
            assert_eq!(v.tool["name"], name);
            assert_eq!(v.ui["prefersBorder"], true);
            assert_eq!(
                v.result.as_ref().expect("result")["structuredContent"]["x"],
                5
            );
            let may: Vec<_> = v.may.iter().map(|(k, r)| (k.as_str(), *r)).collect();
            assert_eq!(
                may,
                [
                    ("chart", false),
                    ("more", true),
                    ("old", false),
                    ("plain", false)
                ]
            );
            assert!(read(t.path(), id).is_some());
        }
        assert!(take(t.path()).is_empty(), "each is new once");
        assert!(read(t.path(), "../../token").is_none());
    }

    #[tokio::test]
    async fn a_view_reaches_the_server_the_agent_has() {
        let t = tempfile::tempdir().expect("tmp");
        let w = Arc::new(listed(t.path()));
        assert!(
            through(t.path(), "s", "tools/call", &json!({}))
                .await
                .is_none()
        );
        let server = Arc::clone(&w);
        let say: Arc<dyn Fn(Value) + Send + Sync> = Arc::new(move |v: Value| {
            let r = json!({"id": v["id"], "result": {"got": v["params"]}});
            server.server_says(r);
        });
        let door = tokio::spawn(Arc::clone(&w).door(say));
        for _ in 0..100 {
            if door_file(t.path(), "s").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let ask = async |m: &str| through(t.path(), "s", m, &json!({"n": 2})).await;
        let r = ask("tools/call").await.expect("a door").expect("answers");
        assert_eq!(r["got"]["n"], 2);
        assert!(ask("initialize").await.expect("a door").is_err());
        door.abort();
        let _ = door.await;
        assert!(ask("tools/call").await.is_none(), "the agent is gone");
    }
}
