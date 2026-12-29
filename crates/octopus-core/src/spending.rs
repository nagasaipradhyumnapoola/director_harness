//! What model calls cost (spec §69, ADR-037): the prices the user gave, and
//! a record of every call made outside a run. Runs keep their own usage in
//! the journal; the Advisor, the Orchestrator, its workers and the skill
//! assistant have no run, so [`Metered`] writes theirs down.
//!
//! Octopus ships no prices. A call to a model without one is recorded with
//! its tokens and no cost, and gets a cost when the user gives a price.

use std::{
    collections::BTreeMap,
    io::Write as _,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use chrono::{DateTime, Utc};
use octopus_contracts::{Pricing, Usage};
use octopus_providers::{
    ModelProvider, ModelRequest, ModelResponse, ProviderError, accounts, async_trait, presets,
};
use serde::{Deserialize, Serialize};

/// The folder of the records in a project's state. It stays on this
/// computer: what was spent here is not undone by a restore, nor counted
/// twice by a copy.
pub const DIR: &str = "spending";

/// What each model costs, as the user said: `<home>/prices.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Prices {
    #[serde(default)]
    models: BTreeMap<String, Pricing>,
}

/// `preset/model` as calls are recorded: without the account, and with the
/// preset's own spelling.
fn key(model: &str) -> Result<String, String> {
    let r = accounts::parse_ref(model.trim()).map_err(|e| e.to_string())?;
    let p = presets::find(r.preset)
        .ok_or_else(|| format!("unknown provider preset `{}` (octopus providers)", r.preset))?;
    Ok(format!("{}/{}", p.id, r.model))
}

impl Prices {
    fn path(home: &Path) -> PathBuf {
        home.join("prices.json")
    }

    pub fn load(home: &Path) -> Result<Self, String> {
        let p = Self::path(home);
        let b = match std::fs::read(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        };
        let all: Self = serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", p.display()))?;
        match all.models.iter().find(|(_, v)| !v.valid()) {
            Some((m, _)) => Err(format!(
                "{}: the price of {m} is not an amount",
                p.display()
            )),
            None => Ok(all),
        }
    }

    pub fn save(&self, home: &Path) -> Result<(), String> {
        let p = Self::path(home);
        let tmp = p.with_extension(format!("{}.tmp", std::process::id()));
        let b = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(home)
            .and_then(|()| std::fs::write(&tmp, b))
            .and_then(|()| std::fs::rename(&tmp, &p))
            .map_err(|e| format!("{}: {e}", p.display()))
    }

    pub fn get(&self, model: &str) -> Option<Pricing> {
        self.models.get(&key(model).ok()?).copied()
    }

    /// Returns the name the price is kept under.
    pub fn set(&mut self, model: &str, price: Pricing) -> Result<String, String> {
        if !price.valid() {
            return Err("prices must be finite and not negative".into());
        }
        let k = key(model)?;
        self.models.insert(k.clone(), price);
        Ok(k)
    }

    pub fn remove(&mut self, model: &str) -> Result<bool, String> {
        Ok(self.models.remove(&key(model)?).is_some())
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Pricing)> {
        self.models.iter()
    }
}

/// Whether a price can be given for `model`: agents, which bring their own
/// model, have none.
pub fn can_be_priced(model: &str) -> bool {
    key(model).is_ok()
}

/// What `usage` costs at `price`. `None` without a price, and when calls
/// were made but the provider did not say how many tokens they used: that is
/// not nothing.
pub fn cost(price: Option<Pricing>, usage: &Usage) -> Option<f64> {
    let counted = usage.total_tokens() > 0 || usage.model_calls == 0;
    price.filter(|_| counted).map(|p| p.cost(usage))
}

/// Who called a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    Advisor,
    Orchestrator,
    Worker,
    Skills,
    /// RSI's research and its experiments' workers.
    Rsi,
}

/// One model call made outside a run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Call {
    pub at: DateTime<Utc>,
    pub by: By,
    pub model: String,
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub tokens_cached: u64,
    #[serde(default)]
    pub tokens_written: u64,
    /// In USD at the price of that moment; `None` when there was none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

