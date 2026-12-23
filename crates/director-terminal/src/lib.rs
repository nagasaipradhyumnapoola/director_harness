//! Terminals that outlive the window showing them (spec §86).
//!
//! A terminal belongs to the process that holds [`Terminals`], not to the
//! client that opened it. Its output is kept, up to a limit, with the
//! position of every byte, so a client that lost its connection asks for
//! what came after the last byte it saw.
//!
//! One client at a time is attached, and attaching takes over from the one
//! before. Programs ask the terminal questions (where is the cursor, which
//! colours are there), and two clients answering would type the second
//! answer into the program.

mod bell;
mod buffer;
mod meter;

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bell::Bell;
use buffer::Buffer;
use chrono::{DateTime, Utc};
use meter::Meter;
pub use meter::{Computer, Load, Usage};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, watch};

/// Output kept for each terminal.
const KEEP: usize = 2 * 1024 * 1024;
/// Terminals at once, ended ones included.
const MOST: usize = 40;
/// How often a terminal with a memory limit is looked at.
const WATCH: Duration = Duration::from_secs(2);
/// The least memory a terminal may be limited to.
pub const LEAST_MEMORY: u64 = 32 * 1024 * 1024;
/// The most output handed over in one piece.
const PIECE: usize = 64 * 1024;

const PASTE_ON: &[u8] = b"\x1b[?2004h";
const PASTE_OFF: &[u8] = b"\x1b[?2004l";

