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

/// The `KEY=value` pairs of a tag line, quotes removed, in line order:
/// `KEY=value,KEY="quoted, value"`. A leading `#TAG:` is skipped.
/// (`parseAttributes`)
///
/// The pairs borrow from `line`, so nothing is allocated.
///
/// # Arguments
///
/// * `line` - A playlist tag line such as `#EXT-X-STREAM-INF:...`.
///
/// # Returns
///
/// A lazy iterator of `(key, value)` pairs.
pub fn attributes(line: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = match line.strip_prefix('#') {
        Some(tag) => tag.split_once(':').map_or("", |(_, attrs)| attrs),
        None => line,
    };
    // `from_fn` builds an iterator from a closure called for each item
    // (like a Python generator); `None` ends it.
    std::iter::from_fn(move || {
        let eq = rest.find('=')?;
        let key = rest[..eq].trim();
        let after = &rest[eq + 1..];
        let (value, remaining) = match after.strip_prefix('"') {
            Some(quoted) => {
                let end = quoted.find('"').unwrap_or(quoted.len());
                (&quoted[..end], quoted.get(end + 1..).unwrap_or(""))
            }
            None => {
                let end = after.find(',').unwrap_or(after.len());
                (&after[..end], &after[end..])
            }
        };
        rest = remaining.strip_prefix(',').unwrap_or(remaining);
        Some((key, value))
    })
}

/// The value of `key` on a tag line (its first occurrence); see
/// [`attributes`].
///
/// # Arguments
///
/// * `line` - A playlist tag line.
/// * `key` - The attribute name, e.g. `"RESOLUTION"`.
///
/// # Returns
///
/// The value, borrowed from `line`, or `None` if the attribute is absent.
pub fn attribute<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    attributes(line).find_map(|(k, v)| (k == key).then_some(v))
}

/// Each line of `text` paired with the line after it, without collecting
/// the lines first: `(a, b), (b, c), ...`. A playlist tag is followed by
/// the URI it describes, so this walks (tag, URI) pairs.
///
/// # Arguments
///
/// * `text` - A playlist.
///
/// # Returns
///
/// A lazy iterator; nothing is allocated.
pub fn line_pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let lines = text.lines().map(|l| l.trim_end_matches('\r'));
    // `clone` copies the iterator's position, not the text: two cursors
    // over the same lines, the second one a line ahead.
    lines.clone().zip(lines.skip(1))
}

/// A master playlist's `#EXT-X-STREAM-INF` tag and the variant URL after it.
fn stream_inf_pairs(master: &str) -> impl Iterator<Item = (&str, &str)> {
    line_pairs(master)
        .filter(|(tag, uri)| tag.starts_with("#EXT-X-STREAM-INF") && uri.contains(".m3u8"))
}

/// Every quality in a master playlist, in playlist order.
pub fn variants(master: &str) -> Vec<Variant> {
    stream_inf_pairs(master)
        .filter_map(|(tag, uri)| {
            Some(Variant {
                resolution: attribute(tag, "RESOLUTION")?.to_owned(),
                frame_rate: attribute(tag, "FRAME-RATE").and_then(|f| f.parse().ok()),
                codecs: attribute(tag, "CODECS").unwrap_or_default().to_owned(),
                url: PlaylistUrl::new(uri),
            })
        })
        .collect()
}

/// Whether two master playlists list the same variant playlist URLs, in
/// the same order. Compares as it reads, without collecting either list.
///
/// # Arguments
///
/// * `a`, `b` - Master playlists.
///
/// # Returns
///
/// `true` when both list exactly the same variant URLs.
pub fn same_variant_urls(a: &str, b: &str) -> bool {
    let urls = |master| stream_inf_pairs(master).map(|(_, uri)| uri.trim());
    urls(a).eq(urls(b))
}

