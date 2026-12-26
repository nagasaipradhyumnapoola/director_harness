//! Catalogs: lists of plugins that somebody keeps in a Git repository, as a
//! `director-catalog.json` at its root (row O-J05, ADR-097).
//!
//! A catalog names each plugin's repository, and for each release the exact
//! commit and the digest of its files. So who can write to a plugin's
//! repository, but not to the catalog, changes nothing for those who install
//! from the catalog: other files have another digest, and are refused.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use director_contracts::managed::{self, Ability};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::plugins::{self, Installed, Looked, May, is_id, is_plain, write};

pub const CATALOG: &str = "director-catalog.json";
const SOURCES: &str = "catalogs.json";
const MOST_SOURCES: usize = 20;
const MOST_LISTED: usize = 2000;
const MOST_BYTES: u64 = 4 * 1024 * 1024;

/// One version of a plugin, to the last byte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub version: String,
    pub commit: String,
    pub digest: String,
}

/// Where a listed plugin's files are.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct At {
    /// Its repository; else the catalog's own.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// The folder in it; else its root.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub source: At,
    /// The newest first.
    pub releases: Vec<Release>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Source {
    url: String,
    /// The branch, tag or commit that is followed.
    at: String,
    name: String,
    commit: String,
    /// When it was read last, in seconds since 1970.
    read: u64,
    /// Why the last look for news failed; the list is the one before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
}

/// What happens when a catalog lists a newer version.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Newer {
    /// Nobody looks.
    Off,
    /// It is said, and the user installs it.
    #[default]
    Say,
    /// It is installed, unless it wants to do more than the one before.
    Install,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    sources: Vec<Source>,
    #[serde(default)]
    newer: Newer,
}

/// A catalog as it is shown.
#[derive(Debug, Clone, Serialize)]
pub struct Catalog {
    pub url: String,
    pub at: String,
    pub name: String,
    pub commit: String,
    pub read: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    pub plugins: Vec<Listed>,
    /// Entries that cannot be used, and why.
    pub skipped: Vec<String>,
}

/// A newer version of an installed plugin, in the catalog it is from.
#[derive(Debug, Clone, Serialize)]
pub struct Update {
    pub id: String,
    pub name: String,
    pub now: String,
    pub next: String,
    pub catalog: String,
    /// What it wants to do that the installed one may not. Known only once
    /// it was fetched.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<May>,
}

fn folder(home: &Path) -> PathBuf {
    home.join("plugins")
}

fn kept(home: &Path) -> Result<Kept, String> {
    match std::fs::read(folder(home).join(SOURCES)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{SOURCES}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Kept::default()),
        Err(e) => Err(format!("{SOURCES}: {e}")),
    }
}

fn keep(home: &Path, k: &Kept) -> Result<(), String> {
    std::fs::create_dir_all(folder(home)).map_err(|e| e.to_string())?;
    write(&folder(home).join(SOURCES), k)
}

