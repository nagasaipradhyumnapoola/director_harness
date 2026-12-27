//! What the administrator of a computer allows (ADR-057).
//!
//! The policy is where only an administrator can write:
//!
//! - Windows: the text value `ManagedPolicy` of
//!   `HKEY_LOCAL_MACHINE\SOFTWARE\Policies\Octopus`
//! - macOS: `/Library/Application Support/Octopus/managed-policy.json`
//! - Linux: `/etc/octopus/managed-policy.json`
//!
//! ```json
//! {
//!   "providers": ["anthropic", "ollama"],
//!   "agents": ["claude"],
//!   "other_addresses": false,
//!   "full_access": false,
//!   "cloud": false,
//!   "hosts": false,
//!   "chat_services": false,
//!   "plugins": false,
//!   "browser": false,
//!   "computer": false,
//!   "contact": "it@example.com"
//! }
//! ```
//!
//! What is left out is allowed. A policy that cannot be read, or says
//! something unknown, stops Octopus instead of being ignored: a typo must
//! not switch a rule off.
//!
//! It is read each time it is asked about, so a change holds at once.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Names one more policy file. It can only forbid more than the
/// administrator's own, so anybody may set it.
pub const ALSO: &str = "OCTOPUS_MANAGED_POLICY";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Managed {
    /// The model providers that may be used, by id.
    #[serde(default)]
    pub providers: Option<Vec<String>>,
    /// The agent programs that Octopus may start, by id.
    #[serde(default)]
    pub agents: Option<Vec<String>>,
    /// Whether a provider may be reached at another address than its own.
    #[serde(default)]
    pub other_addresses: Option<bool>,
    /// Whether an agent may work without asking for anything.
    #[serde(default)]
    pub full_access: Option<bool>,
    /// Whether projects may be kept in cloud storage or behind a relay.
    #[serde(default)]
    pub cloud: Option<bool>,
    /// Whether Octopus may work on other machines, own or rented.
    #[serde(default)]
    pub hosts: Option<bool>,
    /// Whether bots may talk on Telegram, Slack and Discord.
    #[serde(default)]
    pub chat_services: Option<bool>,
    /// Whether plugins may be installed and used.
    #[serde(default)]
    pub plugins: Option<bool>,
    /// Whether the built-in browser may be used, by the user and by agents.
    #[serde(default)]
    pub browser: Option<bool>,
    /// Whether agents may use other apps of the computer, and phones.
    #[serde(default)]
    pub computer: Option<bool>,
    /// Whom to ask, shown with each refusal.
    #[serde(default)]
    pub contact: Option<String>,
}

/// What a yes-or-no rule is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ability {
    OtherAddresses,
    FullAccess,
    Cloud,
    Hosts,
    ChatServices,
    Plugins,
    Browser,
    Computer,
}

impl Ability {
    const fn words(self) -> &'static str {
        match self {
            Self::OtherAddresses => "reaching a provider at another address than its own",
            Self::FullAccess => "letting an agent work without asking",
            Self::Cloud => "keeping projects in the cloud",
            Self::Hosts => "working on other machines",
            Self::ChatServices => "bots on chat services",
            Self::Plugins => "plugins",
            Self::Browser => "the built-in browser",
            Self::Computer => "agents using other apps and phones",
        }
    }
}

