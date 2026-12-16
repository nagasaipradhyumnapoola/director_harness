//! A project's secrets: environment variables for what the user starts in it
//! (O-B06). The values are in the OS keychain. The project's state folder
//! has only their names, in a file that never leaves this computer: it is in
//! no checkpoint and no sync, so nobody else decides what is handed out here.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use director_providers::keys::KeyStore;
use serde::{Deserialize, Serialize};

/// The file of names in a project's state folder.
pub const FILE: &str = "secrets.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    pub name: String,
    /// Agents get it too. Off unless asked for: an agent may send what it
    /// reads to its model's provider.
    #[serde(default)]
    pub agents: bool,
}

/// What is being started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    /// A shell or a command of the user's own.
    User,
    Agent,
}

/// Reading the names, changing them and writing them back is one step.
static CHANGE: Mutex<()> = Mutex::new(());

fn file(state: &Path) -> PathBuf {
    state.join(FILE)
}

/// Separate for each project, whatever its folder is called.
fn entry(state: &Path, name: &str) -> String {
    let dir = state.canonicalize().unwrap_or_else(|_| state.to_path_buf());
    let key = director_tools::sha256_bytes(dir.to_string_lossy().as_bytes());
    format!("secret:{}:{name}", &key[..16])
}

/// The project's secrets, without their values.
pub fn list(state: &Path) -> Result<Vec<Secret>, String> {
    match std::fs::read(file(state)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

fn save(state: &Path, list: &[Secret]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    let tmp = file(state).with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, file(state)))
        .map_err(|e| format!("{FILE}: {e}"))
}

fn check_name(name: &str) -> Result<(), String> {
    let ok = name.len() <= 128
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && !name.is_empty()
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !ok {
        return Err("a name has letters, digits and _, and does not start with a digit".into());
    }
    if name.to_ascii_uppercase().starts_with("DIRECTOR_") {
        return Err("names that start with DIRECTOR_ are Director's own settings".into());
    }
    Ok(())
}

/// Adds a secret or changes it. Without a value, one that exists keeps its
/// own and only who gets it changes.
pub fn set(
    state: &Path,
    keys: &dyn KeyStore,
    name: &str,
    value: Option<&str>,
    agents: bool,
) -> Result<(), String> {
    check_name(name)?;
    let _one = CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = list(state)?;
    // Windows does not tell `Key` and `KEY` apart, so no project has both.
    let at = all.iter().position(|s| s.name.eq_ignore_ascii_case(name));
    if let Some(s) = at.and_then(|i| all.get(i))
        && s.name != name
    {
        return Err(format!("there is already a secret called {}", s.name));
    }
    match value {
        Some("") => return Err("the value is empty".into()),
        Some(v) if v.contains('\0') => return Err("a value cannot contain a null character".into()),
        Some(v) => keys
            .set(&entry(state, name), v)
            .map_err(|e| format!("{} did not take {name}: {e}", keys.describe()))?,
        None if at.is_none() => return Err(format!("{name} has no value yet")),
        None => {}
    }
    let s = Secret {
        name: name.to_owned(),
        agents,
    };
    match at {
        Some(i) => all[i] = s,
        None => all.push(s),
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    save(state, &all)
}

/// Deletes a secret, its value first. Returns whether there was one.
pub fn remove(state: &Path, keys: &dyn KeyStore, name: &str) -> Result<bool, String> {
    let _one = CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = list(state)?;
    let Some(i) = all.iter().position(|s| s.name == name) else {
        return Ok(false);
    };
    keys.delete(&entry(state, name))
        .map_err(|e| format!("{} did not delete {name}: {e}", keys.describe()))?;
    all.remove(i);
    save(state, &all)?;
    Ok(true)
}

/// The variables to start something with. One whose value is gone is an
/// error: a program without it fails later, and says less about why.
pub fn env(state: &Path, keys: &dyn KeyStore, what: For) -> Result<Vec<(String, String)>, String> {
    list(state)?
        .into_iter()
        .filter(|s| what == For::User || s.agents)
        .map(|s| match keys.get(&entry(state, &s.name)) {
            Ok(Some(v)) => Ok((s.name, v)),
            Ok(None) => Err(format!(
                "the secret {} has no value in {}; set it again or remove it",
                s.name,
                keys.describe()
            )),
            Err(e) => Err(format!("the secret {}: {e}", s.name)),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use director_providers::keys::MemoryKeys;

    #[test]
    fn values_stay_in_the_keychain_and_agents_get_only_what_is_marked() {
        let (a, b) = (
            tempfile::tempdir().expect("a"),
            tempfile::tempdir().expect("b"),
        );
        let keys = MemoryKeys::default();
        set(a.path(), &keys, "DB_URL", Some("postgres://hidden"), false).expect("set");
        set(a.path(), &keys, "API_KEY", Some("two\nlines"), true).expect("set");

        let all = env(a.path(), &keys, For::User).expect("env");
        assert_eq!(all.len(), 2);
        assert_eq!(
            env(a.path(), &keys, For::Agent).expect("env"),
            [("API_KEY".to_owned(), "two\nlines".to_owned())]
        );
        let text = std::fs::read_to_string(a.path().join(FILE)).expect("file");
        assert!(
            text.contains("DB_URL") && !text.contains("hidden"),
            "{text}"
        );

        // Another project has neither the names nor the values.
        assert_eq!(env(b.path(), &keys, For::User), Ok(Vec::new()));
        assert!(set(b.path(), &keys, "DB_URL", None, true).is_err());

        // Who gets it changes without giving the value again.
        set(a.path(), &keys, "DB_URL", None, true).expect("scope");
        assert_eq!(env(a.path(), &keys, For::Agent).expect("env").len(), 2);

        assert_eq!(remove(a.path(), &keys, "DB_URL"), Ok(true));
        assert_eq!(remove(a.path(), &keys, "DB_URL"), Ok(false));
        assert_eq!(keys.get(&entry(a.path(), "DB_URL")), Ok(None));
    }

    #[test]
    fn a_value_that_is_gone_and_a_bad_name_are_errors() {
        let d = tempfile::tempdir().expect("tmp");
        let keys = MemoryKeys::default();
        for bad in ["", "1A", "A-B", "A=B", "A B", "director_home"] {
            assert!(
                set(d.path(), &keys, bad, Some("x"), false).is_err(),
                "{bad}"
            );
        }
        assert!(set(d.path(), &keys, "A", Some(""), false).is_err());
        set(d.path(), &keys, "Token", Some("x"), false).expect("set");
        assert!(set(d.path(), &keys, "TOKEN", Some("y"), false).is_err());
        let e = env(d.path(), &MemoryKeys::default(), For::User).expect_err("gone");
        assert!(e.contains("Token"), "{e}");
    }
}
