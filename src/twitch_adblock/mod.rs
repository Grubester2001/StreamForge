//! Twitch ad blocking: a Rust port of TwitchAdSolutions' `vaft` script
//! (<https://github.com/pixeltris/TwitchAdSolutions>, version 37.0.0).
//!
//! The script has two halves, and so does this port:
//!
//! | Original (JavaScript)                         | Here                         |
//! |-----------------------------------------------|------------------------------|
//! | worker: `processM3U8`, `stripAdSegments`, ... | [`engine`] + [`m3u8`] (Rust) |
//! | worker: replacing Twitch's video Web Worker   | src/twitch_adblock/webview.rs: WebView2 request interception (Rust) |
//! | page: GQL header capture, player-type swap, player reload, banner, buffering fix | `src/platform/twitch/adblock.js` |
//! | `declareOptions`                              | [`options`] (config.json `twitch.adblock`) |
//!
//! Everything that decides *what* to do with Twitch's video traffic is
//! Rust. Only what has to touch the page itself stays JavaScript.
//!
//! Toggled with `"twitch": { "adblock": { "enabled": ... } }`, or live from
//! the menu bar (Settings → Block Twitch ads).

pub mod engine;
pub mod m3u8;
pub mod options;
pub mod pool;
#[cfg(windows)]
pub mod webview;

pub use engine::Engine;
pub use options::Options;

/// The domains of the hosts that serve Twitch video: usher (master
/// playlists), `*.playlist.ttvnw.net` (variants) and the segment CDNs.
/// The filter lists leave requests to these to the ad blocker.
pub const VIDEO_DOMAINS: [&str; 2] = ["ttvnw.net", "live-video.net"];

/// The page half: adblock.js, preceded by its settings. Registered for every
/// page; it returns early outside twitch.tv.
pub fn page_script(opts: &Options) -> String {
    // serde_json output is always a valid JS literal.
    let settings = serde_json::json!({
        "enabled": opts.enabled,
        "forceAccessTokenPlayerType": opts.force_access_token_player_type,
        "playerBufferingFix": opts.player_buffering_fix,
        "playerBufferingDelay": opts.player_buffering_delay,
        "playerBufferingSameStateCount": opts.player_buffering_same_state_count,
        "playerBufferingDangerZone": opts.player_buffering_danger_zone,
        "playerBufferingDoPlayerReload": opts.player_buffering_do_player_reload,
        "playerBufferingMinRepeatDelay": opts.player_buffering_min_repeat_delay,
        "playerBufferingPrerollCheckEnabled": opts.player_buffering_preroll_check_enabled,
        "playerBufferingPrerollCheckOffset": opts.player_buffering_preroll_check_offset,
    });
    format!(
        "window.__appTwitchAdblockConfig = {settings};\n{}",
        include_str!("../platform/twitch/adblock.js")
    )
}

/// JavaScript that switches the page half on or off.
pub fn set_enabled_js(on: bool) -> String {
    format!("window.__appTwitchAdblock?.setEnabled({on});")
}
