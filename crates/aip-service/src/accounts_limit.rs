//! In-memory token buckets for the `/auth/*` routes of the built-in account provider.
//!
//! The credential routes do not pass the service's own admission layer and the transport does not hand the provider a client address,
//! so the limits here are per process and keyed by what the provider can see: the route class and the (lower-cased) address in the
//! body. They bound the work an anonymous caller can make the host do (argon2 hashing, mail); they are not a per-client limit, which
//! belongs in front of the service.
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

/// Addresses tracked at once. A flood of distinct addresses evicts older buckets instead of growing memory without bound.
const MAX_KEYS: usize = 20_000;

#[derive(Clone, Copy)]
struct Bucket {
    tokens: f64,
    last: Instant,
}

impl Bucket {
    fn full(capacity: f64, now: Instant) -> Self {
        Self { tokens: capacity, last: now }
    }

    /// Refills for the time passed, then takes one token if there is one.
    fn take(&mut self, capacity: f64, per_second: f64, now: Instant) -> bool {
        let passed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + passed * per_second).min(capacity);
        self.last = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

pub(crate) struct AuthLimits {
    heavy: Mutex<Bucket>,
    light: Mutex<Bucket>,
    per_email: Mutex<HashMap<String, Bucket>>,
    heavy_capacity: f64,
    light_capacity: f64,
    email_capacity: f64,
}

impl AuthLimits {
    pub(crate) fn new(global_per_minute: u32, per_email_per_minute: u32) -> Self {
        let heavy = f64::from(global_per_minute);
        let email = f64::from(per_email_per_minute);
        let now = Instant::now();
        Self {
            heavy: Mutex::new(Bucket::full(heavy, now)),
            light: Mutex::new(Bucket::full(heavy * 5.0, now)),
            per_email: Mutex::new(HashMap::new()),
            heavy_capacity: heavy,
            light_capacity: heavy * 5.0,
            email_capacity: email,
        }
    }

    /// A route that hashes a password, sends mail or redeems a code.
    pub(crate) fn allow_heavy(&self) -> bool {
        self.heavy.lock().is_ok_and(|mut bucket| bucket.take(self.heavy_capacity, self.heavy_capacity / 60.0, Instant::now()))
    }

    /// A route that only reads a row or ends a session.
    pub(crate) fn allow_light(&self) -> bool {
        self.light.lock().is_ok_and(|mut bucket| bucket.take(self.light_capacity, self.light_capacity / 60.0, Instant::now()))
    }

    /// One address. The key is lower-cased by the caller, like the stored address.
    pub(crate) fn allow_email(&self, email: &str) -> bool {
        let Ok(mut buckets) = self.per_email.lock() else { return false };
        let now = Instant::now();
        if buckets.len() >= MAX_KEYS && !buckets.contains_key(email) {
            // Buckets that have refilled hold no information; if that is not enough, drop arbitrary ones.
            let capacity = self.email_capacity;
            let per_second = capacity / 60.0;
            buckets.retain(|_, bucket| bucket.tokens + now.saturating_duration_since(bucket.last).as_secs_f64() * per_second < capacity);
            if buckets.len() >= MAX_KEYS {
                let drop: Vec<String> = buckets.keys().take(MAX_KEYS / 2).cloned().collect();
                for key in drop {
                    buckets.remove(&key);
                }
            }
        }
        let capacity = self.email_capacity;
        buckets.entry(email.to_owned()).or_insert_with(|| Bucket::full(capacity, now)).take(capacity, capacity / 60.0, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_spend_their_capacity_then_refuse() {
        let limits = AuthLimits::new(3, 2);
        assert!((0..3).all(|_| limits.allow_heavy()));
        assert!(!limits.allow_heavy());
        assert!(limits.allow_light(), "the light class has its own budget");
        assert!(limits.allow_email("a@x.co") && limits.allow_email("a@x.co"));
        assert!(!limits.allow_email("a@x.co"));
        assert!(limits.allow_email("b@x.co"), "another address has its own bucket");
    }

    #[test]
    fn a_flood_of_addresses_does_not_grow_the_table_without_bound() {
        let limits = AuthLimits::new(10, 1);
        for n in 0..(MAX_KEYS + 500) {
            limits.allow_email(&format!("u{n}@x.co"));
        }
        assert!(limits.per_email.lock().unwrap().len() <= MAX_KEYS);
    }

    #[test]
    fn a_bucket_refills_over_time() {
        let now = Instant::now();
        let mut bucket = Bucket::full(2.0, now);
        assert!(bucket.take(2.0, 1.0, now) && bucket.take(2.0, 1.0, now));
        assert!(!bucket.take(2.0, 1.0, now));
        assert!(bucket.take(2.0, 1.0, now + std::time::Duration::from_millis(1100)));
    }
}
