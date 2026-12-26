//! All browsers of one Director: whose tabs there are, in which profile and
//! over which machine each runs, and which of them sleep. What is kept is in
//! `browser/tabs.json`, so tabs are there again after a restart, asleep until
//! somebody looks at them or an agent uses them (row O-E05).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast};

use super::cdp::Window;
use super::{Browser, Done, Question, Size, Until, Watching, find};

/// The profile there always is.
pub const DEFAULT: &str = "default";
const PROFILES: usize = 30;
/// How long a tab nobody looks at stays awake, in minutes.
const IDLE: u64 = 4 * 60;
/// Tabs that can be opened again after they were closed.
const CLOSED: usize = 25;
const FILE: &str = "tabs.json";
/// What is said while a profile is in a window: two browsers cannot have one.
const ELSEWHERE: &str = "This profile is open in a window of its own. \
Its pages go on here when that window is closed.";

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A tab as it is kept.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tab {
    pub id: String,
    pub project: String,
    /// The workspace it was opened in, or none for the project itself.
    pub place: Option<String>,
    pub profile: String,
    /// The machine its traffic goes through, so that `localhost` is there.
    pub via: Option<String>,
    pub url: String,
    pub title: String,
    pub size: Size,
    pub fixed: bool,
    #[serde(default)]
    scroll: (f64, f64),
    /// When it was used last, in seconds since 1970.
    #[serde(default)]
    pub used: u64,
}

/// A tab as it is shown.
#[derive(Clone, Debug, Serialize)]
pub struct Shown {
    #[serde(flatten)]
    pub tab: Tab,
    pub asleep: bool,
    pub loading: bool,
    pub back: bool,
    pub forward: bool,
    pub question: Option<Question>,
    pub failed: Option<String>,
    pub passkey: bool,
    /// Its profile is open in a window of its own; it rests until then.
    pub window: bool,
}

/// A file a page gave.
#[derive(Clone, Debug, Serialize)]
pub struct Download {
    pub id: String,
    pub profile: String,
    pub name: String,
    pub url: String,
    pub bytes: u64,
    pub total: u64,
    /// `running`, `done` or `stopped`.
    pub state: &'static str,
    #[serde(skip)]
    pub file: PathBuf,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    tabs: Vec<Tab>,
    #[serde(default)]
    profiles: Vec<String>,
    /// The profile of new tabs, by project, and `""` for all others.
    #[serde(default)]
    usual: BTreeMap<String, String>,
    #[serde(default)]
    idle: Option<u64>,
    #[serde(default)]
    last: u64,
    /// What the user noted on pages and has not sent, by tab.
    #[serde(default)]
    notes: BTreeMap<String, Value>,
}

/// A profile over a machine: each is a process of its own.
type Which = (String, Option<String>);

/// Finds the way to a machine: the address of a SOCKS proxy that leads
/// there. The way is closed when the value is dropped.
pub trait Way: Send + Sync {
    fn to<'a>(&'a self, machine: &'a str) -> Pin<Box<dyn Future<Output = Done<Led>> + Send + 'a>>;
}

/// An open way: the proxy's port on this computer, or none when the machine
/// shares the loopback of this one.
pub struct Led {
    pub port: Option<u16>,
    pub hold: Option<Box<dyn std::any::Any + Send + Sync>>,
}

struct Running {
    browser: Browser,
    _way: Option<Led>,
}

struct Inner {
    folder: PathBuf,
    way: Box<dyn Way>,
    kept: Mutex<Kept>,
    /// Where each tab that is awake is, by its id.
    awake: Mutex<HashMap<String, (Which, String)>>,
    running: tokio::sync::Mutex<HashMap<Which, Running>>,
    /// The browsers that run, for a look that cannot wait.
    now: Mutex<HashMap<Which, Browser>>,
    /// The profiles the user has open in a window, and how each is told to
    /// close.
    windows: Mutex<HashMap<Which, Arc<Notify>>>,
    closed: Mutex<Vec<Tab>>,
    changed: broadcast::Sender<()>,
    /// Held while the file is written.
    file: Mutex<()>,
    /// Arguments for every browser it starts.
    more: Mutex<Vec<String>>,
}

#[derive(Clone)]
pub struct Desk(Arc<Inner>);