/// Where the list of a catalog is kept between two looks.
fn copy(home: &Path, url: &str) -> PathBuf {
    let name = director_tools::sha256_hex(url);
    folder(home).join(format!("catalog-{}.json", &name[..16]))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn is_hex(s: &str, long: &[usize]) -> bool {
    long.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// An address without anything that `address#ref:folder` could take for
/// something else, and without a name and password in it.
fn is_address(url: &str) -> Result<(), String> {
    let a = plugins::address(url).ok_or("an address begins with https:// or ssh://")?;
    let who = a
        .url
        .strip_prefix("https://")
        .and_then(|r| r.split('/').next())
        .is_some_and(|host| host.contains('@'));
    if who {
        return Err(
            "leave the name and the password out of the address; Git asks its own helper".into(),
        );
    }
    if a.url != url.trim_end_matches('/') || url.contains(['#', ' ']) {
        return Err(format!("{url} is not the address of a repository"));
    }
    Ok(())
}

fn fine(l: &Listed) -> Result<(), String> {
    if !is_id(&l.id) {
        return Err("an id has at most 40 small letters, digits and dashes".into());
    }
    if !is_plain(&l.name, 60) {
        return Err("it needs a short name".into());
    }
    for s in [&l.description, &l.publisher]
        .into_iter()
        .chain(&l.categories)
    {
        if !s.is_empty() && !is_plain(s, 300) {
            return Err("its texts are at most 300 plain characters".into());
        }
    }
    if !l.source.url.is_empty() {
        is_address(&l.source.url)?;
    }
    if l.source.folder.contains(['\\', ':', '#']) || l.source.folder.split('/').any(|p| p == "..") {
        return Err(format!("{} is not a folder", l.source.folder));
    }
    let first = l.releases.first().ok_or("it has no releases")?;
    for r in &l.releases {
        if !is_plain(&r.version, 30) || !is_hex(&r.commit, &[40, 64]) || !is_hex(&r.digest, &[64]) {
            return Err(format!(
                "the release {:?} needs a version, a whole commit and a digest",
                r.version
            ));
        }
        if !std::ptr::eq(r, first) && r.version == first.version {
            return Err(format!("the version {} is there twice", r.version));
        }
    }
    Ok(())
}

/// The name and the plugins of a catalog's text, and what of it is of no
/// use. One bad entry does not hide the others.
fn read(text: &str) -> Result<(String, Vec<Listed>, Vec<String>), String> {
    #[derive(Deserialize)]
    struct Whole {
        name: String,
        plugins: Vec<Value>,
    }
    let w: Whole = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("{CATALOG}: {e}"))?;
    if !is_plain(&w.name, 60) {
        return Err(format!("{CATALOG}: it needs a short name"));
    }
    if w.plugins.len() > MOST_LISTED {
        return Err(format!("{CATALOG}: at most {MOST_LISTED} plugins"));
    }
    let (mut good, mut bad) = (Vec::<Listed>::new(), Vec::new());
    for (i, v) in w.plugins.into_iter().enumerate() {
        let id = v["id"].as_str().filter(|s| is_id(s)).map(str::to_owned);
        let which = id.unwrap_or_else(|| format!("entry {}", i + 1));
        let l = serde_json::from_value::<Listed>(v)
            .map_err(|e| e.to_string())
            .and_then(|l| fine(&l).map(|()| l));
        match l {
            Ok(l) if good.iter().any(|g| g.id == l.id) => {
                bad.push(format!("{which}: it is listed twice"));
            }
            Ok(l) => good.push(l),
            Err(e) => bad.push(format!("{which}: {e}")),
        }
    }
    Ok((w.name, good, bad))
}

/// What is wrong with the catalog in `file`, for who writes one: its name,
/// how many plugins it lists, and each entry that nobody would see.
pub fn check(file: &Path) -> Result<(String, usize, Vec<String>), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let (name, good, bad) = read(&text)?;
    Ok((name, good.len(), bad))
}

fn fetch(home: &Path, url: &str, at: &str) -> Result<Source, String> {
    let from = format!("{url}#{at}");
    let (commit, text) = plugins::fetched(home, &from, |dir| {
        let f = dir.join(CATALOG);
        let size = f
            .symlink_metadata()
            .map_err(|_| format!("there is no {CATALOG} at the root of {url} ({at})"))?;
        if !size.is_file() || size.len() > MOST_BYTES {
            return Err(format!("{CATALOG} is too large"));
        }
        std::fs::read_to_string(&f).map_err(|e| format!("{CATALOG}: {e}"))
    })?;
    let (name, ..) = read(&text)?;
    let to = copy(home, url);
    let part = to.with_extension("part");
    std::fs::write(&part, text)
        .and_then(|()| std::fs::rename(&part, &to))
        .map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(Source {
        url: url.to_owned(),
        at: at.to_owned(),
        name,
        commit,
        read: now(),
        failed: None,
    })
}

/// Adds the catalog at a Git address, or follows another branch of it.
pub fn add(home: &Path, url: &str, at: &str) -> Result<Catalog, String> {
    managed::check(Ability::Plugins)?;
    let url = url.trim().trim_end_matches('/');
    let at = Some(at.trim()).filter(|a| !a.is_empty()).unwrap_or("HEAD");
    is_address(url)?;
    if at.starts_with('-') || at.contains([':', '#']) || at.contains(char::is_whitespace) {
        return Err(format!("{at} is not a branch, a tag or a commit"));
    }
    let mut k = kept(home)?;
    if k.sources.len() >= MOST_SOURCES && !k.sources.iter().any(|s| s.url == url) {
        return Err(format!("{MOST_SOURCES} catalogs are the most"));
    }
    let new = fetch(home, url, at)?;
    match k.sources.iter_mut().find(|s| s.url == url) {
        Some(s) => *s = new.clone(),
        None => k.sources.push(new.clone()),
    }
    keep(home, &k)?;
    Ok(shown(home, new))
}

