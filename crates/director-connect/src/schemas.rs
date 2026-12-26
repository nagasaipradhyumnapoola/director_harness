//! What a JSON file may hold, from SchemaStore (row O-D02, ADR-093). Only its
//! list and what the list names is ever asked for: a file of a project may
//! say any address in its `$schema`, and opening it must not make this
//! computer call there. Nothing of the file itself is sent.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use director_tools::sha256_hex;
use serde::Deserialize;
use serde_json::Value;
use url::Url;

const CATALOG: &str = "https://www.schemastore.org/api/json/catalog.json";
/// Another list, for a company's own and for tests.
const OTHER: &str = "DIRECTOR_SCHEMA_CATALOG";
const DAY: Duration = Duration::from_secs(24 * 3600);
const LARGEST: usize = 8 * 1024 * 1024;
/// How many schemas one leads to, itself included.
const MOST: usize = 12;

#[derive(Deserialize)]
struct Catalog {
    schemas: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    url: String,
    #[serde(default, rename = "fileMatch")]
    files: Vec<String>,
}

/// The schemas for a file: the first is its own, the others are those it
/// refers to. Each with the address it goes by.
pub type Schemas = Vec<(String, Value)>;

struct Store {
    http: reqwest::Client,
    kept: PathBuf,
    /// Where the list is; its host may give schemas that it does not name.
    catalog: Url,
}

/// `http` for `https` and a `#` at the end are common, and mean the same.
fn plain(address: &str) -> String {
    let a = address.trim().trim_end_matches('#');
    a.strip_prefix("http://json.schemastore.org/").map_or_else(
        || a.to_owned(),
        |r| format!("https://json.schemastore.org/{r}"),
    )
}

fn of_store(u: &Url) -> bool {
    u.scheme() == "https"
        && matches!(
            u.host_str(),
            Some("json.schemastore.org" | "www.schemastore.org")
        )
}

impl Store {
    fn new(home: &Path) -> Result<Self, String> {
        let catalog = std::env::var(OTHER).unwrap_or_else(|_| CATALOG.into());
        let redirect = reqwest::redirect::Policy::custom(|a| {
            if a.previous().len() < 5 && of_store(a.url()) {
                a.follow()
            } else {
                a.stop()
            }
        });
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                .redirect(redirect)
                .build()
                .map_err(|e| e.to_string())?,
            kept: home.join("cache").join("schemas"),
            catalog: Url::parse(&catalog).map_err(|e| format!("{OTHER}: {e}"))?,
        })
    }

    async fn fetch(&self, address: &str) -> Result<Vec<u8>, String> {
        let bad = |e: reqwest::Error| e.without_url().to_string();
        let r = self.http.get(address).send().await.map_err(bad)?;
        let mut r = r.error_for_status().map_err(bad)?;
        if !r.status().is_success() {
            return Err(format!("it answers {}", r.status()));
        }
        let mut out = Vec::new();
        while let Some(c) = r.chunk().await.map_err(bad)? {
            out.extend_from_slice(&c);
            if out.len() > LARGEST {
                return Err("it is too large".into());
            }
        }
        Ok(out)
    }

    /// From the last day, or anew; an older one when it cannot be had.
    async fn get(&self, address: &str) -> Result<Value, String> {
        let file = self.kept.join(format!("{}.json", sha256_hex(address)));
        let old = || serde_json::from_slice(&std::fs::read(&file).ok()?).ok();
        let new = std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|d| d < DAY));
        if new && let Some(v) = old() {
            return Ok(v);
        }
        let said = match self.fetch(address).await {
            Ok(b) => serde_json::from_slice::<Value>(&b)
                .map(|v| (b, v))
                .map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        match said {
            Ok((bytes, v)) => {
                // Only faster the next time.
                let _ = std::fs::create_dir_all(&self.kept);
                let _ = std::fs::write(&file, bytes);
                Ok(v)
            }
            Err(e) => old().ok_or_else(|| format!("{address}: {e}")),
        }
    }

    fn allowed(&self, all: &Catalog, address: &str) -> bool {
        let Ok(u) = Url::parse(address) else {
            return false;
        };
        of_store(&u)
            || u.origin() == self.catalog.origin()
            || u.scheme() == "https" && all.schemas.iter().any(|e| plain(&e.url) == address)
    }
}

