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
