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
//!
//! A secret can instead name where its value is kept: an item of 1Password
//! (`op://vault/item/field`) or of AWS Secrets Manager
//! (`aws-sm://secret-id`, or `aws-sm://secret-id#key` for one key of a JSON
//! secret). The value is fetched each time something starts, with the
//! user's own `op` or `aws` command and their sign-in, and never stored
//! here.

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
    /// Where the value is kept instead of the keychain.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    #[serde(flatten)]
    pub who: Who,
}

/// A value kept in a secret manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    /// `op://vault/item/field`, read with `op read`.
    OnePassword(String),
    /// `aws-sm://secret-id#key`, read with `aws secretsmanager`.
    Aws { id: String, key: Option<String> },
}

/// How long the user's tool has to give a value, unlock prompt included.
const FETCH_LIMIT: std::time::Duration = std::time::Duration::from_secs(120);

impl Reference {
    pub fn parse(r: &str) -> Result<Self, String> {
        let bad = |why: &str| Err(format!("{r:?}: {why}"));
        if r.chars().any(|c| c.is_control()) {
            return bad("a reference is one line of text");
        }
        if let Some(rest) = r.strip_prefix("op://") {
            if rest.split('/').filter(|p| !p.is_empty()).count() < 3 {
                return bad("1Password references are op://vault/item/field");
            }
            return Ok(Self::OnePassword(r.to_owned()));
        }
        if let Some(rest) = r.strip_prefix("aws-sm://") {
            let (id, key) = match rest.split_once('#') {
                Some((id, k)) if !k.is_empty() => (id, Some(k.to_owned())),
                Some(_) => return bad("say which key after #"),
                None => (rest, None),
            };
            // Names and ARNs; nothing a command line could take for an option.
            let ok = !id.is_empty()
                && !id.starts_with('-')
                && id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "/_+=.@-:".contains(c));
            if !ok {
                return bad("not the name or ARN of an AWS secret");
            }
            return Ok(Self::Aws {
                id: id.to_owned(),
                key,
            });
        }
        bad("a reference starts with op:// (1Password) or aws-sm:// (AWS Secrets Manager)")
    }

    /// The program, its arguments, and the variable that names another
    /// program to use.
    fn command(&self) -> (&'static str, Vec<String>, &'static str) {
        match self {
            Self::OnePassword(r) => (
                "op",
                vec!["read".into(), "--no-newline".into(), r.clone()],
                "DIRECTOR_OP_CLI",
            ),
            Self::Aws { id, .. } => (
                "aws",
                [
                    "secretsmanager",
                    "get-secret-value",
                    "--secret-id",
                    id,
                    "--query",
                    "SecretString",
                    "--output",
                    "text",
                ]
                .map(String::from)
                .to_vec(),
                "DIRECTOR_AWS_CLI",
            ),
        }
    }

    /// The value, from what the program printed.
    fn value(&self, printed: &str) -> Result<String, String> {
        let text = printed.trim_end_matches(['\r', '\n']);
        match self {
            Self::Aws { id, key: Some(k) } => {
                let v: serde_json::Value = serde_json::from_str(text).map_err(|_| {
                    format!("the AWS secret {id} is not JSON, so it has no key {k}")
                })?;
                match &v[k] {
                    serde_json::Value::String(s) => Ok(s.clone()),
                    serde_json::Value::Null => Err(format!("the AWS secret {id} has no key {k}")),
                    other => Ok(other.to_string()),
                }
            }
            _ => Ok(text.to_owned()),
        }
    }

    /// Fetches the value with the user's own command line tool.
    pub fn fetch(&self) -> Result<String, String> {
        let (program, args, var) = self.command();
        let exe = std::env::var_os(var).map_or_else(|| PathBuf::from(program), PathBuf::from);
        let mut c = std::process::Command::new(&exe);
        c.args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        // Not the other secrets this process was given.
        for n in director_tools::given_names() {
            c.env_remove(n);
        }
        let mut child = c.spawn().map_err(|e| {
            format!(
                "could not run {program} to read a secret: {e} (is it installed and signed in?)"
            )
        })?;
        // Read as it comes, so a full pipe cannot stop the program.
        let pipe = |r: Option<Box<dyn std::io::Read + Send>>| {
            std::thread::spawn(move || {
                let mut b = Vec::new();
                if let Some(mut r) = r {
                    let _ = r.read_to_end(&mut b);
                }
                b
            })
        };
        let stdout = pipe(child.stdout.take().map(|o| Box::new(o) as _));
        let stderr = pipe(child.stderr.take().map(|o| Box::new(o) as _));
        // An unlock prompt nobody answers must not hold a run forever.
        let until = std::time::Instant::now() + FETCH_LIMIT;
        let status = loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(st) => break st,
                None if std::time::Instant::now() >= until => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "{program} did not answer within {} seconds",
                        FETCH_LIMIT.as_secs()
                    ));
                }
                None => std::thread::sleep(std::time::Duration::from_millis(50)),
            }
        };
        let out = stdout.join().unwrap_or_default();
        let err = stderr.join().unwrap_or_default();
        if !status.success() {
            let said = String::from_utf8_lossy(&err);
            let said: String = said.trim().chars().take(300).collect();
            return Err(format!("{program} could not read the secret: {said}"));
        }
        let v = self.value(&String::from_utf8_lossy(&out))?;
        if v.is_empty() {
            return Err(format!("{program} gave an empty value"));
        }
        Ok(v)
    }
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
    let from = match (value, at.and_then(|i| all.get(i))) {
        // A value replaces where it was kept.
        (Some(_), _) | (None, None) => None,
        (None, Some(s)) => s.from.clone(),
    };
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
        from,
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