/// A name that is a folder's name too.
fn proper(name: &str) -> Done<String> {
    let n = name.trim();
    let ok = !n.is_empty()
        && n.len() <= 40
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if ok {
        Ok(n.to_ascii_lowercase())
    } else {
        Err("A profile's name has letters, digits, - and _ only, at most 40".into())
    }
}

impl Desk {
    /// The browsers whose tabs and profiles are in `folder`.
    pub fn new(folder: &Path, way: Box<dyn Way>) -> Self {
        let kept: Kept = std::fs::read(folder.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        Self(Arc::new(Inner {
            folder: folder.to_owned(),
            way,
            kept: Mutex::new(kept),
            awake: Mutex::default(),
            running: tokio::sync::Mutex::default(),
            now: Mutex::default(),
            windows: Mutex::default(),
            closed: Mutex::default(),
            changed: broadcast::channel(64).0,
            file: Mutex::default(),
            more: Mutex::new(extra(
                std::env::var("DIRECTOR_BROWSER_ARGS").ok().as_deref(),
            )),
        }))
    }

    /// Gives every browser it starts these arguments too.
    #[must_use]
    pub fn with(self, more: &[&str]) -> Self {
        lock(&self.0.more).extend(more.iter().map(|&a| a.to_owned()));
        self
    }

    /// Puts tabs to sleep that nobody has used for long. Runs for as long as
    /// the desk is there.
    pub fn watch_over(&self) {
        let inner = Arc::downgrade(&self.0);
        let profiles = self.0.folder.join("profiles");
        tokio::spawn(async move {
            for e in std::fs::read_dir(profiles).into_iter().flatten().flatten() {
                // None of ours runs yet, or it is in use by now.
                let used = inner.upgrade().is_none_or(|i| !lock(&i.now).is_empty());
                if !used {
                    super::cdp::end_left(&e.path()).await;
                }
            }
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let Some(i) = inner.upgrade() else { return };
                Self(i).tidy().await;
            }
        });
    }

    async fn tidy(&self) {
        let idle = self.idle();
        if idle == 0 {
            return;
        }
        let limit = now().saturating_sub(idle * 60);
        let old: Vec<String> = {
            let awake = lock(&self.0.awake);
            lock(&self.0.kept)
                .tabs
                .iter()
                .filter(|t| t.used < limit && awake.contains_key(&t.id))
                .map(|t| t.id.clone())
                .collect()
        };
        for id in old {
            // One somebody looks at, or with something typed in, stays.
            let _ = self.sleep(&id, false).await;
        }
    }

    pub fn changes(&self) -> broadcast::Receiver<()> {
        self.0.changed.subscribe()
    }

    fn save(&self) {
        let _held = lock(&self.0.file);
        let Ok(b) = serde_json::to_vec_pretty(&*lock(&self.0.kept)) else {
            return;
        };
        let to = self.0.folder.join(FILE);
        let new = to.with_extension("json.new");
        // What could not be kept is still open, only not after a restart.
        let _ = std::fs::create_dir_all(&self.0.folder)
            .and_then(|()| std::fs::write(&new, b))
            .and_then(|()| std::fs::rename(&new, &to));
    }

    fn changed(&self) {
        let _ = self.0.changed.send(());
    }

    pub fn idle(&self) -> u64 {
        lock(&self.0.kept).idle.unwrap_or(IDLE)
    }

    /// Minutes until a tab sleeps by itself; 0 for never.
    pub fn set_idle(&self, minutes: u64) {
        lock(&self.0.kept).idle = Some(minutes);
        self.save();
    }

    // Profiles.

    pub fn profiles(&self) -> Vec<String> {
        let k = lock(&self.0.kept);
        std::iter::once(DEFAULT.to_owned())
            .chain(k.profiles.iter().cloned())
            .collect()
    }

    pub fn add_profile(&self, name: &str) -> Done<String> {
        let n = proper(name)?;
        {
            let mut k = lock(&self.0.kept);
            if n == DEFAULT || k.profiles.contains(&n) {
                return Err(format!("There is a profile {n} already"));
            }
            if k.profiles.len() >= PROFILES {
                return Err(format!("{PROFILES} profiles are the most"));
            }
            k.profiles.push(n.clone());
        }
        self.save();
        self.changed();
        Ok(n)
    }

