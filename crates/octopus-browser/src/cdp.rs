//! One browser process and the connection it is driven over: the Chrome
//! DevTools Protocol on a loopback address whose port the browser picks.

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

/// How long a browser may take to start, and to answer.
const START: Duration = Duration::from_secs(30);
const ANSWER: Duration = Duration::from_secs(30);
/// A screenshot of a long page is one message.
const LARGEST: usize = 256 << 20;

/// What the browser says by itself.
#[derive(Clone, Debug)]
pub struct Event {
    /// Which one it is, counted from 1.
    pub number: u64,
    pub method: String,
    pub session: Option<String>,
    pub params: Value,
}

/// An answer, and how many events came before it.
type Answer = (Result<Value, String>, u64);
type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Answer>>>>;

/// A connection that can be shared. When the browser ends, everything that
/// waits is told so, and so is everything asked later.
#[derive(Clone)]
pub struct Cdp {
    out: mpsc::UnboundedSender<String>,
    waiting: Waiting,
    last: Arc<AtomicU64>,
    events: broadcast::Sender<Event>,
    ended: Arc<AtomicBool>,
}

const ENDED: &str = "The browser has ended";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Cdp {
    pub async fn connect(url: &str) -> Result<Self, String> {
        let config = WebSocketConfig::default()
            .max_message_size(Some(LARGEST))
            .max_frame_size(Some(LARGEST));
        let (ws, _) = tokio_tungstenite::connect_async_with_config(url, Some(config), true)
            .await
            .map_err(|e| format!("The browser cannot be reached: {e}"))?;
        let (mut to, mut from) = ws.split();
        let (out, mut queue) = mpsc::unbounded_channel::<String>();
        let waiting: Waiting = Arc::default();
        let (events, _) = broadcast::channel(4096);
        let cdp = Self {
            out,
            waiting: waiting.clone(),
            last: Arc::default(),
            events: events.clone(),
            ended: Arc::default(),
        };
        let ended = cdp.ended.clone();
        tokio::spawn(async move {
            while let Some(text) = queue.recv().await {
                if to.send(Message::text(text)).await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            let mut number = 0;
            while let Some(Ok(m)) = from.next().await {
                let Ok(text) = m.to_text() else { continue };
                let Ok(mut v) = serde_json::from_str::<Value>(text) else {
                    continue;
                };
                if let Some(id) = v["id"].as_u64() {
                    if let Some(w) = lock(&waiting).remove(&id) {
                        let answer = match v.get("error") {
                            Some(e) => {
                                Err(e["message"].as_str().unwrap_or("not possible").to_owned())
                            }
                            None => Ok(v["result"].take()),
                        };
                        let _ = w.send((answer, number));
                    }
                } else if let Some(method) = v["method"].as_str() {
                    number += 1;
                    let _ = events.send(Event {
                        number,
                        method: method.to_owned(),
                        session: v["sessionId"].as_str().map(str::to_owned),
                        params: v["params"].take(),
                    });
                }
            }
            // Dropping the senders tells everybody who waits, and the mark
            // whoever comes later.
            ended.store(true, Ordering::SeqCst);
            lock(&waiting).clear();
            let _ = events.send(Event {
                number: number + 1,
                method: "Octopus.ended".into(),
                session: None,
                params: Value::Null,
            });
        });
        Ok(cdp)
    }

    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Asks the browser, or one of its pages.
    pub async fn ask(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        self.ask_after(session, method, params).await.0
    }

    /// The same, with the number of the last event before the answer.
    pub async fn ask_after(&self, session: Option<&str>, method: &str, params: Value) -> Answer {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let mut m = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            m["sessionId"] = json!(s);
        }
        let (tell, told) = oneshot::channel();
        lock(&self.waiting).insert(id, tell);
        if self.ended.load(Ordering::SeqCst) || self.out.send(m.to_string()).is_err() {
            lock(&self.waiting).remove(&id);
            return (Err(ENDED.into()), 0);
        }
        match tokio::time::timeout(ANSWER, told).await {
            Ok(Ok((r, before))) => (r.map_err(|e| format!("{method}: {e}")), before),
            Ok(Err(_)) => (Err(ENDED.into()), 0),
            Err(_) => {
                lock(&self.waiting).remove(&id);
                (Err(format!("{method}: the page did not answer")), 0)
            }
        }
    }
}

