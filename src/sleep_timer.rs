//! The tray's sleep timer: pause playback after a chosen number of minutes.
//!
//! Only the timing lives here, so it can be tested without a window; the
//! app (src/app.rs) wakes the event loop at [`SleepTimer::deadline`] and
//! pauses every site once [`SleepTimer::take_due`] says so.

use std::time::{Duration, Instant};

/// The lengths the tray offers, in minutes.
pub const CHOICES: [u32; 4] = [15, 30, 60, 90];

/// A running or stopped sleep timer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SleepTimer {
    /// The chosen length and when it runs out; `None` while off.
    running: Option<(u32, Instant)>,
}

impl SleepTimer {
    /// Start the timer for `minutes` from `now`, or stop it with `None`.
    /// Choosing a length again restarts it.
    ///
    /// # Arguments
    ///
    /// * `minutes` - How long until playback pauses, or `None` for off.
    /// * `now` - The current time (a parameter, so tests control it).
    pub fn set(&mut self, minutes: Option<u32>, now: Instant) {
        self.running = minutes.map(|m| (m, now + Duration::from_secs(u64::from(m) * 60)));
    }

    /// The chosen length in minutes, or `None` while off.
    pub fn minutes(&self) -> Option<u32> {
        self.running.map(|(minutes, _)| minutes)
    }

    /// When the event loop must wake up to pause playback.
    pub fn deadline(&self) -> Option<Instant> {
        self.running.map(|(_, deadline)| deadline)
    }

    /// Whether the time is up at `now`; if so the timer is switched off, so
    /// it fires only once.
    ///
    /// # Arguments
    ///
    /// * `now` - The current time.
    ///
    /// # Returns
    ///
    /// `true` exactly once, when the deadline has passed.
    pub fn take_due(&mut self, now: Instant) -> bool {
        // `take_if` empties the `Option` only when the closure says so,
        // and hands back what it took.
        self.running
            .take_if(|(_, deadline)| now >= *deadline)
            .is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_off() {
        let timer = SleepTimer::default();

        assert_eq!(timer.minutes(), None);
        assert_eq!(timer.deadline(), None);
    }

    #[test]
    fn fires_once_after_the_chosen_minutes() {
        let start = Instant::now();
        let mut timer = SleepTimer::default();

        timer.set(Some(15), start);

        assert_eq!(timer.deadline(), Some(start + Duration::from_secs(15 * 60)));
        assert!(!timer.take_due(start + Duration::from_secs(14 * 60 + 59)));
        assert!(timer.take_due(start + Duration::from_secs(15 * 60)));
        assert!(!timer.take_due(start + Duration::from_secs(16 * 60)));
        assert_eq!(timer.minutes(), None);
    }

    #[test]
    fn choosing_again_restarts_and_off_stops() {
        let start = Instant::now();
        let mut timer = SleepTimer::default();
        timer.set(Some(30), start);

        let later = start + Duration::from_secs(20 * 60);
        timer.set(Some(30), later);

        assert_eq!(timer.deadline(), Some(later + Duration::from_secs(30 * 60)));
        timer.set(None, later);
        assert!(!timer.take_due(later + Duration::from_secs(3600)));
    }
}
