//! The browser that Director's app shows and agents use (rows O-E01 to
//! O-E05). It is a Chromium of the user's computer without a window: the app
//! gets its picture, and people and agents work in the same tabs.

pub mod cdp;
pub mod cookies;
pub mod desk;
pub mod find;
pub mod input;
pub mod read;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use cdp::{Cdp, Event, Process};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};

/// What is kept of a page's console and of its requests.
const KEPT: usize = 300;
/// What the browser said is taken in at once, so this is never reached.
const KNOWN: Duration = Duration::from_secs(5);
/// Tabs of one browser, so that a page cannot open them without end.
const TABS: usize = 60;
/// How large a tab is until somebody shows it.
const SIZE: (u32, u32) = (1280, 800);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How a page is shown: its size, and whether it is told it is a phone.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub mobile: bool,
    /// How many dots of the picture one of the page takes: the screen's
    /// sharpness times how far somebody has zoomed in.
    #[serde(default = "plain")]
    pub scale: f64,
}

/// What a picture or a PDF of a page is, out of its base64.
pub fn bytes(base64: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(base64)
        .map_err(|e| e.to_string())
}

const fn plain() -> f64 {
    1.0
}

/// A question a page asks with `confirm`, `prompt` or `alert`. The page
/// stands still until it is answered.
#[derive(Clone, Debug, Serialize)]
pub struct Question {
    pub kind: String,
    pub text: String,
}

/// A tab as the app and agents see it.
#[derive(Clone, Debug, Serialize)]
pub struct TabInfo {
    pub id: String,
    /// Whose it is: the workspace it was opened in.
    pub place: String,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
    pub size: Size,
    /// The size was chosen and does not follow the tile.
    pub fixed: bool,
    pub question: Option<Question>,
    /// Why the page did not load.
    pub failed: Option<String>,
    /// It asked for a passkey, which only a browser in a window can give.
    pub passkey: bool,
}

struct State {
    info: TabInfo,
    names: read::Names,
    seen: Vec<String>,
    console: VecDeque<Value>,
    network: VecDeque<Value>,
    /// The main frame, whose requests say whether the page loaded.
    frame: String,
    /// Which loading of a page it shows.
    loader: String,
}

struct Tab {
    session: String,
    target: String,
    state: Mutex<State>,
    /// The newest picture, as JPEG in base64.
    picture: watch::Sender<Option<Arc<str>>>,
    viewers: AtomicUsize,
    /// Held while the picture starts or stops.
    drawing: tokio::sync::Mutex<()>,
    /// It tells what happens in it. Before, what is done to it goes unseen.
    ready: AtomicBool,
}

struct Inner {
    cdp: Cdp,
    /// What the browser says it is.
    agent: String,
    files: Option<PathBuf>,
    downloads: Mutex<Vec<desk::Download>>,
    ended: AtomicBool,
    process: tokio::sync::Mutex<Process>,
    tabs: Mutex<BTreeMap<u64, Arc<Tab>>>,
    last: AtomicU64,
    changed: broadcast::Sender<()>,
    /// The last event that was taken in.
    known: watch::Sender<u64>,
}

#[derive(Clone)]
pub struct Browser(Arc<Inner>);

/// How a page is clicked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Click {
    #[default]
    Left,
    Right,
    Double,
}

/// What `wait` waits for.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Until {
    Text(String),
    Gone(String),
    Url(String),
    Loaded,
}

type Done<T = ()> = Result<T, String>;

impl Browser {
    /// Starts `program` with the profile in `data`. Without a folder for
    /// `files`, pages cannot give any.
    pub async fn start(
        program: &Path,
        data: &Path,
        more: &[String],
        files: Option<&Path>,
    ) -> Done<Self> {
        let (process, cdp) = cdp::start(program, data, more).await?;
        let (changed, _) = broadcast::channel(64);
        let events = cdp.events();
        let v = cdp.ask(None, "Browser.getVersion", json!({})).await?;
        let b = Self(Arc::new(Inner {
            cdp: cdp.clone(),
            agent: v["userAgent"].as_str().unwrap_or_default().to_owned(),
            files: files.map(Path::to_owned),
            downloads: Mutex::default(),
            ended: AtomicBool::new(false),
            process: tokio::sync::Mutex::new(process),
            tabs: Mutex::default(),
            last: AtomicU64::new(0),
            changed,
            known: watch::channel(0).0,
        }));
        tokio::spawn(follow(Arc::downgrade(&b.0), events));
        // Every new page waits until it is set up, also one a page opens.
        cdp.ask(
            None,
            "Target.setAutoAttach",
            json!({
                "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true,
                "filter": [{"type": "page"}, {"exclude": true}],
            }),
        )
        .await?;
        // A file gets a name nobody chose, until somebody wants to have it.
        let how = match files {
            Some(f) => {
                std::fs::create_dir_all(f).map_err(|e| format!("{}: {e}", f.display()))?;
                json!({"behavior": "allowAndName", "downloadPath": f, "eventsEnabled": true})
            }
            None => json!({"behavior": "deny"}),
        };
        cdp.ask(None, "Browser.setDownloadBehavior", how).await?;
        Ok(b)
    }

    /// Tells when tabs came, went or changed.
    pub fn changes(&self) -> broadcast::Receiver<()> {
        self.0.changed.subscribe()
    }

    pub async fn end(&self) {
        let _ = tokio::time::timeout(
            Duration::from_secs(3),
            self.0.cdp.ask(None, "Browser.close", json!({})),
        )
        .await;
        self.0.process.lock().await.end().await;
    }

    pub async fn alive(&self) -> bool {
        self.0
            .cdp
            .ask(None, "Browser.getVersion", json!({}))
            .await
            .is_ok()
    }

    /// Whether the process is gone.
    pub fn ended(&self) -> bool {
        self.0.ended.load(Ordering::SeqCst)
    }

    /// Whether somebody looks at a tab.
    pub fn watched(&self, id: &str) -> bool {
        self.tab(id)
            .is_ok_and(|t| t.viewers.load(Ordering::SeqCst) > 0)
    }

    pub fn downloads(&self) -> Vec<desk::Download> {
        lock(&self.0.downloads).clone()
    }

    /// Stops a file that still comes, and removes it. False when it is not
    /// one of this browser's.
    pub async fn drop_download(&self, id: &str) -> Done<bool> {
        let found = lock(&self.0.downloads).iter().find(|d| d.id == id).cloned();
        let Some(d) = found else { return Ok(false) };
        if d.state == "running" {
            self.0
                .cdp
                .ask(None, "Browser.cancelDownload", json!({"guid": id}))
                .await?;
        }
        lock(&self.0.downloads).retain(|d| d.id != id);
        let _ = std::fs::remove_file(&d.file);
        Ok(true)
    }

