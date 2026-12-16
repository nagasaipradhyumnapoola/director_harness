//! A machine that is deleted at a time the user chose (spec §69 "scheduled
//! shutdown"). Only deleting ends the charges, and only this computer holds
//! the provider's token, so it happens here: while `director serve` or the
//! app runs, or with `director machine due`.
//!
//! Deleting cannot be undone, so the machine is looked at first. Work that
//! is still going on, or is nowhere else, keeps it, unless the user said to
//! delete it regardless; so does a machine that cannot be looked at.

use std::{path::Path, time::Duration};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use director_cloud::{
    host::{Host, Hosts},
    provision::{Ending, Keys, Machine, Machines, Note, USER},
};
use serde_json::{Value, json};

use crate::{
    cloud_cmd::{self, Revoked},
    host_cmd::{self, Deployed},
    machine_cmd::{account, confirm},
};

macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

/// `90m`, `8h` or `3d`, from now.
pub fn after(text: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>> {
    let wrong = || format!("{text:?} is not a time like 90m, 8h or 3d");
    let t = text.trim();
    let unit = t.chars().last().with_context(wrong)?;
    let n: i64 = t[..t.len() - unit.len_utf8()].parse().with_context(wrong)?;
    let d = match unit {
        'm' => chrono::Duration::try_minutes(n),
        'h' => chrono::Duration::try_hours(n),
        'd' => chrono::Duration::try_days(n),
        _ => None,
    };
    d.filter(|_| n > 0)
        .and_then(|d| now.checked_add_signed(d))
        .with_context(wrong)
}

/// `2026-12-17 22:00` on this computer's clock, or a full time with its
/// zone.
pub fn at(text: &str) -> Result<DateTime<Utc>> {
    let t = text.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(t) {
        return Ok(d.to_utc());
    }
    let naive = ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(t, f).ok())
        .with_context(|| format!("{text:?} is not a time like \"2026-12-17 22:00\""))?;
    // When the clocks change, an hour happens twice or not at all.
    Local
        .from_local_datetime(&naive)
        .single()
        .map(|d| d.to_utc())
        .with_context(|| format!("{text:?} is not one moment here: the clocks change then"))
}

/// A time as the user's clock shows it.
pub fn shown(t: DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()
}

/// What to know about a chosen time, in words.
pub const WHO_DOES_IT: &str = "Director does this while the app or `director serve` runs, or when \
     you run `director machine due`. If this computer is off then, the machine stays, and costs \
     money, until it is on again.";

/// Sets, moves or (`when` is `None`) removes the time.
pub fn schedule(
    home: &Path,
    name: &str,
    when: Option<DateTime<Utc>>,
    anyway: bool,
    yes: bool,
    json: bool,
) -> Result<()> {
    let m = Machines::load(home)?
        .live(name)
        .with_context(|| format!("no machine {name}; see `director machine list`"))?
        .clone();
    if let Some(t) = when {
        if t <= Utc::now() {
            bail!("{} has passed", shown(t));
        }
        let work = if anyway {
            "Unfinished work there is lost too"
        } else {
            "It is kept, and you are told, while work there is unfinished or is not in the cloud"
        };
        if !yes
            && !confirm(&format!(
                "Delete {name} and its disk at {} on {}? This cannot be undone then. {work}.",
                m.offer.provider,
                shown(t)
            ))
        {
            bail!("nothing was changed (pass --yes to set it without being asked)");
        }
    }
    let set = Machines::update(home, |all| {
        all.labelled(&m.label).map(|r| {
            r.ends = when.map(|at| Ending {
                at,
                anyway,
                note: None,
            });
        })
    })?;
    if set.is_none() {
        bail!("{name} was deleted meanwhile");
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "name": name, "delete_at": when }))?
        );
        return Ok(());
    }
    match when {
        Some(t) => {
            say!("{name} will be deleted on {}.", shown(t));
            say!("{WHO_DOES_IT}");
        }
        None => say!("{name} stays until you delete it."),
    }
    Ok(())
}

