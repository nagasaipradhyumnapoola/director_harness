//! Named provider accounts (§57): several per preset, in an order the user
//! sets, each optionally paused, with its own base URL and default model.
//! The file holds no secrets; keys live in the keychain under the
//! account's entry name.
//!
//! A model can name its account: `work@anthropic/claude-sonnet-4-5`.
//! Without one, an environment key wins, then the first account of that
//! preset that is not paused and has a key.

use director_contracts::managed;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::keys::{KeySource, KeyStore, entry_name};
use crate::{Preset, ProviderError, presets};

/// The accounts file, in the Director home.
pub const FILE: &str = "providers.toml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub name: String,
    pub preset: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accounts {
    #[serde(default, rename = "account")]
    pub list: Vec<Account>,
}

/// Account names are keychain entry names and appear in model refs, so
/// they are kept to letters, digits, `-` and `_`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl Accounts {
    pub fn path(home: &Path) -> PathBuf {
        home.join(FILE)
    }

    pub fn load(home: &Path) -> Result<Self, String> {
        let p = Self::path(home);
        match std::fs::read_to_string(&p) {
            Ok(s) => toml::from_str(&s).map_err(|e| format!("{}: {e}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// Written to a temporary file and renamed, so a crash never leaves
    /// half a file.
    pub fn save(&self, home: &Path) -> Result<(), String> {
        std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        let p = Self::path(home);
        let tmp = p.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
    }

    pub fn get(&self, preset: &str, name: &str) -> Option<&Account> {
        self.list
            .iter()
            .find(|a| a.preset.eq_ignore_ascii_case(preset) && a.name == name)
    }

    pub fn get_mut(&mut self, preset: &str, name: &str) -> Option<&mut Account> {
        self.list
            .iter_mut()
            .find(|a| a.preset.eq_ignore_ascii_case(preset) && a.name == name)
    }

    /// Adds an account, or updates the base URL and default model of one
    /// that exists.
    pub fn upsert(&mut self, account: Account) -> Result<(), String> {
        if !valid_name(&account.name) {
            return Err(format!(
                "account name `{}`: use letters, digits, `-` and `_`",
                account.name
            ));
        }
        let preset = presets::find(&account.preset)
            .ok_or_else(|| format!("unknown provider preset `{}`", account.preset))?;
        let account = Account {
            preset: preset.id.to_owned(),
            ..account
        };
        match self.get_mut(preset.id, &account.name) {
            Some(a) => {
                a.base_url = account.base_url;
                a.default_model = account.default_model;
            }
            None => self.list.push(account),
        }
        Ok(())
    }

    pub fn remove(&mut self, preset: &str, name: &str) -> bool {
        let before = self.list.len();
        self.list
            .retain(|a| !(a.preset.eq_ignore_ascii_case(preset) && a.name == name));
        self.list.len() != before
    }

    /// Moves an account to `index` among the accounts of its preset, which
    /// is the order they are tried in.
    pub fn reorder(&mut self, preset: &str, name: &str, index: usize) -> Result<(), String> {
        let from = self
            .list
            .iter()
            .position(|a| a.preset.eq_ignore_ascii_case(preset) && a.name == name)
            .ok_or_else(|| format!("no account `{name}` for {preset}"))?;
        let acct = self.list.remove(from);
        let slots: Vec<usize> = self
            .list
            .iter()
            .enumerate()
            .filter(|(_, a)| a.preset.eq_ignore_ascii_case(preset))
            .map(|(i, _)| i)
            .collect();
        let at = slots
            .get(index)
            .copied()
            .unwrap_or_else(|| slots.last().map_or(self.list.len(), |i| i + 1));
        self.list.insert(at, acct);
        Ok(())
    }

    pub fn of_preset<'a>(&'a self, preset: &'a str) -> impl Iterator<Item = &'a Account> + 'a {
        self.list
            .iter()
            .filter(move |a| a.preset.eq_ignore_ascii_case(preset))
    }
}

/// A model ref taken apart: `[account@]preset/model`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef<'a> {
    pub account: Option<&'a str>,
    pub preset: &'a str,
    pub model: &'a str,
}

pub fn parse_ref(model_ref: &str) -> Result<ModelRef<'_>, ProviderError> {
    let bad = || ProviderError::BadModelRef(model_ref.to_owned());
    let (head, model) = model_ref.split_once('/').ok_or_else(bad)?;
    let (account, preset) = match head.split_once('@') {
        Some((a, p)) if valid_name(a) => (Some(a), p),
        Some(_) => return Err(bad()),
        None => (None, head),
    };
    if preset.is_empty() || model.is_empty() {
        return Err(bad());
    }
    Ok(ModelRef {
        account,
        preset,
        model,
    })
}

