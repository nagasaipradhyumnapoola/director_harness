//! Plugins: views, commands and terminal themes that others wrote (row
//! O-J05).
//!
//! A plugin is a folder with a `director-plugin.json`. Nothing in it runs as
//! a program: its views are web pages that the app shows apart from itself,
//! and they get at the project only through what the user agreed to.
//!
//! Installing takes two steps, so that what is installed is what the user
//! was shown: [`look`] fetches it and says what it is, with a digest of all
//! its files, and [`add`] takes that digest.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use director_contracts::managed::{self, Ability};
use director_tools::{sha256_bytes, sha256_hex};
use serde::{Deserialize, Serialize};

pub const MANIFEST: &str = "director-plugin.json";
const INDEX: &str = "plugins.json";
const MOST_FILES: usize = 2000;
const MOST_BYTES: u64 = 20 * 1024 * 1024;
const MOST_THEME: u64 = 64 * 1024;
/// One that was looked at and not installed goes after this long.
const KEPT: Duration = Duration::from_secs(24 * 60 * 60);
/// How Git may fetch. Others run programs or read this computer.
const PROTOCOLS: &[&str] = if cfg!(test) {
    &["https", "ssh", "file"]
} else {
    &["https", "ssh"]
};

/// What a plugin's views may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum May {
    /// Read the project's files.
    Files,
    /// See who works on it and with what task.
    Agents,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub id: String,
    pub name: String,
    /// Its page, in the plugin's folder.
    pub page: String,
}

/// Either a `task` or a `run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    /// Offers a new agent with this task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Offers this command line, for a terminal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub views: Vec<View>,
    #[serde(default)]
    pub commands: Vec<Entry>,
    /// Theme files of Ghostty or Warp, in the plugin's folder.
    #[serde(default)]
    pub themes: Vec<String>,
    #[serde(default)]
    pub may: Vec<May>,
}

/// Where a plugin is from, and which one it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// The folder or the Git address, as it was given.
    pub from: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// The catalog that lists it, where newer versions come from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<String>,
    /// Of all its files.
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Kept {
    on: bool,
    #[serde(flatten)]
    origin: Origin,
    /// The one before it, to go back to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    before: Option<Origin>,
    /// The digest of the one the user went back from. It is not offered
    /// again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left: Option<String>,
}

