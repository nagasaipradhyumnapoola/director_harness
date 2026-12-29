//! One process for all runs (ADR-107). It is started for the first run and
//! told of the others; when none is left it ends, and gives back all it
//! took. It outlives the server like a run in a process of its own does.

use std::{
    collections::HashMap,
    path::Path,
    process::Stdio,
    sync::{Mutex, PoisonError},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Child,
    sync::{mpsc, oneshot},
};

use super::AppState;

/// The process that takes new runs, if there is one.
#[derive(Default)]
pub(super) struct Together(Mutex<Option<Process>>);

struct Process {
    pid: u32,
    /// Its stdin, which closes when this is dropped.
    words: mpsc::UnboundedSender<String>,
    /// Who waits for the end of each run.
    runs: HashMap<String, oneshot::Sender<Option<i32>>>,
}

/// A run that was started: its process, and its exit code once it is over.
/// `None` is one that was stopped, an error one whose process is gone.
pub(super) struct Started {
    pub pid: u32,
    pub ended: oneshot::Receiver<Option<i32>>,
}

impl Together {
    fn with<T>(&self, f: impl FnOnce(&mut Option<Process>) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Stops one run. The others do not notice.
    pub(super) fn stop(&self, id: &str) {
        self.with(|p| {
            if let Some(p) = p {
                let _ = p.words.send(json!({"stop": {"id": id}}).to_string());
            }
        });
    }
}

/// Starts `octopus` with these arguments beside the runs there are. Its
/// words are added to `log`.
pub(super) fn start(
    s: &AppState,
    id: &str,
    args: &[String],
    log: &Path,
) -> std::io::Result<Started> {
    s.0.together.with(|p| {
        let to = match p {
            Some(p) => p,
            None => p.insert(process(s)?),
        };
        let word = json!({"start": {"id": id, "args": args, "log": log}});
        let (tx, ended) = oneshot::channel();
        to.runs.insert(id.to_owned(), tx);
        let _ = to.words.send(word.to_string());
        Ok(Started { pid: to.pid, ended })
    })
}

fn process(s: &AppState) -> std::io::Result<Process> {
    let mut cmd = tokio::process::Command::new(&s.0.exe);
    super::hide_window(&mut cmd);
    let mut child = cmd
        .arg("runs")
        .envs(octopus_tools::SPARING)
        .env("OCTOPUS_HOME", &s.0.home)
        .current_dir(&s.0.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let pid = child.id().unwrap_or(0);
    let (words, mut to_say) = mpsc::unbounded_channel::<String>();
    if let Some(mut stdin) = child.stdin.take() {
        tokio::spawn(async move {
            while let Some(w) = to_say.recv().await {
                if stdin.write_all(format!("{w}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
    }
    tokio::spawn(listen(s.clone(), child, pid));
    Ok(Process {
        pid,
        words,
        runs: HashMap::new(),
    })
}

/// Hears which runs are over, until the process is.
async fn listen(s: AppState, mut child: Child, pid: u32) {
    // Another process may have taken its place meanwhile.
    let mine = |p: &mut Option<Process>| p.take_if(|p| p.pid == pid);
    if let Some(out) = child.stdout.take() {
        let mut lines = BufReader::new(out).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&l) else {
                continue;
            };
            let code = v["code"].as_i64().and_then(|c| i32::try_from(c).ok());
            s.0.together.with(|p| {
                let Some(is) = p.as_mut().filter(|p| p.pid == pid) else {
                    return;
                };
                if let Some(tx) = v["ended"].as_str().and_then(|id| is.runs.remove(id)) {
                    let _ = tx.send(code);
                }
                // After the last run its stdin closes, and it ends.
                if is.runs.is_empty() {
                    mine(p);
                }
            });
        }
    }
    // Whoever still waits hears that it is gone.
    let left = s.0.together.with(mine).map_or(0, |p| p.runs.len());
    let how = child.wait().await;
    if left > 0 {
        let how = how.map_or_else(|e| e.to_string(), |h| h.to_string());
        octopus_core::support::log(
            &s.0.home,
            &format!("the process of the runs ended with {left} of them: {how}"),
        );
    }
}