    fn tab(&self, id: &str) -> Done<Arc<Tab>> {
        id.strip_prefix('t')
            .and_then(|n| n.parse().ok())
            .and_then(|n: u64| lock(&self.0.tabs).get(&n).cloned())
            .ok_or_else(|| format!("There is no tab {id}"))
    }

    /// The tabs of a place, the oldest first.
    pub fn tabs(&self, place: Option<&str>) -> Vec<TabInfo> {
        lock(&self.0.tabs)
            .values()
            .map(|t| lock(&t.state).info.clone())
            .filter(|i| !i.place.is_empty() && place.is_none_or(|p| p == i.place))
            .collect()
    }

    pub fn info(&self, id: &str) -> Done<TabInfo> {
        Ok(lock(&self.tab(id)?.state).info.clone())
    }

    /// Opens a tab in `place` at `url`, which [`input::address`] made or
    /// Director's server.
    pub async fn open(&self, place: &str, url: &str) -> Done<TabInfo> {
        if lock(&self.0.tabs).len() >= TABS {
            return Err(format!("{TABS} tabs are open. Close some first"));
        }
        let r = self
            .0
            .cdp
            .ask(None, "Target.createTarget", json!({"url": "about:blank"}))
            .await?;
        let target = r["targetId"].as_str().unwrap_or_default().to_owned();
        let found = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let t = lock(&self.0.tabs)
                    .values()
                    .find(|t| t.target == target && t.ready.load(Ordering::SeqCst))
                    .cloned();
                if let Some(t) = t {
                    return t;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .map_err(|_| "The browser did not open a tab".to_owned())?;
        let id = {
            let mut s = lock(&found.state);
            s.info.place = place.to_owned();
            s.info.id.clone()
        };
        if url != "about:blank" {
            self.go(&id, url).await?;
        }
        let _ = self.0.changed.send(());
        self.info(&id)
    }

    pub async fn close(&self, id: &str) -> Done {
        let t = self.tab(id)?;
        self.0
            .cdp
            .ask(None, "Target.closeTarget", json!({"targetId": t.target}))
            .await?;
        self.0.forget(&t.target);
        Ok(())
    }

    /// Asks a page. What the browser said before its answer is known by then:
    /// that there is another page now, above all.
    async fn ask(&self, t: &Tab, method: &str, params: Value) -> Done<Value> {
        let (r, before) = self.0.cdp.ask_after(Some(&t.session), method, params).await;
        let mut known = self.0.known.subscribe();
        // It fails when the browser has ended, which the next question says.
        let _ = tokio::time::timeout(KNOWN, known.wait_for(|n| *n >= before)).await;
        r
    }

    /// Runs `expression` in the page and gives what it gives, as JSON.
    pub async fn run(&self, id: &str, expression: &str) -> Done<Value> {
        let t = self.tab(id)?;
        self.eval(&t, expression).await
    }

    async fn eval(&self, t: &Tab, expression: &str) -> Done<Value> {
        let mut r = self
            .ask(
                t,
                "Runtime.evaluate",
                json!({
                    "expression": expression, "awaitPromise": true,
                    "returnByValue": true, "userGesture": true,
                }),
            )
            .await?;
        if let Some(e) = r.get("exceptionDetails") {
            return Err(e["exception"]["description"]
                .as_str()
                .or(e["text"].as_str())
                .unwrap_or("The page refused it")
                .to_owned());
        }
        Ok(r["result"]["value"].take())
    }

    pub async fn go(&self, id: &str, url: &str) -> Done {
        let t = self.tab(id)?;
        lock(&t.state).info.failed = None;
        let r = self.ask(&t, "Page.navigate", json!({"url": url})).await?;
        if let Some(e) = r["errorText"].as_str() {
            // One that became a file is no failure.
            if e != "net::ERR_ABORTED" {
                lock(&t.state).info.failed = Some(why(e));
                let _ = self.0.changed.send(());
            }
            return Ok(());
        }
        // Until the old page is gone, what comes next would be done to it.
        if let Some(l) = r["loaderId"].as_str() {
            let _ = tokio::time::timeout(Duration::from_secs(10), async {
                while lock(&t.state).loader != l {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
        }
        Ok(())
    }

    /// Back (-1) or forward (1).
    pub async fn step(&self, id: &str, by: i64) -> Done {
        let t = self.tab(id)?;
        let h = self.ask(&t, "Page.getNavigationHistory", json!({})).await?;
        let at = h["currentIndex"].as_i64().unwrap_or(0) + by;
        let entry = usize::try_from(at)
            .ok()
            .and_then(|i| h["entries"].get(i))
            .ok_or("There is no page that way")?;
        self.ask(
            &t,
            "Page.navigateToHistoryEntry",
            json!({"entryId": entry["id"]}),
        )
        .await
        .map(drop)
    }

    pub async fn reload(&self, id: &str, hard: bool) -> Done {
        let t = self.tab(id)?;
        lock(&t.state).info.failed = None;
        self.ask(&t, "Page.reload", json!({"ignoreCache": hard}))
            .await
            .map(drop)
    }

    pub async fn stop(&self, id: &str) -> Done {
        let t = self.tab(id)?;
        self.ask(&t, "Page.stopLoading", json!({})).await.map(drop)
    }

    /// Sets the size. `fixed` keeps it whatever tile the tab is shown in.
    pub async fn resize(&self, id: &str, size: Size, fixed: bool) -> Done {
        let t = self.tab(id)?;
        let size = Size {
            width: size.width.clamp(200, 4096),
            height: size.height.clamp(200, 4096),
            scale: if size.scale.is_finite() {
                size.scale.clamp(0.25, 5.0)
            } else {
                1.0
            },
            ..size
        };
        {
            let mut s = lock(&t.state);
            if !fixed && s.info.size == size && !s.info.fixed {
                return Ok(());
            }
            (s.info.size, s.info.fixed) = (size, fixed);
        }
        set_size(&self.0.cdp, &t.session, size, &self.0.agent).await?;
        if t.viewers.load(Ordering::SeqCst) > 0 {
            self.show(&t, size).await?;
        }
        let _ = self.0.changed.send(());
        Ok(())
    }

    /// A part of the page in words: what is in `of`, a name of a snapshot or
    /// a CSS selector, so many levels deep.
    pub async fn part(
        &self,
        id: &str,
        of: Option<&str>,
        depth: Option<usize>,
        usable: bool,
    ) -> Done<Vec<String>> {
        let t = self.tab(id)?;
        let within = match of {
            Some(what) => {
                let mut p = self.node(&t, what).await?;
                p["depth"] = json!(-1);
                p["pierce"] = json!(true);
                let r = self.ask(&t, "DOM.describeNode", p).await?;
                Some(nodes_in(&r["node"]))
            }
            None => None,
        };
        let tree = self
            .ask(&t, "Accessibility.getFullAXTree", json!({}))
            .await?;
        let part = read::Part {
            usable,
            depth,
            within,
        };
        let mut s = lock(&t.state);
        Ok(read::lines(&tree, &mut s.names, &part))
    }

    /// How wide the page is and how wide it would like to be.
    pub async fn widths(&self, id: &str) -> Done<Value> {
        let t = self.tab(id)?;
        self.eval(
            &t,
            "({ has: innerWidth, wants: Math.max(document.documentElement?.scrollWidth ?? 0, document.body?.scrollWidth ?? 0) })",
        )
        .await
    }

    /// The page in words. With `delta`, only what changed since the last one.
    pub async fn snapshot(&self, id: &str, usable: bool, delta: bool) -> Done<Vec<String>> {
        let t = self.tab(id)?;
        let tree = self
            .ask(&t, "Accessibility.getFullAXTree", json!({}))
            .await?;
        let mut s = lock(&t.state);
        let part = read::Part {
            usable,
            ..read::Part::default()
        };
        let now = read::lines(&tree, &mut s.names, &part);
        if usable {
            return Ok(now);
        }
        let before = std::mem::replace(&mut s.seen, now.clone());
        Ok(if delta && !before.is_empty() {
            read::changes(&before, &now)
        } else {
            now
        })
    }

    /// The node that a name of the snapshot or a CSS selector stands for.
    async fn node(&self, t: &Tab, what: &str) -> Done<Value> {
        let named = lock(&t.state).names.node(what);
        if let Some(n) = named {
            return Ok(json!({"backendNodeId": n}));
        }
        let looks_named = what
            .trim_start_matches('@')
            .strip_prefix('e')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if looks_named {
            return Err(format!(
                "{what} is not on this page. Take a new snapshot for the names it has now"
            ));
        }
        let r = self
            .ask(
                t,
                "Runtime.evaluate",
                json!({"expression": format!("document.querySelector({})", json!(what))}),
            )
            .await?;
        match r["result"]["objectId"].as_str() {
            Some(o) => Ok(json!({"objectId": o})),
            None => Err(format!("Nothing on this page is {what}")),
        }
    }

    /// Where the middle of a node is, brought into view.
    async fn middle(&self, t: &Tab, node: &Value) -> Done<(f64, f64)> {
        let gone = |e: String| {
            if e.contains("node") {
                "It is no longer on the page. Take a new snapshot".to_owned()
            } else {
                e
            }
        };
        self.ask(t, "DOM.scrollIntoViewIfNeeded", node.clone())
            .await
            .map_err(gone)?;
        let q = self
            .ask(t, "DOM.getContentQuads", node.clone())
            .await
            .map_err(gone)?;
        let q: Vec<f64> = q["quads"][0]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        if q.len() != 8 {
            return Err("It is on the page but not shown".into());
        }
        let mean = |from: usize| (0..4).map(|i| q[from + i * 2]).sum::<f64>() / 4.0;
        Ok((mean(0), mean(1)))
    }

    /// Where to point for `what`. When another page came while it was looked
    /// for, that place is one of the new page, and it is refused.
    async fn place(&self, t: &Tab, what: &str) -> Done<(f64, f64)> {
        let loader = || lock(&t.state).loader.clone();
        let before = loader();
        let node = self.node(t, what).await?;
        let at = self.middle(t, &node).await?;
        if before.is_empty() || loader() == before {
            Ok(at)
        } else {
            Err("Another page came meanwhile. Take a new snapshot".into())
        }
    }

    pub async fn click(&self, id: &str, what: &str, how: Click) -> Done {
        let t = self.tab(id)?;
        let (x, y) = self.place(&t, what).await?;
        let button = if how == Click::Right { "right" } else { "left" };
        let mouse = |kind: &str, count: u32| {
            json!({
                "type": kind, "x": x, "y": y, "clickCount": count,
                "button": if kind == "mouseMoved" { "none" } else { button },
            })
        };
        self.mouse(&t, mouse("mouseMoved", 0)).await?;
        for n in 1..=if how == Click::Double { 2 } else { 1 } {
            self.mouse(&t, mouse("mousePressed", n)).await?;
            self.mouse(&t, mouse("mouseReleased", n)).await?;
        }
        Ok(())
    }

    /// A page that asks a question answers no more until it is answered, so
    /// a click that led to one is not waited for.
    async fn mouse(&self, t: &Tab, params: Value) -> Done {
        let asked = async {
            loop {
                if lock(&t.state).info.question.is_some() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::select! {
            r = self.ask(t, "Input.dispatchMouseEvent", params) => r.map(drop),
            () = asked => Ok(()),
        }
    }

    pub async fn hover(&self, id: &str, what: &str) -> Done {
        let t = self.tab(id)?;
        let (x, y) = self.place(&t, what).await?;
        self.mouse(
            &t,
            json!({"type": "mouseMoved", "x": x, "y": y, "button": "none"}),
        )
        .await
    }

    /// Calls a function on a node, which is `this` in it.
    async fn call(&self, t: &Tab, node: &Value, function: &str, args: Value) -> Done<Value> {
        let object =
            match node["objectId"].as_str() {
                Some(o) => o.to_owned(),
                None => {
                    self.ask(t, "DOM.resolveNode", node.clone())
                        .await
                        .map_err(|_| {
                            "It is no longer on the page. Take a new snapshot".to_owned()
                        })?["object"]["objectId"]
                        .as_str()
                        .ok_or("It is no longer on the page. Take a new snapshot")?
                        .to_owned()
                }
            };
        let mut r = self
            .ask(
                t,
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object, "functionDeclaration": function,
                    "arguments": [{"value": args}], "returnByValue": true, "userGesture": true,
                    "awaitPromise": true,
                }),
            )
            .await?;
        if let Some(e) = r.get("exceptionDetails") {
            return Err(e["exception"]["description"]
                .as_str()
                .unwrap_or("The page refused it")
                .lines()
                .next()
                .unwrap_or_default()
                .trim_start_matches("Error: ")
                .to_owned());
        }
        Ok(r["result"]["value"].take())
    }

    /// Puts `text` into a field in place of what is there, or chooses it in
    /// a list, or sets a checkbox with `true` and `false`.
    pub async fn fill(&self, id: &str, what: &str, text: &str) -> Done {
        let t = self.tab(id)?;
        let node = self.node(&t, what).await?;
        let typed = self.call(&t, &node, FILL, json!(text)).await?;
        if typed == json!("type") {
            if text.is_empty() {
                for k in input::key("Delete")? {
                    self.ask(&t, "Input.dispatchKeyEvent", k).await?;
                }
            } else {
                self.ask(&t, "Input.insertText", json!({"text": text}))
                    .await?;
            }
        }
        Ok(())
    }

    /// Types where the cursor is.
    pub async fn write(&self, id: &str, text: &str) -> Done {
        let t = self.tab(id)?;
        self.ask(&t, "Input.insertText", json!({"text": text}))
            .await
            .map(drop)
    }

    pub async fn press(&self, id: &str, key: &str) -> Done {
        let t = self.tab(id)?;
        for k in input::key(key)? {
            self.ask(&t, "Input.dispatchKeyEvent", k).await?;
        }
        Ok(())
    }

    /// Scrolls the page, or what the node is in, by pixels.
    pub async fn scroll(&self, id: &str, what: Option<&str>, dx: f64, dy: f64) -> Done {
        let t = self.tab(id)?;
        let (x, y) = match what {
            Some(w) => {
                let n = self.node(&t, w).await?;
                self.middle(&t, &n).await?
            }
            None => {
                let s = lock(&t.state).info.size;
                (f64::from(s.width) / 2.0, f64::from(s.height) / 2.0)
            }
        };
        self.mouse(
            &t,
            json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy}),
        )
        .await
    }

    pub async fn wait(&self, id: &str, until: &Until, limit: Duration) -> Done {
        let t = self.tab(id)?;
        let holds = async {
            loop {
                let yes = match until {
                    Until::Url(u) => lock(&t.state).info.url.contains(u.as_str()),
                    // Asked of the page itself: what it told may come later.
                    Until::Loaded => self
                        .eval(&t, "document.readyState")
                        .await
                        .is_ok_and(|v| v == json!("complete")),
                    Until::Text(x) | Until::Gone(x) => {
                        let there = self
                            .eval(
                                &t,
                                &format!("(document.body?.innerText ?? '').includes({})", json!(x)),
                            )
                            .await;
                        // Between two pages there is nothing to ask.
                        let want = matches!(until, Until::Text(_));
                        there.is_ok_and(|v| v == json!(want))
                    }
                };
                if yes {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::time::timeout(limit, holds)
            .await
            .map_err(|_| format!("It did not happen in {} seconds", limit.as_secs_f64()))
    }

    /// A picture as PNG in base64: what is shown, the whole page, or a node.
    pub async fn picture(&self, id: &str, whole: bool, what: Option<&str>) -> Done<String> {
        let t = self.tab(id)?;
        let mut p = json!({"format": "png"});
        if let Some(w) = what {
            let node = self.node(&t, w).await?;
            self.middle(&t, &node).await?;
            let b = self.call(&t, &node, BOX, Value::Null).await?;
            p["clip"] = json!({"x": b[0], "y": b[1], "width": b[2], "height": b[3], "scale": 1});
            p["captureBeyondViewport"] = json!(true);
        } else if whole {
            let m = self.ask(&t, "Page.getLayoutMetrics", json!({})).await?;
            let c = &m["cssContentSize"];
            // A page without an end would be a picture without one.
            let height = c["height"].as_f64().unwrap_or(0.0).min(16_000.0);
            p["clip"] = json!({"x": 0, "y": 0, "width": c["width"], "height": height, "scale": 1});
            p["captureBeyondViewport"] = json!(true);
        }
        let mut r = self.ask(&t, "Page.captureScreenshot", p).await?;
        match r["data"].take() {
            Value::String(s) => Ok(s),
            _ => Err("The page gave no picture".into()),
        }
    }

    pub async fn pdf(&self, id: &str) -> Done<String> {
        let t = self.tab(id)?;
        let mut r = self
            .ask(&t, "Page.printToPDF", json!({"printBackground": true}))
            .await?;
        match r["data"].take() {
            Value::String(s) => Ok(s),
            _ => Err("The page gave no document".into()),
        }
    }

    pub fn console(&self, id: &str) -> Done<Vec<Value>> {
        Ok(lock(&self.tab(id)?.state).console.iter().cloned().collect())
    }

    pub fn network(&self, id: &str) -> Done<Vec<Value>> {
        Ok(lock(&self.tab(id)?.state).network.iter().cloned().collect())
    }

    pub async fn answer(&self, id: &str, yes: bool, text: Option<&str>) -> Done {
        let t = self.tab(id)?;
        if lock(&t.state).info.question.is_none() {
            return Err("The page asks nothing".into());
        }
        self.ask(
            &t,
            "Page.handleJavaScriptDialog",
            json!({"accept": yes, "promptText": text.unwrap_or_default()}),
        )
        .await
        .map(drop)
    }

    /// What is at a point, for somebody who points at it: its source, how
    /// it looks, where it is, and where in the code it comes from when the
    /// page was built to say so.
    pub async fn at(&self, id: &str, x: f64, y: f64) -> Done<Value> {
        let t = self.tab(id)?;
        self.eval(&t, &format!("({PICK})({x}, {y})")).await
    }

    /// What the pointer is over: the shape it has there and where a link
    /// leads.
    pub async fn under(&self, id: &str, x: f64, y: f64) -> Done<Value> {
        let t = self.tab(id)?;
        self.eval(&t, &format!("({UNDER})({x}, {y})")).await
    }

    /// Finds words on the page and shows them. False when there are none.
    pub async fn find(&self, id: &str, text: &str, back: bool) -> Done<bool> {
        let t = self.tab(id)?;
        let r = self
            .eval(
                &t,
                &format!("window.find({}, false, {back}, true)", json!(text)),
            )
            .await?;
        Ok(r == json!(true))
    }

    /// The events of a pointer and a keyboard, as the app passes them on.
    /// Only these two methods, with the values a person can cause.
    pub async fn pass(&self, id: &str, event: &Pass) -> Done {
        let t = self.tab(id)?;
        match event {
            Pass::Mouse(m) => {
                self.mouse(
                    &t,
                    json!({
                        "type": m.kind.name(), "x": m.x, "y": m.y, "modifiers": m.held,
                        "button": m.button.as_deref().filter(|b| ["left", "middle", "right"].contains(b)).unwrap_or("none"),
                        "buttons": m.buttons, "clickCount": m.count,
                        "deltaX": m.dx, "deltaY": m.dy,
                    }),
                )
                .await
            }
            Pass::Key(k) => {
                for k in input::key(k)? {
                    self.ask(&t, "Input.dispatchKeyEvent", k).await?;
                }
                Ok(())
            }
            Pass::Text(x) => self
                .ask(&t, "Input.insertText", json!({"text": x}))
                .await
                .map(drop),
        }
    }

    /// The live picture. It is drawn for as long as somebody has this.
    pub async fn watch(&self, id: &str) -> Done<Watching> {
        let t = self.tab(id)?;
        let size = lock(&t.state).info.size;
        let picture = t.picture.subscribe();
        let w = Watching {
            browser: self.clone(),
            tab: t.clone(),
            picture,
        };
        t.viewers.fetch_add(1, Ordering::SeqCst);
        self.show(&t, size).await?;
        Ok(w)
    }

    async fn show(&self, t: &Tab, size: Size) -> Done {
        let _alone = t.drawing.lock().await;
        // Chromium refuses to start one that runs, and one that runs keeps
        // its size. A second viewer gets a whole picture this way, too.
        let _ = self.ask(t, "Page.stopScreencast", json!({})).await;
        // The one that is shown is the one that draws.
        self.ask(t, "Page.bringToFront", json!({})).await?;
        self.ask(
            t,
            "Page.startScreencast",
            json!({
                "format": "jpeg", "quality": 80, "everyNthFrame": 1,
                "maxWidth": dots(size.width, size.scale), "maxHeight": dots(size.height, size.scale),
            }),
        )
        .await
        .map(drop)
    }

    /// Takes the cookies out that `which` names.
    pub async fn drop_cookies(&self, which: impl Fn(&Value) -> bool) -> Done<usize> {
        let mut r = self
            .0
            .cdp
            .ask(None, "Storage.getCookies", json!({}))
            .await?;
        let Value::Array(all) = r["cookies"].take() else {
            return Ok(0);
        };
        let (gone, stay): (Vec<Value>, Vec<Value>) = all.into_iter().partition(|c| which(c));
        if gone.is_empty() {
            return Ok(0);
        }
        // One cannot be taken out by itself without a page, so all go and
        // those that stay come back.
        self.0
            .cdp
            .ask(None, "Storage.clearCookies", json!({}))
            .await?;
        if !stay.is_empty() {
            let stay: Vec<Value> = stay.into_iter().map(again).collect();
            self.put_cookies(&stay).await?;
        }
        Ok(gone.len())
    }

    /// How many cookies each site has.
    pub async fn sites(&self) -> Done<BTreeMap<String, usize>> {
        let r = self
            .0
            .cdp
            .ask(None, "Storage.getCookies", json!({}))
            .await?;
        let mut out = BTreeMap::new();
        for c in r["cookies"].as_array().into_iter().flatten() {
            *out.entry(cookies::site(c)).or_default() += 1;
        }
        Ok(out)
    }

    /// Puts cookies into the profile, in the way the protocol names them.
    pub async fn put_cookies(&self, cookies: &[Value]) -> Done {
        self.0
            .cdp
            .ask(None, "Storage.setCookies", json!({ "cookies": cookies }))
            .await
            .map(drop)
    }
}

/// A cookie as it was read, in the form it is put back.
fn again(mut c: Value) -> Value {
    if let Some(m) = c.as_object_mut() {
        if m.get("session") == Some(&json!(true)) {
            m.remove("expires");
        }
        m.remove("size");
        m.remove("session");
    }
    c
}

/// Something a person does to the picture of a page.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pass {
    Mouse(Mouse),
    Key(String),
    Text(String),
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum MouseKind {
    Move,
    Down,
    Up,
    Wheel,
}

impl MouseKind {
    fn name(self) -> &'static str {
        match self {
            Self::Move => "mouseMoved",
            Self::Down => "mousePressed",
            Self::Up => "mouseReleased",
            Self::Wheel => "mouseWheel",
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct Mouse {
    pub kind: MouseKind,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub button: Option<String>,
    #[serde(default)]
    pub buttons: u8,
    #[serde(default)]
    pub count: u8,
    #[serde(default)]
    pub held: u8,
    #[serde(default)]
    pub dx: f64,
    #[serde(default)]
    pub dy: f64,
}

/// Somebody who looks at a tab. When the last one goes, nothing is drawn.
pub struct Watching {
    browser: Browser,
    tab: Arc<Tab>,
    picture: watch::Receiver<Option<Arc<str>>>,
}

impl Watching {
    /// The next picture, or none when the tab is closed. Pictures that came
    /// while nobody asked are left out, except the newest.
    pub async fn next(&mut self) -> Option<Arc<str>> {
        loop {
            self.picture.changed().await.ok()?;
            if let Some(p) = self.picture.borrow_and_update().clone() {
                return Some(p);
            }
        }
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        if self.tab.viewers.fetch_sub(1, Ordering::SeqCst) == 1 {
            let (b, t) = (self.browser.clone(), self.tab.clone());
            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn(async move {
                    let _alone = t.drawing.lock().await;
                    if t.viewers.load(Ordering::SeqCst) == 0 {
                        let _ = b.ask(&t, "Page.stopScreencast", json!({})).await;
                    }
                });
            }
        }
    }
}

/// Selects what is in a field, so that typing takes its place.
const FILL: &str = r#"function (text) {
  if (this.disabled || this.readOnly) throw new Error("It cannot be changed");
  const tell = () => { for (const e of ["input", "change"]) this.dispatchEvent(new Event(e, { bubbles: true })); };
  if (this instanceof HTMLSelectElement) {
    const o = [...this.options].find((o) => o.value === text) ?? [...this.options].find((o) => o.text.trim() === text.trim());
    if (!o) throw new Error("There is no such choice. There are: " + [...this.options].map((o) => o.text.trim()).slice(0, 40).join(", "));
    this.value = o.value;
    tell();
    return "done";
  }
  if (this instanceof HTMLInputElement && ["checkbox", "radio"].includes(this.type)) {
    if (this.checked !== (text === "true")) this.click();
    return "done";
  }
  if (this instanceof HTMLInputElement && this.type === "file") throw new Error("Files cannot be given to a page this way");
  if (this instanceof HTMLInputElement && ["date", "time", "datetime-local", "month", "week", "color", "range"].includes(this.type)) {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(this, text);
    tell();
    return "done";
  }
  this.focus();
  if (typeof this.select === "function") this.select();
  else if (this.isContentEditable) getSelection().selectAllChildren(this);
  else throw new Error("Nothing can be typed into it");
  return "type";
}"#;

/// Where a node is on the whole page.
const BOX: &str = r#"function () {
  const r = this.getBoundingClientRect();
  return [r.x + scrollX, r.y + scrollY, Math.max(1, r.width), Math.max(1, r.height)];
}"#;

const UNDER: &str = r#"(x, y) => {
  const e = document.elementFromPoint(x, y);
  if (!e) return { cursor: "default", link: null };
  const set = getComputedStyle(e).cursor;
  const field = e.closest("input, textarea, [contenteditable]");
  const types = field && !["button", "submit", "reset", "checkbox", "radio", "range", "color", "file"].includes(field.type);
  const link = e.closest("a[href]");
  return { cursor: set !== "auto" ? set : types ? "text" : link ? "pointer" : "default", link: link ? link.href.slice(0, 500) : null };
}"#;

const PICK: &str = include_str!("pick.js");

/// All nodes of a described part of a document, by their numbers.
fn nodes_in(top: &Value) -> std::collections::HashSet<i64> {
    let mut out = std::collections::HashSet::new();
    // By hand and not by recursion, as a page can be nested as it likes.
    let mut todo = vec![top];
    while let Some(n) = todo.pop() {
        out.extend(n["backendNodeId"].as_i64());
        for k in ["children", "shadowRoots", "pseudoElements"] {
            todo.extend(n[k].as_array().into_iter().flatten());
        }
        todo.extend(n.get("contentDocument"));
    }
    out
}

const RENAMED: &str = "directorRenamed";
/// Tells when a page is called something else, as many are long after they
/// loaded. The browser itself does not say so. At most four times a second.
const TITLE: &str = r#"(() => {
  if (top !== self) return;
  let was, soon;
  const look = () => {
    soon = 0;
    if (document.title !== was) directorRenamed((was = document.title));
  };
  const see = () => {
    was = document.title;
    if (document.head)
      new MutationObserver(() => (soon ||= setTimeout(look, 250)))
        .observe(document.head, { childList: true, characterData: true, subtree: true });
  };
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", see, { once: true });
  else see();
})()"#;

const PASSKEY: &str = "directorPasskey";
/// Tells when a page asks for a passkey. Nobody could answer it here, and
/// the page would only seem to do nothing. One that merely offers passkeys
/// in a field for a name (`conditional`) does not wait for one.
const ASKS: &str = r#"(() => {
  const tell = globalThis.directorPasskey;
  delete globalThis.directorPasskey;
  const c = globalThis.CredentialsContainer?.prototype;
  if (!c || typeof tell !== "function") return;
  for (const name of ["get", "create"]) {
    const was = c[name];
    c[name] = {
      [name](options) {
        if (options?.publicKey && options.mediation !== "conditional") tell("");
        return was.apply(this, arguments);
      },
    }[name];
  }
})()"#;

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn dots(length: u32, scale: f64) -> u32 {
    (f64::from(length) * scale).ceil().min(8192.0) as u32
}