/// A browser without a window. It ends with this value.
pub struct Process {
    child: tokio::process::Child,
}

impl Process {
    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    pub async fn end(&mut self) {
        if let Some(pid) = self.child.id() {
            octopus_tools::kill_tree(pid).await;
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
    }
}

/// Ends a browser that an Octopus left behind which was stopped the hard
/// way: it would keep the profile, and its memory. The address is one nobody
/// can guess, so what answers there is that browser.
pub async fn end_left(data: &Path) {
    let file = data.join("DevToolsActivePort");
    let Some(url) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| address(&t).map(|(port, path)| format!("ws://127.0.0.1:{port}{path}")))
    else {
        return;
    };
    let near = Duration::from_secs(3);
    if let Ok(Ok(cdp)) = tokio::time::timeout(near, Cdp::connect(&url)).await {
        let mut events = cdp.events();
        let _ = tokio::time::timeout(near, cdp.ask(None, "Browser.close", json!({}))).await;
        // Its files are free once the connection is gone.
        let _ = tokio::time::timeout(near, async {
            while let Ok(e) = events.recv().await {
                if e.method == "Octopus.ended" {
                    break;
                }
            }
        })
        .await;
    }
    let _ = std::fs::remove_file(&file);
}

/// With a window and without. Both have to keep cookies in the same way, or
/// one could not read what the other kept.
const BOTH: [&str; 6] = [
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-sync",
    "--metrics-recording-only",
    "--password-store=basic",
    "--use-mock-keychain",
];

/// How it is started. `data` is a profile of Octopus's own, never one of
/// the user's browser: a browser refuses to be driven over that anyway.
fn arguments(data: &Path, more: &[String]) -> Vec<String> {
    let mut a: Vec<String> = [
        "--headless=new",
        // The browser picks a free port and writes it into its folder. It
        // listens on this computer only, and refuses pages of the web.
        "--remote-debugging-port=0",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-features=Translate,MediaRouter,OptimizationHints",
        "--mute-audio",
        "--hide-scrollbars=false",
    ]
    .into_iter()
    .chain(BOTH)
    .map(str::to_owned)
    .collect();
    a.push(format!("--user-data-dir={}", data.display()));
    a.extend_from_slice(more);
    a.push("about:blank".into());
    a
}

/// With a window there is no port: nothing drives it, and a site sees a
/// browser like any other.
fn window_arguments(data: &Path, more: &[String], url: &str) -> Vec<String> {
    let mut a: Vec<String> = BOTH.map(str::to_owned).to_vec();
    a.push(format!("--user-data-dir={}", data.display()));
    a.extend_from_slice(more);
    a.push(url.to_owned());
    a
}

/// How long a browser may take to close by itself.
const CLOSES: Duration = Duration::from_secs(8);

/// A browser in a window, for the user alone.
pub struct Window {
    child: tokio::process::Child,
}

