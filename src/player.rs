//! Player commands: everything the app can ask the page's player to do.
//!
//! Each [`PlayerCommand`] becomes a call to `window.__appBridge.run(...)`,
//! which every platform's bridge.js defines with the same command names.
//! Commands come from the tray menu (src/tray.rs) and the media keys
//! (src/media_keys.rs).

use serde_json::json;

/// One action to perform on the player.
///
/// This is the full command set every bridge.js implements; not all of
/// them have a Rust caller yet (tray and media keys use a subset).
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq)]
pub enum PlayerCommand {
    Play,
    Pause,
    PlayPause,
    /// Next video (YouTube: next in playlist / autoplay).
    Next,
    /// Previous video (YouTube: previous in playlist, else browser back).
    Previous,
    /// Seek relative to the current position, in seconds (negative = back).
    SeekBy(f64),
    /// 0–100.
    SetVolume(f64),
    ToggleMute,
}

impl PlayerCommand {
    /// Build the JavaScript that performs this command inside the page.
    ///
    /// Arguments are serialised with `serde_json` so they are always valid
    /// JS literals and cannot inject code. The `?.` keeps it a no-op when no
    /// bridge is loaded (e.g. on the Google sign-in page).
    pub fn to_js(&self) -> String {
        let (name, args) = match self {
            PlayerCommand::Play => ("play", json!([])),
            PlayerCommand::Pause => ("pause", json!([])),
            PlayerCommand::PlayPause => ("togglePlay", json!([])),
            PlayerCommand::Next => ("next", json!([])),
            PlayerCommand::Previous => ("previous", json!([])),
            PlayerCommand::SeekBy(s) => ("seekBy", json!([s])),
            PlayerCommand::SetVolume(v) => ("setVolume", json!([v.clamp(0.0, 100.0)])),
            PlayerCommand::ToggleMute => ("toggleMute", json!([])),
        };
        // `run(name, ...args)`: spread the JSON array into arguments.
        format!("window.__appBridge?.run({}, ...{args});", json!(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_is_well_formed() {
        assert_eq!(
            PlayerCommand::SeekBy(-10.0).to_js(),
            r#"window.__appBridge?.run("seekBy", ...[-10.0]);"#
        );
        assert_eq!(
            PlayerCommand::PlayPause.to_js(),
            r#"window.__appBridge?.run("togglePlay", ...[]);"#
        );
    }

    #[test]
    fn volume_is_clamped() {
        assert!(PlayerCommand::SetVolume(500.0).to_js().contains("100.0"));
        assert!(PlayerCommand::SetVolume(-3.0).to_js().contains("[0.0]"));
    }
}
