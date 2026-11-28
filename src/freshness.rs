//! Freshness classification shared by read commands and diagnostics
//! (REQ-DATA-11).
//!
//! A category's data is `fresh` while the newest *successful* observation
//! is at most `2 × interval_seconds` old (one missed period plus jitter);
//! older is `stale`; never observed is `unknown`. Collection outcome is a
//! separate dimension reported alongside freshness.

use crate::storage::Freshness;

/// Stale boundary = `interval_seconds * STALE_INTERVAL_MULTIPLE`.
/// Two intervals tolerate one missed scheduled run plus scheduler jitter.
pub const STALE_INTERVAL_MULTIPLE: u64 = 2;

pub fn stale_after_ms(interval_seconds: u64) -> i64 {
    (interval_seconds * STALE_INTERVAL_MULTIPLE * 1000) as i64
}

/// Classify freshness of the newest successful observation.
pub fn classify(last_success_at: Option<i64>, interval_seconds: u64, now_ms: i64) -> Freshness {
    match last_success_at {
        None => Freshness::Unknown,
        Some(at) => {
            if now_ms - at <= stale_after_ms(interval_seconds) {
                Freshness::Fresh
            } else {
                Freshness::Stale
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freshness_boundaries() {
        let interval = 300u64; // 5 min -> stale after 10 min
        assert_eq!(classify(None, interval, 1_000_000), Freshness::Unknown);
        assert_eq!(classify(Some(0), interval, 599_999), Freshness::Fresh);
        assert_eq!(classify(Some(0), interval, 600_000), Freshness::Fresh);
        assert_eq!(classify(Some(0), interval, 600_001), Freshness::Stale);
    }
}
