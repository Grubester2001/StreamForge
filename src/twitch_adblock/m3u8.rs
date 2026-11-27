//! HLS playlist helpers: plain text in, plain text out, no I/O.
//!
//! Ports of the playlist functions of TwitchAdSolutions' `vaft` script
//! (`parseAttributes`, `getServerTimeFromM3u8`, `replaceServerTimeInM3u8`,
//! `getStreamUrlForResolution`, `stripAdSegments`, and the HEVC part of its
//! master-playlist handler).
//!
//! Twitch serves two kinds of playlist:
//! * the **master** playlist (`usher.ttvnw.net/.../channel/hls/<channel>.m3u8`)
//!   lists one **variant** playlist per quality, each on an
//!   `#EXT-X-STREAM-INF:RESOLUTION=...,CODECS="..."` line followed by its URL;
//! * each **variant** playlist lists the video segments. Stream segments are
//!   tagged `#EXTINF:2.000,live`; ad segments lack `,live`, and an ad break
//!   carries a `twitch-stitched-ad` marker.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::fmt;

/// Text that marks an ad break in a variant playlist (`AdSignifier`).
pub const AD_SIGNIFIER: &str = "stitched";

/// The URL of a variant playlist, as listed in a master playlist.
///
/// A newtype (a `String` in its own type), so a playlist URL cannot be
/// mixed up with a segment URL, a channel or a player type. Only this
/// module creates them, from the master playlists it parses.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaylistUrl(String);

impl PlaylistUrl {
    fn new(url: &str) -> Self {
        Self(url.trim().to_owned())
    }

    /// The URL as text, for requests and comparisons.
    ///
    /// # Returns
    ///
    /// The URL, without surrounding whitespace.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Lets a `HashMap<PlaylistUrl, _>` be looked up with a plain `&str` (the
/// URL of an intercepted request). Valid because `PlaylistUrl` hashes and
/// compares exactly like the `String` inside it.
impl Borrow<str> for PlaylistUrl {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PlaylistUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One quality listed in a master playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    /// `"1920x1080"`.
    pub resolution: String,
    pub frame_rate: Option<f64>,
    /// `"avc1.64002A,mp4a.40.2"`.
    pub codecs: String,
    /// The variant playlist URL.
    pub url: PlaylistUrl,
}

impl Variant {
    pub fn is_hevc(&self) -> bool {
        is_hevc(&self.codecs)
    }

    /// Width × height, for "closest resolution" comparisons.
    fn pixels(&self) -> Option<u64> {
        pixels(&self.resolution)
    }
}

pub fn is_hevc(codecs: &str) -> bool {
    codecs.starts_with("hev") || codecs.starts_with("hvc")
}

fn is_avc_or_av1(codecs: &str) -> bool {
    codecs.starts_with("avc") || codecs.starts_with("av0")
}

fn pixels(resolution: &str) -> Option<u64> {
    let (w, h) = resolution.split_once('x')?;
    Some(w.trim().parse::<u64>().ok()? * h.trim().parse::<u64>().ok()?)
}

/// `KEY=value,KEY="quoted, value"` → map (quotes removed). A leading
/// `#TAG:` is skipped. (`parseAttributes`)
pub fn parse_attributes(line: &str) -> HashMap<String, String> {
    let body = match line.strip_prefix('#') {
        Some(rest) => rest.split_once(':').map_or("", |(_, attrs)| attrs),
        None => line,
    };
    let mut out = HashMap::new();
    let mut rest = body;
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].trim().to_owned();
        rest = &rest[eq + 1..];
        let value;
        if let Some(quoted) = rest.strip_prefix('"') {
            let end = quoted.find('"').unwrap_or(quoted.len());
            value = quoted[..end].to_owned();
            rest = quoted.get(end + 1..).unwrap_or("");
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            value = rest[..end].to_owned();
            rest = &rest[end..];
        }
        rest = rest.strip_prefix(',').unwrap_or(rest);
        out.insert(key, value);
    }
    out
}

/// Every quality in a master playlist, in playlist order.
pub fn variants(master: &str) -> Vec<Variant> {
    let lines: Vec<&str> = master.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut out = Vec::new();
    for pair in lines.windows(2) {
        if pair[0].starts_with("#EXT-X-STREAM-INF") && pair[1].contains(".m3u8") {
            let attrs = parse_attributes(pair[0]);
            if let Some(resolution) = attrs.get("RESOLUTION") {
                out.push(Variant {
                    resolution: resolution.clone(),
                    frame_rate: attrs.get("FRAME-RATE").and_then(|f| f.parse().ok()),
                    codecs: attrs.get("CODECS").cloned().unwrap_or_default(),
                    url: PlaylistUrl::new(pair[1]),
                });
            }
        }
    }
    out
}