/// Every variant playlist URL in a master playlist, including qualities
/// without a resolution (audio only). (`StreamInfosByUrl` keys)
pub fn variant_urls(master: &str) -> Vec<PlaylistUrl> {
    stream_inf_pairs(master)
        .map(|(_, uri)| PlaylistUrl::new(uri))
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
        let Some(codecs) = attribute(&lines[i], "CODECS").filter(|c| is_hevc(c)) else {
            continue;
        };
        let codecs = codecs.to_owned();
        let target = attribute(&lines[i], "RESOLUTION")
            .and_then(pixels)
            .unwrap_or(0);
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
///
/// One pass over the lines, written straight into a single pre-sized
/// buffer: no allocation per line.
///
/// # Arguments
///
/// * `playlist` - A variant playlist.
/// * `strip_all` - Treat every segment as an ad (HEVC streams during ads).
///
/// # Returns
///
/// The rewritten playlist, its ad segment URLs, and whether it had ads.
pub fn strip_ad_segments(playlist: &str, strip_all: bool) -> Stripped {
    let mut out = Stripped {
        playlist: String::with_capacity(playlist.len()),
        ..Stripped::default()
    };
    // Where the prefetch lines are in the output. Whether they must go is
    // only known at the end (an ad marker may come after them).
    let mut prefetch_lines = Vec::new();
    let mut lines = playlist
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .enumerate()
        .peekable();
    while let Some((index, line)) = lines.next() {
        if index > 0 {
            out.playlist.push('\n');
        }
        let start = out.playlist.len();
        push_neutralised(&mut out.playlist, line);
        let written = &out.playlist[start..];
        if written.starts_with("#EXTINF")
            && (strip_all || !written.contains(",live"))
            && let Some((_, uri)) = lines.peek()
        {
            out.ad_segments.push(uri.trim().to_owned());
            out.had_ads = true;
        }
        if written.contains(AD_SIGNIFIER) {
            out.had_ads = true;
        }
        if written.starts_with(PREFETCH_TAG) {
            prefetch_lines.push(start..out.playlist.len());
        }
    }
    if out.had_ads {
        // Back to front, so the ranges still to remove keep their positions.
        for range in prefetch_lines.into_iter().rev() {
            out.playlist.replace_range(range, "");
        }
    }
    out
}

/// Ad-tracking attributes whose URLs [`push_neutralised`] replaces.
const TRACKING_ATTRS: [&str; 2] = ["X-TV-TWITCH-AD-URL", "X-TV-TWITCH-AD-CLICK-TRACKING-URL"];

/// What a tracking URL is replaced with.
const NEUTRAL_URL: &str = "https://twitch.tv";

/// Prefix of the low-latency prefetch lines dropped during ads.
const PREFETCH_TAG: &str = "#EXT-X-TWITCH-PREFETCH:";

/// Append `line` to `out` with the value of each [`TRACKING_ATTRS`]
/// attribute (`NAME="anything"`) replaced by [`NEUTRAL_URL`].
fn push_neutralised(out: &mut String, line: &str) {
    let mut spans = TRACKING_ATTRS.map(|name| attr_value_span(line, name));
    // `None` sorts first; the spans that exist end up in line order.
    spans.sort_unstable();
    let mut copied = 0;
    for (start, end) in spans.into_iter().flatten() {
        if start < copied {
            continue; // overlaps the previous one: cannot happen in practice
        }
        out.push_str(&line[copied..start]);
        out.push_str(NEUTRAL_URL);
        copied = end;
    }
    out.push_str(&line[copied..]);
}

/// Byte range of the first `NAME="value"`'s value in `line`.
fn attr_value_span(line: &str, name: &str) -> Option<(usize, usize)> {
    let start = line.match_indices(name).find_map(|(at, _)| {
        let after = at + name.len();
        line[after..].starts_with("=\"").then_some(after + 2)
    })?;
    let len = line[start..].find('"')?;
    Some((start, start + len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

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
        let line = r#"#EXT-X-STREAM-INF:BANDWIDTH=1,RESOLUTION=1280x720,CODECS="avc1.4D401F,mp4a.40.2",FRAME-RATE=60.000"#;

        let all: Vec<(&str, &str)> = attributes(line).collect();

        assert_eq!(
            all,
            [
                ("BANDWIDTH", "1"),
                ("RESOLUTION", "1280x720"),
                ("CODECS", "avc1.4D401F,mp4a.40.2"),
                ("FRAME-RATE", "60.000"),
            ]
        );
        assert_eq!(attribute(line, "CODECS"), Some("avc1.4D401F,mp4a.40.2"));
        assert_eq!(attribute(line, "AUDIO"), None);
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
    fn same_variant_urls_compares_only_the_urls() {
        let restamped = MASTER.replace(
            "#EXTM3U",
            "#EXTM3U
#EXT-X-TWITCH-INFO:SERVER-TIME=\"2\"",
        );

        assert!(same_variant_urls(MASTER, &restamped));
        assert!(!same_variant_urls(MASTER, &MASTER.replace("AAA", "ZZZ")));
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

    /// Captured from a live stream on 2026-12-04 (V2 API, anonymous
    /// viewer), with the viewer's IP address, country, session ids and
    /// signed tokens replaced (see fixtures/README.md).
    /// `include_str!` reads the file into the test binary at compile time.
    const CAPTURED_MASTER: &str = include_str!("fixtures/master.m3u8");
    /// The 160p playlist of the same stream, taken a few seconds later.
    const CAPTURED_LIVE: &str = include_str!("fixtures/live.m3u8");

    #[test]
    fn captured_master_lists_every_quality() {
        let found = variants(CAPTURED_MASTER);

        let names: Vec<(&str, Option<f64>)> = found
            .iter()
            .map(|v| (v.resolution.as_str(), v.frame_rate))
            .collect();
        assert_eq!(
            names,
            [
                ("1920x1080", Some(60.0)),
                ("1280x720", Some(60.0)),
                ("852x480", Some(30.0)),
                ("640x360", Some(30.0)),
                ("284x160", Some(30.0)),
            ]
        );
        assert!(found.iter().all(|v| !v.is_hevc()));
        assert_eq!(variant_urls(CAPTURED_MASTER).len(), found.len());
        assert!(same_variant_urls(CAPTURED_MASTER, CAPTURED_MASTER));
        // No HEVC quality, so there is nothing to swap.
        assert_eq!(hevc_free_master(CAPTURED_MASTER), None);
    }

    #[test]
    fn captured_master_matches_qualities_from_another_master() {
        // 720p30 is not offered: the 720p60 of the same resolution wins.
        let target = Variant {
            resolution: "1280x720".to_owned(),
            frame_rate: Some(30.0),
            codecs: "avc1.4D401F,mp4a.40.2".to_owned(),
            url: PlaylistUrl::new("https://example/x.m3u8"),
        };

        let url = stream_url_for_resolution(CAPTURED_MASTER, &target).unwrap();

        assert_eq!(
            url.as_str(),
            "https://use23.playlist.ttvnw.net/v1/playlist/720p60.m3u8"
        );
    }

    #[test]
    fn captured_master_server_time_round_trip() {
        assert_eq!(
            server_time(CAPTURED_MASTER, true).as_deref(),
            Some("1796385166.81")
        );

        let replaced = replace_server_time(CAPTURED_MASTER, Some("1796385200.00"), true);

        assert_eq!(
            server_time(&replaced, true).as_deref(),
            Some("1796385200.00")
        );
        assert_eq!(replaced.len(), CAPTURED_MASTER.len());
    }

    #[test]
    fn captured_live_playlist_is_left_alone() {
        let stripped = strip_ad_segments(CAPTURED_LIVE, false);

        assert!(!stripped.had_ads);
        assert!(stripped.ad_segments.is_empty());
        // Byte for byte, prefetch lines included (the file ends in a newline,
        // which `lines` drops).
        assert_eq!(stripped.playlist, CAPTURED_LIVE.trim_end_matches('\n'));
    }

    #[test]
    fn captured_live_playlist_with_strip_all_marks_every_segment() {
        let segments = CAPTURED_LIVE
            .lines()
            .filter(|l| l.starts_with("#EXTINF"))
            .count();

        let stripped = strip_ad_segments(CAPTURED_LIVE, true);

        assert_eq!(stripped.ad_segments.len(), segments);
        assert!(stripped.had_ads);
        // During ads the low-latency prefetch lines go.
        assert!(!stripped.playlist.contains("#EXT-X-TWITCH-PREFETCH"));
        assert!(
            stripped
                .ad_segments
                .iter()
                .all(|s| s.contains("/v1/segment/"))
        );
    }

    #[test]
    fn captured_playlists_parse_the_same_with_windows_line_endings() {
        let crlf = CAPTURED_MASTER.replace('\n', "\r\n");

        assert_eq!(variants(&crlf), variants(CAPTURED_MASTER));
        assert!(!strip_ad_segments(&CAPTURED_LIVE.replace('\n', "\r\n"), false).had_ads);
    }
}
