//! Declarative retry of provider answers (D-8b, `workers.integrations[].retry`).
//!
//! An integration that lists statuses here turns a provider answer with one of them into a typed, retryable failure of the
//! durable effect instead of a success that is replayed forever. Only an answer that arrived can match: a lost response stays
//! unknown, and the retry resends under the same provider idempotency key. An integration without this declaration is not
//! touched at all.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The only statuses an integration can declare: the ones a provider uses to say "I did not process this, come back later" (425 Too
/// Early, 429 Too Many Requests, 503 Service Unavailable). 408, 500, 502 and 504 are left out on purpose: they do not say the request
/// was not processed (a gateway can time out after the provider applied it), so the server never treats them as a safe resend.
pub const RETRYABLE_STATUSES: [u16; 3] = [425, 429, 503];

/// The longest provider `Retry-After` the server honours. A larger value is cut to this, not refused: the attempt limit still
/// ends the run. An hour-long provider wait is a decision for the application (`ctx.retryLater`, up to one hour), not for a
/// header the server does not control.
pub const MAX_HONORED_RETRY_AFTER: Duration = Duration::from_secs(300);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusRetry {
    statuses: Vec<u16>,
    honor_retry_after: bool,
}

impl StatusRetry {
    /// `statuses` must be a non-empty set of distinct values from `RETRYABLE_STATUSES`.
    pub fn new(statuses: &[u16], honor_retry_after: bool) -> Result<Self, &'static str> {
        if statuses.is_empty() {
            return Err("retry.statuses must name at least one status");
        }
        let mut sorted = statuses.to_vec();
        sorted.sort_unstable();
        if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("retry.statuses must not repeat a status");
        }
        if sorted.iter().any(|status| !RETRYABLE_STATUSES.contains(status)) {
            return Err("retry.statuses may only contain 425, 429 or 503");
        }
        Ok(Self { statuses: sorted, honor_retry_after })
    }

    pub fn matches(&self, status: u16) -> bool {
        self.statuses.binary_search(&status).is_ok()
    }

    /// The wait the provider asked for, in milliseconds, cut to `MAX_HONORED_RETRY_AFTER`; `None` when the integration does not
    /// honour it or the provider gave none. `seconds` is the delta-seconds form, `date_seconds` the seconds until an HTTP-date.
    pub fn wait_hint_ms(&self, seconds: Option<u64>, date_seconds: Option<u64>) -> Option<u64> {
        if !self.honor_retry_after {
            return None;
        }
        let cap = MAX_HONORED_RETRY_AFTER.as_secs();
        seconds.or(date_seconds).map(|seconds| seconds.min(cap) * 1000)
    }
}

/// Seconds from `now` until the HTTP-date in a `Retry-After` header (RFC 9110 5.6.7: IMF-fixdate, and the obsolete RFC 850 and
/// asctime forms a recipient must still accept). A date in the past is 0. Anything else, including a delta-seconds value or a
/// malformed date, is `None`.
pub fn seconds_until_http_date(value: &str, now: SystemTime) -> Option<u64> {
    let target = parse_http_date(value)?;
    let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(target.saturating_sub(now))
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
const LONG_DAYS: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];

fn parse_http_date(value: &str) -> Option<u64> {
    let value = value.trim();
    if !value.is_ascii() {
        return None;
    }
    let parts: Vec<&str> = value.split_ascii_whitespace().collect();
    let (day, month, year, time) = match parts.as_slice() {
        // Sun, 06 Nov 1994 08:49:37 GMT
        [weekday, day, month, year, time, "GMT"] if weekday.strip_suffix(',').is_some_and(|name| DAYS.contains(&name)) => {
            (day.parse::<u32>().ok()?, month_number(month)?, year.parse::<i64>().ok().filter(|_| year.len() == 4)?, *time)
        }
        // Sunday, 06-Nov-94 08:49:37 GMT
        [weekday, date, time, "GMT"] if weekday.strip_suffix(',').is_some_and(|name| LONG_DAYS.contains(&name)) => {
            let mut fields = date.split('-');
            let (day, month, year) = (fields.next()?, fields.next()?, fields.next()?);
            if fields.next().is_some() || year.len() != 2 {
                return None;
            }
            // RFC 9110: a two-digit year more than 50 years ahead is the past century; fixed pivot keeps the result deterministic.
            let year = year.parse::<i64>().ok()?;
            (day.parse::<u32>().ok()?, month_number(month)?, if year < 70 { 2000 + year } else { 1900 + year }, *time)
        }
        // Sun Nov  6 08:49:37 1994
        [weekday, month, day, time, year] if DAYS.contains(weekday) => {
            (day.parse::<u32>().ok()?, month_number(month)?, year.parse::<i64>().ok().filter(|_| year.len() == 4)?, *time)
        }
        _ => return None,
    };
    let mut clock = time.split(':');
    let (hour, minute, second) = (clock.next()?.parse::<u64>().ok()?, clock.next()?.parse::<u64>().ok()?, clock.next()?.parse::<u64>().ok()?);
    if clock.next().is_some() || time.len() != 8 || hour > 23 || minute > 59 || second > 60 || !(1..=days_in_month(year, month)).contains(&day) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    u64::try_from(days).ok().map(|days| days * 86_400 + hour * 3600 + minute * 60 + second.min(59))
}