/// Forgets a catalog. What was installed from it stays.
pub fn remove(home: &Path, url: &str) -> Result<(), String> {
    let mut k = kept(home)?;
    let had = k.sources.len();
    k.sources.retain(|s| s.url != url);
    if k.sources.len() == had {
        return Err(format!("there is no catalog {url}"));
    }
    keep(home, &k)?;
    let _ = std::fs::remove_file(copy(home, url));
    Ok(())
}

/// Reads the catalogs anew, all or the one with this address. One that
/// cannot be reached keeps the list it had and says why.
pub fn refresh(home: &Path, only: Option<&str>) -> Result<Vec<Catalog>, String> {
    managed::check(Ability::Plugins)?;
    let sources = kept(home)?.sources;
    if let Some(u) = only
        && !sources.iter().any(|s| s.url == u)
    {
        return Err(format!("there is no catalog {u}"));
    }
    let mut news = BTreeMap::new();
    for s in sources.iter().filter(|s| only.is_none_or(|u| u == s.url)) {
        let new = fetch(home, &s.url, &s.at).unwrap_or_else(|e| Source {
            failed: Some(e),
            ..s.clone()
        });
        news.insert(s.url.clone(), new);
    }
    // Read again: fetching takes long, and the user may have changed it.
    let mut k = kept(home)?;
    for s in &mut k.sources {
        if let Some(n) = news.remove(&s.url) {
            *s = n;
        }
    }
    keep(home, &k)?;
    all(home)
}

fn shown(home: &Path, s: Source) -> Catalog {
    let text = std::fs::read_to_string(copy(home, &s.url)).map_err(|e| e.to_string());
    let (plugins, skipped, broken) = match text.and_then(|t| read(&t)) {
        Ok((_, good, bad)) => (good, bad, None),
        Err(e) => (Vec::new(), Vec::new(), Some(e)),
    };
    Catalog {
        url: s.url,
        at: s.at,
        name: s.name,
        commit: s.commit,
        read: s.read,
        failed: s.failed.or(broken),
        plugins,
        skipped,
    }
}

pub fn all(home: &Path) -> Result<Vec<Catalog>, String> {
    let sources = kept(home)?.sources.into_iter();
    Ok(sources.map(|s| shown(home, s)).collect())
}

pub fn newer(home: &Path) -> Newer {
    kept(home).map(|k| k.newer).unwrap_or_default()
}

pub fn set_newer(home: &Path, to: Newer) -> Result<(), String> {
    let mut k = kept(home)?;
    k.newer = to;
    keep(home, &k)
}

/// Fetches a listed plugin and says what it is, as [`plugins::look`] does.
/// Without a catalog it is the first that lists it, and without a version
/// the newest.
pub fn look(
    home: &Path,
    id: &str,
    catalog: Option<&str>,
    version: Option<&str>,
) -> Result<Looked, String> {
    let all = all(home)?;
    let its =
        |c: &&Catalog| catalog.is_none_or(|u| u == c.url) && c.plugins.iter().any(|p| p.id == id);
    let c = all
        .iter()
        .find(its)
        .ok_or_else(|| format!("no catalog lists {id}"))?;
    let l = c.plugins.iter().find(|p| p.id == id);
    let l = l.ok_or_else(|| format!("no catalog lists {id}"))?;
    let r = match version {
        Some(v) => l.releases.iter().find(|r| r.version == v),
        None => l.releases.first(),
    };
    let r = r.ok_or_else(|| format!("{} lists no such version of {id}", c.name))?;
    let url = if l.source.url.is_empty() {
        &c.url
    } else {
        &l.source.url
    };
    let within = l.source.folder.trim_matches('/');
    let mut from = format!("{url}#{}", r.commit);
    if !within.is_empty() {
        from.push_str(&format!(":{within}"));
    }
    let seen = plugins::look_from(home, &from, Some(&c.url))?;
    if seen.origin.digest != r.digest || seen.manifest.id != l.id {
        plugins::forget_look(home, &seen.origin.digest);
        return Err(format!(
            "what is there is not what {} lists as {id} {}; nothing was installed",
            c.name, r.version
        ));
    }
    Ok(seen)
}