/// What a failure is called by people.
fn why(error: &str) -> String {
    let e = error.trim_start_matches("net::");
    match e {
        "ERR_CONNECTION_REFUSED" => "Nothing answers at this address. Is the server running?",
        "ERR_NAME_NOT_RESOLVED" => "There is no site of this name",
        "ERR_INTERNET_DISCONNECTED" => "This computer is offline",
        "ERR_CONNECTION_TIMED_OUT" | "ERR_TIMED_OUT" => "The site did not answer in time",
        "ERR_PROXY_CONNECTION_FAILED" | "ERR_SOCKS_CONNECTION_FAILED" => {
            "The way through the other machine is closed, or nothing answers there"
        }
        _ if e.starts_with("ERR_CERT") => {
            return format!("The site's certificate is not trusted ({e})");
        }
        _ => return format!("The page did not load ({e})"),
    }
    .to_owned()
}

async fn set_size(cdp: &Cdp, session: &str, size: Size, agent: &str) -> Done {
    let s = Some(session);
    cdp.ask(s, "Emulation.setDeviceMetricsOverride", metrics(size))
        .await?;
    cdp.ask(s, "Emulation.setTouchEmulationEnabled", touch(size))
        .await?;
    cdp.ask(s, "Emulation.setUserAgentOverride", as_seen(size, agent))
        .await
        .map(drop)
}