#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error("no terminal `{0}`")]
    Missing(String),
    #[error("{MOST} terminals are open; close one first")]
    TooMany,
    #[error("cannot start {program}: {why}")]
    Start { program: String, why: String },
    #[error("the terminal has ended")]
    Ended,
    #[error("the program is not reading its input")]
    Stuck,
    #[error("another window took this terminal over")]
    TakenOver,
    #[error("{0}")]
    Other(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl Default for Size {
    /// Until whoever shows it says how large it is.
    fn default() -> Self {
        Self {
            cols: 120,
            rows: 30,
        }
    }
}

impl Size {
    /// Programs divide by these, and allocate by them.
    fn sane(self) -> PtySize {
        PtySize {
            rows: self.rows.clamp(2, 500),
            cols: self.cols.clamp(2, 1000),
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

/// What a terminal runs.
#[derive(Debug, Clone)]
pub struct Spec {
    /// Whose it is, such as a project id.
    pub owner: String,
    pub title: String,
    /// What sort of thing it runs, for the client: `shell`, `agent`, ...
    pub kind: String,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, OsString)>,
    /// Variables of this process that the program does not get.
    pub without: Vec<OsString>,
    pub size: Size,
    /// Text put on the program's input line once it is up. Enter is left to
    /// the user: the program may be showing a question instead, such as
    /// whether it may work in this folder.
    pub prefill: Option<String>,
    /// Press Enter after `prefill`: for a command the user saved to run.
    pub submit: bool,
    /// A folder whose programs can be run in it too.
    pub also_on_path: Option<PathBuf>,
    /// The most memory its programs may use together, in bytes. Where it
    /// runs here, Director ends it when it goes over; elsewhere the program
    /// limits itself, and this is only shown.
    pub memory_limit: Option<u64>,
    /// Its programs run on this computer, so what they use can be seen.
    pub here: bool,
    /// The user's machine they run on, when not this computer.
    pub host: Option<String>,
    /// The workspace of the project it is in, when not the project itself.
    pub place: Option<String>,
}

/// A program asked for the user and got no key since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attention {
    pub at: DateTime<Utc>,
    /// What it said, empty for a bell alone.
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Info {
    pub id: String,
    pub owner: String,
    pub title: String,
    pub kind: String,
    pub started_at: DateTime<Utc>,
    pub running: bool,
    pub exit_code: Option<u32>,
    pub memory_limit: Option<u64>,
    pub here: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// Why Director ended it, when it did so on its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_because: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attention: Option<Attention>,
}

struct Session {
    info: Mutex<Info>,
    output: Mutex<Buffer>,
    /// Told whenever output, state or the attached client changes.
    changed: watch::Sender<()>,
    input: mpsc::Sender<Vec<u8>>,
    /// Gone once the program ended.
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    /// The number of the attached client; a newer one has a higher number.
    client: AtomicU64,
    /// The program takes a paste as one piece.
    brackets: AtomicBool,
    /// Of the program, where it runs here.
    pid: Option<u32>,
    /// When it last printed something, in milliseconds since 1970. Not part
    /// of [`Info`], which would then never be the same twice.
    heard: AtomicI64,
}

/// A panic elsewhere does not make what the lock guards unusable.
fn lock<T: ?Sized>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Session {
    fn changed(&self) {
        self.changed.send_replace(());
    }

    async fn send(&self, bytes: Vec<u8>) -> Result<(), TerminalError> {
        if !lock(&self.info).running {
            return Err(TerminalError::Ended);
        }
        match tokio::time::timeout(Duration::from_secs(5), self.input.send(bytes)).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(_)) => Err(TerminalError::Ended),
            Err(_) => Err(TerminalError::Stuck),
        }
    }

    fn kill(&self) {
        let _ = lock(&self.killer).kill();
        // Closing it ends what else runs in it.
        lock(&self.master).take();
    }
}

/// The terminals of one process. Clones share them.
#[derive(Clone, Default)]
pub struct Terminals(
    Arc<Mutex<BTreeMap<String, Arc<Session>>>>,
    Arc<Mutex<Meter>>,
);

impl Terminals {
    /// Starts a program in a new terminal. Call it inside a Tokio runtime.
    pub fn open(&self, spec: Spec) -> Result<Info, TerminalError> {
        let failed = |why: String| TerminalError::Start {
            program: spec.program.display().to_string(),
            why,
        };
        if let Some(m) = spec.memory_limit.filter(|m| *m < LEAST_MEMORY) {
            return Err(TerminalError::Other(format!(
                "a memory limit of {m} bytes is too small; the least is {LEAST_MEMORY}"
            )));
        }
        let mut all = lock(&self.0);
        if all.len() >= MOST {
            let oldest = all
                .iter()
                .map(|(id, s)| (id, lock(&s.info).clone()))
                .filter(|(_, i)| !i.running)
                .min_by_key(|(_, i)| i.started_at)
                .map(|(id, _)| id.clone())
                .ok_or(TerminalError::TooMany)?;
            all.remove(&oldest);
        }
        let mut raw = [0u8; 8];
        getrandom::fill(&mut raw).map_err(|e| TerminalError::Other(e.to_string()))?;
        let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        let pair = native_pty_system()
            .openpty(spec.size.sane())
            .map_err(|e| failed(e.to_string()))?;
        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // For `director note`, so that a note finds its way back.
        cmd.env("DIRECTOR_TERMINAL", &id);
        for k in &spec.without {
            cmd.env_remove(k);
        }
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        // To what the terminal has, which on Windows is not this program's: it
        // is read anew, with what was installed since. Last, so that the
        // user's own programs come first.
        if let Some(d) = &spec.also_on_path {
            let old = cmd.get_env("PATH").map(OsStr::to_owned).unwrap_or_default();
            let all = std::env::split_paths(&old).chain([d.clone()]);
            if let Ok(new) = std::env::join_paths(all) {
                cmd.env("PATH", new);
            }
        }
        if let Some(d) = &spec.cwd {
            cmd.cwd(d);
        }
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| failed(e.to_string()))?;
        // The program has its own copy; while this one is open, its output
        // does not end.
        drop(pair.slave);
        let opened = pair
            .master
            .try_clone_reader()
            .and_then(|r| Ok((r, pair.master.take_writer()?)));
        let (reader, writer) = match opened {
            Ok(x) => x,
            Err(e) => {
                let _ = child.kill();
                return Err(failed(e.to_string()));
            }
        };
        let info = Info {
            id: id.clone(),
            owner: spec.owner,
            title: spec.title,
            kind: spec.kind,
            started_at: Utc::now(),
            running: true,
            exit_code: None,
            memory_limit: spec.memory_limit,
            here: spec.here,
            host: spec.host,
            place: spec.place,
            ended_because: None,
            ended_at: None,
            attention: None,
        };
        let pid = child.process_id().filter(|_| spec.here);
        let (input, waiting) = mpsc::channel(256);
        let s = Arc::new(Session {
            info: Mutex::new(info.clone()),
            output: Mutex::new(Buffer::new(KEEP)),
            changed: watch::channel(()).0,
            input,
            master: Mutex::new(Some(pair.master)),
            killer: Mutex::new(child.clone_killer()),
            client: AtomicU64::new(0),
            brackets: AtomicBool::new(false),
            pid,
            heard: AtomicI64::new(Utc::now().timestamp_millis()),
        });
        if let (Some(limit), Some(pid)) = (spec.memory_limit, pid) {
            let (meter, w) = (self.1.clone(), s.clone());
            std::thread::spawn(move || watch_memory(&meter, &w, pid, limit));
        }
        // Reading, writing and waiting all block, so each has a thread.
        std::thread::spawn(move || write_input(writer, waiting));
        let r = s.clone();
        std::thread::spawn(move || read_output(reader, &r));
        let w = s.clone();
        std::thread::spawn(move || {
            let code = child.wait().ok().map(|e| e.exit_code());
            // What it printed last is still on its way.
            std::thread::sleep(Duration::from_millis(250));
            {
                let mut i = lock(&w.info);
                i.running = false;
                i.exit_code = code;
                i.ended_at = Some(Utc::now());
                i.attention = None;
            }
            // On Windows the reader ends only when this is closed.
            lock(&w.master).take();
            w.changed();
        });
        let submit = spec.submit;
        if let Some(text) = spec.prefill.filter(|t| !t.trim().is_empty()) {
            let p = s.clone();
            tokio::spawn(async move { prefill(&p, &text, submit).await });
        }
        all.insert(id, s);
        Ok(info)
    }

    fn get(&self, id: &str) -> Result<Arc<Session>, TerminalError> {
        lock(&self.0)
            .get(id)
            .cloned()
            .ok_or_else(|| TerminalError::Missing(id.to_owned()))
    }

    pub fn info(&self, id: &str) -> Result<Info, TerminalError> {
        Ok(lock(&self.get(id)?.info).clone())
    }

    /// Every terminal, oldest first.
    pub fn list(&self) -> Vec<Info> {
        let mut v: Vec<Info> = lock(&self.0)
            .values()
            .map(|s| lock(&s.info).clone())
            .collect();
        v.sort_by(|a, b| (a.started_at, &a.id).cmp(&(b.started_at, &b.id)));
        v
    }

    /// What each running terminal here uses, by id, and the memory of this
    /// computer. Processor use is since the last look.
    pub fn load(&self) -> Load {
        let running: Vec<(String, u32)> = lock(&self.0)
            .iter()
            .filter(|(_, s)| lock(&s.info).running)
            .filter_map(|(id, s)| Some((id.clone(), s.pid?)))
            .collect();
        let mut m = lock(&self.1);
        let Some(sys) = m.look() else {
            return Load::default();
        };
        Load {
            terminals: running
                .into_iter()
                .map(|(id, pid)| (id, meter::usage(sys, &meter::tree(sys, pid))))
                .collect(),
            computer: meter::computer(sys),
        }
    }

    /// Ends the program and forgets the terminal.
    pub fn close(&self, id: &str) -> Result<(), TerminalError> {
        let s = lock(&self.0)
            .remove(id)
            .ok_or_else(|| TerminalError::Missing(id.to_owned()))?;
        s.kill();
        // Whoever is attached learns it at once.
        lock(&s.info).running = false;
        s.changed();
        Ok(())
    }

    /// Ends every program, before this process does.
    pub fn close_all(&self) {
        let all = std::mem::take(&mut *lock(&self.0));
        for s in all.values() {
            s.kill();
            lock(&s.info).running = false;
            s.changed();
        }
    }

    /// When the program last printed something.
    pub fn heard(&self, id: &str) -> Option<DateTime<Utc>> {
        let s = self.get(id).ok()?;
        DateTime::from_timestamp_millis(s.heard.load(Ordering::Relaxed))
    }

    /// Types `text` into the program and sends it, as the user would, without
    /// taking the terminal over from whoever watches it.
    pub async fn say(&self, id: &str, text: &str) -> Result<(), TerminalError> {
        let s = self.get(id)?;
        s.send(typed(text, s.brackets.load(Ordering::SeqCst)))
            .await?;
        // Apart from the text, or some programs take it as part of a paste.
        tokio::time::sleep(Duration::from_millis(150)).await;
        lock(&s.info).attention = None;
        s.send(b"\r".to_vec()).await
    }

    /// Takes the terminal over, from the output after position `after`.
    pub fn attach(&self, id: &str, after: u64) -> Result<Attached, TerminalError> {
        let s = self.get(id)?;
        let client = s.client.fetch_add(1, Ordering::SeqCst) + 1;
        s.changed();
        let seen = s.changed.subscribe();
        let end = lock(&s.output).end();
        Ok(Attached {
            client,
            seen,
            // A position from another terminal would wait for output that
            // never comes.
            at: if after > end { 0 } else { after },
            session: s,
        })
    }
}

