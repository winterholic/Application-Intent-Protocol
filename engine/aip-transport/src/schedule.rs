//! Server-configured recurring schedules.
//!
//! A schedule names a durable job and a cron expression evaluated in an IANA time zone.
//! Firing is idempotent: each slot maps to one job key, so several instances and restarts
//! enqueue a slot at most once through the existing job idempotency ledger.

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, TimeZone, Utc};
use chrono_tz::Tz;
use std::collections::BTreeSet;

/// Maximum historical slots considered per configured schedule per sweep.
/// The default of one retains the previous coalescing policy exactly.
pub const MAX_CATCH_UP_LIMIT: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    InvalidCron,
    InvalidTimeZone,
    NoSlot,
}

/// One Gregorian cycle covers leap-century gaps and all weekday/date
/// combinations. This is for parsing and historical lookup, not each tick.
const MAX_LOOKBACK_DAYS: i64 = 146_097 + 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cron {
    minutes: [bool; 60],
    hours: [bool; 24],
    days: [bool; 32],
    months: [bool; 13],
    weekdays: [bool; 7],
    day_restricted: bool,
    weekday_restricted: bool,
    hour_restricted: bool,
    zone: Tz,
    catch_up_limit: usize,
}

fn field<const N: usize>(text: &str, min: u32, max: u32, names: &[&str]) -> Result<([bool; N], bool), Error> {
    let mut set = [false; N];
    let restricted = text != "*";
    for part in text.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((range, step)) => (range, step.parse::<u32>().map_err(|_| Error::InvalidCron)?),
            None => (part, 1),
        };
        if step == 0 {
            return Err(Error::InvalidCron);
        }
        let value = |token: &str| -> Result<u32, Error> {
            if let Some(index) = names.iter().position(|name| name.eq_ignore_ascii_case(token)) {
                return Ok(min + index as u32);
            }
            token.parse::<u32>().map_err(|_| Error::InvalidCron)
        };
        let (start, end) = if range == "*" {
            (min, max)
        } else if let Some((start, end)) = range.split_once('-') {
            (value(start)?, value(end)?)
        } else {
            let start = value(range)?;
            (start, if part.contains('/') { max } else { start })
        };
        // Cron allows 7 as Sunday; fold it onto 0 before range checks.
        let fold = |n: u32| if N == 7 && n == 7 { 0 } else { n };
        if start > end || start < min || end > max.max(if N == 7 { 7 } else { max }) {
            return Err(Error::InvalidCron);
        }
        let mut n = start;
        while n <= end {
            set[fold(n) as usize] = true;
            // A step near u32::MAX would wrap in release builds and select every value, or panic in debug builds.
            let Some(next) = n.checked_add(step) else { break };
            n = next;
        }
    }
    Ok((set, restricted))
}

