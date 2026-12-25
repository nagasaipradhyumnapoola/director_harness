//! What the keychain holds for a server.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use director_agents::mcp::{McpServer, variable};
use director_providers::keys::KeyStore;

use super::sign_in::Session;

/// Windows keeps at most 2560 bytes in one entry, two for each character.
/// A signed token can be longer.
const PART: usize = 1000;

fn entry(server: &str, what: &str) -> String {
    format!("mcp:{server}:{what}")
}

fn part(entry: &str, n: usize) -> String {
    if n == 0 {
        entry.to_owned()
    } else {
        format!("{entry}#{n}")
    }
}

/// `count`, a line break and the first part; then the others by number.
fn put_long(keys: &dyn KeyStore, entry: &str, text: &str) -> Result<(), String> {
    let before = parts(keys, entry)?;
    let all: Vec<char> = text.chars().collect();
    let chunks: Vec<String> = all.chunks(PART).map(|c| c.iter().collect()).collect();
    let count = chunks.len().max(1);
    // The first says how many there are, so it goes last.
    for (n, c) in chunks.iter().enumerate().skip(1) {
        keys.set(&part(entry, n), c)?;
    }
    let first = chunks.first().map_or("", String::as_str);
    keys.set(entry, &format!("{count}\n{first}"))?;
    for n in count..before {
        keys.delete(&part(entry, n))?;
    }
    Ok(())
}

fn parts(keys: &dyn KeyStore, entry: &str) -> Result<usize, String> {
    let first = keys.get(entry)?;
    Ok(first
        .and_then(|f| f.split_once('\n')?.0.parse().ok())
        .unwrap_or(0))
}

fn get_long(keys: &dyn KeyStore, entry: &str) -> Result<Option<String>, String> {
    let Some(first) = keys.get(entry)? else {
        return Ok(None);
    };
    let Some((count, head)) = first.split_once('\n') else {
        return Ok(None);
    };
    let mut out = head.to_owned();
    for n in 1..count.parse::<usize>().map_err(|e| e.to_string())? {
        match keys.get(&part(entry, n))? {
            Some(p) => out.push_str(&p),
            // Written half by another Director.
            None => return Ok(None),
        }
    }
    Ok(Some(out))
}

fn delete_long(keys: &dyn KeyStore, entry: &str) -> Result<(), String> {
    for n in (0..parts(keys, entry)?.max(1)).rev() {
        keys.delete(&part(entry, n))?;
    }
    Ok(())
}

pub fn set_value(keys: &dyn KeyStore, server: &str, name: &str, value: &str) -> Result<(), String> {
    put_long(keys, &entry(server, &format!("value:{name}")), value)
}

pub fn value(keys: &dyn KeyStore, server: &str, name: &str) -> Result<Option<String>, String> {
    if let Ok(v) = std::env::var(variable(server, name)) {
        return Ok(Some(v));
    }
    get_long(keys, &entry(server, &format!("value:{name}")))
}

/// The values a server is used with, or which of them is missing.
pub fn values(
    keys: &dyn KeyStore,
    server: &str,
    s: &McpServer,
) -> Result<BTreeMap<String, String>, String> {
    s.private
        .iter()
        .map(|n| match value(keys, server, n)? {
            Some(v) => Ok((n.clone(), v)),
            None => Err(format!("{n} has no value yet")),
        })
        .collect()
}

pub fn session(keys: &dyn KeyStore, server: &str) -> Result<Option<Session>, String> {
    let Some(t) = get_long(keys, &entry(server, "session"))? else {
        return Ok(None);
    };
    Ok(serde_json::from_str(&t).ok())
}

pub fn set_session(keys: &dyn KeyStore, server: &str, s: &Session) -> Result<(), String> {
    let t = serde_json::to_string(s).map_err(|e| e.to_string())?;
    put_long(keys, &entry(server, "session"), &t)
}

/// A sign-in to something that is no MCP server, such as Google.
fn own_entry(name: &str) -> String {
    format!("{}:session", crate::accounts::entry(name))
}

pub(crate) fn own(keys: &dyn KeyStore, name: &str) -> Result<Option<Session>, String> {
    let t = get_long(keys, &own_entry(name))?;
    Ok(t.and_then(|t| serde_json::from_str(&t).ok()))
}

pub(crate) fn set_own(keys: &dyn KeyStore, name: &str, s: &Session) -> Result<(), String> {
    let t = serde_json::to_string(s).map_err(|e| e.to_string())?;
    put_long(keys, &own_entry(name), &t)
}

pub(crate) fn end_own(keys: &dyn KeyStore, name: &str) -> Result<(), String> {
    delete_long(keys, &own_entry(name))
}

pub fn end_session(keys: &dyn KeyStore, server: &str) -> Result<(), String> {
    delete_long(keys, &entry(server, "session"))
}

/// Everything of a server that is no longer in the list.
pub fn clear(keys: &dyn KeyStore, server: &str, s: &McpServer) -> Result<(), String> {
    for n in &s.private {
        delete_long(keys, &entry(server, &format!("value:{n}")))?;
    }
    end_session(keys, server)
}

/// Held while a sign-in is renewed. Each agent has a bridge of its own, and
/// a server may take back both tokens when an old one is used twice.
pub(crate) struct Turn(std::path::PathBuf);

impl Turn {
    pub(crate) async fn take(home: &Path, server: &str) -> Result<Self, String> {
        let dir = home.join("mcp");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let f = dir.join(format!("{server}.renews"));
        for _ in 0..600 {
            let made = std::fs::File::options()
                .write(true)
                .create_new(true)
                .open(&f);
            match made {
                Ok(_) => return Ok(Self(f)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                // Windows says this while the other one is being removed.
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {}
                Err(e) => return Err(e.to_string()),
            }
            let age = std::fs::metadata(&f)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok());
            // Its Director was stopped in the middle.
            if age.is_some_and(|a| a > Duration::from_secs(60)) {
                let _ = std::fs::remove_file(&f);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Err("another agent is still renewing the sign-in".into())
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use director_providers::keys::MemoryKeys;

    #[test]
    fn a_long_value_fits_the_keychain_and_leaves_nothing() {
        let keys = MemoryKeys::default();
        let long = "ab\u{e9}".repeat(1500);
        set_value(&keys, "s", "K", &long).expect("set");
        assert_eq!(
            value(&keys, "s", "K").expect("get").as_deref(),
            Some(long.as_str())
        );
        assert!(keys.get("mcp:s:value:K#4").expect("get").is_some());
        set_value(&keys, "s", "K", "short\nline").expect("set");
        assert_eq!(
            value(&keys, "s", "K").expect("get").as_deref(),
            Some("short\nline")
        );
        assert!(
            keys.get("mcp:s:value:K#1").expect("get").is_none(),
            "no rest of the old one"
        );
        let s = McpServer {
            private: vec!["K".into()],
            ..McpServer::default()
        };
        clear(&keys, "s", &s).expect("clear");
        assert_eq!(value(&keys, "s", "K").expect("get"), None);
        assert!(values(&keys, "s", &s).is_err());
        assert_eq!(variable("my-db", "Api-Key"), "DIRECTOR_MCP_MY_DB_API_KEY");
    }
}
