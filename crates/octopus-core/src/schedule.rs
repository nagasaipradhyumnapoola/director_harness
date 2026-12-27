//! When an automation runs (parity row O-G03): a five-field cron line, an
//! iCalendar recurrence rule, one time, or only when its webhook is called.
//!
//! Every kind answers one question, which times one calendar day holds, in
//! the schedule's own timezone. A time that daylight saving skips runs as
//! much later as the clock jumped; one that comes twice runs once, the
//! first time.

use chrono::{DateTime, Utc};
use jiff::civil::{Date, DateTime as Civil, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

/// How far back a schedule is searched for its latest window.
const LOOK_BACK_DAYS: i64 = 400;
/// How far ahead its next one is searched for: over a leap day.
const LOOK_AHEAD_DAYS: i64 = 366 * 5;
/// The most times a rule with `COUNT` may have.
const MOST_COUNTED: u32 = 10_000;

/// Written as the schedule of an automation that only its webhook starts.
pub const WEBHOOK: &str = "webhook";

/// A five-field cron schedule: minute, hour, day of month, month, day of
/// week (0 or 7 is Sunday). Each field takes `*`, numbers, `a-b` ranges,
/// lists and `/step`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minute: u64,
    hour: u32,
    dom: u32,
    month: u16,
    dow: u8,
    dom_any: bool,
    dow_any: bool,
}

fn field(text: &str, lo: u32, hi: u32, what: &str) -> Result<(u64, bool), String> {
    let mut bits = 0u64;
    let any = text == "*";
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (
                r,
                s.parse::<u32>()
                    .map_err(|_| format!("{what}: bad step in {part:?}"))?,
            ),
            None => (part, 1),
        };
        if step == 0 {
            return Err(format!("{what}: a step of 0"));
        }
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            let a = a.parse::<u32>().map_err(|_| format!("{what}: {part:?}"))?;
            let b = b.parse::<u32>().map_err(|_| format!("{what}: {part:?}"))?;
            (a, b)
        } else {
            let a = range
                .parse::<u32>()
                .map_err(|_| format!("{what}: {part:?}"))?;
            // `5/15` means from 5 to the end, every 15.
            (a, if part.contains('/') { hi } else { a })
        };
        if a < lo || b > hi || a > b {
            return Err(format!("{what}: {part:?} is outside {lo}-{hi}"));
        }
        let mut v = a;
        while v <= b {
            bits |= 1 << v;
            v = v.saturating_add(step);
        }
    }
    Ok((bits, any))
}

fn time(hour: i8, minute: i8) -> Option<Time> {
    Time::new(hour, minute, 0, 0).ok()
}

impl Cron {
    pub fn parse(line: &str) -> Result<Self, String> {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() != 5 {
            return Err(format!(
                "{line:?}: a schedule is five cron fields (minute hour day-of-month month \
                 day-of-week), `RRULE:...`, `at 2026-12-24 09:00`, `{WEBHOOK}`, \
                 `mail: is:unread` or `event: 10`"
            ));
        }
        let (minute, _) = field(f[0], 0, 59, "minute")?;
        let (hour, _) = field(f[1], 0, 23, "hour")?;
        let (dom, dom_any) = field(f[2], 1, 31, "day of month")?;
        let (month, _) = field(f[3], 1, 12, "month")?;
        let (mut dow, dow_any) = field(f[4], 0, 7, "day of week")?;
        if dow & (1 << 7) != 0 {
            dow |= 1;
        }
        Ok(Self {
            minute,
            hour: hour as u32,
            dom: dom as u32,
            month: month as u16,
            dow: (dow & 0x7f) as u8,
            dom_any,
            dow_any,
        })
    }

