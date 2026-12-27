//! Where API keys are kept: the OS keychain, never a file Octopus writes
//! (§56, ADR-008). Environment variables still win, so CI, containers and
//! the benchmark binary keep working without a keychain.

use std::collections::HashMap;
use std::sync::Mutex;

/// The keychain service every Octopus entry is filed under.
pub const SERVICE: &str = "octopus";
/// What they were filed under before (ADR-103). Read, and deleted, but
/// nothing new is written there.
#[cfg(feature = "keychain")]
const OLD_SERVICE: &str = "director";

/// A place keys can be read from and written to. The keychain in the app,
/// an in-memory map in tests.
pub trait KeyStore: Send + Sync {
    fn get(&self, entry: &str) -> Result<Option<String>, String>;
    fn set(&self, entry: &str, secret: &str) -> Result<(), String>;
    fn delete(&self, entry: &str) -> Result<(), String>;
    /// For messages: "the Windows Credential Manager", "memory".
    fn describe(&self) -> &'static str;
}

/// The keychain entry name of one account: `preset:account`.
pub fn entry_name(preset: &str, account: &str) -> String {
    format!("{}:{account}", preset.to_ascii_lowercase())
}

/// The OS keychain.
#[cfg(feature = "keychain")]
pub struct Keychain;

#[cfg(feature = "keychain")]
impl KeyStore for Keychain {
    fn get(&self, entry: &str) -> Result<Option<String>, String> {
        for service in [SERVICE, OLD_SERVICE] {
            let e = keyring::Entry::new(service, entry).map_err(|e| e.to_string())?;
            match e.get_password() {
                Ok(s) => return Ok(Some(s)),
                Err(keyring::Error::NoEntry) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(None)
    }

    fn set(&self, entry: &str, secret: &str) -> Result<(), String> {
        keyring::Entry::new(SERVICE, entry)
            .and_then(|e| e.set_password(secret))
            .map_err(|e| e.to_string())
    }

    fn delete(&self, entry: &str) -> Result<(), String> {
        // Both: a deleted key must not turn up again from the old place.
        for service in [SERVICE, OLD_SERVICE] {
            let e = keyring::Entry::new(service, entry).map_err(|e| e.to_string())?;
            match e.delete_credential() {
                Ok(()) | Err(keyring::Error::NoEntry) => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    }

    fn describe(&self) -> &'static str {
        if cfg!(windows) {
            "the Windows Credential Manager"
        } else if cfg!(target_os = "macos") {
            "the macOS Keychain"
        } else {
            "the Secret Service keyring"
        }
    }
}

/// No keychain in this build: reads find nothing, writes say why.
pub struct NoKeychain;

impl KeyStore for NoKeychain {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Err("this build has no keychain support; set the key in the environment".into())
    }
    fn delete(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn describe(&self) -> &'static str {
        "no keychain"
    }
}

/// Keys held in memory, for tests.
#[derive(Default)]
pub struct MemoryKeys(Mutex<HashMap<String, String>>);

impl KeyStore for MemoryKeys {
    fn get(&self, entry: &str) -> Result<Option<String>, String> {
        Ok(self
            .0
            .lock()
            .map_err(|e| e.to_string())?
            .get(entry)
            .cloned())
    }
    fn set(&self, entry: &str, secret: &str) -> Result<(), String> {
        self.0
            .lock()
            .map_err(|e| e.to_string())?
            .insert(entry.to_owned(), secret.to_owned());
        Ok(())
    }
    fn delete(&self, entry: &str) -> Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.remove(entry);
        Ok(())
    }
    fn describe(&self) -> &'static str {
        "memory"
    }
}

/// The keychain when this build has one.
pub fn default_store() -> Box<dyn KeyStore> {
    #[cfg(feature = "keychain")]
    {
        Box::new(Keychain)
    }
    #[cfg(not(feature = "keychain"))]
    {
        Box::new(NoKeychain)
    }
}

/// Where a key came from. Reported to the user, the key itself never is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "name")]
pub enum KeySource {
    Env(String),
    Keychain(String),
}

impl std::fmt::Display for KeySource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Env(v) => write!(f, "env {v}"),
            Self::Keychain(a) => write!(f, "keychain ({a})"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_keys_round_trip_and_entries_are_per_account() {
        let k = MemoryKeys::default();
        assert_eq!(entry_name("OpenAI", "work"), "openai:work");
        k.set("openai:work", "sk-1").expect("set");
        assert_eq!(k.get("openai:work").expect("get").as_deref(), Some("sk-1"));
        assert_eq!(k.get("openai:home").expect("get"), None);
        k.delete("openai:work").expect("delete");
        assert_eq!(k.get("openai:work").expect("get"), None);
    }
}
