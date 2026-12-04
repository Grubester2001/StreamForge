//! Main window: creation, restoring size/position, and remembering them.
//!
//! ORIGIN: ai_youtube_music's src/window.rs, which ports `createMainWindow()`
//! from pear-desktop. The off-screen check and the debounced saving are
//! unchanged; the quoted JavaScript below is that app's original code.

use crate::config::{Config, WindowPosition, WindowSize};
use std::time::{Duration, Instant};
use tao::dpi::{LogicalPosition, LogicalSize};
use tao::event_loop::EventLoopWindowTarget;
use tao::monitor::MonitorHandle;
use tao::window::{Icon, Window, WindowBuilder};

/// Window title until the page sets one, and the tray tooltip prefix.
pub const APP_NAME: &str = "StreamForge";

/// Small enough for a corner "mini player" with always-on-top, large
/// enough that YouTube's layout does not break.
const MIN_SIZE: LogicalSize<f64> = LogicalSize::new(400.0, 300.0);

/// Wait 600 ms after the last move/resize before saving, so dragging does
/// not cause a disk write on every pixel.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(600);

/// Build the main window from the saved config.
///
/// # Arguments
///
/// * `target` - The event loop the window belongs to.
/// * `cfg` - Saved size, position, title and options.
///
/// # Returns
///
/// The window, still hidden.
///
/// # Errors
///
/// Returns the OS error if the window cannot be created.
pub fn create<T: 'static>(
    target: &EventLoopWindowTarget<T>,
    cfg: &Config,
) -> Result<Window, tao::error::OsError> {
    let window = with_icons(WindowBuilder::new())
        .with_title(
            cfg.options()
                .custom_window_title
                .as_deref()
                .unwrap_or(APP_NAME),
        )
        .with_inner_size(LogicalSize::new(
            cfg.window_size().width,
            cfg.window_size().height,
        ))
        .with_min_inner_size(MIN_SIZE)
        // Shown later, once the web view exists, if `options.appVisible` is
        // true, so the user never sees an empty window.
        .with_visible(false)
        .with_always_on_top(cfg.options().always_on_top)
        .build(target)?;

    restore_geometry(target, &window, cfg);

    if cfg.window_maximized() {
        window.set_maximized(true);
    }
    Ok(window)
}

/// An extra window (e.g. an extension's settings), with the app icons.
/// Created hidden; the caller shows it once its content exists.
///
/// # Arguments
///
/// * `target` - The event loop that owns the window.
/// * `title` - The title bar text.
/// * `width`, `height` - The initial inner size, in logical pixels.
/// * `resizable` - Whether it can be resized and maximized.
///
/// # Returns
///
/// The window, or `None` if the system refused it (logged).
pub fn create_secondary<T: 'static>(
    target: &EventLoopWindowTarget<T>,
    title: &str,
    width: f64,
    height: f64,
    resizable: bool,
) -> Option<Window> {
    with_icons(WindowBuilder::new())
        .with_title(title)
        .with_inner_size(LogicalSize::new(width, height))
        .with_resizable(resizable)
        .with_maximizable(resizable)
        .with_visible(false)
        .build(target)
        .map_err(|e| log::warn!(target: "window", "could not create {title:?}: {e}"))
        .ok()
}

/// The square app icon: the taskbar, Alt+Tab and the Linux dock.
const TASKBAR_ICON_PNG: &[u8] = include_bytes!("../assets/taskbar-icon.png");

/// The gear icon in the title bar (Windows only; Windows is the one
/// platform where the title bar and the taskbar can show different icons).
#[cfg(windows)]
const TITLE_BAR_ICON_PNG: &[u8] = include_bytes!("../assets/window-icon.png");

/// Give a window builder the app icons.
///
/// On Windows the title bar shows the gear and the taskbar the square
/// icon. Elsewhere a window has one icon, which docks and taskbars show,
/// so it is the square one.
fn with_icons(builder: WindowBuilder) -> WindowBuilder {
    #[cfg(windows)]
    {
        // An extension trait: importing it adds `with_taskbar_icon` to
        // `WindowBuilder`, a bit like a mixin in Python.
        use tao::platform::windows::WindowBuilderExtWindows;
        builder
            .with_window_icon(decode_icon(TITLE_BAR_ICON_PNG))
            .with_taskbar_icon(decode_icon(TASKBAR_ICON_PNG))
    }
    #[cfg(not(windows))]
    {
        builder.with_window_icon(decode_icon(TASKBAR_ICON_PNG))
    }
}

