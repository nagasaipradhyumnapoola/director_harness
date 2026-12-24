//! `director update`: a newer release from the project's GitHub releases.
//! The binary is downloaded with the release's `SHA256SUMS` and replaces
//! this one only if its checksum matches. Release builds know where their
//! releases are (`DIRECTOR_RELEASES_URL` at build time) and, when the
//! project signs them, by which key (`DIRECTOR_UPDATE_KEY`): then the
//! checksums must be signed with it. Other builds are told where with
//! `--source`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use clap::Args;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The largest binary accepted.
const MAX_BYTES: usize = 300 << 20;
/// What the desktop app reads to update itself.
const MANIFEST: &str = "latest.json";
const SUMS: &str = "SHA256SUMS";
/// A file with the version alone. That it is among the signed checksums says
/// which version was signed, so an older release cannot pass for a new one.
const VERSION: &str = "VERSION";
/// The key that releases are signed with, as `tauri signer` writes it. What
/// a build was made with cannot be changed from outside.
const KEY: Option<&str> = option_env!("DIRECTOR_UPDATE_KEY");

#[derive(Args)]
pub struct UpdateArgs {
    /// Only say whether a newer release exists.
    #[arg(long)]
    check: bool,
    /// Take release candidates too, which come before a release for those
    /// who want to try it.
    #[arg(long)]
    rc: bool,
    /// With `--check`: print it as JSON.
    #[arg(long, requires = "check")]
    json: bool,
    /// The releases API to ask, such as
    /// https://api.github.com/repos/OWNER/NAME/releases/latest.
    #[arg(long, env = "DIRECTOR_RELEASES_URL")]
    source: Option<String>,
    /// The public key the release must be signed with, for a build that has
    /// none of its own.
    #[arg(long, env = "DIRECTOR_UPDATE_KEY", hide_env_values = true)]
    key: Option<String>,
    /// Write the new binary here instead of replacing this one.
    #[arg(long, hide = true)]
    install_to: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

impl Release {
    fn url(&self, name: &str) -> Option<&str> {
        self.assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url.as_str())
    }
}

/// The releases API gives one release, or a list of them.
#[derive(Deserialize)]
#[serde(untagged)]
enum Releases {
    Many(Vec<Release>),
    One(Box<Release>),
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// The release asset for this computer: `director-x86_64-windows.exe`,
/// `director-aarch64-macos`, `director-x86_64-linux`.
pub fn asset_name() -> String {
    format!(
        "director-{}-{}{}",
        std::env::consts::ARCH,
        std::env::consts::OS,
        std::env::consts::EXE_SUFFIX
    )
}

/// `v1.2.3`, `1.2.3` or `v1.2.3-rc.1`.
fn version(s: &str) -> Option<Version> {
    Version::parse(s.trim().trim_start_matches('v')).ok()
}

/// Where to ask: `…/releases/latest` never has a release candidate.
fn address(source: &str, rc: bool) -> String {
    match source.strip_suffix("/latest") {
        Some(all) if rc => format!("{all}?per_page=30"),
        _ => source.to_owned(),
    }
}

/// The newest of them. A release candidate only for those who asked.
fn newest(found: Releases, rc: bool) -> Option<(Version, Release)> {
    let all = match found {
        Releases::Many(all) => all,
        Releases::One(one) => vec![*one],
    };
    all.into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| Some((version(&r.tag_name)?, r)))
        .filter(|(v, r)| rc || (!r.prerelease && v.pre.is_empty()))
        .max_by(|a, b| a.0.cmp(&b.0))
}

/// What else keeps this program up to date, and how. Replacing it behind
/// the back of that would be undone or break it.
fn kept_by(exe: &Path) -> Option<&'static str> {
    if exe.components().any(|c| c.as_os_str() == "Cellar") {
        return Some("Homebrew installed this Director: `brew upgrade director` updates it");
    }
    let app = format!("director-desktop{}", std::env::consts::EXE_SUFFIX);
    exe.with_file_name(app).is_file().then_some(
        "this Director came with the desktop app and is updated with it: Settings, This app",
    )
}

