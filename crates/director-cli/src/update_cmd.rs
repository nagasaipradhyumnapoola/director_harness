//! `director update`: a newer release from the project's GitHub releases.
//! The binary is downloaded with the release's `SHA256SUMS` and replaces
//! this one only if its checksum matches. Release builds know where their
//! releases are (`DIRECTOR_RELEASES_URL` at build time); other builds are
//! told where with `--source`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use serde::Deserialize;
use sha2::{Digest, Sha256};

/// The largest binary accepted.
const MAX_BYTES: usize = 300 << 20;

#[derive(Args)]
pub struct UpdateArgs {
    /// Only say whether a newer release exists.
    #[arg(long)]
    check: bool,
    /// The releases API to ask, such as
    /// https://api.github.com/repos/OWNER/NAME/releases/latest.
    #[arg(long, env = "DIRECTOR_RELEASES_URL")]
    source: Option<String>,
    /// Write the new binary here instead of replacing this one.
    #[arg(long, hide = true)]
    install_to: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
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

/// `v1.2.3` or `1.2.3` as numbers; anything after a `-` is a pre-release,
/// never offered.
fn version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim().trim_start_matches('v');
    if s.contains('-') {
        return None;
    }
    let mut p = s.split('.').map(|x| x.parse::<u64>().ok());
    Some((p.next()??, p.next()??, p.next().flatten().unwrap_or(0)))
}

/// Only https, or http to this computer (for testing a mirror locally).
fn allowed(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://127.0.0.1:")
        || url.starts_with("http://localhost:")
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
    let http = reqwest::Client::builder()
        .user_agent(concat!("director/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(300))
        // Downloads redirect to storage; never to plain http.
        .redirect(reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() >= 5 {
                a.error("too many redirects")
            } else if allowed(a.url().as_str()) {
                a.follow()
            } else {
                a.stop()
            }
        }))
        .build()?;
    let release: Release = serde_json::from_slice(&fetch(&http, &source).await?)
        .context("the releases API answered something else")?;
    let current = env!("CARGO_PKG_VERSION");
    let newer = match (version(&release.tag_name), version(current)) {
        (Some(n), Some(c)) => n > c,
        _ => false,
    };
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
    let name = asset_name();
    let url_of = |n: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == n)
            .map(|a| a.browser_download_url.clone())
    };
    let bin_url =
        url_of(&name).ok_or_else(|| anyhow!("release {} has no {name}", release.tag_name))?;
    let sums_url = url_of("SHA256SUMS").ok_or_else(|| {
        anyhow!(
            "release {} has no SHA256SUMS; not installing an unchecked binary",
            release.tag_name
        )
    })?;
    let sums = String::from_utf8(fetch(&http, &sums_url).await?).context("SHA256SUMS")?;
    let want = checksum_for(&sums, &name).ok_or_else(|| anyhow!("SHA256SUMS lists no {name}"))?;
    let bytes = fetch(&http, &bin_url).await?;
    let got: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got != want {
        bail!(
            "{name} does not match its checksum (got {got}, expected {want}); nothing was installed"
        );
    }
    let target = match args.install_to {
        Some(p) => p,
        None => std::env::current_exe().context("finding this program")?,
    };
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
    fn versions_compare_and_pre_releases_are_not_offered() {
        assert!(version("v0.2.0") > version("0.1.9"));
        assert_eq!(version("v1.2"), Some((1, 2, 0)));
        assert_eq!(version("v1.0.0-rc.1"), None);
        assert_eq!(version("nightly"), None);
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
