//! A Chromium that is already on this computer. Director ships none: a
//! browser needs its security updates, and the one the user has gets them.

use std::path::{Path, PathBuf};

/// Names another program than the ones found here.
pub const VAR: &str = "DIRECTOR_BROWSER";

/// What a computer without one is told.
pub const NONE: &str = "No Chromium browser was found. Install Google Chrome, Microsoft Edge, \
Brave or Chromium, or name its program in DIRECTOR_BROWSER.";

/// Under the folders where programs are installed.
#[cfg(windows)]
const PLACES: &[&str] = &[
    "Google/Chrome/Application/chrome.exe",
    "Microsoft/Edge/Application/msedge.exe",
    "BraveSoftware/Brave-Browser/Application/brave.exe",
    "Chromium/Application/chrome.exe",
    "Vivaldi/Application/vivaldi.exe",
];
#[cfg(target_os = "macos")]
const PLACES: &[&str] = &[
    "Google Chrome.app/Contents/MacOS/Google Chrome",
    "Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "Brave Browser.app/Contents/MacOS/Brave Browser",
    "Chromium.app/Contents/MacOS/Chromium",
    "Vivaldi.app/Contents/MacOS/Vivaldi",
];
/// On the search path.
#[cfg(all(unix, not(target_os = "macos")))]
const PLACES: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "microsoft-edge",
    "microsoft-edge-stable",
    "brave-browser",
    "vivaldi",
];

fn folders() -> Vec<PathBuf> {
    let var = |n: &str| std::env::var_os(n).map(PathBuf::from);
    if cfg!(windows) {
        ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(|n| var(n))
            .collect()
    } else if cfg!(target_os = "macos") {
        let own = var("HOME").map(|h| h.join("Applications"));
        std::iter::once(PathBuf::from("/Applications"))
            .chain(own)
            .collect()
    } else {
        var("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default()
    }
}

/// The first of `places` that is in one of `folders`, by order of `places`:
/// which browser it is matters more than where it is installed.
fn first(places: &[&str], folders: &[PathBuf]) -> Option<PathBuf> {
    places
        .iter()
        .flat_map(|p| folders.iter().map(move |f| f.join(p)))
        .find(|p| p.is_absolute() && p.is_file())
}

/// The browser to start.
pub fn browser() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os(VAR).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(p);
        return if p.is_absolute() && p.is_file() {
            Ok(p)
        } else {
            Err(format!("{VAR} names {}, which is no program", p.display()))
        };
    }
    first(PLACES, &folders()).ok_or_else(|| NONE.to_owned())
}

/// What people call it.
pub fn name(program: &Path) -> &'static str {
    let p = program.to_string_lossy().to_lowercase();
    [
        ("edge", "Microsoft Edge"),
        ("brave", "Brave"),
        ("vivaldi", "Vivaldi"),
        ("chromium", "Chromium"),
        ("chrome", "Google Chrome"),
    ]
    .iter()
    .find(|(k, _)| p.contains(k))
    .map_or("a Chromium browser", |(_, n)| n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_browser_matters_more_than_where_it_is() {
        let dir = tempfile::tempdir().expect("dir");
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        for f in [a.join("second"), b.join("first"), b.join("second")] {
            std::fs::create_dir_all(f.parent().expect("parent")).expect("folder");
            std::fs::write(f, "").expect("file");
        }
        let folders = [a.clone(), b.clone()];
        assert_eq!(first(&["first", "second"], &folders), Some(b.join("first")));
        assert_eq!(first(&["second"], &folders), Some(a.join("second")));
        assert_eq!(first(&["none"], &folders), None);
        // A relative entry of PATH is a file of whoever wrote the project.
        assert_eq!(first(&["Cargo.toml"], &[PathBuf::from(".")]), None);
    }

    #[test]
    fn it_has_the_name_people_know() {
        assert_eq!(name(Path::new("/opt/microsoft-edge")), "Microsoft Edge");
        assert_eq!(name(Path::new("/usr/bin/chromium")), "Chromium");
        assert_eq!(name(Path::new("C:/x/chrome.exe")), "Google Chrome");
    }
}
