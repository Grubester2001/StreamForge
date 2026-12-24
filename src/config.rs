//! Persistent configuration.
//!
//! One JSON file at `%APPDATA%\streamforge\config.json`, written on
//! window moves (debounced) and on exit. Every struct keeps unknown keys in
//! an `extra` map, so hand-edited values and settings from newer versions
//! survive a save.
//!
//! Layout (version 2, since StreamForge 2.0.0):
//!
//! ```json
//! {
//!   "version": 2,
//!   "window": { "size": { "width": 1280, "height": 760 },
//!               "position": { "x": -1, "y": -1 }, "maximized": false },
//!   "site": "youtube",
//!   "options": { "tray": true, ... },
//!   "shortcuts": { "mediaKeys": true },
//!   "sites": { "kick": { "lastUrl": "...", "hidden": false }, ... },
//!   "youtube": { "adblock": true, "sponsorBlock": true, "quality": "auto", ... },
//!   "twitch": { "adblock": { "enabled": true, ... }, "betterTtv": false },
//!   "jellyfin": { "servers": ["http://192.168.1.20:8096"] },
//!   "filterLists": { "enabled": true, "lists": ["https://easylist.to/..."] }
//! }
//! ```
//!
//! `sites` holds what every site has, keyed by its id (src/platform/sites.toml),
//! so a new site needs no change here. `youtube`, `twitch` and `jellyfin`
//! hold the settings of the app's features for those sites.
//!
//! A version 1 file (1.x, with no `version`) is converted on load by
//! `migrate_v1`, and the original is kept beside it as `config.v1.json`.
//! [`Config::write_v1_copy`] goes the other way, for going back to 1.x.

use crate::extensions::Bundled;
use crate::platform::{self, CustomSite, Platform};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// The config layout this build writes (`version` in the file).
pub const VERSION: u64 = 2;

/// The top-level sections that held a site's `lastUrl` in version 1. Fixed:
/// it describes the old files, whatever sites this build has.
const V1_SITE_SECTIONS: [&str; 9] = [
    "youtube",
    "twitch",
    "kick",
    "rumble",
    "pluto",
    "pandora",
    "iheartradio",
    "seeburg",
    "jellyfin",
];

/// The version 1 sections that stay, for the settings of the app's own
/// features; the others held nothing but `lastUrl` and move into `sites`.
const V1_FEATURE_SECTIONS: [&str; 3] = ["youtube", "twitch", "jellyfin"];

/// The copy of the config in the version 1 layout, beside config.json.
pub const V1_COPY: &str = "config.v1.json";

/// Why [`Config::write_v1_copy`] wrote nothing.
#[derive(Debug, thiserror::Error)]
pub enum V1CopyError {
    /// A copy is there already: the original from the upgrade to 2.0.0, or
    /// one written before. It is never overwritten.
    #[error("{} is there already; delete or rename it to write a new one", .0.display())]
    Exists(PathBuf),
    /// The copy could not be written.
    #[error("cannot write {}: {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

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
    /// The layout the file was written in; [`VERSION`] for a new or
    /// converted file. A higher number (a file from a newer build) is kept,
    /// so that build does not mistake the file for an older one.
    version: u64,

    window: WindowConfig,

    /// Which site to open on start (a [`Platform::id`]); follows the site
    /// last used. Kept as a string so a value this build does not know
    /// falls back to the first site instead of making the whole file
    /// invalid.
    site: String,

    options: Options,

    shortcuts: ShortcutsConfig,

    /// Each site's state, by id. Sites this build does not know are kept.
    /// A `BTreeMap` is a dict kept sorted by key, so the file is stable.
    /// The entries of sites the user removed while the app runs are left
    /// out of the file ([`write_sites`]).
    #[serde(serialize_with = "write_sites")]
    sites: BTreeMap<String, SiteState>,

    youtube: YouTubeConfig,

    twitch: TwitchConfig,

    jellyfin: JellyfinConfig,

    #[serde(rename = "filterLists")]
    filter_lists: FilterListsConfig,

    #[serde(rename = "sideBySide")]
    side_by_side: SideBySideConfig,

    /// Any other top-level keys (preserved on save, otherwise ignored).
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: VERSION,
            window: WindowConfig::default(),
            // The built-in ids, as the user's sites are not added yet.
            site: platform::built_in_ids()
                .next()
                .expect("sites.toml lists a site")
                .to_owned(),
            options: Options::default(),
            shortcuts: ShortcutsConfig::default(),
            // An entry per site, so a new file shows what can be set.
            sites: platform::built_in_ids()
                .map(|id| (id.to_owned(), SiteState::default()))
                .collect(),
            youtube: YouTubeConfig::default(),
            twitch: TwitchConfig::default(),
            jellyfin: JellyfinConfig::default(),
            filter_lists: FilterListsConfig::default(),
            side_by_side: SideBySideConfig::default(),
            extra: Map::new(),
        }
    }
}

/// `sideBySide` section: two sites side by side (Settings → Side by side;
/// see src/split.rs).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SideBySideConfig {
    /// Show two sites side by side; restored at the next start.
    pub on: bool,
    /// The left side's share of the width, within
    /// [`crate::split::RATIO_RANGE`]. Follows the divider.
    pub ratio: f64,
    /// The site of the side that was not active (a [`Platform::id`]),
    /// opened beside the main one at the next start.
    pub site: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for SideBySideConfig {
    /// Off, half and half.
    fn default() -> Self {
        Self {
            on: false,
            ratio: 0.5,
            site: String::new(),
            extra: Map::new(),
        }
    }
}

/// `window` section: where the main window was.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    /// Last non-maximized size, in logical pixels.
    size: WindowSize,

    /// Last position, in logical pixels. `(-1, -1)` means "let the OS
    /// decide"; it is run through the off-screen check on startup anyway.
    position: WindowPosition,

    /// Whether the window was maximized when last closed.
    maximized: bool,

    #[serde(flatten)]
    extra: Map<String, Value>,
}

