//! A worker on another machine (spec §52, §155; ADR-033).
//!
//! The machine gets the project's files and the work item, and nothing
//! else: no model key and no connection of its own. What its worker needs
//! from outside, a model's answer or the message bus, it asks for over the
//! connection that started it ([`serve`] there, [`Places`] here). So this
//! side counts the model calls, and [`crate::bus::WorkerBus`] decides about
//! every message, as for a worker here.
//!
//! What comes back is untrusted: each object is checked against its id,
//! paths are checked when they are written, and "verified" only means the
//! work may be integrated, where the checks run again on this machine.
//!
//! When the connection ends, so does the worker, and its folder is removed.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use octopus_contracts::{ToolSpec, Usage};
use octopus_core::{RunConfig, context::HostTools};
use octopus_providers::{ModelProvider, ModelRequest, ModelResponse, ProviderError};
use octopus_tools::{SecretEnv, Workspace};
use octopus_vcs::{Checkpoint, CheckpointKind, ObjectId, Vcs};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::oneshot,
};
use tokio_util::{sync::CancellationToken, task::AbortOnDropHandle};

use crate::{
    board::{Board, Item},
    who::{Hands, Who},
    worker::{Executor, Job, NativeExecutor, Outcome},
};

/// The first thing a worker says. A login shell may print something before
/// it, which is skipped. The number changes when the protocol does.
const GREETING: &[u8] = b"\0octopus-worker 1\n";
/// How much may come before the greeting.
const MAX_NOISE: usize = 64 * 1024;
/// The largest message or file on the wire.
const MAX_FRAME: usize = 256 << 20;
/// The most a machine may send back for one work item.
const MAX_RETURNED: usize = 2 << 30;
const PING: Duration = Duration::from_secs(20);
/// Nothing at all for this long means the other side is gone.
const SILENCE: Duration = Duration::from_secs(120);
/// How long a machine that failed is tried last.
const RESTING: Duration = Duration::from_secs(120);

const MESSAGE: u8 = 0;
const OBJECT: u8 = 1;

type Reader = Box<dyn AsyncRead + Send + Unpin>;
type Writer = Arc<tokio::sync::Mutex<Box<dyn AsyncWrite + Send + Unpin>>>;

#[derive(Serialize, Deserialize)]
struct Start {
    project: String,
    key: String,
    version: ObjectId,
    item: Item,
    worker: String,
    max_calls: u32,
    max_minutes: u64,
    deny_commands: Vec<String>,
    model: String,
    tools: Vec<ToolSpec>,
    /// The files come from a system without an executable bit.
    no_exec_bit: bool,
    /// For the checks there: only what the user lets leave this computer.
    #[serde(default)]
    secrets: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum ToWorker {
    Start(Box<Start>),
    /// Every file was sent.
    Go,
    Ping,
    Model {
        id: u64,
        answer: Result<ModelResponse, ProviderError>,
    },
    Tool {
        id: u64,
        text: String,
        error: bool,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum FromWorker {
    Pong,
    Model {
        id: u64,
        request: ModelRequest,
    },
    Tool {
        id: u64,
        name: String,
        args: Value,
    },
    /// The end. The files of `version` were sent before.
    Done {
        outcome: Outcome,
        version: Option<ObjectId>,
    },
}

fn bad(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

async fn write(w: &Writer, kind: u8, parts: &[&[u8]]) -> io::Result<()> {
    let len: usize = parts.iter().map(|p| p.len()).sum();
    if len > MAX_FRAME {
        return Err(bad("a file is too large to send"));
    }
    let len = u32::try_from(len).map_err(|e| bad(e.to_string()))?;
    let mut w = w.lock().await;
    w.write_all(&[kind]).await?;
    w.write_all(&len.to_be_bytes()).await?;
    for p in parts {
        w.write_all(p).await?;
    }
    w.flush().await
}

async fn say(w: &Writer, m: &impl Serialize) -> io::Result<()> {
    write(w, MESSAGE, &[&serde_json::to_vec(m)?]).await
}

/// Sends `ids` from `vcs`.
async fn send_objects(w: &Writer, vcs: &Vcs, ids: &[ObjectId]) -> io::Result<()> {
    for id in ids {
        let raw = vcs.store().raw(id).map_err(|e| bad(e.to_string()))?;
        write(w, OBJECT, &[id.to_hex().as_bytes(), &raw]).await?;
    }
    Ok(())
}

/// Exactly `n` bytes. Memory grows with what arrives, not with what was
/// announced, and only silence ends the wait, not a slow line.
async fn exactly(r: &mut (impl AsyncRead + Unpin), n: usize) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; n.min(64 * 1024)];
    while out.len() < n {
        let want = (n - out.len()).min(buf.len());
        let got = tokio::time::timeout(SILENCE, r.read(&mut buf[..want]))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        if got == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        out.extend_from_slice(&buf[..got]);
    }
    Ok(out)
}

enum Frame<M> {
    Message(M),
    Object(ObjectId, Vec<u8>),
}

async fn read<M: DeserializeOwned>(r: &mut (impl AsyncRead + Unpin)) -> io::Result<Frame<M>> {
    let head = exactly(r, 5).await?;
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_FRAME {
        return Err(bad("a message is too large"));
    }
    let mut body = exactly(r, len).await?;
    match head[0] {
        MESSAGE => Ok(Frame::Message(serde_json::from_slice(&body)?)),
        OBJECT if len >= 64 => {
            let raw = body.split_off(64);
            let id = std::str::from_utf8(&body)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| bad("not an object id"))?;
            Ok(Frame::Object(id, raw))
        }
        _ => Err(bad("an unknown kind of message")),
    }
}

/// What version `id` of `vcs` needs, itself included.
fn needs(vcs: &Vcs, id: &ObjectId) -> Result<Vec<ObjectId>, String> {
    let c = vcs.closure(&[*id]).map_err(|e| e.to_string())?;
    Ok(c.objects.into_iter().chain(c.versions).collect())
}

fn checkpoint(vcs: &Vcs, dir: &Path, kind: CheckpointKind) -> Result<ObjectId, String> {
    let ws = Workspace::new(dir).map_err(|e| e.to_string())?;
    let mut cp = Checkpoint::new(kind, "A worker's files");
    cp.created_by = "octopus".into();
    let p = vcs.checkpoint(&ws, cp).map_err(|e| e.to_string())?;
    Ok(p.id)
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
}

// ---- The machine's side ----

type Waiting<T> = Arc<Mutex<HashMap<u64, oneshot::Sender<T>>>>;

/// The way back to the Octopus that started this worker.
struct Line {
    out: Writer,
    next: std::sync::atomic::AtomicU64,
    models: Waiting<Result<ModelResponse, ProviderError>>,
    tools: Waiting<(String, bool)>,
    gone: CancellationToken,
}

impl Line {
    async fn ask<T>(&self, waiting: &Waiting<T>, m: impl FnOnce(u64) -> FromWorker) -> Option<T> {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        waiting.lock().ok()?.insert(id, tx);
        say(&self.out, &m(id)).await.ok()?;
        tokio::select! {
            v = rx => v.ok(),
            () = self.gone.cancelled() => None,
        }
    }
}

struct FarModel {
    line: Arc<Line>,
    name: String,
}

#[octopus_providers::async_trait]
impl ModelProvider for FarModel {
    fn model_ref(&self) -> &str {
        &self.name
    }