/// Checks a signature that `tauri signer sign` made. Key and signature are
/// minisign's, each packed in base64 once more.
fn signed(data: &[u8], signature: &str, key: &str) -> Result<()> {
    let open = |s: &str| -> Result<String> {
        let b = base64::engine::general_purpose::STANDARD.decode(s.trim())?;
        Ok(String::from_utf8(b)?)
    };
    let key = minisign_verify::PublicKey::decode(&open(key).context("the update key")?)
        .map_err(|e| anyhow!("the update key: {e}"))?;
    let signature = minisign_verify::Signature::decode(&open(signature).context("the signature")?)
        .map_err(|e| anyhow!("the signature: {e}"))?;
    key.verify(data, &signature, false)
        .map_err(|e| anyhow!("{e}"))
}

/// Only https, or http to this computer (for testing a mirror locally).
pub fn allowed(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://127.0.0.1:")
        || url.starts_with("http://localhost:")
}

/// For downloads, which redirect to storage; never to plain http.
pub fn client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(concat!("director/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() >= 5 {
                a.error("too many redirects")
            } else if allowed(a.url().as_str()) {
                a.follow()
            } else {
                a.stop()
            }
        }))
}

/// The checksum `SHA256SUMS` gives for `name`.
pub fn checksum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let hash = it.next()?;
        let file = it.next()?.trim_start_matches('*');
        (file == name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

async fn fetch(http: &reqwest::Client, url: &str) -> Result<Vec<u8>> {
    if !allowed(url) {
        bail!("refusing {url}: releases are fetched over https");
    }
    let r = http
        .get(url)
        .send()
        .await
        .with_context(|| format!("fetching {url}"))?;
    if !r.status().is_success() {
        bail!("{url}: {}", r.status());
    }
    let b = r.bytes().await.with_context(|| format!("reading {url}"))?;
    if b.len() > MAX_BYTES {
        bail!("{url} is larger than {} MB", MAX_BYTES >> 20);
    }
    Ok(b.to_vec())
}

/// Puts the new binary in place of this one. Windows lets a running
/// program be renamed but not overwritten: the old one is moved aside.
fn install(bytes: &[u8], target: &Path) -> Result<()> {
    let new = target.with_extension("new");
    std::fs::write(&new, bytes).with_context(|| format!("writing {}", new.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755))?;
    }
    if target.exists() && cfg!(windows) {
        let old = target.with_extension("old");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(target, &old)
            .with_context(|| format!("moving {} aside", target.display()))?;
    }
    std::fs::rename(&new, target).with_context(|| format!("replacing {}", target.display()))?;
    Ok(())
}

