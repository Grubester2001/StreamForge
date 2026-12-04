//! Two sites side by side: where each pane goes, and where the divider
//! between them moves when dragged.
//!
//! On Windows the app places the two web views itself and leaves a gap
//! between them, the divider, which the window sees mouse presses on
//! (src/app.rs). On Linux a GTK `Paned` does both, and this module only
//! keeps its divider in range.

use std::ops::RangeInclusive;

/// The share of the width the left pane may take: 20% to 80%, so neither
/// pane becomes too narrow to use.
pub const RATIO_RANGE: RangeInclusive<f64> = 0.2..=0.8;

/// The divider's width, in logical pixels.
pub const DIVIDER: f64 = 6.0;

/// Where the panes go, in physical pixels from the left of the window's
/// client area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Panes {
    /// The left pane's width (it starts at 0).
    pub left: u32,
    /// Where the right pane starts.
    pub right_x: u32,
    /// The right pane's width.
    pub right: u32,
}

/// `ratio` inside [`RATIO_RANGE`]; a value that is not a number (a
/// hand-edited config) becomes an even split.
///
/// # Examples
///
/// ```
/// use streamforge::split::clamp_ratio;
///
/// assert_eq!(clamp_ratio(0.6), 0.6);
/// assert_eq!(clamp_ratio(0.95), 0.8);
/// assert_eq!(clamp_ratio(f64::NAN), 0.5);
/// ```
pub fn clamp_ratio(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio.clamp(*RATIO_RANGE.start(), *RATIO_RANGE.end())
    } else {
        0.5
    }
}

/// The panes for a client area `width` wide.
///
/// # Arguments
///
/// * `width` - The client area's width, in physical pixels.
/// * `ratio` - The left pane's share of the width beside the divider.
/// * `divider` - The divider's width, in physical pixels.
///
/// # Returns
///
/// The two panes, which with the divider fill `width` exactly.
pub fn panes(width: u32, ratio: f64, divider: u32) -> Panes {
    let usable = width.saturating_sub(divider);
    // `as` from a float rounds toward zero and saturates; the value is in
    // 0..=usable here, as the ratio is clamped.
    let left = (f64::from(usable) * clamp_ratio(ratio)).round() as u32;
    Panes {
        left,
        right_x: left + divider,
        right: usable - left,
    }
}

/// The ratio that puts the divider's middle at `x`.
///
/// # Arguments
///
/// * `x` - The pointer's position from the left of the client area, in
///   physical pixels.
/// * `width` - The client area's width, in physical pixels.
/// * `divider` - The divider's width, in physical pixels.
pub fn ratio_at(x: f64, width: u32, divider: u32) -> f64 {
    let usable = f64::from(width.saturating_sub(divider)).max(1.0);
    clamp_ratio((x - f64::from(divider) / 2.0) / usable)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panes_and_divider_fill_the_width() {
        let panes = panes(1006, 0.5, 6);

        assert_eq!(
            panes,
            Panes {
                left: 500,
                right_x: 506,
                right: 500
            }
        );
        assert_eq!(panes.right_x + panes.right, 1006);
    }

    #[test]
    fn neither_pane_gets_too_narrow() {
        assert_eq!(panes(1006, 0.0, 6).left, 200);
        assert_eq!(panes(1006, 1.0, 6).right, 200);
        assert_eq!(panes(1006, f64::INFINITY, 6).left, 500);
    }

    #[test]
    fn a_tiny_window_does_not_underflow() {
        let panes = panes(4, 0.5, 6);

        assert_eq!(panes.left + panes.right, 0);
    }

    #[test]
    fn dragging_puts_the_divider_under_the_pointer() {
        let ratio = ratio_at(703.0, 1006, 6);

        assert!((ratio - 0.7).abs() < 1e-9);
        assert_eq!(panes(1006, ratio, 6).right_x, 706);
        assert_eq!(ratio_at(5.0, 1006, 6), 0.2);
        assert_eq!(ratio_at(1000.0, 1006, 6), 0.8);
    }
}
