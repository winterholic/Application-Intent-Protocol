//! Validated job retry timing policy shared by both relational adapters.
//! Attempts and absolute run deadlines remain owned by the persisted run.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Jitter {
    #[default]
    None,
    Full,
}

impl Jitter {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Full => "full",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackoffPolicy {
    initial_ms: i64,
    max_ms: i64,
    multiplier: u32,
    jitter: Jitter,
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self { initial_ms: 1_000, max_ms: 30_000, multiplier: 2, jitter: Jitter::None }
    }
}

impl BackoffPolicy {
    pub fn new(initial_ms: i64, max_ms: i64, multiplier: u32, jitter: Jitter) -> Result<Self, &'static str> {
        if !(100..=60_000).contains(&initial_ms) || !(initial_ms..=3_600_000).contains(&max_ms) || !(1..=4).contains(&multiplier) {
            return Err("job backoff requires initial_ms 100..60000, max_ms initial_ms..3600000, multiplier 1..4");
        }
        Ok(Self { initial_ms, max_ms, multiplier, jitter })
    }
    pub fn initial_ms(self) -> i64 {
        self.initial_ms
    }
    pub fn max_ms(self) -> i64 {
        self.max_ms
    }
    pub fn multiplier(self) -> u32 {
        self.multiplier
    }
    pub fn jitter(self) -> Jitter {
        self.jitter
    }

    /// Worst-case wait after this attempt (attempt 1 is the first retry).
    /// No floating point exponent or unchecked arithmetic.
    pub fn wait_cap_ms(self, attempt: i32) -> i64 {
        let mut value = self.initial_ms;
        for _ in 1..attempt.clamp(1, crate::durable_admission::JOB_MAX_ATTEMPTS) {
            value = value.saturating_mul(i64::from(self.multiplier)).min(self.max_ms);
        }
        value
    }

    /// Explicit worker delay keeps existing clamp/precedence, including
    /// the existing permitted excess over the configured non-jittered wait.
    /// Ordinary backoff never extends an already accepted run deadline.
    pub fn retry_timing(self, attempt: i32, after_ms: Option<i64>) -> Result<RetryTiming, crate::Error> {
        if !(1..=crate::durable_admission::JOB_MAX_ATTEMPTS).contains(&attempt) {
            return Err(crate::Error::InvalidRun);
        }
        let cap_ms = self.wait_cap_ms(attempt);
        let explicit_ms = after_ms.map(|value| value.clamp(1_000, 3_600_000));
        Ok(RetryTiming {
            cap_ms,
            explicit_ms,
            full_jitter: self.jitter == Jitter::Full,
            explicit_extension_ms: explicit_ms.map_or(0, |value| (value - cap_ms).max(0)),
        })
    }
}

/// SQL adapters sample full jitter exactly once for a live retry decision.
/// No jitter is sampled by the budget calculation or an explicit retryLater.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryTiming {
    pub cap_ms: i64,
    pub explicit_ms: Option<i64>,
    pub full_jitter: bool,
    pub explicit_extension_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_and_budget_match_for_every_supported_attempt() {
        let default = BackoffPolicy::default();
        let fast = BackoffPolicy::new(100, 700, 3, Jitter::None).unwrap();
        let slow = BackoffPolicy::new(60_000, 3_600_000, 4, Jitter::Full).unwrap();
        let fixed = BackoffPolicy::new(250, 250, 1, Jitter::None).unwrap();
        assert_eq!((1..=9).map(|a| default.wait_cap_ms(a)).collect::<Vec<_>>(), vec![1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000, 30000]);
        assert_eq!((1..=6).map(|a| fast.wait_cap_ms(a)).collect::<Vec<_>>(), vec![100, 300, 700, 700, 700, 700]);
        assert_eq!((1..=6).map(|a| slow.wait_cap_ms(a)).collect::<Vec<_>>(), vec![60000, 240000, 960000, 3600000, 3600000, 3600000]);
        assert_eq!(fixed.wait_cap_ms(10), 250);
        for attempts in 1..=10 {
            assert_eq!(
                crate::durable_admission::run_budget_ms_with_backoff(2000, attempts, 100, default),
                crate::durable_admission::run_budget_ms(2000, attempts, 100)
            );
            for policy in [fast, slow, fixed] {
                assert_eq!(
                    crate::durable_admission::run_budget_ms_with_backoff(2000, attempts, 100, policy),
                    100 + 2000 * i64::from(attempts) + (1..attempts).map(|a| policy.wait_cap_ms(a)).sum::<i64>()
                );
            }
        }
        let explicit = slow.retry_timing(1, Some(120_000)).unwrap();
        assert_eq!(explicit.explicit_ms, Some(120_000));
        assert_eq!(explicit.explicit_extension_ms, 60_000);
        assert_eq!(fast.retry_timing(1, Some(-1)).unwrap().explicit_ms, Some(1000));
        assert_eq!(slow.retry_timing(1, Some(i64::MAX)).unwrap().explicit_ms, Some(3_600_000));
    }

    #[test]
    fn invalid_ranges_are_refused_before_admission() {
        for (initial, max, multiplier) in [(99, 30000, 2), (60001, 70000, 2), (1000, 999, 2), (1000, 3600001, 2), (1000, 30000, 0), (1000, 30000, 5)]
        {
            assert!(BackoffPolicy::new(initial, max, multiplier, Jitter::None).is_err());
        }
    }
}