/// A site's entry in `sites`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SiteState {
    /// URL of the last thing watched or heard, used by
    /// `options.resumeOnStart`. Updated automatically.
    last_url: String,

    /// Left out of the menu bar and the tray (Settings → Sites). Applied at
    /// the next start.
    hidden: bool,

    /// No speed controls on this site's videos (Settings → Speed
    /// controls). Written only when set, so most entries stay short.
    /// `std::ops::Not::not` is the `!` operator as a function: the field is
    /// skipped when `!value` is true, i.e. when it is `false`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    speed_controller_off: bool,

    /// A site the user added: its name, home page and domain (all three
    /// needed), and optionally the domains its sign-in pages use. Left out
    /// of the file when unset, as for the built-in sites. Applied at the
    /// next start.
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    home: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    domain: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    sign_in: Vec<String>,

    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl SiteState {
    /// A whole site the user added: it has a name, a home and a domain.
    fn is_custom(&self) -> bool {
        self.name.is_some() && self.home.is_some() && self.domain.is_some()
    }

    /// What is left of a site the user removed while the app runs: its id
    /// is one of the user's sites registered at startup, but the entry no
    /// longer describes the site. The site's view may still be open, and
    /// writing its last page (or another setting) again would leave an
    /// entry no build can use.
    ///
    /// # Arguments
    ///
    /// * `registered_custom` - Whether the entry's id is a site the user
    ///   added that was registered at startup.
    fn is_removed_site(&self, registered_custom: bool) -> bool {
        registered_custom && !self.is_custom()
    }
}

/// Write the `sites` map without the entries of removed sites
/// ([`SiteState::is_removed_site`]). Used by serde for `Config::sites`.
fn write_sites<S: serde::Serializer>(
    sites: &BTreeMap<String, SiteState>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_map(sites.iter().filter(|(id, state)| {
        let registered_custom = Platform::from_id(id).is_some_and(Platform::is_custom);
        !state.is_removed_site(registered_custom)
    }))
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

    /// Playback-speed keys and overlay on the sites' videos (see
    /// src/platform/speed_controller.js), switched under Settings, and
    /// per site with `sites.<id>.speedControllerOff`. Applied at once to
    /// the open pages.
    pub speed_controller: bool,

    /// The corner of the video the speed overlay sits in (Settings → Speed
    /// controls → Overlay corner). Applied at once to the open pages.
    pub speed_overlay_corner: OverlayCorner,

    /// The colours of the app's own pages (Settings → Page theme). Applied
    /// at once to the pages already open.
    pub page_theme: crate::page_theme::PageTheme,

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
            speed_controller: true,
            speed_overlay_corner: OverlayCorner::default(),
            page_theme: crate::page_theme::PageTheme::default(),
            keep_playing_across_sites: true,
            extra: Map::new(),
        }
    }
}

/// The corner of the video the speed overlay sits in. Saved, and handed to
/// the page script, as `"top-left"` and so on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OverlayCorner {
    /// The default: clear of most players' own controls, which sit at the
    /// bottom.
    #[default]
    TopLeft,
    /// Top right.
    TopRight,
    /// Bottom left.
    BottomLeft,
    /// Bottom right.
    BottomRight,
}

impl OverlayCorner {
    /// Every corner, in menu order.
    pub const ALL: [OverlayCorner; 4] = [
        OverlayCorner::TopLeft,
        OverlayCorner::TopRight,
        OverlayCorner::BottomLeft,
        OverlayCorner::BottomRight,
    ];

    /// The menu entry's label.
    pub fn label(self) -> &'static str {
        match self {
            OverlayCorner::TopLeft => "Top left",
            OverlayCorner::TopRight => "Top right",
            OverlayCorner::BottomLeft => "Bottom left",
            OverlayCorner::BottomRight => "Bottom right",
        }
    }
}

/// `shortcuts` section: the media keys and the global shortcuts (see
/// src/shortcuts.rs and src/media_keys.rs).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ShortcutsConfig {
    /// Answer the hardware media keys. On by default because a WebView2
    /// window does not reliably receive them; `false` leaves them to
    /// another player.
    pub media_keys: bool,
    /// An action's name → its key, e.g. `"playPause": "Ctrl+Alt+Space"`.
    /// None by default: a global key is taken from every other app.
    pub keys: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for ShortcutsConfig {
    fn default() -> Self {
        Self {
            media_keys: true,
            keys: BTreeMap::new(),
            extra: Map::new(),
        }
    }
}

/// `youtube` section.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct YouTubeConfig {
    /// Strip ads from YouTube's player data (src/platform/youtube/adblock.js).
    /// On by default. YouTube changes its player often, so if videos stop
    /// loading, try setting this to `false`.
    pub adblock: bool,

    /// Skip sponsor segments with SponsorBlock: the bundled browser
    /// extension on Windows (src/extensions.rs; its own settings are in its
    /// window, menu bar → Settings → SponsorBlock…), a page script on Linux
    /// (src/sponsorblock.rs).
    pub sponsor_block: bool,

    /// Linux: the kinds of SponsorBlock segment to skip (`"sponsor"`,
    /// `"selfpromo"`, `"interaction"`, `"intro"`, `"outro"`, `"preview"`,
    /// `"filler"`, `"music_offtopic"`). Sponsors only by default, as in the
    /// extension. On Windows the extension's own settings decide.
    pub sponsor_block_categories: Vec<String>,

    /// Quality, theme and hidden parts (src/youtube_tweaks.rs), written
    /// beside the other keys (`"quality"`, `"theme"`, `"hideShorts"`,
    /// ...). `flatten` reads them from this same object; it must come before
    /// `extra`, which takes what is left.
    #[serde(flatten)]
    pub tweaks: crate::youtube_tweaks::Tweaks,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for YouTubeConfig {
    fn default() -> Self {
        Self {
            adblock: true,
            sponsor_block: true,
            sponsor_block_categories: crate::sponsorblock::default_categories(),
            tweaks: crate::youtube_tweaks::Tweaks::default(),
            extra: Map::new(),
        }
    }
}

/// `twitch` section.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TwitchConfig {
    /// The ad blocker (src/twitch_adblock), with all of its tunables.
    pub adblock: crate::twitch_adblock::Options,

    /// Run BetterTTV on Twitch, downloaded from its official release (see
    /// src/betterttv.rs). Off by default, as switching it on downloads it.
    /// Its own settings are in Twitch's chat settings, under "BetterTTV".
    pub better_ttv: bool,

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

