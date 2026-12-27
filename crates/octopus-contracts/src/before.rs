//! What was written before the program was called Octopus (ADR-103). Up to
//! 0.2.0 it was Director, and wrote that name into the user's home and into
//! projects. All of it is still found: a project's rules above all must not
//! stop holding because the program has another name.

use std::path::{Path, PathBuf};
use std::time::Duration;

const HOME: &str = ".octopus";
const OLD_HOME: &str = ".director";
const JOURNAL: &str = "octopus.db";
const OLD_JOURNAL: &str = "director.db";

/// The folders in a project that are the program's own, now and before.
/// Neither is part of the project's content, and no agent's work may
/// change them.
pub const OWN_FOLDERS: [&str; 2] = [HOME, OLD_HOME];

/// Whether `name` is one of [`OWN_FOLDERS`].
pub fn is_own_folder(name: &std::ffi::OsStr) -> bool {
    OWN_FOLDERS.iter().any(|o| name == *o)
}

fn there(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

/// The program's folder in the user's home directory: the old one while
/// that is all there is.
pub(crate) fn home_in(user: &Path) -> PathBuf {
    let (new, old) = (user.join(HOME), user.join(OLD_HOME));
    if !there(&new) && there(&old) {
        old
    } else {
        new
    }
}

/// Gives the user's folder its new name. Once, when the program starts; a
/// folder that is in use keeps its name and is used as it is.
pub fn move_home() {
    if crate::home_from_environment().is_some() {
        return;
    }
    if let Some(user) = crate::user_home() {
        move_home_in(&user);
    }
}

fn move_home_in(user: &Path) {
    let (new, old) = (user.join(HOME), user.join(OLD_HOME));
    if !there(&new) && there(&old) && !served(&old) {
        let _ = std::fs::rename(old, new);
    }
}

/// Whether a server answers that wrote its port into `home`.
fn served(home: &Path) -> bool {
    let port = std::fs::read(home.join("server").join("server.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| u16::try_from(v["port"].as_u64()?).ok());
    port.is_some_and(|p| {
        let at = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, p));
        std::net::TcpStream::connect_timeout(&at, Duration::from_millis(300)).is_ok()
    })
}

/// The journal of the state folder `dir`. One with the old name gets the
/// new one, together with the files SQLite keeps beside it. Those go
/// first: a journal without its log would lack its newest entries.
pub fn journal(dir: &Path) -> PathBuf {
    let (new, old) = (dir.join(JOURNAL), dir.join(OLD_JOURNAL));
    if there(&new) || !there(&old) {
        return new;
    }
    let beside = |p: &Path, end: &str| {
        let mut n = p.as_os_str().to_owned();
        n.push(end);
        PathBuf::from(n)
    };
    let mut moved = Vec::new();
    for end in ["-wal", "-shm", ""] {
        let (from, to) = (beside(&old, end), beside(&new, end));
        if !there(&from) {
            continue;
        }
        if std::fs::rename(&from, &to).is_err() {
            for (from, to) in moved {
                let _ = std::fs::rename(to, from);
            }
            return old;
        }
        moved.push((from, to));
    }
    new
}

/// The name a file of a state folder has now.
pub fn state_file(name: &str) -> &str {
    if name == OLD_JOURNAL { JOURNAL } else { name }
}

/// Where `what` of a project is, from its root: `.octopus/<what>`, or
/// `.director/<what>` while that is all there is.
pub fn in_project(repo: &Path, what: &str) -> String {
    let (new, old) = (format!("{HOME}/{what}"), format!("{OLD_HOME}/{what}"));
    if !there(&repo.join(&new)) && there(&repo.join(&old)) {
        old
    } else {
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir()
                .join(format!("octopus-before-{name}-{}", ulid::Ulid::generate()));
            std::fs::create_dir_all(&p).expect("tmp");
            Self(p)
        }
        fn put(&self, name: &str, text: &str) {
            let p = self.0.join(name);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("dirs");
            std::fs::write(p, text).expect("write");
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_home_folder_gets_the_new_name_once() {
        let t = Tmp::new("home");
        assert!(home_in(&t.0).ends_with(HOME));
        t.put(".director/skills/a/SKILL.md", "a");
        assert!(home_in(&t.0).ends_with(OLD_HOME));
        move_home_in(&t.0);
        assert!(home_in(&t.0).ends_with(HOME));
        assert!(t.0.join(".octopus/skills/a/SKILL.md").is_file());
        assert!(!t.0.join(".director").exists());
        // Another one that turns up later replaces nothing.
        t.put(".director/skills/b/SKILL.md", "b");
        move_home_in(&t.0);
        assert!(t.0.join(".octopus/skills/a/SKILL.md").is_file());
        assert!(t.0.join(".director/skills/b/SKILL.md").is_file());
    }

    #[test]
    fn a_home_folder_with_a_running_server_stays() {
        let t = Tmp::new("served");
        let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = l.local_addr().expect("addr").port();
        t.put(
            ".director/server/server.json",
            &format!("{{\"port\":{port}}}"),
        );
        move_home_in(&t.0);
        assert!(home_in(&t.0).ends_with(OLD_HOME));
        drop(l);
        move_home_in(&t.0);
        assert!(home_in(&t.0).ends_with(HOME));
    }

    #[test]
    fn a_journal_moves_with_its_log() {
        let t = Tmp::new("journal");
        assert!(journal(&t.0).ends_with(JOURNAL));
        t.put("director.db", "db");
        t.put("director.db-wal", "log");
        assert!(journal(&t.0).ends_with(JOURNAL));
        let read = |n: &str| std::fs::read_to_string(t.0.join(n)).expect("read");
        assert_eq!(
            (read("octopus.db"), read("octopus.db-wal")),
            ("db".into(), "log".into())
        );
        // One that was synchronised in from an older version is not taken
        // for this one.
        t.put("director.db", "other");
        assert!(journal(&t.0).ends_with(JOURNAL));
        assert_eq!(read("octopus.db"), "db");
        assert_eq!(
            (state_file("director.db"), state_file("memory.db")),
            (JOURNAL, "memory.db")
        );
    }

    #[test]
    fn a_projects_files_are_found_under_either_name() {
        let t = Tmp::new("project");
        assert_eq!(
            in_project(&t.0, "workspace.toml"),
            ".octopus/workspace.toml"
        );
        t.put(".director/workspace.toml", "");
        assert_eq!(
            in_project(&t.0, "workspace.toml"),
            ".director/workspace.toml"
        );
        assert_eq!(in_project(&t.0, "skills"), ".octopus/skills");
        t.put(".octopus/workspace.toml", "");
        assert_eq!(
            in_project(&t.0, "workspace.toml"),
            ".octopus/workspace.toml"
        );
        assert!(is_own_folder(".director".as_ref()) && is_own_folder(".octopus".as_ref()));
        assert!(!is_own_folder(".github".as_ref()));
    }
}