/// Every variant playlist URL in a master playlist, including qualities
/// without a resolution (audio only). (`StreamInfosByUrl` keys)
pub fn variant_urls(master: &str) -> Vec<PlaylistUrl> {
    let lines: Vec<&str> = master.lines().map(|l| l.trim_end_matches('\r')).collect();
    lines
        .windows(2)
        .filter(|p| p[0].starts_with("#EXT-X-STREAM-INF") && p[1].contains(".m3u8"))
        .map(|p| PlaylistUrl::new(p[1]))
        .collect()
}

/// The variant in `master` that best matches `target`: same resolution and
/// frame rate, else same resolution, else the closest pixel count.
/// (`getStreamUrlForResolution`)
pub fn stream_url_for_resolution(master: &str, target: &Variant) -> Option<PlaylistUrl> {
    let target_pixels = target.pixels().unwrap_or(0);
    let mut same_resolution: Option<PlaylistUrl> = None;
    let mut closest: Option<(u64, PlaylistUrl)> = None;
    for v in variants(master) {
        if v.resolution == target.resolution {
            if v.frame_rate == target.frame_rate {
                return Some(v.url);
            }
            same_resolution.get_or_insert(v.url.clone());
        }
        let difference = v.pixels().unwrap_or(0).abs_diff(target_pixels);
        if closest.as_ref().is_none_or(|(d, _)| difference < *d) {
            closest = Some((difference, v.url));
        }
    }
    same_resolution.or(closest.map(|(_, url)| url))
}

/// The server time stamped into a master playlist. (`getServerTimeFromM3u8`)
pub fn server_time(master: &str, v2: bool) -> Option<String> {
    let (start, end) = server_time_span(master, v2)?;
    Some(master[start..end].to_owned())
}

/// Put `time` back into a master playlist (the cached one is reused, but the
/// player needs a current time). (`replaceServerTimeInM3u8`)
pub fn replace_server_time(master: &str, time: Option<&str>, v2: bool) -> String {
    match (time, server_time_span(master, v2)) {
        (Some(time), Some((start, end))) => format!("{}{time}{}", &master[..start], &master[end..]),
        _ => master.to_owned(),
    }
}

/// Byte range of the server time value.
fn server_time_span(master: &str, v2: bool) -> Option<(usize, usize)> {
    let prefix = if v2 {
        r#"#EXT-X-SESSION-DATA:DATA-ID="SERVER-TIME",VALUE=""#
    } else {
        r#"SERVER-TIME=""#
    };
    let start = master.find(prefix)? + prefix.len();
    let len = master[start..].find('"')?;
    // V1 values are plain numbers; anything else is not a server time.
    if !v2
        && !master[start..start + len]
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.')
    {
        return None;
    }
    Some((start, start + len))
}

/// For streams that offer HEVC (2K/4K) qualities: a copy of the master
/// playlist where each HEVC quality points at the closest AVC quality
/// instead. The backup streams are AVC, and switching codec mid-stream
/// breaks the player, so during ads the player is reloaded onto this copy.
/// `None` when the stream has no HEVC, or no AVC to swap in.
pub fn hevc_free_master(master: &str) -> Option<String> {
    let all = variants(master);
    let avc: Vec<&Variant> = all.iter().filter(|v| is_avc_or_av1(&v.codecs)).collect();
    if avc.is_empty() || !all.iter().any(Variant::is_hevc) {
        return None;
    }
    let mut lines: Vec<String> = master
        .lines()
        .map(|l| l.trim_end_matches('\r').to_owned())
        .collect();
    for i in 0..lines.len().saturating_sub(1) {
        if !lines[i].starts_with("#EXT-X-STREAM-INF") {
            continue;
        }
        let attrs = parse_attributes(&lines[i]);
        let Some(codecs) = attrs.get("CODECS").filter(|c| is_hevc(c)) else {
            continue;
        };
        let target = attrs.get("RESOLUTION").and_then(|r| pixels(r)).unwrap_or(0);
        let Some(replacement) = avc
            .iter()
            .min_by_key(|v| v.pixels().unwrap_or(0).abs_diff(target))
        else {
            continue;
        };
        lines[i] = lines[i].replace(
            &format!("CODECS=\"{codecs}\""),
            &format!("CODECS=\"{}\"", replacement.codecs),
        );
        // The player only loads the playlist if every URL line is unique.
        lines[i + 1] = format!("{}{}", replacement.url, " ".repeat(i + 1));
    }
    Some(lines.join("\n"))
}

/// The result of [`strip_ad_segments`].
#[derive(Debug, Default, PartialEq)]
pub struct Stripped {
    pub playlist: String,
    /// Segment URLs to answer with a blank video instead.
    pub ad_segments: Vec<String>,
    /// The playlist had ad content.
    pub had_ads: bool,
}