impl Window {
    pub fn open(program: &Path, data: &Path, more: &[String], url: &str) -> Result<Self, String> {
        std::fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
        let mut cmd = tokio::process::Command::new(program);
        for name in octopus_tools::given_names() {
            cmd.env_remove(name);
        }
        cmd.args(window_arguments(data, more, url))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(unix)]
        cmd.process_group(0);
        let child = cmd
            .spawn()
            .map_err(|e| format!("{} does not start: {e}", program.display()))?;
        Ok(Self { child })
    }

    /// Waits until the user has closed it.
    pub async fn closed(&mut self) {
        let _ = self.child.wait().await;
    }

    /// Closes it as the user would, so that it can write down what it has,
    /// and ends it if it does not follow.
    pub async fn close(&mut self) {
        let Some(pid) = self.child.id() else { return };
        #[cfg(windows)]
        let mut ask = {
            let mut c = tokio::process::Command::new("taskkill");
            c.args(["/PID", &pid.to_string()]);
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            c
        };
        #[cfg(not(windows))]
        let mut ask = {
            let mut c = tokio::process::Command::new("kill");
            c.args(["-TERM", &pid.to_string()]);
            c
        };
        ask.stdout(Stdio::null()).stderr(Stdio::null());
        // One that has no window cannot be asked.
        let asked = ask.status().await.is_ok_and(|s| s.success());
        if !asked
            || tokio::time::timeout(CLOSES, self.child.wait())
                .await
                .is_err()
        {
            octopus_tools::kill_tree(pid).await;
            let _ = tokio::time::timeout(Duration::from_secs(5), self.child.wait()).await;
        }
    }
}

/// Starts `program` with its data in `data`, and connects to it.
pub async fn start(program: &Path, data: &Path, more: &[String]) -> Result<(Process, Cdp), String> {
    std::fs::create_dir_all(data).map_err(|e| format!("{}: {e}", data.display()))?;
    let port_file = data.join("DevToolsActivePort");
    end_left(data).await;
    let mut cmd = tokio::process::Command::new(program);
    for name in octopus_tools::given_names() {
        cmd.env_remove(name);
    }
    cmd.args(arguments(data, more))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let child = cmd
        .spawn()
        .map_err(|e| format!("{} does not start: {e}", program.display()))?;
    let mut process = Process { child };
    let ready = tokio::time::timeout(START, async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&port_file)
                && let Some((port, path)) = address(&text)
            {
                return Ok(format!("ws://127.0.0.1:{port}{path}"));
            }
            if let Ok(Some(status)) = process.child.try_wait() {
                return Err(format!(
                    "The browser ended at once ({status}). Is its profile open elsewhere?"
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| "The browser did not start in half a minute".to_owned())
    .and_then(|r| r);
    let url = match ready {
        Ok(url) => url,
        Err(e) => {
            process.end().await;
            return Err(e);
        }
    };
    let cdp = Cdp::connect(&url).await?;
    Ok((process, cdp))
}

/// The two lines of `DevToolsActivePort`, once both are written.
fn address(text: &str) -> Option<(u16, &str)> {
    let (port, path) = text.split_once('\n')?;
    let path = path.trim();
    (path.starts_with("/devtools/browser/") && path.len() > 30)
        .then(|| port.trim().parse().ok())
        .flatten()
        .map(|p| (p, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_an_address_is_none() {
        let path = "/devtools/browser/0b1c2d3e-aaaa-bbbb-cccc-0123456789ab";
        assert_eq!(address(&format!("51234\n{path}")), Some((51234, path)));
        for t in [
            "",
            "51234",
            "51234\n",
            "51234\n/devtools/browser/",
            "x\n/devtools/browser/0b1c2d3e-aaaa-bbbb",
        ] {
            assert_eq!(address(t), None, "{t:?}");
        }
    }

    #[test]
    fn it_has_no_window_and_a_folder_of_its_own() {
        let a = arguments(Path::new("/x/y"), &["--proxy-server=socks5://h".into()]);
        assert!(a.contains(&"--headless=new".to_owned()));
        assert!(a.contains(&"--user-data-dir=/x/y".to_owned()));
        assert!(a.contains(&"--proxy-server=socks5://h".to_owned()));
        assert_eq!(a.last().map(String::as_str), Some("about:blank"));
    }

    #[test]
    fn nothing_drives_one_with_a_window() {
        let a = window_arguments(Path::new("/x/y"), &[], "https://shop.example/");
        assert!(
            !a.iter()
                .any(|a| a.contains("remote") || a.contains("headless"))
        );
        assert!(BOTH.iter().all(|b| a.iter().any(|a| a == b)));
        assert_eq!(a.last().map(String::as_str), Some("https://shop.example/"));
    }
}
