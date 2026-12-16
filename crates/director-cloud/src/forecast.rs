//! What this month costs so far and is likely to cost by its end (spec
//! §69). Estimates from what Director recorded: a provider's bill is the
//! provider's, and nothing here stops a charge.
//!
//! A machine's month follows from its price. Model spending depends on how
//! much the user works, so it is only projected once there is enough to go
//! by, and what has no known cost is counted as such, never as free.

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde::Serialize;

use crate::provision::Machine;

/// How far back the pace of model spending is taken from.
pub const LOOK_BACK_DAYS: i64 = 28;
/// The pace is an average over at least this many days: one busy afternoon
/// does not make a month of them.
const LEAST_DAYS: f64 = 7.0;
/// Days with a known cost before spending is projected at all.
const DAYS_TO_TELL: usize = 3;

/// The calendar month of `now`, in UTC as providers bill: its first moment
/// and that of the next.
pub fn month(now: DateTime<Utc>) -> (DateTime<Utc>, DateTime<Utc>) {
    let first = |y, m| {
        NaiveDate::from_ymd_opt(y, m, 1)
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .map_or(now, |d| d.and_utc())
    };
    let (y, m) = (now.year(), now.month());
    let next = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (first(y, m), first(next.0, next.1))
}

/// What something costs this month.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Cost {
    pub so_far: f64,
    /// By the end of the month; `None` when there is too little to tell.
    pub by_end: Option<f64>,
}

/// `m` in the month of `now`: started hours, up to the monthly price. By
/// the end means if it is kept until then, switched on or off, or until the
/// time the user chose to delete it. `None` when it was deleted before the
/// month began.
pub fn machine(m: &Machine, now: DateTime<Utc>) -> Option<Cost> {
    let (start, end) = month(now);
    let from = m.requested_at.max(start);
    if m.deleted_at.is_some_and(|d| d < start) {
        return None;
    }
    let until = |t: DateTime<Utc>| {
        let seconds = (t - from).num_seconds().max(1);
        #[allow(clippy::cast_precision_loss)]
        let hours = ((seconds + 3599) / 3600) as f64;
        (hours * m.offer.price.hourly).min(m.offer.price.monthly)
    };
    Some(Cost {
        so_far: until(m.deleted_at.unwrap_or(now).min(now)),
        // One that is still there after its time may stay: count all of it.
        by_end: Some(until(
            m.deleted_at
                .or(m.ends.as_ref().map(|e| e.at).filter(|t| *t > now))
                .map_or(end, |t| t.min(end)),
        )),
    })
}

/// Model spending this month, over every run and call given.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Spending {
    #[serde(flatten)]
    pub cost: Cost,
    /// Runs that ended this month, and calls made in it outside a run.
    pub count: usize,
    /// Those of them without a known cost: the model has no price, or the
    /// agent does not report one.
    pub without_cost: usize,
    /// Days the forecast is based on.
    pub days: usize,
}

