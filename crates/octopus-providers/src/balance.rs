//! What is left on a prepaid account (row O-A16, ADR-094), from those
//! providers that document how a key asks for it.

use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap};
use serde::Serialize;
use serde_json::Value;

use crate::accounts::{Accounts, Resolved, resolve};
use crate::discover::{client, get_json, sensitive};
use crate::keys::KeyStore;
use crate::{ProviderError, presets};

/// The providers that can be asked.
pub const ASKED: &[&str] = &["deepseek", "moonshot", "openrouter"];
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Money {
    pub amount: f64,
    /// `USD` or `CNY`.
    pub currency: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Balance {
    pub preset: &'static str,
    pub name: &'static str,
    /// The account whose key it is; nothing for one from the environment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub left: Vec<Money>,
    /// It is what this key may still spend, not what the account has.
    pub of_key: bool,
    /// Why nothing is known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

/// An amount, which some write as a text.
fn amount(v: &Value) -> Option<f64> {
    let n = v.as_f64().or_else(|| v.as_str()?.trim().parse().ok())?;
    n.is_finite().then_some(n)
}

/// Where it is asked for.
fn address(r: &Resolved) -> String {
    match r.preset.id {
        // Beside the versions of the API, not in one.
        "deepseek" => {
            let base = r.base_url.trim_end_matches("/v1");
            format!("{base}/user/balance")
        }
        "moonshot" => format!("{}/users/me/balance", r.base_url),
        _ => format!("{}/key", r.base_url),
    }
}

fn read(preset: &str, url: &str, v: &Value) -> Option<Vec<Money>> {
    let money = |v: &Value, currency: &str| {
        Some(Money {
            amount: amount(v)?,
            currency: currency.to_owned(),
        })
    };
    match preset {
        "deepseek" => v["balance_infos"]
            .as_array()?
            .iter()
            .map(|b| money(&b["total_balance"], b["currency"].as_str()?))
            .collect(),
        "moonshot" => {
            // Each of its two sites has its own currency.
            let cn = url.contains("moonshot.cn/");
            let left = &v["data"]["available_balance"];
            Some(vec![money(left, if cn { "CNY" } else { "USD" })?])
        }
        _ => {
            let d = v["data"].as_object()?;
            // Nothing there means that the key has no limit of its own.
            let left = d.get("limit_remaining").filter(|x| !x.is_null());
            left.map_or(Some(Vec::new()), |x| Some(vec![money(x, "USD")?]))
        }
    }
}

async fn ask(r: &Resolved) -> Result<Vec<Money>, ProviderError> {
    let (key, _) = r
        .key
        .as_ref()
        .ok_or_else(|| ProviderError::Http("it has no key".into()))?;
    let mut h = HeaderMap::new();
    h.insert(AUTHORIZATION, sensitive(&format!("Bearer {key}"))?);
    let url = address(r);
    let v = get_json(&client(PATIENCE)?, &url, h).await?;
    read(r.preset.id, &url, &v).ok_or_else(|| ProviderError::Decode("it says no balance".into()))
}

/// What is left at each provider that there is a key for.
pub async fn all(accounts: &Accounts, keys: &dyn KeyStore) -> Vec<Balance> {
    let mut wait = Vec::new();
    for id in ASKED {
        let Some(p) = presets::find(id) else { continue };
        // The usual key, and those of the accounts.
        let named = accounts.of_preset(p.id).filter(|a| !a.paused);
        let refs = named.map(|a| format!("{}@{id}/any", a.name));
        let mut seen: Vec<Option<String>> = Vec::new();
        for m in std::iter::once(format!("{id}/any")).chain(refs) {
            let Ok(r) = resolve(&m, None, accounts, keys) else {
                continue;
            };
            if r.key.is_some() && !seen.contains(&r.account) {
                seen.push(r.account.clone());
                wait.push(r);
            }
        }
    }
    let asked = wait.into_iter().map(|r| async move {
        let (left, problem) = match ask(&r).await {
            Ok(l) => (l, None),
            Err(e) => (Vec::new(), Some(e.to_string())),
        };
        Balance {
            preset: r.preset.id,
            name: r.preset.label,
            account: r.account,
            left,
            of_key: r.preset.id == "openrouter",
            problem,
        }
    });
    futures_util::future::join_all(asked).await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// Answers one question with `body`, and gives what was asked.
    async fn once(l: tokio::net::TcpListener, body: &'static str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut c, _) = l.accept().await.expect("a call");
        let mut asked = Vec::new();
        while !asked.ends_with(b"\r\n\r\n") {
            let mut b = [0; 1024];
            let n = c.read(&mut b).await.expect("read");
            assert!(n > 0, "it hung up");
            asked.extend_from_slice(&b[..n]);
        }
        let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
        let all = format!("{head}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
        c.write_all(all.as_bytes()).await.expect("write");
        String::from_utf8(asked).expect("text").to_lowercase()
    }

    #[tokio::test]
    async fn the_provider_is_asked_with_its_own_key() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let l = l.expect("port");
        let at = l.local_addr().expect("address");
        let r = Resolved {
            preset: presets::find("deepseek").expect("preset"),
            model: "any".into(),
            account: None,
            base_url: format!("http://{at}/v1"),
            key: Some(("k-1".into(), crate::keys::KeySource::Env("K".into()))),
        };
        let body = r#"{"balance_infos": [{"currency": "USD", "total_balance": "3.10"}]}"#;
        let (left, asked) = tokio::join!(ask(&r), once(l, body));
        let left = left.expect("left");
        assert_eq!((left[0].amount, left[0].currency.as_str()), (3.1, "USD"));
        assert!(asked.starts_with("get /user/balance http"), "{asked}");
        assert!(asked.contains("authorization: bearer k-1"), "{asked}");
    }

    #[test]
    fn each_answer_is_read_as_its_provider_writes_it() {
        let m = |amount: f64, c: &str| {
            Some(vec![Money {
                amount,
                currency: c.into(),
            }])
        };
        let v = json!({"is_available": true, "balance_infos": [
            {"currency": "CNY", "total_balance": "110.00", "granted_balance": "10.00"}]});
        assert_eq!(read("deepseek", "", &v), m(110.0, "CNY"));
        let v = json!({"balance_infos": [{"currency": "USD", "total_balance": 2.5}]});
        assert_eq!(read("deepseek", "", &v), m(2.5, "USD"));
        let v = json!({"code": 0, "data": {"available_balance": 49.5}});
        let at = |h: &str| {
            read(
                "moonshot",
                &format!("https://api.moonshot.{h}/v1/users"),
                &v,
            )
        };
        assert_eq!((at("ai"), at("cn")), (m(49.5, "USD"), m(49.5, "CNY")));
        let v = json!({"data": {"limit_remaining": 7.25}});
        assert_eq!(read("openrouter", "", &v), m(7.25, "USD"));
        let v = json!({"data": {"limit_remaining": null}});
        assert_eq!(read("openrouter", "", &v), Some(vec![]), "it has no limit");
        for p in ASKED {
            assert_eq!(read(p, "", &json!({"error": "no"})), None, "{p}");
            assert!(presets::find(p).is_some(), "{p}");
        }
    }
}
