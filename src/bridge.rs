//! Messages coming **from** the page (a platform's bridge.js) **to** Rust.
//!
//! wry gives us a single string channel (`window.ipc.postMessage`), so each
//! message is a JSON object with a `"type"` field, and serde picks the enum
//! variant from it. Every platform's bridge.js sends this same set, which
//! is what lets the tray, media keys etc. work without knowing which site
//! is open (see src/platform/mod.rs).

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

    /// Twitch only (platform/twitch/adblock.js): headers of Twitch's own
    /// API requests, for the ad blocker's backup-stream requests. Only the
    /// values that changed are sent.
    TwitchSession(TwitchSession),

    /// Twitch only: the ad blocker reloaded the player.
    TwitchPlayerReloaded,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TwitchSession {
    pub client_id: Option<String>,
    pub device_id: Option<String>,
    pub client_version: Option<String>,
    pub client_session: Option<String>,
    pub client_integrity: Option<String>,
    pub authorization: Option<String>,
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
}