/// `spent` is when, and how much in USD if that is known, for each run and
/// call of the last [`LOOK_BACK_DAYS`] days and of this month.
pub fn spending(spent: &[(DateTime<Utc>, Option<f64>)], now: DateTime<Utc>) -> Spending {
    let (start, end) = month(now);
    let window = now - chrono::Duration::days(LOOK_BACK_DAYS);
    // Costs come from agents and other devices: a value that is not an
    // amount is an unknown one.
    let known = |c: Option<f64>| c.filter(|c| c.is_finite() && *c >= 0.0);
    let this_month = || spent.iter().filter(|(t, _)| *t >= start && *t <= now);
    let recent: Vec<(DateTime<Utc>, f64)> = spent
        .iter()
        .filter(|(t, _)| *t >= window && *t <= now)
        .filter_map(|(t, c)| Some((*t, known(*c)?)))
        .collect();
    let so_far: f64 = this_month().filter_map(|r| known(r.1)).sum();
    let days: std::collections::BTreeSet<NaiveDate> =
        recent.iter().map(|(t, _)| t.date_naive()).collect();
    #[allow(clippy::cast_precision_loss)]
    let in_days = |d: chrono::Duration| d.num_minutes().max(0) as f64 / 1440.0;
    let by_end = (days.len() >= DAYS_TO_TELL).then(|| {
        let first = recent.iter().map(|r| r.0).min().unwrap_or(now);
        let pace = recent.iter().map(|r| r.1).sum::<f64>() / in_days(now - first).max(LEAST_DAYS);
        so_far + pace * in_days(end - now)
    });
    Spending {
        cost: Cost { so_far, by_end },
        count: this_month().count(),
        without_cost: this_month().filter(|(_, c)| known(*c).is_none()).count(),
        days: days.len(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provision::{Offer, Price, Provider};

    fn at(s: &str) -> DateTime<Utc> {
        s.parse().expect("time")
    }

    fn box_(from: &str, deleted: Option<&str>) -> Machine {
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
                price: Price {
                    hourly: 0.01,
                    monthly: 5.0,
                    currency: "EUR".into(),
                },
            },
            label: "l".into(),
            id: None,
            address: None,
            requested_at: at(from),
            deleted_at: deleted.map(at),
            ends: None,
        }
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    }

    #[test]
    fn months_begin_and_end_in_utc() {
        assert_eq!(
            month(at("2026-12-16T11:00:00Z")),
            (at("2026-12-01T00:00:00Z"), at("2027-01-01T00:00:00Z"))
        );
        assert_eq!(
            month(at("2028-02-29T23:59:59Z")).1,
            at("2028-03-01T00:00:00Z")
        );
    }

    #[test]
    fn a_machine_costs_its_hours_up_to_the_monthly_price() {
        let now = at("2026-12-16T00:00:00Z");
        // Kept since last month: this month starts again from nothing, and
        // a whole one is capped (744 hours would be 7.44).
        let c = machine(&box_("2026-10-05T00:00:00Z", None), now).expect("cost");
        near(c.so_far, 15.0 * 24.0 * 0.01);
        near(c.by_end.expect("end"), 5.0);
        // Created late: only the hours that are left.
        let c = machine(&box_("2026-12-15T22:30:00Z", None), now).expect("cost");
        near(c.so_far, 0.02);
        near(c.by_end.expect("end"), (16.0 * 24.0 + 2.0) * 0.01);
        // With a time to be deleted at, only until then; once that has
        // passed and it is still there, there is no telling.
        let mut m = box_("2026-12-15T00:00:00Z", None);
        for (t, want) in [
            ("2026-12-16T12:00:00Z", 0.36),
            ("2027-02-01T00:00:00Z", 17.0 * 24.0 * 0.01),
            ("2026-12-15T12:00:00Z", 17.0 * 24.0 * 0.01),
        ] {
            m.ends = Some(crate::provision::Ending {
                at: at(t),
                anyway: false,
                note: None,
            });
            near(machine(&m, now).and_then(|c| c.by_end).expect("end"), want);
        }
        // Deleted this month: it costs no more than it did.
        let m = box_("2026-12-02T00:00:00Z", Some("2026-12-03T00:00:00Z"));
        let c = machine(&m, now).expect("cost");
        near(c.so_far, 0.24);
        assert_eq!(c.by_end, Some(c.so_far));
        let m = box_("2026-11-02T00:00:00Z", Some("2026-11-03T00:00:00Z"));
        assert_eq!(machine(&m, now), None);
    }

    #[test]
    fn model_spending_is_projected_from_its_pace() {
        let now = at("2026-12-16T00:00:00Z");
        // Too little to tell.
        let s = spending(&[(at("2026-12-15T10:00:00Z"), Some(4.0))], now);
        near(s.cost.so_far, 4.0);
        assert_eq!((s.cost.by_end, s.days), (None, 1));

        // Three days running: 6 USD over at least a week, not over three.
        let three = [13, 14, 15].map(|d| (at(&format!("2026-12-{d}T00:00:00Z")), Some(2.0)));
        let s = spending(&three, now);
        near(s.cost.by_end.expect("end"), 6.0 + 6.0 / 7.0 * 16.0);

        // Last month sets the pace but is not this month's spending, what
        // is older or from the future is neither, and unknown costs are
        // counted as unknown.
        let s = spending(
            &[
                (at("2026-10-01T00:00:00Z"), Some(900.0)),
                (at("2026-11-18T00:00:00Z"), Some(14.0)),
                (at("2026-12-02T00:00:00Z"), Some(7.0)),
                (at("2026-12-09T00:00:00Z"), Some(7.0)),
                (at("2026-12-10T00:00:00Z"), None),
                (at("2026-12-11T00:00:00Z"), Some(f64::NAN)),
                (at("2026-12-12T00:00:00Z"), Some(-5.0)),
                (at("2026-12-20T00:00:00Z"), Some(900.0)),
            ],
            now,
        );
        near(s.cost.so_far, 14.0);
        near(s.cost.by_end.expect("end"), 14.0 + 28.0 / 28.0 * 16.0);
        assert_eq!((s.count, s.without_cost, s.days), (5, 3, 3));

        // What is known to cost nothing is not unknown: a month on one's
        // own computer is heading for nothing.
        let s = spending(&three.map(|(t, _)| (t, Some(0.0))), now);
        assert_eq!((s.without_cost, s.days), (0, 3));
        near(s.cost.by_end.expect("end"), 0.0);
    }
}