pub async fn run(args: UpdateArgs) -> Result<ExitCode> {
    let source = args
        .source
        .or_else(|| option_env!("DIRECTOR_RELEASES_URL").map(str::to_owned))
        .ok_or_else(|| {
            anyhow!(
                "this build does not know where its releases are: pass --source <releases API URL>"
            )
        })?;
    let http = client().timeout(Duration::from_secs(300)).build()?;
    let found: Releases = serde_json::from_slice(&fetch(&http, &address(&source, args.rc)).await?)
        .context("the releases API answered something else")?;
    let current = env!("CARGO_PKG_VERSION");
    let Some((latest, release)) = newest(found, args.rc) else {
        if args.json {
            println!(
                "{}",
                serde_json::json!({"current": current, "newer": false})
            );
        } else {
            println!("Director {current}: there is no release yet.");
        }
        return Ok(ExitCode::SUCCESS);
    };
    let newer = version(current).is_some_and(|c| latest > c);
    if args.json {
        let what = serde_json::json!({
            "current": current,
            "latest": latest.to_string(),
            "newer": newer,
            "notes": release.body,
            "page": release.html_url,
            "manifest": release.url(MANIFEST),
        });
        println!("{what}");
        return Ok(ExitCode::SUCCESS);
    }
    if !newer {
        println!(
            "Director {current} is up to date (latest release {}).",
            release.tag_name
        );
        return Ok(ExitCode::SUCCESS);
    }
    if args.check {
        println!(
            "Director {} is available; this is {current}. `director update` installs it.",
            release.tag_name
        );
        return Ok(ExitCode::SUCCESS);
    }
    let target = match args.install_to {
        Some(p) => p,
        None => {
            let exe = std::env::current_exe().context("finding this program")?;
            let exe = exe.canonicalize().unwrap_or(exe);
            if let Some(why) = kept_by(&exe) {
                bail!("{why}");
            }
            exe
        }
    };
    let name = asset_name();
    let bin_url = release
        .url(&name)
        .ok_or_else(|| anyhow!("release {} has no {name}", release.tag_name))?;
    let sums_url = release.url(SUMS).ok_or_else(|| {
        anyhow!(
            "release {} has no SHA256SUMS; not installing an unchecked binary",
            release.tag_name
        )
    })?;
    let sums = fetch(&http, sums_url).await?;
    if let Some(key) = KEY.filter(|k| !k.is_empty()).or(args.key.as_deref()) {
        let sig_url = release.url("SHA256SUMS.sig").ok_or_else(|| {
            anyhow!(
                "release {} is not signed; nothing was installed",
                release.tag_name
            )
        })?;
        let sig = String::from_utf8(fetch(&http, sig_url).await?).context("SHA256SUMS.sig")?;
        signed(&sums, &sig, key).with_context(|| {
            format!(
                "release {} is not signed by who makes Director; nothing was installed",
                release.tag_name
            )
        })?;
        let of = checksum_for(&String::from_utf8_lossy(&sums), VERSION);
        if of != Some(hash(latest.to_string().as_bytes())) {
            bail!(
                "release {} was signed as another version; nothing was installed",
                release.tag_name
            );
        }
    } else {
        eprintln!("This build has no key to check signatures with: only the checksum is checked.");
    }
    let sums = String::from_utf8(sums).context("SHA256SUMS")?;
    let want = checksum_for(&sums, &name).ok_or_else(|| anyhow!("SHA256SUMS lists no {name}"))?;
    let bytes = fetch(&http, bin_url).await?;
    let got = hash(&bytes);
    if got != want {
        bail!(
            "{name} does not match its checksum (got {got}, expected {want}); nothing was installed"
        );
    }
    install(&bytes, &target)?;
    println!(
        "Installed Director {} at {}.",
        release.tag_name,
        target.display()
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_are_offered_to_those_who_asked() {
        assert!(version("v0.2.0") > version("0.1.9"));
        assert!(version("v1.0.0") > version("v1.0.0-rc.2"));
        assert!(version("v1.0.0-rc.10") > version("v1.0.0-rc.2"));
        assert_eq!(version("nightly"), None);
        let all = || -> Releases {
            serde_json::from_value(serde_json::json!([
                {"tag_name": "v2.0.0", "draft": true},
                {"tag_name": "v1.1.0-rc.1", "prerelease": true},
                {"tag_name": "nightly"},
                {"tag_name": "v1.0.0"},
                {"tag_name": "v0.9.0"},
            ]))
            .expect("releases")
        };
        let of = |rc| newest(all(), rc).map(|(_, r)| r.tag_name);
        assert_eq!(of(false).as_deref(), Some("v1.0.0"));
        assert_eq!(of(true).as_deref(), Some("v1.1.0-rc.1"));
        let at = "https://api.github.com/repos/o/n/releases/latest";
        assert_eq!(address(at, false), at);
        assert_eq!(
            address(at, true),
            "https://api.github.com/repos/o/n/releases?per_page=30"
        );
    }

    #[test]
    fn what_something_else_updates_is_left_to_it() {
        let dir = tempfile::tempdir().expect("tmp");
        let exe = dir.path().join("director");
        assert_eq!(kept_by(&exe), None);
        let brew = Path::new("/opt/homebrew/Cellar/director/1.0.0/bin/director");
        assert!(kept_by(brew).is_some_and(|w| w.contains("brew upgrade")));
        let app = format!("director-desktop{}", std::env::consts::EXE_SUFFIX);
        std::fs::write(dir.path().join(app), "").expect("write");
        assert!(kept_by(&exe).is_some_and(|w| w.contains("desktop app")));
    }

    #[test]
    fn a_checksum_is_found_by_exact_name() {
        let h = "a".repeat(64);
        let sums = format!(
            "{h}  director-x86_64-linux\n{}  *director-x86_64-windows.exe\n",
            "B".repeat(64)
        );
        assert_eq!(checksum_for(&sums, "director-x86_64-linux"), Some(h));
        assert_eq!(
            checksum_for(&sums, "director-x86_64-windows.exe"),
            Some("b".repeat(64))
        );
        assert_eq!(checksum_for(&sums, "director-x86_64"), None);
        assert_eq!(
            checksum_for("short  director-x86_64-linux", "director-x86_64-linux"),
            None
        );
    }

    #[test]
    fn only_https_or_this_computer() {
        assert!(allowed("https://api.github.com/repos/a/b/releases/latest"));
        assert!(allowed("http://127.0.0.1:8080/x"));
        assert!(!allowed("http://example.com/x"));
        assert!(!allowed("file:///etc/passwd"));
    }
}
