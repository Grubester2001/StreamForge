//! Page zoom steps for the keyboard and mouse wheel on Linux, where wry
//! has no zoom hotkeys (WebView2 has its own on Windows). The steps are
//! the browser's (Edge, Chrome), within [`crate::config::ZOOM_RANGE`].

/// The zoom levels Ctrl+scroll and Ctrl+= / Ctrl+- move between.
pub const STEPS: [f64; 17] = [
    0.25, 0.33, 0.5, 0.67, 0.75, 0.8, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 5.0,
];

/// Two zoom levels this close are the same step (WebKit stores the level
/// as a float, so a step may come back slightly off).
const SAME: f64 = 0.001;

/// The next zoom step from `current`.
///
/// # Arguments
///
/// * `current` - The zoom now (1.0 = 100%); need not be a step.
/// * `larger` - Zoom in (`true`) or out (`false`).
///
/// # Returns
///
/// The nearest step above (or below) `current`, or `current`'s end of
/// [`STEPS`] when there is none.
///
/// # Examples
///
/// ```
/// use streamforge::zoom::step;
///
/// assert_eq!(step(1.0, true), 1.1);
/// assert_eq!(step(1.0, false), 0.9);
/// assert_eq!(step(1.2, true), 1.25);
/// assert_eq!(step(5.0, true), 5.0);
/// ```
pub fn step(current: f64, larger: bool) -> f64 {
    // `copied` turns the iterator's `&f64` items into `f64` values.
    let mut steps = STEPS.iter().copied();
    if larger {
        steps
            .find(|&s| s > current + SAME)
            .unwrap_or(STEPS[STEPS.len() - 1])
    } else {
        steps
            .rev()
            .find(|&s| s < current - SAME)
            .unwrap_or(STEPS[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_stay_inside_the_saved_range() {
        let range = crate::config::ZOOM_RANGE;

        assert_eq!(STEPS[0], *range.start());
        assert_eq!(STEPS[STEPS.len() - 1], *range.end());
        assert!(STEPS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn every_step_is_reached_in_both_directions() {
        let mut zoom = STEPS[0];
        for &expected in &STEPS[1..] {
            zoom = step(zoom, true);
            assert_eq!(zoom, expected);
        }
        for &expected in STEPS[..STEPS.len() - 1].iter().rev() {
            zoom = step(zoom, false);
            assert_eq!(zoom, expected);
        }
    }

    #[test]
    fn a_level_off_the_steps_moves_to_the_nearest_one() {
        assert_eq!(step(1.0000001, true), 1.1);
        assert_eq!(step(0.9999999, false), 0.9);
        assert_eq!(step(1.3, false), 1.25);
        assert_eq!(step(0.1, false), 0.25);
        assert_eq!(step(9.0, true), 5.0);
    }
}
