//! Checking a limiter's burst. A [`Rate`] refills continuously (60 a minute
//! earns one back each second), so a burst sent on a loaded machine is
//! served a few requests past its limit before the refusal: tests allow for
//! exactly what the elapsed time earned back, no more.

use std::time::Duration;

use platform::throttle::Rate;

/// The requests `rate` earns back in `elapsed`, rounded up.
pub fn refilled(rate: Rate, elapsed: Duration) -> u32 {
    let earned = elapsed.as_secs_f64() * f64::from(rate.limit) / rate.period.as_secs_f64();
    // A test burst lasts seconds, so the count is small and fits a u32.
    earned.ceil() as u32
}

/// Asserts that a limiter at `rate` served `served` requests of a burst sent
/// in `elapsed` before its first refusal: at least its limit, and at most the
/// limit plus what it earned back meanwhile.
pub fn assert_burst(rate: Rate, served: u32, elapsed: Duration) {
    assert!(served >= rate.limit, "refused after only {served} of {}", rate.limit);
    let allowed = rate.limit + refilled(rate, elapsed);
    assert!(served <= allowed, "served {served}, at most {allowed} allowed after {elapsed:?}");
}

#[test]
fn a_burst_may_run_past_the_limit_by_what_it_earned_back() {
    let rate = Rate::per_minute(60);
    assert_eq!(refilled(rate, Duration::ZERO), 0);
    assert_eq!(refilled(rate, Duration::from_millis(1_500)), 2);
    assert_eq!(refilled(Rate::per_minute(6), Duration::from_secs(10)), 1);
    assert_burst(rate, 60, Duration::ZERO);
    assert_burst(rate, 62, Duration::from_millis(1_500));
    assert!(std::panic::catch_unwind(|| assert_burst(rate, 59, Duration::ZERO)).is_err(), "too early");
    assert!(std::panic::catch_unwind(|| assert_burst(rate, 61, Duration::ZERO)).is_err(), "too late");
    assert!(std::panic::catch_unwind(|| assert_burst(rate, 63, Duration::from_millis(1_500))).is_err());
}