    /// The profile of new tabs of a project.
    pub fn usual(&self, project: &str) -> String {
        let k = lock(&self.0.kept);
        k.usual
            .get(project)
            .or_else(|| k.usual.get(""))
            .filter(|p| *p == DEFAULT || k.profiles.contains(p))
            .cloned()
            .unwrap_or_else(|| DEFAULT.into())
    }

    /// Sets it for a project, or with `""` for all that have none.
    pub fn set_usual(&self, project: &str, profile: Option<&str>) -> Done {
        if let Some(p) = profile {
            self.known(p)?;
        }
        {
            let mut k = lock(&self.0.kept);
            match profile {
                Some(p) => k.usual.insert(project.to_owned(), p.to_owned()),
                None => k.usual.remove(project),
            };
        }
        self.save();
        self.changed();
        Ok(())
    }

    fn known(&self, profile: &str) -> Done {
        if self.profiles().iter().any(|p| p == profile) {
            Ok(())
        } else {
            Err(format!("There is no profile {profile}"))
        }
    }

    /// Forgets everything of a profile: its tabs, its cookies and what its
    /// sites kept. The default one is empty afterwards, others are gone.
    pub async fn remove_profile(&self, name: &str) -> Done {
        self.known(name)?;
        if lock(&self.0.windows).keys().any(|w| w.0 == name) {
            return Err(ELSEWHERE.into());
        }
        let ids: Vec<String> = lock(&self.0.kept)
            .tabs
            .iter()
            .filter(|t| t.profile == name)
            .map(|t| t.id.clone())
            .collect();
        for id in ids {
            self.close(&id).await?;
        }
        lock(&self.0.closed).retain(|t| t.profile != name);
        let mut running = self.0.running.lock().await;
        let which: Vec<Which> = running.keys().filter(|w| w.0 == name).cloned().collect();
        for w in which {
            if let Some(r) = running.remove(&w) {
                lock(&self.0.now).remove(&w);
                r.browser.end().await;
            }
        }
        let folder = self.0.folder.join("profiles");
        // Its name, and the same over a machine.
        for e in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n == name || n.strip_prefix(name).is_some_and(|r| r.starts_with('@')) {
                let mut last = std::fs::remove_dir_all(e.path());
                for _ in 0..20 {
                    if last.is_ok() {
                        break;
                    }
                    // The browser lets go of its files a moment later.
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    last = std::fs::remove_dir_all(e.path());
                }
                last.map_err(|x| format!("{}: {x}", e.path().display()))?;
            }
        }
        {
            let mut k = lock(&self.0.kept);
            k.profiles.retain(|p| p != name);
            k.usual.retain(|_, p| p != name);
        }
        drop(running);
        self.save();
        self.changed();
        Ok(())
    }

    /// Puts cookies of a file into a profile. Those the profile had of the
    /// same sites are replaced; all other sites stay as they are.
    pub async fn import_cookies(&self, profile: &str, text: &str) -> Done<(usize, usize)> {
        self.known(profile)?;
        let all = super::cookies::read(text)?;
        let sites: std::collections::BTreeSet<String> =
            all.iter().map(super::cookies::site).collect();
        let n = (all.len(), sites.len());
        self.briefly(profile, async |b| {
            b.drop_cookies(|c| sites.contains(&super::cookies::site(c)))
                .await?;
            b.put_cookies(&all).await
        })
        .await?;
        Ok(n)
    }

    /// The sites a profile has cookies of, and how many.
    pub async fn sites(&self, profile: &str) -> Done<BTreeMap<String, usize>> {
        self.known(profile)?;
        self.briefly(profile, async |b| b.sites().await).await
    }

    /// Signs a profile out of a site: of its cookies, those that are the
    /// site's or one of its parts'.
    pub async fn forget_site(&self, profile: &str, site: &str) -> Done<usize> {
        self.known(profile)?;
        let part = format!(".{site}");
        self.briefly(profile, async |b| {
            b.drop_cookies(|c| {
                let s = super::cookies::site(c);
                s == site || s.ends_with(&part)
            })
            .await
        })
        .await
    }

    /// Does something with a profile's process, which ends again when no tab
    /// needs it.
    async fn briefly<T>(&self, profile: &str, f: impl AsyncFnOnce(Browser) -> Done<T>) -> Done<T> {
        let w = (profile.to_owned(), None);
        let b = self.browser(&w).await?;
        let r = f(b).await;
        self.rest(&w).await;
        r
    }

    /// The process of a profile, started when there is none.
    async fn browser(&self, w: &Which) -> Done<Browser> {
        let mut running = self.0.running.lock().await;
        if lock(&self.0.windows).contains_key(w) {
            return Err(ELSEWHERE.into());
        }
        if let Some(r) = running.get(w) {
            if r.browser.alive().await {
                return Ok(r.browser.clone());
            }
            running.remove(w);
            lock(&self.0.now).remove(w);
            lock(&self.0.awake).retain(|_, (x, _)| x != w);
        }
        let (program, data, more, way) = self.how(w).await?;
        let files = self.0.folder.join("downloads");
        let b = Browser::start(&program, &data, &more, Some(&files)).await?;
        running.insert(
            w.clone(),
            Running {
                browser: b.clone(),
                _way: way,
            },
        );
        lock(&self.0.now).insert(w.clone(), b.clone());
        tokio::spawn(follow(Arc::downgrade(&self.0), w.clone(), b.clone()));
        Ok(b)
    }

    /// The program for a profile, its folder, what it is told, and the way
    /// to the machine it goes through.
    async fn how(&self, w: &Which) -> Done<(PathBuf, PathBuf, Vec<String>, Option<Led>)> {
        let program = find::browser()?;
        let mut more = lock(&self.0.more).clone();
        let mut name = w.0.clone();
        let mut way = None;
        if let Some(m) = &w.1 {
            let led = self.0.way.to(m).await?;
            if let Some(port) = led.port {
                more.push(format!("--proxy-server=socks5://127.0.0.1:{port}"));
                // Its loopback, not ours.
                more.push("--proxy-bypass-list=<-loopback>".into());
            }
            // Machines have names of the user's, not of folders.
            name = format!("{name}@{}", folder_name(m));
            way = Some(led);
        }
        let data = self.0.folder.join("profiles").join(name);
        Ok((program, data, more, way))
    }

    /// Opens the profile of a tab in a window, at the page of that tab, for
    /// what a browser does only there: extensions, its password manager and
    /// passkeys. Its tabs sleep until the window is closed.
    pub async fn window(&self, id: &str) -> Done {
        let tab = self.kept(id)?;
        let w = (tab.profile.clone(), tab.via.clone());
        // Held, so that nothing starts the profile again meanwhile.
        let mut running = self.0.running.lock().await;
        if lock(&self.0.windows).contains_key(&w) {
            return Err(ELSEWHERE.into());
        }
        let (program, data, more, way) = self.how(&w).await?;
        let url = self.shown(tab).tab.url;
        let its: Vec<String> = lock(&self.0.awake)
            .iter()
            .filter(|(_, (x, _))| *x == w)
            .map(|(id, _)| id.clone())
            .collect();
        for id in its {
            let _ = self.sleep(&id, true).await;
        }
        if let Some(r) = running.remove(&w) {
            lock(&self.0.now).remove(&w);
            lock(&self.0.awake).retain(|_, (x, _)| *x != w);
            r.browser.end().await;
        }
        let mut window = Window::open(&program, &data, &more, &url)?;
        // Without a screen it is gone at once.
        if tokio::time::timeout(Duration::from_secs(1), window.closed())
            .await
            .is_ok()
        {
            self.changed();
            return Err("The window closed at once. Has this computer a screen?".into());
        }
        let close = Arc::new(Notify::new());
        lock(&self.0.windows).insert(w.clone(), close.clone());
        drop(running);
        self.changed();
        let desk = Arc::downgrade(&self.0);
        tokio::spawn(async move {
            let told = tokio::select! {
                () = window.closed() => false,
                () = close.notified() => true,
            };
            if told {
                window.close().await;
            }
            drop(way);
            if let Some(i) = desk.upgrade() {
                lock(&i.windows).remove(&w);
                let _ = i.changed.send(());
            }
        });
        Ok(())
    }

    /// Closes the window that has the profile of a tab.
    pub async fn back(&self, id: &str) -> Done {
        let tab = self.kept(id)?;
        let w = (tab.profile, tab.via);
        if let Some(c) = lock(&self.0.windows).get(&w) {
            c.notify_one();
        }
        self.closed(|all| !all.contains_key(&w)).await
    }

    async fn closed(&self, done: impl Fn(&HashMap<Which, Arc<Notify>>) -> bool) -> Done {
        for _ in 0..300 {
            if done(&lock(&self.0.windows)) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Err("The window does not close".into())
    }

    // Tabs.

    fn kept(&self, id: &str) -> Done<Tab> {
        lock(&self.0.kept)
            .tabs
            .iter()
            .find(|t| t.id == id)
            .cloned()
            .ok_or_else(|| format!("There is no tab {id}"))
    }

    fn edit(&self, id: &str, f: impl FnOnce(&mut Tab)) {
        if let Some(t) = lock(&self.0.kept).tabs.iter_mut().find(|t| t.id == id) {
            f(t);
        }
    }

    fn shown(&self, tab: Tab) -> Shown {
        let window = lock(&self.0.windows).contains_key(&(tab.profile.clone(), tab.via.clone()));
        let at = lock(&self.0.awake).get(&tab.id).cloned();
        let live = at.and_then(|(w, live)| lock(&self.0.now).get(&w)?.info(&live).ok());
        match live {
            Some(i) => Shown {
                tab: Tab {
                    url: i.url,
                    title: i.title,
                    size: i.size,
                    fixed: i.fixed,
                    ..tab
                },
                asleep: false,
                loading: i.loading,
                back: i.back,
                forward: i.forward,
                question: i.question,
                failed: i.failed,
                passkey: i.passkey,
                window,
            },
            None => Shown {
                tab,
                asleep: true,
                loading: false,
                back: false,
                forward: false,
                question: None,
                failed: None,
                passkey: false,
                window,
            },
        }
    }

    /// The tabs of a project, or of one of its places.
    pub fn tabs(&self, project: &str, place: Option<Option<&str>>) -> Vec<Shown> {
        let all: Vec<Tab> = lock(&self.0.kept)
            .tabs
            .iter()
            .filter(|t| t.project == project && place.is_none_or(|p| p == t.place.as_deref()))
            .cloned()
            .collect();
        all.into_iter().map(|t| self.shown(t)).collect()
    }

    /// What the user noted on a page and has not sent to an agent yet.
    pub fn notes(&self, id: &str) -> Vec<Value> {
        let k = lock(&self.0.kept);
        let notes = k.notes.get(id).and_then(Value::as_array);
        notes.cloned().unwrap_or_default()
    }

    pub fn set_notes(&self, id: &str, notes: Vec<Value>) -> Done {
        self.kept(id)?;
        {
            let mut k = lock(&self.0.kept);
            if notes.is_empty() {
                k.notes.remove(id);
            } else {
                k.notes.insert(id.to_owned(), Value::Array(notes));
            }
        }
        self.save();
        Ok(())
    }

    pub fn tab(&self, id: &str) -> Done<Shown> {
        Ok(self.shown(self.kept(id)?))
    }

    /// Opens `url`, which is an address already.
    pub async fn open(
        &self,
        project: &str,
        place: Option<&str>,
        url: &str,
        profile: Option<&str>,
        via: Option<&str>,
    ) -> Done<Shown> {
        let profile = profile.map_or_else(|| self.usual(project), str::to_owned);
        self.known(&profile)?;
        let id = {
            let mut k = lock(&self.0.kept);
            k.last += 1;
            format!("t{}", k.last)
        };
        let which = (profile.clone(), via.map(str::to_owned));
        let b = self.browser(&which).await?;
        let live = b.open(&id, url).await?;
        lock(&self.0.awake).insert(id.clone(), (which, live.id));
        lock(&self.0.kept).tabs.push(Tab {
            id: id.clone(),
            project: project.to_owned(),
            place: place.map(str::to_owned),
            profile,
            via: via.map(str::to_owned),
            url: url.to_owned(),
            title: String::new(),
            size: live.size,
            fixed: false,
            scroll: (0.0, 0.0),
            used: now(),
        });
        self.save();
        self.changed();
        self.tab(&id)
    }

    /// The browser and the name there of a tab, which is woken if it sleeps.
    pub async fn live(&self, id: &str) -> Done<(Browser, String)> {
        let tab = self.kept(id)?;
        self.edit(id, |t| t.used = now());
        let which = (tab.profile.clone(), tab.via.clone());
        let at = lock(&self.0.awake).get(id).cloned();
        if let Some((w, live)) = at {
            let b = lock(&self.0.now).get(&w).cloned();
            if let Some(b) = b.filter(|b| b.info(&live).is_ok()) {
                return Ok((b, live));
            }
        }
        let b = self.browser(&which).await?;
        // Two who woke it at once: the second finds the first's.
        if let Some((_, live)) = lock(&self.0.awake).get(id).cloned()
            && b.info(&live).is_ok()
        {
            return Ok((b, live));
        }
        let live = b.open(id, "about:blank").await?.id;
        lock(&self.0.awake).insert(id.to_owned(), (which, live.clone()));
        b.resize(&live, tab.size, tab.fixed).await?;
        if tab.url != "about:blank" {
            b.go(&live, &tab.url).await?;
        }
        if tab.scroll != (0.0, 0.0) {
            let (x, y) = tab.scroll;
            let _ = b.wait(&live, &Until::Loaded, Duration::from_secs(10)).await;
            let _ = b.run(&live, &format!("scrollTo({x}, {y})")).await;
        }
        self.changed();
        Ok((b, live))
    }

    /// Lets a page go and keeps its tab. Unless `anyway`, one that somebody
    /// looks at or has typed something into stays.
    pub async fn sleep(&self, id: &str, anyway: bool) -> Done {
        self.kept(id)?;
        let Some((w, live)) = lock(&self.0.awake).get(id).cloned() else {
            return Ok(());
        };
        let Some(b) = lock(&self.0.now).get(&w).cloned() else {
            return Ok(());
        };
        if !anyway {
            if b.watched(&live) {
                return Err("Somebody looks at it".into());
            }
            // A page that does not say so may hold something.
            if b.run(&live, UNSAVED).await != Ok(json!(false)) {
                return Err("Something was typed into it".into());
            }
        }
        let info = b.info(&live)?;
        let at = b
            .run(&live, "[scrollX, scrollY]")
            .await
            .unwrap_or(Value::Null);
        self.edit(id, |t| {
            t.url = info.url;
            t.title = info.title;
            t.size = info.size;
            t.fixed = info.fixed;
            t.scroll = (at[0].as_f64().unwrap_or(0.0), at[1].as_f64().unwrap_or(0.0));
        });
        lock(&self.0.awake).remove(id);
        b.close(&live).await?;
        self.save();
        self.changed();
        Ok(())
    }

    pub async fn close(&self, id: &str) -> Done {
        let tab = self.shown(self.kept(id)?).tab;
        {
            let mut k = lock(&self.0.kept);
            k.tabs.retain(|t| t.id != id);
            k.notes.remove(id);
        }
        {
            let mut c = lock(&self.0.closed);
            c.push(tab);
            if c.len() > CLOSED {
                c.remove(0);
            }
        }
        let at = lock(&self.0.awake).remove(id);
        if let Some((w, live)) = at {
            let b = lock(&self.0.now).get(&w).cloned();
            if let Some(b) = b {
                let _ = b.close(&live).await;
            }
            self.rest(&w).await;
        }
        self.save();
        self.changed();
        Ok(())
    }

    /// Ends the process of a profile that has no tab left.
    async fn rest(&self, w: &Which) {
        let mut running = self.0.running.lock().await;
        let needed = lock(&self.0.kept)
            .tabs
            .iter()
            .any(|t| t.profile == w.0 && t.via == w.1);
        if needed {
            return;
        }
        if let Some(r) = running.remove(w) {
            lock(&self.0.now).remove(w);
            r.browser.end().await;
        }
    }

    /// Opens the tab of a project that was closed last once more.
    pub async fn again(&self, project: &str) -> Done<Shown> {
        let t = {
            let mut c = lock(&self.0.closed);
            let i = c
                .iter()
                .rposition(|t| t.project == project)
                .ok_or("No tab was closed")?;
            c.remove(i)
        };
        let known = self.known(&t.profile).is_ok();
        let profile = known.then_some(t.profile.as_str());
        self.open(
            project,
            t.place.as_deref(),
            &t.url,
            profile,
            t.via.as_deref(),
        )
        .await
    }

    pub async fn watch(&self, id: &str) -> Done<Watching> {
        let (b, live) = self.live(id).await?;
        b.watch(&live).await
    }

    /// Everything of a project that is gone, or of one of its workspaces.
    pub async fn forget(&self, project: &str, place: Option<&str>) {
        let ids: Vec<String> = lock(&self.0.kept)
            .tabs
            .iter()
            .filter(|t| t.project == project && (place.is_none() || place == t.place.as_deref()))
            .map(|t| t.id.clone())
            .collect();
        for id in ids {
            let _ = self.close(&id).await;
        }
    }

    /// Ends every process, those with a window too. The tabs are kept.
    pub async fn end(&self) {
        for c in lock(&self.0.windows).values() {
            c.notify_one();
        }
        let _ = self.closed(HashMap::is_empty).await;
        let ids: Vec<String> = lock(&self.0.awake).keys().cloned().collect();
        for id in ids {
            if let Ok(s) = self.tab(&id) {
                self.edit(&id, |t| {
                    *t = Tab {
                        scroll: t.scroll,
                        ..s.tab
                    }
                });
            }
        }
        self.save();
        let mut running = self.0.running.lock().await;
        lock(&self.0.now).clear();
        lock(&self.0.awake).clear();
        for (_, r) in running.drain() {
            r.browser.end().await;
        }
    }

    // What pages gave.

    pub fn downloads(&self) -> Vec<Download> {
        lock(&self.0.now)
            .iter()
            .flat_map(|(w, b)| {
                b.downloads().into_iter().map(|d| Download {
                    profile: w.0.clone(),
                    ..d
                })
            })
            .collect()
    }

    /// Stops one that runs, and forgets it and its file.
    pub async fn drop_download(&self, id: &str) -> Done {
        let all: Vec<Browser> = lock(&self.0.now).values().cloned().collect();
        for b in all {
            if b.drop_download(id).await? {
                self.changed();
                return Ok(());
            }
        }
        Err("There is no such file".into())
    }
}

