//! The mini player: the main window shrunk to a small always-on-top window
//! that shows only the video playing on screen.
//!
//! The same window and web view are used (no second player to keep in
//! step): [`enter`] records the window's geometry, makes it small and
//! always on top near the bottom-right corner of its screen, and [`leave`]
//! puts everything back. In the page, [`page_js`] pins the main video to
//! the whole window and hides the rest of the page; the app runs it again
//! after each navigation while the mini player is on.

use tao::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};
use tao::window::Window;

/// The mini window's inner size, in logical pixels (16:9).
const SIZE: LogicalSize<f64> = LogicalSize::new(480.0, 270.0);

/// Gap between the mini window and the screen's right and bottom edges, in
/// logical pixels. The bottom one also clears a typical taskbar or panel.
const MARGIN: LogicalSize<f64> = LogicalSize::new(24.0, 72.0);

/// The window's geometry before the mini player, to restore it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Restore {
    size: PhysicalSize<u32>,
    position: Option<PhysicalPosition<i32>>,
    maximized: bool,
}

/// Shrink `window` into the mini player.
///
/// # Arguments
///
/// * `window` - The main window (the caller hides the menu bar).
///
/// # Returns
///
/// What [`leave`] needs to put the window back.
pub fn enter(window: &Window) -> Restore {
    let restore = Restore {
        size: window.inner_size(),
        position: window.outer_position().ok(),
        maximized: window.is_maximized(),
    };
    window.set_maximized(false);
    window.set_inner_size(SIZE);
    if let Some(monitor) = window.current_monitor() {
        let scale = monitor.scale_factor();
        let position = corner(
            monitor.position().to_logical(scale),
            monitor.size().to_logical(scale),
            window.outer_size().to_logical(scale),
        );
        window.set_outer_position(position);
    }
    window.set_always_on_top(true);
    restore
}

/// Put `window` back the way [`enter`] found it.
///
/// # Arguments
///
/// * `window` - The main window (the caller shows the menu bar again).
/// * `restore` - What [`enter`] returned.
pub fn leave(window: &Window, restore: Restore) {
    window.set_always_on_top(false);
    window.set_inner_size(restore.size);
    if let Some(position) = restore.position {
        window.set_outer_position(position);
    }
    window.set_maximized(restore.maximized);
}

/// Where the mini window goes: the bottom-right corner of the monitor, less
/// [`MARGIN`], but never off its top-left.
///
/// # Arguments
///
/// * `monitor_position`, `monitor_size` - The monitor, in logical pixels.
/// * `window_size` - The window's outer size (with its frame).
///
/// # Returns
///
/// The window's outer position.
fn corner(
    monitor_position: LogicalPosition<f64>,
    monitor_size: LogicalSize<f64>,
    window_size: LogicalSize<f64>,
) -> LogicalPosition<f64> {
    let x = monitor_size.width - window_size.width - MARGIN.width;
    let y = monitor_size.height - window_size.height - MARGIN.height;
    LogicalPosition::new(
        monitor_position.x + x.max(0.0),
        monitor_position.y + y.max(0.0),
    )
}

/// JavaScript that turns the page's mini view on or off.
///
/// On: the largest video (a playing one counts four times, so a paused
/// preview does not win) fills the window on black, and every other element
/// is hidden with `visibility` (on each element, not only `html`, as sites
/// set `visibility: visible` on overlays such as YouTube's end screen), so
/// only the video is painted and clickable. The style is a
/// constructed stylesheet, which the site's Content Security Policy does
/// not govern, unlike a `<style>` element. The two `:not(#…)` count as two
/// ids, so the rule outranks the sites' own `!important` video rules,
/// which are written with classes. The video's ancestors lose `transform`,
/// `filter`, `contain` and the like, any of which would make a fixed
/// element fill that ancestor instead of the window (YouTube's player has a
/// `transform`). Off: the style and the marks are removed.
///
/// # Arguments
///
/// * `on` - Turn the mini view on (`true`) or off.
pub fn page_js(on: bool) -> String {
    format!(
        r#"(on => {{
  const MARK = 'data-streamforge-mini';
  const PATH = MARK + '-path';
  const old = window.__appMiniSheet;
  if (old) document.adoptedStyleSheets = document.adoptedStyleSheets.filter(s => s !== old);
  for (const name of [MARK, PATH]) {{
    document.querySelectorAll('[' + name + ']').forEach(e => e.removeAttribute(name));
  }}
  if (!on) return;
  let best = null, bestScore = 0;
  for (const video of document.querySelectorAll('video')) {{
    const rect = video.getBoundingClientRect();
    const score = rect.width * rect.height * (video.paused ? 1 : 4);
    if (score > bestScore) {{ best = video; bestScore = score; }}
  }}
  if (!best) return;
  best.setAttribute(MARK, '');
  for (let e = best.parentElement; e; e = e.parentElement) e.setAttribute(PATH, '');
  const sheet = new CSSStyleSheet();
  sheet.replaceSync(`
    html {{ overflow: hidden !important; background: #000 !important; }}
    html, html * {{ visibility: hidden !important; }}
    [${{PATH}}]:not(#sf-a):not(#sf-b) {{ transform: none !important; filter: none !important;
      perspective: none !important; contain: none !important; will-change: auto !important;
      backdrop-filter: none !important; container-type: normal !important; }}
    video[${{MARK}}]:not(#sf-a):not(#sf-b) {{ visibility: visible !important; position: fixed !important; inset: 0 !important;
      width: 100vw !important; height: 100vh !important; max-width: none !important;
      max-height: none !important; margin: 0 !important; transform: none !important;
      object-fit: contain !important; background: #000 !important; z-index: 2147483647 !important; }}`);
  window.__appMiniSheet = sheet;
  document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
}})({on});"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_to_the_bottom_right_corner() {
        let position = corner(
            LogicalPosition::new(1920.0, 0.0),
            LogicalSize::new(1920.0, 1080.0),
            LogicalSize::new(496.0, 309.0),
        );

        assert_eq!(position, LogicalPosition::new(1920.0 + 1400.0, 699.0));
    }

    #[test]
    fn stays_on_a_screen_smaller_than_the_window() {
        let position = corner(
            LogicalPosition::new(-800.0, 0.0),
            LogicalSize::new(400.0, 300.0),
            LogicalSize::new(496.0, 309.0),
        );

        assert_eq!(position, LogicalPosition::new(-800.0, 0.0));
    }

    #[test]
    fn page_script_switches_on_and_off() {
        let on = page_js(true);
        let off = page_js(false);

        assert!(on.ends_with("})(true);"));
        assert!(off.ends_with("})(false);"));
        // The braces survived `format!` as JavaScript's.
        assert!(on.contains("video[${MARK}]:not(#sf-a):not(#sf-b) { visibility: visible"));
    }
}
