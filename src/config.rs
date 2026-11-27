//! Persistent configuration.
//!
//! One JSON file at `%APPDATA%\duostream\config.json`, written on
//! window moves (debounced) and on exit. Every struct keeps unknown keys in
//! an `extra` map, so hand-edited values and settings from newer versions
//! survive a save.
//!
//! Layout:
//!
//! ```json
//! {
//!   "window-size": { "width": 1280, "height": 760 },
//!   "window-maximized": false,
//!   "window-position": { "x": -1, "y": -1 },
//!   "platform": "youtube",
//!   "options": { "tray": true, ... },
//!   "shortcuts": { "mediaKeys": true },
//!   "youtube": { "lastUrl": "...", "adblock": true, "improvedTube": true },
//!   "twitch": { "lastUrl": "...", "adblock": { "enabled": true, ... } }
//! }
//! ```
//!
//! Each platform gets its own top-level section, see src/platform/mod.rs.

use crate::platform::Platform;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Folder name used under the OS config / data directories.
pub const APP_DIR_NAME: &str = "duostream";

/// Folder name used before the app was renamed to Duostream (1.0.x).
const LEGACY_APP_DIR_NAME: &str = "ai_youtube_twitch";

/// Zoom levels WebView2 accepts: 25% to 500%, the same limits as Edge.
pub const ZOOM_RANGE: std::ops::RangeInclusive<f64> = 0.25..=5.0;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Last non-maximized window size, in logical pixels.
    #[serde(rename = "window-size")]
    pub window_size: WindowSize,

    /// Whether the window was maximized when last closed.
    #[serde(rename = "window-maximized")]
    pub window_maximized: bool,

    /// Last window position, in logical pixels. `(-1, -1)` means "let the OS
    /// decide"; it is run through the off-screen check on startup anyway.
    #[serde(rename = "window-position")]
    pub window_position: WindowPosition,

    /// Which site to open on start (a [`Platform::id`]); follows the site
    /// last used. Kept as a string so a value this build does not know
    /// falls back to YouTube instead of making the whole file invalid.
    pub platform: String,

    pub options: Options,

    pub shortcuts: ShortcutsConfig,

    pub youtube: YouTubeConfig,

    pub twitch: TwitchConfig,

    /// Any other top-level keys (preserved on save, otherwise ignored).
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            window_size: WindowSize::default(),
            window_maximized: false,
            window_position: WindowPosition::default(),
            platform: Platform::YouTube.id().to_owned(),
            options: Options::default(),
            shortcuts: ShortcutsConfig::default(),
            youtube: YouTubeConfig::default(),
            twitch: TwitchConfig::default(),
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct WindowSize {
    pub width: f64,
    pub height: f64,
}

impl Default for WindowSize {
    /// Room for a 16:9 video plus YouTube's side column.
    fn default() -> Self {
        Self {
            width: 1280.0,
            height: 760.0,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct WindowPosition {
    pub x: f64,
    pub y: f64,
}

impl Default for WindowPosition {
    fn default() -> Self {
        Self { x: -1.0, y: -1.0 }
    }
}

/// General app settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    /// Show a tray icon (playback controls, show/hide, quit).
    pub tray: bool,

    /// With `tray` on, the window's X button hides the window to the tray
    /// instead of quitting, and playback keeps going in the background.
    /// Off by default: closing the window quits and stops the video.
    pub close_to_tray: bool,

    /// Show the window at startup. When false the app starts hidden in the
    /// tray (only useful together with `tray`).
    pub app_visible: bool,

    /// Keep the window above all others (handy for watching while working).
    pub always_on_top: bool,

    /// Pass `--disable-gpu` to the browser engine.
    pub disable_hardware_acceleration: bool,

    /// Left-clicking the tray icon toggles play/pause instead of showing or
    /// hiding the window.
    pub tray_click_play_pause: bool,

    /// Re-open the last watched video on start instead of the home page.
    pub resume_on_start: bool,

    /// Proxy server, e.g. `socks5://127.0.0.1:1080`. Empty = no proxy.
    pub proxy: String,

    /// Send a fixed desktop-Chrome User-Agent, in case Google's sign-in
    /// refuses the embedded browser ("this browser may not be secure").
    pub override_user_agent: bool,

    /// If set, the window title is fixed to this string instead of following
    /// the page title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_window_title: Option<String>,

    /// Page zoom (1.0 = 100%), changed with Ctrl+scroll, Ctrl+= / Ctrl+- and
    /// reset with Ctrl+0. WebView2 forgets zoom on restart, so it is stored
    /// here. Clamped to [`ZOOM_RANGE`] on load.
    pub zoom_factor: f64,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            tray: true,
            close_to_tray: false,
            app_visible: true,
            always_on_top: false,
            disable_hardware_acceleration: false,
            tray_click_play_pause: false,
            resume_on_start: false,
            proxy: String::new(),
            override_user_agent: false,
            custom_window_title: None,
            zoom_factor: 1.0,
            extra: Map::new(),
        }
    }
}