/// Whether something was typed into the page that is not sent.
const UNSAVED: &str = r#"[...document.querySelectorAll("input, textarea, select")].some((e) =>
  e instanceof HTMLSelectElement ? [...e.options].some((o) => o.selected !== o.defaultSelected && [...e.options].some((x) => x.defaultSelected))
    : ["checkbox", "radio"].includes(e.type) ? e.checked !== e.defaultChecked
      : !["hidden", "button", "submit", "reset", "search", "range"].includes(e.type) && e.value !== e.defaultValue)
  || !!document.activeElement?.isContentEditable"#;

/// A folder's name for a machine's.
fn folder_name(machine: &str) -> String {
    machine
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' => char::from(b).to_string(),
            _ => format!("%{b:02x}"),
        })
        .collect()
}

/// Notes what a browser's tabs become, and takes in those that pages open.
async fn follow(desk: Weak<Inner>, which: Which, b: Browser) {
    let mut changes = b.changes();
    // It must not keep the browser alive once the desk has let go of it.
    loop {
        match changes.recv().await {
            Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return,
        }
        // Many come at once while a page loads.
        tokio::time::sleep(Duration::from_millis(60)).await;
        while changes.try_recv().is_ok() {}
        let Some(i) = desk.upgrade() else { return };
        let desk = Desk(i);
        if !lock(&desk.0.now).contains_key(&which) {
            return;
        }
        desk.take_in(&which, &b);
        if b.ended() {
            lock(&desk.0.now).remove(&which);
            lock(&desk.0.awake).retain(|_, (w, _)| *w != which);
            desk.changed();
            return;
        }
        desk.changed();
    }
}