/// Deletes every machine whose time has come.
pub async fn due(home: &Path, json: bool) -> Result<()> {
    let now = Utc::now();
    let labels: Vec<(String, String)> = Machines::load(home)?
        .machines
        .iter()
        .filter(|m| m.due(now))
        .map(|m| (m.name.clone(), m.label.clone()))
        .collect();
    let mut rows = Vec::new();
    for (name, label) in labels {
        let (deleted, note) = match end(home, &label).await {
            Ok(Outcome::Changed) => continue,
            Ok(Outcome::Deleted(left)) => (true, left),
            Ok(Outcome::Kept(why)) => (false, Some(why)),
            // Deleting may have worked and what comes after it failed.
            Err(e) => {
                let gone = Machines::load(home)?
                    .machines
                    .iter()
                    .any(|m| m.label == label && m.deleted_at.is_some());
                (gone, Some(format!("{e:#}")))
            }
        };
        Machines::update(home, |all| {
            if let Some(e) = all.labelled(&label).and_then(|m| m.ends.as_mut()) {
                e.note = note.clone().map(|why| Note {
                    at: Utc::now(),
                    why,
                });
            }
        })?;
        rows.push(json!({ "name": name, "deleted": deleted, "note": note }));
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    if rows.is_empty() {
        say!("No machine is due.");
    }
    for r in &rows {
        let name = r["name"].as_str().unwrap_or_default();
        let note = r["note"].as_str();
        match (r["deleted"] == true, note) {
            (true, None) => say!("{name} is deleted."),
            (true, Some(n)) => say!("{name} is deleted. {n}"),
            (false, n) => say!(
                "{name} is kept, and still costs money: {}.",
                n.unwrap_or("not known why")
            ),
        }
    }
    Ok(())
}

enum Outcome {
    /// Deleted, with what is left for the user to do.
    Deleted(Option<String>),
    Kept(String),
    /// The user moved the time or deleted it meanwhile.
    Changed,
}

async fn end(home: &Path, label: &str) -> Result<Outcome> {
    // Read again each time: the user may have changed their mind while
    // another machine, or this one, was looked at.
    let still_due = || -> Result<Option<Machine>> {
        Ok(Machines::load(home)?
            .machines
            .into_iter()
            .find(|m| m.label == label && m.due(Utc::now())))
    };
    let Some(m) = still_due()? else {
        return Ok(Outcome::Changed);
    };
    if !m.ends.as_ref().is_some_and(|e| e.anyway) {
        match unfinished(home, &m).await {
            Ok(v) if v.is_empty() => {}
            Ok(v) => return Ok(Outcome::Kept(v.join("; "))),
            Err(e) => {
                return Ok(Outcome::Kept(format!(
                    "it could not be checked for unfinished work ({e:#})"
                )));
            }
        }
    }
    match still_due()? {
        Some(m) => Ok(Outcome::Deleted(remove(home, &m).await?)),
        None => Ok(Outcome::Changed),
    }
}

/// Deletes `m` at its provider and forgets what led to it here. Returns
/// what is left for the user to do.
pub async fn remove(home: &Path, m: &Machine) -> Result<Option<String>> {
    account(m.offer.provider)?.delete(m).await?;
    let now = Utc::now();
    Machines::update(home, |all| {
        if let Some(r) = all.labelled(&m.label) {
            r.deleted_at = Some(now);
        }
    })?;
    Hosts::update(home, |h| h.remove(&m.name))?;
    Keys::of(home, &m.name)?.remove()?;
    let mut left = Vec::new();
    for (state, name) in host_cmd::projects_on(home, &m.name)? {
        let repo = director_core::home::projects(home)
            .into_iter()
            .find(|p| p.state_dir == state)
            .map(|p| p.repo);
        // The disk is gone, and the token on it with the disk; it is
        // still better not to leave one that works.
        let revoked = match repo {
            Some(r) => cloud_cmd::revoke_handover(&r, Some(state.clone()), &m.name).await,
            None => Ok(Revoked::No("its folder is not here any more".into())),
        };
        let why = match revoked {
            Ok(Revoked::Yes | Revoked::NoRelay) => None,
            Ok(Revoked::No(why)) => Some(why),
            Err(e) => Some(format!("{e:#}")),
        };
        if let Some(why) = why {
            left.push(format!(
                "Its relay token for {name} still works ({why}); revoke it with `director cloud \
                 unpair {}`.",
                m.name
            ));
        }
        host_cmd::forget_deployment(&state, &m.name)?;
    }
    Ok((!left.is_empty()).then(|| left.join(" ")))
}

/// What would be lost if `m` were deleted now. An error when that cannot
/// be known.
async fn unfinished(home: &Path, m: &Machine) -> Result<Vec<String>> {
    let Some(h) = its_host(home, m)? else {
        // `create` takes minutes, and it may still be at it.
        return Ok(
            if Utc::now() - m.requested_at < chrono::Duration::hours(1) {
                vec!["it is still being set up".into()]
            } else {
                Vec::new()
            },
        );
    };
    let mut out = h.going_on().await?;
    for (state, name) in host_cmd::projects_on(home, &m.name)? {
        for d in host_cmd::deployments(&state)? {
            if d.host == m.name {
                out.extend(only_there(&h, &d, &name).await?);
            }
        }
    }
    Ok(out)
}

/// The machine by the address and keys it was created with. The list of
/// hosts may say something else by now, and looking at another machine
/// would say nothing about this one. `None` when it was never set up, so
/// nobody has worked on it.
fn its_host(home: &Path, m: &Machine) -> Result<Option<Host>> {
    let keys = Keys::of(home, &m.name)?;
    let Some(address) = &m.address else {
        return Ok(None);
    };
    if !keys.set_up() {
        return Ok(None);
    }
    Ok(Some(keys.host(&m.name, USER, address)?))
}

/// What the project's copy on the machine has and the cloud does not.
async fn only_there(h: &Host, d: &Deployed, name: &str) -> Result<Vec<String>> {
    let args = ["cloud", "status", "--repo", &d.dir, "--json"];
    let out = h
        .director(&d.id, &args, b"", Duration::from_secs(120))
        .await?;
    if out.code != 0 {
        bail!("{name} there: {}", out.stderr.trim());
    }
    let v: Value = serde_json::from_slice(&out.stdout)
        .with_context(|| format!("{name} there answered something unexpected"))?;
    let mut lost = Vec::new();
    // A number that is missing is not a zero.
    match v["unsaved_changes"].as_u64() {
        Some(0) => {}
        Some(n) => lost.push(format!("{name} has {n} changed file(s) only there")),
        None => bail!("{name} there does not say what changed"),
    }
    if !matches!(v["relation"].as_str(), Some("in sync" | "behind")) {
        lost.push(format!(
            "{name} has versions there that are not in the cloud"
        ));
    }
    Ok(lost)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_strictly() {
        let now: DateTime<Utc> = "2026-12-16T12:00:00Z".parse().expect("time");
        let want = |t: &str| t.parse::<DateTime<Utc>>().expect("time");
        for (t, at) in [
            ("90m", "2026-12-16T13:30:00Z"),
            (" 8h ", "2026-12-16T20:00:00Z"),
            ("3d", "2026-12-19T12:00:00Z"),
        ] {
            assert_eq!(after(t, now).expect(t), want(at));
        }
        for bad in [
            "",
            "8",
            "h",
            "0h",
            "-1h",
            "8 hours",
            "1.5h",
            "9é",
            "9999999999999d",
        ] {
            assert!(after(bad, now).is_err(), "{bad:?}");
        }
        assert_eq!(
            at("2026-12-17T22:00:00+01:00").expect("time"),
            want("2026-12-17T21:00:00Z")
        );
        let local = at("2026-12-17 22:00").expect("time");
        assert_eq!(shown(local), "2026-12-17 22:00");
        assert_eq!(at("2026-12-17T22:00").expect("time"), local);
        for bad in ["", "22:00", "2026-12-17", "2026-13-17 22:00", "tomorrow"] {
            assert!(at(bad).is_err(), "{bad:?}");
        }
    }
}