impl Managed {
    /// The policy that holds now; everything is allowed where there is none.
    pub fn now() -> Result<Self, String> {
        let mut m = match own()? {
            Some(text) => Self::parse(&text)?,
            None => Self::default(),
        };
        if let Some(p) = std::env::var_os(ALSO).filter(|p| !p.is_empty()) {
            let text = std::fs::read_to_string(&p)
                .map_err(|e| broken(&format!("{}: {e}", Path::new(&p).display())))?;
            m = m.and(Self::parse(&text)?);
        }
        Ok(m)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| broken(&e.to_string()))?;
        // A list would be read as the fields in their order.
        if !v.is_object() {
            return Err(broken("it is not a JSON object"));
        }
        serde_json::from_value(v).map_err(|e| broken(&e.to_string()))
    }

    /// Only what both allow.
    fn and(self, other: Self) -> Self {
        let lists = |a: Option<Vec<String>>, b: Option<Vec<String>>| match (a, b) {
            (Some(a), Some(b)) => Some(a.into_iter().filter(|x| has(&b, x)).collect()),
            (a, b) => a.or(b),
        };
        let both = |a: Option<bool>, b: Option<bool>| match (a, b) {
            (Some(a), Some(b)) => Some(a && b),
            (a, b) => a.or(b),
        };
        Self {
            providers: lists(self.providers, other.providers),
            agents: lists(self.agents, other.agents),
            other_addresses: both(self.other_addresses, other.other_addresses),
            full_access: both(self.full_access, other.full_access),
            cloud: both(self.cloud, other.cloud),
            hosts: both(self.hosts, other.hosts),
            chat_services: both(self.chat_services, other.chat_services),
            plugins: both(self.plugins, other.plugins),
            browser: both(self.browser, other.browser),
            computer: both(self.computer, other.computer),
            contact: self.contact.or(other.contact),
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn allows(&self, a: Ability) -> bool {
        match a {
            Ability::OtherAddresses => self.other_addresses,
            Ability::FullAccess => self.full_access,
            Ability::Cloud => self.cloud,
            Ability::Hosts => self.hosts,
            Ability::ChatServices => self.chat_services,
            Ability::Plugins => self.plugins,
            Ability::Browser => self.browser,
            Ability::Computer => self.computer,
        }
        .unwrap_or(true)
    }

    pub fn allows_provider(&self, id: &str) -> bool {
        self.providers.as_ref().is_none_or(|l| has(l, id))
    }

    pub fn allows_agent(&self, id: &str) -> bool {
        self.agents.as_ref().is_none_or(|l| has(l, id))
    }

    /// The refusal of `what`, in words for the user.
    fn no(&self, what: &str) -> String {
        let ask = self
            .contact
            .as_deref()
            .map(|c| format!(" Ask {c}."))
            .unwrap_or_default();
        format!("The administrator of this computer does not allow {what}.{ask}")
    }
}

fn has(list: &[String], id: &str) -> bool {
    list.iter().any(|x| x.eq_ignore_ascii_case(id))
}

fn broken(why: &str) -> String {
    format!(
        "The administrator's policy for Octopus cannot be used, so nothing is done until it is \
         repaired: {why}"
    )
}

/// An error unless `a` is allowed now.
pub fn check(a: Ability) -> Result<(), String> {
    let m = Managed::now()?;
    if m.allows(a) {
        return Ok(());
    }
    Err(m.no(a.words()))
}

/// An error unless this agent program may be started now, and without
/// asking if `full`.
pub fn check_agent(id: &str, full: bool) -> Result<(), String> {
    let m = Managed::now()?;
    if !m.allows_agent(id) {
        return Err(m.no(&format!("the agent {id}")));
    }
    if full && !m.allows(Ability::FullAccess) {
        return Err(m.no(Ability::FullAccess.words()));
    }
    Ok(())
}

/// An error unless this provider may be asked now, at `url`. `own` is the
/// address Octopus knows it by.
pub fn check_provider(id: &str, own: &str, url: &str) -> Result<(), String> {
    let m = Managed::now()?;
    if !m.allows_provider(id) {
        return Err(m.no(&format!("the provider {id}")));
    }
    let same = own.trim_end_matches('/') == url.trim_end_matches('/');
    if !same && !m.allows(Ability::OtherAddresses) {
        return Err(m.no(Ability::OtherAddresses.words()));
    }
    Ok(())
}

#[cfg(windows)]
fn own() -> Result<Option<String>, String> {
    // "The system cannot find the file specified": no such key or value.
    const NONE: i32 = 0x8007_0002_u32.cast_signed();
    // Under the program's old name it binds as before (ADR-103).
    for key in [r"SOFTWARE\Policies\Octopus", r"SOFTWARE\Policies\Director"] {
        let r = windows_registry::LOCAL_MACHINE
            .open(key)
            .and_then(|k| k.get_string("ManagedPolicy"));
        match r {
            Ok(t) => return Ok(Some(t)),
            Err(e) if e.code().0 == NONE => {}
            Err(e) => return Err(broken(&e.to_string())),
        }
    }
    Ok(None)
}

#[cfg(not(windows))]
fn own() -> Result<Option<String>, String> {
    // Under the program's old name it binds as before (ADR-103).
    let both = if cfg!(target_os = "macos") {
        [
            "/Library/Application Support/Octopus/managed-policy.json",
            "/Library/Application Support/Director/managed-policy.json",
        ]
    } else {
        [
            "/etc/octopus/managed-policy.json",
            "/etc/director/managed-policy.json",
        ]
    };
    for file in both {
        if let Some(t) = owned_by_root(Path::new(file))? {
            return Ok(Some(t));
        }
    }
    Ok(None)
}

/// The text of a file that nobody but root can have written.
#[cfg(not(windows))]
fn owned_by_root(file: &Path) -> Result<Option<String>, String> {
    use std::os::unix::fs::MetadataExt;
    let say = |e: &str| broken(&format!("{}: {e}", file.display()));
    let m = match std::fs::symlink_metadata(file) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(say(&e.to_string())),
    };
    if !m.is_file() {
        return Err(say("it is not a plain file"));
    }
    if m.uid() != 0 || m.mode() & 0o022 != 0 {
        return Err(say("others than root can write it"));
    }
    std::fs::read_to_string(file)
        .map(Some)
        .map_err(|e| say(&e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_left_out_is_allowed_and_what_is_unknown_stops() {
        let m = Managed::parse("{}").expect("empty");
        assert!(m.is_empty() && m.allows(Ability::Cloud) && m.allows_agent("claude"));
        for bad in ["", "[]", r#"{"clouds": false}"#, r#"{"cloud": "no"}"#] {
            assert!(Managed::parse(bad).is_err(), "{bad}");
        }
        let m = Managed::parse(r#"{"providers": ["Ollama"], "contact": "Sam"}"#).expect("policy");
        assert!(m.allows_provider("ollama") && !m.allows_provider("openai"));
        assert!(m.no("this").ends_with("does not allow this. Ask Sam."));
    }

    #[test]
    fn a_second_policy_only_forbids_more() {
        let a = Managed::parse(r#"{"agents": ["claude", "codex"], "cloud": false}"#).expect("a");
        let b = Managed::parse(r#"{"agents": ["codex", "goose"], "cloud": true, "hosts": false}"#)
            .expect("b");
        let m = a.and(b);
        assert_eq!(m.agents, Some(vec!["codex".to_owned()]));
        assert!(!m.allows(Ability::Cloud) && !m.allows(Ability::Hosts));
        assert!(m.allows(Ability::ChatServices));
    }

    #[cfg(unix)]
    #[test]
    fn a_policy_that_others_can_write_stops() {
        let f = std::env::temp_dir().join(format!("octopus-policy-{}", std::process::id()));
        assert_eq!(owned_by_root(&f), Ok(None));
        std::fs::write(&f, "{}").expect("write");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o666)).expect("mode");
        let r = owned_by_root(&f);
        let _ = std::fs::remove_file(&f);
        assert!(r.is_err_and(|e| e.contains("others than root")));
    }
}