/// What a site is told. Many send a phone another page, by its name and not
/// by its size. That it has no window is nothing a page can act on, and some
/// give such a browser a broken one; that a program can drive it stays
/// visible to every page, in `navigator.webdriver`.
fn as_seen(size: Size, agent: &str) -> Value {
    let plain = agent.replace("HeadlessChrome/", "Chrome/");
    let version = plain
        .split_once("Chrome/")
        .map_or("", |(_, v)| v.split(['.', ' ']).next().unwrap_or_default())
        .to_owned();
    let system = if size.mobile {
        "Android"
    } else if cfg!(windows) {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Linux"
    };
    let agent = if size.mobile {
        format!(
            "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{version}.0.0.0 Mobile Safari/537.36"
        )
    } else {
        plain
    };
    json!({
        "userAgent": agent,
        "userAgentMetadata": {
            "brands": [{"brand": "Chromium", "version": version}],
            "platform": system, "platformVersion": "", "architecture": "", "model": "",
            "mobile": size.mobile,
        },
    })
}

fn metrics(size: Size) -> Value {
    json!({
        "width": size.width, "height": size.height, "deviceScaleFactor": size.scale,
        "mobile": size.mobile,
    })
}

fn touch(size: Size) -> Value {
    json!({"enabled": size.mobile, "maxTouchPoints": if size.mobile { 5 } else { 1 }})
}

