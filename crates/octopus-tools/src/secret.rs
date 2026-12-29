//! Secrets for the commands that check work (ADR-038). Whatever such a
//! command prints is stored as evidence and shown to a model, so the values
//! are taken out of its output before anybody sees it.

use std::fmt;

/// A variable with this prefix gives the checks on this machine a secret:
/// `OCTOPUS_SECRET_DATABASE_URL` is their `DATABASE_URL`. Nothing else that
/// Octopus starts sees it.
pub const GIVEN: &str = "OCTOPUS_SECRET_";

/// A shorter text is in too much other output to be taken out of it.
const LEAST: usize = 4;

/// Variables for checks, and how their values may show up in output.
#[derive(Clone, Default)]
pub struct SecretEnv {
    vars: Vec<(String, String)>,
    /// What to take out, and the secret it belongs to. Longest first, so
    /// that a part never breaks up the whole.
    hidden: Vec<(String, String)>,
}

impl fmt::Debug for SecretEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.names()).finish()
    }
}

/// The password in `scheme://user:password@host`: programs print it, or the
/// address without it, on their own.
fn password(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next()?;
    Some(authority.rsplit_once('@')?.0.split_once(':')?.1)
}

fn percent_encoded(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(b).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `value` as programs may print it: as it is, in JSON, in an address, and
/// for a key of several lines each line.
fn forms(value: &str) -> Vec<String> {
    let mut all = vec![value.to_owned(), value.trim().to_owned()];
    if let Some(p) = password(value) {
        all.push(p.to_owned());
    }
    if value.contains('\n') {
        all.push(value.replace("\r\n", "\n"));
        all.extend(
            value
                .lines()
                .map(str::trim)
                .filter(|l| l.len() >= 2 * LEAST && !l.starts_with("-----"))
                .map(str::to_owned),
        );
    }
    let written: Vec<String> = all
        .iter()
        .flat_map(|v| {
            let json = serde_json::Value::from(v.as_str()).to_string();
            [json.trim_matches('"').to_owned(), percent_encoded(v)]
        })
        .collect();
    all.extend(written);
    all.retain(|v| v.len() >= LEAST);
    all
}

impl SecretEnv {
    /// An error when a value is too short to be kept out of the output.
    pub fn new(vars: Vec<(String, String)>) -> Result<Self, String> {
        let mut hidden = Vec::new();
        for (name, value) in &vars {
            if value.trim().len() < LEAST {
                return Err(format!(
                    "the secret {name} is shorter than {LEAST} characters, which cannot be hidden \
                     in what a check prints"
                ));
            }
            hidden.extend(forms(value).into_iter().map(|f| (f, name.clone())));
        }
        hidden.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.cmp(b)));
        hidden.dedup_by(|a, b| a.0 == b.0);
        Ok(Self { vars, hidden })
    }

    pub const fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.vars.iter().map(|(n, _)| n.as_str())
    }

    /// The variables with their values, to start a check with.
    pub fn vars(&self) -> &[(String, String)] {
        &self.vars
    }

    /// `text` with `[NAME]` in place of each value.
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_owned();
        for (value, name) in &self.hidden {
            if out.contains(value.as_str()) {
                out = out.replace(value.as_str(), &format!("[{name}]"));
            }
        }
        out
    }
}

/// The variables of this process that are for Octopus alone: secrets for
/// checks, and how it uses memory. Another program is started without them.
pub fn given_names() -> Vec<std::ffi::OsString> {
    std::env::vars_os()
        .map(|(k, _)| k)
        .filter(|k| for_octopus(&k.to_string_lossy()))
        .collect()
}

fn for_octopus(name: &str) -> bool {
    name.get(..GIVEN.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(GIVEN))
        || crate::SPARING.is_some_and(|(n, _)| n == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(name: &str, value: &str) -> SecretEnv {
        SecretEnv::new(vec![(name.into(), value.into())]).expect("secret")
    }

    #[test]
    fn other_programs_do_not_get_what_is_for_octopus() {
        for (name, ours) in [
            ("OCTOPUS_SECRET_DB", true),
            ("octopus_secret_db", true),
            ("MallocSpaceEfficient", cfg!(target_os = "macos")),
            ("MallocStackLogging", false),
            ("PATH", false),
        ] {
            assert_eq!(for_octopus(name), ours, "{name}");
        }
    }

    #[test]
    fn values_are_taken_out_however_they_are_written() {
        let s = one("DB", "postgres://app:p%40ss/w@db.local/x?y=1");
        for (text, want) in [
            ("to postgres://app:p%40ss/w@db.local/x?y=1.", "to [DB]."),
            ("no secret here", "no secret here"),
        ] {
            assert_eq!(s.redact(text), want);
        }
        let s = one("DB", "postgres://app:hunter22@db.local/x");
        assert_eq!(
            s.redact("password hunter22 refused"),
            "password [DB] refused"
        );
        assert_eq!(
            s.redact("u=postgres%3A%2F%2Fapp%3Ahunter22%40db.local%2Fx"),
            "u=[DB]"
        );
        let s = one(
            "KEY",
            "-----BEGIN-----\nabcdefgh12345\nzyxw\"98765\n-----END-----\n",
        );
        assert_eq!(s.redact("line abcdefgh12345 ends"), "line [KEY] ends");
        let json = serde_json::json!({"k": "zyxw\"98765"}).to_string();
        assert_eq!(s.redact(&json), r#"{"k":"[KEY]"}"#);
        assert!(!s.redact("-----BEGIN-----").contains("KEY"));
    }

    #[test]
    fn the_longest_value_wins_and_debug_shows_names_only() {
        let s = SecretEnv::new(vec![
            ("SHORT".into(), "abcd".into()),
            ("LONG".into(), "abcd-efgh".into()),
        ])
        .expect("secrets");
        assert_eq!(s.redact("abcd-efgh abcd"), "[LONG] [SHORT]");
        assert_eq!(format!("{s:?}"), r#"["SHORT", "LONG"]"#);
        assert!(SecretEnv::new(vec![("PIN".into(), "12 ".into())]).is_err());
        assert_eq!(SecretEnv::default().redact("as it is"), "as it is");
    }
}