/// Convert a version 1 config (StreamForge 1.x) to version 2, in place.
///
/// * `window-size`, `window-position` and `window-maximized` move into
///   `window` as `size`, `position` and `maximized`.
/// * `platform` becomes `site`.
/// * `youtube.improvedTube` goes: the bundled ImprovedTube was replaced by
///   the app's own YouTube tweaks.
/// * Each site section's `lastUrl` and `options.hiddenSites` move into
///   `sites.<id>` as `lastUrl` and `hidden`. The sections that held only
///   that (`kick`, `rumble`, ...) go, any other keys in them moving along;
///   `youtube`, `twitch` and `jellyfin` keep their other settings.
///
/// Everything else is left as it is.
///
/// # Arguments
///
/// * `root` - The file's top-level object.
fn migrate_v1(root: &mut Map<String, Value>) {
    let mut window = Map::new();
    for (old, new) in [
        ("window-size", "size"),
        ("window-position", "position"),
        ("window-maximized", "maximized"),
    ] {
        if let Some(value) = root.remove(old) {
            window.insert(new.to_owned(), value);
        }
    }
    root.insert("window".to_owned(), Value::Object(window));
    if let Some(platform) = root.remove("platform") {
        root.insert("site".to_owned(), platform);
    }

    // Each site's entry is created on first use by `entry(..).or_default()`,
    // like `sites.setdefault(id, {})` in Python.
    let mut sites: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
    let hidden = root
        .get_mut("options")
        .and_then(Value::as_object_mut)
        .and_then(|options| options.remove("hiddenSites"));
    if let Some(Value::Array(ids)) = hidden {
        for id in ids.iter().filter_map(Value::as_str) {
            sites
                .entry(id.to_ascii_lowercase())
                .or_default()
                .insert("hidden".to_owned(), Value::Bool(true));
        }
    }
    for id in V1_SITE_SECTIONS {
        if V1_FEATURE_SECTIONS.contains(&id) {
            let Some(Value::Object(section)) = root.get_mut(id) else {
                continue;
            };
            section.remove("improvedTube");
            if let Some(url) = section.remove("lastUrl") {
                sites
                    .entry(id.to_owned())
                    .or_default()
                    .insert("lastUrl".to_owned(), url);
            }
        } else if let Some(Value::Object(section)) = root.remove(id) {
            sites.entry(id.to_owned()).or_default().extend(section);
        }
    }
    let sites = sites
        .into_iter()
        .map(|(id, site)| (id, Value::Object(site)))
        .collect();
    root.insert("sites".to_owned(), Value::Object(sites));
    root.insert("version".to_owned(), Value::from(VERSION));
}

