//! Shared internal timing contract for both relational job stores.
//!
//! Enqueue and redrive reserve the same attempt budgets and default
//! exponential waits. Adapters use these constants in their existing
//! database-clock retry expressions; neither the clock nor state changes
//! in this module.

pub const MAX_TIMEOUT_MS: i64 = 24 * 60 * 60 * 1000;
pub const MAX_ATTEMPTS: i32 = 10;
pub const DEFAULT_RETRY_INITIAL_MS: i64 = 1000;
pub const DEFAULT_RETRY_CAP_MS: i64 = 30_000;
pub const DEFAULT_RETRY_EXPONENT_CAP: i32 = 15;
pub const MAX_REQUESTED_RETRY_MS: i64 = 3_600_000;

/// Total run lifetime reserved at enqueue (or redrive with no initial delay).
/// Stores validate the timeout, delay and attempts before invoking this
/// helper. Saturating arithmetic preserves their existing budget formula.
pub fn run_budget_ms(timeout_ms: i64, max_attempts: i32, initial_delay_ms: i64) -> i64 {
    let retry_budget = (1..max_attempts)
        .map(|attempt| DEFAULT_RETRY_INITIAL_MS.saturating_mul(1_i64 << (attempt - 1).min(DEFAULT_RETRY_EXPONENT_CAP)).min(DEFAULT_RETRY_CAP_MS))
        .sum::<i64>();
    initial_delay_ms.saturating_add(timeout_ms.saturating_mul(i64::from(max_attempts))).saturating_add(retry_budget)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_supported_attempt_count_reserves_the_existing_capped_waits() {
        // No wait after the final attempt. The cap begins after attempt six.
        let retry_totals = [0, 1_000, 3_000, 7_000, 15_000, 31_000, 61_000, 91_000, 121_000, 151_000];
        for attempts in 1..=MAX_ATTEMPTS {
            let retry = retry_totals[(attempts - 1) as usize];
            for timeout in [1, 1_000, MAX_TIMEOUT_MS] {
                for delay in [0, 1, MAX_TIMEOUT_MS] {
                    assert_eq!(run_budget_ms(timeout, attempts, delay), timeout * i64::from(attempts) + delay + retry);
                }
            }
        }
    }

    #[test]
    fn redrive_and_enqueue_differ_only_by_initial_delay() {
        for attempts in 1..=MAX_ATTEMPTS {
            let redrive = run_budget_ms(30_000, attempts, 0);
            assert_eq!(run_budget_ms(30_000, attempts, MAX_TIMEOUT_MS) - redrive, MAX_TIMEOUT_MS);
        }
        assert_eq!(run_budget_ms(1, 1, 0), 1);
        assert_eq!(run_budget_ms(MAX_TIMEOUT_MS, MAX_ATTEMPTS, MAX_TIMEOUT_MS), 950_551_000);
    }

    #[test]
    fn existing_saturating_behavior_is_preserved_at_arithmetic_boundaries() {
        assert_eq!(run_budget_ms(i64::MAX, 2, 100), i64::MAX);
        assert_eq!(run_budget_ms(i64::MIN, 2, 0), i64::MIN + DEFAULT_RETRY_INITIAL_MS);
        assert_eq!(run_budget_ms(1, 1, i64::MAX), i64::MAX);
        assert_eq!(run_budget_ms(100, 0, 5), 5);
    }
}