/// Global media keys (see src/media_keys.rs).
///
/// On by default because a WebView2 window does not reliably receive the
/// hardware media keys. Set `mediaKeys` to `false` if another player should
/// own them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShortcutsConfig {
    pub media_keys: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        Self {
            media_keys: true,
            extra: Map::new(),
        }
    }
}

/// `youtube` section.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct YouTubeConfig {
    /// URL of the last video that started playing, used by
    /// `options.resumeOnStart`. Updated automatically.
    pub last_url: String,

    /// Strip ads from YouTube's player data (src/platform/youtube/adblock.js).
    /// On by default. YouTube changes its player often, so if videos stop
    /// loading, try setting this to `false`.
    pub adblock: bool,

    /// Run the bundled ImprovedTube browser extension on YouTube (see
    /// src/extensions.rs). Its own settings are changed in its settings
    /// window (menu bar → Settings → ImprovedTube…), not here.
    pub improved_tube: bool,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for YouTubeConfig {
    fn default() -> Self {
        Self {
            last_url: String::new(),
            adblock: true,
            improved_tube: true,
            extra: Map::new(),
        }
    }
}

/// `twitch` section.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TwitchConfig {
    /// URL of the last stream / video watched, used by
    /// `options.resumeOnStart`. Updated automatically.
    pub last_url: String,

    /// The ad blocker (src/twitch_adblock), with all of its tunables.
    pub adblock: crate::twitch_adblock::Options,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Folder for the app's machine-local data: the web view profile, unpacked
/// extensions and logs. `%LOCALAPPDATA%\duostream` on Windows
/// (`~/.local/share/duostream` on Linux); the current folder if the
/// OS reports none.
pub fn data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
}

/// Move the folders from before the rename (`ai_youtube_twitch`) to their
/// new names, so the config, sign-ins and logs carry over.
///
/// Must run before anything opens files in those folders (the log file,
/// the web view profile).
///
/// # Returns
///
/// One entry per folder that needed moving: the new path on success, or
/// the error if the move failed (the old folder is then left in place).
pub fn migrate_legacy_dirs() -> Vec<io::Result<PathBuf>> {
    // `.into_iter().flatten()` skips the `None`s, like filtering out
    // `None` values in a Python list comprehension.
    [dirs::config_dir(), dirs::data_local_dir()]
        .into_iter()
        .flatten()
        .filter_map(|base| migrate_dir(&base))
        .collect()
}

/// Rename `base/ai_youtube_twitch` to `base/duostream` if only the old one
/// exists. `None` when there is nothing to move.
fn migrate_dir(base: &Path) -> Option<io::Result<PathBuf>> {
    let legacy = base.join(LEGACY_APP_DIR_NAME);
    let current = base.join(APP_DIR_NAME);
    if current.exists() || !legacy.is_dir() {
        return None;
    }
    Some(fs::rename(&legacy, &current).map(|()| current))
}