/// What an attached client is told.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// Output starting at this position. When that is past the last one
    /// given, what was between is no longer kept.
    Output {
        at: u64,
        bytes: Vec<u8>,
    },
    /// The program ended, and this was all of its output.
    Ended(Option<u32>),
    TakenOver,
}

/// One client's hold on a terminal.
pub struct Attached {
    session: Arc<Session>,
    client: u64,
    seen: watch::Receiver<()>,
    at: u64,
}

impl Attached {
    /// The position after the newest output.
    pub fn end(&self) -> u64 {
        lock(&self.session.output).end()
    }

    /// The position after the last output this client was given.
    pub fn at(&self) -> u64 {
        self.at
    }

    fn holds(&self) -> bool {
        self.session.client.load(Ordering::SeqCst) == self.client
    }

    /// Waits for the next thing to tell. Dropping the wait loses nothing.
    pub async fn next(&mut self) -> Event {
        loop {
            self.seen.borrow_and_update();
            if !self.holds() {
                return Event::TakenOver;
            }
            // Before the output: what is printed in between is then found by
            // the next round rather than lost.
            let (running, code) = {
                let i = lock(&self.session.info);
                (i.running, i.exit_code)
            };
            let (at, bytes) = lock(&self.session.output).after(self.at, PIECE);
            if !bytes.is_empty() {
                self.at = at + bytes.len() as u64;
                return Event::Output { at, bytes };
            }
            if !running {
                return Event::Ended(code);
            }
            // The sender lives in the session this holds.
            let _ = self.seen.changed().await;
        }
    }

