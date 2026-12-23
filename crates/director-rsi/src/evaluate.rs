//! Independent evaluation (spec §49): the metrics, run by Director in a
//! fresh copy of a version, never by the agent that made it and never in
//! the folder it worked in.

use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::{Config, Metric, MetricKind};

/// One metric of one version, measured `repeats` times.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    pub metric: String,
    /// One per repeat; a pass is 1 and a fail 0. A number that could not be
    /// read is left out, and the repeat counts as failed.
    pub values: Vec<f64>,
    /// Whether each repeat ran to the end and gave a reading.
    pub ok: Vec<bool>,
    /// The end of the last repeat's output, for the record.
    pub tail: String,
}

impl Measurement {
    /// Every repeat gave a reading, and for a pass metric, passed.
    pub fn held(&self) -> bool {
        !self.ok.is_empty() && self.ok.iter().all(|o| *o)
    }

    pub fn mean(&self) -> Option<f64> {
        (!self.values.is_empty())
            .then(|| self.values.iter().sum::<f64>() / self.values.len() as f64)
    }

    /// The sample standard deviation; 0 for fewer than two readings.
    pub fn spread(&self) -> f64 {
        let n = self.values.len();
        let Some(m) = self.mean().filter(|_| n > 1) else {
            return 0.0;
        };
        (self.values.iter().map(|v| (v - m).powi(2)).sum::<f64>() / (n - 1) as f64).sqrt()
    }
}

/// The number in `out`: the first capture of `pattern` (or its whole
/// match), else the last number anywhere.
pub fn read_number(out: &str, pattern: Option<&str>) -> Option<f64> {
    if let Some(p) = pattern {
        let re = regex::Regex::new(p).ok()?;
        let c = re.captures_iter(out).last()?;
        let m = c.get(1).or_else(|| c.get(0))?;
        return m.as_str().trim().parse().ok();
    }
    let re = regex::Regex::new(r"-?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?").ok()?;
    re.find_iter(out)
        .last()?
        .as_str()
        .parse()
        .ok()
        .filter(|v: &f64| v.is_finite())
}

async fn once(m: &Metric, dir: &Path) -> (Option<f64>, bool, String) {
    let r = director_tools::run_shell(&m.command, dir, Duration::from_secs(m.timeout_secs)).await;
    let Ok(r) = r else {
        return (None, false, "the command did not start".into());
    };
    let tail: String = {
        let t = r.output.trim_end();
        let start = t.char_indices().rev().nth(1999).map_or(0, |(i, _)| i);
        t[start..].to_owned()
    };
    if r.timed_out {
        return (None, false, format!("{tail}\n(timed out)"));
    }
    match &m.kind {
        MetricKind::Pass => {
            let pass = r.exit_code == Some(0);
            (Some(if pass { 1.0 } else { 0.0 }), pass, tail)
        }
        MetricKind::Number { pattern } => match read_number(&r.output, pattern.as_deref()) {
            // A number from a command that failed is not trusted.
            Some(v) if r.exit_code == Some(0) => (Some(v), true, tail),
            _ => (None, false, tail),
        },
    }
}

/// Every metric of the configuration, in `dir`.
pub async fn measure(cfg: &Config, dir: &Path) -> Vec<Measurement> {
    let mut out = Vec::new();
    for m in &cfg.metrics {
        let mut me = Measurement {
            metric: m.name.clone(),
            values: Vec::new(),
            ok: Vec::new(),
            tail: String::new(),
        };
        for _ in 0..cfg.repeats.max(1) {
            let (v, ok, tail) = once(m, dir).await;
            me.values.extend(v);
            me.ok.push(ok);
            me.tail = tail;
        }
        out.push(me);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_read_as_asked() {
        assert_eq!(read_number("took 12.5 ms\nscore: 87\n", None), Some(87.0));
        assert_eq!(
            read_number("tokens=1200 cost=0.3", Some(r"tokens=(\d+)")),
            Some(1200.0)
        );
        assert_eq!(read_number("nothing here", None), None);
        let m = Measurement {
            metric: "x".into(),
            values: vec![10.0, 12.0, 14.0],
            ok: vec![true; 3],
            tail: String::new(),
        };
        assert_eq!(m.mean(), Some(12.0));
        assert!((m.spread() - 2.0).abs() < 1e-9);
    }
}