impl Call {
    /// Its cost: as recorded, or at the price the model has now.
    pub fn cost(&self, prices: &Prices) -> Option<f64> {
        self.cost_usd
            .filter(|c| c.is_finite() && *c >= 0.0)
            .or_else(|| {
                let usage = Usage {
                    model_calls: 1,
                    tokens_in: self.tokens_in,
                    tokens_out: self.tokens_out,
                    tokens_cached: self.tokens_cached,
                    tokens_written: self.tokens_written,
                    ..Usage::default()
                };
                cost(prices.get(&self.model), &usage)
            })
    }
}

/// The calls recorded in `state` since `since`, and how many records could
/// not be read. One file a month, one line a call.
pub fn calls(state: &Path, since: DateTime<Utc>) -> (Vec<Call>, usize) {
    let first = since.format("%Y-%m").to_string();
    let (mut out, mut bad) = (Vec::new(), 0);
    for e in std::fs::read_dir(state.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.strip_suffix(".jsonl").is_none_or(|m| m < &*first) {
            continue;
        }
        let Ok(b) = std::fs::read(e.path()) else {
            bad += 1;
            continue;
        };
        for line in b.split(|c| *c == b'\n').filter(|l| !l.is_empty()) {
            match serde_json::from_slice::<Call>(line) {
                Ok(c) if c.at >= since => out.push(c),
                Ok(_) => {}
                Err(_) => bad += 1,
            }
        }
    }
    out.sort_by_key(|c| c.at);
    (out, bad)
}

fn record(state: &Path, call: &Call) -> std::io::Result<()> {
    let dir = state.join(DIR);
    std::fs::create_dir_all(&dir)?;
    let mut line = serde_json::to_vec(call)?;
    line.push(b'\n');
    // One write in append mode: several programs may do so at once.
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(format!("{}.jsonl", call.at.format("%Y-%m"))))?
        .write_all(&line)
}

/// A provider whose calls are priced and written down. A call that failed,
/// or was cut off before its answer came, is not: nobody said what it used.
pub struct Metered<P> {
    inner: P,
    by: By,
    state: PathBuf,
    price: Option<Pricing>,
    warned: AtomicBool,
}

impl<P: ModelProvider> Metered<P> {
    pub fn new(inner: P, by: By, state: &Path, prices: &Prices) -> Self {
        Self {
            price: prices.get(inner.model_ref()),
            inner,
            by,
            state: state.to_path_buf(),
            warned: AtomicBool::new(false),
        }
    }
}

#[async_trait]
impl<P: ModelProvider> ModelProvider for Metered<P> {
    fn model_ref(&self) -> &str {
        self.inner.model_ref()
    }