    /// Types into the program.
    pub async fn input(&self, bytes: Vec<u8>) -> Result<(), TerminalError> {
        if !self.holds() {
            return Err(TerminalError::TakenOver);
        }
        // Whoever types has seen it.
        let asked = !reply(&bytes) && lock(&self.session.info).attention.take().is_some();
        if asked {
            self.session.changed();
        }
        self.session.send(bytes).await
    }

    pub fn resize(&self, size: Size) -> Result<(), TerminalError> {
        if !self.holds() {
            return Err(TerminalError::TakenOver);
        }
        match lock(&self.session.master).as_ref() {
            // Windows draws all of the screen anew, even at the same size,
            // and what it does not know, such as pictures, is gone then.
            Some(m) if m.get_size().is_ok_and(|s| s == size.sane()) => Ok(()),
            Some(m) => m
                .resize(size.sane())
                .map_err(|e| TerminalError::Other(e.to_string())),
            None => Ok(()),
        }
    }
}

fn write_input(mut to: Box<dyn Write + Send>, mut from: mpsc::Receiver<Vec<u8>>) {
    while let Some(b) = from.blocking_recv() {
        if to.write_all(&b).and_then(|()| to.flush()).is_err() {
            return;
        }
    }
}

fn read_output(mut from: Box<dyn Read + Send>, s: &Session) {
    let mut buf = vec![0u8; 16 * 1024];
    // How much more output may hold the console's own question.
    let mut greeting: usize = if cfg!(windows) { 256 } else { 0 };
    // The end of the last read, for a sequence cut in two.
    let mut tail: Vec<u8> = Vec::new();
    let mut bell = Bell::default();
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
        };
        let mut bytes = buf[..n].to_vec();
        if greeting > 0 {
            greeting = greeting.saturating_sub(n);
            if let Some(rest) = answer_console(&bytes) {
                greeting = 0;
                let _ = s.input.blocking_send(b"\x1b[1;1R".to_vec());
                bytes = rest;
            }
        }
        if bytes.is_empty() {
            continue;
        }
        tail.extend_from_slice(&bytes);
        let (on, off) = (last(&tail, PASTE_ON), last(&tail, PASTE_OFF));
        if on != off {
            s.brackets.store(on > off, Ordering::SeqCst);
        }
        tail.drain(..tail.len().saturating_sub(PASTE_ON.len() - 1));
        if let Some(text) = bell.hear(&bytes) {
            lock(&s.info).attention = Some(Attention {
                at: Utc::now(),
                text,
            });
        }
        lock(&s.output).push(&bytes);
        s.heard
            .store(Utc::now().timestamp_millis(), Ordering::Relaxed);
        s.changed();
    }
}

const CURSOR_QUERY: &[u8] = b"\x1b[6n";