/// Newer versions of what is installed, by the lists as they were read last.
pub fn updates(home: &Path) -> Result<Vec<Update>, String> {
    let all = all(home)?;
    let installed = plugins::all(home)?.into_iter();
    Ok(installed
        .filter_map(|p| newer_of(&all, &p))
        .collect::<Vec<_>>())
}

fn newer_of(all: &[Catalog], p: &Installed) -> Option<Update> {
    let from = p.origin.catalog.as_ref()?;
    let c = all.iter().find(|c| c.url == *from)?;
    let l = c.plugins.iter().find(|l| l.id == p.id)?;
    let newest = l.releases.first()?;
    // Whoever went back to an older one did so for a reason.
    let left = p.left.as_deref() == Some(newest.digest.as_str());
    if newest.digest == p.origin.digest || left {
        return None;
    }
    Some(Update {
        id: p.id.clone(),
        name: l.name.clone(),
        now: p
            .manifest
            .as_ref()
            .map(|m| m.version.clone())
            .unwrap_or_default(),
        next: newest.version.clone(),
        catalog: c.url.clone(),
        more: Vec::new(),
    })
}

/// Looks for news in all catalogs, and installs them when the user chose
/// that. What wants to do more than it may now waits for the user. Says what
/// was installed and what is left to install.
pub fn keep_new(home: &Path) -> Result<(Vec<String>, Vec<Update>), String> {
    let how = newer(home);
    if how == Newer::Off || kept(home)?.sources.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    refresh(home, None)?;
    let (mut done, mut left) = (Vec::new(), Vec::new());
    for mut u in updates(home)? {
        if how != Newer::Install {
            left.push(u);
            continue;
        }
        match look(home, &u.id, Some(&u.catalog), None) {
            Ok(l) if l.more.is_empty() => {
                plugins::add(home, &l.origin.digest)?;
                done.push(format!("{} {}", u.name, u.next));
            }
            Ok(l) => {
                u.more = l.more;
                left.push(u);
            }
            // Said when the user installs it by hand.
            Err(_) => left.push(u),
        }
    }
    Ok((done, left))
}