impl Cron {
    /// Parses a five-field expression (`minute hour day month weekday`) or `@hourly`, `@daily`,
    /// `@weekly`, `@monthly`, `@yearly`. Lists, ranges, steps and English month/day names are supported.
    pub fn parse(expression: &str, zone: &str) -> Result<Self, Error> {
        let zone: Tz = zone.parse().map_err(|_| Error::InvalidTimeZone)?;
        let expanded = match expression.trim() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            "@yearly" | "@annually" => "0 0 1 1 *",
            other => other,
        };
        if expanded.len() > 200 {
            return Err(Error::InvalidCron);
        }
        let parts: Vec<&str> = expanded.split_whitespace().collect();
        let [minute, hour, day, month, weekday] = parts.as_slice() else { return Err(Error::InvalidCron) };
        const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
        const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
        let (minutes, _) = field::<60>(minute, 0, 59, &[])?;
        let (hours, hour_restricted) = field::<24>(hour, 0, 23, &[])?;
        let (days, _) = field::<32>(day, 1, 31, &[])?;
        // Vixie: a field that merely starts with `*` (`*/2`) still counts as starred for the day-or-weekday rule.
        let day_restricted = !day.starts_with('*');
        let (months, _) = field::<13>(month, 1, 12, &MONTHS)?;
        let (weekdays, _) = field::<7>(weekday, 0, 6, &DAYS)?;
        let weekday_restricted = !weekday.starts_with('*');
        let cron = Cron { minutes, hours, days, months, weekdays, day_restricted, weekday_restricted, hour_restricted, zone, catch_up_limit: 1 };
        cron.latest_at_or_before(Utc::now()).map(|_| cron).map_err(|_| Error::NoSlot)
    }

    /// Optional bounded replay of the most recent matching UTC slots. This
    /// does not change parsing or the default one-slot behavior.
    pub fn with_catch_up_limit(mut self, limit: usize) -> Result<Self, &'static str> {
        if !(1..=MAX_CATCH_UP_LIMIT).contains(&limit) {
            return Err("schedule catch_up_limit must be between 1 and 16");
        }
        self.catch_up_limit = limit;
        Ok(self)
    }

    pub fn catch_up_limit(&self) -> usize {
        self.catch_up_limit
    }

    fn date_matches(&self, date: NaiveDate) -> bool {
        if !self.months[date.month() as usize] {
            return false;
        }
        let day = self.days[date.day() as usize];
        let weekday = self.weekdays[date.weekday().num_days_from_sunday() as usize];
        // Vixie cron: only when neither day field starts with `*` may either one match; otherwise both must.
        if self.day_restricted && self.weekday_restricted {
            day || weekday
        } else {
            day && weekday
        }
    }

    /// The latest slot at or before `now`. Local times skipped by a DST gap do not fire. In a repeated
    /// hour, fixed-hour schedules fire once (first occurrence) and wildcard-hour schedules fire in both.
    pub fn latest_at_or_before(&self, now: DateTime<Utc>) -> Result<DateTime<Utc>, Error> {
        self.latest_with_lookback(now, MAX_LOOKBACK_DAYS)
    }

    /// The runtime only needs a recent slot inside its misfire window.
    /// Avoid a centuries-long search on every tick of a rare schedule.
    pub(crate) fn latest_with_lookback(&self, now: DateTime<Utc>, days: i64) -> Result<DateTime<Utc>, Error> {
        let local = now.with_timezone(&self.zone).naive_local();
        let mut latest: Option<DateTime<Utc>> = None;
        // A backward offset change can cross midnight. A slot on tomorrow's
        // local date may already have occurred (for example Goose Bay 2009).
        // Chrono fixed offsets are strictly less than 24 hours in magnitude.
        // Search that adjacent date too, but never admit a future UTC instant.
        for back in -1..days.clamp(1, MAX_LOOKBACK_DAYS) {
            let Some(date) = local.date().checked_sub_signed(Duration::days(back)) else {
                if back < 0 {
                    continue;
                }
                break;
            };
            // Earlier dates cannot improve a UTC result once even their
            // latest possible instant (local day end plus 24h) is older.
            // This keeps rare historical searches bounded without assuming
            // local date order is UTC order.
            let upper = date.and_hms_opt(23, 59, 0).and_then(|end| end.and_utc().checked_add_signed(Duration::days(1)));
            if let (Some(best), Some(upper)) = (latest, upper) {
                if upper <= best {
                    break;
                }
            }
            if !self.date_matches(date) {
                continue;
            }
            // During a fold, local clock order is not chronological order.
            // Compare UTC instants across candidate dates and both occurrences
            // where the existing wildcard-hour policy permits them.
            for hour in (0..24u32).rev().filter(|h| self.hours[*h as usize]) {
                for minute in (0..60u32).rev().filter(|m| self.minutes[*m as usize]) {
                    let Some(candidate) = date.and_hms_opt(hour, minute, 0) else { continue };
                    let instant = match self.zone.from_local_datetime(&candidate) {
                        LocalResult::Single(instant) => instant,
                        LocalResult::Ambiguous(_, second) if !self.hour_restricted && second.with_timezone(&Utc) <= now => second,
                        LocalResult::Ambiguous(first, _) => first,
                        LocalResult::None => continue,
                    };
                    let instant = instant.with_timezone(&Utc);
                    if instant <= now && latest.is_none_or(|previous| instant > previous) {
                        latest = Some(instant);
                    }
                }
            }
        }
        latest.ok_or(Error::NoSlot)
    }
    /// Up to the newest configured number of slots, oldest retained first.
    /// The default delegates to the old exact latest-slot operation. The
    /// opt-in path scans each relevant local minute once and keeps only the
    /// bounded best UTC instants; it never enumerates an unbounded backlog.
    pub(crate) fn recent_with_lookback(&self, now: DateTime<Utc>, days: i64) -> Vec<DateTime<Utc>> {
        if self.catch_up_limit == 1 {
            return self.latest_with_lookback(now, days).into_iter().collect();
        }
        let local = now.with_timezone(&self.zone).naive_local();
        let mut newest = BTreeSet::new();
        for back in -1..days.clamp(1, MAX_LOOKBACK_DAYS) {
            let Some(date) = local.date().checked_sub_signed(Duration::days(back)) else {
                if back < 0 {
                    continue;
                }
                break;
            };
            let upper = date.and_hms_opt(23, 59, 0).and_then(|end| end.and_utc().checked_add_signed(Duration::days(1)));
            if newest.len() == self.catch_up_limit {
                if let (Some(upper), Some(oldest)) = (upper, newest.first()) {
                    if upper <= *oldest {
                        break;
                    }
                }
            }
            if !self.date_matches(date) {
                continue;
            }
            for hour in (0..24u32).rev().filter(|h| self.hours[*h as usize]) {
                for minute in (0..60u32).rev().filter(|m| self.minutes[*m as usize]) {
                    let Some(candidate) = date.and_hms_opt(hour, minute, 0) else { continue };
                    let mut retain = |instant: DateTime<Tz>| {
                        let instant = instant.with_timezone(&Utc);
                        if instant <= now {
                            newest.insert(instant);
                            if newest.len() > self.catch_up_limit {
                                let _ = newest.pop_first();
                            }
                        }
                    };
                    // Identical fixed-hour and wildcard-hour DST distinction
                    // as latest_with_lookback, except retain both real UTC
                    // occurrences of wildcard matches when both are eligible.
                    match self.zone.from_local_datetime(&candidate) {
                        LocalResult::Single(instant) => retain(instant),
                        LocalResult::Ambiguous(first, second) => {
                            retain(first);
                            if !self.hour_restricted {
                                retain(second);
                            }
                        }
                        LocalResult::None => {}
                    }
                }
            }
        }
        newest.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).map(|t| t.with_timezone(&Utc)).expect("test instant")
    }

    #[test]
    fn a_huge_step_selects_only_its_start_value() {
        let cron = Cron::parse("59/4294967295 * * * *", "UTC").expect("cron");
        assert_eq!(cron.latest_at_or_before(at("2026-10-13T10:07:00Z")), Ok(at("2026-10-13T09:59:00Z")));
    }

    #[test]
    fn evaluates_fields_lists_steps_and_names() {
        let cron = Cron::parse("*/15 9-17 * * mon-fri", "UTC").expect("cron");
        assert_eq!(cron.latest_at_or_before(at("2026-10-13T10:07:00Z")), Ok(at("2026-10-13T10:00:00Z")));
        // Saturday falls back to Friday's last business slot.
        assert_eq!(cron.latest_at_or_before(at("2026-10-17T12:00:00Z")), Ok(at("2026-10-16T17:45:00Z")));
        let monthly = Cron::parse("@monthly", "UTC").expect("cron");
        assert_eq!(monthly.latest_at_or_before(at("2026-10-13T10:07:00Z")), Ok(at("2026-10-01T00:00:00Z")));
        let either = Cron::parse("0 0 1 * sun", "UTC").expect("cron");
        // 2026-10-11 is a Sunday; day-or-weekday semantics pick it over the 1st.
        assert_eq!(either.latest_at_or_before(at("2026-10-13T00:00:00Z")), Ok(at("2026-10-11T00:00:00Z")));
        let sunday_seven = Cron::parse("0 0 * * 7", "UTC").expect("cron");
        assert_eq!(sunday_seven.latest_at_or_before(at("2026-10-13T00:00:00Z")), Ok(at("2026-10-11T00:00:00Z")));
    }

    /// Vixie cron: a day-of-month or weekday field that starts with `*` (`*`, `*/2`) means "not restricted by this field alone",
    /// and then the two fields must both match. Only when neither starts with `*` does either one suffice.
    #[test]
    fn a_starred_step_in_a_day_field_makes_the_two_day_fields_both_apply() {
        // 2026-10-13 is a Tuesday. Mondays in October 2026 are the 5th, 12th, 19th, 26th; odd days of the month start at 1.
        let both = Cron::parse("0 0 */2 * mon", "UTC").expect("cron");
        // Monday AND an odd day: the 5th. The 13th is odd but a Tuesday, and the 12th is a Monday but even.
        assert_eq!(both.latest_at_or_before(at("2026-10-13T10:07:00Z")), Ok(at("2026-10-05T00:00:00Z")));
        let weekday_starred = Cron::parse("0 0 15 * */3", "UTC").expect("cron");
        // The 15th AND a weekday divisible by 3 (sun, wed, sat): 2026-10-15 is a Thursday, so no October slot matches;
        // the latest one is 2026-08-15 (a Saturday).
        assert_eq!(weekday_starred.latest_at_or_before(at("2026-10-31T00:00:00Z")), Ok(at("2026-08-15T00:00:00Z")));
        // Neither field starts with `*`: either may match (unchanged).
        let either = Cron::parse("0 0 1,15 * mon", "UTC").expect("cron");
        assert_eq!(either.latest_at_or_before(at("2026-10-13T10:07:00Z")), Ok(at("2026-10-12T00:00:00Z")));
    }

    #[test]
    fn uses_the_configured_zone_and_dst_rules() {
        let seoul = Cron::parse("0 3 * * *", "Asia/Seoul").expect("cron");
        assert_eq!(seoul.latest_at_or_before(at("2026-10-13T00:00:00Z")), Ok(at("2026-10-12T18:00:00Z")));
        // 2026-03-08 02:30 does not exist in New York; that day's slot is skipped.
        let gap = Cron::parse("30 2 * * *", "America/New_York").expect("cron");
        assert_eq!(gap.latest_at_or_before(at("2026-03-08T12:00:00Z")), Ok(at("2026-03-07T07:30:00Z")));
        // 2026-11-01 01:30 happens twice; only the first (EDT) occurrence fires.
        let repeat = Cron::parse("30 1 * * *", "America/New_York").expect("cron");
        assert_eq!(repeat.latest_at_or_before(at("2026-11-01T07:00:00Z")), Ok(at("2026-11-01T05:30:00Z")));
        // During the second 01:xx (EST), a wildcard-hour schedule keeps its cadence.
        let every = Cron::parse("*/5 * * * *", "America/New_York").expect("cron");
        assert_eq!(every.latest_at_or_before(at("2026-11-01T06:12:00Z")), Ok(at("2026-11-01T06:10:00Z")));
    }

    #[test]
    fn repeated_hour_selects_the_latest_utc_slot_not_the_latest_wall_clock() {
        let fixed = Cron::parse("50 1 * * *", "America/New_York").unwrap();
        assert_eq!(fixed.latest_at_or_before(at("2026-11-01T06:05:00Z")), Ok(at("2026-11-01T05:50:00Z")));
        let wildcard = Cron::parse("50 * * * *", "America/New_York").unwrap();
        assert_eq!(wildcard.latest_at_or_before(at("2026-11-01T06:05:00Z")), Ok(at("2026-11-01T05:50:00Z")));
        assert_eq!(wildcard.latest_at_or_before(at("2026-11-01T06:55:00Z")), Ok(at("2026-11-01T06:50:00Z")));
        let mixed = Cron::parse("5,50 * * * *", "America/New_York").unwrap();
        assert_eq!(mixed.latest_at_or_before(at("2026-11-01T06:06:00Z")), Ok(at("2026-11-01T06:05:00Z")));
    }

    #[test]
    fn repeated_hour_crossing_midnight_keeps_latest_utc_slot() {
        // 2009-11-01 00:01 daylight time moved back to October 31 23:01.
        // The November 1 midnight slot already occurred even though the
        // clock now displays October 31 again.
        let midnight = Cron::parse("0 0 * * *", "America/Goose_Bay").unwrap();
        assert_eq!(midnight.latest_with_lookback(at("2009-11-01T03:05:00Z"), 1), Ok(at("2009-11-01T03:00:00Z")));
        let hourly = Cron::parse("0,30 * * * *", "America/Goose_Bay").unwrap();
        assert_eq!(hourly.latest_with_lookback(at("2009-11-01T03:05:00Z"), 1), Ok(at("2009-11-01T03:00:00Z")));
        assert_eq!(hourly.latest_with_lookback(at("2009-11-01T03:35:00Z"), 1), Ok(at("2009-11-01T03:30:00Z")));
        // An adjacent date that has not actually occurred cannot fire early.
        assert_eq!(midnight.latest_at_or_before(at("2009-11-01T02:59:00Z")), Ok(at("2009-10-31T03:00:00Z")));
    }

    #[test]
    fn leap_century_gap_does_not_hide_a_valid_slot() {
        let cron = Cron::parse("0 0 29 feb *", "UTC").unwrap();
        let now = at("2103-03-01T00:00:00Z");
        assert_eq!(cron.latest_at_or_before(now), Ok(at("2096-02-29T00:00:00Z")));
        assert_eq!(cron.latest_with_lookback(now, 3), Err(Error::NoSlot));
        assert_eq!(cron.latest_at_or_before(at("2104-02-29T00:00:00Z")), Ok(at("2104-02-29T00:00:00Z")));
    }

    #[test]
    fn rejects_malformed_or_impossible_expressions() {
        for bad in ["", "* * * *", "61 * * * *", "*/0 * * * *", "5-1 * * * *", "0 0 * * mon,xyz", "0 0 30 2 *"] {
            assert!(Cron::parse(bad, "UTC").is_err(), "{bad}");
        }
        assert_eq!(Cron::parse("0 0 * * *", "Mars/Olympus"), Err(Error::InvalidTimeZone));
    }
    #[test]
    fn bounded_recent_slots_default_and_explicit_selection_are_utc_ordered() {
        let now = at("2026-10-13T10:07:12Z");
        let default = Cron::parse("* * * * *", "UTC").unwrap();
        assert_eq!(default.recent_with_lookback(now, 3), vec![default.latest_with_lookback(now, 3).unwrap()]);
        let explicit = default.clone().with_catch_up_limit(1).unwrap();
        assert_eq!(explicit, default);
        assert!(default.clone().with_catch_up_limit(0).is_err());
        assert!(default.clone().with_catch_up_limit(MAX_CATCH_UP_LIMIT + 1).is_err());
        let recent = default.clone().with_catch_up_limit(3).unwrap();
        assert_eq!(recent.recent_with_lookback(now, 3), vec![at("2026-10-13T10:05:00Z"), at("2026-10-13T10:06:00Z"), at("2026-10-13T10:07:00Z")]);
        let max = default.with_catch_up_limit(MAX_CATCH_UP_LIMIT).unwrap().recent_with_lookback(now, 3);
        assert_eq!(max.len(), MAX_CATCH_UP_LIMIT);
        assert_eq!(max.last(), Some(&at("2026-10-13T10:07:00Z")));
        assert!(max.windows(2).all(|w| w[1] - w[0] == Duration::minutes(1)));
    }

    #[test]
    fn bounded_recent_slots_keep_fold_gap_and_cross_midnight_policy() {
        let wildcard = Cron::parse("*/5 * * * *", "America/New_York").unwrap().with_catch_up_limit(4).unwrap();
        assert_eq!(
            wildcard.recent_with_lookback(at("2026-11-01T06:12:00Z"), 2),
            vec![at("2026-11-01T05:55:00Z"), at("2026-11-01T06:00:00Z"), at("2026-11-01T06:05:00Z"), at("2026-11-01T06:10:00Z")]
        );
        let fixed = Cron::parse("5,50 1 * * *", "America/New_York").unwrap().with_catch_up_limit(4).unwrap();
        assert_eq!(fixed.recent_with_lookback(at("2026-11-01T06:55:00Z"), 1), vec![at("2026-11-01T05:05:00Z"), at("2026-11-01T05:50:00Z")]);
        let gap = Cron::parse("0,30 2 * * *", "America/New_York").unwrap().with_catch_up_limit(2).unwrap();
        assert_eq!(gap.recent_with_lookback(at("2026-03-08T12:00:00Z"), 2), vec![at("2026-03-07T07:00:00Z"), at("2026-03-07T07:30:00Z")]);
        let across = Cron::parse("0,30 * * * *", "America/Goose_Bay").unwrap().with_catch_up_limit(2).unwrap();
        assert_eq!(across.recent_with_lookback(at("2009-11-01T03:35:00Z"), 1), vec![at("2009-11-01T03:00:00Z"), at("2009-11-01T03:30:00Z")]);
    }
}