fn month_number(name: &str) -> Option<u32> {
    MONTHS.iter().position(|month| *month == name).map(|index| index as u32 + 1)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400);
    let shifted_month = i64::from((month + 9) % 12);
    let day_of_year = (153 * shifted_month + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declaration_is_limited_to_the_documented_statuses() {
        assert!(StatusRetry::new(&[429, 503], true).is_ok());
        for bad in
            [&[][..], &[429, 429][..], &[200][..], &[404][..], &[429, 418][..], &[501][..], &[408][..], &[500][..], &[502][..], &[504][..], &[0][..]]
        {
            assert!(StatusRetry::new(bad, false).is_err(), "{bad:?}");
        }
        let rule = StatusRetry::new(&[503, 429], false).unwrap();
        assert!(rule.matches(429) && rule.matches(503) && !rule.matches(500) && !rule.matches(200));
    }

    #[test]
    fn honoured_wait_is_cut_and_optional() {
        let honour = StatusRetry::new(&[429], true).unwrap();
        assert_eq!(honour.wait_hint_ms(Some(7), None), Some(7000));
        assert_eq!(honour.wait_hint_ms(None, Some(12)), Some(12_000));
        assert_eq!(honour.wait_hint_ms(Some(3600), None), Some(300_000));
        assert_eq!(honour.wait_hint_ms(None, None), None);
        assert_eq!(StatusRetry::new(&[429], false).unwrap().wait_hint_ms(Some(7), None), None);
    }

    #[test]
    fn http_dates_in_every_form_a_recipient_must_accept() {
        let at = |seconds: u64| UNIX_EPOCH + Duration::from_secs(seconds);
        // 1994-11-06T08:49:37Z is 784111777.
        for form in ["Sun, 06 Nov 1994 08:49:37 GMT", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun Nov  6 08:49:37 1994"] {
            assert_eq!(seconds_until_http_date(form, at(784_111_777 - 30)), Some(30), "{form}");
            assert_eq!(seconds_until_http_date(form, at(784_111_777 + 30)), Some(0), "{form}");
        }
        assert_eq!(seconds_until_http_date("Thu, 01 Jan 1970 00:00:10 GMT", at(0)), Some(10));
        assert_eq!(seconds_until_http_date("Tue, 29 Feb 2028 00:00:00 GMT", at(1_835_395_200 - 5)), Some(5));
    }

    #[test]
    fn malformed_dates_and_seconds_are_not_dates() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        for bad in [
            "",
            "120",
            "Sun, 06 Nov 1994 08:49:37 UTC",
            "Sun, 06 Nov 94 08:49:37 GMT",
            "Sun, 31 Apr 1994 08:49:37 GMT",
            "Sun, 29 Feb 2027 08:49:37 GMT",
            "Sun, 06 Foo 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 25:49:37 GMT",
            "Sun, 06 Nov 1994 08:49 GMT",
            "Sun, 06 Nov 1994 8:49:37 GMT",
            "Xyz, 06 Nov 1994 08:49:37 GMT",
            "Sun, 06 Nov 1994 08:49:37 GMT extra",
            "Sunday, 06-Nov-1994 08:49:37 GMT",
            "Sun, 06 Nov １９９４ 08:49:37 GMT",
        ] {
            assert_eq!(seconds_until_http_date(bad, now), None, "{bad:?}");
        }
    }
}