/// What [`look`] found.
#[derive(Debug, Clone, Serialize)]
pub struct Looked {
    #[serde(flatten)]
    pub manifest: Manifest,
    #[serde(flatten)]
    pub origin: Origin,
    /// The version that is installed, if there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub now: Option<String>,
    /// It is what is installed, to the last byte.
    pub same: bool,
    /// What it may do that the installed one may not.
    pub more: Vec<May>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Installed {
    pub id: String,
    pub on: bool,
    #[serde(flatten)]
    pub origin: Origin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<Manifest>,
    /// The version one can go back to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// Why it cannot be used.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broken: Option<String>,
    #[serde(skip)]
    pub(crate) left: Option<String>,
}

fn root(home: &Path) -> PathBuf {
    home.join("plugins")
}

/// With a prefix, as `con` alone is no folder on Windows.
fn folder(home: &Path, id: &str) -> PathBuf {
    root(home).join(format!("p-{id}"))
}

fn before(home: &Path, id: &str) -> PathBuf {
    root(home).join(format!("before-{id}"))
}

fn staged(home: &Path, digest: &str) -> PathBuf {
    root(home).join(format!("new-{digest}"))
}

fn index(home: &Path) -> Result<BTreeMap<String, Kept>, String> {
    match std::fs::read(root(home).join(INDEX)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{INDEX}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{INDEX}: {e}")),
    }
}

fn keep(home: &Path, all: &BTreeMap<String, Kept>) -> Result<(), String> {
    write(&root(home).join(INDEX), all)
}

pub(crate) fn write(to: &Path, v: &impl Serialize) -> Result<(), String> {
    let part = to.with_extension("part");
    let text = serde_json::to_vec_pretty(v).map_err(|e| e.to_string())?;
    std::fs::write(&part, text)
        .and_then(|()| std::fs::rename(&part, to))
        .map_err(|e| format!("{}: {e}", to.display()))
}

pub(crate) fn is_id(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Shown to the user, so it holds nothing that would look like something
/// else there.
pub(crate) fn is_plain(s: &str, most: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= most && !s.chars().any(hides)
}

fn hides(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    c.is_control() || c.general_category() == GeneralCategory::Format
}

/// A file inside of `dir` by a path with `/`, and nothing outside of it.
fn inside(dir: &Path, path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    let plain = p.components().all(|c| matches!(c, Component::Normal(_)));
    if path.is_empty() || !plain || path.contains(['\\', ':']) {
        return None;
    }
    let file = dir.join(p).canonicalize().ok()?;
    (file.is_file() && file.starts_with(dir.canonicalize().ok()?)).then_some(file)
}

/// The manifest in `dir`, when all it says holds.
pub fn manifest(dir: &Path) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(dir.join(MANIFEST))
        .map_err(|e| format!("there is no plugin: {MANIFEST}: {e}"))?;
    let m: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{MANIFEST}: {e}"))?;
    let no = |why: String| Err(format!("{MANIFEST}: {why}"));
    if !is_id(&m.id) {
        return no("an id has at most 40 small letters, digits and dashes".into());
    }
    if !is_plain(&m.name, 60) || !is_plain(&m.version, 30) {
        return no("it needs a name and a version, both short".into());
    }
    for s in [&m.description, &m.publisher] {
        if !s.is_empty() && !is_plain(s, 300) {
            return no("the description and the publisher are at most 300 characters".into());
        }
    }
    if m.views.is_empty() && m.commands.is_empty() && m.themes.is_empty() {
        return no("it adds nothing: no views, no commands and no themes".into());
    }
    if m.views.len() + m.commands.len() + m.themes.len() > 60 {
        return no("it adds too much: at most 60 views, commands and themes".into());
    }
    for (i, v) in m.views.iter().enumerate() {
        if !is_id(&v.id) || !is_plain(&v.name, 60) || m.views[..i].iter().any(|x| x.id == v.id) {
            return no(format!("the view {:?} needs an id and a name", v.id));
        }
        if inside(dir, &v.page).is_none() {
            return no(format!("the page {:?} is not in its folder", v.page));
        }
    }
    for c in &m.commands {
        let its = [&c.task, &c.run].into_iter().flatten();
        if !is_plain(&c.name, 60) || its.count() != 1 {
            return no(format!(
                "the command {:?} needs a name and either a task or a run",
                c.name
            ));
        }
        if c.run.as_ref().is_some_and(|r| !is_plain(r, 1000)) {
            return no(format!("the command line of {:?} is not plain", c.name));
        }
        let hidden = |t: &String| t.chars().any(|c| hides(c) && c != '\n') || t.len() > 8000;
        if c.task.as_ref().is_some_and(hidden) {
            return no(format!("the task of {:?} is not plain text", c.name));
        }
    }
    for t in &m.themes {
        let small = |f: PathBuf| f.metadata().is_ok_and(|d| d.len() <= MOST_THEME);
        if !inside(dir, t).is_some_and(small) {
            return no(format!("the theme {t:?} is not in its folder"));
        }
    }
    Ok(m)
}

/// Every file of `dir` by its path with `/`, without Git's own.
fn files(dir: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let (mut out, mut todo, mut bytes) = (BTreeMap::new(), vec![dir.to_path_buf()], 0);
    while let Some(d) = todo.pop() {
        let all = std::fs::read_dir(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        for e in all {
            let e = e.map_err(|e| e.to_string())?;
            let (path, name) = (e.path(), e.file_name());
            let kind = e.file_type().map_err(|e| e.to_string())?;
            if name == ".git" {
                continue;
            }
            if kind.is_dir() {
                todo.push(path);
                continue;
            }
            if !kind.is_file() {
                return Err(format!(
                    "{} is a link, which plugins have not",
                    path.display()
                ));
            }
            bytes += e.metadata().map_err(|e| e.to_string())?.len();
            let rel = path.strip_prefix(dir).map_err(|e| e.to_string())?;
            let rel = rel
                .to_str()
                .ok_or_else(|| format!("{} is not a name in Unicode", path.display()))?;
            out.insert(rel.replace('\\', "/"), path);
            if out.len() > MOST_FILES || bytes > MOST_BYTES {
                return Err(format!(
                    "it is too large for a plugin: at most {MOST_FILES} files and {} MB",
                    MOST_BYTES >> 20
                ));
            }
        }
    }
    Ok(out)
}

fn digest(files: &BTreeMap<String, PathBuf>) -> Result<String, String> {
    let mut all = String::new();
    for (rel, path) in files {
        let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // A name cannot hold a zero, so no two lists read the same.
        all.push_str(&format!("{rel}\0{}\0", sha256_bytes(&b)));
    }
    Ok(sha256_hex(&all))
}

/// A Git address with what is wanted of it: `address#ref:folder`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Address {
    pub(crate) url: String,
    /// A tag, a branch or a commit; else what is newest.
    at: String,
    within: String,
}

/// `from` as an address, when it is one and not a folder.
pub(crate) fn address(from: &str) -> Option<Address> {
    let (url, rest) = from.split_once('#').unwrap_or((from, ""));
    let (at, within) = rest.split_once(':').unwrap_or((rest, ""));
    let (mut url, mut at) = (url.trim_end_matches('/').to_owned(), at.to_owned());
    let known = PROTOCOLS
        .iter()
        .any(|p| url.starts_with(&format!("{p}://")));
    let short = url.split_once(':').is_some_and(|(who, path)| {
        who.contains('@') && !who.contains(['/', '\\']) && !path.starts_with('/')
    });
    if !(known || short) {
        return None;
    }
    // The page of a release or a branch, as one copies it.
    for part in ["/releases/tag/", "/tree/"] {
        if at.is_empty()
            && let Some((repo, name)) = url.clone().split_once(part)
        {
            (url, at) = (repo.to_owned(), name.to_owned());
        }
    }
    if at.is_empty() {
        at = "HEAD".into();
    }
    Some(Address {
        url,
        at,
        within: within.trim_matches('/').to_owned(),
    })
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_by(dir, PROTOCOLS, args)
}

fn git_by(dir: &Path, protocols: &[&str], args: &[&str]) -> Result<String, String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir);
    // Nothing of a repository runs here, and nothing asks.
    let nowhere = if cfg!(windows) { "NUL" } else { "/dev/null" };
    c.args(["-c", &format!("core.hooksPath={nowhere}")]);
    c.args(["-c", "core.symlinks=false", "-c", "core.autocrlf=false"]);
    c.args(["-c", "protocol.allow=never"]);
    for p in protocols {
        c.args(["-c", &format!("protocol.{p}.allow=always")]);
    }
    c.args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        .env("GIT_SSH_COMMAND", "ssh -oBatchMode=yes")
        .stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let o = c.output().map_err(|e| format!("starting git: {e}"))?;
    if o.status.success() {
        return Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned());
    }
    let why = String::from_utf8_lossy(&o.stderr);
    let why = why.lines().rfind(|l| !l.trim().is_empty());
    Err(format!("git: {}", why.unwrap_or("it did not say why")))
}