/// What a model ref resolved to: everything needed to call the provider.
pub struct Resolved {
    pub preset: &'static Preset,
    pub model: String,
    pub account: Option<String>,
    pub base_url: String,
    pub key: Option<(String, KeySource)>,
}

impl std::fmt::Debug for Resolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resolved")
            .field("preset", &self.preset.id)
            .field("model", &self.model)
            .field("account", &self.account)
            .field("base_url", &self.base_url)
            .field("key", &self.key.as_ref().map(|(_, s)| s))
            .finish()
    }
}

/// Resolves a model ref against the accounts and a key store.
pub fn resolve(
    model_ref: &str,
    base_url: Option<&str>,
    accounts: &Accounts,
    store: &dyn KeyStore,
) -> Result<Resolved, ProviderError> {
    let r = parse_ref(model_ref)?;
    let preset =
        presets::find(r.preset).ok_or_else(|| ProviderError::UnknownPreset(r.preset.to_owned()))?;
    let keychain = |name: &str| -> Result<Option<(String, KeySource)>, ProviderError> {
        let found = match store.get(&entry_name(preset.id, name)) {
            Ok(k) => k,
            // A server that needs no key (Ollama, a local OpenAI-compatible
            // endpoint) must still work where no keychain service runs,
            // such as a headless Linux box or a container.
            Err(_) if !preset.key_required => None,
            Err(e) => return Err(ProviderError::Keychain(e)),
        };
        Ok(found).map(|k: Option<String>| {
            k.filter(|k| !k.trim().is_empty())
                .map(|k| (k, KeySource::Keychain(name.to_owned())))
        })
    };
    let (account, key) = if let Some(name) = r.account {
        let acct = accounts
            .get(preset.id, name)
            .ok_or_else(|| ProviderError::UnknownAccount {
                preset: preset.id.to_owned(),
                account: name.to_owned(),
            })?;
        if acct.paused {
            return Err(ProviderError::AccountPaused(format!(
                "{name}@{}",
                preset.id
            )));
        }
        (Some(acct), keychain(name)?)
    } else if let Some((k, var)) = preset.api_key() {
        (None, Some((k, KeySource::Env(var.to_owned()))))
    } else {
        // The first usable account in the user's order.
        let mut found = (None, None);
        for acct in accounts.of_preset(preset.id).filter(|a| !a.paused) {
            if let Some(k) = keychain(&acct.name)? {
                found = (Some(acct), Some(k));
                break;
            }
            if !preset.key_required && found.0.is_none() {
                found.0 = Some(acct);
            }
        }
        found
    };
    if preset.key_required && key.is_none() {
        return Err(ProviderError::MissingKey {
            preset: preset.label.to_owned(),
            vars: match account {
                Some(a) => format!(
                    "a key for account `{}` (director providers key set {} --account {})",
                    a.name, preset.id, a.name
                ),
                None => format!(
                    "{}, or store one with `director providers key set {}`",
                    preset.key_env.join(" or "),
                    preset.id
                ),
            },
        });
    }
    let base_url = base_url
        .map(str::to_owned)
        .or_else(|| account.and_then(|a| a.base_url.clone()))
        .unwrap_or_else(|| preset.effective_base_url())
        .trim_end_matches('/')
        .to_owned();
    managed::check_provider(preset.id, preset.base_url, &base_url)
        .map_err(ProviderError::Managed)?;
    Ok(Resolved {
        preset,
        model: r.model.to_owned(),
        account: account.map(|a| a.name.clone()),
        base_url,
        key,
    })
}