    async fn complete(&self, req: &ModelRequest) -> Result<ModelResponse, ProviderError> {
        let mut r = self.inner.complete(req).await?;
        if let Some(n) = r.note.take() {
            crate::say::err(format_args!("warning: {n}"));
        }
        let used = Usage {
            model_calls: 1,
            ..r.usage
        };
        // Some agents say what a call cost.
        let cost_usd =
            cost(self.price, &used).or(Some(r.usage.cost_usd_estimate).filter(|c| *c > 0.0));
        if let Some(c) = cost_usd {
            r.usage.cost_usd_estimate = c;
        }
        let call = Call {
            at: Utc::now(),
            by: self.by,
            model: self.inner.model_ref().to_owned(),
            tokens_in: used.tokens_in,
            tokens_out: used.tokens_out,
            tokens_cached: used.tokens_cached,
            tokens_written: used.tokens_written,
            cost_usd,
        };
        if let Err(e) = record(&self.state, &call)
            && !self.warned.swap(true, Ordering::Relaxed)
        {
            crate::say::err(format_args!(
                "warning: model calls are missing from `octopus costs`: {e}"
            ));
        }
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PRICE: Pricing = Pricing {
        input_per_mtok: 1.0,
        output_per_mtok: 4.0,
        cached_input_per_mtok: Some(0.1),
    };

    fn near(a: Option<f64>, b: f64) {
        assert!(a.is_some_and(|a| (a - b).abs() < 1e-12), "{a:?} is not {b}");
    }

    struct Fixed(Usage);

    #[async_trait]
    impl ModelProvider for Fixed {
        fn model_ref(&self) -> &str {
            "openai/small"
        }
        async fn complete(&self, _: &ModelRequest) -> Result<ModelResponse, ProviderError> {
            if self.0.model_calls == 0 {
                return Err(ProviderError::Http("away".into()));
            }
            Ok(ModelResponse {
                text: "ok".into(),
                tool_calls: vec![],
                stop: octopus_providers::StopReason::EndTurn,
                usage: self.0,
                content: Vec::new(),
                note: None,
            })
        }
    }

    async fn ask(state: &Path, prices: &Prices, usage: Usage) -> Option<ModelResponse> {
        let req = ModelRequest {
            system: String::new(),
            messages: vec![],
            tools: vec![],
            max_output_tokens: 1,
        };
        Metered::new(Fixed(usage), By::Advisor, state, prices)
            .complete(&req)
            .await
            .ok()
    }

    #[tokio::test]
    async fn calls_are_written_down_and_priced_when_a_price_is_known() {
        let tmp = tempfile::tempdir().expect("tmp");
        let (home, state) = (tmp.path(), tmp.path().join("state"));
        let usage = Usage {
            model_calls: 1,
            tokens_in: 1_000_000,
            tokens_out: 500_000,
            tokens_cached: 400_000,
            ..Usage::default()
        };
        let mut prices = Prices::load(home).expect("none yet");
        let r = ask(&state, &prices, usage).await.expect("answer");
        assert!(r.usage.cost_usd_estimate.abs() < 1e-12);

        // Any way to write the model finds its price.
        assert_eq!(
            prices.set("work@OpenAI/small", PRICE),
            Ok("openai/small".into())
        );
        prices.save(home).expect("save");
        let mut prices = Prices::load(home).expect("load");
        let want = 0.6 + 0.04 + 2.0;
        let r = ask(&state, &prices, usage).await.expect("answer");
        near(Some(r.usage.cost_usd_estimate), want);
        // Failed, and answered without saying what it used.
        assert!(ask(&state, &prices, Usage::default()).await.is_none());
        let silent = Usage {
            model_calls: 1,
            ..Usage::default()
        };
        ask(&state, &prices, silent).await.expect("answer");

        let since = Utc::now() - chrono::Duration::hours(1);
        let (all, bad) = calls(&state, since);
        assert_eq!((all.len(), bad), (3, 0));
        // The first was made before there was a price, and gets it now. The
        // second keeps its own when the price changes.
        prices
            .set(
                "openai/small",
                Pricing {
                    output_per_mtok: 8.0,
                    ..PRICE
                },
            )
            .expect("set");
        near(all[0].cost(&prices), want + 2.0);
        near(all[1].cost(&prices), want);
        assert_eq!(all[2].cost(&prices), None, "not nothing: unknown");
        assert_eq!(all[0].cost(&Prices::default()), None);

        // A damaged line is counted; the others still are read.
        let file = std::fs::read_dir(state.join(DIR))
            .expect("dir")
            .flatten()
            .next()
            .expect("file")
            .path();
        let mut text = std::fs::read_to_string(&file).expect("read");
        text.push_str("{\"at\":\"2026\n");
        std::fs::write(&file, text).expect("write");
        let (all, bad) = calls(&state, since);
        assert_eq!((all.len(), bad), (3, 1));
        assert!(
            calls(&state, Utc::now() + chrono::Duration::days(40))
                .0
                .is_empty()
        );
    }

    #[test]
    fn prices_are_amounts_for_known_models() {
        let mut p = Prices::default();
        let with = |input_per_mtok| Pricing {
            input_per_mtok,
            ..PRICE
        };
        for bad in [f64::NAN, f64::INFINITY, -1.0] {
            assert!(p.set("openai/small", with(bad)).is_err());
        }
        for bad in ["small", "nope/small", "agent/codex", "openai/"] {
            assert!(p.set(bad, PRICE).is_err(), "{bad}");
            assert!(!can_be_priced(bad));
        }
        // A model of one's own costs nothing, which is not the same as not
        // knowing what it costs.
        p.set("ollama/mine", with(0.0)).expect("set");
        assert!(p.get("ollama/mine").is_some() && p.get("ollama/other").is_none());
        assert_eq!(p.remove("ollama/mine"), Ok(true));
        assert_eq!(p.remove("ollama/mine"), Ok(false));

        let tmp = tempfile::tempdir().expect("tmp");
        std::fs::write(
            tmp.path().join("prices.json"),
            r#"{"models":{"openai/small":{"input_per_mtok":-1,"output_per_mtok":1,"cached_input_per_mtok":null}}}"#,
        )
        .expect("write");
        assert!(Prices::load(tmp.path()).is_err());
    }
}
