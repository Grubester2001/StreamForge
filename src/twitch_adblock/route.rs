//! Routing Twitch's playlists through the app's own URL scheme: how the
//! ad blocker reaches them on Linux, where WebKitGTK cannot hand the app
//! the requests a page makes, as WebView2 does on Windows.
//!
//! adblock.js wraps Twitch's video Web Worker so that the worker asks for
//! each playlist at [`PLAYLIST_ROUTE`] plus the playlist's own address.
//! The app's scheme handler (src/twitch_adblock/webkit.rs) answers that
//! with the [`Engine`](super::Engine)'s rewritten playlist, in which each
//! ad segment points at [`BLANK_VIDEO_URL`] instead (see
//! [`redirect_ad_segments`]). Video segments themselves still come
//! straight from Twitch.
//!
//! Everything here is plain text work, built and tested on every system.

use std::borrow::Cow;
use url::Url;

/// Where the worker sends a playlist request: this, then the playlist's
/// address, percent-encoded.
pub const PLAYLIST_ROUTE: &str = "streamforge://localhost/twitch-adblock/playlist?url=";

/// What an ad segment in a routed playlist is replaced with.
pub const BLANK_VIDEO_URL: &str = "streamforge://localhost/twitch-adblock/blank.mp4";

/// The path below which every routed address lies.
const PATH: &str = "/twitch-adblock/";

/// What a routed address asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Routed {
    /// A playlist, by its own (Twitch) address.
    Playlist(String),
    /// The blank video that stands in for an ad segment.
    BlankVideo,
}

/// Whether `url` is one of the ad blocker's routed addresses rather than
/// one of the app's own pages.
///
/// # Arguments
///
/// * `url` - An address of the app's URL scheme.
pub fn is_routed(url: &Url) -> bool {
    url.path().starts_with(PATH)
}

/// What a routed address asks for.
///
/// # Arguments
///
/// * `url` - An address for which [`is_routed`] holds.
///
/// # Returns
///
/// `None` for an unknown path, or a playlist address that is not an
/// `https` address on one of Twitch's video hosts: the route fetches
/// nothing else.
pub fn parse(url: &Url) -> Option<Routed> {
    match url.path().strip_prefix(PATH)? {
        "blank.mp4" => Some(Routed::BlankVideo),
        "playlist" => {
            // `query_pairs` undoes the percent-encoding, as `URLSearchParams`
            // would in JavaScript.
            let target = url
                .query_pairs()
                .find_map(|(key, value)| (key == "url").then_some(value))?;
            let parsed = Url::parse(&target).ok()?;
            let on_video_host =
                parsed.scheme() == "https" && parsed.host_str().is_some_and(super::is_video_host);
            on_video_host.then(|| Routed::Playlist(target.into_owned()))
        }
        _ => None,
    }
}

/// Point a playlist's ad segments at [`BLANK_VIDEO_URL`].
///
/// # Arguments
///
/// * `playlist` - An HLS playlist, as the engine returns it.
/// * `is_ad` - Whether a segment address is an ad segment (the engine's
///   [`classify`](super::Engine::classify)).
///
/// # Returns
///
/// The playlist unchanged (borrowed, no copy) when it has no ad segment,
/// otherwise a copy with each ad segment's line replaced.
///
/// # Examples
///
/// ```
/// use streamforge::twitch_adblock::route::{BLANK_VIDEO_URL, redirect_ad_segments};
///
/// let playlist = "#EXTINF:2.000,live\nhttps://cdn/ad.ts\n";
/// let out = redirect_ad_segments(playlist, |url| url.ends_with("ad.ts"));
/// assert_eq!(out, format!("#EXTINF:2.000,live\n{BLANK_VIDEO_URL}\n"));
/// ```
pub fn redirect_ad_segments(playlist: &str, is_ad: impl Fn(&str) -> bool) -> Cow<'_, str> {
    // Tags and blank lines start with `#` or are empty; every other line is
    // a segment address.
    let is_ad_line = |line: &str| {
        let line = line.trim_end();
        !line.is_empty() && !line.starts_with('#') && is_ad(line)
    };
    if !playlist.lines().any(is_ad_line) {
        return Cow::Borrowed(playlist);
    }
    let mut out = String::with_capacity(playlist.len());
    // `split_inclusive` keeps each line's own ending ("\n" or "\r\n").
    for line in playlist.split_inclusive('\n') {
        if is_ad_line(line) {
            out.push_str(BLANK_VIDEO_URL);
            out.push_str(&line[line.trim_end().len()..]);
        } else {
            out.push_str(line);
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routed(target: &str) -> Url {
        let encoded: String = url::form_urlencoded::byte_serialize(target.as_bytes()).collect();
        Url::parse(&format!("{PLAYLIST_ROUTE}{encoded}")).expect("valid route")
    }

    // Windows serves the app's pages at another address (WebView2 maps
    // custom schemes to `http://<scheme>.localhost/`) and needs no routes.
    #[cfg(not(windows))]
    #[test]
    fn routes_live_on_the_app_pages_origin() {
        for route in [PLAYLIST_ROUTE, BLANK_VIDEO_URL] {
            assert!(route.starts_with(crate::jellyfin::PAGES_ORIGIN), "{route}");
        }
    }

    #[test]
    fn a_routed_playlist_gives_back_its_address() {
        let target = "https://usher.ttvnw.net/api/channel/hls/somebody.m3u8?sig=a%2Fb&token=x";

        let url = routed(target);

        assert!(is_routed(&url));
        assert_eq!(parse(&url), Some(Routed::Playlist(target.to_owned())));
    }

    #[test]
    fn only_twitch_video_hosts_are_fetched() {
        assert_eq!(parse(&routed("https://example.com/a.m3u8")), None);
        assert_eq!(parse(&routed("http://usher.ttvnw.net/a.m3u8")), None);
        assert_eq!(parse(&routed("https://ttvnw.net.example.com/a.m3u8")), None);
        assert_eq!(parse(&routed("not a url")), None);
        let no_target = Url::parse("streamforge://localhost/twitch-adblock/playlist").expect("url");
        assert_eq!(parse(&no_target), None);
    }

    #[test]
    fn the_blank_video_and_app_pages() {
        let blank = Url::parse(BLANK_VIDEO_URL).expect("url");
        assert_eq!(parse(&blank), Some(Routed::BlankVideo));

        let page = Url::parse(crate::jellyfin::CONNECT_URL).expect("url");
        assert!(!is_routed(&page));
        let unknown = Url::parse("streamforge://localhost/twitch-adblock/other").expect("url");
        assert_eq!(parse(&unknown), None);
    }

    #[test]
    fn only_ad_segments_are_redirected() {
        let playlist = "#EXTM3U\r\n#EXTINF:2.000,Amazon\r\nhttps://cdn/ad1.ts\r\n\
                        #EXTINF:2.000,live\r\nhttps://cdn/live1.ts\r\n";

        let out = redirect_ad_segments(playlist, |url| url.contains("/ad"));

        assert_eq!(
            out,
            format!(
                "#EXTM3U\r\n#EXTINF:2.000,Amazon\r\n{BLANK_VIDEO_URL}\r\n\
                 #EXTINF:2.000,live\r\nhttps://cdn/live1.ts\r\n"
            )
        );
    }

    #[test]
    fn a_playlist_without_ads_is_not_copied() {
        let playlist = "#EXTM3U\n#EXTINF:2.000,live\nhttps://cdn/live1.ts";

        let out = redirect_ad_segments(playlist, |_| false);

        assert!(matches!(out, Cow::Borrowed(_)));
    }
}
