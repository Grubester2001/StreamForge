//! Persistent configuration.
//!
//! One JSON file at `%APPDATA%\streamforge\config.json`, written on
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
//!   "youtube": { "lastUrl": "...", "adblock": true, "improvedTube": true,
//!                "sponsorBlock": true },
//!   "twitch": { "lastUrl": "...", "adblock": { "enabled": true, ... },
//!               "betterTtv": false },
//!   "kick": { "lastUrl": "..." },
//!   "rumble": { "lastUrl": "..." },
//!   "pluto": { "lastUrl": "..." },
//!   "pandora": { "lastUrl": "..." }, "iheartradio": { "lastUrl": "..." },
//!   "seeburg": { "lastUrl": "..." },
//!   "jellyfin": { "servers": ["http://192.168.1.20:8096"], "lastUrl": "..." },
//!   "filterLists": { "enabled": true, "lists": ["https://easylist.to/..."] }
//! }
//! ```
//!
//! Each platform gets its own top-level section, see src/platform/mod.rs.

use crate::extensions::Bundled;
use crate::platform::Platform;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Folder name used under the OS config / data directories.
pub const APP_DIR_NAME: &str = "streamforge";

/// Folder names the app used before, newest first: `duostream` (1.1.x)
/// and `ai_youtube_twitch` (up to 1.0.1).
const LEGACY_APP_DIR_NAMES: [&str; 2] = ["duostream", "ai_youtube_twitch"];

/// Zoom levels WebView2 accepts: 25% to 500%, the same limits as Edge.
pub const ZOOM_RANGE: std::ops::RangeInclusive<f64> = 0.25..=5.0;

/// The whole config file.
///
/// The fields are private: other modules read them through the accessors
/// below, which hand out shared (`&`, read-only) references, and change
/// them only through the `set_*` methods. Those report whether the value
/// changed, so callers save only when something did.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Last non-maximized window size, in logical pixels.
    #[serde(rename = "window-size")]
    window_size: WindowSize,

    /// Whether the window was maximized when last closed.
    #[serde(rename = "window-maximized")]
    window_maximized: bool,

    /// Last window position, in logical pixels. `(-1, -1)` means "let the OS
    /// decide"; it is run through the off-screen check on startup anyway.
    #[serde(rename = "window-position")]
    window_position: WindowPosition,

    /// Which site to open on start (a [`Platform::id`]); follows the site
    /// last used. Kept as a string so a value this build does not know
    /// falls back to YouTube instead of making the whole file invalid.
    platform: String,

    options: Options,

    shortcuts: ShortcutsConfig,

    youtube: YouTubeConfig,

    twitch: TwitchConfig,

    kick: SiteConfig,

    rumble: SiteConfig,

    pluto: SiteConfig,

    pandora: SiteConfig,

    iheartradio: SiteConfig,

    seeburg: SiteConfig,

    jellyfin: JellyfinConfig,

    #[serde(rename = "filterLists")]
    filter_lists: FilterListsConfig,

    /// Any other top-level keys (preserved on save, otherwise ignored).
    #[serde(flatten)]
    extra: Map<String, Value>,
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
            kick: SiteConfig::default(),
            rumble: SiteConfig::default(),
            pluto: SiteConfig::default(),
            pandora: SiteConfig::default(),
            iheartradio: SiteConfig::default(),
            seeburg: SiteConfig::default(),
            jellyfin: JellyfinConfig::default(),
            filter_lists: FilterListsConfig::default(),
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

    /// Sites left out of the menu bar and the tray (their ids, e.g.
    /// `"kick"`), set under Settings → Sites. Applied at the next start.
    pub hidden_sites: Vec<String>,

    /// Playback-speed keys and overlay on every site's videos (see
    /// src/platform/speed_controller.js), switched under Settings. Applied
    /// at the next start.
    pub speed_controller: bool,

    /// Switching site while something plays keeps it playing, hidden, until
    /// the new site plays (see src/views.rs). Switched under Settings.
    pub keep_playing_across_sites: bool,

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
            hidden_sites: Vec::new(),
            speed_controller: true,
            keep_playing_across_sites: true,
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

    /// Run the bundled SponsorBlock browser extension on YouTube, which skips
    /// sponsor segments (see src/extensions.rs). Its own settings are changed
    /// in its settings window (menu bar → Settings → SponsorBlock…).
    pub sponsor_block: bool,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for YouTubeConfig {
    fn default() -> Self {
        Self {
            last_url: String::new(),
            adblock: true,
            improved_tube: true,
            sponsor_block: true,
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

    /// Run BetterTTV on Twitch, downloaded from its official release (see
    /// src/betterttv.rs). Off by default, as switching it on downloads it.
    /// Its own settings are in Twitch's chat settings, under "BetterTTV".
    pub better_ttv: bool,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// A site section with nothing to set but its resume URL: `kick`, `rumble`,
/// `pluto`, `pandora`, `iheartradio`, `seeburg`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SiteConfig {
    /// URL of the last stream / video watched, used by
    /// `options.resumeOnStart`. Updated automatically.
    pub last_url: String,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `jellyfin` section: the user's own media server (src/jellyfin).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct JellyfinConfig {
    /// The server's addresses, tried in this order each time Jellyfin is
    /// opened (home network first, then for example Tailscale). Set on the
    /// app's Jellyfin setup page.
    pub servers: Vec<String>,

    /// URL of the last item played, used by `options.resumeOnStart`. Opened
    /// through whichever address answers. Updated automatically.
    pub last_url: String,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// `filterLists` section: ad and tracker blocking on every site with
/// uBlock Origin-style filter lists (src/blocklist). Windows only.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FilterListsConfig {
    /// Block requests and hide elements the lists match. Also toggled from
    /// the menu bar (Settings → Block ads with filter lists).
    pub enabled: bool,

    /// The lists, as URLs. Downloaded at startup and saved for a week;
    /// changing them rebuilds the saved copy.
    pub lists: Vec<String>,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for FilterListsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            lists: crate::blocklist::DEFAULT_LISTS
                .iter()
                .map(|url| (*url).to_owned())
                .collect(),
            extra: Map::new(),
        }
    }
}

