//! What `ssh` asks while the user signs in to a machine (row O-I02,
//! ADR-087). `ssh` starts `director` to ask, which asks here, and the app
//! shows it. Only a sign-in the user started raises a question; whatever
//! else connects gets what is known already, or nothing.

use std::collections::{BTreeSet, HashMap, HashSet};

use tokio::sync::oneshot;

use super::cloud::director;
use super::*;

/// As in `director_cloud::signin`, which this crate does without.
const ASK_TOKEN: &str = "DIRECTOR_SSH_ASK_TOKEN";
const KEPT: &str = "DIRECTOR_SSH_KEPT";

/// The most of a question that is shown. A machine can say what it likes.
const LONGEST: usize = 2000;
/// Runs of `ssh` that are remembered, to see a wrong answer.
const RUNS: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Question {
    Trust,
    Confirm,
    Notice,
    Password,
    Once,
}

#[derive(Debug, Clone, Serialize)]
struct Ask {
    id: u64,
    host: String,
    question: Question,
    prompt: String,
    /// The answer before was wrong.
    again: bool,
}

struct Waiting {
    ask: Ask,
    answer: oneshot::Sender<Option<String>>,
}

#[derive(Default)]
struct Now {
    asks: Vec<Waiting>,
    number: u64,
    /// Passphrases and passwords by machine and question. Only Windows
    /// needs them, and they are written nowhere.
    kept: HashMap<(String, String), String>,
    /// What each run of `ssh` asked already.
    runs: Vec<(String, HashSet<String>)>,
    /// Machines the user signs in to now, and whether they gave up.
    signing: HashMap<String, bool>,
    /// Machines whose connection ends with this server.
    signed: BTreeSet<String>,
}

pub(super) struct Ssh {
    /// Known to the commands this server starts. It keeps an honest agent
    /// from asking the user or for what they typed; it is no wall for a
    /// program that reads the memory of others.
    token: String,
    now: std::sync::Mutex<Now>,
}