impl Config {
    /// `%APPDATA%\duostream\config.json` on Windows
    /// (`~/.config/duostream/config.json` on Linux).
    pub fn path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_DIR_NAME)
            .join("config.json")
    }

    /// Load the config, falling back to defaults when the file is missing.
    ///
    /// A corrupt file is **not** silently overwritten: it is renamed to
    /// `config.json.bak` so hand edits are not lost, and defaults are used.
    pub fn load() -> Self {
        let path = Self::path();
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(cfg) => cfg,
                Err(err) => {
                    log::warn!(
                        target: "config", "{} is invalid ({err}); using defaults",
                        path.display()
                    );
                    let _ = fs::rename(&path, path.with_extension("json.bak"));
                    Self::default()
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => Self::default(),
            Err(err) => {
                log::warn!(
                    target: "config", "cannot read {}: {err}; using defaults",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// Write the config to disk via a temp file + rename, so a crash
    /// mid-write never leaves a half-written config.json.
    pub fn save(&self) -> io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, &path)
    }

    /// The platform to start on. Unknown ids fall back to YouTube.
    pub fn platform(&self) -> Platform {
        Platform::from_id(&self.platform).unwrap_or_else(|| {
            log::warn!(
                target: "config", "unknown platform {:?}; using YouTube",
                self.platform
            );
            Platform::YouTube
        })
    }

    /// The saved zoom, made safe to apply: hand-edited nonsense (NaN, 0,
    /// 50, ...) is clamped into [`ZOOM_RANGE`] or reset to 100%.
    pub fn zoom(&self) -> f64 {
        let z = self.options.zoom_factor;
        if z.is_finite() {
            z.clamp(*ZOOM_RANGE.start(), *ZOOM_RANGE.end())
        } else {
            1.0
        }
    }

    /// Where `platform`'s resume URL is stored.
    pub fn last_url_mut(&mut self, platform: Platform) -> &mut String {
        match platform {
            Platform::YouTube => &mut self.youtube.last_url,
            Platform::Twitch => &mut self.twitch.last_url,
        }
    }

    /// The URL to open at startup.
    pub fn start_url(&self) -> String {
        let platform = self.platform();
        let last = match platform {
            Platform::YouTube => &self.youtube.last_url,
            Platform::Twitch => &self.twitch.last_url,
        };
        // Only resume URLs that still belong to that platform, so a
        // hand-edited value cannot point the app at another site.
        let resumable = url::Url::parse(last)
            .ok()
            .and_then(|u| u.host_str().map(|h| platform.owns_host(h)))
            .unwrap_or(false);
        if self.options.resume_on_start && resumable {
            last.clone()
        } else {
            platform.home_url().to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty temp folder unique to `name`.
    fn temp_base(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("duostream_test_migrate_{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn migrate_moves_legacy_folder() {
        let base = temp_base("moves");
        fs::create_dir(base.join(LEGACY_APP_DIR_NAME)).unwrap();
        fs::write(base.join(LEGACY_APP_DIR_NAME).join("config.json"), "{}").unwrap();

        let moved = migrate_dir(&base).expect("needs moving").unwrap();

        assert_eq!(moved, base.join(APP_DIR_NAME));
        assert!(moved.join("config.json").is_file());
        assert!(!base.join(LEGACY_APP_DIR_NAME).exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn migrate_keeps_existing_new_folder() {
        let base = temp_base("keeps");
        fs::create_dir(base.join(LEGACY_APP_DIR_NAME)).unwrap();
        fs::create_dir(base.join(APP_DIR_NAME)).unwrap();

        assert!(migrate_dir(&base).is_none());
        assert!(base.join(LEGACY_APP_DIR_NAME).exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn migrate_without_legacy_folder_does_nothing() {
        let base = temp_base("nothing");
        assert!(migrate_dir(&base).is_none());
        assert!(!base.join(APP_DIR_NAME).exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn defaults() {
        let json = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(json["window-size"]["width"], 1280.0);
        assert_eq!(json["platform"], "youtube");
        assert_eq!(json["options"]["tray"], true);
        assert_eq!(json["options"]["closeToTray"], false);
        assert_eq!(json["shortcuts"]["mediaKeys"], true);
        assert_eq!(json["youtube"]["adblock"], true);
        assert_eq!(json["youtube"]["improvedTube"], true);
        assert_eq!(json["twitch"]["adblock"]["enabled"], true);
        assert_eq!(json["twitch"]["adblock"]["backupPlayerTypes"][0], "embed");
    }

    #[test]
    fn unknown_keys_survive_round_trip() {
        let src = r#"{ "options": { "tray": false, "future": [1] }, "twitch": { "x": 1 }, "youtube": { "y": 2 } }"#;
        let cfg: Config = serde_json::from_str(src).unwrap();
        assert!(!cfg.options.tray);
        let back = serde_json::to_value(&cfg).unwrap();
        assert_eq!(back["options"]["future"][0], 1);
        assert_eq!(back["twitch"]["x"], 1);
        assert_eq!(back["youtube"]["y"], 2);
    }

    #[test]
    fn unknown_platform_falls_back() {
        let cfg: Config = serde_json::from_str(r#"{ "platform": "kick" }"#).unwrap();
        assert_eq!(cfg.platform(), Platform::YouTube);
        assert_eq!(cfg.platform, "kick"); // kept as-is for a newer build
    }

    #[test]
    fn zoom_is_sanitised() {
        let mut cfg = Config::default();
        assert_eq!(cfg.zoom(), 1.0);
        cfg.options.zoom_factor = 50.0;
        assert_eq!(cfg.zoom(), 5.0);
        cfg.options.zoom_factor = 0.0;
        assert_eq!(cfg.zoom(), 0.25);
        cfg.options.zoom_factor = f64::NAN;
        assert_eq!(cfg.zoom(), 1.0);
    }

    #[test]
    fn start_url_resumes_only_youtube_urls() {
        let mut cfg = Config::default();
        cfg.youtube.last_url = "https://www.youtube.com/watch?v=abc".into();
        assert_eq!(cfg.start_url(), "https://www.youtube.com/");
        cfg.options.resume_on_start = true;
        assert_eq!(cfg.start_url(), "https://www.youtube.com/watch?v=abc");
        cfg.youtube.last_url = "https://evil.example/".into();
        assert_eq!(cfg.start_url(), "https://www.youtube.com/");
    }

    #[test]
    fn start_url_follows_platform() {
        let mut cfg = Config {
            platform: "twitch".into(),
            ..Config::default()
        };
        assert_eq!(cfg.start_url(), "https://www.twitch.tv/");
        cfg.options.resume_on_start = true;
        *cfg.last_url_mut(Platform::Twitch) = "https://www.twitch.tv/somechannel".into();
        assert_eq!(cfg.start_url(), "https://www.twitch.tv/somechannel");
        // A YouTube URL is not resumed as the Twitch page.
        *cfg.last_url_mut(Platform::Twitch) = "https://www.youtube.com/watch?v=abc".into();
        assert_eq!(cfg.start_url(), "https://www.twitch.tv/");
    }
}