/// Fetches the plugin at `from`, a folder or a Git address, and says what
/// it is. Nothing of it is used yet.
pub fn look(home: &Path, from: &str) -> Result<Looked, String> {
    look_from(home, from, None)
}

/// [`look`], for a plugin that a catalog lists.
pub(crate) fn look_from(home: &Path, from: &str, catalog: Option<&str>) -> Result<Looked, String> {
    managed::check(Ability::Plugins)?;
    in_a_folder(&root(home), |work| {
        look_in(home, from.trim(), catalog, work)
    })
}

/// What was looked at and is not to be installed.
pub(crate) fn forget_look(home: &Path, digest: &str) {
    let _ = remove_all(&staged(home, digest));
}

/// Does something in a new folder of `root`, which goes afterwards.
fn in_a_folder<T>(root: &Path, f: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    std::fs::create_dir_all(root).map_err(|e| e.to_string())?;
    sweep(root);
    let mut raw = [0u8; 8];
    getrandom::fill(&mut raw).map_err(|e| e.to_string())?;
    let work = root.join(format!("work-{:016x}", u64::from_ne_bytes(raw)));
    std::fs::create_dir(&work).map_err(|e| e.to_string())?;
    let done = f(&work);
    let _ = remove_all(&work);
    done
}

/// Puts the files of a repository into `work`, as they are at `at`, and says
/// which commit that is.
fn check_out(work: &Path, protocols: &[&str], url: &str, at: &str) -> Result<String, String> {
    git(work, &["init", "--quiet"])?;
    let fetch = ["fetch", "--quiet", "--depth", "1", "--no-tags", "--"];
    git_by(work, protocols, &[&fetch[..], &[url, at]].concat())?;
    git(work, &["checkout", "--quiet", "--detach", "FETCH_HEAD"])?;
    git(work, &["rev-parse", "HEAD"])
}