    fn on(&self, d: Date) -> Vec<Time> {
        let day_dom = self.dom & (1 << d.day()) != 0;
        let day_dow = self.dow & (1 << d.weekday().to_sunday_zero_offset()) != 0;
        // As cron does: when both days are given, either one will do.
        let day = match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (false, true) => day_dom,
            (true, false) => day_dow,
            (false, false) => day_dom || day_dow,
        };
        if !day || self.month & (1 << d.month()) == 0 {
            return Vec::new();
        }
        (0..24)
            .filter(|h| self.hour & (1 << h) != 0)
            .flat_map(|h| {
                (0..60)
                    .filter(|m| self.minute & (1 << m) != 0)
                    .filter_map(move |m| time(h, m))
            })
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Freq {
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// The part of RFC 5545's recurrence rules that names minutes to days:
/// `FREQ` from `HOURLY` to `YEARLY` with `INTERVAL`, `COUNT`, `UNTIL`,
/// `BYMONTH`, `BYMONTHDAY`, `BYDAY` (with `1MO` or `-1FR`), `BYHOUR` and
/// `BYMINUTE`. Anything else is refused, never ignored: a rule that means
/// something other than it says is worse than none.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    start: Civil,
    freq: Freq,
    interval: i32,
    count: Option<u32>,
    until: Option<Civil>,
    months: Vec<i8>,
    month_days: Vec<i8>,
    /// Which one of the month (0 is every one), and the weekday.
    days: Vec<(i8, Weekday)>,
    hours: Vec<i8>,
    minutes: Vec<i8>,
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "MO" => Weekday::Monday,
        "TU" => Weekday::Tuesday,
        "WE" => Weekday::Wednesday,
        "TH" => Weekday::Thursday,
        "FR" => Weekday::Friday,
        "SA" => Weekday::Saturday,
        "SU" => Weekday::Sunday,
        _ => return None,
    })
}

