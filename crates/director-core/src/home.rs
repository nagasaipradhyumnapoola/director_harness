//! Director's per-user directory (`~/.director`), for what belongs to the
//! user rather than to one project: global skills, trusted policies.

use std::path::PathBuf;

/// `$DIRECTOR_HOME`, or `.director` in the user's home directory.
pub fn director_home() -> Option<PathBuf> {
    if let Some(h) = std::env::var_os("DIRECTOR_HOME").filter(|h| !h.is_empty()) {
        return Some(PathBuf::from(h));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".director"))
}

/// Whether `line` (a repository and a fingerprint) is recorded in the trust
/// file `file` under `home`. Trust is per repository and per exact content:
/// any change to the files needs confirming again.
pub fn is_trusted(home: Option<&std::path::Path>, file: &str, line: &str) -> bool {
    let Some(home) = home else { return false };
    std::fs::read_to_string(home.join(file)).is_ok_and(|t| t.lines().any(|l| l.trim_end() == line))
}

/// Records `line` in the trust file `file` under `home`.
pub fn add_trusted(home: &std::path::Path, file: &str, line: &str) -> std::io::Result<()> {
    if is_trusted(Some(home), file, line) {
        return Ok(());
    }
    std::fs::create_dir_all(home)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join(file))?;
    std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes())
}
