//! SponsorBlock without the browser extension, for Linux, where WebKitGTK
//! runs no extensions (Windows runs the bundled extension, src/extensions.rs).
//!
//! When the YouTube bridge reports a new video, the app asks the
//! SponsorBlock API for its segments ([`segments`]) on a background thread
//! and hands them to a page script (src/platform/youtube/sponsorblock.js),
//! which skips them as the video plays. The request names the video only by
//! the first characters of its SHA-256 hash, as the extension does, so the
//! server does not learn which video is watched.
//!
//! The same switch as on Windows, `youtube.sponsorBlock`
//! (Settings → SponsorBlock on YouTube), turns it on and off; which kinds
//! of segment are skipped is `youtube.sponsorBlockCategories`.

use crate::http::{HttpClient, HttpError, HttpRequest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

/// Whether SponsorBlock runs as the page script here rather than as the
/// extension. A plain `bool` constant (like `cfg!`), so the code for both
/// is compiled and checked on every system.
pub const RUNS_AS_SCRIPT: bool = cfg!(not(windows));

/// The API's segment lookup by hash prefix.
const API: &str = "https://sponsor.ajay.app/api/skipSegments/";

/// How many hex characters of the hash are sent: the extension's default,
/// which matches hundreds of videos per prefix.
const PREFIX_LEN: usize = 4;

/// The segments skipped by default: sponsors only, as in the extension
/// (it shows the other categories in the seek bar without skipping them).
pub fn default_categories() -> Vec<String> {
    vec!["sponsor".to_owned()]
}

/// A part of a video to skip.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Segment {
    /// Where it starts, in seconds.
    pub start: f64,
    /// Where it ends, in seconds.
    pub end: f64,
    /// Its kind (`sponsor`, `selfpromo`, ...), shown when it is skipped.
    pub category: String,
    /// The segment's id, so the page skips it once per load.
    pub uuid: String,
}