fn numbers(key: &str, v: &str, lo: i8, hi: i8, negative: bool) -> Result<Vec<i8>, String> {
    let mut out = Vec::new();
    for p in v.split(',') {
        let n: i8 = p.trim().parse().map_err(|_| format!("{key}: {p:?}"))?;
        if !(lo..=hi).contains(&n) && !(negative && (-hi..=-lo).contains(&n)) {
            return Err(format!("{key}: {n} is outside {lo}-{hi}"));
        }
        out.push(n);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

/// `20261224T090000`, with `Z` for UTC, or a day alone.
fn stamp(s: &str, tz: &TimeZone) -> Result<Civil, String> {
    let bad = || format!("{s:?} is not a time such as 20261224T090000");
    let (body, utc) = s.strip_suffix('Z').map_or((s, false), |b| (b, true));
    let (d, t) = body.split_once('T').unwrap_or((body, ""));
    if !(d.len() == 8 && (t.is_empty() || t.len() == 6))
        || !d.bytes().chain(t.bytes()).all(|c| c.is_ascii_digit())
    {
        return Err(bad());
    }
    let two = |s: &str, a: usize| s.get(a..a + 2).and_then(|n| n.parse::<i8>().ok());
    let date = d
        .get(..4)
        .and_then(|y| y.parse::<i16>().ok())
        .zip(two(d, 4))
        .zip(two(d, 6))
        .and_then(|((y, m), day)| Date::new(y, m, day).ok())
        .ok_or_else(bad)?;
    let time = if t.is_empty() {
        Time::midnight()
    } else {
        two(t, 0)
            .zip(two(t, 2))
            .zip(two(t, 4))
            .and_then(|((h, m), s)| Time::new(h, m, s, 0).ok())
            .ok_or_else(bad)?
    };
    let c = date.to_datetime(time);
    if utc {
        let z = c
            .to_zoned_datetime(TimeZone::UTC)
            .map_err(|e| e.to_string())?;
        Ok(z.with_time_zone(tz.clone()).datetime())
    } else {
        Ok(c)
    }
}

fn months_since(a: Date, b: Date) -> i32 {
    (i32::from(b.year()) - i32::from(a.year())) * 12 + i32::from(b.month()) - i32::from(a.month())
}

fn days_since(a: Date, b: Date) -> i32 {
    a.until(b).map_or(0, |s| s.get_days())
}

/// The Monday of a day's week.
fn monday(d: Date) -> Date {
    d.checked_sub(i64::from(d.weekday().to_monday_zero_offset()).days())
        .unwrap_or(d)
}

impl Rule {
    /// `text` is `RRULE:FREQ=...`, optionally after a `DTSTART:` line;
    /// without one the rule starts at `start`. Its seconds are dropped: a
    /// rule names minutes.
    fn parse(text: &str, tz: &TimeZone, start: Civil) -> Result<Self, String> {
        let mut start = start;
        let mut rule = None;
        for line in text.split_whitespace() {
            let up = line.to_ascii_uppercase();
            if let Some(r) = up.strip_prefix("RRULE:") {
                if rule.replace(r.to_owned()).is_some() {
                    return Err("give one RRULE".into());
                }
            } else if let Some(s) = up.strip_prefix("DTSTART:") {
                start = stamp(s, tz)?;
            } else if up.starts_with("DTSTART;") {
                return Err("give DTSTART without a TZID, and the timezone by itself".into());
            } else {
                return Err(format!("{line:?} is not DTSTART or RRULE"));
            }
        }
        let rule = rule.ok_or("there is no RRULE")?;
        let start = start
            .date()
            .to_datetime(time(start.hour(), start.minute()).unwrap_or(Time::midnight()));
        let mut r = Self {
            start,
            freq: Freq::Daily,
            interval: 1,
            count: None,
            until: None,
            months: Vec::new(),
            month_days: Vec::new(),
            days: Vec::new(),
            hours: Vec::new(),
            minutes: Vec::new(),
        };
        let mut freq = None;
        for part in rule.trim_end_matches(';').split(';') {
            let (k, v) = part
                .split_once('=')
                .ok_or_else(|| format!("{part:?} is not NAME=value"))?;
            match k {
                "FREQ" => {
                    freq = Some(match v {
                        "HOURLY" => Freq::Hourly,
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        "YEARLY" => Freq::Yearly,
                        _ => {
                            return Err(format!(
                                "FREQ={v}: HOURLY, DAILY, WEEKLY, MONTHLY or YEARLY; for every \
                                 few minutes write cron, such as */10 * * * *"
                            ));
                        }
                    });
                }
                "INTERVAL" => {
                    r.interval = v
                        .parse()
                        .ok()
                        .filter(|n| (1..=1000).contains(n))
                        .ok_or_else(|| format!("INTERVAL={v}: 1 to 1000"))?;
                }
                "COUNT" => {
                    r.count = Some(
                        v.parse()
                            .ok()
                            .filter(|n| (1..=MOST_COUNTED).contains(n))
                            .ok_or_else(|| format!("COUNT={v}: 1 to {MOST_COUNTED}"))?,
                    );
                }
                "UNTIL" => {
                    let u = stamp(v, tz)?;
                    r.until = Some(if v.contains('T') {
                        u
                    } else {
                        u.date().to_datetime(Time::MAX)
                    });
                }
                "BYMONTH" => r.months = numbers(k, v, 1, 12, false)?,
                "BYMONTHDAY" => r.month_days = numbers(k, v, 1, 31, true)?,
                "BYHOUR" => r.hours = numbers(k, v, 0, 23, false)?,
                "BYMINUTE" => r.minutes = numbers(k, v, 0, 59, false)?,
                "BYDAY" => {
                    for d in v.split(',') {
                        let bad = || format!("BYDAY: {d:?}");
                        let (n, day) = d
                            .len()
                            .checked_sub(2)
                            .and_then(|at| d.split_at_checked(at))
                            .ok_or_else(bad)?;
                        let nth: i8 = if n.is_empty() {
                            0
                        } else {
                            n.parse()
                                .ok()
                                .filter(|n| *n != 0 && (-5..=5).contains(n))
                                .ok_or_else(bad)?
                        };
                        r.days.push((nth, weekday(day).ok_or_else(bad)?));
                    }
                }
                // Weeks start on Monday here, which is also the default.
                "WKST" if v == "MO" => {}
                _ => return Err(format!("{k}={v} is not supported")),
            }
        }
        r.freq = freq.ok_or("the rule has no FREQ")?;
        if r.count.is_some() && r.until.is_some() {
            return Err("give COUNT or UNTIL, not both".into());
        }
        if r.days.iter().any(|(n, _)| *n != 0) && r.freq != Freq::Monthly {
            return Err("a numbered BYDAY such as 1MO needs FREQ=MONTHLY".into());
        }
        if !r.month_days.is_empty() && r.freq == Freq::Weekly {
            return Err("BYMONTHDAY has no meaning with FREQ=WEEKLY".into());
        }
        if r.minutes.is_empty() {
            r.minutes = vec![start.minute()];
        }
        if r.hours.is_empty() && r.freq != Freq::Hourly {
            r.hours = vec![start.hour()];
        }
        Ok(r)
    }

    fn day(&self, d: Date) -> bool {
        let s = self.start.date();
        if d < s || (!self.months.is_empty() && !self.months.contains(&d.month())) {
            return false;
        }
        let last = d.days_in_month();
        let month_day = |n: &i8| *n == d.day() || (*n < 0 && last + *n + 1 == d.day());
        let named = |(nth, w): &(i8, Weekday)| {
            *w == d.weekday()
                && match *nth {
                    0 => true,
                    n if n > 0 => (d.day() - 1) / 7 + 1 == n,
                    n => (last - d.day()) / 7 + 1 == -n,
                }
        };
        let by_day = self.days.is_empty() || self.days.iter().any(named);
        let by_month_day = self.month_days.is_empty() || self.month_days.iter().any(month_day);
        let every = |n: i32| n % self.interval == 0;
        match self.freq {
            Freq::Hourly => by_day && by_month_day,
            Freq::Daily => every(days_since(s, d)) && by_day && by_month_day,
            Freq::Weekly => {
                every(days_since(monday(s), monday(d)) / 7)
                    && by_day
                    && (!self.days.is_empty() || d.weekday() == s.weekday())
            }
            Freq::Monthly | Freq::Yearly => {
                let period = if self.freq == Freq::Monthly {
                    every(months_since(s, d))
                } else {
                    every(i32::from(d.year()) - i32::from(s.year()))
                        && (!self.months.is_empty() || d.month() == s.month())
                };
                let day_given = !self.days.is_empty() || !self.month_days.is_empty();
                period && by_day && by_month_day && (day_given || d.day() == s.day())
            }
        }
    }

    /// The day's times, before `COUNT`.
    fn uncounted(&self, d: Date) -> Vec<Time> {
        if !self.day(d) {
            return Vec::new();
        }
        let first = days_since(self.start.date(), d) * 24 - i32::from(self.start.hour());
        let hours: Vec<i8> = if self.freq == Freq::Hourly {
            (0..24)
                .filter(|h| self.hours.is_empty() || self.hours.contains(h))
                .filter(|h| (first + i32::from(*h)) % self.interval == 0)
                .collect()
        } else {
            self.hours.clone()
        };
        hours
            .iter()
            .flat_map(|h| self.minutes.iter().filter_map(|m| time(*h, *m)))
            .filter(|t| {
                let at = d.to_datetime(*t);
                at >= self.start && self.until.is_none_or(|u| at <= u)
            })
            .collect()
    }

    fn on(&self, d: Date) -> Vec<Time> {
        let mut times = self.uncounted(d);
        let (Some(most), false) = (self.count, times.is_empty()) else {
            return times;
        };
        let mut left = most as usize;
        let mut day = self.start.date();
        while day < d && left > 0 {
            left = left.saturating_sub(self.uncounted(day).len());
            let Ok(next) = day.tomorrow() else { break };
            day = next;
        }
        times.truncate(left);
        times
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind {
    Cron(Cron),
    Rule(Rule),
    Once(Civil),
    Webhook,
    Mail(String),
    Event(u16),
}

/// What an automation waits for in its owner's Google account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watch<'a> {
    /// New mail that this finds, as one would type it in Gmail. Empty for
    /// the inbox.
    Mail(&'a str),
    /// An event that starts within so many minutes.
    Event(u16),
}

/// A search has one line, and no parenthesis that could end the one it is
/// put into.
pub fn check_search(s: &str) -> Result<(), String> {
    let mut open = 0i32;
    for c in s.chars() {
        open += match c {
            '(' => 1,
            ')' => -1,
            _ => 0,
        };
        if open < 0 || c.is_control() {
            break;
        }
    }
    if open != 0 || s.len() > 500 || s.chars().any(char::is_control) {
        return Err(format!("{s:?} is not a search for mail such as is:unread"));
    }
    Ok(())
}

/// `mail`, `mail: is:unread`, `event` or `event: 15`.
fn watched(text: &str) -> Option<Result<Kind, String>> {
    let (what, rest) = text.split_once(':').unwrap_or((text, ""));
    let rest = rest.trim();
    match what.trim().to_ascii_lowercase().as_str() {
        "mail" => Some(check_search(rest).map(|()| Kind::Mail(rest.to_owned()))),
        "event" if rest.is_empty() => Some(Ok(Kind::Event(10))),
        "event" => Some(
            rest.parse()
                .ok()
                .filter(|n| (1..=1440).contains(n))
                .map(Kind::Event)
                .ok_or_else(|| format!("{rest:?} is not the minutes before an event, 1 to 1440")),
        ),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Schedule {
    kind: Kind,
    tz: TimeZone,
}

fn to_jiff(t: DateTime<Utc>) -> Timestamp {
    Timestamp::from_second(t.timestamp()).unwrap_or(Timestamp::UNIX_EPOCH)
}

/// `t` as a clock in `tz` shows it, with the zone's name.
pub fn local(t: DateTime<Utc>, tz: Option<&str>) -> String {
    let zone = timezone(tz).unwrap_or(TimeZone::UTC);
    let there = to_jiff(t).to_zoned_datetime(zone.clone());
    let name = zone.iana_name().unwrap_or("this computer's time");
    format!("{} ({name})", there.strftime("%Y-%m-%d %H:%M"))
}

/// `tz` is an IANA name such as `Europe/Paris`; the computer's own zone
/// without one.
pub fn timezone(tz: Option<&str>) -> Result<TimeZone, String> {
    match tz.map(str::trim).filter(|t| !t.is_empty()) {
        None => Ok(TimeZone::system()),
        Some(n) => TimeZone::get(n)
            .map_err(|_| format!("{n:?} is not a timezone such as Europe/Paris or UTC")),
    }
}

impl Schedule {
    /// `anchor` is when a rule without its own start begins: when the
    /// automation was made.
    pub fn parse(text: &str, tz: Option<&str>, anchor: DateTime<Utc>) -> Result<Self, String> {
        let tz = timezone(tz)?;
        let text = text.trim();
        let low = text.to_ascii_lowercase();
        let kind = if low == WEBHOOK {
            Kind::Webhook
        } else if let Some(k) = watched(text) {
            k?
        } else if let Some(at) = low.strip_prefix("at ") {
            let at = at.trim().replace(' ', "T").to_ascii_uppercase();
            Kind::Once(
                at.parse()
                    .map_err(|_| format!("{at:?} is not a time such as 2026-12-24 09:00"))?,
            )
        } else if low.contains("rrule:") {
            let start = to_jiff(anchor).to_zoned_datetime(tz.clone()).datetime();
            Kind::Rule(Rule::parse(text, &tz, start)?)
        } else {
            Kind::Cron(Cron::parse(text)?)
        };
        Ok(Self { kind, tz })
    }

    pub fn is_webhook(&self) -> bool {
        self.kind == Kind::Webhook
    }

    pub fn watches(&self) -> Option<Watch<'_>> {
        match &self.kind {
            Kind::Mail(s) => Some(Watch::Mail(s)),
            Kind::Event(n) => Some(Watch::Event(*n)),
            _ => None,
        }
    }

    /// It comes at times that are known, and not when something happens.
    fn is_timed(&self) -> bool {
        !self.is_webhook() && self.watches().is_none()
    }

    /// The times on one day, in order.
    fn on(&self, d: Date) -> Vec<DateTime<Utc>> {
        let times = match &self.kind {
            Kind::Cron(c) => c.on(d),
            Kind::Rule(r) => r.on(d),
            Kind::Once(c) if c.date() == d => vec![c.time()],
            Kind::Once(_) | Kind::Webhook | Kind::Mail(_) | Kind::Event(_) => Vec::new(),
        };
        let mut out: Vec<_> = times
            .into_iter()
            .filter_map(|t| {
                let z = d.to_datetime(t).to_zoned_datetime(self.tz.clone()).ok()?;
                DateTime::from_timestamp(z.timestamp().as_second(), 0)
            })
            .collect();
        // A time the clock skipped lands on a later one, maybe one that is
        // there already.
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The latest time in `(after, until]`.
    pub fn latest(&self, after: DateTime<Utc>, until: DateTime<Utc>) -> Option<DateTime<Utc>> {
        if after >= until || !self.is_timed() {
            return None;
        }
        let mut d = to_jiff(until).to_zoned_datetime(self.tz.clone()).date();
        let first = to_jiff(after).to_zoned_datetime(self.tz.clone()).date();
        for _ in 0..=LOOK_BACK_DAYS {
            if let Some(t) = self.on(d).into_iter().rev().find(|t| *t <= until) {
                return (t > after).then_some(t);
            }
            if d <= first {
                break;
            }
            d = d.yesterday().ok()?;
        }
        None
    }

    /// The next time after `from`.
    pub fn next(&self, from: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let after = |d: Date| self.on(d).into_iter().find(|t| *t > from);
        match &self.kind {
            Kind::Webhook | Kind::Mail(_) | Kind::Event(_) => return None,
            Kind::Once(c) => return after(c.date()),
            Kind::Cron(_) | Kind::Rule(_) => {}
        }
        let mut d = to_jiff(from).to_zoned_datetime(self.tz.clone()).date();
        for _ in 0..=LOOK_AHEAD_DAYS {
            if let Some(t) = after(d) {
                return Some(t);
            }
            d = d.tomorrow().ok()?;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(s: &str) -> DateTime<Utc> {
        chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
            .expect("time")
            .and_utc()
    }

    fn sched(text: &str, tz: &str) -> Schedule {
        Schedule::parse(text, Some(tz), utc("2026-12-01 09:30")).expect(text)
    }

    /// The first `n` times after `from`, in UTC.
    fn times(s: &Schedule, from: &str, n: usize) -> Vec<String> {
        let mut at = utc(from);
        let mut out = Vec::new();
        while out.len() < n {
            let Some(t) = s.next(at) else { break };
            out.push(t.format("%Y-%m-%d %H:%M").to_string());
            at = t;
        }
        out
    }

    #[test]
    fn mail_and_events_come_when_they_come() {
        let s = sched("Mail: from:Ann (is:unread OR has:attachment)", "UTC");
        assert_eq!(
            s.watches(),
            Some(Watch::Mail("from:Ann (is:unread OR has:attachment)"))
        );
        assert_eq!(s.next(utc("2026-12-01 09:30")), None);
        assert_eq!(
            s.latest(utc("2026-12-01 09:30"), utc("2026-12-09 09:30")),
            None
        );
        assert_eq!(sched("mail", "UTC").watches(), Some(Watch::Mail("")));
        assert_eq!(sched("event", "UTC").watches(), Some(Watch::Event(10)));
        assert_eq!(sched("event: 30", "UTC").watches(), Some(Watch::Event(30)));
        assert_eq!(sched("webhook", "UTC").watches(), None);
        for bad in [
            "event: 0",
            "event: soon",
            "mail: a) OR (b",
            "mail: (a",
            "mails",
        ] {
            assert!(
                Schedule::parse(bad, None, utc("2026-12-01 00:00")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn cron_lines_mean_what_cron_means() {
        assert_eq!(
            times(&sched("30 9 * * 1-5", "UTC"), "2026-12-18 09:30", 2),
            ["2026-12-21 09:30", "2026-12-22 09:30"],
            "Friday, then Monday"
        );
        assert_eq!(
            times(&sched("*/15 * * * *", "UTC"), "2026-12-21 10:45", 1),
            ["2026-12-21 11:00"]
        );
        assert_eq!(
            times(&sched("0 0 * * 7", "UTC"), "2026-12-19 10:00", 1),
            ["2026-12-20 00:00"],
            "7 is Sunday too"
        );
        assert_eq!(
            times(&sched("0 0 29 2 *", "UTC"), "2026-12-01 00:00", 1),
            ["2028-02-29 00:00"]
        );
        for bad in [
            "* * * *",
            "60 * * * *",
            "* * 0 * *",
            "*/0 * * * *",
            "a * * * *",
            "5-1 * * * *",
        ] {
            assert!(
                Schedule::parse(bad, None, utc("2026-12-01 00:00")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn rules_repeat_as_rfc_5545_says() {
        // Every other week on Monday and Friday, from Tuesday 1 December.
        let s = sched(
            "RRULE:FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,FR;BYHOUR=8;BYMINUTE=0",
            "UTC",
        );
        assert_eq!(
            times(&s, "2026-12-01 09:30", 4),
            [
                "2026-12-04 08:00",
                "2026-12-14 08:00",
                "2026-12-18 08:00",
                "2026-12-28 08:00"
            ]
        );
        // The last Friday of the month, and the last day of the month.
        assert_eq!(
            times(
                &sched("RRULE:FREQ=MONTHLY;BYDAY=-1FR", "UTC"),
                "2026-12-01 09:30",
                2
            ),
            ["2026-12-25 09:30", "2027-01-29 09:30"]
        );
        assert_eq!(
            times(
                &sched("RRULE:FREQ=MONTHLY;BYMONTHDAY=-1", "UTC"),
                "2026-12-01 09:30",
                3
            ),
            ["2026-12-31 09:30", "2027-01-31 09:30", "2027-02-28 09:30"]
        );
        // The start counts, and then it ends.
        let s = sched("DTSTART:20261224T090000\nRRULE:FREQ=DAILY;COUNT=2", "UTC");
        assert_eq!(
            times(&s, "2026-12-01 00:00", 9),
            ["2026-12-24 09:00", "2026-12-25 09:00"]
        );
        let s = sched(
            "RRULE:FREQ=HOURLY;INTERVAL=10;UNTIL=20261202T120000Z",
            "UTC",
        );
        assert_eq!(
            times(&s, "2026-12-01 09:29", 9),
            ["2026-12-01 09:30", "2026-12-01 19:30", "2026-12-02 05:30"]
        );
        for bad in [
            "RRULE:INTERVAL=2",
            "RRULE:FREQ=MINUTELY",
            "RRULE:FREQ=DAILY;BYSETPOS=1",
            "RRULE:FREQ=DAILY;COUNT=2;UNTIL=20270101",
            "RRULE:FREQ=WEEKLY;BYDAY=1MO",
            "RRULE:FREQ=MONTHLY;BYDAY=\u{e9}",
            "RRULE:FREQ=MONTHLY;BYMONTHDAY=0",
            "DTSTART:20261332T000000\nRRULE:FREQ=DAILY",
        ] {
            assert!(
                Schedule::parse(bad, None, utc("2026-12-01 00:00")).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn times_follow_the_zone_through_daylight_saving() {
        // 02:30 does not exist in New York on 14 March 2027: it runs at
        // 03:30, which is 07:30 UTC. In November 01:30 comes twice: once.
        let s = sched("30 2 * * *", "America/New_York");
        assert_eq!(
            times(&s, "2027-03-13 08:00", 2),
            ["2027-03-14 07:30", "2027-03-15 06:30"]
        );
        let s = sched("30 1 * * *", "America/New_York");
        assert_eq!(
            times(&s, "2027-11-06 12:00", 2),
            ["2027-11-07 05:30", "2027-11-08 06:30"]
        );
        assert!(Schedule::parse("0 0 * * *", Some("Mars/Base"), utc("2026-12-01 00:00")).is_err());
    }

    #[test]
    fn one_time_comes_once_and_a_webhook_never() {
        let s = sched("at 2026-12-24 09:00", "Asia/Kolkata");
        assert_eq!(times(&s, "2026-12-01 00:00", 3), ["2026-12-24 03:30"]);
        assert_eq!(
            s.latest(utc("2026-12-20 00:00"), utc("2026-12-26 00:00")),
            Some(utc("2026-12-24 03:30"))
        );
        assert_eq!(
            s.latest(utc("2026-12-24 03:30"), utc("2026-12-26 00:00")),
            None
        );
        let s = sched("webhook", "UTC");
        assert!(s.is_webhook() && s.next(utc("2026-12-01 00:00")).is_none());
    }
}