impl Inner {
    fn of(&self, session: Option<&str>) -> Option<Arc<Tab>> {
        let session = session?;
        lock(&self.tabs)
            .values()
            .find(|t| t.session == session)
            .cloned()
    }

    fn forget(&self, target: &str) {
        let mut tabs = lock(&self.tabs);
        let before = tabs.len();
        tabs.retain(|_, t| t.target != target);
        if tabs.len() != before {
            let _ = self.changed.send(());
        }
    }

    /// Takes a new page in. The place comes from the tab that opened it, and
    /// for a tab of our own from [`Browser::open`].
    fn take(&self, params: &Value) -> Option<Arc<Tab>> {
        let info = &params["targetInfo"];
        let target = info["targetId"].as_str()?.to_owned();
        let opener = info["openerId"].as_str();
        let mut tabs = lock(&self.tabs);
        let parent = tabs.values().find(|t| Some(t.target.as_str()) == opener);
        let (place, size, fixed) = parent.map_or((String::new(), None, false), |t| {
            let s = lock(&t.state);
            (s.info.place.clone(), Some(s.info.size), s.info.fixed)
        });
        let n = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let size = size.unwrap_or(Size {
            width: SIZE.0,
            height: SIZE.1,
            mobile: false,
            scale: 1.0,
        });
        let tab = Arc::new(Tab {
            session: params["sessionId"].as_str()?.to_owned(),
            target,
            state: Mutex::new(State {
                info: TabInfo {
                    id: format!("t{n}"),
                    place,
                    url: info["url"].as_str().unwrap_or_default().to_owned(),
                    title: String::new(),
                    loading: false,
                    back: false,
                    forward: false,
                    size,
                    fixed,
                    question: None,
                    failed: None,
                    passkey: false,
                },
                names: read::Names::default(),
                seen: Vec::new(),
                console: VecDeque::new(),
                network: VecDeque::new(),
                frame: String::new(),
                loader: String::new(),
            }),
            picture: watch::channel(None).0,
            viewers: AtomicUsize::new(0),
            drawing: tokio::sync::Mutex::new(()),
            ready: AtomicBool::new(false),
        });
        tabs.insert(n, tab.clone());
        Some(tab)
    }

