//! Twitch ad blocking: a Rust port of TwitchAdSolutions' `vaft` script
//! (<https://github.com/pixeltris/TwitchAdSolutions>, version 37.0.0).
//!
//! The script has two halves, and so does this port:
//!
//! | Original (JavaScript)                         | Here                         |
//! |-----------------------------------------------|------------------------------|
//! | worker: `processM3U8`, `stripAdSegments`, ... | [`engine`] + [`m3u8`] (Rust) |
//! | worker: replacing Twitch's video Web Worker   | Windows: src/twitch_adblock/webview.rs, WebView2 request interception (Rust) |
//! |                                               | Linux: adblock.js routes the worker's playlists to [`route`], answered by src/twitch_adblock/webkit.rs |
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
pub mod route;
#[cfg(target_os = "linux")]
pub mod webkit;
#[cfg(windows)]
pub mod webview;

pub use engine::Engine;
pub use options::Options;

/// The domains of the hosts that serve Twitch video: usher (master
/// playlists), `*.playlist.ttvnw.net` (variants) and the segment CDNs.
/// The filter lists leave requests to these to the ad blocker.
pub const VIDEO_DOMAINS: [&str; 2] = ["ttvnw.net", "live-video.net"];

/// Whether `host` serves Twitch video (a subdomain of one of
/// [`VIDEO_DOMAINS`]).
///
/// # Arguments
///
/// * `host` - A request's host name.
///
/// # Returns
///
/// `true` for the playlist and segment hosts.
pub fn is_video_host(host: &str) -> bool {
    VIDEO_DOMAINS.iter().any(|domain| {
        host.strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// The `Access-Control-Allow-Origin` value for an answer to a request sent
/// from `origin`.
///
/// Twitch's video worker fetches playlists across origins, so its pages
/// need this header to read the answers. Only Twitch's own pages
/// (`https://*.twitch.tv`) get it; for any other origin there is none, and
/// the browser withholds the response from that page. A request without an
/// `Origin` header is not a cross-origin read, so `*` is harmless there.
///
/// # Arguments
///
/// * `origin` - The request's `Origin` header, if any.
///
/// # Returns
///
/// The header's value, or `None` for a foreign origin. A value other than
/// `*` also allows credentials (`Access-Control-Allow-Credentials: true`).
pub fn allowed_origin(origin: Option<&str>) -> Option<&str> {
    match origin {
        None => Some("*"),
        Some(origin) if is_twitch_origin(origin) => Some(origin),
        Some(origin) => {
            log::debug!(target: "twitch-adblock", "no CORS headers for origin {origin}");
            None
        }
    }
}

/// `https://` plus `twitch.tv` or one of its subdomains.
fn is_twitch_origin(origin: &str) -> bool {
    url::Url::parse(origin).is_ok_and(|url| {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|h| crate::platform::Platform::Twitch.owns_host(h))
    })
}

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
        // Linux: where the worker sends its playlists (see [`route`]).
        // Windows intercepts them in WebView2 instead.
        "workerRoute": cfg!(target_os = "linux").then_some(route::PLAYLIST_ROUTE),
        "videoDomains": VIDEO_DOMAINS,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_hosts_are_subdomains_of_the_video_domains() {
        assert!(is_video_host("video-edge-1.abs.hls.ttvnw.net"));
        assert!(is_video_host("video-weaver.fra05.hls.ttvnw.net"));
        assert!(is_video_host("d1m7jfoe9zdc1j.live-video.net"));
        assert!(!is_video_host("ads.example.com"));
        assert!(!is_video_host("www.twitch.tv"));
        assert!(!is_video_host("evilttvnw.net"));
    }

    #[test]
    fn cors_only_for_twitch_pages() {
        assert_eq!(
            allowed_origin(Some("https://www.twitch.tv")),
            Some("https://www.twitch.tv")
        );
        assert_eq!(
            allowed_origin(Some("https://player.twitch.tv")),
            Some("https://player.twitch.tv")
        );
        for foreign in [
            "https://evil.example",
            "https://twitch.tv.evil.example",
            "http://www.twitch.tv",
            "null",
        ] {
            assert_eq!(allowed_origin(Some(foreign)), None, "{foreign}");
        }
        assert_eq!(allowed_origin(None), Some("*"));
    }

    #[test]
    fn the_worker_route_is_only_given_on_linux() {
        let script = page_script(&Options::default());

        assert_eq!(
            script.contains(route::PLAYLIST_ROUTE),
            cfg!(target_os = "linux")
        );
    }
}
