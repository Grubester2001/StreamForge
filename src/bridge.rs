//! Messages coming **from** the page (a platform's bridge.js) **to** Rust.
//!
//! wry gives us a single string channel (`window.ipc.postMessage`), so each
//! message is a JSON object with a `"type"` field, and serde picks the enum
//! variant from it. Every platform's bridge.js sends this same set, which
//! is what lets the tray, media keys etc. work without knowing which site
//! is open (see src/platform/mod.rs).

use crate::twitch_adblock::engine::Session;
use serde::{Deserialize, Serialize};

/// One message from the page. `#[serde(tag = "type")]` means
/// `{"type":"play-state","paused":true}` → `BridgeMessage::PlayState { paused: true }`.
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum BridgeMessage {
    /// The bridge is installed and found the site's player.
    Ready,

    /// A different video/stream is loaded, or none (`media: null`, e.g.
    /// after leaving the watch page).
    MediaChanged { media: Option<MediaInfo> },

    /// Playback started or paused.
    PlayState { paused: bool },

    /// The page entered or left HTML fullscreen (the player's fullscreen
    /// button, `f`, Esc, double-click). The native window follows.
    Fullscreen { on: bool },

    /// The page was clicked (platform/clicks.js): with two sites side by
    /// side, its side becomes the active one.
    Clicked,

    /// Twitch only (platform/twitch/adblock.js): headers of Twitch's own
    /// API requests, for the ad blocker's backup-stream requests. Only the
    /// values that changed are sent. Parsed straight into the engine's
    /// [`Session`], whose tokens are kept secret.
    TwitchSession(Session),

    /// Twitch only: the ad blocker reloaded the player.
    TwitchPlayerReloaded,
}

/// What is playing. Platform-neutral: "channel" is the YouTube uploader or,
/// later, the Twitch streamer.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct MediaInfo {
    /// Site-specific id (YouTube video id, Twitch channel login, ...).
    pub id: String,
    pub title: String,
    pub channel: String,
    /// Canonical link to this media; used for "resume on start".
    pub url: String,
    /// Length in seconds; `None` for live streams.
    pub duration_seconds: Option<f64>,
    pub is_live: bool,
}

impl BridgeMessage {
    /// Parse the raw string received by wry's IPC handler.
    pub fn parse(raw: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_each_kind() {
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"ready"}"#).unwrap(),
            BridgeMessage::Ready
        ));
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"play-state","paused":true}"#).unwrap(),
            BridgeMessage::PlayState { paused: true }
        ));
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"fullscreen","on":false}"#).unwrap(),
            BridgeMessage::Fullscreen { on: false }
        ));
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"media-changed","media":null}"#).unwrap(),
            BridgeMessage::MediaChanged { media: None }
        ));
        let msg = BridgeMessage::parse(
            r#"{"type":"media-changed","media":{"id":"abc","title":"T","channel":"C",
                "url":"https://www.youtube.com/watch?v=abc","durationSeconds":61.5,"isLive":false}}"#,
        )
        .unwrap();
        assert!(matches!(msg, BridgeMessage::MediaChanged { media: Some(m) }
            if m.id == "abc" && m.duration_seconds == Some(61.5)));
    }

    #[test]
    fn parses_twitch_messages() {
        let msg = BridgeMessage::parse(
            r#"{"type":"twitch-session","deviceId":"abc","clientVersion":"v1"}"#,
        )
        .unwrap();
        assert!(matches!(msg, BridgeMessage::TwitchSession(s)
            if s.device_id.as_deref() == Some("abc") && s.authorization.is_none()));
        assert!(matches!(
            BridgeMessage::parse(r#"{"type":"twitch-player-reloaded"}"#).unwrap(),
            BridgeMessage::TwitchPlayerReloaded
        ));
    }

    #[test]
    fn rejects_unknown_types() {
        assert!(BridgeMessage::parse(r#"{"type":"evil"}"#).is_err());
    }

    #[test]
    fn rejects_malformed_messages() {
        let malformed = [
            "",
            "not json",
            r#"{"type":"play-state""#,                 // cut short
            r#"{"paused":true}"#,                      // no type
            r#"{"type":"play-state"}"#,                // missing field
            r#"{"type":"play-state","paused":"yes"}"#, // wrong field type
            r#"{"type":"fullscreen","on":1}"#,
            // (`["ready"]` is NOT here: serde reads a tagged enum from an
            // array whose first item is the tag, which is harmless.)
            "null",
            "42",
        ];
        for raw in malformed {
            assert!(BridgeMessage::parse(raw).is_err(), "accepted {raw:?}");
        }
    }

    #[test]
    fn oversized_media_fields_parse_and_extra_fields_are_ignored() {
        // A page can send any length; the tray truncates what it shows
        // (src/tray.rs), so parsing must not fail on long text.
        let long_title = "t".repeat(1 << 20);
        let raw = format!(
            r#"{{"type":"media-changed","futureField":1,"media":{{"title":"{long_title}","x":[1,2]}}}}"#
        );

        let msg = BridgeMessage::parse(&raw).expect("long message parses");

        assert!(matches!(msg, BridgeMessage::MediaChanged { media: Some(m) }
            if m.title.len() == 1 << 20 && m.channel.is_empty() && m.duration_seconds.is_none()));
    }
}