/// Folder for the app's machine-local data: the web view profile, unpacked
/// extensions and logs. `%LOCALAPPDATA%\streamforge` on Windows
/// (`~/.local/share/streamforge` on Linux); the current folder if the
/// OS reports none.
pub fn data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(APP_DIR_NAME)
}

/// Move the folders from before the renames (`duostream`,
/// `ai_youtube_twitch`) to their new names, so the config, sign-ins and logs carry over.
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

/// Rename the newest legacy folder in `base` to `base/streamforge`, unless
/// the new folder already exists. `None` when there is nothing to move.
fn migrate_dir(base: &Path) -> Option<io::Result<PathBuf>> {
    let current = base.join(APP_DIR_NAME);
    if current.exists() {
        return None;
    }
    // `?` on an `Option` returns `None` early, so no legacy folder means
    // nothing to do. `find` stops at the first match, like Python's
    // `next((d for d in dirs if d.is_dir()), None)`.
    let legacy = LEGACY_APP_DIR_NAMES
        .iter()
        .map(|name| base.join(name))
        .find(|dir| dir.is_dir())?;
    Some(fs::rename(&legacy, &current).map(|()| current))
}

impl Config {
    /// `%APPDATA%\streamforge\config.json` on Windows
    /// (`~/.config/streamforge/config.json` on Linux).
    pub fn path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_DIR_NAME)
            .join("config.json")
    }

    /// Load the config from [`Config::path`]; see [`Config::load_from`].
    pub fn load() -> Self {
        Self::load_from(&Self::path())
    }

    /// Load the config from `path`, falling back to defaults when the file
    /// is missing.
    ///
    /// A corrupt file is **not** silently overwritten: it is renamed to
    /// `config.json.bak` so hand edits are not lost, and defaults are used.
    ///
    /// # Arguments
    ///
    /// * `path` - The config file.
    ///
    /// # Returns
    ///
    /// The config; never fails (problems are logged).
    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(cfg) => cfg,
                Err(err) => {
                    log::warn!(
                        target: "config", "{} is invalid ({err}); using defaults",
                        path.display()
                    );
                    let _ = fs::rename(path, path.with_extension("json.bak"));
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

    /// Write the config to [`Config::path`]; see [`Config::save_to`].
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the file cannot be written.
    pub fn save(&self) -> io::Result<()> {
        self.save_to(&Self::path())
    }

    /// Write the config to `path` via a temp file + rename, so a crash
    /// mid-write never leaves a half-written config.json.
    ///
    /// # Arguments
    ///
    /// * `path` - The config file; its folder is created if needed.
    ///
    /// # Errors
    ///
    /// Returns the I/O error if the folder or file cannot be written.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let json = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        fs::write(&tmp, json)?;
        fs::rename(&tmp, path)
    }

    /// The platform to start on. An unknown or hidden one falls back to the
    /// first site shown in the menu bar.
    pub fn platform(&self) -> Platform {
        match Platform::from_id(&self.platform) {
            Some(platform) if self.is_site_visible(platform) => platform,
            found => {
                let first = self.visible_sites()[0];
                if found.is_none() {
                    log::warn!(
                        target: "config", "unknown platform {:?}; using {}",
                        self.platform, first.display_name()
                    );
                }
                first
            }
        }
    }

    /// True unless `platform` is hidden under Settings → Sites.
    ///
    /// # Arguments
    ///
    /// * `platform` - The site to ask about.
    pub fn is_site_visible(&self, platform: Platform) -> bool {
        !self
            .options
            .hidden_sites
            .iter()
            .any(|id| id.eq_ignore_ascii_case(platform.id()))
    }

    /// The sites shown in the menu bar and the tray, in menu order. Never
    /// empty: when every site is hidden (a hand edit), all are shown.
    pub fn visible_sites(&self) -> Vec<Platform> {
        let visible: Vec<Platform> = Platform::ALL
            .iter()
            .copied()
            .filter(|&p| self.is_site_visible(p))
            .collect();
        if visible.is_empty() {
            Platform::ALL.to_vec()
        } else {
            visible
        }
    }

    /// Show or hide a site in the menu bar and the tray (from the next
    /// start). Hiding the last visible site is refused.
    ///
    /// # Arguments
    ///
    /// * `platform` - The site.
    /// * `visible` - Show (`true`) or hide (`false`) it.
    ///
    /// # Returns
    ///
    /// `true` if this changed the setting.
    pub fn set_site_visible(&mut self, platform: Platform, visible: bool) -> bool {
        if visible == self.is_site_visible(platform) {
            return false;
        }
        let hidden = &mut self.options.hidden_sites;
        if visible {
            hidden.retain(|id| !id.eq_ignore_ascii_case(platform.id()));
            return true;
        }
        if self.visible_sites().len() <= 1 {
            return false;
        }
        self.options.hidden_sites.push(platform.id().to_owned());
        true
    }

    /// Last non-maximized window size, in logical pixels.
    pub fn window_size(&self) -> WindowSize {
        self.window_size
    }

    /// Remember the window size (while not maximized).
    ///
    /// # Arguments
    ///
    /// * `size` - The size, in logical pixels.
    pub fn set_window_size(&mut self, size: WindowSize) {
        self.window_size = size;
    }

    /// Whether the window was maximized when last closed.
    pub fn window_maximized(&self) -> bool {
        self.window_maximized
    }

    /// Remember whether the window is maximized.
    ///
    /// # Arguments
    ///
    /// * `maximized` - The window's current state.
    ///
    /// # Returns
    ///
    /// `true` if this changed the stored value.
    pub fn set_window_maximized(&mut self, maximized: bool) -> bool {
        let changed = self.window_maximized != maximized;
        self.window_maximized = maximized;
        changed
    }

    /// Last window position, in logical pixels; `(-1, -1)` = "OS decides".
    pub fn window_position(&self) -> WindowPosition {
        self.window_position
    }

    /// Remember the window position.
    ///
    /// # Arguments
    ///
    /// * `position` - The position, in logical pixels.
    pub fn set_window_position(&mut self, position: WindowPosition) {
        self.window_position = position;
    }

    /// Remember the site in use, for the next start.
    ///
    /// # Arguments
    ///
    /// * `platform` - The site now open.
    ///
    /// # Returns
    ///
    /// `true` if this changed the stored value.
    pub fn set_platform(&mut self, platform: Platform) -> bool {
        let changed = self.platform != platform.id();
        if changed {
            platform.id().clone_into(&mut self.platform);
        }
        changed
    }

    /// General app settings (read-only).
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// Global media key settings (read-only).
    pub fn shortcuts(&self) -> &ShortcutsConfig {
        &self.shortcuts
    }

    /// The `youtube` section (read-only).
    pub fn youtube(&self) -> &YouTubeConfig {
        &self.youtube
    }

    /// The `twitch` section (read-only).
    pub fn twitch(&self) -> &TwitchConfig {
        &self.twitch
    }

    /// The `filterLists` section (read-only).
    pub fn filter_lists(&self) -> &FilterListsConfig {
        &self.filter_lists
    }

    /// The Jellyfin server addresses, in the order they are tried. Entries
    /// that are not valid addresses (a hand edit gone wrong) are skipped.
    pub fn jellyfin_servers(&self) -> Vec<url::Url> {
        self.jellyfin
            .servers
            .iter()
            .filter_map(|s| crate::jellyfin::parse_servers(s).ok())
            .flatten()
            .collect()
    }

    /// Replace the Jellyfin server addresses (setup page).
    ///
    /// # Arguments
    ///
    /// * `servers` - The addresses, in the order they are tried.
    ///
    /// # Returns
    ///
    /// `true` if this changed the stored list.
    pub fn set_jellyfin_servers(&mut self, servers: &[url::Url]) -> bool {
        let list: Vec<String> = servers
            .iter()
            .map(|s| s.as_str().trim_end_matches('/').to_owned())
            .collect();
        let changed = list != self.jellyfin.servers;
        self.jellyfin.servers = list;
        changed
    }

    /// Switch filter-list blocking on or off (menu bar).
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    pub fn set_filter_lists_enabled(&mut self, on: bool) {
        self.filter_lists.enabled = on;
    }

    /// Switch the speed controller on or off for the next start (menu bar).
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    pub fn set_speed_controller(&mut self, on: bool) {
        self.options.speed_controller = on;
    }

    /// Switch keeping a playing site across site switches on or off (menu
    /// bar).
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    pub fn set_keep_playing_across_sites(&mut self, on: bool) {
        self.options.keep_playing_across_sites = on;
    }

    /// Switch a bundled browser extension on or off (menu bar).
    ///
    /// # Arguments
    ///
    /// * `ext` - Which extension.
    /// * `on` - The new state.
    pub fn set_extension(&mut self, ext: Bundled, on: bool) {
        match ext {
            Bundled::ImprovedTube => self.youtube.improved_tube = on,
            Bundled::SponsorBlock => self.youtube.sponsor_block = on,
        }
    }

    /// Whether a bundled browser extension is switched on.
    ///
    /// # Arguments
    ///
    /// * `ext` - Which extension.
    pub fn extension(&self, ext: Bundled) -> bool {
        match ext {
            Bundled::ImprovedTube => self.youtube.improved_tube,
            Bundled::SponsorBlock => self.youtube.sponsor_block,
        }
    }

    /// Switch BetterTTV on Twitch on or off (menu bar).
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    pub fn set_better_ttv(&mut self, on: bool) {
        self.twitch.better_ttv = on;
    }

    /// Switch Twitch ad blocking on or off (menu bar).
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    pub fn set_twitch_adblock_enabled(&mut self, on: bool) {
        self.twitch.adblock.enabled = on;
    }

    /// Remember the web view's current zoom.
    ///
    /// # Arguments
    ///
    /// * `zoom` - The zoom factor (1.0 = 100%); clamped by [`Config::zoom`]
    ///   when read back.
    pub fn set_zoom_factor(&mut self, zoom: f64) {
        self.options.zoom_factor = zoom;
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

    /// `platform`'s resume URL (`lastUrl`); empty until something played.
    ///
    /// # Arguments
    ///
    /// * `platform` - Whose URL.
    pub fn last_url(&self, platform: Platform) -> &str {
        match platform {
            Platform::YouTube => &self.youtube.last_url,
            Platform::Twitch => &self.twitch.last_url,
            Platform::Kick => &self.kick.last_url,
            Platform::Rumble => &self.rumble.last_url,
            Platform::Pluto => &self.pluto.last_url,
            Platform::Pandora => &self.pandora.last_url,
            Platform::IHeartRadio => &self.iheartradio.last_url,
            Platform::Seeburg => &self.seeburg.last_url,
            Platform::Jellyfin => &self.jellyfin.last_url,
        }
    }

    /// Remember what `platform` is playing, for `options.resumeOnStart`.
    ///
    /// # Arguments
    ///
    /// * `platform` - Whose URL.
    /// * `url` - The media's link; an empty one is ignored.
    ///
    /// # Returns
    ///
    /// `true` if this changed the stored value.
    pub fn set_last_url(&mut self, platform: Platform, url: &str) -> bool {
        let last = match platform {
            Platform::YouTube => &mut self.youtube.last_url,
            Platform::Twitch => &mut self.twitch.last_url,
            Platform::Kick => &mut self.kick.last_url,
            Platform::Rumble => &mut self.rumble.last_url,
            Platform::Pluto => &mut self.pluto.last_url,
            Platform::Pandora => &mut self.pandora.last_url,
            Platform::IHeartRadio => &mut self.iheartradio.last_url,
            Platform::Seeburg => &mut self.seeburg.last_url,
            Platform::Jellyfin => &mut self.jellyfin.last_url,
        };
        let changed = !url.is_empty() && last != url;
        if changed {
            url.clone_into(last);
        }
        changed
    }

    /// The URL to open at startup.
    pub fn start_url(&self) -> String {
        let platform = self.platform();
        let last = self.last_url(platform);
        // Jellyfin always starts on the app's connect page, because which
        // address works is only known once the servers have been asked. The
        // connect step moves the remembered page to that address.
        if platform == Platform::Jellyfin {
            let resume = self.options.resume_on_start && !last.is_empty();
            let query = if resume { "?resume=1" } else { "" };
            return format!("{}{query}", platform.home_url());
        }
        // Only resume URLs that still belong to that platform, so a
        // hand-edited value cannot point the app at another site.
        let resumable = url::Url::parse(last)
            .ok()
            .and_then(|u| u.host_str().map(|h| platform.owns_host(h)))
            .unwrap_or(false);
        if self.options.resume_on_start && resumable {
            last.to_owned()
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
        let dir = std::env::temp_dir().join(format!("streamforge_test_migrate_{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn migrate_moves_each_legacy_folder() {
        for legacy in LEGACY_APP_DIR_NAMES {
            let base = temp_base(&format!("moves_{legacy}"));
            fs::create_dir(base.join(legacy)).unwrap();
            fs::write(base.join(legacy).join("config.json"), "{}").unwrap();

            let moved = migrate_dir(&base).expect("needs moving").unwrap();

            assert_eq!(moved, base.join(APP_DIR_NAME));
            assert!(moved.join("config.json").is_file());
            assert!(!base.join(legacy).exists());
            fs::remove_dir_all(&base).unwrap();
        }
    }

    #[test]
    fn migrate_prefers_newest_legacy_folder() {
        let base = temp_base("newest");
        for legacy in LEGACY_APP_DIR_NAMES {
            fs::create_dir(base.join(legacy)).unwrap();
        }

        migrate_dir(&base).expect("needs moving").unwrap();

        assert!(!base.join(LEGACY_APP_DIR_NAMES[0]).exists());
        assert!(base.join(LEGACY_APP_DIR_NAMES[1]).exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn migrate_keeps_existing_new_folder() {
        let base = temp_base("keeps");
        fs::create_dir(base.join(LEGACY_APP_DIR_NAMES[0])).unwrap();
        fs::create_dir(base.join(APP_DIR_NAME)).unwrap();

        assert!(migrate_dir(&base).is_none());
        assert!(base.join(LEGACY_APP_DIR_NAMES[0]).exists());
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
        assert_eq!(json["filterLists"]["enabled"], true);
        assert_eq!(
            json["filterLists"]["lists"][0],
            crate::blocklist::DEFAULT_LISTS[0]
        );
    }

    #[test]
    fn filter_lists_can_be_replaced_and_switched_off() {
        let mut cfg: Config =
            serde_json::from_str(r#"{ "filterLists": { "lists": ["https://my/list.txt"] } }"#)
                .unwrap();
        assert!(cfg.filter_lists().enabled);
        assert_eq!(cfg.filter_lists().lists, ["https://my/list.txt"]);

        cfg.set_filter_lists_enabled(false);

        assert_eq!(
            serde_json::to_value(&cfg).unwrap()["filterLists"]["enabled"],
            false
        );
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
        let cfg: Config = serde_json::from_str(r#"{ "platform": "dailymotion" }"#).unwrap();
        assert_eq!(cfg.platform(), Platform::YouTube);
        assert_eq!(cfg.platform, "dailymotion"); // kept as-is for a newer build
    }

    #[test]
    fn playback_switches_start_on_and_save_under_their_names() {
        let mut cfg = Config::default();
        assert!(cfg.options().speed_controller);
        assert!(cfg.options().keep_playing_across_sites);

        cfg.set_speed_controller(false);
        cfg.set_keep_playing_across_sites(false);

        let json = serde_json::to_value(&cfg).expect("serialises");
        assert_eq!(json["options"]["speedController"], false);
        assert_eq!(json["options"]["keepPlayingAcrossSites"], false);
    }

    #[test]
    fn hidden_sites_leave_the_menus() {
        let mut cfg = Config::default();

        assert!(cfg.set_site_visible(Platform::Kick, false));
        assert!(!cfg.set_site_visible(Platform::Kick, false));

        assert!(!cfg.is_site_visible(Platform::Kick));
        assert!(!cfg.visible_sites().contains(&Platform::Kick));
        assert_eq!(cfg.visible_sites().len(), Platform::ALL.len() - 1);
        let json = serde_json::to_value(&cfg).expect("serialises");
        assert_eq!(json["options"]["hiddenSites"][0], "kick");

        assert!(cfg.set_site_visible(Platform::Kick, true));
        assert_eq!(cfg.visible_sites(), Platform::ALL);
    }

    #[test]
    fn the_last_visible_site_cannot_be_hidden() {
        let mut cfg = Config::default();
        let (last, others) = Platform::ALL.split_last().expect("sites exist");
        for &platform in others {
            assert!(cfg.set_site_visible(platform, false));
        }

        assert!(!cfg.set_site_visible(*last, false));
        assert_eq!(cfg.visible_sites(), [*last]);
    }

    #[test]
    fn a_hidden_start_site_falls_back_to_the_first_shown() {
        let mut cfg = Config {
            platform: "youtube".into(),
            ..Config::default()
        };
        cfg.set_site_visible(Platform::YouTube, false);

        assert_eq!(cfg.platform(), Platform::Twitch);
        assert_eq!(cfg.start_url(), Platform::Twitch.home_url());
    }

    #[test]
    fn jellyfin_servers_round_trip_in_order() {
        let mut cfg = Config::default();
        let servers = crate::jellyfin::parse_servers("192.168.1.20:8096 100.64.0.7:8096")
            .expect("valid list");

        assert!(cfg.set_jellyfin_servers(&servers));
        assert!(!cfg.set_jellyfin_servers(&servers));
        let json = serde_json::to_value(&cfg).expect("serialises");
        let back: Config = serde_json::from_value(json.clone()).expect("deserialises");

        assert_eq!(json["jellyfin"]["servers"][0], "http://192.168.1.20:8096");
        assert_eq!(back.jellyfin_servers(), servers);
    }

    #[test]
    fn jellyfin_starts_on_the_connect_page() {
        let mut cfg = Config {
            platform: "jellyfin".into(),
            ..Config::default()
        };
        cfg.options.resume_on_start = true;
        assert_eq!(cfg.start_url(), crate::jellyfin::CONNECT_URL);

        cfg.set_last_url(
            Platform::Jellyfin,
            "http://192.168.1.20:8096/web/#/details?id=abc",
        );

        assert_eq!(
            cfg.start_url(),
            format!("{}?resume=1", crate::jellyfin::CONNECT_URL)
        );
    }

    #[test]
    fn site_sections_resume_only_their_own_urls() {
        let cases = [
            (Platform::Kick, "https://kick.com/somechannel"),
            (
                Platform::Pandora,
                "https://www.pandora.com/station/play/123",
            ),
            (
                Platform::IHeartRadio,
                "https://www.iheart.com/live/z100-1469/",
            ),
            (Platform::Seeburg, "https://seeburg1000.com/player/"),
            (
                Platform::Rumble,
                "https://rumble.com/v7abc12-some-video.html",
            ),
            (Platform::Pluto, "https://pluto.tv/us/watch/live-tv/28681/"),
        ];
        for (platform, own_url) in cases {
            let mut cfg = Config {
                platform: platform.id().into(),
                ..Config::default()
            };
            cfg.options.resume_on_start = true;
            assert_eq!(cfg.start_url(), platform.home_url());

            cfg.set_last_url(platform, own_url);
            assert_eq!(cfg.start_url(), own_url);
            assert_eq!(cfg.last_url(Platform::Twitch), "");

            cfg.set_last_url(platform, "https://www.twitch.tv/somechannel");
            assert_eq!(cfg.start_url(), platform.home_url());
        }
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
        cfg.set_last_url(Platform::Twitch, "https://www.twitch.tv/somechannel");
        assert_eq!(cfg.start_url(), "https://www.twitch.tv/somechannel");
        // A YouTube URL is not resumed as the Twitch page.
        cfg.set_last_url(Platform::Twitch, "https://www.youtube.com/watch?v=abc");
        assert_eq!(cfg.start_url(), "https://www.twitch.tv/");
    }

    #[test]
    fn save_and_load_round_trip() {
        let base = temp_base("round_trip");
        let path = base.join("nested").join("config.json");
        let mut cfg = Config::default();
        cfg.set_platform(Platform::Twitch);
        cfg.set_last_url(Platform::Twitch, "https://www.twitch.tv/somechannel");

        cfg.save_to(&path).expect("save");
        let loaded = Config::load_from(&path);

        assert_eq!(
            serde_json::to_value(&loaded).expect("json"),
            serde_json::to_value(&cfg).expect("json")
        );
        assert!(!path.with_extension("json.tmp").exists());
        fs::remove_dir_all(&base).expect("clean up");
    }

    #[test]
    fn a_corrupt_file_is_kept_as_bak_and_defaults_are_used() {
        let base = temp_base("corrupt");
        let path = base.join("config.json");
        fs::write(&path, "{ not json").expect("write");

        let loaded = Config::load_from(&path);

        assert_eq!(loaded.platform(), Platform::YouTube);
        assert!(!path.exists());
        assert_eq!(
            fs::read_to_string(path.with_extension("json.bak")).expect("bak"),
            "{ not json"
        );
        fs::remove_dir_all(&base).expect("clean up");
    }

    #[test]
    fn a_missing_file_gives_defaults() {
        let base = temp_base("missing");

        let loaded = Config::load_from(&base.join("config.json"));

        assert_eq!(loaded.platform(), Platform::YouTube);
        fs::remove_dir_all(&base).expect("clean up");
    }

    #[test]
    fn setters_report_whether_anything_changed() {
        let mut cfg = Config::default();

        assert!(!cfg.set_platform(Platform::YouTube));
        assert!(cfg.set_platform(Platform::Twitch));
        assert!(cfg.set_window_maximized(true));
        assert!(!cfg.set_window_maximized(true));

        assert_eq!(cfg.platform(), Platform::Twitch);
        assert!(cfg.window_maximized());
    }

    #[test]
    fn last_url_ignores_empty_and_unchanged_values() {
        let mut cfg = Config::default();
        let url = "https://www.youtube.com/watch?v=abc";

        let first = cfg.set_last_url(Platform::YouTube, url);
        let again = cfg.set_last_url(Platform::YouTube, url);
        let empty = cfg.set_last_url(Platform::YouTube, "");

        assert_eq!((first, again, empty), (true, false, false));
        assert_eq!(cfg.last_url(Platform::YouTube), url);
        assert_eq!(cfg.last_url(Platform::Twitch), "");
    }
}