/// The version 1 layout of a version 2 file: the inverse of [`migrate_v1`].
///
/// `window`'s keys go back to `window-size`, `window-position` and
/// `window-maximized`, `site` to `platform`, and each `sites.<id>`
/// entry into the section named by its id (`hidden` into
/// `options.hiddenSites`). `version` goes, so the file is converted again
/// when 2.x next reads it. Everything else stays: 1.x keeps keys it does
/// not know, so the way back to 2.x loses nothing either.
///
/// # Arguments
///
/// * `root` - The file's top-level object.
fn downgrade_to_v1(root: &mut Map<String, Value>) {
    root.remove("version");
    if let Some(Value::Object(mut window)) = root.remove("window") {
        for (new, old) in [
            ("size", "window-size"),
            ("position", "window-position"),
            ("maximized", "window-maximized"),
        ] {
            if let Some(value) = window.remove(new) {
                root.insert(old.to_owned(), value);
            }
        }
        if !window.is_empty() {
            root.insert("window".to_owned(), Value::Object(window));
        }
    }
    if let Some(site) = root.remove("site") {
        root.insert("platform".to_owned(), site);
    }
    let Some(Value::Object(sites)) = root.remove("sites") else {
        return;
    };
    let mut hidden = Vec::new();
    for (id, site) in sites {
        let Value::Object(mut site) = site else {
            continue;
        };
        if site.remove("hidden") == Some(Value::Bool(true)) {
            hidden.push(Value::String(id.clone()));
        }
        // Like `root.setdefault(id, {}).update(site)` in Python.
        if let Some(section) = root
            .entry(id)
            .or_insert_with(|| Value::Object(Map::new()))
            .as_object_mut()
        {
            section.extend(site);
        }
    }
    if let Some(options) = root
        .entry("options")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
    {
        options.insert("hiddenSites".to_owned(), Value::Array(hidden));
    }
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
    /// A file in an older layout is converted (see `Config::parse`), and
    /// the original is copied to `config.v<version>.json` beside it, once,
    /// before the converted config is ever saved over it.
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
            Ok(text) => match Self::parse(&text) {
                Ok((cfg, None)) => cfg,
                Ok((cfg, Some(old))) => {
                    let backup = path.with_file_name(format!("config.v{old}.json"));
                    // `create_new` refuses to overwrite: the first original
                    // is the one worth keeping.
                    let kept = fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&backup)
                        .and_then(|mut file| io::Write::write_all(&mut file, text.as_bytes()));
                    match kept {
                        Ok(()) => log::info!(
                            target: "config",
                            "converted the version {old} config; the original is {}",
                            backup.display()
                        ),
                        Err(err) => log::warn!(
                            target: "config",
                            "converted the version {old} config; could not copy it to {}: {err}",
                            backup.display()
                        ),
                    }
                    cfg
                }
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

    /// Read a config file's text, converting an older layout.
    ///
    /// # Arguments
    ///
    /// * `text` - The file's contents.
    ///
    /// # Returns
    ///
    /// The config, and the version it was converted from, if it was.
    ///
    /// # Errors
    ///
    /// Returns the JSON error if the text is not a valid config.
    fn parse(text: &str) -> serde_json::Result<(Self, Option<u64>)> {
        let mut value: Value = serde_json::from_str(text)?;
        // Converted as untyped JSON (like a Python dict), before the typed
        // read. A non-object is left to fail in `from_value` below.
        let converted = match value.as_object_mut() {
            Some(root) => {
                let version = root.get("version").and_then(Value::as_u64).unwrap_or(1);
                if version < VERSION {
                    // Version 1 is the only older layout.
                    migrate_v1(root);
                    Some(version)
                } else {
                    if version > VERSION {
                        log::warn!(
                            target: "config",
                            "config is version {version}, from a newer StreamForge; \
                             settings this one does not know are kept as they are"
                        );
                    }
                    None
                }
            }
            None => None,
        };
        Ok((serde_json::from_value(value)?, converted))
    }

    /// This config in the version 1 layout, which StreamForge 1.x reads
    /// (see `downgrade_to_v1`).
    ///
    /// # Returns
    ///
    /// The file's JSON.
    pub fn to_v1(&self) -> Value {
        let mut value = serde_json::to_value(self).expect("plain fields always serialise");
        if let Some(root) = value.as_object_mut() {
            downgrade_to_v1(root);
        }
        value
    }

    /// Write [`Config::to_v1`] to [`V1_COPY`] beside `path`, for going
    /// back to 1.x: quit, install 1.x, and rename the copy to config.json.
    ///
    /// # Arguments
    ///
    /// * `path` - The config file (config.json).
    ///
    /// # Returns
    ///
    /// Where the copy was written.
    ///
    /// # Errors
    ///
    /// Returns [`V1CopyError::Exists`] if a copy is there already (it is
    /// kept), or [`V1CopyError::Io`] if it cannot be written.
    pub fn write_v1_copy(&self, path: &Path) -> Result<PathBuf, V1CopyError> {
        let copy = path.with_file_name(V1_COPY);
        let text =
            serde_json::to_string_pretty(&self.to_v1()).expect("JSON values always serialise");
        // `create_new` refuses to overwrite, atomically.
        let written = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&copy)
            .and_then(|mut file| io::Write::write_all(&mut file, text.as_bytes()));
        match written {
            Ok(()) => Ok(copy),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                Err(V1CopyError::Exists(copy))
            }
            Err(source) => Err(V1CopyError::Io { path: copy, source }),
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
        match Platform::from_id(&self.site) {
            Some(platform) if self.is_site_visible(platform) => platform,
            found => {
                let first = self.visible_sites()[0];
                if found.is_none() {
                    log::warn!(
                        target: "config", "unknown site {:?}; using {}",
                        self.site, first.display_name()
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
            .sites
            .get(platform.id())
            .is_some_and(|site| site.hidden)
    }

    /// The sites shown in the menu bar and the tray, in menu order. Never
    /// empty: when every site is hidden (a hand edit), all are shown.
    pub fn visible_sites(&self) -> Vec<Platform> {
        let visible: Vec<Platform> = Platform::all()
            .iter()
            .copied()
            .filter(|&p| self.is_site_visible(p))
            .collect();
        if visible.is_empty() {
            Platform::all().to_vec()
        } else {
            visible
        }
    }

    /// The sites the user added: the `sites` entries with a `name`, a
    /// `home` and a `domain`, in id order. An entry with only some of the
    /// three is left out with a warning.
    pub fn custom_sites(&self) -> Vec<CustomSite> {
        self.sites
            .iter()
            .filter_map(|(id, site)| match (&site.name, &site.home, &site.domain) {
                (Some(name), Some(home), Some(domain)) => Some(CustomSite {
                    id: id.clone(),
                    name: name.clone(),
                    home: home.clone(),
                    domain: domain.clone(),
                    sign_in: site.sign_in.clone(),
                }),
                (None, None, None) => None,
                _ => {
                    log::warn!(
                        target: "config",
                        "site \"{id}\" needs a name, a home and a domain to be added"
                    );
                    None
                }
            })
            .collect()
    }

    /// Make the user's sites (see [`Self::custom_sites`]) exactly `sites`,
    /// as the Add sites window does: entries of sites not in the list are
    /// removed (with their `lastUrl`), and the listed ones are added or
    /// updated. An entry with only some of `name`, `home` and `domain` (a
    /// hand edit in progress) is left alone. Applied at the next start.
    ///
    /// # Arguments
    ///
    /// * `sites` - The sites, already checked
    ///   ([`crate::platform::validate`]).
    ///
    /// # Returns
    ///
    /// `true` if this changed the config.
    pub fn set_custom_sites(&mut self, sites: &[CustomSite]) -> bool {
        let mut changed = false;
        // `retain` keeps the entries the closure returns `true` for, like a
        // dict comprehension that filters in place.
        self.sites.retain(|id, state| {
            let keep = !state.is_custom() || sites.iter().any(|site| site.id == *id);
            changed |= !keep;
            keep
        });
        for site in sites {
            let state = self.sites.entry(site.id.clone()).or_default();
            let same = state.name.as_ref() == Some(&site.name)
                && state.home.as_ref() == Some(&site.home)
                && state.domain.as_ref() == Some(&site.domain)
                && state.sign_in == site.sign_in;
            if !same {
                state.name = Some(site.name.clone());
                state.home = Some(site.home.clone());
                state.domain = Some(site.domain.clone());
                site.sign_in.clone_into(&mut state.sign_in);
                changed = true;
            }
        }
        changed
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
        if !visible && self.visible_sites().len() <= 1 {
            return false;
        }
        self.site_state(platform).hidden = !visible;
        true
    }

    /// `platform`'s entry in `sites`, created if missing.
    fn site_state(&mut self, platform: Platform) -> &mut SiteState {
        self.sites.entry(platform.id().to_owned()).or_default()
    }

    /// Last non-maximized window size, in logical pixels.
    pub fn window_size(&self) -> WindowSize {
        self.window.size
    }

    /// Remember the window size (while not maximized).
    ///
    /// # Arguments
    ///
    /// * `size` - The size, in logical pixels.
    pub fn set_window_size(&mut self, size: WindowSize) {
        self.window.size = size;
    }

    /// Whether the window was maximized when last closed.
    pub fn window_maximized(&self) -> bool {
        self.window.maximized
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
        let changed = self.window.maximized != maximized;
        self.window.maximized = maximized;
        changed
    }

    /// Last window position, in logical pixels; `(-1, -1)` = "OS decides".
    pub fn window_position(&self) -> WindowPosition {
        self.window.position
    }

    /// Remember the window position.
    ///
    /// # Arguments
    ///
    /// * `position` - The position, in logical pixels.
    pub fn set_window_position(&mut self, position: WindowPosition) {
        self.window.position = position;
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
        let changed = self.site != platform.id();
        if changed {
            platform.id().clone_into(&mut self.site);
        }
        changed
    }

    /// General app settings (read-only).
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// The side-by-side settings (read-only).
    pub fn side_by_side(&self) -> &SideBySideConfig {
        &self.side_by_side
    }

    /// Switch side by side on or off, and remember the other side's site.
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    /// * `other` - The site of the side that is not active, if there is one.
    ///
    /// # Returns
    ///
    /// Whether anything changed.
    pub fn set_side_by_side(&mut self, on: bool, other: Option<Platform>) -> bool {
        let site_changed = other.is_some_and(|site| self.side_by_side.site != site.id());
        let changed = self.side_by_side.on != on || site_changed;
        if let Some(site) = other.filter(|_| site_changed) {
            site.id().clone_into(&mut self.side_by_side.site);
        }
        self.side_by_side.on = on;
        changed
    }

    /// Move the divider between the two sides.
    ///
    /// # Arguments
    ///
    /// * `ratio` - The left side's share of the width; kept inside
    ///   [`crate::split::RATIO_RANGE`].
    ///
    /// # Returns
    ///
    /// Whether the ratio changed.
    pub fn set_side_by_side_ratio(&mut self, ratio: f64) -> bool {
        let ratio = crate::split::clamp_ratio(ratio);
        let changed = self.side_by_side.ratio != ratio;
        self.side_by_side.ratio = ratio;
        changed
    }

    /// The site to open beside `active` when side by side starts: the one
    /// remembered, while it is still shown in the menus and is not
    /// `active`, else the first other site in the menus (or `active`
    /// itself, as two of the same site work too).
    ///
    /// # Arguments
    ///
    /// * `active` - The site of the side that stays active.
    pub fn side_by_side_site(&self, active: Platform) -> Platform {
        let visible = self.visible_sites();
        Platform::from_id(&self.side_by_side.site)
            .filter(|&site| site != active && visible.contains(&site))
            .or_else(|| visible.iter().copied().find(|&site| site != active))
            .unwrap_or(active)
    }

    /// Global media key settings (read-only).
    pub fn shortcuts(&self) -> &ShortcutsConfig {
        &self.shortcuts
    }

    /// Replace the keys of the actions the Shortcuts window lists. Other
    /// entries (a site that is gone, an action of a newer build) are kept.
    ///
    /// # Arguments
    ///
    /// * `keys` - Each listed action's key; the ones without a key left
    ///   out.
    ///
    /// # Returns
    ///
    /// `true` if this changed the setting.
    pub fn set_shortcut_keys(&mut self, keys: BTreeMap<String, String>) -> bool {
        let mut next = self.shortcuts.keys.clone();
        next.retain(|name, _| !crate::shortcut_editor::is_action(name));
        next.extend(keys);
        if next == self.shortcuts.keys {
            return false;
        }
        self.shortcuts.keys = next;
        true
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

    /// Switch the speed controller on or off (menu bar).
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    pub fn set_speed_controller(&mut self, on: bool) {
        self.options.speed_controller = on;
    }

    /// Put the speed overlay in another corner of the video (menu bar).
    ///
    /// # Arguments
    ///
    /// * `corner` - The new corner.
    pub fn set_speed_overlay_corner(&mut self, corner: OverlayCorner) {
        self.options.speed_overlay_corner = corner;
    }

    /// Give the app's own pages another theme (menu bar).
    ///
    /// # Arguments
    ///
    /// * `theme` - The new theme.
    pub fn set_page_theme(&mut self, theme: crate::page_theme::PageTheme) {
        self.options.page_theme = theme;
    }

    /// True unless the speed controls are switched off for `platform`
    /// (Settings → Speed controls). The site's own setting: the speed
    /// controls also need `options.speedController`.
    ///
    /// # Arguments
    ///
    /// * `platform` - The site to ask about.
    pub fn site_speed_controller(&self, platform: Platform) -> bool {
        !self
            .sites
            .get(platform.id())
            .is_some_and(|site| site.speed_controller_off)
    }

    /// Switch the speed controls on or off for one site (menu bar).
    ///
    /// # Arguments
    ///
    /// * `platform` - The site.
    /// * `on` - The new state.
    ///
    /// # Returns
    ///
    /// `true` if this changed the setting.
    pub fn set_site_speed_controller(&mut self, platform: Platform, on: bool) -> bool {
        if on == self.site_speed_controller(platform) {
            return false;
        }
        self.site_state(platform).speed_controller_off = !on;
        true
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

    /// Change YouTube's tweaks (menu bar → Settings → YouTube).
    ///
    /// # Arguments
    ///
    /// * `tweaks` - The new settings.
    pub fn set_youtube_tweaks(&mut self, tweaks: crate::youtube_tweaks::Tweaks) {
        self.youtube.tweaks = tweaks;
    }

    /// Switch a bundled browser extension on or off (menu bar).
    ///
    /// # Arguments
    ///
    /// * `ext` - Which extension.
    /// * `on` - The new state.
    pub fn set_extension(&mut self, ext: Bundled, on: bool) {
        match ext {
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
        self.sites
            .get(platform.id())
            .map_or("", |site| site.last_url.as_str())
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
        let changed = !url.is_empty() && self.last_url(platform) != url;
        if changed {
            url.clone_into(&mut self.site_state(platform).last_url);
        }
        changed
    }

    /// The URL to open at startup: [`Config::start_url_for`] the main site.
    pub fn start_url(&self) -> String {
        self.start_url_for(self.platform())
    }

    /// Where `platform` opens at startup: its last page when
    /// `options.resumeOnStart` is on and that page is still on the site,
    /// else its home page.
    ///
    /// # Arguments
    ///
    /// * `platform` - The site.
    pub fn start_url_for(&self, platform: Platform) -> String {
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
    fn sites_with_a_name_home_and_domain_are_custom() {
        let cfg: Config = serde_json::from_str(
            r#"{ "sites": {
                "kick": { "lastUrl": "https://kick.com/x" },
                "mytv": { "name": "My TV", "home": "https://tv.example.com/",
                          "domain": "example.com", "signIn": ["auth.example.net"] },
                "half": { "name": "Half" }
            } }"#,
        )
        .expect("valid config");

        let custom = cfg.custom_sites();

        assert_eq!(
            custom,
            [CustomSite {
                id: "mytv".to_owned(),
                name: "My TV".to_owned(),
                home: "https://tv.example.com/".to_owned(),
                domain: "example.com".to_owned(),
                sign_in: vec!["auth.example.net".to_owned()],
            }]
        );
        let json = serde_json::to_value(&cfg).expect("serialises");
        assert_eq!(json["sites"]["mytv"]["signIn"][0], "auth.example.net");
        assert!(json["sites"]["kick"].get("name").is_none());
        assert!(json["sites"]["kick"].get("signIn").is_none());
    }

    #[test]
    fn the_add_sites_window_replaces_only_whole_custom_sites() {
        let mut cfg: Config = serde_json::from_str(
            r#"{ "sites": {
                "kick": { "lastUrl": "https://kick.com/x" },
                "old": { "name": "Old", "home": "https://old.example.com/",
                         "domain": "old.example.com", "lastUrl": "https://old.example.com/v" },
                "half": { "name": "Half" }
            } }"#,
        )
        .expect("valid config");
        let new = CustomSite {
            id: "ppv.st".to_owned(),
            name: "PPV".to_owned(),
            home: "https://ppv.st/".to_owned(),
            domain: "ppv.st".to_owned(),
            sign_in: Vec::new(),
        };

        assert!(cfg.set_custom_sites(std::slice::from_ref(&new)));
        assert!(!cfg.set_custom_sites(std::slice::from_ref(&new)));

        assert_eq!(cfg.custom_sites(), [new]);
        assert!(!cfg.sites.contains_key("old"));
        assert!(cfg.sites.contains_key("half"));
        assert_eq!(cfg.last_url(Platform::Kick), "https://kick.com/x");
    }

    #[test]
    fn side_by_side_remembers_the_other_site_and_a_sane_ratio() {
        let mut cfg = Config::default();

        assert!(!cfg.side_by_side().on);
        assert_eq!(cfg.side_by_side_site(Platform::Youtube), Platform::Twitch);
        assert!(cfg.set_side_by_side(true, Some(Platform::Kick)));
        assert!(!cfg.set_side_by_side(true, None));
        assert_eq!(cfg.side_by_side_site(Platform::Youtube), Platform::Kick);
        // Not the same site twice while another one is shown.
        assert_eq!(cfg.side_by_side_site(Platform::Kick), Platform::Youtube);
        assert!(cfg.set_side_by_side_ratio(0.99));
        assert_eq!(cfg.side_by_side().ratio, 0.8);
        assert!(!cfg.set_side_by_side_ratio(0.9));

        let json = serde_json::to_value(&cfg).expect("serialises");
        assert_eq!(json["sideBySide"]["on"], true);
        assert_eq!(json["sideBySide"]["site"], "kick");
    }

    #[test]
    fn a_hidden_or_unknown_site_is_not_opened_beside() {
        let mut cfg = Config::default();
        cfg.set_side_by_side(true, Some(Platform::Kick));
        cfg.set_site_visible(Platform::Kick, false);

        assert_eq!(cfg.side_by_side_site(Platform::Youtube), Platform::Twitch);
        assert_eq!(cfg.side_by_side_site(Platform::Twitch), Platform::Youtube);
    }

    #[test]
    fn defaults() {
        let json = serde_json::to_value(Config::default()).unwrap();
        assert_eq!(json["version"], VERSION);
        assert_eq!(json["window"]["size"]["width"], 1280.0);
        assert_eq!(json["site"], "youtube");
        assert_eq!(json["sites"]["kick"]["lastUrl"], "");
        assert_eq!(json["sites"]["kick"]["hidden"], false);
        assert_eq!(json["options"]["tray"], true);
        assert_eq!(json["options"]["closeToTray"], false);
        assert_eq!(json["shortcuts"]["mediaKeys"], true);
        assert_eq!(json["shortcuts"]["keys"], serde_json::json!({}));
        assert_eq!(json["youtube"]["adblock"], true);
        assert_eq!(json["youtube"]["sponsorBlock"], true);
        assert_eq!(json["youtube"]["quality"], "auto");
        assert_eq!(json["youtube"]["hidePromotions"], true);
        assert!(json["youtube"].get("tweaks").is_none());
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
    fn youtube_tweaks_sit_beside_the_other_keys_once() {
        let src = r#"{ "youtube": { "quality": "hd1440", "hideShorts": true, "y": 2 } }"#;

        let cfg: Config = serde_json::from_str(src).expect("valid config");
        let text = serde_json::to_string(&cfg).expect("serialises");

        assert_eq!(
            cfg.youtube().tweaks.quality,
            crate::youtube_tweaks::Quality::Hd1440
        );
        assert!(cfg.youtube().tweaks.hide_shorts);
        assert!(!cfg.youtube().extra.contains_key("quality"));
        assert_eq!(text.matches(r#""quality":"hd1440""#).count(), 1);
        assert_eq!(text.matches(r#""y":2"#).count(), 1);
    }

    #[test]
    fn unknown_platform_falls_back() {
        let cfg: Config = serde_json::from_str(r#"{ "site": "dailymotion" }"#).unwrap();
        assert_eq!(cfg.platform(), Platform::Youtube);
        assert_eq!(cfg.site, "dailymotion"); // kept as-is for a newer build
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
    fn shortcut_keys_are_replaced_but_unknown_names_kept() {
        let mut cfg: Config = serde_json::from_str(
            r#"{ "shortcuts": { "keys": { "next": "Ctrl+N", "gone.example": "Ctrl+G" } } }"#,
        )
        .expect("valid config");
        let keys = |entries: &[(&str, &str)]| {
            entries
                .iter()
                .map(|(name, key)| ((*name).to_owned(), (*key).to_owned()))
                .collect::<BTreeMap<_, _>>()
        };

        assert!(cfg.set_shortcut_keys(keys(&[("mute", "Ctrl+M")])));
        assert!(!cfg.set_shortcut_keys(keys(&[("mute", "Ctrl+M")])));

        assert_eq!(
            cfg.shortcuts().keys,
            keys(&[("gone.example", "Ctrl+G"), ("mute", "Ctrl+M")])
        );
    }

    #[test]
    fn only_a_removed_sites_leftover_entry_counts_as_removed() {
        let leftover = SiteState {
            last_url: "https://tv.example.com/watch/1".into(),
            ..SiteState::default()
        };
        let still_added = SiteState {
            name: Some("TV".into()),
            home: Some("https://tv.example.com/".into()),
            domain: Some("tv.example.com".into()),
            ..leftover.clone()
        };

        assert!(leftover.is_removed_site(true));
        assert!(!still_added.is_removed_site(true));
        // A built-in site, or one this build does not know, is kept.
        assert!(!leftover.is_removed_site(false));
    }

    #[test]
    fn built_in_and_unknown_site_entries_are_still_written() {
        let mut cfg: Config = serde_json::from_str(
            r#"{ "sites": { "newsite": { "lastUrl": "https://n.example/" } } }"#,
        )
        .expect("valid config");
        cfg.set_last_url(Platform::Youtube, "https://www.youtube.com/watch?v=abc");

        let json = serde_json::to_value(&cfg).expect("serialises");

        assert_eq!(json["sites"]["newsite"]["lastUrl"], "https://n.example/");
        assert_eq!(
            json["sites"]["youtube"]["lastUrl"],
            "https://www.youtube.com/watch?v=abc"
        );
    }

    #[test]
    fn page_theme_starts_dark_and_saves_under_its_name() {
        use crate::page_theme::PageTheme;
        let mut cfg = Config::default();
        assert_eq!(cfg.options().page_theme, PageTheme::Dark);

        cfg.set_page_theme(PageTheme::Gray);

        let json = serde_json::to_value(&cfg).expect("serialises");
        assert_eq!(json["options"]["pageTheme"], "gray");
    }

    #[test]
    fn speed_overlay_corner_starts_top_left_and_saves_in_kebab_case() {
        let mut cfg = Config::default();
        assert_eq!(cfg.options().speed_overlay_corner, OverlayCorner::TopLeft);

        cfg.set_speed_overlay_corner(OverlayCorner::BottomRight);

        let json = serde_json::to_value(&cfg).expect("serialises");
        assert_eq!(json["options"]["speedOverlayCorner"], "bottom-right");
        let back: Config = serde_json::from_value(json).expect("parses");
        assert_eq!(
            back.options().speed_overlay_corner,
            OverlayCorner::BottomRight
        );
    }

    #[test]
    fn speed_controls_switch_off_per_site_and_only_then_are_written() {
        let mut cfg = Config::default();

        assert!(cfg.set_site_speed_controller(Platform::Jellyfin, false));
        assert!(!cfg.set_site_speed_controller(Platform::Jellyfin, false));

        assert!(!cfg.site_speed_controller(Platform::Jellyfin));
        assert!(cfg.site_speed_controller(Platform::Youtube));
        let json = serde_json::to_value(&cfg).expect("serialises");
        assert_eq!(json["sites"]["jellyfin"]["speedControllerOff"], true);
        assert!(json["sites"]["youtube"].get("speedControllerOff").is_none());
    }

    #[test]
    fn hidden_sites_leave_the_menus() {
        let mut cfg = Config::default();

        assert!(cfg.set_site_visible(Platform::Kick, false));
        assert!(!cfg.set_site_visible(Platform::Kick, false));

        assert!(!cfg.is_site_visible(Platform::Kick));
        assert!(!cfg.visible_sites().contains(&Platform::Kick));
        assert_eq!(cfg.visible_sites().len(), Platform::all().len() - 1);
        let json = serde_json::to_value(&cfg).expect("serialises");
        assert_eq!(json["sites"]["kick"]["hidden"], true);

        assert!(cfg.set_site_visible(Platform::Kick, true));
        assert_eq!(cfg.visible_sites(), Platform::all());
    }

    #[test]
    fn the_last_visible_site_cannot_be_hidden() {
        let mut cfg = Config::default();
        let (last, others) = Platform::all().split_last().expect("sites exist");
        for &platform in others {
            assert!(cfg.set_site_visible(platform, false));
        }

        assert!(!cfg.set_site_visible(*last, false));
        assert_eq!(cfg.visible_sites(), [*last]);
    }

    #[test]
    fn a_hidden_start_site_falls_back_to_the_first_shown() {
        let mut cfg = Config {
            site: "youtube".into(),
            ..Config::default()
        };
        cfg.set_site_visible(Platform::Youtube, false);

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
            site: "jellyfin".into(),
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
                Platform::Iheartradio,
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
                site: platform.id().into(),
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
        cfg.set_last_url(Platform::Youtube, "https://www.youtube.com/watch?v=abc");
        assert_eq!(cfg.start_url(), "https://www.youtube.com/");
        cfg.options.resume_on_start = true;
        assert_eq!(cfg.start_url(), "https://www.youtube.com/watch?v=abc");
        cfg.set_last_url(Platform::Youtube, "https://evil.example/");
        assert_eq!(cfg.start_url(), "https://www.youtube.com/");
    }

    #[test]
    fn start_url_follows_platform() {
        let mut cfg = Config {
            site: "twitch".into(),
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

        assert_eq!(loaded.platform(), Platform::Youtube);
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

        assert_eq!(loaded.platform(), Platform::Youtube);
        fs::remove_dir_all(&base).expect("clean up");
    }

    #[test]
    fn setters_report_whether_anything_changed() {
        let mut cfg = Config::default();

        assert!(!cfg.set_platform(Platform::Youtube));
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

        let first = cfg.set_last_url(Platform::Youtube, url);
        let again = cfg.set_last_url(Platform::Youtube, url);
        let empty = cfg.set_last_url(Platform::Youtube, "");

        assert_eq!((first, again, empty), (true, false, false));
        assert_eq!(cfg.last_url(Platform::Youtube), url);
        assert_eq!(cfg.last_url(Platform::Twitch), "");
    }

    /// A 1.10.0 config.json with every kind of setting in it.
    const V1_FILE: &str = r#"{
        "window-size": { "width": 1600.0, "height": 900.0 },
        "window-maximized": true,
        "window-position": { "x": 10.0, "y": 20.0 },
        "platform": "kick",
        "options": { "tray": false, "hiddenSites": ["Rumble", "seeburg"], "zoomFactor": 1.5 },
        "youtube": { "lastUrl": "https://www.youtube.com/watch?v=abc", "adblock": false, "improvedTube": true },
        "twitch": { "lastUrl": "https://www.twitch.tv/x", "betterTtv": true },
        "kick": { "lastUrl": "https://kick.com/y", "handEdited": 1 },
        "pluto": { "lastUrl": "" },
        "jellyfin": { "servers": ["http://192.168.1.20:8096"], "lastUrl": "http://192.168.1.20:8096/web/" },
        "filterLists": { "enabled": false },
        "future": [1]
    }"#;

    #[test]
    fn a_version_1_file_is_converted() {
        let (cfg, converted) = Config::parse(V1_FILE).expect("valid config");

        assert_eq!(converted, Some(1));
        assert_eq!(cfg.version, VERSION);
        assert_eq!(
            cfg.window_size(),
            WindowSize {
                width: 1600.0,
                height: 900.0
            }
        );
        assert!(cfg.window_maximized());
        assert_eq!(cfg.window_position(), WindowPosition { x: 10.0, y: 20.0 });
        assert_eq!(cfg.platform(), Platform::Kick);
        assert!(!cfg.options().tray);
        assert_eq!(cfg.zoom(), 1.5);
        assert!(!cfg.is_site_visible(Platform::Rumble));
        assert!(!cfg.is_site_visible(Platform::Seeburg));
        assert!(cfg.is_site_visible(Platform::Kick));
        assert_eq!(
            cfg.last_url(Platform::Youtube),
            "https://www.youtube.com/watch?v=abc"
        );
        assert_eq!(cfg.last_url(Platform::Twitch), "https://www.twitch.tv/x");
        assert_eq!(cfg.last_url(Platform::Kick), "https://kick.com/y");
        assert_eq!(
            cfg.last_url(Platform::Jellyfin),
            "http://192.168.1.20:8096/web/"
        );
        assert!(!cfg.youtube().adblock);
        assert!(cfg.twitch().better_ttv);
        assert_eq!(cfg.jellyfin_servers().len(), 1);
        assert!(!cfg.filter_lists().enabled);
    }

    #[test]
    fn the_version_1_layout_is_what_1x_reads() {
        let (cfg, _) = Config::parse(V1_FILE).expect("valid config");

        let v1 = cfg.to_v1();

        assert!(v1.get("version").is_none());
        assert!(v1.get("sites").is_none());
        assert!(v1.get("window").is_none());
        assert_eq!(v1["window-size"]["width"], 1600.0);
        assert_eq!(v1["window-maximized"], true);
        assert_eq!(v1["window-position"]["y"], 20.0);
        assert_eq!(v1["platform"], "kick");
        assert_eq!(
            v1["options"]["hiddenSites"],
            serde_json::json!(["rumble", "seeburg"])
        );
        assert_eq!(v1["kick"]["lastUrl"], "https://kick.com/y");
        assert_eq!(v1["kick"]["handEdited"], 1);
        assert_eq!(
            v1["youtube"]["lastUrl"],
            "https://www.youtube.com/watch?v=abc"
        );
        assert_eq!(v1["youtube"]["adblock"], false);
        assert_eq!(v1["future"][0], 1);
    }

    #[test]
    fn going_to_1x_and_back_loses_nothing() {
        let (cfg, _) = Config::parse(V1_FILE).expect("valid config");

        let text = serde_json::to_string(&cfg.to_v1()).expect("serialises");
        let (back, converted) = Config::parse(&text).expect("valid config");

        assert_eq!(converted, Some(1));
        assert_eq!(
            serde_json::to_value(&back).expect("serialises"),
            serde_json::to_value(&cfg).expect("serialises")
        );
    }

    #[test]
    fn the_1x_copy_is_written_once() {
        let base = temp_base("v1_copy");
        let path = base.join("config.json");

        let written = Config::default().write_v1_copy(&path).expect("written");
        let again = Config::default().write_v1_copy(&path);

        assert_eq!(written, base.join(V1_COPY));
        let text = fs::read_to_string(&written).expect("copy");
        assert!(text.contains("\"window-size\""));
        assert!(matches!(again, Err(V1CopyError::Exists(p)) if p == written));
        fs::remove_dir_all(&base).expect("clean up");
    }

    #[test]
    fn conversion_keeps_unknown_keys_and_drops_the_old_ones() {
        let (cfg, _) = Config::parse(V1_FILE).expect("valid config");

        let json = serde_json::to_value(&cfg).expect("serialises");

        assert_eq!(json["future"][0], 1);
        assert_eq!(json["sites"]["kick"]["handEdited"], 1);
        for old in [
            "window-size",
            "window-maximized",
            "window-position",
            "platform",
            "kick",
            "pluto",
        ] {
            assert!(json.get(old).is_none(), "{old} is still there");
        }
        assert!(json["options"].get("hiddenSites").is_none());
        assert!(json["youtube"].get("lastUrl").is_none());
        assert!(json["youtube"].get("improvedTube").is_none());
        assert!(json["jellyfin"].get("lastUrl").is_none());
    }

    #[test]
    fn a_current_or_newer_file_is_read_as_it_is() {
        let current = r#"{ "version": 2, "site": "twitch", "platform": "kick" }"#;
        let newer = r#"{ "version": 3, "site": "twitch", "sites": { "x": { "y": 1 } } }"#;

        let (cfg, converted) = Config::parse(current).expect("valid config");
        let (newer_cfg, newer_converted) = Config::parse(newer).expect("valid config");

        assert_eq!((converted, cfg.platform()), (None, Platform::Twitch));
        assert_eq!(newer_converted, None);
        let json = serde_json::to_value(&newer_cfg).expect("serialises");
        assert_eq!(json["version"], 3);
        assert_eq!(json["sites"]["x"]["y"], 1);
    }

    #[test]
    fn loading_a_version_1_file_keeps_the_original_once() {
        let base = temp_base("v1_backup");
        let path = base.join("config.json");
        let backup = base.join("config.v1.json");
        fs::write(&path, V1_FILE).expect("write");

        let cfg = Config::load_from(&path);
        fs::write(&path, "{}").expect("write");
        Config::load_from(&path);

        assert_eq!(cfg.platform(), Platform::Kick);
        assert_eq!(fs::read_to_string(&backup).expect("backup"), V1_FILE);
        fs::remove_dir_all(&base).expect("clean up");
    }

    #[test]
    fn a_site_added_later_starts_with_nothing_stored() {
        let cfg: Config = serde_json::from_str(r#"{ "sites": {} }"#).expect("valid config");

        assert_eq!(cfg.last_url(Platform::Pluto), "");
        assert!(cfg.is_site_visible(Platform::Pluto));
    }
}
