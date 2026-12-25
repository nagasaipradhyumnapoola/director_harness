//! What makes this computer's Director this one, for copies of a machine
//! image (ADR-088). A copy has the same token of the API and the same
//! phones that may reach it, and would take the other's jobs for its own.
//!
//! With [`INSTANCE`] set to something each copy has for itself, such as the
//! id its cloud gave it, a copy sees that it is one and starts anew.

use std::path::{Path, PathBuf};

/// Set to the id of the machine in the environment that starts Director.
pub const INSTANCE: &str = "DIRECTOR_INSTANCE_ID";
/// How many replaced identities are kept.
const KEPT: usize = 5;

/// The id of this machine, when it was given one.
pub fn instance() -> Option<String> {
    std::env::var(INSTANCE)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// A short name for an id, for where the id itself is too long or says
/// more than others need to know.
pub fn short(id: &str) -> String {
    // FNV-1a: it tells copies apart, and guards nothing.
    let h = id.bytes().fold(0x811c_9dc5_u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    format!("{h:08x}")
}

/// What a runtime calls itself. Two copies with one name would take each
/// other's jobs for their own.
pub fn holder(name: &str, id: Option<&str>) -> String {
    match id {
        Some(id) => format!("{name}-{}", short(id)),
        None => name.to_owned(),
    }
}

/// Sees whether this is a copy of the machine that ran here before, and
/// then replaces the identity. Without an id nothing ever changes. Returns
/// where the old identity went.
pub fn settle(home: &Path, id: Option<&str>) -> std::io::Result<Option<PathBuf>> {
    let Some(id) = id else {
        return Ok(None);
    };
    let file = home.join("instance");
    let before = match std::fs::read_to_string(&file) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    // Its first start with an id is no reason to change anything.
    let went = match before {
        Some(b) if b.trim() == id => return Ok(None),
        Some(_) => reset(home)?,
        None => None,
    };
    std::fs::create_dir_all(home)?;
    std::fs::write(&file, id)?;
    Ok(went)
}

/// Sets aside the token of the API and the phones that may reach this
/// computer. The next start makes a new token. `None` when there was nothing.
pub fn reset(home: &Path) -> std::io::Result<Option<PathBuf>> {
    let mut found = vec![PathBuf::from("server").join("token")];
    if let Ok(all) = std::fs::read_dir(home.join("projects")) {
        for p in all.flatten() {
            found.push(
                PathBuf::from("projects")
                    .join(p.file_name())
                    .join("cloud")
                    .join("live.json"),
            );
        }
    }
    found.retain(|f| home.join(f).is_file());
    if found.is_empty() {
        return Ok(None);
    }
    let all = home.join("identity-backups");
    let name = chrono::Utc::now().format("%Y%m%d-%H%M%S-%6f").to_string();
    let to = all.join(name);
    for f in &found {
        let there = to.join(f);
        if let Some(d) = there.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::rename(home.join(f), there)?;
    }
    let mut old: Vec<PathBuf> = std::fs::read_dir(&all)?
        .flatten()
        .map(|e| e.path())
        .collect();
    old.sort();
    for o in old.iter().rev().skip(KEPT) {
        let _ = std::fs::remove_dir_all(o);
    }
    Ok(Some(to))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_of_a_machine_gets_an_identity_of_its_own() {
        let tmp = tempfile::tempdir().expect("tmp");
        let home = tmp.path();
        let token = home.join("server").join("token");
        let live = home.join("projects/shop/cloud/live.json");
        let write = |p: &Path, t: &str| {
            std::fs::create_dir_all(p.parent().expect("dir")).expect("dir");
            std::fs::write(p, t).expect("write");
        };
        write(&token, "one");
        write(&live, "phones");
        write(&home.join("projects/shop/director.db"), "work");

        // Without an id, and the first time with one, all stays.
        assert_eq!(settle(home, None).expect("settle"), None);
        assert_eq!(settle(home, Some("i-1")).expect("settle"), None);
        assert_eq!(settle(home, Some("i-1")).expect("settle"), None);
        assert!(token.exists() && live.exists());

        // The copy: the work stays, and what others know of it does not.
        let went = settle(home, Some("i-2")).expect("settle").expect("moved");
        assert!(!token.exists() && !live.exists());
        assert!(home.join("projects/shop/director.db").exists());
        let old = std::fs::read_to_string(went.join("server").join("token"));
        assert_eq!(old.expect("kept"), "one");
        assert_eq!(settle(home, Some("i-2")).expect("settle"), None);

        for _ in 0..KEPT + 2 {
            write(&token, "again");
            reset(home).expect("reset").expect("moved");
        }
        let kept = std::fs::read_dir(home.join("identity-backups")).expect("dir");
        assert_eq!(kept.count(), KEPT);
        assert_eq!(reset(home).expect("reset"), None);
    }

    #[test]
    fn short_names_differ_and_stay() {
        assert_eq!(short("i-1"), short("i-1"));
        assert_ne!(short("i-1"), short("i-2"));
        assert_eq!(short("i-1").len(), 8);
        assert_eq!(holder("box", None), "box");
        assert_eq!(holder("box", Some("i-1")), format!("box-{}", short("i-1")));
    }
}