/// Decode a PNG embedded at compile time into a window icon.
fn decode_icon(png: &[u8]) -> Option<Icon> {
    let img = image::load_from_memory(png).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).ok()
}

/// "Is the saved position still on a screen?" Port of pear-desktop's check:
///
/// ```js
/// const display = screen.getDisplayNearestPoint(position);
/// const primary = screen.getPrimaryDisplay();
/// const c = is.windows() ? primary.scaleFactor / display.scaleFactor : 1;
/// const w = Math.floor(size.width * c), h = Math.floor(size.height * c);
/// if (x + w/2 < display.x - 8 || x + w/2 > display.x + display.width ||
///     y < display.y - 8     || y + h/2 > display.y + display.height) {
///   // off-screen: keep the OS default position
/// } else {
///   win.setSize(w, h); win.setPosition(x, y);
/// }
/// ```
///
/// This matters when a monitor was unplugged since the last run: without
/// it the window could open somewhere you cannot see it.
///
/// DIFFERENCE: the original picks the monitor nearest the window's
/// **top-left corner**. On Windows that corner is often a few pixels outside
/// its own screen (snapped or maximized windows sit at about `x = -7`/`-8`
/// because of invisible borders). With a second monitor to the left, the
/// corner then belongs to the *wrong* screen, and the check rejects a
/// perfectly visible position. We pick the monitor nearest the window's
/// **center** instead; the on-screen test itself is unchanged.
fn restore_geometry<T: 'static>(target: &EventLoopWindowTarget<T>, window: &Window, cfg: &Config) {
    let WindowPosition { x, y } = cfg.window_position();
    let center_x = x + cfg.window_size().width / 2.0;
    let center_y = y + cfg.window_size().height / 2.0;
    let Some(display) = nearest_monitor(target, center_x, center_y) else {
        return;
    };
    let primary_scale = target.primary_monitor().map_or(1.0, |m| m.scale_factor());

    let c = if cfg!(windows) {
        primary_scale / display.scale_factor()
    } else {
        1.0
    };
    let w = (cfg.window_size().width * c).floor();
    let h = (cfg.window_size().height * c).floor();

    let (dx, dy, dw, dh) = logical_bounds(&display);
    let offscreen =
        x + w / 2.0 < dx - 8.0 || x + w / 2.0 > dx + dw || y < dy - 8.0 || y + h / 2.0 > dy + dh;

    if offscreen {
        log::warn!(
            target: "window", "saved position ({x}, {y}) size ({w}x{h}) is off-screen for monitor \
             ({dx}, {dy}, {dw}x{dh}); using the default position"
        );
    } else {
        window.set_inner_size(LogicalSize::new(w, h));
        window.set_outer_position(LogicalPosition::new(x, y));
    }
}

/// A monitor's bounds in logical pixels: (x, y, width, height).
/// Electron's `display.bounds` is in logical units ("DIPs"); tao reports
/// physical pixels, so convert.
fn logical_bounds(m: &MonitorHandle) -> (f64, f64, f64, f64) {
    let scale = m.scale_factor();
    let pos = m.position().to_logical::<f64>(scale);
    let size = m.size().to_logical::<f64>(scale);
    (pos.x, pos.y, size.width, size.height)
}

/// Equivalent of `screen.getDisplayNearestPoint()`: the monitor containing
/// the point, or else the one whose edge is closest to it.
///
/// TIE-BREAK: a point exactly as far from two monitors (e.g. in the gap of
/// a non-rectangular layout) prefers the **primary** monitor, so the result
/// does not depend on the order the OS happens to list monitors in.
fn nearest_monitor<T: 'static>(
    target: &EventLoopWindowTarget<T>,
    x: f64,
    y: f64,
) -> Option<MonitorHandle> {
    let primary = target.primary_monitor();
    let is_primary = |m: &MonitorHandle| primary.as_ref() == Some(m);
    let distance = |m: &MonitorHandle| {
        let (mx, my, mw, mh) = logical_bounds(m);
        let dx = (mx - x).max(0.0).max(x - (mx + mw));
        let dy = (my - y).max(0.0).max(y - (my + mh));
        dx * dx + dy * dy // 0 when the point is inside
    };
    target
        .available_monitors()
        .min_by(|a, b| {
            distance(a)
                .total_cmp(&distance(b))
                // Equal distance: the primary sorts first (`true` > `false`, so compare b to a).
                .then_with(|| is_primary(b).cmp(&is_primary(a)))
        })
        .or(primary)
}