impl Desk {
    fn take_in(&self, which: &Which, b: &Browser) {
        let tabs = b.tabs(None);
        let mut news = false;
        for t in &tabs {
            // The place of a page is the tab that opened it, or itself.
            let mine = lock(&self.0.awake)
                .iter()
                .find(|(_, (w, live))| w == which && *live == t.id)
                .map(|(id, _)| id.clone());
            if let Some(id) = mine {
                self.edit(&id, |k| {
                    if k.url != t.url || (k.title != t.title && !t.title.is_empty()) {
                        k.url.clone_from(&t.url);
                        if !t.title.is_empty() {
                            k.title.clone_from(&t.title);
                        }
                        news = true;
                    }
                });
                continue;
            }
            let Ok(opener) = self.kept(&t.place) else {
                // One that `open` has not noted yet.
                continue;
            };
            let mut awake = lock(&self.0.awake);
            // Not one that is being opened or woken under this very name.
            if !awake.contains_key(&opener.id) {
                continue;
            }
            let mut k = lock(&self.0.kept);
            k.last += 1;
            let id = format!("t{}", k.last);
            awake.insert(id.clone(), (which.clone(), t.id.clone()));
            k.tabs.push(Tab {
                id,
                url: t.url.clone(),
                title: t.title.clone(),
                size: t.size,
                fixed: t.fixed,
                scroll: (0.0, 0.0),
                used: now(),
                ..opener
            });
            news = true;
        }
        // Those a page closed by itself.
        let gone: Vec<String> = lock(&self.0.awake)
            .iter()
            .filter(|(_, (w, live))| w == which && !tabs.iter().any(|t| t.id == *live))
            .map(|(id, _)| id.clone())
            .collect();
        if !b.ended() {
            for id in gone {
                lock(&self.0.awake).remove(&id);
                lock(&self.0.kept).tabs.retain(|t| t.id != id);
                news = true;
            }
        }
        if news {
            self.save();
        }
    }
}

