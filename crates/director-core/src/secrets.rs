//! A project's secrets: environment variables for what the user starts in it
//! (O-B06), and, where the user says so, for the commands that check work
//! nobody watches (ADR-038). The values are in the OS keychain. The
//! project's state folder has only their names and who may have them, in a
//! file that never leaves this computer: it is in no checkpoint and no sync,
//! so nobody else decides what is handed out here.
//!
//! A `DIRECTOR_SECRET_<NAME>` variable wins over the keychain, as with
//! model keys. Where there is no keychain, on a server or in CI, it is the
//! way to give the checks a secret.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use director_providers::keys::KeyStore;
use director_tools::{GIVEN, SecretEnv};
use serde::{Deserialize, Serialize};

/// The file of names in a project's state folder.
pub const FILE: &str = "secrets.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Secret {
    pub name: String,
    #[serde(flatten)]
    pub who: Who,
}

/// Who gets a secret besides the user's own shells. All off unless asked
/// for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Who {
    /// Agents in a terminal. An agent may send what it reads to its model's
    /// provider.
    pub agents: bool,
    /// The commands that check work, also while nobody watches. They run
    /// code the model wrote.
    pub checks: bool,
    /// All of this also on the user's other machines: it may leave this
    /// computer.
    pub machines: bool,
}

/// What is being started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    /// A shell or a command of the user's own.
    User,
    Agent,
    Checks,
}

/// Where it is started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Here,
    /// One of the user's other machines.
    Machine,
}

impl Who {
    const fn gets(self, what: For, place: Place) -> bool {
        let who = match what {
            For::User => true,
            For::Agent => self.agents,
            For::Checks => self.checks,
        };
        who && (self.machines || matches!(place, Place::Here))
    }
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
/// own and only who gets it changes. Without `who`, one that exists keeps
/// that, and a new one is for the user's shells here.
pub fn set(
    state: &Path,
    keys: &dyn KeyStore,
    name: &str,
    value: Option<&str>,
    who: Option<Who>,
) -> Result<Who, String> {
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
    let had = at.and_then(|i| all.get(i)).map(|s| s.who);
    let who = who.or(had).unwrap_or_default();
    // Found out now, and not when a run starts in the night.
    if let Some(v) = value.filter(|v| who.checks && !v.is_empty()) {
        SecretEnv::new(vec![(name.to_owned(), v.to_owned())])?;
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
        who,
    };
    match at {
        Some(i) => all[i] = s,
        None => all.push(s),
    }
    all.sort_by(|a, b| a.name.cmp(&b.name));
    save(state, &all)?;
    Ok(who)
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

/// This process's own environment, where it can be read as text.
fn given() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter_map(|(k, v)| {
            let (prefix, name) = k.split_at_checked(GIVEN.len())?;
            (prefix.eq_ignore_ascii_case(GIVEN) && !v.is_empty()).then(|| (name.to_owned(), v))
        })
        .collect()
}

/// The value of one secret. One whose value is gone is an error: a program
/// without it fails later, and says less about why.
fn value(
    state: &Path,
    keys: &dyn KeyStore,
    name: &str,
    given: &[(String, String)],
) -> Result<String, String> {
    if let Some((_, v)) = given.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
        return Ok(v.clone());
    }
    match keys.get(&entry(state, name)) {
        Ok(Some(v)) => Ok(v),
        Ok(None) => Err(format!(
            "the secret {name} has no value ({}); set it again, give it as {GIVEN}{name}, or remove it",
            keys.describe()
        )),
        Err(e) => Err(format!("the secret {name}: {e}")),
    }
}

/// The names of what something would be started with.
pub fn names(state: &Path, what: For, place: Place) -> Result<Vec<String>, String> {
    Ok(list(state)?
        .into_iter()
        .filter(|s| s.who.gets(what, place))
        .map(|s| s.name)
        .collect())
}

/// The variables to start something with.
pub fn env(
    state: &Path,
    keys: &dyn KeyStore,
    what: For,
    place: Place,
) -> Result<Vec<(String, String)>, String> {
    env_with(state, keys, what, place, &given())
}

fn env_with(
    state: &Path,
    keys: &dyn KeyStore,
    what: For,
    place: Place,
    given: &[(String, String)],
) -> Result<Vec<(String, String)>, String> {
    names(state, what, place)?
        .into_iter()
        .map(|n| value(state, keys, &n, given).map(|v| (n, v)))
        .collect()
}

/// One secret the user asked for by name, for a command of theirs.
pub fn one(
    state: &Path,
    keys: &dyn KeyStore,
    name: &str,
    place: Place,
) -> Result<(String, String), String> {
    let all = list(state)?;
    let s = all
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| format!("no secret called {name}"))?;
    if !s.who.gets(For::User, place) {
        return Err(format!(
            "the secret {name} may not leave this computer; `director secrets allow {name} \
             --machines` changes that"
        ));
    }
    value(state, keys, name, &given()).map(|v| (s.name.clone(), v))
}

/// What the checks at `place` get. Here, that includes what
/// `DIRECTOR_SECRET_` variables give them without an entry in the list.
pub fn for_checks(state: &Path, keys: &dyn KeyStore, place: Place) -> Result<SecretEnv, String> {
    for_checks_with(state, keys, place, &given())
}