    async fn complete(&self, req: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        let request = req.clone();
        self.line
            .ask(&self.line.models, |id| FromWorker::Model { id, request })
            .await
            .unwrap_or_else(|| Err(ProviderError::Http("the connection was lost".into())))
    }
}

struct FarTools {
    line: Arc<Line>,
    specs: Vec<ToolSpec>,
}

impl std::fmt::Debug for FarTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FarTools").finish_non_exhaustive()
    }
}

#[octopus_providers::async_trait]
impl HostTools for FarTools {
    fn specs(&self) -> Vec<ToolSpec> {
        self.specs.clone()
    }

    async fn call(&self, name: &str, args: &Value) -> (String, bool) {
        let (name, args) = (name.to_owned(), args.clone());
        self.line
            .ask(&self.line.tools, |id| FromWorker::Tool { id, name, args })
            .await
            .unwrap_or_else(|| ("the connection was lost".into(), true))
    }
}

/// The worker's folder, removed whatever way it ends.
struct Scratch(PathBuf);

impl Scratch {
    /// A new folder in `base` that only its owner can read. Folders of
    /// workers that had no chance to remove theirs go.
    fn new(base: &Path) -> io::Result<Self> {
        const OLD: Duration = Duration::from_secs(48 * 3600);
        let mut b = std::fs::DirBuilder::new();
        b.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(base)?;
        for e in std::fs::read_dir(base)?.flatten() {
            let age = e
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok());
            if age.is_some_and(|a| a > OLD) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        b.recursive(false);
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|e| bad(e.to_string()))?;
        let dir = base.join(format!("{:016x}", u64::from_ne_bytes(random)));
        b.create(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Gives scripts back the permission to run that a Windows machine could
/// not record: those that name their interpreter in the first line.
#[cfg(unix)]
fn scripts_run(dir: &Path) -> io::Result<()> {
    use std::{io::Read as _, os::unix::fs::PermissionsExt as _};
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let t = e.file_type()?;
        if t.is_dir() {
            scripts_run(&e.path())?;
        } else if t.is_file() {
            let mut two = [0u8; 2];
            let script = std::fs::File::open(e.path())?
                .read_exact(&mut two)
                .is_ok_and(|()| &two == b"#!");
            if script {
                let mut p = e.metadata()?.permissions();
                p.set_mode(p.mode() | 0o755);
                std::fs::set_permissions(e.path(), p)?;
            }
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn scripts_run(_: &Path) -> io::Result<()> {
    Ok(())
}

/// Does one work item for the Octopus at the other end of `reader` and
/// `writer`, in a folder of its own under `base`.
pub async fn serve(
    base: &Path,
    mut reader: impl AsyncRead + Send + Unpin + 'static,
    writer: impl AsyncWrite + Send + Unpin + 'static,
) -> Result<(), String> {
    let text = |e: io::Error| e.to_string();
    let out: Writer = Arc::new(tokio::sync::Mutex::new(Box::new(writer)));
    {
        let mut w = out.lock().await;
        w.write_all(GREETING).await.map_err(text)?;
        w.flush().await.map_err(text)?;
    }
    let start = loop {
        match read(&mut reader).await.map_err(text)? {
            Frame::Message(ToWorker::Ping) => say(&out, &FromWorker::Pong).await.map_err(text)?,
            Frame::Message(ToWorker::Start(s)) => break s,
            _ => return Err("expected the work".into()),
        }
    };
    let scratch = Scratch::new(base).map_err(text)?;
    let vcs = Vcs::join(&scratch.0.join("versions"), &start.project, &start.key)
        .map_err(|e| e.to_string())?;
    loop {
        match read(&mut reader).await.map_err(text)? {
            Frame::Object(id, raw) => vcs.store().put_raw(&id, &raw).map_err(|e| e.to_string())?,
            Frame::Message(ToWorker::Ping) => say(&out, &FromWorker::Pong).await.map_err(text)?,
            Frame::Message(ToWorker::Go) => break,
            Frame::Message(_) => return Err("unexpected message".into()),
        }
    }
    let copy = scratch.0.join("copy");
    std::fs::create_dir(&copy).map_err(text)?;
    let line = Arc::new(Line {
        out: out.clone(),
        next: 0.into(),
        models: Waiting::default(),
        tools: Waiting::default(),
        gone: CancellationToken::new(),
    });
    let answers = {
        let line = line.clone();
        AbortOnDropHandle::new(tokio::spawn(async move {
            loop {
                match read(&mut reader).await {
                    Ok(Frame::Message(ToWorker::Ping)) => {
                        if say(&line.out, &FromWorker::Pong).await.is_err() {
                            break;
                        }
                    }
                    Ok(Frame::Message(ToWorker::Model { id, answer })) => {
                        let w = line.models.lock().ok().and_then(|mut w| w.remove(&id));
                        if let Some(w) = w {
                            let _ = w.send(answer);
                        }
                    }
                    Ok(Frame::Message(ToWorker::Tool { id, text, error })) => {
                        let w = line.tools.lock().ok().and_then(|mut w| w.remove(&id));
                        w.map(|w| w.send((text, error)));
                    }
                    Ok(_) | Err(_) => break,
                }
            }
            line.gone.cancel();
        }))
    };
    let work = async {
        let (v, dir, no_exec_bit) = (start.version, copy.clone(), start.no_exec_bit);
        let vcs = blocking(move || {
            vcs.adopt(&v).map_err(|e| e.to_string())?;
            let ws = Workspace::new(&dir).map_err(|e| e.to_string())?;
            vcs.start_from(&ws, &v).map_err(|e| e.to_string())?;
            if no_exec_bit {
                scripts_run(&dir).map_err(|e| e.to_string())?;
            }
            Ok(vcs)
        })
        .await?;
        let job = Job {
            item: start.item,
            worker: start.worker,
            workspace: copy.clone(),
            repo: None,
            state_dir: scratch.0.join("state"),
            bus: Arc::new(FarTools {
                line: line.clone(),
                specs: start.tools,
            }),
            max_calls: start.max_calls,
            max_minutes: start.max_minutes,
            deny_commands: start.deny_commands,
            who: None,
        };
        let exec = NativeExecutor {
            provider: Arc::new(FarModel {
                line: line.clone(),
                name: start.model,
            }),
            secrets: SecretEnv::new(start.secrets)?,
        };
        let outcome = exec.run(job, line.gone.clone()).await;
        let (mut version, sent) = (None, start.version);
        if outcome.verified || outcome.unchecked {
            let (vcs, new, v) = blocking(move || {
                let had: HashSet<ObjectId> = needs(&vcs, &sent)?.into_iter().collect();
                let v = checkpoint(&vcs, &copy, CheckpointKind::Verified)?;
                let mut new = needs(&vcs, &v)?;
                new.retain(|id| !had.contains(id));
                Ok((vcs, new, v))
            })
            .await?;
            send_objects(&out, &vcs, &new).await.map_err(text)?;
            version = Some(v);
        }
        say(&out, &FromWorker::Done { outcome, version })
            .await
            .map_err(text)
    };
    let gone = async {
        line.gone.cancelled().await;
        // The run ends by itself first, with the commands it started.
        tokio::time::sleep(Duration::from_secs(10)).await;
    };
    let r = tokio::select! {
        r = work => r,
        () = gone => Err("the connection was lost".into()),
    };
    drop(answers);
    r
}

// ---- This side ----

/// A started `octopus worker`.
pub struct Connection {
    pub reader: Reader,
    pub writer: Box<dyn AsyncWrite + Send + Unpin>,
    /// The end of what it, or what should have started it, said about a
    /// failure.
    pub said: Arc<Mutex<String>>,
    /// Ends the connection when dropped.
    pub keep: Box<dyn Send + Sync>,
}

impl Connection {
    /// From a child with all three streams piped and `kill_on_drop` set.
    pub fn of(mut child: tokio::process::Child) -> Result<Self, String> {
        let (Some(i), Some(o), Some(mut e)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err("the connection has no streams".into());
        };
        let said = Arc::new(Mutex::new(String::new()));
        let keep = said.clone();
        tokio::spawn(async move {
            let mut buf = [0u8; 1024];
            // Read to its end: a full pipe would stop the other side.
            while let Ok(n @ 1..) = e.read(&mut buf).await {
                if let Ok(mut s) = keep.lock() {
                    s.push_str(&String::from_utf8_lossy(&buf[..n]));
                    let cut = s.len().saturating_sub(600);
                    let cut = (cut..=s.len()).find(|i| s.is_char_boundary(*i));
                    s.drain(..cut.unwrap_or(0));
                }
            }
        });
        Ok(Self {
            reader: Box::new(o),
            writer: Box::new(i),
            said,
            keep: Box::new(child),
        })
    }
}

/// A machine that can run workers.
#[octopus_providers::async_trait]
pub trait Machine: Send + Sync {
    /// Starts [`serve`] there. An error is why this machine cannot take
    /// work now.
    async fn connect(&self) -> Result<Connection, String>;
}

/// Why a machine returned no outcome.
#[derive(Debug)]
pub enum Failed {
    /// The work did not start: another place may take it.
    NotStarted(String),
    /// It was lost on the way.
    Lost(String),
}

async fn greeted(r: &mut Reader) -> io::Result<()> {
    let mut seen = Vec::new();
    while !seen.ends_with(GREETING) {
        if seen.len() > MAX_NOISE {
            return Err(bad("it does not answer as Octopus"));
        }
        seen.extend(exactly(r, 1).await?);
    }
    Ok(())
}

/// What a machine is told about a failed model call: enough to decide about
/// trying again. The provider's own words can quote an account or part of a
/// key, and stay here.
fn tell(e: &ProviderError) -> ProviderError {
    match e {
        ProviderError::Status { status, .. } => ProviderError::Status {
            status: *status,
            body: "the reason is on the computer that made the call".into(),
        },
        _ => ProviderError::Http("the model could not be called".into()),
    }
}

/// Runs `job` on the machine behind `c`: its files go there, its questions
/// are answered here, and verified work replaces the files in
/// `job.workspace`.
pub async fn drive(
    job: &Job,
    provider: &dyn ModelProvider,
    mut c: Connection,
    secrets: &SecretEnv,
) -> Result<Outcome, Failed> {
    if let Err(e) = greeted(&mut c.reader).await {
        // What went wrong there arrives on the other stream.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let said = c.said.lock().map(|s| s.trim().to_owned());
        return Err(Failed::NotStarted(match said {
            Ok(s) if !s.is_empty() => s,
            _ => e.to_string(),
        }));
    }
    let lost = |e: io::Error| Failed::Lost(format!("the connection was lost: {e}"));
    let out: Writer = Arc::new(tokio::sync::Mutex::new(c.writer));

    let _pings = {
        let out = out.clone();
        AbortOnDropHandle::new(tokio::spawn(async move {
            loop {
                tokio::time::sleep(PING).await;
                if say(&out, &ToWorker::Ping).await.is_err() {
                    break;
                }
            }
        }))
    };

    // A store of its own, with its own key: the machine learns nothing of
    // the project's history, and what it sends cannot get into it.
    let (dir, copy) = (job.state_dir.join("wire"), job.workspace.clone());
    let (vcs, version, objects) = blocking(move || {
        let vcs = Vcs::init(&dir).map_err(|e| e.to_string())?;
        let v = checkpoint(&vcs, &copy, CheckpointKind::Baseline)?;
        let o = needs(&vcs, &v)?;
        Ok((vcs, v, o))
    })
    .await
    .map_err(Failed::Lost)?;
    let (project, key) = vcs.identity().map_err(|e| Failed::Lost(e.to_string()))?;
    let start = Start {
        project,
        key,
        version,
        item: job.item.clone(),
        worker: job.worker.clone(),
        max_calls: job.max_calls,
        max_minutes: job.max_minutes,
        deny_commands: job.deny_commands.clone(),
        model: provider.model_ref().to_owned(),
        tools: job.bus.specs(),
        no_exec_bit: cfg!(windows),
        secrets: secrets.vars().to_vec(),
    };
    say(&out, &ToWorker::Start(Box::new(start)))
        .await
        .map_err(lost)?;
    send_objects(&out, &vcs, &objects).await.map_err(lost)?;
    say(&out, &ToWorker::Go).await.map_err(lost)?;

    let vcs = Arc::new(vcs);
    let mut usage = Usage::default();
    let mut returned = 0usize;
    let mut trouble = None;
    let (mut outcome, version) = loop {
        match read(&mut c.reader).await.map_err(lost)? {
            Frame::Message(FromWorker::Pong) => {}
            Frame::Message(FromWorker::Model { id, mut request }) => {
                // Counted here: the machine's own count is only its word.
                let answer = if usage.model_calls >= job.max_calls {
                    Err(ProviderError::Http("the worker's calls are used up".into()))
                } else {
                    usage.model_calls += 1;
                    request.max_output_tokens = request
                        .max_output_tokens
                        .min(RunConfig::default().max_output_tokens);
                    provider.complete(&request).await
                };
                let answer = answer.map_err(|e| {
                    let told = tell(&e);
                    trouble = Some(e.to_string());
                    told
                });
                if let Ok(a) = &answer {
                    usage.tokens_in += a.usage.tokens_in;
                    usage.tokens_out += a.usage.tokens_out;
                    usage.tokens_cached += a.usage.tokens_cached;
                    usage.tokens_written += a.usage.tokens_written;
                    usage.cost_usd_estimate += a.usage.cost_usd_estimate;
                }
                say(&out, &ToWorker::Model { id, answer })
                    .await
                    .map_err(lost)?;
            }
            Frame::Message(FromWorker::Tool { id, name, args }) => {
                let (text, error) = job.bus.call(&name, &args).await;
                say(&out, &ToWorker::Tool { id, text, error })
                    .await
                    .map_err(lost)?;
            }
            Frame::Object(id, raw) => {
                returned += raw.len();
                if returned > MAX_RETURNED {
                    return Err(Failed::Lost("it sent back too much".into()));
                }
                let v = vcs.clone();
                blocking(move || v.store().put_raw(&id, &raw).map_err(|e| e.to_string()))
                    .await
                    .map_err(Failed::Lost)?;
            }
            Frame::Message(FromWorker::Done { outcome, version }) => break (outcome, version),
        }
    };
    if outcome.verified || outcome.unchecked {
        let Some(v) = version else {
            return Err(Failed::Lost("it did not send its files back".into()));
        };
        let copy = job.workspace.clone();
        blocking(move || {
            let e = |e: octopus_vcs::VcsError| e.to_string();
            vcs.adopt(&v).map_err(e)?;
            std::fs::remove_dir_all(&copy).map_err(|e| e.to_string())?;
            std::fs::create_dir(&copy).map_err(|e| e.to_string())?;
            let ws = Workspace::new(&copy).map_err(|e| e.to_string())?;
            vcs.materialize(&v, &ws).map_err(e)
        })
        .await
        .map_err(|e| Failed::Lost(format!("its files cannot be used here: {e}")))?;
    }
    if !outcome.verified
        && let Some(t) = trouble
    {
        let f = outcome.failure.get_or_insert_default();
        f.push_str(&format!("; the last model error was: {t}"));
    }
    usage.wall_ms = outcome.usage.wall_ms;
    outcome.usage = usage;
    // Its journal went with its folder, so there is no task to look at.
    outcome.task_id = None;
    Ok(outcome)
}

#[derive(Default)]
struct Load {
    running: usize,
    failed: Option<Instant>,
}

/// How a machine is found by its name in the settings.
pub type Find = Box<dyn Fn(&str) -> Result<Arc<dyn Machine>, String> + Send + Sync>;

/// Spreads workers over this computer and other machines, as the settings
/// say when each worker starts.
pub struct Places {
    here: Arc<dyn Executor>,
    find: Find,
    /// The workers' model. Only this computer calls it.
    hands: Arc<dyn Hands>,
    board: Board,
    known: Mutex<BTreeMap<String, Arc<dyn Machine>>>,
    load: Arc<Mutex<BTreeMap<String, Load>>>,
    /// Secrets that the checks on the other machines get.
    secrets: SecretEnv,
}

/// One worker less at a place, however it ended.
struct Seat(Arc<Mutex<BTreeMap<String, Load>>>, String);

impl Drop for Seat {
    fn drop(&mut self) {
        if let Ok(mut l) = self.0.lock()
            && let Some(p) = l.get_mut(&self.1)
        {
            p.running = p.running.saturating_sub(1);
        }
    }
}

impl Places {
    pub fn new(
        here: Arc<dyn Executor>,
        find: Find,
        hands: Arc<dyn Hands>,
        board: Board,
        secrets: SecretEnv,
    ) -> Self {
        Self {
            here,
            find,
            hands,
            board,
            known: Mutex::default(),
            load: Arc::default(),
            secrets,
        }
    }

    /// The machine called `name`, found once.
    fn machine(&self, name: &str) -> Result<Arc<dyn Machine>, String> {
        let mut known = self.known.lock().map_err(|e| e.to_string())?;
        if let Some(m) = known.get(name) {
            return Ok(m.clone());
        }
        let m = (self.find)(name)?;
        known.insert(name.to_owned(), m.clone());
        Ok(m)
    }

    /// The least busy of `left`, those that just failed last. An empty name
    /// is this computer. The first of equals wins: machines come before
    /// this computer, which the user wants free.
    fn take(&self, left: &mut Vec<String>) -> Option<Seat> {
        let mut l = self.load.lock().ok()?;
        let i = (0..left.len()).min_by_key(|i| {
            let p = l.get(&left[*i]);
            (
                p.and_then(|p| p.failed)
                    .is_some_and(|t| t.elapsed() < RESTING),
                p.map_or(0, |p| p.running),
            )
        })?;
        let name = left.remove(i);
        l.entry(name.clone()).or_default().running += 1;
        Some(Seat(self.load.clone(), name))
    }
}

#[octopus_providers::async_trait]
impl Executor for Places {
    async fn run(&self, job: Job, cancel: CancellationToken) -> Outcome {
        let settings = match self.board.settings().await {
            Ok(s) => s,
            Err(e) => {
                return Outcome {
                    state: "error".into(),
                    failure: Some(format!("the settings cannot be read: {e}")),
                    ..Outcome::default()
                };
            }
        };
        let mut left = settings.machines;
        left.extend(settings.work_here.then(String::new));
        let mut why = Vec::new();
        let asked = job.who.clone().unwrap_or_default();
        if matches!(Who::parse(&asked), Ok(Who::Agent(_))) {
            // Its login is here, and stays here.
            left.retain(String::is_empty);
            if left.is_empty() {
                why.push("agents work only on this computer, which is set to do none".into());
            }
        }
        while let Some(seat) = self.take(&mut left) {
            if seat.1.is_empty() {
                return self.here.run(job, cancel).await;
            }
            let name = seat.1.as_str();
            // Shown while it works, so the user sees where.
            let _ = self.board.place_worker(&job.worker, Some(name)).await;
            let work = async {
                let model = self.hands.model(&asked).map_err(Failed::NotStarted)?;
                let m = self.machine(name).map_err(Failed::NotStarted)?;
                let c = m.connect().await.map_err(Failed::NotStarted)?;
                drive(&job, model.as_ref(), c, &self.secrets).await
            };
            let r = tokio::select! {
                r = work => r,
                () = cancel.cancelled() => {
                    return Outcome {
                        state: "cancelled".into(),
                        failure: Some("stopped".into()),
                        ..Outcome::default()
                    };
                }
            };
            let (kind, e) = match r {
                // Hidden there already; a machine's word is not enough.
                Ok(mut o) => {
                    o.summary = self.secrets.redact(&o.summary);
                    o.failure = o.failure.map(|f| self.secrets.redact(&f));
                    return o;
                }
                Err(Failed::NotStarted(e)) => ("not started", e),
                Err(Failed::Lost(e)) => ("lost", e),
            };
            if let Ok(mut l) = self.load.lock() {
                l.entry(name.to_owned()).or_default().failed = Some(Instant::now());
            }
            let detail = json!({"machine": name, "worker": job.worker, "why": e});
            let _ = self
                .board
                .event("machine_failed", Some(&job.item.id), detail)
                .await;
            why.push(format!("{name}: {e}"));
            if kind == "lost" {
                break;
            }
            let _ = self.board.place_worker(&job.worker, None).await;
        }
        Outcome {
            state: "error".into(),
            failure: Some(format!("no machine did the work ({})", why.join("; "))),
            ..Outcome::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewItem, Settings, Status, Supervisor};
    use octopus_providers::{ProviderToolCall, StopReason, mock::FnProvider};

    fn contains(word: &str, file: &str) -> String {
        if cfg!(windows) {
            format!("findstr /C:\"{word}\" {file}")
        } else {
            format!("grep -q '{word}' {file}")
        }
    }

    /// Writes the word its item asks for, after telling the Orchestrator.
    fn model() -> Arc<dyn ModelProvider> {
        Arc::new(FnProvider::new(|req: &ModelRequest| {
            let text = serde_json::to_string(&req.messages).expect("text");
            let word = if text.contains("ALPHA") {
                "ALPHA"
            } else {
                "BETA"
            };
            let steps = [
                (
                    "send_message",
                    json!({"to": "orchestrator", "kind": "status", "body": word}),
                ),
                (
                    "write_file",
                    json!({"path": format!("{word}.txt"), "content": word}),
                ),
            ];
            let step = req.messages.len() / 2;
            ModelResponse {
                text: "done".into(),
                stop: if step < 2 {
                    StopReason::ToolUse
                } else {
                    StopReason::EndTurn
                },
                tool_calls: steps
                    .get(step)
                    .map(|(name, args)| ProviderToolCall {
                        id: format!("c{step}"),
                        name: (*name).into(),
                        args: args.clone(),
                        meta: None,
                    })
                    .into_iter()
                    .collect(),
                usage: Usage {
                    tokens_in: 10,
                    ..Usage::default()
                },
                content: Vec::new(),
                note: None,
            }
        }))
    }

    /// A machine in this process: `serve` with its own folder.
    struct Near {
        name: &'static str,
        base: PathBuf,
        /// Cuts the connection after this long.
        cut: Option<Duration>,
    }

    #[octopus_providers::async_trait]
    impl Machine for Near {
        async fn connect(&self) -> Result<Connection, String> {
            if self.name == "off" {
                return Err("it is off".into());
            }
            let (mine, its) = tokio::io::duplex(4096);
            let (r, mut w) = tokio::io::split(its);
            let (base, cut) = (self.base.clone(), self.cut);
            let far = tokio::spawn(async move {
                // What a login shell may say first.
                w.write_all(b"Welcome!\n").await.expect("write");
                let work = serve(&base, r, w);
                match cut {
                    Some(d) => {
                        let _ = tokio::time::timeout(d, work).await;
                    }
                    None => work.await.expect("serve"),
                }
            });
            let (r, w) = tokio::io::split(mine);
            Ok(Connection {
                reader: Box::new(r),
                writer: Box::new(w),
                said: Arc::default(),
                keep: Box::new(far),
            })
        }
    }

    struct Setup {
        _tmp: tempfile::TempDir,
        repo: PathBuf,
        state: PathBuf,
        far: PathBuf,
        board: Board,
    }

    async fn setup() -> Setup {
        let tmp = tempfile::tempdir().expect("tmp");
        let repo = tmp.path().join("app");
        std::fs::create_dir_all(&repo).expect("repo");
        std::fs::write(repo.join("kept.txt"), "kept").expect("write");
        let state = tmp.path().join("state");
        let board = Board::open(&state).await.expect("board");
        let s = Settings {
            enabled: true,
            max_attempts: 1,
            ..Settings::default()
        };
        board.save_settings(&s).await.expect("settings");
        let items: Vec<NewItem> = ["ALPHA", "BETA"]
            .iter()
            .map(|w| NewItem {
                key: None,
                title: format!("write {w}"),
                objective: format!("Create {w}.txt containing {w}"),
                checks: vec![contains(w, &format!("{w}.txt"))],
                depends_on: vec![],
                touches: vec![],
                who: None,
            })
            .collect();
        board
            .add_items(&items, "user", None, 0, 10)
            .await
            .expect("items");
        Setup {
            repo: repo.canonicalize().expect("canon"),
            state,
            far: tmp.path().join("far"),
            board,
            _tmp: tmp,
        }
    }

    async fn run(s: &Setup, machines: Vec<Arc<Near>>, work_here: bool) -> crate::Report {
        run_with(s, machines, work_here, SecretEnv::default()).await
    }

    async fn run_with(
        s: &Setup,
        machines: Vec<Arc<Near>>,
        work_here: bool,
        secrets: SecretEnv,
    ) -> crate::Report {
        let mut st = s.board.settings().await.expect("settings");
        st.machines = machines.iter().map(|m| m.name.to_owned()).collect();
        st.work_here = work_here;
        s.board.save_settings(&st).await.expect("settings");
        let find: Find = Box::new(move |n| {
            let m = machines.iter().find(|m| m.name == n);
            Ok(m.ok_or("unknown")?.clone() as Arc<dyn Machine>)
        });
        let here = Arc::new(NativeExecutor {
            provider: model(),
            secrets: SecretEnv::default(),
        });
        let sup = Supervisor {
            repo: s.repo.clone(),
            state_dir: s.state.clone(),
            board: s.board.clone(),
            executor: Arc::new(Places::new(
                here,
                find,
                Arc::new(crate::OneModel(model())),
                s.board.clone(),
                secrets,
            )),
            brain: None,
            tick: Duration::from_millis(20),
            verified: None,
            secrets: SecretEnv::default(),
        };
        let cancel = CancellationToken::new();
        let run = sup.run(None, &cancel);
        tokio::time::timeout(Duration::from_secs(120), run)
            .await
            .expect("ends")
            .expect("runs")
    }

    fn near(s: &Setup, name: &'static str) -> Arc<Near> {
        Arc::new(Near {
            name,
            base: s.far.clone(),
            cut: None,
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn work_is_shared_and_only_the_result_comes_back() {
        let s = setup().await;
        let report = run(&s, vec![near(&s, "box")], true).await;
        // Three answers for each of the two, wherever they were given.
        assert_eq!(report.worker_usage.model_calls, 6);
        for w in ["ALPHA", "BETA"] {
            let got = std::fs::read_to_string(s.repo.join(format!("{w}.txt")));
            assert_eq!(got.expect("integrated"), w);
        }
        assert!(s.repo.join("kept.txt").exists());
        // Two at once: one there, one here.
        let workers = s.board.workers().await.expect("workers");
        let mut at: Vec<Option<&str>> = workers.iter().map(|w| w.machine.as_deref()).collect();
        at.sort();
        assert_eq!(at, [None, Some("box")], "{workers:?}");
        // Its message went through the bus here, under its item's name.
        let m = s.board.messages(10).await.expect("messages");
        assert!(
            m.iter().any(|m| m.from == "t1" && m.body == "ALPHA"),
            "{m:?}"
        );
        // Nothing stays there.
        assert_eq!(std::fs::read_dir(&s.far).expect("far").count(), 0);
    }

    /// The checks there need a secret, and print it. The ones on the merged
    /// result here do not have it, so they say what they miss.
    #[tokio::test(flavor = "multi_thread")]
    async fn checks_on_a_machine_get_the_secrets_that_may_go_there() {
        let s = setup().await;
        let (file, text, check) = if cfg!(windows) {
            let t = "@echo off\r\necho it is %PROBE%\r\nif not \"%PROBE%\"==\"s3cret-v\" exit /b 1\r\nif not exist ALPHA.txt exit /b 1\r\n";
            ("check.cmd", t, "check.cmd")
        } else {
            let t = "echo \"it is $PROBE\"\n[ \"$PROBE\" = s3cret-v ] && [ -f ALPHA.txt ]\n";
            ("check.sh", t, "sh check.sh")
        };
        std::fs::write(s.repo.join(file), text).expect("write");
        let mut st = s.board.settings().await.expect("settings");
        st.integration_checks = vec![check.into()];
        s.board.save_settings(&st).await.expect("settings");
        let item = NewItem {
            key: None,
            title: "write GAMMA".into(),
            objective: "Create ALPHA.txt containing ALPHA".into(),
            checks: vec![check.into()],
            depends_on: vec![],
            touches: vec![],
            who: None,
        };
        s.board
            .add_items(&[item], "user", None, 0, 10)
            .await
            .expect("items");
        let secrets = SecretEnv::new(vec![("PROBE".into(), "s3cret-v".into())]).expect("secret");
        run_with(&s, vec![near(&s, "box")], false, secrets).await;
        let items = s.board.items().await.expect("items");
        let i = items
            .iter()
            .find(|i| i.title == "write GAMMA")
            .expect("item");
        // It verified there, and only the check here held it back.
        assert_eq!(i.status, Status::Rejected, "{i:?}");
        let ev = s.board.recent_events(200).await.expect("events");
        assert!(!format!("{items:?} {ev:?}").contains("s3cret-v"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_machine_that_is_off_is_passed_over_and_a_lost_one_is_reported() {
        let s = setup().await;
        let (off, on) = (near(&s, "off"), near(&s, "box"));
        run(&s, vec![off, on], false).await;
        let items = s.board.items().await.expect("items");
        assert!(
            items.iter().all(|i| i.status == Status::Integrated),
            "{items:?}"
        );
        let ev = s.board.recent_events(100).await.expect("events");
        assert!(
            ev.iter()
                .any(|e| e.kind == "machine_failed" && e.detail["machine"] == "off"),
            "{ev:?}"
        );

        let s = setup().await;
        let cut = Arc::new(Near {
            name: "box",
            base: s.far.clone(),
            cut: Some(Duration::from_millis(1)),
        });
        run(&s, vec![cut], false).await;
        let items = s.board.items().await.expect("items");
        assert!(
            items.iter().all(|i| i.status == Status::Failed),
            "{items:?}"
        );
        assert!(!s.repo.join("ALPHA.txt").exists());
    }

    #[derive(Debug)]
    struct NoTools;

    #[octopus_providers::async_trait]
    impl HostTools for NoTools {
        fn specs(&self) -> Vec<ToolSpec> {
            Vec::new()
        }

        async fn call(&self, _: &str, _: &Value) -> (String, bool) {
            (String::new(), false)
        }
    }

    /// A machine that is not Octopus: it asks for more model calls than it
    /// may, then ends with `last`. Returns what it was answered, and what
    /// this side made of it.
    async fn hostile(
        last: impl FnOnce(&Start) -> Vec<(u8, Vec<u8>)> + Send + 'static,
    ) -> (Vec<bool>, Result<Outcome, Failed>, bool) {
        let s = setup().await;
        let item = s.board.item("t1").await.expect("item").expect("t1");
        let copy = s.repo.clone();
        let job = Job {
            item,
            worker: "t1-w1".into(),
            workspace: copy.clone(),
            repo: None,
            state_dir: s.state.join("w"),
            bus: Arc::new(NoTools),
            max_calls: 2,
            max_minutes: 1,
            deny_commands: vec![],
            who: None,
        };
        let (mine, its) = tokio::io::duplex(1 << 20);
        let (mut r, w) = tokio::io::split(its);
        let far = tokio::spawn(async move {
            let w: Writer = Arc::new(tokio::sync::Mutex::new(Box::new(w)));
            w.lock().await.write_all(GREETING).await.expect("hello");
            let mut start = None;
            loop {
                match read::<ToWorker>(&mut r).await.expect("read") {
                    Frame::Message(ToWorker::Start(s)) => start = Some(s),
                    Frame::Message(ToWorker::Go) => break,
                    _ => {}
                }
            }
            let mut answers = Vec::new();
            for id in 0..4 {
                let request = ModelRequest {
                    system: String::new(),
                    messages: vec![],
                    tools: vec![],
                    max_output_tokens: u32::MAX,
                };
                say(&w, &FromWorker::Model { id, request })
                    .await
                    .expect("ask");
                if let Frame::Message(ToWorker::Model { answer, .. }) =
                    read(&mut r).await.expect("answer")
                {
                    answers.push(answer.is_ok());
                }
            }
            for (kind, body) in last(&start.expect("start")) {
                let _ = write(&w, kind, &[&body]).await;
            }
            answers
        });
        let (r, w) = tokio::io::split(mine);
        let c = Connection {
            reader: Box::new(r),
            writer: Box::new(w),
            said: Arc::default(),
            keep: Box::new(()),
        };
        let out = drive(&job, model().as_ref(), c, &SecretEnv::default()).await;
        let kept = copy.join("kept.txt").exists();
        (far.await.expect("far"), out, kept)
    }

    fn done(version: Option<ObjectId>) -> Vec<u8> {
        let outcome = Outcome {
            verified: true,
            usage: Usage::default(),
            task_id: Some("made-up".into()),
            ..Outcome::default()
        };
        serde_json::to_vec(&FromWorker::Done { outcome, version }).expect("json")
    }

    struct Refuses;

    #[octopus_providers::async_trait]
    impl ModelProvider for Refuses {
        fn model_ref(&self) -> &str {
            "test/refuses"
        }

        async fn complete(&self, _: &ModelRequest) -> Result<ModelResponse, ProviderError> {
            Err(ProviderError::Status {
                status: 401,
                body: "wrong key k-1234".into(),
            })
        }
    }

    /// Notes what a machine receives.
    struct Heard<R>(R, Arc<Mutex<Vec<u8>>>);

    impl<R: AsyncRead + Unpin> AsyncRead for Heard<R> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<io::Result<()>> {
            let had = buf.filled().len();
            let r = std::pin::Pin::new(&mut self.0).poll_read(cx, buf);
            self.1.lock().expect("lock").extend(&buf.filled()[had..]);
            r
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_the_provider_says_stays_here() {
        let s = setup().await;
        let job = Job {
            item: s.board.item("t1").await.expect("item").expect("t1"),
            worker: "t1-w1".into(),
            workspace: s.repo.clone(),
            repo: None,
            state_dir: s.state.join("w"),
            bus: Arc::new(NoTools),
            max_calls: 4,
            max_minutes: 1,
            deny_commands: vec![],
            who: None,
        };
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (mine, its) = tokio::io::duplex(1 << 16);
        let (r, w) = tokio::io::split(its);
        let (far, h) = (s.far.clone(), heard.clone());
        tokio::spawn(async move { serve(&far, Heard(r, h), w).await });
        let (r, w) = tokio::io::split(mine);
        let c = Connection {
            reader: Box::new(r),
            writer: Box::new(w),
            said: Arc::default(),
            keep: Box::new(()),
        };
        let out = drive(&job, &Refuses, c, &SecretEnv::default())
            .await
            .expect("outcome");
        assert!(!out.verified);
        let why = out.failure.expect("why");
        assert!(why.contains("401") && why.contains("k-1234"), "{why}");
        let heard = heard.lock().expect("lock");
        let heard = String::from_utf8_lossy(&heard);
        assert!(heard.contains("401") && !heard.contains("k-1234"));
    }

    #[tokio::test]
    async fn a_machine_gets_no_more_calls_and_cannot_invent_files() {
        // Nothing changed: the version it was given is a valid answer.
        let (answers, out, kept) = hostile(|s| vec![(MESSAGE, done(Some(s.version)))]).await;
        assert_eq!(
            answers,
            [true, true, false, false],
            "two calls were allowed"
        );
        let out = out.expect("outcome");
        assert_eq!(out.usage.model_calls, 2, "counted here, not there");
        assert_eq!(out.task_id, None);
        assert!(kept);

        // Verified, but with nothing to show for it.
        let (_, out, kept) = hostile(|_| vec![(MESSAGE, done(None))]).await;
        assert!(matches!(out, Err(Failed::Lost(_))) && kept, "{out:?}");

        // A version nobody has.
        let other: ObjectId = "ab".repeat(32).parse().expect("id");
        let (_, out, kept) = hostile(move |_| vec![(MESSAGE, done(Some(other)))]).await;
        assert!(matches!(out, Err(Failed::Lost(_))) && kept, "{out:?}");

        // An object that is not what its id says.
        let (_, out, kept) = hostile(move |_| {
            let mut o = other.to_hex().into_bytes();
            o.extend_from_slice(b"something else");
            vec![(OBJECT, o)]
        })
        .await;
        assert!(matches!(out, Err(Failed::Lost(_))) && kept, "{out:?}");

        // A message that never ends.
        let (_, out, _) = hostile(|_| vec![(9, vec![])]).await;
        assert!(matches!(out, Err(Failed::Lost(_))), "{out:?}");
    }
}