/// Why the segments could not be fetched.
#[derive(Debug, thiserror::Error)]
pub enum SponsorBlockError {
    /// The request failed (network, TLS, timeout).
    #[error("request failed: {0}")]
    Http(#[from] HttpError),
    /// The server answered with an error status.
    #[error("the server answered {0}")]
    Status(u16),
    /// The answer was not the expected JSON.
    #[error("unexpected answer: {0}")]
    Parse(#[from] serde_json::Error),
}

/// One video in the API's answer (every video whose hash has the prefix).
#[derive(Deserialize)]
struct VideoEntry {
    #[serde(rename = "videoID")]
    video_id: String,
    segments: Vec<SegmentEntry>,
}

/// One segment in the API's answer.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SegmentEntry {
    category: String,
    action_type: String,
    segment: [f64; 2],
    #[serde(rename = "UUID")]
    uuid: String,
}

/// The first [`PREFIX_LEN`] hex characters of the SHA-256 hash of
/// `video_id`.
fn hash_prefix(video_id: &str) -> String {
    let digest = Sha256::digest(video_id.as_bytes());
    let mut prefix = String::with_capacity(PREFIX_LEN);
    // Two hex characters per byte; `write!` into a `String` cannot fail.
    for byte in &digest[..PREFIX_LEN / 2] {
        let _ = write!(prefix, "{byte:02x}");
    }
    prefix
}

/// The lookup URL for `video_id`, asking only for skippable segments of
/// `categories`.
fn request_url(video_id: &str, categories: &[String]) -> String {
    // A JSON array of strings, as the API takes them.
    let categories = serde_json::to_string(categories).expect("a list of strings serialises");
    let mut url = url::Url::parse(API)
        .and_then(|api| api.join(&hash_prefix(video_id)))
        .expect("the API address is valid");
    url.query_pairs_mut()
        .append_pair("categories", &categories)
        .append_pair("actionTypes", r#"["skip"]"#);
    url.into()
}

/// Fetch the segments of `video_id` to skip.
///
/// # Arguments
///
/// * `client` - The network ([`crate::http::UreqClient`] in the app).
/// * `video_id` - The YouTube video id.
/// * `categories` - The kinds of segment to skip.
///
/// # Returns
///
/// The video's segments in the order the server gave them; empty when it
/// has none (the server answers 404 then).
///
/// # Errors
///
/// Returns [`SponsorBlockError`] if the request fails, the server answers
/// with another error status, or its answer cannot be read.
pub fn segments(
    client: &dyn HttpClient,
    video_id: &str,
    categories: &[String],
) -> Result<Vec<Segment>, SponsorBlockError> {
    let url = request_url(video_id, categories);
    let response = client.send(&HttpRequest::get(&url, &[]))?;
    match response.status {
        404 => return Ok(Vec::new()),
        200 => {}
        status => return Err(SponsorBlockError::Status(status)),
    }
    let videos: Vec<VideoEntry> = serde_json::from_slice(&response.body)?;
    Ok(videos
        .into_iter()
        .filter(|video| video.video_id == video_id)
        .flat_map(|video| video.segments)
        .filter(|s| s.action_type == "skip" && s.segment[1] > s.segment[0])
        .map(|s| Segment {
            start: s.segment[0],
            end: s.segment[1],
            category: s.category,
            uuid: s.uuid,
        })
        .collect())
}

/// sponsorblock.js, switched on or off.
///
/// # Arguments
///
/// * `enabled` - `youtube.sponsorBlock` at startup.
///
/// # Returns
///
/// The script's source.
pub fn page_script(enabled: bool) -> String {
    include_str!("platform/youtube/sponsorblock.js").replacen(
        "__ENABLED__",
        if enabled { "true" } else { "false" },
        1,
    )
}

/// JavaScript that gives a YouTube page the segments of `video_id`.
///
/// # Arguments
///
/// * `video_id` - The video they belong to; ignored by a page that has
///   moved on to another.
/// * `segments` - What [`segments`] returned.
pub fn load_js(video_id: &str, segments: &[Segment]) -> String {
    // JSON is also a valid JavaScript literal.
    let video_id = serde_json::to_string(video_id).expect("a string serialises");
    let segments = serde_json::to_string(segments).expect("plain fields serialise");
    format!("window.__appSponsorBlock?.load({video_id}, {segments});")
}

/// JavaScript that switches skipping on or off in a YouTube page.
pub fn set_enabled_js(on: bool) -> String {
    format!("window.__appSponsorBlock?.setEnabled({on});")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use std::sync::Mutex;

    /// Answers every request with one response and remembers the URL.
    struct Fake {
        status: u16,
        body: &'static str,
        url: Mutex<String>,
    }

    impl Fake {
        fn new(status: u16, body: &'static str) -> Self {
            Self {
                status,
                body,
                url: Mutex::default(),
            }
        }
    }

    impl HttpClient for Fake {
        fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            *self.url.lock().expect("not poisoned") = request.url.to_owned();
            Ok(HttpResponse {
                status: self.status,
                body: self.body.as_bytes().to_vec(),
            })
        }
    }

    #[test]
    fn only_a_hash_prefix_of_the_video_is_sent() {
        let fake = Fake::new(404, "Not Found");

        segments(&fake, "dQw4w9WgXcQ", &default_categories()).expect("404 is no segments");

        let url = fake.url.lock().expect("not poisoned").clone();
        assert!(url.starts_with(&format!("{API}{}?", hash_prefix("dQw4w9WgXcQ"))));
        assert!(!url.contains("dQw4w9WgXcQ"));
        assert!(url.contains("categories=%5B%22sponsor%22%5D"));
        assert_eq!(hash_prefix("dQw4w9WgXcQ").len(), PREFIX_LEN);
    }

    #[test]
    fn the_hash_prefix_is_sha256() {
        // printf 'abc' | sha256sum → ba7816bf...
        assert_eq!(hash_prefix("abc"), "ba78");
    }

    #[test]
    fn only_the_videos_own_skippable_segments_are_kept() {
        let body = r#"[
            {"videoID": "other", "segments": [
                {"category": "sponsor", "actionType": "skip", "segment": [1, 2], "UUID": "x"}]},
            {"videoID": "abc", "hash": "ba78", "segments": [
                {"category": "sponsor", "actionType": "skip", "segment": [10.5, 40], "UUID": "a",
                 "videoDuration": 600, "locked": 0, "votes": 3},
                {"category": "sponsor", "actionType": "mute", "segment": [50, 60], "UUID": "b"},
                {"category": "selfpromo", "actionType": "skip", "segment": [70, 70], "UUID": "c"}]}
        ]"#;
        let fake = Fake::new(200, body);

        let found = segments(&fake, "abc", &default_categories()).expect("parses");

        assert_eq!(
            found,
            [Segment {
                start: 10.5,
                end: 40.0,
                category: "sponsor".to_owned(),
                uuid: "a".to_owned(),
            }]
        );
    }

    #[test]
    fn server_errors_and_bad_answers_are_errors() {
        let busy = Fake::new(429, "slow down");
        let broken = Fake::new(200, "<html>");

        assert!(matches!(
            segments(&busy, "abc", &default_categories()),
            Err(SponsorBlockError::Status(429))
        ));
        assert!(matches!(
            segments(&broken, "abc", &default_categories()),
            Err(SponsorBlockError::Parse(_))
        ));
    }

    #[test]
    fn the_scripts_get_valid_literals() {
        let segments = [Segment {
            start: 1.0,
            end: 2.0,
            category: "sponsor".to_owned(),
            uuid: "u".to_owned(),
        }];

        let load = load_js("a\"b", &segments);

        assert_eq!(
            load,
            r#"window.__appSponsorBlock?.load("a\"b", [{"start":1.0,"end":2.0,"category":"sponsor","uuid":"u"}]);"#
        );
        assert!(page_script(true).contains("let enabled = true;"));
        assert!(!page_script(false).contains("__ENABLED__"));
        assert_eq!(
            set_enabled_js(false),
            "window.__appSponsorBlock?.setEnabled(false);"
        );
    }
}
