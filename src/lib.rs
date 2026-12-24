//! The platform-independent core of StreamForge, as a library.
//!
//! The app itself is the `streamforge` binary (src/main.rs), which builds on
//! these modules. Keeping them in a library lets the benchmarks (benches/)
//! and doc tests use them, the way a Python package is imported by its
//! scripts and test suite.
//!
//! | Module              | What it holds                                      |
//! |---------------------|----------------------------------------------------|
//! | [`betterttv`]       | BetterTTV on Twitch: download, serve, load         |
//! | [`blocklist`]       | Filter-list ad and tracker blocking, on all sites  |
//! | [`config`]          | The settings file                                  |
//! | [`extensions`]      | Browser extensions bundled with the app (WebView2) |
//! | [`http`]            | The HTTP client the ad blockers share              |
//! | [`jellyfin`]        | Jellyfin servers: addresses, setup page, choosing  |
//! | [`page_theme`]      | The colours of the app's own pages                 |
//! | [`platform`]        | Which sites exist and what differs between them    |
//! | [`random`]          | Random identifiers                                 |
//! | [`recovery`]        | Reloading a page whose process died                |
//! | [`settings_page`]   | The Settings window: the switches, by section      |
//! | [`shortcut_editor`] | The Shortcuts page: the global shortcuts           |
//! | [`site_editor`]     | The Your sites page: the user's own sites          |
//! | [`twitch_adblock`]  | Twitch ad blocking (a port of `vaft`)              |
//! | [`youtube_tweaks`]  | YouTube's quality, theme and hidden parts          |

pub mod betterttv;
pub mod blocklist;
pub mod config;
pub mod extensions;
pub mod http;
pub mod jellyfin;
#[cfg(test)]
mod js_check;
pub mod page_theme;
pub mod platform;
pub mod random;
pub mod recovery;
pub mod settings_page;
pub mod shortcut_editor;
pub mod site_editor;
pub mod split;
pub mod sponsorblock;
pub mod twitch_adblock;
pub mod youtube_tweaks;
pub mod zoom;
