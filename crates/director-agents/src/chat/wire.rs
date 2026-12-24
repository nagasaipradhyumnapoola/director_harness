//! JSON-RPC 2.0 over the pipes of an agent, both ways at once.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

/// Of a call whose answer cannot come any more.
const GONE: i64 = 0;
pub(super) const METHOD_NOT_FOUND: i64 = -32601;
pub(super) const INVALID_PARAMS: i64 = -32602;

/// The names of a form's questions as they were asked, among its `params`:
/// a [`Value`] sorts them.
pub(super) const IN_ORDER: &str = "_inOrder";

#[derive(Default)]
struct Names(Vec<String>);

impl<'de> Deserialize<'de> for Names {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Keys;
        impl<'de> Visitor<'de> for Keys {
            type Value = Names;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("the questions of a form")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> Result<Names, A::Error> {
                let mut names = Vec::new();
                while let Some((name, IgnoredAny)) = m.next_entry()? {
                    names.push(name);
                }
                Ok(Names(names))
            }
        }
        d.deserialize_map(Keys)
    }
}

fn in_order(line: &str) -> Vec<String> {
    #[derive(Deserialize)]
    struct Call {
        params: Params,
    }
    #[derive(Deserialize)]
    struct Params {
        #[serde(rename = "requestedSchema")]
        schema: Schema,
    }
    #[derive(Deserialize)]
    struct Schema {
        properties: Names,
    }
    serde_json::from_str::<Call>(line)
        .map(|c| c.params.schema.properties.0)
        .unwrap_or_default()
}

/// Why a call failed.
#[derive(Debug, Clone)]
pub(super) struct Fault {
    pub code: i64,
    pub message: String,
}

impl Fault {
    pub fn gone() -> Self {
        Self {
            code: GONE,
            message: "its program ended".into(),
        }
    }

    pub const fn is_gone(&self) -> bool {
        self.code == GONE
    }
}

/// What the agent says without being asked. Called in the order it came, and
/// before the answer to a call that came after it.
pub(super) trait Ear: Send + Sync + 'static {
    fn told(&self, method: &str, params: &Value);
    fn asked(&self, peer: &Peer, id: Value, method: &str, params: &Value);
}

type Waiting = HashMap<u64, oneshot::Sender<Result<Value, Fault>>>;

#[derive(Clone)]
pub(super) struct Peer {
    out: mpsc::UnboundedSender<Value>,
    /// Calls without an answer yet; `None` once no answer can come.
    waiting: Arc<Mutex<Option<Waiting>>>,
    next: Arc<AtomicU64>,
}

impl Peer {
    pub fn new<R, W>(reader: R, mut writer: W, ear: impl Ear) -> Self
    where
        R: AsyncRead + Unpin + Send + 'static,
        W: AsyncWrite + Unpin + Send + 'static,
    {
        let (out, mut lines) = mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            while let Some(v) = lines.recv().await {
                let line = format!("{v}\n");
                if writer.write_all(line.as_bytes()).await.is_err() || writer.flush().await.is_err()
                {
                    break;
                }
            }
        });
        let peer = Self {
            out,
            waiting: Arc::new(Mutex::new(Some(Waiting::new()))),
            next: Arc::new(AtomicU64::new(1)),
        };
        // It holds no sender of its own, or the pipe would never be closed.
        let (weak, waiting) = (peer.out.downgrade(), Arc::clone(&peer.waiting));
        let next = Arc::clone(&peer.next);
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                // Some write a log to the same pipe.
                let Ok(mut m) = serde_json::from_str::<Value>(&l) else {
                    continue;
                };
                if m["method"] == "elicitation/create" && m["params"].is_object() {
                    m["params"][IN_ORDER] = json!(in_order(&l));
                }
                let Some(out) = weak.upgrade() else { break };
                let peer = Self {
                    out,
                    waiting: Arc::clone(&waiting),
                    next: Arc::clone(&next),
                };
                peer.heard(&m, &ear);
            }
            close(&waiting);
        });
        peer
    }

    fn heard(&self, m: &Value, ear: &impl Ear) {
        match (m["method"].as_str(), m.get("id")) {
            (Some(method), None) => ear.told(method, &m["params"]),
            (Some(method), Some(id)) => ear.asked(self, id.clone(), method, &m["params"]),
            (None, Some(id)) => {
                let its = id.as_u64().and_then(|id| {
                    let mut w = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
                    w.as_mut()?.remove(&id)
                });
                let Some(its) = its else { return };
                let _ = its.send(match m.get("error") {
                    Some(e) => Err(Fault {
                        code: e["code"].as_i64().unwrap_or(-32603),
                        message: said(e),
                    }),
                    None => Ok(m["result"].clone()),
                });
            }
            (None, None) => {}
        }
    }

    pub async fn call(&self, method: &str, params: Value) -> Result<Value, Fault> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        match self
            .waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
        {
            Some(w) => w.insert(id, tx),
            None => return Err(Fault::gone()),
        };
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        rx.await.unwrap_or_else(|_| Err(Fault::gone()))
    }

    pub fn tell(&self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn answer(&self, id: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn refuse(&self, id: &Value, code: i64, message: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }

    fn send(&self, v: Value) {
        let _ = self.out.send(v);
    }

    /// Whether no call can be answered any more.
    pub fn is_closed(&self) -> bool {
        let w = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        w.is_none()
    }

    /// Ends every call that waits. A program that ended can leave the pipe
    /// open in one that it started.
    pub fn close(&self) {
        close(&self.waiting);
    }
}

fn close(waiting: &Mutex<Option<Waiting>>) {
    waiting
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
}

/// The words of an error. Some put what matters into its data.
fn said(e: &Value) -> String {
    let m = e["message"].as_str().unwrap_or("it gave no reason");
    let d = e["data"]
        .as_str()
        .or_else(|| e["data"]["details"].as_str())
        .or_else(|| e["data"]["message"].as_str());
    match d {
        Some(d) if !m.contains(d) => format!("{m}: {}", super::cut(d, 500)),
        _ => super::cut(m, 1000).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_questions_of_a_form_keep_their_order() {
        struct Hears(mpsc::UnboundedSender<Value>);
        impl Ear for Hears {
            fn told(&self, _: &str, _: &Value) {}
            fn asked(&self, _: &Peer, _: Value, _: &str, params: &Value) {
                let _ = self.0.send(params.clone());
            }
        }
        let (tx, mut rx) = mpsc::unbounded_channel();
        let line = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"elicitation/create","params":{"mode":"form","message":"?","#,
            r#""requestedSchema":{"type":"object","properties":{"who":{"type":"string"},"#,
            r#""rate":{"type":"number","title":"Rate"},"also":{"type":"boolean"}}}}}"#,
            "\n"
        );
        let _peer = Peer::new(line.as_bytes(), tokio::io::sink(), Hears(tx));
        let p = rx.recv().await.expect("a question");
        let ask = super::super::talk::question(1, &p).expect("a form");
        let names: Vec<_> = ask.fields.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["who", "rate", "also"]);
    }
}