/// The address of the schema for a file at `path`, by its name.
fn by_name<'a>(all: &'a Catalog, path: &str) -> Option<&'a str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let whole = |g: &str| {
        globset::GlobBuilder::new(g)
            .literal_separator(true)
            .build()
            .is_ok_and(|g| {
                let g = g.compile_matcher();
                g.is_match(path) || g.is_match(name)
            })
    };
    let hit = |e: &&Entry| {
        let not = e.files.iter().filter_map(|f| f.strip_prefix('!'));
        e.files.iter().any(|f| !f.starts_with('!') && whole(f)) && !not.into_iter().any(whole)
    };
    all.schemas.iter().find(hit).map(|e| e.url.as_str())
}

/// The addresses that `v` refers to, seen from its own.
fn refers(v: &Value, base: &Url, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(r)) = m.get("$ref")
                && !r.starts_with('#')
                && let Ok(mut u) = base.join(r)
            {
                u.set_fragment(None);
                out.push(plain(u.as_str()));
            }
            m.values().for_each(|v| refers(v, base, out));
        }
        Value::Array(a) => a.iter().for_each(|v| refers(v, base, out)),
        _ => {}
    }
}

/// The schemas for the file `path` that says `said` in its `$schema`; none
/// when SchemaStore knows of none, or has none by that address.
pub async fn find(home: &Path, path: &str, said: Option<&str>) -> Result<Schemas, String> {
    let store = Store::new(home)?;
    let all = store.get(store.catalog.as_str()).await?;
    let all: Catalog = serde_json::from_value(all).map_err(|e| format!("SchemaStore: {e}"))?;
    let first = match said {
        Some(s) => plain(s),
        None => match by_name(&all, path) {
            Some(u) => plain(u),
            None => return Ok(Vec::new()),
        },
    };
    let mut waiting = vec![first];
    let mut have = BTreeMap::new();
    let mut out = Vec::new();
    while let Some(address) = waiting.pop() {
        if out.len() >= MOST || have.contains_key(&address) || !store.allowed(&all, &address) {
            continue;
        }
        have.insert(address.clone(), ());
        let v = match store.get(&address).await {
            Ok(v) => v,
            // The file's own is needed; what that refers to only helps.
            Err(e) if out.is_empty() => return Err(e),
            Err(_) => continue,
        };
        if let Ok(base) = Url::parse(&address) {
            refers(&v, &base, &mut waiting);
        }
        out.push((address, v));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn catalog() -> Catalog {
        serde_json::from_value(json!({"schemas": [
            {"name": "none", "url": "https://example.com/none.json"},
            {"name": "npm", "url": "https://json.schemastore.org/package.json",
             "fileMatch": ["package.json"]},
            {"name": "ts", "url": "https://json.schemastore.org/tsconfig",
             "fileMatch": ["tsconfig*.json", "!tsconfig.no.json"]},
            {"name": "deep", "url": "https://example.com/deep.json",
             "fileMatch": ["**/.config/*.json"]},
        ]}))
        .expect("catalog")
    }

    #[test]
    fn a_file_has_the_schema_of_its_name() {
        let all = catalog();
        let of = |p| by_name(&all, p);
        assert_eq!(
            of("app/package.json"),
            Some("https://json.schemastore.org/package.json")
        );
        assert!(of("tsconfig.app.json").is_some());
        assert!(of("tsconfig.no.json").is_none());
        assert_eq!(
            of("a/.config/x.json"),
            Some("https://example.com/deep.json")
        );
        assert!(of("data.json").is_none());
    }

    #[test]
    fn a_file_cannot_send_this_computer_anywhere() {
        let home = tempfile::tempdir().expect("tmp");
        let store = Store::new(home.path()).expect("store");
        let all = catalog();
        for good in [
            "https://json.schemastore.org/anything.json",
            "https://example.com/deep.json",
        ] {
            assert!(store.allowed(&all, good), "{good}");
        }
        for bad in [
            "http://127.0.0.1:8080/x",
            "http://json.schemastore.org.evil.example/x",
            "https://example.com/other.json",
            "file:///etc/passwd",
            "x",
        ] {
            assert!(!store.allowed(&all, bad), "{bad}");
        }
        assert_eq!(
            plain("http://json.schemastore.org/package#"),
            "https://json.schemastore.org/package"
        );
    }

    #[test]
    fn what_a_schema_refers_to_is_found_from_its_place() {
        let base = Url::parse("https://json.schemastore.org/a/b.json").expect("url");
        let mut out = Vec::new();
        refers(
            &json!({"allOf": [{"$ref": "#/x"}, {"$ref": "c.json#/y"}], "$ref": "https://example.com/z"}),
            &base,
            &mut out,
        );
        out.sort();
        assert_eq!(
            out,
            [
                "https://example.com/z",
                "https://json.schemastore.org/a/c.json"
            ]
        );
    }
}