/// Find the ad segments in a variant playlist (`stripAdSegments`):
/// * segments without `,live` (all of them with `strip_all`) are ads; they
///   stay listed, but the caller answers their requests with a blank video;
/// * ad click/tracking URLs shown in the player overlay are neutralised;
/// * during ads, low-latency prefetch lines are dropped, so the player
///   cannot prefetch ad segments.
///
/// (The original also rewrote the tracking URLs, but on a copy of each line
/// that was never stored, so that step had no effect. Here it is applied.)
pub fn strip_ad_segments(playlist: &str, strip_all: bool) -> Stripped {
    let mut lines: Vec<String> = playlist
        .lines()
        .map(|l| l.trim_end_matches('\r').to_owned())
        .collect();
    let mut out = Stripped::default();
    for i in 0..lines.len() {
        lines[i] = neutralise_attr(
            &neutralise_attr(&lines[i], "X-TV-TWITCH-AD-URL"),
            "X-TV-TWITCH-AD-CLICK-TRACKING-URL",
        );
        if i + 1 < lines.len()
            && lines[i].starts_with("#EXTINF")
            && (!lines[i].contains(",live") || strip_all)
        {
            out.ad_segments.push(lines[i + 1].trim().to_owned());
            out.had_ads = true;
        }
        if lines[i].contains(AD_SIGNIFIER) {
            out.had_ads = true;
        }
    }
    if out.had_ads {
        for line in &mut lines {
            if line.starts_with("#EXT-X-TWITCH-PREFETCH:") {
                line.clear();
            }
        }
    }
    out.playlist = lines.join("\n");
    out
}

