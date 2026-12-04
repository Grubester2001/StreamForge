//! The desktop's media keys and "now playing" widget on Linux, through
//! MPRIS.
//!
//! The app is an MPRIS player on the D-Bus session bus
//! (`org.mpris.MediaPlayer2.streamforge`). The desktop owns the media keys
//! and sends them to the player it shows as playing, which is why grabbing
//! them as hotkeys does not work there. In return the desktop's media widget
//! shows the site, channel and title ([`MediaKeys::show`]). Other systems
//! register the media keys as global hotkeys instead (src/shortcuts.rs).
//!
//! A request arrives on the event loop as `UserEvent::Shortcut` with the
//! player command to run. Turned off with `"shortcuts": { "mediaKeys": false }`.

use crate::UserEvent;
use crate::player::PlayerCommand;
use crate::shortcuts::Action;
use crate::views::NowPlaying;
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, PlatformConfig, SeekDirection,
};
use tao::event_loop::EventLoopProxy;

/// Why the media keys could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum MediaKeysError {
    /// There is no D-Bus session bus to offer the player on (a bare
    /// terminal session, or WSL without one).
    #[error(
        "no D-Bus session bus (DBUS_SESSION_BUS_ADDRESS is unset and \
         $XDG_RUNTIME_DIR/bus does not exist), so the media keys cannot reach the app"
    )]
    NoSessionBus,
    /// The MPRIS player could not start.
    #[error("cannot start the MPRIS player: {0}")]
    Mpris(#[from] souvlaki::Error),
}

/// The player's D-Bus name: `org.mpris.MediaPlayer2.streamforge`.
const DBUS_NAME: &str = "streamforge";

/// How far an MPRIS "seek" without an amount moves, in seconds.
const SEEK_STEP: f64 = 10.0;

/// The app's MPRIS player.
pub struct MediaKeys {
    controls: MediaControls,
    /// What the desktop was last told, so repeated page reports with
    /// nothing new send nothing over D-Bus.
    shown: Option<Shown>,
}

/// What the desktop's media widget shows.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    pub title: String,
    pub artist: String,
    /// The site, in MPRIS's "album" field.
    pub album: &'static str,
    pub playback: Playback,
}

/// The MPRIS playback status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Playback {
    Playing,
    Paused,
    /// Nothing loaded.
    Stopped,
}

impl Shown {
    /// What to show for `now`.
    fn of(now: &NowPlaying) -> Self {
        let (title, artist) = now
            .media
            .as_ref()
            .map(|m| (m.title.clone(), m.channel.clone()))
            .unwrap_or_default();
        let playback = match (&now.media, now.paused) {
            (None, _) => Playback::Stopped,
            (Some(_), true) => Playback::Paused,
            (Some(_), false) => Playback::Playing,
        };
        Self {
            title,
            artist,
            album: now.platform.display_name(),
            playback,
        }
    }
}

impl MediaKeys {
    /// Offer the app as an MPRIS player and forward the desktop's
    /// requests (media keys, its media widget's buttons) to the event
    /// loop.
    ///
    /// # Arguments
    ///
    /// * `proxy` - Receives `UserEvent::Shortcut` for each request.
    ///
    /// # Errors
    ///
    /// Returns [`MediaKeysError::NoSessionBus`] without a session bus,
    /// or [`MediaKeysError::Mpris`] if the player cannot start.
    pub fn register(proxy: &EventLoopProxy<UserEvent>) -> Result<Self, MediaKeysError> {
        // souvlaki's D-Bus thread panics when it cannot connect, so the
        // bus is looked for first, where zbus would look for it.
        if !has_session_bus() {
            return Err(MediaKeysError::NoSessionBus);
        }
        let mut controls = MediaControls::new(PlatformConfig {
            display_name: crate::window::APP_NAME,
            dbus_name: DBUS_NAME,
            hwnd: None,
        })?;
        let proxy = proxy.clone();
        // Runs on souvlaki's D-Bus thread; the event loop does the rest.
        controls.attach(move |event| {
            if let Some(cmd) = command_for(&event) {
                let _ = proxy.send_event(UserEvent::Shortcut(Action::Player(cmd)));
            }
        })?;
        Ok(Self {
            controls,
            shown: None,
        })
    }