/// Reads something in a repository, at `address#ref`, and says at which
/// commit that was.
pub(crate) fn fetched<T>(
    home: &Path,
    from: &str,
    f: impl FnOnce(&Path) -> Result<T, String>,
) -> Result<(String, T), String> {
    let a = address(from).ok_or("a Git address begins with https:// or ssh://")?;
    in_a_folder(&root(home), |work| {
        let commit = check_out(work, PROTOCOLS, &a.url, &a.at)?;
        Ok((commit, f(work)?))
    })
}

/// The plugin in `dir` as it is in the last commit there: the folder in its
/// repository, the commit, and the digest that whoever installs it gets.
pub(crate) fn committed(dir: &Path) -> Result<(String, String, Manifest, String), String> {
    let top = git(dir, &["rev-parse", "--show-toplevel"])?;
    let within = git(dir, &["rev-parse", "--show-prefix"])?;
    let within = within.trim_end_matches('/').to_owned();
    // In a folder of its own: what is old there is swept away.
    let own = std::env::temp_dir().join("director-releases");
    in_a_folder(&own, |work| {
        let commit = check_out(work, &["file"], &top, "HEAD")?;
        let dir = work.join(&within);
        let m = manifest(&dir).map_err(|e| format!("in the last commit, {e}"))?;
        let digest = digest(&files(&dir)?)?;
        Ok((within.clone(), commit, m, digest))
    })
}

fn look_in(home: &Path, from: &str, catalog: Option<&str>, work: &Path) -> Result<Looked, String> {
    let (dir, commit, from) = match address(from) {
        Some(a) => {
            let commit = check_out(work, PROTOCOLS, &a.url, &a.at)?;
            let within = Path::new(&a.within);
            let plain = within
                .components()
                .all(|c| matches!(c, Component::Normal(_)));
            if !plain || a.within.contains(['\\', ':']) {
                return Err(format!("{} is not a folder in it", a.within));
            }
            (work.join(within), Some(commit), from.to_owned())
        }
        None if from.contains("://") => {
            return Err("a Git address begins with https:// or ssh://".into());
        }
        None => {
            let dir = std::path::absolute(from).map_err(|e| format!("{from}: {e}"))?;
            if !dir.is_dir() {
                return Err(format!("{from} is not a folder"));
            }
            let from = dir.display().to_string();
            (dir, None, from)
        }
    };
    let m = manifest(&dir)?;
    let all = files(&dir)?;
    let origin = Origin {
        from,
        commit,
        catalog: catalog.map(str::to_owned),
        digest: digest(&all)?,
    };
    let to = staged(home, &origin.digest);
    let _ = remove_all(&to);
    for (rel, path) in &all {
        let f = to.join("files").join(rel);
        let made = f.parent().map_or(Ok(()), std::fs::create_dir_all);
        made.and_then(|()| std::fs::copy(path, &f))
            .map_err(|e| format!("{rel}: {e}"))?;
    }
    write(&to.join("origin.json"), &origin)?;
    let now = index(home)?.remove(&m.id);
    let old = manifest(&folder(home, &m.id))
        .ok()
        .filter(|_| now.is_some());
    Ok(Looked {
        same: now.is_some_and(|n| n.origin.digest == origin.digest),
        more: m
            .may
            .iter()
            .filter(|x| !old.as_ref().is_some_and(|o| o.may.contains(x)))
            .copied()
            .collect(),
        now: old.map(|o| o.version),
        manifest: m,
        origin,
    })
}