/// True while the window covers the screen for a fullscreen video.
fn is_fullscreen(window: &Window) -> bool {
    window.fullscreen().is_some()
}

/// Tracks window moves/resizes and writes them to the config after
/// [`SAVE_DEBOUNCE`] of quiet.
#[derive(Default)]
pub struct GeometrySaver {
    /// When the pending save should happen, if one is pending.
    deadline: Option<Instant>,
    /// Last maximized state we saw, to detect changes.
    last_maximized: Option<bool>,
    /// A moved-to position not yet written into the config. See [`Self::on_moved`].
    pending_position: Option<WindowPosition>,
}

impl GeometrySaver {
    /// Call on `WindowEvent::Moved`.
    ///
    /// RACE: when you maximize, Windows first *moves* the window to
    /// `(-8, -8)` (the frame hangs just off-screen) and only then reports it
    /// as maximized. So `is_maximized()` can still be false here for that
    /// move. To avoid saving the bogus position, the position is only held as
    /// *pending*. [`Self::on_resized`] throws it away if the window turned
    /// out to be maximizing, and [`Self::commit`] only applies it if the
    /// window is still not maximized when the debounce expires.
    pub fn on_moved(&mut self, window: &Window) {
        if window.is_maximized() || window.is_minimized() || is_fullscreen(window) {
            return;
        }
        if let Ok(pos) = window.outer_position() {
            let pos = pos.to_logical::<f64>(window.scale_factor());
            self.pending_position = Some(WindowPosition { x: pos.x, y: pos.y });
            self.schedule();
        }
    }

    /// Move the pending position (if any) into the config, unless the window
    /// is maximized or minimized by now. Call before every config save.
    pub fn commit(&mut self, window: &Window, cfg: &mut Config) {
        if let Some(pos) = self.pending_position.take()
            && !window.is_maximized()
            && !window.is_minimized()
            && !is_fullscreen(window)
        {
            cfg.set_window_position(pos);
        }
    }

    /// Call on `WindowEvent::Resized`.
    ///
    /// A change in maximized state is saved straight away; the size is only
    /// remembered while *not* maximized, so un-maximizing restores the size
    /// you had before.
    ///
    /// Returns `true` if the config must be saved right now.
    pub fn on_resized(&mut self, window: &Window, cfg: &mut Config) -> bool {
        if window.is_minimized() {
            return false; // minimizing reports a 0x0 size, so ignore it
        }
        // A fullscreen video is temporary: keep the windowed geometry.
        if is_fullscreen(window) {
            return false;
        }
        let maximized = window.is_maximized();
        let mut save_now = false;
        if self.last_maximized != Some(maximized) {
            self.last_maximized = Some(maximized);
            if maximized {
                // The move just before this was caused by maximizing; drop it.
                self.pending_position = None;
            }
            if cfg.set_window_maximized(maximized) {
                save_now = true;
            }
        }
        if !maximized {
            let size = window.inner_size().to_logical::<f64>(window.scale_factor());
            cfg.set_window_size(WindowSize {
                width: size.width,
                height: size.height,
            });
            self.schedule();
        }
        save_now
    }

    fn schedule(&mut self) {
        self.deadline = Some(Instant::now() + SAVE_DEBOUNCE);
    }

    /// Like [`schedule`](Self::schedule) but callable from outside, for
    /// other config changes that should be batched (e.g. the resume URL).
    pub fn request_save(&mut self) {
        self.schedule();
    }

    /// When the event loop should wake up next to perform a save.
    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    /// Returns `true` (and clears the timer) when the debounce has expired.
    pub fn take_due(&mut self) -> bool {
        match self.deadline {
            Some(d) if Instant::now() >= d => {
                self.deadline = None;
                true
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icons_decode() {
        assert!(decode_icon(TASKBAR_ICON_PNG).is_some());
        #[cfg(windows)]
        assert!(decode_icon(TITLE_BAR_ICON_PNG).is_some());
    }

    #[test]
    fn invalid_png_gives_no_icon() {
        assert!(decode_icon(b"not a png").is_none());
    }
}