impl Ssh {
    pub(super) fn new() -> std::io::Result<Self> {
        let mut t = [0u8; 32];
        getrandom::fill(&mut t).map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(Self {
            token: hex(&t),
            now: std::sync::Mutex::default(),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Now> {
        self.now
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// What `director host` needs to get in with the answers that are kept.
    pub(super) fn env(&self) -> Vec<(&'static str, String)> {
        let now = self.lock();
        let all: BTreeSet<&str> = now.kept.keys().map(|(h, _)| h.as_str()).collect();
        if all.is_empty() {
            return Vec::new();
        }
        let all = all.into_iter().collect::<Vec<_>>().join(",");
        vec![(ASK_TOKEN, self.token.clone()), (KEPT, all)]
    }

    fn forget(&self, host: &str) {
        let mut now = self.lock();
        now.kept.retain(|(h, _), _| h != host);
        now.signed.remove(host);
    }
}

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/ssh", get(asks))
        .route("/ssh/ask", post(ask))
        .route("/ssh/answer", post(answer))
}

fn news(s: &AppState) {
    let _ = s.0.notices.send(json!({"type": "ssh"}));
}

async fn asks(State(s): State<AppState>) -> Json<Value> {
    let now = s.0.ssh.lock();
    let all: Vec<&Ask> = now.asks.iter().map(|w| &w.ask).collect();
    Json(json!({ "asks": all }))
}

#[derive(Deserialize)]
struct FromSsh {
    token: String,
    host: String,
    run: String,
    prompt: String,
    question: Question,
    quietly: bool,
}

/// Takes the question back however its wait ends: `ssh` may be gone.
struct Asked {
    s: AppState,
    id: u64,
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.s.0.ssh.lock().asks.retain(|w| w.ask.id != self.id);
        news(&self.s);
    }
}

async fn ask(State(s): State<AppState>, Json(b): Json<FromSsh>) -> ApiResult {
    let ssh = &s.0.ssh;
    if b.token != ssh.token {
        return Err(ApiError::refused("Director did not start that"));
    }
    let key = (b.host.clone(), b.prompt.clone());
    let (asked, wait) = {
        let mut now = ssh.lock();
        let again =
            b.question != Question::Notice && asked_before(&mut now.runs, &b.run, &b.prompt);
        if again {
            now.kept.remove(&key);
        } else if let Some(a) = now.kept.get(&key) {
            return Ok(Json(json!({ "answer": a })));
        }
        // Only while the user signs in, and until they give up.
        if b.quietly || now.signing.get(&b.host) != Some(&false) {
            return Err(ApiError::refused("nobody is asked now"));
        }
        now.number += 1;
        let id = now.number;
        let (tell, wait) = oneshot::channel();
        now.asks.push(Waiting {
            ask: Ask {
                id,
                host: b.host.clone(),
                question: b.question,
                prompt: readable(&b.prompt),
                again,
            },
            answer: tell,
        });
        (Asked { s: s.clone(), id }, wait)
    };
    news(&s);
    let said = wait.await.unwrap_or_default();
    drop(asked);
    let mut now = ssh.lock();
    let Some(a) = said else {
        if let Some(gave_up) = now.signing.get_mut(&b.host) {
            *gave_up = true;
        }
        return Err(ApiError::refused("the user gave up"));
    };
    if cfg!(windows) && b.question == Question::Password {
        now.kept.insert(key, a.clone());
    }
    Ok(Json(json!({ "answer": a })))
}

fn asked_before(runs: &mut Vec<(String, HashSet<String>)>, run: &str, prompt: &str) -> bool {
    if let Some((_, all)) = runs.iter_mut().find(|(r, _)| r == run) {
        return !all.insert(prompt.to_owned());
    }
    if runs.len() >= RUNS {
        runs.remove(0);
    }
    runs.push((run.to_owned(), HashSet::from([prompt.to_owned()])));
    false
}

/// Without what would move or colour the text around it.
fn readable(prompt: &str) -> String {
    prompt
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .take(LONGEST)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[derive(Deserialize)]
struct Answered {
    id: u64,
    /// `None` when the user gives up.
    answer: Option<String>,
}

async fn answer(State(s): State<AppState>, Json(b): Json<Answered>) -> ApiResult {
    if b.answer.as_ref().is_some_and(|a| a.contains(['\n', '\r'])) {
        return Err(ApiError::bad("an answer is one line"));
    }
    let w = {
        let mut now = s.0.ssh.lock();
        let at = now.asks.iter().position(|w| w.ask.id == b.id);
        at.map(|at| now.asks.remove(at))
    };
    let w = w.ok_or_else(|| ApiError::missing("ssh does not wait for that any more"))?;
    let _ = w.answer.send(b.answer);
    news(&s);
    Ok(Json(json!({})))
}

/// The user is not asked for a machine after this.
struct Signing {
    s: AppState,
    host: String,
}

impl Drop for Signing {
    fn drop(&mut self) {
        self.s.0.ssh.lock().signing.remove(&self.host);
    }
}

fn host_args(what: &str, host: &str) -> Vec<String> {
    ["host", "--json", what, "--", host]
        .map(str::to_owned)
        .into()
}

/// Signs in, and tells what the machine is as a check does.
pub(super) async fn sign_in(s: &AppState, host: &str) -> ApiResult {
    let ssh = &s.0.ssh;
    {
        let mut now = ssh.lock();
        if now.signing.contains_key(host) {
            return Err(ApiError::bad("you are signing in to it already"));
        }
        now.signing.insert(host.to_owned(), false);
    }
    let signing = Signing {
        s: s.clone(),
        host: host.to_owned(),
    };
    let env = vec![(ASK_TOKEN, ssh.token.clone())];
    let done = director(s, host_args("sign-in", host), env).await;
    let gave_up = ssh.lock().signing.get(host) == Some(&true);
    drop(signing);
    if let Err(e) = done {
        ssh.forget(host);
        return Err(if gave_up {
            ApiError::bad("The sign-in was cancelled.")
        } else {
            e
        });
    }
    ssh.lock().signed.insert(host.to_owned());
    let found = director(s, host_args("probe", host), vec![]).await;
    if cfg!(windows) && found.is_err() {
        // It let the user in and not the next one: it asks for something
        // that is good for once only.
        ssh.forget(host);
        return found.map_err(|e| {
            ApiError(
                e.0,
                format!(
                    "{host} let you in, but the next connection failed. On Windows, ssh cannot \
                     share a connection, so a machine that asks for a code each time cannot be \
                     used. A key in ssh-agent works. ({})",
                    e.1
                ),
            )
        });
    }
    found
}

pub(super) async fn sign_out(s: &AppState, host: &str) -> ApiResult {
    s.0.ssh.forget(host);
    director(s, host_args("sign-out", host), vec![]).await
}

/// Closes the connections the user signed in to here.
pub(super) async fn end(s: &AppState) {
    let all = std::mem::take(&mut s.0.ssh.lock().signed);
    for host in all {
        let _ = sign_out(s, &host).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_that_comes_twice_was_answered_wrong() {
        let mut runs = Vec::new();
        assert!(!asked_before(&mut runs, "1-0", "Password:"));
        assert!(!asked_before(&mut runs, "1-0", "Code:"));
        assert!(asked_before(&mut runs, "1-0", "Password:"));
        assert!(!asked_before(&mut runs, "1-1", "Password:"));
        for i in 0..2 * RUNS {
            asked_before(&mut runs, &format!("2-{i}"), "x");
        }
        assert_eq!(runs.len(), RUNS);
    }

    #[test]
    fn a_question_cannot_draw_on_the_screen() {
        assert_eq!(
            readable("\u{1b}[31mPassword\u{7}\nfor me: "),
            "[31mPassword\nfor me:"
        );
        assert_eq!(readable(&"x".repeat(9000)).len(), LONGEST);
    }

    #[test]
    fn only_what_is_kept_goes_to_commands() {
        let ssh = Ssh::new().expect("ssh");
        assert!(ssh.env().is_empty());
        for (h, p) in [("box", "a"), ("box", "b"), ("den", "a")] {
            ssh.lock()
                .kept
                .insert((h.into(), p.into()), "open sesame".into());
        }
        let env = ssh.env();
        assert_eq!(env[1], (KEPT, "box,den".to_owned()));
        assert!(env.iter().all(|(_, v)| !v.contains("sesame")));
        ssh.forget("box");
        assert_eq!(ssh.env()[1].1, "den");
    }
}
