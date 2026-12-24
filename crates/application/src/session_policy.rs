//! How long a login lasts. One value for the browser cookie and the server-side
//! session: when they differed, a copied cookie outlived the login it came from.

use std::sync::OnceLock;
use std::time::Duration;

const DEFAULT_HOURS: u64 = 12;
const MAX_HOURS: u64 = 30 * 24;

/// The lifetime of a new session. `COXAGENT_SESSION_HOURS` sets it, from 1 hour
/// to 30 days; it is read once, at first use.
#[must_use]
pub fn session_lifetime() -> Duration {
    static LIFETIME: OnceLock<Duration> = OnceLock::new();
    *LIFETIME.get_or_init(|| {
        let raw = std::env::var("COXAGENT_SESSION_HOURS").unwrap_or_default();
        Duration::from_secs(hours_from(&raw) * 60 * 60)
    })
}

/// A value that is not a number falls back to the default, never to "forever".
fn hours_from(raw: &str) -> u64 {
    raw.trim()
        .parse::<u64>()
        .map_or(DEFAULT_HOURS, |h| h.clamp(1, MAX_HOURS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_configured_hours_stay_within_bounds() {
        assert_eq!(hours_from("8"), 8);
        assert_eq!(hours_from(" 24 "), 24);
        assert_eq!(hours_from("0"), 1);
        assert_eq!(hours_from("99999"), MAX_HOURS);
    }

    #[test]
    fn unset_or_unreadable_means_the_default() {
        for raw in ["", "never", "-1", "1.5"] {
            assert_eq!(hours_from(raw), DEFAULT_HOURS, "{raw:?}");
        }
    }
}
