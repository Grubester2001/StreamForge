//! When a web view's page process dies (it crashed, or used too much
//! memory), the app reloads the page, as a browser offers to. A page that
//! dies again at once is not reloaded forever: [`ReloadBudget`] allows a
//! few reloads a minute.
//!
//! The app watches for this on Linux, where WebKitGTK reports it
//! (src/main.rs: `add_crash_recovery`).

use std::time::{Duration, Instant};

/// How many reloads a view gets within [`ReloadBudget::WINDOW`].
const MAX_RELOADS: u32 = 3;

/// A view's allowance of reloads after its page process died.
///
/// (It is `Copy`, like a small tuple, so it fits in a `Cell` that a signal
/// handler can update without `mut`.)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReloadBudget {
    /// When the current minute began: the first reload in it.
    window_start: Option<Instant>,
    /// Reloads since then.
    reloads: u32,
}

impl ReloadBudget {
    /// The span over which a view's three reloads are counted.
    pub const WINDOW: Duration = Duration::from_secs(60);

    /// Whether to reload after the page process died at `now`, counting
    /// the reload if so.
    ///
    /// # Arguments
    ///
    /// * `now` - When the process died.
    ///
    /// # Returns
    ///
    /// `true` for the first three deaths in a minute, `false` after that
    /// until the minute is over.
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Instant;
    /// use streamforge::recovery::ReloadBudget;
    ///
    /// let mut budget = ReloadBudget::default();
    /// let now = Instant::now();
    /// assert!(budget.try_reload(now));
    /// ```
    pub fn try_reload(&mut self, now: Instant) -> bool {
        let in_window = self
            .window_start
            .is_some_and(|start| now.saturating_duration_since(start) < Self::WINDOW);
        if !in_window {
            self.window_start = Some(now);
            self.reloads = 0;
        }
        if self.reloads >= MAX_RELOADS {
            return false;
        }
        self.reloads += 1;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_reloads_a_minute_then_none_until_it_is_over() {
        let mut budget = ReloadBudget::default();
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);

        let allowed: Vec<bool> = [0, 5, 10, 20, 59]
            .into_iter()
            .map(|seconds| budget.try_reload(at(seconds)))
            .collect();

        assert_eq!(allowed, [true, true, true, false, false]);
        assert!(budget.try_reload(at(60)));
    }
}
