//! Per-client rate limits with DRF's 429 answer (W1-B31, W1-B32).
//!
//! A [`Limiter`] allows `limit` requests per `period` for each key, usually
//! the [`ClientIp`](crate::client_ip::ClientIp), as a burst of `limit` that
//! refills evenly (the generic cell rate algorithm: one instant per key, no
//! request log). DRF's `AnonRateThrottle` kept a list of timestamps per key in
//! the shared cache; the allowed rate is the same, and a refused caller is
//! told when the next request will pass.
//!
//! Counters live in this process. Behind one Rust instance that is the whole
//! limit; with several instances each enforces it separately.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::envelope::ApiError;

/// `limit` requests per `period`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    /// Requests allowed in one period (and in one burst).
    pub limit: u32,
    /// The period.
    pub period: Duration,
}

impl Rate {
    /// `limit` per minute (DRF's `"60/min"`).
    pub const fn per_minute(limit: u32) -> Self {
        Self { limit, period: Duration::from_secs(60) }
    }

    /// `limit` per hour (DRF's `"10/hour"`).
    ///
    /// ```
    /// use platform::throttle::Rate;
    /// assert_eq!(Rate::per_hour(10).period, std::time::Duration::from_secs(3600));
    /// assert_eq!(Rate::per_hour(10).limit, 10);
    /// ```
    pub const fn per_hour(limit: u32) -> Self {
        Self { limit, period: Duration::from_secs(3600) }
    }

    /// The same period with `factor` times the requests (at least the rate itself), for
    /// `Settings::throttle_factor`.
    ///
    /// ```
    /// use platform::throttle::Rate;
    /// assert_eq!(Rate::per_minute(60).times(1000), Rate::per_minute(60_000));
    /// assert_eq!(Rate::per_minute(60).times(0), Rate::per_minute(60));
    /// assert_eq!(Rate::per_minute(u32::MAX).times(2).limit, u32::MAX);
    /// ```
    #[must_use]
    pub const fn times(self, factor: u32) -> Self {
        let factor = if factor == 0 { 1 } else { factor };
        Self { limit: self.limit.saturating_mul(factor), period: self.period }
    }

    fn interval(self) -> Duration {
        self.period / self.limit.max(1)
    }
}

/// Keys kept before idle ones are swept.
const SWEEP_AT: usize = 100_000;

/// One named limit. Cheap to clone; clones share the counters.
#[derive(Clone)]
pub struct Limiter {
    scope: &'static str,
    rate: Rate,
    slots: Arc<Mutex<HashMap<String, Instant>>>,
}

impl std::fmt::Debug for Limiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Limiter").field("scope", &self.scope).field("rate", &self.rate).finish_non_exhaustive()
    }
}

impl Limiter {
    /// A limiter named `scope` (the metric label).
    pub fn new(scope: &'static str, rate: Rate) -> Self {
        Self { scope, rate, slots: Arc::new(Mutex::new(HashMap::new())) }
    }

    /// Counts one request for `key`, or refuses it with DRF's 429 and the
    /// whole seconds until the next one passes.
    pub fn check(&self, key: &str) -> Result<(), ApiError> {
        self.take(key).map_err(ApiError::Throttled)
    }

    /// Counts one request for `key`, or refuses it with the whole seconds
    /// until the next one passes (for routes with their own 429 text).
    pub fn take(&self, key: &str) -> Result<(), u64> {
        self.take_at(key, Instant::now())
    }

    #[cfg(test)]
    fn check_at(&self, key: &str, now: Instant) -> Result<(), ApiError> {
        self.take_at(key, now).map_err(ApiError::Throttled)
    }

    fn take_at(&self, key: &str, now: Instant) -> Result<(), u64> {
        let interval = self.rate.interval();
        // A key may run this far ahead of `now` and still be served: the burst.
        let tolerance = interval * self.rate.limit.saturating_sub(1);
        let mut slots = self.slots.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if slots.len() >= SWEEP_AT {
            slots.retain(|_, tat| *tat > now);
        }
        let tat = slots.get(key).copied().filter(|t| *t > now).unwrap_or(now);
        let ahead = tat.saturating_duration_since(now);
        if ahead > tolerance {
            drop(slots);
            metrics::counter!("mulearn_throttled_total", "scope" => self.scope).increment(1);
            let wait = ahead.saturating_sub(tolerance);
            return Err(wait.as_secs() + u64::from(wait.subsec_nanos() > 0));
        }
        slots.insert(key.to_owned(), tat + interval);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(res: Result<(), ApiError>) -> Option<u64> {
        match res {
            Ok(()) => None,
            Err(ApiError::Throttled(s)) => Some(s),
            Err(e) => panic!("unexpected {e}"),
        }
    }

    #[test]
    fn a_burst_of_limit_then_one_per_interval() {
        let l = Limiter::new("t", Rate::per_minute(3));
        let t0 = Instant::now();
        for _ in 0..3 {
            assert_eq!(wait(l.check_at("a", t0)), None);
        }
        assert_eq!(wait(l.check_at("a", t0)), Some(20), "the next slot frees in 20 s");
        assert_eq!(wait(l.check_at("b", t0)), None, "keys are separate");
        assert_eq!(wait(l.check_at("a", t0 + Duration::from_millis(19_500))), Some(1), "rounded up");
        assert_eq!(wait(l.check_at("a", t0 + Duration::from_secs(20))), None);
        assert_eq!(wait(l.check_at("a", t0 + Duration::from_secs(20))), Some(20));
        // After a full idle period the whole burst is back.
        let later = t0 + Duration::from_secs(200);
        for _ in 0..3 {
            assert_eq!(wait(l.check_at("a", later)), None);
        }
        assert!(wait(l.check_at("a", later)).is_some());
    }

    #[test]
    fn never_more_than_the_rate_over_a_period() {
        let l = Limiter::new("t", Rate::per_minute(60));
        let t0 = Instant::now();
        let served = (0..600u64).filter(|i| l.check_at("k", t0 + Duration::from_millis(i * 100)).is_ok()).count();
        // 60 s of one request every 100 ms: the burst of 60 plus one per second after it.
        assert!((60..=120).contains(&served), "{served}");
    }

    #[test]
    fn idle_keys_are_swept() {
        let l = Limiter::new("t", Rate::per_minute(1));
        let t0 = Instant::now();
        for i in 0..SWEEP_AT {
            l.check_at(&i.to_string(), t0).unwrap();
        }
        l.check_at("new", t0 + Duration::from_secs(61)).unwrap();
        assert_eq!(l.slots.lock().unwrap().len(), 1);
    }
}
