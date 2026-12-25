//! Machines in the user's own cloud account (spec §67 to §69, §149): what
//! a provider offers and charges, creating one, what it has cost so far,
//! and deleting it.
//!
//! - Nothing is created without the price the user accepted. The provider
//!   is asked again right before, and a higher price is refused.
//! - Each machine is recorded before it is requested, under a label only
//!   it has, so one whose answer was lost can still be found and deleted.
//! - The provider token stays on this device. It is never sent to a
//!   machine, so nothing that runs there can create or delete machines. It
//!   also means a machine cannot delete itself: on both providers a machine
//!   that is merely shut down is still charged, and only deleting it ends
//!   the charges.
//! - The machine's first SSH host key is made here and handed over at
//!   creation, so the first connection is already checked. Start-up data
//!   stays readable to programs on the machine, so that key is replaced
//!   over that connection ([`FIRST_SCRIPT`]).

use director_contracts::managed::{self, Ability};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::host::{Host, HostError, Reach, valid_name};

#[derive(Debug, thiserror::Error)]
pub enum ProvisionError {
    #[error("{0}")]
    Invalid(String),
    #[error("{provider} refused the token; it needs read and write access to servers")]
    Unauthorized { provider: Provider },
    #[error("{provider}: {why}")]
    Provider { provider: Provider, why: String },
    /// The provider did not say whether it did what was asked.
    #[error("{provider}: {why}")]
    Unanswered { provider: Provider, why: String },
    #[error(
        "no answer from {provider} ({why}). The machine may have been created all the same: \
         `director machine list` finds it, and `director machine delete` removes it"
    )]
    Unknown { provider: Provider, why: String },
    #[error("the price is now {now}, more than the {accepted} you accepted; nothing was created")]
    PriceRose { now: String, accepted: String },
    #[error(transparent)]
    Host(#[from] HostError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Hetzner,
    DigitalOcean,
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Hetzner => "Hetzner Cloud",
            Self::DigitalOcean => "DigitalOcean",
        })
    }
}

impl Provider {
    pub const ALL: [Self; 2] = [Self::Hetzner, Self::DigitalOcean];

    /// The environment variable and keychain name of its API token.
    pub const fn token_env(self) -> &'static str {
        match self {
            Self::Hetzner => "HCLOUD_TOKEN",
            Self::DigitalOcean => "DIGITALOCEAN_TOKEN",
        }
    }

    const fn api(self) -> &'static str {
        match self {
            Self::Hetzner => "https://api.hetzner.cloud/v1",
            Self::DigitalOcean => "https://api.digitalocean.com/v2",
        }
    }

    const fn image(self) -> &'static str {
        match self {
            Self::Hetzner => "ubuntu-24.04",
            Self::DigitalOcean => "ubuntu-24-04-x64",
        }
    }
}

/// A price as the provider states it. Estimates only: taxes, traffic beyond
/// the included amount, backups and volumes are the provider's to bill.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub hourly: f64,
    /// The most one month costs.
    pub monthly: f64,
    pub currency: String,
}

impl std::fmt::Display for Price {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:.4} {c} an hour, at most {:.2} {c} a month",
            self.hourly,
            self.monthly,
            c = self.currency
        )
    }
}

impl Price {
    /// What `hours` cost, month by month capped like the provider does.
    pub fn over(&self, hours: f64) -> f64 {
        const MONTH: f64 = 730.0;
        let hours = hours.max(0.0);
        let months = (hours / MONTH).floor();
        months * self.monthly + ((hours - months * MONTH) * self.hourly).min(self.monthly)
    }
}

/// One size of machine in one place.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Offer {
    pub provider: Provider,
    pub size: String,
    pub region: String,
    pub cpus: u32,
    pub memory_mb: u64,
    pub disk_gb: u64,
    /// `x86_64` or `aarch64`.
    pub arch: String,
    pub price: Price,
}