/// Adds a secret whose value is kept in a secret manager, or changes one to
/// that: a value it had in the keychain is deleted.
pub fn set_from(
    state: &Path,
    keys: &dyn KeyStore,
    name: &str,
    reference: &str,
    who: Option<Who>,
) -> Result<Who, String> {
    check_name(name)?;
    Reference::parse(reference)?;
    let _one = CHANGE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = list(state)?;
    let at = all.iter().position(|s| s.name.eq_ignore_ascii_case(name));
    if let Some(s) = at.and_then(|i| all.get(i))
        && s.name != name
    {
        return Err(format!("there is already a secret called {}", s.name));
    }
    let had = at.and_then(|i| all.get(i)).cloned();
    if had.as_ref().is_some_and(|s| s.from.is_none()) {
        keys.delete(&entry(state, name))
            .map_err(|e| format!("{} did not delete {name}: {e}", keys.describe()))?;
    }
    let who = who.or(had.map(|s| s.who)).unwrap_or_default();
    let s = Secret {
        name: name.to_owned(),
        from: Some(reference.to_owned()),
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
    if all[i].from.is_none() {
        keys.delete(&entry(state, name))
            .map_err(|e| format!("{} did not delete {name}: {e}", keys.describe()))?;
    }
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
    if let Some(r) = list(state)?
        .into_iter()
        .find(|s| s.name == name)
        .and_then(|s| s.from)
    {
        return Reference::parse(&r)?
            .fetch()
            .map_err(|e| format!("the secret {name}: {e}"));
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

    #[test]
    fn references_name_where_a_value_is_kept() {
        assert!(Reference::parse("op://Private/Item/password").is_ok());
        assert!(Reference::parse("op://Private/Item").is_err());
        assert_eq!(
            Reference::parse("aws-sm://prod/db#password"),
            Ok(Reference::Aws {
                id: "prod/db".into(),
                key: Some("password".into())
            })
        );
        for bad in [
            "aws-sm://--help",
            "aws-sm://a b",
            "aws-sm://x#",
            "vault://x",
            "op://a/b/c\nd",
        ] {
            assert!(Reference::parse(bad).is_err(), "{bad}");
        }
        let aws = Reference::parse("aws-sm://prod/db#password").expect("parse");
        assert_eq!(
            aws.value("{\"password\":\"pw1\",\"port\":5432}\n"),
            Ok("pw1".into())
        );
        assert!(aws.value("{}").is_err());
        assert!(aws.value("plain").is_err());
        let whole = Reference::parse("aws-sm://token").expect("parse");
        assert_eq!(whole.value("abc\r\n"), Ok("abc".into()));
        let (program, args, _) = whole.command();
        assert_eq!(program, "aws");
        assert!(args.windows(2).any(|w| w == ["--secret-id", "token"]));
    }

    #[test]
    fn a_reference_is_kept_instead_of_a_value() {
        let d = tempfile::tempdir().expect("tmp");
        let keys = MemoryKeys::default();
        set(d.path(), &keys, "TOKEN", Some("in-keychain"), Some(AGENTS)).expect("set");
        set_from(d.path(), &keys, "TOKEN", "op://v/i/f", None).expect("from");
        let s = &list(d.path()).expect("list")[0];
        assert_eq!(s.from.as_deref(), Some("op://v/i/f"));
        assert_eq!(s.who, AGENTS, "who gets it stays");
        assert!(
            keys.get(&entry(d.path(), "TOKEN")).expect("get").is_none(),
            "the old value is gone"
        );
        // Allowing more keeps the reference; a value replaces it.
        set(d.path(), &keys, "TOKEN", None, Some(Who::default())).expect("allow");
        assert!(list(d.path()).expect("list")[0].from.is_some());
        // Given in the environment, it wins without asking 1Password.
        let given = [("TOKEN".to_owned(), "env".to_owned())];
        assert_eq!(value(d.path(), &keys, "TOKEN", &given), Ok("env".into()));
        set(d.path(), &keys, "TOKEN", Some("back"), None).expect("value");
        assert!(list(d.path()).expect("list")[0].from.is_none());
        assert!(set_from(d.path(), &keys, "TOKEN", "nope://x", None).is_err());
    }
}