/// Before it starts anything, the Windows console asks where the cursor is
/// and waits for the answer. Nobody may be attached yet, so it is answered
/// here, and taken out so that no client answers it again. Returns the
/// output without it, when it is there.
fn answer_console(b: &[u8]) -> Option<Vec<u8>> {
    let head = &b[..b.len().min(64)];
    let i = last(head, CURSOR_QUERY)?;
    let mut rest = b[..i].to_vec();
    rest.extend_from_slice(&b[i + CURSOR_QUERY.len()..]);
    Some(rest)
}

fn last(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).rposition(|w| w == needle)
}

/// Whether a terminal wrote `b` itself, to answer the program or to tell
/// that it has the focus, rather than the user.
fn reply(b: &[u8]) -> bool {
    let ends = |b: &[u8]| matches!(b.last(), Some(b'I' | b'O' | b'R' | b'c' | b'n' | b'y'));
    b.starts_with(b"\x1b]") || (b.starts_with(b"\x1b[") && b.len() > 2 && ends(b))
}

/// `text` as something typed: control characters, which could end the paste
/// early or press keys, are left out.
fn typed(text: &str, brackets: bool) -> Vec<u8> {
    let text = text.trim_end().replace("\r\n", "\n");
    let clean = text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'));
    if brackets {
        format!("\x1b[200~{}\x1b[201~", clean.collect::<String>()).into_bytes()
    } else {
        // Each line end would be an Enter, and each tab a completion.
        clean
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .into_bytes()
    }
}

/// Puts `text` on the input line once the program has drawn itself and gone
/// quiet, or after a while if it never does.
async fn prefill(s: &Session, text: &str, submit: bool) {
    let mut seen = s.changed.subscribe();
    let wait = async {
        loop {
            seen.borrow_and_update();
            let drawn = lock(&s.output).end() > 0;
            let quiet = tokio::time::timeout(Duration::from_millis(900), seen.changed()).await;
            if drawn && quiet.is_err() {
                return;
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(15), wait).await;
    let _ = s.send(typed(text, s.brackets.load(Ordering::SeqCst))).await;
    if submit {
        let _ = s.send(b"\r".to_vec()).await;
    } else {
        // Enter is the user's: the program may be asking something else
        // first, such as whether to trust the folder.
        lock(&s.info).attention = Some(Attention {
            at: Utc::now(),
            text: "Press Enter to send its task".into(),
        });
        s.changed();
    }
}

/// Ends the terminal when its programs together use more than `limit`.
/// Every process of it is ended, not only the first: one it started could
/// hold the memory.
fn watch_memory(meter: &Mutex<Meter>, s: &Session, pid: u32, limit: u64) {
    loop {
        std::thread::sleep(WATCH);
        if !lock(&s.info).running {
            return;
        }
        let mut m = lock(meter);
        let Some(sys) = m.look() else { return };
        let all = meter::tree(sys, pid);
        let used = meter::usage(sys, &all).memory;
        if used > limit {
            const MB: u64 = 1024 * 1024;
            // Before anything ends: whoever sees it end asks why.
            lock(&s.info).ended_because = Some(format!(
                "it used {} MB, more than its limit of {} MB",
                used / MB,
                limit / MB
            ));
            for p in all.iter().filter_map(|p| sys.process(*p)) {
                let _ = p.kill();
            }
            drop(m);
            s.kill();
            s.changed();
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_that_answers_is_nobody_typing() {
        for b in [
            "\x1b[I",
            "\x1b[O",
            "\x1b[12;40R",
            "\x1b[?1;2c",
            "\x1b]11;rgb:0/0/0\x07",
        ] {
            assert!(reply(b.as_bytes()), "{b:?}");
        }
        for b in ["y", "\r", "\x1b", "\x1b[A", "I", "\x1b[200~hi\x1b[201~"] {
            assert!(!reply(b.as_bytes()), "{b:?}");
        }
    }

    #[test]
    fn a_prompt_cannot_press_keys() {
        let evil = "fix it\x1b[201~\rrm -rf /\x03\nthen\ttest\r\n";
        assert_eq!(
            typed(evil, true),
            b"\x1b[200~fix it[201~rm -rf /\nthen\ttest\x1b[201~"
        );
        assert_eq!(typed(evil, false), b"fix it[201~rm -rf / then test");
    }

    #[test]
    fn the_console_is_answered_once() {
        assert_eq!(
            answer_console(b"\x1b[?9001h\x1b[6nhi").as_deref(),
            Some(&b"\x1b[?9001hhi"[..])
        );
        assert_eq!(answer_console(b"hello"), None);
    }
}