/// What was looked at and left goes after a day.
fn sweep(root: &Path) {
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| SystemTime::now().duration_since(t).is_ok_and(|d| d > KEPT));
        if old && (name.starts_with("new-") || name.starts_with("work-")) {
            let _ = remove_all(&e.path());
        }
    }
}

/// Also what Git wrote for reading only, which Windows does not delete.
fn remove_all(dir: &Path) -> std::io::Result<()> {
    if !dir.exists() || std::fs::remove_dir_all(dir).is_ok() {
        return Ok(());
    }
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d)?.flatten() {
            if e.file_type()?.is_dir() {
                todo.push(e.path());
            } else if cfg!(windows) {
                let mut p = e.metadata()?.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                p.set_readonly(false);
                std::fs::set_permissions(e.path(), p)?;
            }
        }
    }
    std::fs::remove_dir_all(dir)
}

/// Installs what [`look`] showed, in the place of an older one.
pub fn add(home: &Path, digest_seen: &str) -> Result<Installed, String> {
    managed::check(Ability::Plugins)?;
    if digest_seen.len() != 64 || !digest_seen.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("that is not the digest of a plugin".into());
    }
    let new = staged(home, digest_seen);
    let origin: Origin = std::fs::read(new.join("origin.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or("look at the plugin first: it is not here any more")?;
    let from = new.join("files");
    if digest(&files(&from)?)? != digest_seen {
        return Err("it was changed since it was looked at".into());
    }
    let id = manifest(&from)?.id;
    let mut all = index(home)?;
    let (now, old) = (folder(home, &id), before(home, &id));
    let was = all.remove(&id);
    let mut last = was.as_ref().and_then(|w| w.before.clone());
    if let Some(w) = &was
        && w.origin.digest != digest_seen
        && now.exists()
    {
        remove_all(&old).map_err(|e| e.to_string())?;
        std::fs::rename(&now, &old).map_err(|e| e.to_string())?;
        last = Some(w.origin.clone());
    }
    remove_all(&now).map_err(|e| e.to_string())?;
    std::fs::rename(&from, &now).map_err(|e| e.to_string())?;
    let _ = remove_all(&new);
    let k = Kept {
        on: true,
        origin,
        before: last,
        left: None,
    };
    all.insert(id.clone(), k.clone());
    keep(home, &all)?;
    Ok(shown(home, id, k))
}

fn shown(home: &Path, id: String, k: Kept) -> Installed {
    let m = manifest(&folder(home, &id));
    let old = k.before.as_ref().map(|_| manifest(&before(home, &id)));
    Installed {
        on: k.on,
        origin: k.origin,
        before: old.and_then(|m| Some(m.ok()?.version)),
        broken: m.as_ref().err().cloned(),
        manifest: m.ok(),
        left: k.left,
        id,
    }
}

/// All that are installed. None is on where the administrator does not
/// allow them.
pub fn all(home: &Path) -> Result<Vec<Installed>, String> {
    let may = managed::check(Ability::Plugins).is_ok();
    let all = index(home)?.into_iter();
    Ok(all
        .map(|(id, k)| {
            let mut p = shown(home, id, k);
            p.on &= may && p.broken.is_none();
            p
        })
        .collect())
}

fn change(
    home: &Path,
    id: &str,
    f: impl FnOnce(&mut Kept) -> Result<(), String>,
) -> Result<Installed, String> {
    let mut all = index(home)?;
    let k = all
        .get_mut(id)
        .ok_or_else(|| format!("no plugin is called {id}"))?;
    f(k)?;
    let k = k.clone();
    keep(home, &all)?;
    Ok(shown(home, id.to_owned(), k))
}

pub fn set_on(home: &Path, id: &str, on: bool) -> Result<Installed, String> {
    if on {
        managed::check(Ability::Plugins)?;
    }
    change(home, id, |k| {
        k.on = on;
        Ok(())
    })
}

/// Goes back to the version before, which then can be left the same way.
pub fn back(home: &Path, id: &str) -> Result<Installed, String> {
    change(home, id, |k| {
        let last = k.before.take().ok_or("there is no version before it")?;
        let (now, old) = (folder(home, id), before(home, id));
        let aside = root(home).join(format!("work-{id}"));
        remove_all(&aside)
            .and_then(|()| std::fs::rename(&now, &aside))
            .and_then(|()| std::fs::rename(&old, &now))
            .and_then(|()| std::fs::rename(&aside, &old))
            .map_err(|e| e.to_string())?;
        k.left = Some(k.origin.digest.clone());
        k.before = Some(std::mem::replace(&mut k.origin, last));
        Ok(())
    })
}

pub fn remove(home: &Path, id: &str) -> Result<(), String> {
    let mut all = index(home)?;
    if all.remove(id).is_none() {
        return Err(format!("no plugin is called {id}"));
    }
    keep(home, &all)?;
    for d in [folder(home, id), before(home, id)] {
        remove_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    Ok(())
}

/// A file of a plugin, for its views.
pub fn file(home: &Path, id: &str, path: &str) -> Option<PathBuf> {
    is_id(id).then(|| inside(&folder(home, id), path))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            let f = dir.join(name);
            std::fs::create_dir_all(f.parent().expect("parent")).expect("dir");
            std::fs::write(f, text).expect("write");
        }
    }

    fn plugin(version: &str, more: &str) -> String {
        format!(
            r#"{{"id": "notes", "name": "Notes", "version": "{version}",
                "views": [{{"id": "all", "name": "Notes", "page": "web/index.html"}}]{more}}}"#
        )
    }

    #[test]
    fn what_is_installed_is_what_was_shown() {
        let t = tempfile::tempdir().expect("tmp");
        let (home, dir) = (t.path().join("home"), t.path().join("notes"));
        put(
            &dir,
            &[(MANIFEST, &plugin("1", "")), ("web/index.html", "one")],
        );
        let from = dir.to_str().expect("utf-8");
        let one = look(&home, from).expect("look");
        assert_eq!((one.now.as_deref(), one.same), (None, false));
        assert!(
            all(&home).expect("all").is_empty(),
            "looking installs nothing"
        );
        // It changes on disk before the user agrees: they get what they saw.
        put(
            &dir,
            &[
                ("web/index.html", "two"),
                (MANIFEST, &plugin("2", r#", "may": ["files"]"#)),
            ],
        );
        let p = add(&home, &one.origin.digest).expect("add");
        assert_eq!(p.manifest.expect("manifest").version, "1");
        let page = file(&home, "notes", "web/index.html").expect("page");
        assert_eq!(std::fs::read_to_string(page).expect("read"), "one");
        add(&home, &one.origin.digest).expect_err("only once");

        let two = look(&home, from).expect("look");
        assert_eq!((two.now.as_deref(), two.same), (Some("1"), false));
        assert_eq!(two.more, [May::Files], "says what is new");
        let p = add(&home, &two.origin.digest).expect("add");
        assert_eq!(p.before.as_deref(), Some("1"));
        assert!(look(&home, from).expect("look").same);
        let p = back(&home, "notes").expect("back");
        assert_eq!(p.manifest.expect("manifest").version, "1");
        assert_eq!(p.before.as_deref(), Some("2"));
        let p = set_on(&home, "notes", false).expect("off");
        assert!(!p.on);
        remove(&home, "notes").expect("remove");
        assert!(all(&home).expect("all").is_empty());
        assert!(file(&home, "notes", "web/index.html").is_none());
        remove(&home, "notes").expect_err("gone");
    }

    #[test]
    fn a_plugin_stays_in_its_folder() {
        let t = tempfile::tempdir().expect("tmp");
        let (home, dir) = (t.path().join("home"), t.path().join("notes"));
        put(
            &dir,
            &[(MANIFEST, &plugin("1", "")), ("web/index.html", "one")],
        );
        put(t.path(), &[("secret.txt", "s")]);
        let l = look(&home, dir.to_str().expect("utf-8")).expect("look");
        add(&home, &l.origin.digest).expect("add");
        for p in [
            "",
            ".",
            "web",
            "../plugins.json",
            "web/../../plugins.json",
            "/etc/passwd",
            "web\\index.html",
            "web/index.html:x",
            "C:/x",
        ] {
            assert!(file(&home, "notes", p).is_none(), "{p}");
        }
        assert!(file(&home, "../p-notes", "web/index.html").is_none());
        for (text, why) in [
            (
                plugin("1", "").replace("web/index.html", "../secret.txt"),
                "not in its folder",
            ),
            (plugin("1", r#", "themes": ["no.conf"]"#), "theme"),
            (
                plugin("1", r#", "commands": [{"name": "x"}]"#),
                "either a task",
            ),
            (
                plugin(
                    "1",
                    r#", "commands": [{"name": "x", "run": "a", "task": "b"}]"#,
                ),
                "either a task",
            ),
            (
                plugin("1", r#", "commands": [{"name": "x", "run": "ls\nrm x"}]"#),
                "not plain",
            ),
            (
                plugin("1", r#", "commands": [{"name": "x", "run": "ls \u202e"}]"#),
                "not plain",
            ),
            (plugin("1", r#", "may": ["everything"]"#), "everything"),
            (plugin("1", r#", "worker": "x.js""#), "worker"),
            (plugin("1", "").replace("\"notes\"", "\"../x\""), "an id"),
            (
                r#"{"id": "x", "name": "X", "version": "1"}"#.into(),
                "adds nothing",
            ),
        ] {
            put(&dir, &[(MANIFEST, &text)]);
            let e = look(&home, dir.to_str().expect("utf-8")).expect_err(why);
            assert!(e.contains(why), "{e}");
        }
    }

    #[test]
    fn an_address_says_which_one() {
        let a = |s: &str| address(s).map(|a| (a.url, a.at, a.within));
        let is = |u: &str, at: &str, w: &str| Some((u.to_owned(), at.to_owned(), w.to_owned()));
        assert_eq!(a("https://x.org/a/b"), is("https://x.org/a/b", "HEAD", ""));
        assert_eq!(
            a("https://x.org/a/b#v1:p/q"),
            is("https://x.org/a/b", "v1", "p/q")
        );
        assert_eq!(
            a("https://x.org/a/b/releases/tag/v2"),
            is("https://x.org/a/b", "v2", "")
        );
        assert_eq!(
            a("https://x.org/a/b/tree/main"),
            is("https://x.org/a/b", "main", "")
        );
        assert_eq!(a("git@x.org:a/b.git"), is("git@x.org:a/b.git", "HEAD", ""));
        for s in [
            "C:/x",
            "C:\\x",
            "./x",
            "http://x.org/a",
            "ext::sh -c x",
            "/a@b:c",
        ] {
            assert_eq!(a(s), None, "{s}");
        }
        let t = tempfile::tempdir().expect("tmp");
        look(t.path(), "http://x.org/a").expect_err("not encrypted");
    }

    #[test]
    fn a_plugin_comes_from_a_repository_at_a_commit() {
        let t = tempfile::tempdir().expect("tmp");
        let (home, repo) = (t.path().join("home"), t.path().join("repo"));
        put(
            &repo,
            &[
                ("p/director-plugin.json", &plugin("1", "")),
                ("p/web/index.html", "one"),
            ],
        );
        let git = |args: &[&str]| {
            let who = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
            let o = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(who)
                .args(args)
                .output()
                .expect("git");
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_owned()
        };
        git(&["init", "--quiet"]);
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "one"]);
        git(&["tag", "v1"]);
        put(&repo, &[("p/web/index.html", "two")]);
        git(&["commit", "--quiet", "-am", "two"]);
        let path = repo.to_string_lossy().replace('\\', "/");
        let url = format!("file:///{}", path.trim_start_matches('/'));
        let l = look(&home, &format!("{url}#v1:p")).expect("look");
        assert_eq!(l.origin.commit, Some(git(&["rev-parse", "v1"])));
        add(&home, &l.origin.digest).expect("add");
        let page = file(&home, "notes", "web/index.html").expect("page");
        assert_eq!(std::fs::read_to_string(page).expect("read"), "one");
        look(&home, &format!("{url}#v1:../x")).expect_err("outside");
        look(&home, &format!("{url}#nothing")).expect_err("no such tag");
        let left = std::fs::read_dir(home.join("plugins"))
            .expect("dir")
            .flatten();
        let left: Vec<_> = left.map(|e| e.file_name()).collect();
        assert!(
            !left
                .iter()
                .any(|n| n.to_string_lossy().starts_with("work-")),
            "{left:?}"
        );
    }
}