/// Where `p`'s key would come from, for display: `env VAR`, `keychain
/// (account)`, `missing (VAR)` or `not needed`. Never the key itself.
pub fn key_source(
    p: &crate::presets::Preset,
    accounts: &Accounts,
    store: &dyn crate::keys::KeyStore,
) -> String {
    if let Some((_, var)) = p.api_key() {
        return format!("env {var}");
    }
    for a in accounts.of_preset(p.id).filter(|a| !a.paused) {
        if store
            .get(&crate::keys::entry_name(p.id, &a.name))
            .ok()
            .flatten()
            .is_some()
        {
            return format!("keychain ({})", a.name);
        }
    }
    if p.key_required {
        format!("missing ({})", p.key_env.join(" or "))
    } else {
        "not needed".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::MemoryKeys;

    fn acct(name: &str, preset: &str) -> Account {
        Account {
            name: name.into(),
            preset: preset.into(),
            base_url: None,
            default_model: None,
            paused: false,
        }
    }

    #[test]
    fn refs_name_an_optional_account() {
        let r = parse_ref("work@openrouter/qwen/qwen3-coder").expect("ref");
        assert_eq!(
            (r.account, r.preset, r.model),
            (Some("work"), "openrouter", "qwen/qwen3-coder")
        );
        assert_eq!(parse_ref("ollama/x:7b").expect("ref").account, None);
        assert!(parse_ref("bad name@openai/x").is_err());
        assert!(parse_ref("@openai/x").is_err());
        assert!(parse_ref("openai/").is_err());
    }

    #[test]
    fn accounts_keep_their_order_and_survive_a_round_trip() {
        let dir = std::env::temp_dir().join(format!("dir-acct-{}", std::process::id()));
        let mut a = Accounts::default();
        a.upsert(acct("one", "OpenAI")).expect("add");
        a.upsert(acct("two", "openai")).expect("add");
        a.upsert(acct("x", "anthropic")).expect("add");
        assert!(a.upsert(acct("no spaces", "openai")).is_err());
        assert!(a.upsert(acct("y", "nope")).is_err());
        a.reorder("openai", "two", 0).expect("move");
        let names: Vec<_> = a.of_preset("openai").map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["two", "one"]);
        a.save(&dir).expect("save");
        assert_eq!(Accounts::load(&dir).expect("load"), a);
        assert!(a.remove("openai", "two"));
        assert!(!a.remove("openai", "two"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys_resolve_by_account_then_order_and_paused_accounts_are_skipped() {
        let keys = MemoryKeys::default();
        let mut a = Accounts::default();
        a.upsert(acct("paused", "deepseek")).expect("add");
        a.upsert(acct("empty", "deepseek")).expect("add");
        a.upsert(acct("main", "deepseek")).expect("add");
        a.get_mut("deepseek", "paused").expect("acct").paused = true;
        keys.set("deepseek:paused", "k-paused").expect("set");
        keys.set("deepseek:main", "k-main").expect("set");
        // Assumes DEEPSEEK_API_KEY is not set where the tests run.
        if std::env::var_os("DEEPSEEK_API_KEY").is_none() {
            let r = resolve("deepseek/deepseek-chat", None, &a, &keys).expect("resolve");
            assert_eq!(r.account.as_deref(), Some("main"));
            assert_eq!(r.key.map(|k| k.0).as_deref(), Some("k-main"));
        }
        let e = resolve("paused@deepseek/deepseek-chat", None, &a, &keys).expect_err("paused");
        assert!(matches!(e, ProviderError::AccountPaused(_)));
        let e = resolve("empty@deepseek/deepseek-chat", None, &a, &keys).expect_err("no key");
        assert!(e.to_string().contains("--account empty"), "{e}");
        let e = resolve("ghost@deepseek/x", None, &a, &keys).expect_err("unknown");
        assert!(matches!(e, ProviderError::UnknownAccount { .. }));
    }

    #[test]
    fn an_account_base_url_applies_unless_one_is_given() {
        let keys = MemoryKeys::default();
        let mut a = Accounts::default();
        a.upsert(Account {
            base_url: Some("http://gpu-box:11434/v1/".into()),
            ..acct("box", "ollama")
        })
        .expect("add");
        let r = resolve("box@ollama/qwen", None, &a, &keys).expect("resolve");
        assert_eq!(r.base_url, "http://gpu-box:11434/v1");
        let r = resolve("box@ollama/qwen", Some("http://other/v1"), &a, &keys).expect("resolve");
        assert_eq!(r.base_url, "http://other/v1");
        // A local preset needs no key, and its first account still applies.
        let r = resolve("ollama/qwen", None, &a, &keys).expect("resolve");
        assert_eq!(r.account.as_deref(), Some("box"));
    }

    /// A keychain that cannot be reached, as on a Linux box without the
    /// Secret Service.
    struct Unreachable;
    impl KeyStore for Unreachable {
        fn get(&self, _: &str) -> Result<Option<String>, String> {
            Err("no secret service".into())
        }
        fn set(&self, _: &str, _: &str) -> Result<(), String> {
            Err("no secret service".into())
        }
        fn delete(&self, _: &str) -> Result<(), String> {
            Err("no secret service".into())
        }
        fn describe(&self) -> &'static str {
            "unreachable"
        }
    }

    #[test]
    fn an_unreachable_keychain_blocks_only_presets_that_need_a_key() {
        let mut a = Accounts::default();
        a.upsert(acct("box", "ollama")).expect("add");
        a.upsert(acct("work", "anthropic")).expect("add");
        let r = resolve("box@ollama/qwen", None, &a, &Unreachable).expect("keyless");
        assert!(r.key.is_none());
        assert!(matches!(
            resolve("work@anthropic/claude-opus-5-5", None, &a, &Unreachable),
            Err(ProviderError::Keychain(_))
        ));
    }
}
