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

    /// Timing with a provider's `Retry-After` (D-8b) as a floor. The wait is the larger of the hint and what the policy alone would
    /// choose (its worst-case backoff, or one full-jitter draw), so a provider's request is never shortened and a policy that
    /// already waits longer is not replaced. The run deadline grows by the hint's excess over the worst-case backoff, as for
    /// `retryLater`. An explicit `retryLater(afterMs)` wins and the hint is then ignored. The hint is already cut to the
    /// integration's ceiling; zero or absent means "no preference".
    pub fn retry_timing_with_hint(self, attempt: i32, after_ms: Option<i64>, hint_ms: Option<i64>) -> Result<RetryTiming, crate::Error> {
        let mut timing = self.retry_timing(attempt, after_ms)?;
        if let (None, Some(hint)) = (after_ms, hint_ms.filter(|hint| *hint > 0)) {
            let hint = hint.min(3_600_000);
            timing.hint_ms = Some(hint);
            timing.explicit_extension_ms = (hint - timing.cap_ms).max(0);
        }
        Ok(timing)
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
            hint_ms: None,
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
    /// A provider's wait used as a floor under the policy's own wait (never with an explicit one).
    pub hint_ms: Option<i64>,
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
    fn a_provider_hint_is_a_floor_under_the_policys_own_wait() {
        let default = BackoffPolicy::default();
        // Attempt 1 waits 1 s, attempt 3 waits 4 s, attempt 9 is capped at 30 s.
        let hint = |policy: BackoffPolicy, attempt, ms| policy.retry_timing_with_hint(attempt, None, Some(ms)).unwrap();
        assert_eq!((hint(default, 1, 5_000).hint_ms, hint(default, 1, 5_000).explicit_extension_ms), (Some(5_000), 4_000));
        assert_eq!(hint(default, 9, 30_000).explicit_extension_ms, 0);
        assert_eq!(hint(default, 9, 120_000).explicit_extension_ms, 90_000);
        // No preference, or an explicit retryLater: the hint is not used.
        assert_eq!(default.retry_timing_with_hint(1, None, Some(0)).unwrap().hint_ms, None);
        assert_eq!(default.retry_timing_with_hint(1, None, None).unwrap(), default.retry_timing(1, None).unwrap());
        let asked = default.retry_timing_with_hint(1, Some(7_000), Some(60_000)).unwrap();
        assert_eq!((asked.hint_ms, asked.explicit_ms, asked.explicit_extension_ms), (None, Some(7_000), 6_000));
        // Full jitter keeps its draw (the store takes the larger of draw and hint); the deadline grows only past the worst case.
        let jittered = BackoffPolicy::new(1_000, 8_000, 2, Jitter::Full).unwrap();
        let inside = hint(jittered, 2, 1_500);
        assert_eq!((inside.hint_ms, inside.explicit_ms, inside.full_jitter, inside.explicit_extension_ms), (Some(1_500), None, true, 0));
        assert_eq!(hint(jittered, 2, 20_000).explicit_extension_ms, 18_000);
    }

    #[test]
    fn invalid_ranges_are_refused_before_admission() {
        for (initial, max, multiplier) in [(99, 30000, 2), (60001, 70000, 2), (1000, 999, 2), (1000, 3600001, 2), (1000, 30000, 0), (1000, 30000, 5)]
        {
            assert!(BackoffPolicy::new(initial, max, multiplier, Jitter::None).is_err());
        }
    }
}