/// A machine Director created, in `<Director home>/machines.json`. No
/// secrets; its SSH key is a file next to it that only the user can read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub name: String,
    pub offer: Offer,
    /// The label it is found by at the provider.
    pub label: String,
    /// The provider's id, once it answered.
    pub id: Option<u64>,
    pub address: Option<String>,
    pub requested_at: DateTime<Utc>,
    pub deleted_at: Option<DateTime<Utc>>,
    /// When the user wants it deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends: Option<Ending>,
}

/// A time to delete a machine at.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ending {
    pub at: DateTime<Utc>,
    /// Delete it also when work there is unfinished or it cannot be looked
    /// at.
    #[serde(default)]
    pub anyway: bool,
    /// Why it is still there after that time, or what is left to do after
    /// it was deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<Note>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub at: DateTime<Utc>,
    pub why: String,
}

impl Machine {
    /// Whether the time the user chose to delete it has come.
    pub fn due(&self, now: DateTime<Utc>) -> bool {
        self.deleted_at.is_none() && self.ends.as_ref().is_some_and(|e| e.at <= now)
    }

    /// What it has cost so far by the provider's hourly price. Started
    /// hours count whole, as Hetzner bills them; DigitalOcean bills by the
    /// second, so there this is up to an hour too high.
    pub fn estimated_cost(&self, now: DateTime<Utc>) -> f64 {
        let end = self.deleted_at.unwrap_or(now);
        let minutes = (end - self.requested_at).num_minutes().max(0);
        #[allow(clippy::cast_precision_loss)]
        let hours = (minutes / 60 + 1) as f64;
        self.offer.price.over(hours)
    }
}

/// What the provider says about a machine now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Seen {
    pub id: u64,
    pub status: String,
    pub address: Option<String>,
}

/// A provider's API with the user's token.
pub struct Account {
    provider: Provider,
    base: String,
    token: String,
    http: reqwest::Client,
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("provider", &self.provider)
            .field("base", &self.base)
            .finish_non_exhaustive()
    }
}

impl Account {
    pub fn new(provider: Provider, token: &str) -> Result<Self, ProvisionError> {
        Self::at(provider, token, provider.api())
    }

    /// An API stand-in on this machine, for tests. Another address is
    /// refused: it would receive the token.
    pub fn local(provider: Provider, token: &str, base: &str) -> Result<Self, ProvisionError> {
        let loopback = reqwest::Url::parse(base).is_ok_and(|u| match u.host() {
            Some(url::Host::Ipv4(a)) => a.is_loopback(),
            Some(url::Host::Ipv6(a)) => a.is_loopback(),
            _ => false,
        });
        if !loopback {
            return Err(ProvisionError::Invalid(format!(
                "{base} is not on this machine"
            )));
        }
        Self::at(provider, token, base)
    }

    fn at(provider: Provider, token: &str, base: &str) -> Result<Self, ProvisionError> {
        managed::check(Ability::Hosts).map_err(ProvisionError::Invalid)?;
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            // A redirect would carry the token elsewhere.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| ProvisionError::Invalid(e.to_string()))?;
        Ok(Self {
            provider,
            base: base.trim_end_matches('/').to_owned(),
            token: token.trim().to_owned(),
            http,
        })
    }

    pub const fn provider(&self) -> Provider {
        self.provider
    }

    fn error(&self, why: impl Into<String>) -> ProvisionError {
        ProvisionError::Provider {
            provider: self.provider,
            why: why.into(),
        }
    }

    /// Sends a request. `None` when the provider says there is no such
    /// thing.
    fn unanswered(&self, why: String) -> ProvisionError {
        ProvisionError::Unanswered {
            provider: self.provider,
            why,
        }
    }