    fn file_begins(&self, p: &Value) {
        let (Some(folder), Some(id)) = (&self.files, p["guid"].as_str()) else {
            return;
        };
        // It is part of a path.
        if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return;
        }
        let mut all = lock(&self.downloads);
        if all.iter().any(|d| d.id == id) {
            return;
        }
        all.push(desk::Download {
            id: id.to_owned(),
            profile: String::new(),
            name: file_name(p["suggestedFilename"].as_str().unwrap_or_default()),
            url: short(p["url"].as_str().unwrap_or_default(), 2000),
            bytes: 0,
            total: 0,
            state: "running",
            file: folder.join(id),
        });
    }

    fn file_goes_on(&self, p: &Value) {
        if let Some(d) = lock(&self.downloads)
            .iter_mut()
            .find(|d| p["guid"].as_str() == Some(d.id.as_str()))
        {
            d.bytes = whole(&p["receivedBytes"]);
            d.total = whole(&p["totalBytes"]);
            d.state = match p["state"].as_str() {
                Some("completed") => "done",
                Some("canceled") => "stopped",
                _ => "running",
            };
        }
    }

    /// What a page needs before its first line runs.
    async fn set_up(&self, tab: &Tab) {
        let s = Some(tab.session.as_str());
        let size = lock(&tab.state).info.size;
        // A page that waits answers some of these only once it runs, so all
        // are sent before the first is waited for. They are done in order.
        let first = [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Log.enable", json!({})),
            ("Network.enable", json!({"maxTotalBufferSize": 0})),
            ("DOM.enable", json!({})),
            ("Accessibility.enable", json!({})),
            ("Emulation.setDeviceMetricsOverride", metrics(size)),
            ("Emulation.setTouchEmulationEnabled", touch(size)),
            ("Emulation.setUserAgentOverride", as_seen(size, &self.agent)),
            // Several are used at once, each as if it were in front.
            (
                "Emulation.setFocusEmulationEnabled",
                json!({"enabled": true}),
            ),
            // In a world of its own: the page sees neither of the two.
            (
                "Runtime.addBinding",
                json!({"name": RENAMED, "executionContextName": RENAMED}),
            ),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source": TITLE, "worldName": RENAMED, "runImmediately": true}),
            ),
            // This one has to be in the page's own.
            ("Runtime.addBinding", json!({"name": PASSKEY})),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source": ASKS, "runImmediately": true}),
            ),
            ("Runtime.runIfWaitingForDebugger", json!({})),
        ];
        let all = first.map(|(method, params)| self.cdp.ask(s, method, params));
        futures_util::future::join_all(all).await;
        tab.ready.store(true, Ordering::SeqCst);
    }

    async fn history(&self, tab: &Tab) {
        let Ok(h) = self
            .cdp
            .ask(Some(&tab.session), "Page.getNavigationHistory", json!({}))
            .await
        else {
            return;
        };
        let at = h["currentIndex"].as_u64().unwrap_or(0);
        let all = h["entries"].as_array().map_or(0, Vec::len) as u64;
        let mut s = lock(&tab.state);
        s.info.back = at > 0;
        s.info.forward = at + 1 < all;
        drop(s);
        let _ = self.changed.send(());
    }
}