/// A release as a catalog lists it, of the plugin in `dir` as it is in the
/// last commit there. What was changed since is not in it.
pub fn release(dir: &Path) -> Result<(At, Release), String> {
    let (within, commit, m, digest) = plugins::committed(dir)?;
    Ok((
        At {
            url: String::new(),
            folder: within,
        },
        Release {
            version: m.version,
            commit,
            digest,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::MANIFEST;
    use std::process::Command;

    struct World {
        _tmp: tempfile::TempDir,
        home: PathBuf,
        repo: PathBuf,
        url: String,
    }

    impl World {
        fn new() -> Self {
            let tmp = tempfile::tempdir().expect("tmp");
            let (home, repo) = (tmp.path().join("home"), tmp.path().join("repo"));
            std::fs::create_dir_all(&repo).expect("dir");
            let path = repo.to_string_lossy().replace('\\', "/");
            let url = format!("file:///{}", path.trim_start_matches('/'));
            let w = Self {
                _tmp: tmp,
                home,
                repo,
                url,
            };
            w.git(&["init", "--quiet", "-b", "main"]);
            w
        }
        fn git(&self, args: &[&str]) {
            let who = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
            let o = Command::new("git")
                .arg("-C")
                .arg(&self.repo)
                .args(who)
                .args(args)
                .output()
                .expect("git");
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }
        fn put(&self, name: &str, text: &str) {
            let f = self.repo.join(name);
            std::fs::create_dir_all(f.parent().expect("parent")).expect("dir");
            std::fs::write(f, text).expect("write");
        }
        fn save(&self) {
            self.git(&["add", "."]);
            self.git(&["commit", "--quiet", "-m", "x"]);
        }
        /// A version of the plugin, committed, as the catalog lists it.
        fn version(&self, v: &str, more: &str) -> Release {
            self.put(
                &format!("p/dusk/{MANIFEST}"),
                &format!(
                    r#"{{"id": "dusk", "name": "Dusk", "version": "{v}", "commands":
                       [{{"name": "Look", "task": "Look around"}}]{more}}}"#
                ),
            );
            self.save();
            let (at, r) = release(&self.repo.join("p/dusk")).expect("release");
            assert_eq!(
                (at.folder.as_str(), r.version.as_str(), r.commit.len()),
                ("p/dusk", v, 40)
            );
            r
        }
        fn list(&self, releases: &[&Release]) {
            let all = serde_json::json!({"name": "Acme", "plugins": [
                {"id": "dusk", "name": "Dusk", "source": {"folder": "p/dusk"}, "releases": releases},
                {"id": "Bad Id", "name": "x", "releases": releases},
                {"id": "none", "name": "None", "releases": []},
            ]});
            self.put(CATALOG, &all.to_string());
            self.save();
        }
    }

    #[test]
    fn a_plugin_comes_from_a_catalog_and_stays_new() {
        let w = World::new();
        let one = w.version("1", "");
        w.list(&[&one]);
        let c = add(&w.home, &w.url, "main").expect("add");
        assert_eq!((c.name.as_str(), c.plugins.len()), ("Acme", 1));
        assert_eq!(c.skipped.len(), 2, "{:?}", c.skipped);
        assert!(c.skipped[1].contains("none: it has no releases"));

        let l = look(&w.home, "dusk", None, None).expect("look");
        assert_eq!(l.origin.catalog.as_deref(), Some(w.url.as_str()));
        plugins::add(&w.home, &l.origin.digest).expect("install");
        assert!(updates(&w.home).expect("updates").is_empty());

        // A newer one is said, and nothing is installed by itself.
        let two = w.version("2", "");
        w.list(&[&two, &one]);
        let (done, left) = keep_new(&w.home).expect("look for news");
        assert_eq!((done.len(), left.len()), (0, 1));
        assert_eq!((left[0].now.as_str(), left[0].next.as_str()), ("1", "2"));
        set_newer(&w.home, Newer::Install).expect("choose");
        let (done, left) = keep_new(&w.home).expect("install news");
        assert_eq!((done, left.len()), (vec!["Dusk 2".to_owned()], 0));

        // Whoever goes back stays there until there is yet another.
        plugins::back(&w.home, "dusk").expect("back");
        assert!(updates(&w.home).expect("updates").is_empty());

        // One that wants to do more waits for the user.
        let three = w.version("3", r#", "may": ["files"]"#);
        w.list(&[&three, &two, &one]);
        let (done, left) = keep_new(&w.home).expect("look");
        assert_eq!(
            (done.len(), left[0].more.as_slice()),
            (0, &[May::Files][..])
        );
        look(&w.home, "dusk", None, Some("2")).expect("an older one");
        look(&w.home, "dusk", None, Some("9")).expect_err("no such version");

        remove(&w.home, &w.url).expect("remove");
        assert_eq!(plugins::all(&w.home).expect("all").len(), 1, "it stays");
        remove(&w.home, &w.url).expect_err("gone");
    }

    #[test]
    fn other_files_than_the_listed_ones_are_refused() {
        let w = World::new();
        let mut one = w.version("1", "");
        one.digest = "0".repeat(64);
        w.list(&[&one]);
        add(&w.home, &w.url, "").expect("add");
        let e = look(&w.home, "dusk", None, None).expect_err("other files");
        assert!(e.contains("not what Acme lists"), "{e}");
        let left = std::fs::read_dir(w.home.join("plugins")).expect("dir");
        let left: Vec<_> = left.flatten().map(|e| e.file_name()).collect();
        assert!(
            !left.iter().any(|n| n.to_string_lossy().starts_with("new-")),
            "it cannot be installed either: {left:?}"
        );
    }

    #[test]
    fn a_catalog_out_of_reach_keeps_its_list() {
        let w = World::new();
        let one = w.version("1", "");
        w.list(&[&one]);
        add(&w.home, &w.url, "main").expect("add");
        std::fs::rename(&w.repo, w.repo.with_extension("away")).expect("away");
        let c = refresh(&w.home, None).expect("refresh").remove(0);
        assert!(c.failed.is_some());
        assert_eq!(c.plugins.len(), 1);
        refresh(&w.home, Some("https://other.example/x")).expect_err("no such catalog");
    }

    #[test]
    fn an_address_holds_no_password() {
        for bad in [
            "https://ann:key@x.org/a",
            "http://x.org/a",
            "C:/x",
            "https://x.org/a#v1",
        ] {
            assert!(is_address(bad).is_err(), "{bad}");
        }
        assert!(is_address("https://x.org/a/b.git").is_ok());
        assert!(is_address("git@x.org:a/b.git").is_ok());
        let t = tempfile::tempdir().expect("tmp");
        add(t.path(), "https://x.org/a", "--upload-pack=x").expect_err("no option");
    }
}