    async fn send(&self, r: reqwest::RequestBuilder) -> Result<Option<Value>, ProvisionError> {
        let resp = r
            .bearer_auth(&self.token)
            .send()
            .await
            // The address can hold nothing secret, but is of no use either.
            .map_err(|e| self.unanswered(format!("no answer: {}", e.without_url())))?;
        let status = resp.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ProvisionError::Unauthorized {
                provider: self.provider,
            });
        }
        let body: Value = match resp.bytes().await {
            Ok(b) if b.is_empty() => Value::Null,
            Ok(b) => serde_json::from_slice(&b).unwrap_or(Value::Null),
            Err(e) => return Err(self.unanswered(format!("no answer: {}", e.without_url()))),
        };
        if !status.is_success() {
            let why = body["error"]["message"]
                .as_str()
                .or_else(|| body["message"].as_str())
                .unwrap_or("no reason given");
            let why = format!("{why} ({status})");
            // A gateway that gave up says nothing about what it stands for.
            return Err(
                if status.is_server_error() || status == reqwest::StatusCode::REQUEST_TIMEOUT {
                    self.unanswered(why)
                } else {
                    self.error(why)
                },
            );
        }
        Ok(Some(body))
    }

    async fn get(&self, path: &str) -> Result<Option<Value>, ProvisionError> {
        self.send(self.http.get(format!("{}{path}", self.base)))
            .await
    }

    /// Every page of a list.
    async fn all(&self, path: &str, field: &str) -> Result<Vec<Value>, ProvisionError> {
        const PAGES: u32 = 50;
        let sep = if path.contains('?') { '&' } else { '?' };
        let (size, mut out) = (50, Vec::new());
        for page in 1..=PAGES {
            let v = self
                .get(&format!("{path}{sep}per_page={size}&page={page}"))
                .await?
                .ok_or_else(|| self.error("the list is not there"))?;
            let items = v[field]
                .as_array()
                .ok_or_else(|| self.error(format!("the answer has no {field}")))?;
            out.extend(items.iter().cloned());
            if items.len() < size {
                break;
            }
        }
        Ok(out)
    }

    /// Sizes that can be created now, cheapest first.
    pub async fn offers(&self) -> Result<Vec<Offer>, ProvisionError> {
        let mut out = match self.provider {
            Provider::Hetzner => self.hetzner_offers().await?,
            Provider::DigitalOcean => self.digitalocean_offers().await?,
        };
        out.sort_by(|a, b| {
            a.price
                .monthly
                .total_cmp(&b.price.monthly)
                .then_with(|| a.size.cmp(&b.size))
                .then_with(|| a.region.cmp(&b.region))
        });
        Ok(out)
    }

    async fn hetzner_offers(&self) -> Result<Vec<Offer>, ProvisionError> {
        let pricing = self
            .get("/pricing")
            .await?
            .ok_or_else(|| self.error("no price list"))?;
        let pricing = &pricing["pricing"];
        let currency = pricing["currency"].as_str().unwrap_or("EUR").to_owned();
        // The public IPv4 address is charged on its own.
        let address = |region: &str| -> Option<(f64, f64)> {
            let v4 = pricing["primary_ips"]
                .as_array()?
                .iter()
                .find(|p| p["type"] == "ipv4")?;
            gross(
                v4["prices"]
                    .as_array()?
                    .iter()
                    .find(|p| p["location"] == region)?,
            )
        };
        let mut out = Vec::new();
        for t in self.all("/server_types", "server_types").await? {
            let Some(size) = t["name"].as_str() else {
                continue;
            };
            for l in t["locations"].as_array().into_iter().flatten() {
                let Some(region) = l["name"].as_str() else {
                    continue;
                };
                if l["available"] == false || !l["deprecation"].is_null() {
                    continue;
                }
                // Without a price there is nothing to accept.
                let Some((hourly, monthly)) = t["prices"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|p| p["location"] == region)
                    .and_then(gross)
                else {
                    continue;
                };
                let Some((ip_hour, ip_month)) = address(region) else {
                    continue;
                };
                out.push(Offer {
                    provider: self.provider,
                    size: size.to_owned(),
                    region: region.to_owned(),
                    cpus: int(&t["cores"]).try_into().unwrap_or(0),
                    memory_mb: int(&t["memory"]) * 1024,
                    disk_gb: int(&t["disk"]),
                    arch: if t["architecture"] == "arm" {
                        "aarch64".into()
                    } else {
                        "x86_64".into()
                    },
                    price: Price {
                        hourly: hourly + ip_hour,
                        monthly: monthly + ip_month,
                        currency: currency.clone(),
                    },
                });
            }
        }
        Ok(out)
    }

    async fn digitalocean_offers(&self) -> Result<Vec<Offer>, ProvisionError> {
        let mut out = Vec::new();
        for s in self.all("/sizes", "sizes").await? {
            let (Some(size), Some(hourly), Some(monthly)) = (
                s["slug"].as_str(),
                s["price_hourly"].as_f64(),
                s["price_monthly"].as_f64(),
            ) else {
                continue;
            };
            if s["available"] != true || hourly <= 0.0 || monthly <= 0.0 {
                continue;
            }
            for region in s["regions"].as_array().into_iter().flatten() {
                let Some(region) = region.as_str() else {
                    continue;
                };
                out.push(Offer {
                    provider: self.provider,
                    size: size.to_owned(),
                    region: region.to_owned(),
                    cpus: int(&s["vcpus"]).try_into().unwrap_or(0),
                    memory_mb: int(&s["memory"]),
                    disk_gb: int(&s["disk"]),
                    arch: "x86_64".into(),
                    price: Price {
                        hourly,
                        monthly,
                        currency: "USD".into(),
                    },
                });
            }
        }
        Ok(out)
    }

    /// Requests `m`, for at most the price in its record, and returns the
    /// provider's id. The record must be saved before this is called.
    pub async fn create(&self, m: &Machine, user_data: &str) -> Result<u64, ProvisionError> {
        if !valid_name(&m.name) || !valid_name(&m.label) {
            return Err(ProvisionError::Invalid("not a machine name".into()));
        }
        let now = self
            .offers()
            .await?
            .into_iter()
            .find(|o| o.size == m.offer.size && o.region == m.offer.region)
            .ok_or_else(|| {
                self.error(format!(
                    "{} is not available in {} now",
                    m.offer.size, m.offer.region
                ))
            })?;
        let more = |a: f64, b: f64| a > b + 1e-9;
        if now.price.currency != m.offer.price.currency
            || more(now.price.hourly, m.offer.price.hourly)
            || more(now.price.monthly, m.offer.price.monthly)
        {
            return Err(ProvisionError::PriceRose {
                now: now.price.to_string(),
                accepted: m.offer.price.to_string(),
            });
        }
        let (path, body, field) = match self.provider {
            Provider::Hetzner => (
                "/servers",
                json!({
                    "name": m.label, "server_type": m.offer.size, "location": m.offer.region,
                    "image": self.provider.image(), "user_data": user_data,
                    "labels": { "director": m.label },
                    "public_net": { "enable_ipv4": true, "enable_ipv6": true },
                }),
                "server",
            ),
            Provider::DigitalOcean => (
                "/droplets",
                json!({
                    "name": m.label, "size": m.offer.size, "region": m.offer.region,
                    "image": self.provider.image(), "user_data": user_data,
                    "tags": [m.label], "backups": false, "monitoring": false,
                }),
                "droplet",
            ),
        };
        let r = self.http.post(format!("{}{path}", self.base)).json(&body);
        match self.send(r).await {
            Ok(Some(v)) => v[field]["id"]
                .as_u64()
                .ok_or_else(|| ProvisionError::Unknown {
                    provider: self.provider,
                    why: "the answer has no id".into(),
                }),
            Ok(None) => Err(self.error("servers cannot be created with this token")),
            // It may have been created although the answer was lost.
            Err(ProvisionError::Unanswered { provider, why }) => {
                Err(ProvisionError::Unknown { provider, why })
            }
            Err(e) => Err(e),
        }
    }

    fn seen(&self, v: &Value) -> Option<Seen> {
        let address = match self.provider {
            Provider::Hetzner => v["public_net"]["ipv4"]["ip"].as_str(),
            Provider::DigitalOcean => v["networks"]["v4"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|n| n["type"] == "public")
                .and_then(|n| n["ip_address"].as_str()),
        };
        Some(Seen {
            id: v["id"].as_u64()?,
            status: match v["status"].as_str().unwrap_or("unknown") {
                "active" => "running".into(),
                s => s.to_owned(),
            },
            // It becomes an SSH target, so only an address is taken.
            address: address
                .filter(|a| a.parse::<std::net::Ipv4Addr>().is_ok())
                .map(str::to_owned),
        })
    }

    /// The machine with this label, if the provider has it.
    pub async fn find(&self, label: &str) -> Result<Option<Seen>, ProvisionError> {
        if !valid_name(label) {
            return Err(ProvisionError::Invalid("not a machine label".into()));
        }
        let (path, field) = match self.provider {
            Provider::Hetzner => (
                format!("/servers?label_selector=director%3D{label}"),
                "servers",
            ),
            Provider::DigitalOcean => (format!("/droplets?tag_name={label}"), "droplets"),
        };
        Ok(self
            .all(&path, field)
            .await?
            .iter()
            .find_map(|v| self.seen(v)))
    }

    /// Deletes the machine and its disk, and waits until the provider no
    /// longer lists it. A machine that is already gone is fine.
    pub async fn delete(&self, m: &Machine) -> Result<(), ProvisionError> {
        // By label, never by a recorded number alone: an edited record must
        // not delete a machine Director did not create.
        for _ in 0..30 {
            let Some(s) = self.find(&m.label).await? else {
                return Ok(());
            };
            if s.status != "deleting" {
                let path = match self.provider {
                    Provider::Hetzner => "servers",
                    Provider::DigitalOcean => "droplets",
                };
                self.send(self.http.delete(format!("{}/{path}/{}", self.base, s.id)))
                    .await?;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err(self.error(
            "it still lists the machine a minute after deleting it; check its console, since it \
             may still be charged",
        ))
    }
}

/// Hourly and monthly price with tax, as Hetzner writes them.
fn gross(p: &Value) -> Option<(f64, f64)> {
    let n = |v: &Value| v["gross"].as_str()?.parse::<f64>().ok();
    Some((n(&p["price_hourly"])?, n(&p["price_monthly"])?))
}

/// A count that may be written as a fraction (`4.0`).
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn int(v: &Value) -> u64 {
    v.as_u64()
        .unwrap_or_else(|| v.as_f64().unwrap_or(0.0).max(0.0) as u64)
}

/// The keys of one machine, in `<Director home>/machines/<name>/`.
pub struct Keys {
    pub dir: PathBuf,
}

/// The user on machines Director creates. It has no way to become root.
pub const USER: &str = "director";

impl Keys {
    pub fn of(home: &Path, name: &str) -> Result<Self, ProvisionError> {
        if !valid_name(name) {
            return Err(ProvisionError::Invalid(format!(
                "{name:?} is not a machine name: use lowercase letters, digits and -"
            )));
        }
        Ok(Self {
            dir: home.join("machines").join(name),
        })
    }

    pub fn identity(&self) -> PathBuf {
        self.dir.join("key")
    }

    pub fn known_hosts(&self) -> PathBuf {
        self.dir.join("known_hosts")
    }

    /// Makes the key to log in with and the machine's first host key.
    /// `ssh-keygen` writes them readable by this user only.
    pub fn generate(&self) -> Result<(), ProvisionError> {
        if let Some(p) = self.dir.parent() {
            std::fs::create_dir_all(p)?;
        }
        // Never over another machine's keys.
        std::fs::create_dir(&self.dir)?;
        for name in ["key", "first_host_key"] {
            let out = std::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "director", "-f"])
                .arg(self.dir.join(name))
                .stdin(std::process::Stdio::null())
                .output()
                .map_err(|e| ProvisionError::Invalid(format!("cannot run ssh-keygen: {e}")))?;
            if !out.status.success() {
                return Err(ProvisionError::Invalid(format!(
                    "ssh-keygen: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
        }
        Ok(())
    }

    fn read(&self, f: &str) -> Result<String, ProvisionError> {
        Ok(std::fs::read_to_string(self.dir.join(f))?
            .replace('\r', "")
            .trim()
            .to_owned())
    }

    /// The cloud-init start-up data: a user without root, keys only, and a
    /// firewall that lets in SSH alone. JSON is YAML, so nothing here can
    /// break out of its place.
    pub fn user_data(&self) -> Result<String, ProvisionError> {
        let key = self.read("key.pub")?;
        let v = json!({
            "users": [
                {
                    "name": USER, "shell": "/bin/bash", "lock_passwd": true,
                    "ssh_authorized_keys": [key],
                },
                { "name": "root", "lock_passwd": true, "ssh_authorized_keys": [key] },
            ],
            "disable_root": false,
            "ssh_pwauth": false,
            "ssh_deletekeys": true,
            "ssh_genkeytypes": [],
            "ssh_keys": {
                "ed25519_private": format!("{}\n", self.read("first_host_key")?),
                "ed25519_public": self.read("first_host_key.pub")?,
            },
            "package_update": true,
            "packages": ["git", "ufw"],
            "runcmd": [
                ["passwd", "-l", "root"],
                ["ufw", "default", "deny", "incoming"],
                ["ufw", "allow", "22/tcp"],
                ["ufw", "--force", "enable"],
                ["loginctl", "enable-linger", USER],
            ],
        });
        Ok(format!("#cloud-config\n{v}\n"))
    }

    /// Whether [`Self::finish`] got far enough for the user's work to be
    /// there.
    pub fn set_up(&self) -> bool {
        self.known_hosts().exists() && !self.dir.join("first_host_key").exists()
    }

    /// Records `public` as the only host key accepted for `address`.
    pub fn trust(&self, address: &str, public: &str) -> Result<(), ProvisionError> {
        let mut w = public.split_whitespace();
        let (Some("ssh-ed25519"), Some(k)) = (w.next(), w.next()) else {
            return Err(ProvisionError::Invalid("not an ed25519 host key".into()));
        };
        if !k
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
        {
            return Err(ProvisionError::Invalid("not an ed25519 host key".into()));
        }
        std::fs::write(self.known_hosts(), format!("{address} ssh-ed25519 {k}\n"))?;
        Ok(())
    }

    /// The machine at `address` as `user`.
    pub fn host(&self, name: &str, user: &str, address: &str) -> Result<Host, ProvisionError> {
        Ok(Host::new(
            name,
            Reach::Ssh {
                target: format!("{user}@{address}"),
                port: None,
                identity: Some(self.identity()),
                known_hosts: Some(self.known_hosts()),
                windows: false,
            },
        )?)
    }

    /// Finishes a machine that answers at `address`: waits for its start-up
    /// to end, replaces its host key, and closes the root login.
    pub async fn finish(&self, name: &str, address: &str) -> Result<Host, ProvisionError> {
        let first = self.dir.join("first_host_key");
        if first.exists() {
            self.trust(address, &self.read("first_host_key.pub")?)?;
            let root = self.host(name, "root", address)?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(600);
            let out = loop {
                match root
                    .ok(FIRST_SCRIPT, &[], b"", Duration::from_secs(900))
                    .await
                {
                    Ok(o) => break o,
                    // Not listening yet, or not with this key yet.
                    Err(HostError::Unreachable { .. })
                        if tokio::time::Instant::now() < deadline =>
                    {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                    Err(e) => return Err(e.into()),
                }
            };
            self.trust(address, &String::from_utf8_lossy(&out))?;
            for f in ["first_host_key", "first_host_key.pub"] {
                std::fs::remove_file(self.dir.join(f))?;
            }
        }
        let host = self.host(name, USER, address)?;
        // sshd restarts with the new key; the old one would be refused.
        for _ in 0..12 {
            if host.probe().await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        host.probe().await?;
        Ok(host)
    }

    pub fn remove(&self) -> Result<(), ProvisionError> {
        match std::fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

/// Run once as root over the connection checked with the first host key.
/// Prints the new public host key; after it, nobody can log in as root.
pub const FIRST_SCRIPT: &str = r#"
set -eu
if command -v cloud-init >/dev/null 2>&1; then
  cloud-init status --wait >/dev/null 2>&1 || true
fi
k=/etc/ssh/ssh_host_ed25519_key
rm -f "$k.next" "$k.next.pub"
ssh-keygen -q -t ed25519 -N '' -C '' -f "$k.next"
pub=$(cat "$k.next.pub")
mv -f "$k.next" "$k"
mv -f "$k.next.pub" "$k.pub"
rm -f /root/.ssh/authorized_keys
printf '%s\n' "$pub"
(sleep 1; systemctl restart ssh 2>/dev/null || systemctl restart sshd) >/dev/null 2>&1 &
"#;

/// The machines Director created, deleted ones included: they are part of
/// what was spent.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Machines {
    pub machines: Vec<Machine>,
}

impl Machines {
    pub fn load(home: &Path) -> Result<Self, ProvisionError> {
        match std::fs::read(home.join("machines.json")) {
            Ok(b) => serde_json::from_slice(&b)
                .map_err(|e| ProvisionError::Invalid(format!("machines.json: {e}"))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Changes the list as it is now, while nothing else changes it. The
    /// app deletes machines at their time while a command may be creating
    /// another, so a list read earlier must not be written back.
    pub fn update<T>(home: &Path, f: impl FnOnce(&mut Self) -> T) -> Result<T, ProvisionError> {
        crate::alone(home, "machines", || {
            let mut all = Self::load(home)?;
            let out = f(&mut all);
            all.save(home)?;
            Ok(out)
        })?
    }

    fn save(&self, home: &Path) -> Result<(), ProvisionError> {
        std::fs::create_dir_all(home)?;
        let tmp = home.join("machines.json.tmp");
        let b =
            serde_json::to_vec_pretty(self).map_err(|e| ProvisionError::Invalid(e.to_string()))?;
        std::fs::write(&tmp, b)?;
        std::fs::rename(&tmp, home.join("machines.json"))?;
        Ok(())
    }

    /// The one machine with this label.
    pub fn labelled(&mut self, label: &str) -> Option<&mut Machine> {
        self.machines.iter_mut().find(|m| m.label == label)
    }

    /// The machine called `name` that has not been deleted.
    pub fn live(&mut self, name: &str) -> Option<&mut Machine> {
        self.machines
            .iter_mut()
            .find(|m| m.name == name && m.deleted_at.is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn price(hourly: f64, monthly: f64) -> Price {
        Price {
            hourly,
            monthly,
            currency: "EUR".into(),
        }
    }

    fn machine(hours_ago: i64) -> Machine {
        Machine {
            name: "box".into(),
            offer: Offer {
                provider: Provider::Hetzner,
                size: "cx23".into(),
                region: "fsn1".into(),
                cpus: 2,
                memory_mb: 4096,
                disk_gb: 40,
                arch: "x86_64".into(),
                price: price(0.01, 5.0),
            },
            label: "director-box-1".into(),
            id: None,
            address: None,
            requested_at: Utc::now() - chrono::Duration::hours(hours_ago),
            deleted_at: None,
            ends: None,
        }
    }

    #[test]
    fn cost_counts_started_hours_up_to_the_monthly_price() {
        let now = Utc::now() + chrono::Duration::seconds(30);
        assert!((machine(0).estimated_cost(now) - 0.01).abs() < 1e-9);
        assert!((machine(10).estimated_cost(now) - 0.11).abs() < 1e-9);
        // 700 hours would be 7.01 by the hour; a month costs 5 at most.
        assert!((machine(700).estimated_cost(now) - 5.0).abs() < 1e-9);
        let mut m = machine(1000);
        m.deleted_at = Some(m.requested_at + chrono::Duration::minutes(30));
        assert!((m.estimated_cost(now) - 0.01).abs() < 1e-9);
    }

    #[test]
    fn changes_at_the_same_time_are_all_kept() {
        let d = tempfile::tempdir().expect("tmp");
        // A record from before machines could have a time to end.
        let mut old = serde_json::to_value(machine(1)).expect("json");
        assert!(old.get("ends").is_none());
        old["label"] = "old".into();
        std::fs::write(
            d.path().join("machines.json"),
            json!({ "machines": [old] }).to_string(),
        )
        .expect("write");
        std::thread::scope(|s| {
            for i in 0..8 {
                let home = d.path();
                s.spawn(move || {
                    Machines::update(home, |all| {
                        let mut m = machine(0);
                        m.label = format!("m{i}");
                        all.machines.push(m);
                    })
                    .expect("update");
                });
            }
        });
        let all = Machines::load(d.path()).expect("load");
        assert_eq!(all.machines.len(), 9);
    }

    #[test]
    fn a_machine_is_due_from_its_time_until_it_is_deleted() {
        let now = Utc::now();
        let mut m = machine(1);
        assert!(!m.due(now));
        m.ends = Some(Ending {
            at: now,
            anyway: false,
            note: None,
        });
        assert!(m.due(now) && !m.due(now - chrono::Duration::seconds(1)));
        m.deleted_at = Some(now);
        assert!(!m.due(now));
    }

    #[test]
    fn the_token_only_goes_to_the_provider_or_this_machine() {
        for bad in [
            "https://example.com",
            "http://10.0.0.1",
            "http://localhost.evil",
        ] {
            assert!(
                Account::local(Provider::Hetzner, "t", bad).is_err(),
                "{bad}"
            );
        }
        let a =
            Account::local(Provider::Hetzner, "secret-token", "http://127.0.0.1:1").expect("ok");
        assert!(!format!("{a:?}").contains("secret-token"));
    }

    #[test]
    fn start_up_data_opens_ssh_with_keys_only() {
        let d = tempfile::tempdir().expect("tmp");
        let k = Keys::of(d.path(), "box").expect("keys");
        k.generate().expect("generate");
        assert!(k.generate().is_err(), "keys are never replaced");
        let u = k.user_data().expect("data");
        let body = u.strip_prefix("#cloud-config\n").expect("header");
        let v: Value = serde_json::from_str(body).expect("json");
        assert_eq!(v["ssh_pwauth"], false);
        assert_eq!(v["users"][0]["name"], USER);
        assert!(v["users"][0]["sudo"].is_null(), "no way to become root");
        // The login key's private half never leaves this device. (The first
        // lines of every unencrypted key are the same.)
        let private = k.read("key").expect("key");
        assert!(!u.contains(private.lines().nth(3).expect("line")));
        assert!(u.len() < 32 * 1024, "Hetzner's limit");
        assert!(Keys::of(d.path(), "../x").is_err());
    }

    #[test]
    fn only_an_ed25519_key_is_trusted() {
        let d = tempfile::tempdir().expect("tmp");
        let k = Keys::of(d.path(), "box").expect("keys");
        std::fs::create_dir_all(&k.dir).expect("dir");
        k.trust("192.0.2.1", "ssh-ed25519 AAAA+/= x\n").expect("ok");
        assert_eq!(
            std::fs::read_to_string(k.known_hosts()).expect("read"),
            "192.0.2.1 ssh-ed25519 AAAA+/=\n"
        );
        for bad in ["", "ssh-rsa AAAA", "ssh-ed25519", "ssh-ed25519 A*"] {
            assert!(k.trust("192.0.2.1", bad).is_err(), "{bad:?}");
        }
    }
}