fn keep(all: &mut VecDeque<Value>, v: Value) {
    if all.len() >= KEPT {
        all.pop_front();
    }
    all.push_back(v);
}

fn short(s: &str, most: usize) -> String {
    s.chars().take(most).collect()
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn whole(v: &Value) -> u64 {
    v.as_f64().unwrap_or(0.0).max(0.0) as u64
}

/// The last part of what a page calls a file, as a name every system takes.
fn file_name(said: &str) -> String {
    let last = said.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    let clean = clean
        .trim()
        .trim_start_matches('.')
        .trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        "file".into()
    } else {
        clean.into()
    }
}

/// What a value of the console looks like in one line.
fn printed(v: &Value) -> String {
    match (&v["value"], v["description"].as_str()) {
        (Value::String(s), _) => s.clone(),
        (Value::Null, Some(d)) => d.to_owned(),
        (Value::Null, None) => v["type"].as_str().unwrap_or("null").to_owned(),
        (x, _) => x.to_string(),
    }
}

/// Follows what the browser says for as long as somebody has it.
async fn follow(inner: std::sync::Weak<Inner>, mut events: broadcast::Receiver<Event>) {
    loop {
        let e = match events.recv().await {
            Ok(e) => e,
            // Some of a page's noise is lost. What tabs there are is asked
            // for again by the next event of each.
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let Some(b) = inner.upgrade() else { return };
        take_in(&b, &e);
        b.known.send_replace(e.number);
        if e.method == "Director.ended" {
            return;
        }
    }
}

fn take_in(b: &Arc<Inner>, e: &Event) {
    match e.method.as_str() {
        "Browser.downloadWillBegin" => {
            b.file_begins(&e.params);
            let _ = b.changed.send(());
        }
        "Browser.downloadProgress" => {
            b.file_goes_on(&e.params);
            let _ = b.changed.send(());
        }
        "Director.ended" => {
            b.ended.store(true, Ordering::SeqCst);
            lock(&b.tabs).clear();
            let _ = b.changed.send(());
        }
        "Target.attachedToTarget" => {
            if let Some(t) = b.take(&e.params) {
                let b = b.clone();
                tokio::spawn(async move {
                    b.set_up(&t).await;
                    let _ = b.changed.send(());
                });
            }
        }
        "Target.detachedFromTarget" => {
            if let Some(t) = b.of(e.params["sessionId"].as_str()) {
                b.forget(&t.target);
            }
        }
        _ => {
            if let Some(t) = b.of(e.session.as_deref()) {
                page_event(b, &t, e);
            }
        }
    }
}

fn page_event(b: &Arc<Inner>, t: &Arc<Tab>, e: &Event) {
    let p = &e.params;
    let later = |method: &'static str, params: Value| {
        let (b, t) = (b.clone(), t.clone());
        tokio::spawn(async move {
            let _ = b.cdp.ask(Some(&t.session), method, params).await;
        });
    };
    let mut changed = true;
    match e.method.as_str() {
        "Page.screencastFrame" => {
            later(
                "Page.screencastFrameAck",
                json!({"sessionId": p["sessionId"]}),
            );
            if let Some(d) = p["data"].as_str() {
                t.picture.send_replace(Some(Arc::from(d)));
            }
            changed = false;
        }
        "Page.frameNavigated" if p["frame"]["parentId"].is_null() => {
            {
                let mut s = lock(&t.state);
                s.frame = p["frame"]["id"].as_str().unwrap_or_default().to_owned();
                s.loader = p["frame"]["loaderId"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                // A page that did not load has the address it should have.
                let url = p["frame"]["unreachableUrl"]
                    .as_str()
                    .or(p["frame"]["url"].as_str())
                    .unwrap_or_default();
                s.info.url = format!("{url}{}", p["frame"]["urlFragment"].as_str().unwrap_or(""));
                if p["frame"]["unreachableUrl"].is_null() {
                    s.info.failed = None;
                }
                s.info.passkey = false;
                s.info.title.clear();
                s.names.clear();
                s.seen.clear();
                s.info.question = None;
            }
            let (b, t) = (b.clone(), t.clone());
            tokio::spawn(async move { b.history(&t).await });
        }
        "Page.navigatedWithinDocument" => {
            {
                let mut s = lock(&t.state);
                if p["frameId"].as_str() != Some(s.frame.as_str()) {
                    return;
                }
                s.info.url = p["url"].as_str().unwrap_or_default().to_owned();
            }
            let (b, t) = (b.clone(), t.clone());
            tokio::spawn(async move { b.history(&t).await });
        }
        "Page.frameStartedLoading" | "Page.frameStoppedLoading" => {
            let mut s = lock(&t.state);
            if !s.frame.is_empty() && p["frameId"].as_str() != Some(s.frame.as_str()) {
                return;
            }
            s.info.loading = e.method == "Page.frameStartedLoading";
            drop(s);
            title(b, t);
        }
        "Page.domContentEventFired" | "Page.loadEventFired" => title(b, t),
        "Runtime.bindingCalled" if p["name"] == RENAMED => title(b, t),
        "Runtime.bindingCalled" if p["name"] == PASSKEY => {
            lock(&t.state).info.passkey = true;
        }
        "Page.javascriptDialogOpening" => {
            let kind = p["type"].as_str().unwrap_or_default().to_owned();
            // Leaving a page was decided by whoever left it.
            if kind == "beforeunload" {
                later("Page.handleJavaScriptDialog", json!({"accept": true}));
                return;
            }
            lock(&t.state).info.question = Some(Question {
                kind,
                text: short(p["message"].as_str().unwrap_or_default(), 2000),
            });
        }
        "Page.javascriptDialogClosed" => lock(&t.state).info.question = None,
        "Runtime.consoleAPICalled" => {
            let words: Vec<String> = p["args"]
                .as_array()
                .map(|a| a.iter().map(printed).collect())
                .unwrap_or_default();
            let at = &p["stackTrace"]["callFrames"][0];
            keep(
                &mut lock(&t.state).console,
                json!({
                    "kind": p["type"], "text": short(&words.join(" "), 4000),
                    "at": at["url"].as_str().map(|u| format!(
                        "{u}:{}", at["lineNumber"].as_u64().unwrap_or(0) + 1
                    )),
                }),
            );
            changed = false;
        }
        "Runtime.exceptionThrown" => {
            let d = &p["exceptionDetails"];
            let text = d["exception"]["description"]
                .as_str()
                .or(d["text"].as_str())
                .unwrap_or("an error");
            keep(
                &mut lock(&t.state).console,
                json!({"kind": "error", "text": short(text, 4000), "at": d["url"]}),
            );
            changed = false;
        }
        "Log.entryAdded" => {
            let l = &p["entry"];
            keep(
                &mut lock(&t.state).console,
                json!({"kind": l["level"], "text": short(l["text"].as_str().unwrap_or_default(), 4000), "at": l["url"]}),
            );
            changed = false;
        }
        "Network.requestWillBeSent" => {
            keep(
                &mut lock(&t.state).network,
                json!({
                    "id": p["requestId"], "method": p["request"]["method"],
                    "url": short(p["request"]["url"].as_str().unwrap_or_default(), 2000),
                    "kind": p["type"], "status": null,
                }),
            );
            changed = false;
        }
        "Network.responseReceived" | "Network.loadingFailed" => {
            let mut s = lock(&t.state);
            if let Some(r) = s
                .network
                .iter_mut()
                .rev()
                .find(|r| r["id"] == p["requestId"])
            {
                if e.method == "Network.responseReceived" {
                    r["status"] = p["response"]["status"].clone();
                } else {
                    r["failed"] = p["errorText"].clone();
                }
            }
            changed = false;
        }
        _ => changed = false,
    }
    if changed {
        let _ = b.changed.send(());
    }
}

/// Asks a page what it is called now.
fn title(b: &Arc<Inner>, t: &Arc<Tab>) {
    let (b, t) = (b.clone(), t.clone());
    tokio::spawn(async move {
        let r = b
            .cdp
            .ask(
                Some(&t.session),
                "Runtime.evaluate",
                json!({"expression": "document.title", "returnByValue": true}),
            )
            .await;
        if let Ok(r) = r {
            lock(&t.state).info.title =
                short(r["result"]["value"].as_str().unwrap_or_default(), 300);
            let _ = b.changed.send(());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_cannot_choose_where_a_file_goes() {
        for (said, is) in [
            ("report.pdf", "report.pdf"),
            ("../../etc/passwd", "passwd"),
            ("C:\\Windows\\x.dll", "x.dll"),
            ("..", "file"),
            ("", "file"),
            (".bashrc", "bashrc"),
            ("a:b?.txt. ", "a_b_.txt"),
        ] {
            assert_eq!(file_name(said), is, "{said}");
        }
    }

    #[test]
    fn a_failure_is_said_in_words() {
        assert!(why("net::ERR_CONNECTION_REFUSED").contains("Is the server running"));
        assert!(why("net::ERR_CERT_DATE_INVALID").contains("not trusted (ERR_CERT_DATE_INVALID)"));
        assert_eq!(why("net::ERR_ODD"), "The page did not load (ERR_ODD)");
    }
}
