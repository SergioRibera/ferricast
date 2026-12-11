//! How many API requests a provider gets, shared by all its sources:
//! Unsplash lets a demo key make 50 an hour and says how many are left
//! in `X-Ratelimit-Remaining`. Picture downloads come from the image CDN
//! and do not count.

use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

/// The window a provider counts requests in.
const WINDOW: Duration = Duration::from_hours(1);

/// Requests left in the current window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Budget {
    /// Most requests made per window.
    cap: u32,
    /// Requests the provider's count keeps unused, for the app's other
    /// uses of the same key.
    margin: u32,
    /// When the current window opened.
    opened: Option<SystemTime>,
    /// Requests made in it.
    used: u32,
    /// No request before then: the provider's count ran out.
    paused: Option<SystemTime>,
}

impl Budget {
    #[must_use]
    pub const fn new(cap: u32, margin: u32) -> Self {
        Self {
            cap,
            margin,
            opened: None,
            used: 0,
            paused: None,
        }
    }

    /// Take one request at `now`.
    ///
    /// # Errors
    /// None is left: the time the next one may go.
    pub fn take(&mut self, now: SystemTime) -> Result<(), SystemTime> {
        if let Some(until) = self.paused {
            if now < until {
                return Err(until);
            }
            self.paused = None;
            self.opened = None;
        }
        let closes = self.opened.and_then(|opened| opened.checked_add(WINDOW));
        let closes = match closes {
            Some(closes) if now < closes => closes,
            _ => {
                self.opened = Some(now);
                self.used = 0;
                now + WINDOW
            }
        };
        if self.used >= self.cap {
            return Err(closes);
        }
        self.used += 1;
        Ok(())
    }

    /// The provider said at `now` that `left` requests remain.
    pub fn observe(&mut self, now: SystemTime, left: u32) {
        if left <= self.margin {
            let closes = self
                .opened
                .and_then(|opened| opened.checked_add(WINDOW))
                .filter(|closes| *closes > now)
                .unwrap_or(now + WINDOW);
            self.paused = Some(closes);
        }
    }

    /// The provider refused a request at `now` for too many: wait a whole
    /// window, as it does not say when its own one closes.
    pub fn refused(&mut self, now: SystemTime) {
        self.paused = Some(now + WINDOW);
    }
}

/// Unsplash's: at most 40 of the demo key's 50 an hour, stopping when it
/// says 5 or fewer remain.
static UNSPLASH: LazyLock<Mutex<Budget>> = LazyLock::new(|| Mutex::new(Budget::new(40, 5)));

/// The budget every Unsplash source shares.
pub fn unsplash() -> MutexGuard<'static, Budget> {
    UNSPLASH.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: SystemTime = SystemTime::UNIX_EPOCH;

    #[test]
    fn caps_requests_per_window() {
        let mut budget = Budget::new(3, 0);
        for _ in 0..3 {
            assert_eq!(budget.take(START), Ok(()));
        }
        assert_eq!(
            budget.take(START + Duration::from_mins(10)),
            Err(START + WINDOW)
        );
        // A new window, a new count.
        assert_eq!(budget.take(START + WINDOW), Ok(()));
    }

    #[test]
    fn stops_at_the_providers_margin() {
        let mut budget = Budget::new(40, 5);
        assert_eq!(budget.take(START), Ok(()));
        budget.observe(START, 30);
        assert_eq!(budget.take(START), Ok(()));
        budget.observe(START + Duration::from_mins(20), 5);
        assert_eq!(
            budget.take(START + Duration::from_mins(21)),
            Err(START + WINDOW)
        );
        assert_eq!(budget.take(START + WINDOW), Ok(()));
    }

    #[test]
    fn a_refusal_waits_a_window() {
        let mut budget = Budget::new(40, 5);
        let at = START + Duration::from_mins(30);
        budget.refused(at);
        assert_eq!(budget.take(at), Err(at + WINDOW));
        assert_eq!(budget.take(at + WINDOW), Ok(()));
    }
}