    /// Tell the desktop what plays now, if that changed.
    ///
    /// # Arguments
    ///
    /// * `now` - The state of the view the media keys control.
    pub fn show(&mut self, now: &NowPlaying) {
        let next = Shown::of(now);
        if self.shown.as_ref() == Some(&next) {
            return;
        }
        let metadata = MediaMetadata {
            title: Some(&next.title),
            artist: Some(&next.artist),
            album: Some(next.album),
            ..MediaMetadata::default()
        };
        let playback = match next.playback {
            Playback::Playing => MediaPlayback::Playing { progress: None },
            Playback::Paused => MediaPlayback::Paused { progress: None },
            Playback::Stopped => MediaPlayback::Stopped,
        };
        let sent = self
            .controls
            .set_metadata(metadata)
            .and_then(|()| self.controls.set_playback(playback));
        if let Err(e) = sent {
            log::warn!(target: "media-keys", "could not update the desktop: {e}");
        }
        self.shown = Some(next);
    }
}

/// Whether a D-Bus session bus can be found: the address in
/// `DBUS_SESSION_BUS_ADDRESS`, or the socket at `$XDG_RUNTIME_DIR/bus`.
fn has_session_bus() -> bool {
    std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|a| !a.is_empty())
        || std::env::var_os("XDG_RUNTIME_DIR")
            .is_some_and(|dir| std::path::Path::new(&dir).join("bus").exists())
}

/// The player command for a request from the desktop.
///
/// # Returns
///
/// `None` for requests the app does not take from the desktop (volume,
/// opening a URI, quitting, ...).
fn command_for(event: &MediaControlEvent) -> Option<PlayerCommand> {
    let signed = |direction: &SeekDirection, seconds: f64| match direction {
        SeekDirection::Forward => seconds,
        SeekDirection::Backward => -seconds,
    };
    match event {
        MediaControlEvent::Play => Some(PlayerCommand::Play),
        MediaControlEvent::Pause | MediaControlEvent::Stop => Some(PlayerCommand::Pause),
        MediaControlEvent::Toggle => Some(PlayerCommand::PlayPause),
        MediaControlEvent::Next => Some(PlayerCommand::Next),
        MediaControlEvent::Previous => Some(PlayerCommand::Previous),
        MediaControlEvent::Seek(direction) => {
            Some(PlayerCommand::SeekBy(signed(direction, SEEK_STEP)))
        }
        MediaControlEvent::SeekBy(direction, amount) => Some(PlayerCommand::SeekBy(signed(
            direction,
            amount.as_secs_f64(),
        ))),
        // `#[non_exhaustive]`: souvlaki may add requests in a later
        // version, so a catch-all arm is required here.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::MediaInfo;
    use crate::platform::Platform;
    use std::time::Duration;

    #[test]
    fn desktop_requests_become_player_commands() {
        assert_eq!(
            command_for(&MediaControlEvent::Toggle),
            Some(PlayerCommand::PlayPause)
        );
        assert_eq!(
            command_for(&MediaControlEvent::Stop),
            Some(PlayerCommand::Pause)
        );
        assert_eq!(
            command_for(&MediaControlEvent::SeekBy(
                SeekDirection::Backward,
                Duration::from_secs(5)
            )),
            Some(PlayerCommand::SeekBy(-5.0))
        );
        assert_eq!(command_for(&MediaControlEvent::Quit), None);
    }

    #[test]
    fn the_desktop_sees_site_channel_title_and_state() {
        let now = NowPlaying {
            platform: Platform::Twitch,
            media: Some(MediaInfo {
                channel: "Chan".into(),
                title: "Live".into(),
                ..MediaInfo::default()
            }),
            paused: false,
        };

        let shown = Shown::of(&now);

        assert_eq!(shown.title, "Live");
        assert_eq!(shown.artist, "Chan");
        assert_eq!(shown.album, "Twitch");
        assert_eq!(shown.playback, Playback::Playing);
        assert_eq!(
            Shown::of(&NowPlaying::idle(Platform::Youtube)).playback,
            Playback::Stopped
        );
    }
}