/// `NAME="anything"` → `NAME="https://twitch.tv"`.
fn neutralise_attr(line: &str, name: &str) -> String {
    let marker = format!("{name}=\"");
    let Some(start) = line.find(&marker).map(|i| i + marker.len()) else {
        return line.to_owned();
    };
    let Some(len) = line[start..].find('"') else {
        return line.to_owned();
    };
    format!(
        "{}https://twitch.tv{}",
        &line[..start],
        &line[start + len..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shape of a real master playlist (V2 API, October 2026), shortened.
    const MASTER: &str = "#EXTM3U\n\
#EXT-X-SESSION-DATA:DATA-ID=\"NODE\",VALUE=\"x.hls.ttvnw.net\"\n\
#EXT-X-SESSION-DATA:DATA-ID=\"SERVER-TIME\",VALUE=\"1792807122.44\"\n\
#EXT-X-STREAM-INF:BANDWIDTH=7996804,RESOLUTION=1920x1080,CODECS=\"avc1.64002A,mp4a.40.2\",FRAME-RATE=60.000,STABLE-VARIANT-ID=\"1080p60\"\n\
https://use23.playlist.ttvnw.net/v1/playlist/AAA.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=3422999,RESOLUTION=1280x720,CODECS=\"avc1.4D401F,mp4a.40.2\",FRAME-RATE=60.000\n\
https://use23.playlist.ttvnw.net/v1/playlist/BBB.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=1427999,RESOLUTION=852x480,CODECS=\"avc1.4D401F,mp4a.40.2\",FRAME-RATE=30.000\n\
https://use23.playlist.ttvnw.net/v1/playlist/CCC.m3u8\n\
#EXT-X-STREAM-INF:BANDWIDTH=160000,CODECS=\"mp4a.40.2\"\n\
https://use23.playlist.ttvnw.net/v1/playlist/AUDIO.m3u8\n";

    #[test]
    fn attributes_keep_quoted_commas() {
        let a = parse_attributes(
            r#"#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=1280x720,CODECS="avc1.4D401F,mp4a.40.2",FRAME-RATE=60.000"#,
        );
        assert_eq!(a["BANDWIDTH"], "1");
        assert_eq!(a["RESOLUTION"], "1280x720");
        assert_eq!(a["CODECS"], "avc1.4D401F,mp4a.40.2");
        assert_eq!(a["FRAME-RATE"], "60.000");
    }

    #[test]
    fn lists_variants() {
        let v = variants(MASTER);
        assert_eq!(v.len(), 3); // the audio-only entry has no resolution
        assert_eq!(v[0].resolution, "1920x1080");
        assert_eq!(v[0].frame_rate, Some(60.0));
        assert!(v[2].url.as_str().ends_with("CCC.m3u8"));
        assert_eq!(variant_urls(MASTER).len(), 4);
    }

    #[test]
    fn playlist_urls_are_trimmed_and_found_by_text() {
        let url = PlaylistUrl::new("  https://x.ttvnw.net/a.m3u8 \r");
        let by_url = HashMap::from([(url.clone(), 1)]);

        assert_eq!(url.as_str(), "https://x.ttvnw.net/a.m3u8");
        assert_eq!(by_url.get("https://x.ttvnw.net/a.m3u8"), Some(&1));
    }

    #[test]
    fn picks_matching_or_closest_quality() {
        let backup = MASTER
            .replace("AAA", "B1")
            .replace("BBB", "B2")
            .replace("CCC", "B3");
        let want = |res: &str, fps: f64| Variant {
            resolution: res.into(),
            frame_rate: Some(fps),
            codecs: String::new(),
            url: PlaylistUrl::new(""),
        };
        assert!(
            stream_url_for_resolution(&backup, &want("1280x720", 60.0))
                .unwrap()
                .as_str()
                .ends_with("B2.m3u8")
        );
        // Same resolution, other frame rate: still that resolution.
        assert!(
            stream_url_for_resolution(&backup, &want("852x480", 60.0))
                .unwrap()
                .as_str()
                .ends_with("B3.m3u8")
        );
        // Unknown resolution: closest pixel count (900p → 720p).
        assert!(
            stream_url_for_resolution(&backup, &want("1600x900", 30.0))
                .unwrap()
                .as_str()
                .ends_with("B2.m3u8")
        );
    }

    #[test]
    fn server_time_round_trip() {
        assert_eq!(server_time(MASTER, true).as_deref(), Some("1792807122.44"));
        let replaced = replace_server_time(MASTER, Some("1800000000.00"), true);
        assert_eq!(
            server_time(&replaced, true).as_deref(),
            Some("1800000000.00")
        );
        assert_eq!(replace_server_time(MASTER, None, true), MASTER);

        let v1 =
            "#EXT-X-TWITCH-INFO:NODE=\"x\",SERVER-TIME=\"1700000000.50\",USER-IP=\"1.2.3.4\"\n";
        assert_eq!(server_time(v1, false).as_deref(), Some("1700000000.50"));
        assert!(
            replace_server_time(v1, Some("1.25"), false).contains("SERVER-TIME=\"1.25\",USER-IP")
        );
    }

    #[test]
    fn strips_ads() {
        let playlist = "#EXTM3U\n\
#EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\",X-TV-TWITCH-AD-URL=\"https://ads.example/x\",X-TV-TWITCH-AD-CLICK-TRACKING-URL=\"https://track.example/y\"\n\
#EXTINF:2.000,\n\
https://edge.example/ad1.ts\n\
#EXTINF:2.000,live\n\
https://edge.example/live1.ts\n\
#EXT-X-TWITCH-PREFETCH:https://edge.example/next.ts\n";
        let s = strip_ad_segments(playlist, false);
        assert!(s.had_ads);
        assert_eq!(s.ad_segments, vec!["https://edge.example/ad1.ts"]);
        assert!(!s.playlist.contains("ads.example") && !s.playlist.contains("track.example"));
        assert!(
            s.playlist
                .contains("X-TV-TWITCH-AD-URL=\"https://twitch.tv\"")
        );
        assert!(!s.playlist.contains("PREFETCH"));
        assert!(s.playlist.contains("live1.ts")); // segments stay listed

        assert_eq!(strip_ad_segments(playlist, true).ad_segments.len(), 2);

        let clean = "#EXTM3U\n#EXTINF:2.000,live\nhttps://edge.example/live1.ts\n#EXT-X-TWITCH-PREFETCH:https://edge.example/n.ts";
        let s = strip_ad_segments(clean, false);
        assert!(!s.had_ads && s.ad_segments.is_empty());
        assert!(s.playlist.contains("PREFETCH")); // low latency kept outside ads
    }

    #[test]
    fn hevc_qualities_swap_to_avc() {
        assert_eq!(hevc_free_master(MASTER), None); // no HEVC
        let hevc = MASTER.replacen(
            "RESOLUTION=1920x1080,CODECS=\"avc1.64002A,mp4a.40.2\"",
            "RESOLUTION=2560x1440,CODECS=\"hev1.1.6.L150,mp4a.40.2\"",
            1,
        );
        let swapped = hevc_free_master(&hevc).unwrap();
        assert!(!swapped.contains("hev1"));
        // 1440p's closest AVC quality is 720p (BBB); its URL is made unique.
        let lines: Vec<&str> = swapped.lines().collect();
        let i = lines
            .iter()
            .position(|l| l.contains("RESOLUTION=2560x1440"))
            .unwrap();
        assert!(lines[i].contains("CODECS=\"avc1.4D401F,mp4a.40.2\""));
        assert!(lines[i + 1].starts_with("https://use23.playlist.ttvnw.net/v1/playlist/BBB.m3u8 "));
    }
}