/// Arguments of the user's own for the browser, for a machine that needs
/// some: which way it reaches its graphics card, for one. Those that would
/// open it to others, or give it another profile, are Director's.
fn extra(said: Option<&str>) -> Vec<String> {
    said.unwrap_or_default()
        .split_whitespace()
        .filter(|a| a.starts_with("--"))
        .filter(|a| {
            let name = a.split('=').next().unwrap_or(a).to_ascii_lowercase();
            !name.starts_with("--remote-") && name != "--user-data-dir"
        })
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_may_need_arguments_of_its_own() {
        assert!(extra(None).is_empty());
        assert_eq!(
            extra(Some("--use-angle=vulkan  --ignore-gpu-blocklist")),
            ["--use-angle=vulkan", "--ignore-gpu-blocklist"]
        );
        // Not a page to open, nor what guards the browser.
        assert!(
            extra(Some(
                "https://a.example --remote-debugging-address=0.0.0.0 \
                 --Remote-Allow-Origins=* --user-data-dir=/home/ann"
            ))
            .is_empty()
        );
    }

    struct Nowhere;
    impl Way for Nowhere {
        fn to<'a>(&'a self, _: &'a str) -> Pin<Box<dyn Future<Output = Done<Led>> + Send + 'a>> {
            Box::pin(async { Err("no machines here".to_owned()) })
        }
    }

    #[test]
    fn profiles_have_names_that_are_folders() {
        let d = tempfile::tempdir().unwrap();
        let desk = Desk::new(d.path(), Box::new(Nowhere));
        assert_eq!(desk.profiles(), ["default"]);
        assert_eq!(desk.add_profile(" Agent ").unwrap(), "agent");
        for bad in [
            "",
            "..",
            "a/b",
            "a@b",
            "a b",
            "Default",
            "agent",
            &"x".repeat(41),
        ] {
            assert!(desk.add_profile(bad).is_err(), "{bad}");
        }
        desk.set_usual("", Some("agent")).unwrap();
        assert!(desk.set_usual("p", Some("nobody")).is_err());
        assert_eq!(desk.usual("p"), "agent");
        desk.set_usual("p", Some("default")).unwrap();
        assert_eq!(desk.usual("p"), "default");
        // It is all there after a restart.
        let desk = Desk::new(d.path(), Box::new(Nowhere));
        assert_eq!(desk.profiles(), ["default", "agent"]);
        assert_eq!(
            (desk.usual("p"), desk.usual("q")),
            ("default".into(), "agent".into())
        );
        assert_eq!(desk.idle(), IDLE);
        desk.set_idle(0);
        assert_eq!(desk.idle(), 0);
    }

    #[test]
    fn a_machine_cannot_name_another_folder() {
        assert_eq!(folder_name("box-1"), "box-1");
        assert_eq!(folder_name("../A"), "%2e%2e%2f%41");
    }
}