fn for_checks_with(
    state: &Path,
    keys: &dyn KeyStore,
    place: Place,
    given: &[(String, String)],
) -> Result<SecretEnv, String> {
    let mut vars = env_with(state, keys, For::Checks, place, given)?;
    if place == Place::Here {
        // One in the list is for whom the list says.
        let known = list(state)?;
        for (n, v) in given {
            let listed = known.iter().any(|s| s.name.eq_ignore_ascii_case(n));
            if !listed && check_name(n).is_ok() {
                vars.push((n.clone(), v.clone()));
            }
        }
    }
    SecretEnv::new(vars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use director_providers::keys::MemoryKeys;

    const AGENTS: Who = Who {
        agents: true,
        checks: false,
        machines: false,
    };

    #[test]
    fn values_stay_in_the_keychain_and_agents_get_only_what_is_marked() {
        let (a, b) = (
            tempfile::tempdir().expect("a"),
            tempfile::tempdir().expect("b"),
        );
        let keys = MemoryKeys::default();
        set(a.path(), &keys, "DB_URL", Some("postgres://hidden"), None).expect("set");
        set(a.path(), &keys, "API_KEY", Some("two\nlines"), Some(AGENTS)).expect("set");

        let all = env(a.path(), &keys, For::User, Place::Here).expect("env");
        assert_eq!(all.len(), 2);
        assert_eq!(
            env(a.path(), &keys, For::Agent, Place::Here).expect("env"),
            [("API_KEY".to_owned(), "two\nlines".to_owned())]
        );
        let text = std::fs::read_to_string(a.path().join(FILE)).expect("file");
        assert!(
            text.contains("DB_URL") && !text.contains("hidden"),
            "{text}"
        );

        // Another project has neither the names nor the values.
        assert_eq!(env(b.path(), &keys, For::User, Place::Here), Ok(Vec::new()));
        assert!(set(b.path(), &keys, "DB_URL", None, Some(AGENTS)).is_err());

        // Who gets it changes without giving the value again.
        set(a.path(), &keys, "DB_URL", None, Some(AGENTS)).expect("scope");
        assert_eq!(
            env(a.path(), &keys, For::Agent, Place::Here)
                .expect("env")
                .len(),
            2
        );

        assert_eq!(remove(a.path(), &keys, "DB_URL"), Ok(true));
        assert_eq!(remove(a.path(), &keys, "DB_URL"), Ok(false));
        assert_eq!(keys.get(&entry(a.path(), "DB_URL")), Ok(None));
    }

    #[test]
    fn a_value_that_is_gone_and_a_bad_name_are_errors() {
        let d = tempfile::tempdir().expect("tmp");
        let keys = MemoryKeys::default();
        for bad in ["", "1A", "A-B", "A=B", "A B", "director_home"] {
            assert!(set(d.path(), &keys, bad, Some("x"), None).is_err(), "{bad}");
        }
        assert!(set(d.path(), &keys, "A", Some(""), None).is_err());
        set(d.path(), &keys, "Token", Some("x"), None).expect("set");
        assert!(set(d.path(), &keys, "TOKEN", Some("y"), None).is_err());
        let e = env(d.path(), &MemoryKeys::default(), For::User, Place::Here).expect_err("gone");
        assert!(e.contains("Token"), "{e}");
    }

    #[test]
    fn checks_and_machines_get_only_what_is_marked_for_them() {
        let d = tempfile::tempdir().expect("tmp");
        let keys = MemoryKeys::default();
        let who = |checks, machines| {
            Some(Who {
                agents: false,
                checks,
                machines,
            })
        };
        set(d.path(), &keys, "SHELL_ONLY", Some("aaaa"), None).expect("set");
        set(d.path(), &keys, "HERE", Some("bbbb"), who(true, false)).expect("set");
        set(d.path(), &keys, "AWAY", Some("cccc"), who(true, true)).expect("set");
        set(d.path(), &keys, "FAR_SHELL", Some("dddd"), who(false, true)).expect("set");
        let checks = |place, given: &[(String, String)]| {
            let s = for_checks_with(d.path(), &keys, place, given).expect("checks");
            s.vars().to_vec()
        };
        let pair = |n: &str, v: &str| (n.to_owned(), v.to_owned());
        assert_eq!(
            checks(Place::Here, &[]),
            [pair("AWAY", "cccc"), pair("HERE", "bbbb")]
        );
        assert_eq!(checks(Place::Machine, &[]), [pair("AWAY", "cccc")]);
        assert_eq!(
            names(d.path(), For::User, Place::Machine),
            Ok(vec!["AWAY".into(), "FAR_SHELL".into()])
        );
        assert_eq!(names(d.path(), For::Agent, Place::Machine), Ok(vec![]));

        // The environment wins over the keychain, adds what the list does
        // not know, and does not change who gets what the list knows.
        let given = [
            pair("AWAY", "from-env"),
            pair("SHELL_ONLY", "from-env"),
            pair("CI_ONLY", "eeee"),
            pair("no good", "ffff"),
        ];
        assert_eq!(
            checks(Place::Here, &given),
            [
                pair("AWAY", "from-env"),
                pair("HERE", "bbbb"),
                pair("CI_ONLY", "eeee")
            ]
        );
        assert_eq!(checks(Place::Machine, &given), [pair("AWAY", "from-env")]);

        // A new value keeps who gets it, and is refused when no check could
        // keep it out of its output.
        let kept = set(d.path(), &keys, "AWAY", Some("gggg"), None).expect("set");
        assert!(kept.checks && kept.machines);
        assert!(set(d.path(), &keys, "AWAY", Some("12"), None).is_err());
        assert_eq!(checks(Place::Machine, &[]), [pair("AWAY", "gggg")]);

        assert!(one(d.path(), &keys, "HERE", Place::Here).is_ok());
        let e = one(d.path(), &keys, "HERE", Place::Machine).expect_err("stays");
        assert!(e.contains("may not leave"), "{e}");
        assert!(one(d.path(), &keys, "OTHER", Place::Here).is_err());
    }
}
