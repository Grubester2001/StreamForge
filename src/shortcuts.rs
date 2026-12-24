//! Global shortcuts: keys that run an app action from anywhere, also while
//! the window is hidden or another app has the focus.
//!
//! `"shortcuts": { "keys": { "playPause": "Ctrl+Alt+Space" } }` in
//! config.json gives an [`Action`] (by its name, see
//! [`Action::from_name`]) a key. Keys are written as modifiers and one key
//! joined by `+`, e.g. `Ctrl+Shift+Y`, `Alt+F9` or `MediaStop`.
//!
//! On Windows (and other non-Linux systems) the hardware media keys are
//! registered here as well (`"mediaKeys"`); Linux desktops hand those to
//! players over MPRIS instead (src/media_keys.rs). On Linux the shortcuts
//! need an X11 session: Wayland lets no app take keys for itself.
//!
//! Each press arrives on the event loop as `UserEvent::Shortcut`. The keys
//! can be changed while the app runs (Settings → Shortcuts…,
//! src/shortcut_editor): [`Shortcuts::apply`] swaps them.

use crate::UserEvent;
use crate::config::ShortcutsConfig;
use crate::platform::Platform;
use crate::player::PlayerCommand;
use global_hotkey::hotkey::{HotKey, HotKeyParseError};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::{Arc, RwLock};
use tao::event_loop::EventLoopProxy;

/// How far `seekForward` and `seekBackward` move, in seconds.
const SEEK_STEP: f64 = 10.0;

/// Each media key and the player command it runs, where the media keys are
/// global hotkeys.
#[cfg(not(target_os = "linux"))]
const MEDIA_KEYS: [(global_hotkey::hotkey::Code, PlayerCommand); 3] = {
    use global_hotkey::hotkey::Code;
    [
        (Code::MediaPlayPause, PlayerCommand::PlayPause),
        (Code::MediaTrackNext, PlayerCommand::Next),
        (Code::MediaTrackPrevious, PlayerCommand::Previous),
    ]
};

/// What a shortcut (or a media key) does.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Run a command in the view that plays.
    Player(PlayerCommand),
    /// Switch the mini player on or off.
    MiniPlayer,
    /// Switch side by side on or off.
    SideBySide,
    /// Side by side, swap the two sites' places.
    SwapPanes,
    /// Side by side, make the other site the active one and give it the
    /// keyboard.
    OtherPane,
    /// Show the window and give it the focus.
    ShowWindow,
    /// Switch to a site.
    Open(Platform),
}

impl Action {
    /// The action a name in `shortcuts.keys` stands for.
    ///
    /// # Arguments
    ///
    /// * `name` - `playPause`, `next`, `previous`, `seekForward`,
    ///   `seekBackward`, `mute`, `miniPlayer`, `sideBySide`, `swapPanes`,
    ///   `otherPane`, `showWindow`,
    ///   or a site's id (`youtube`, `twitch`, ...) to switch to that site.
    ///
    /// # Returns
    ///
    /// The action, or `None` for a name the app does not know.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "playPause" => Action::Player(PlayerCommand::PlayPause),
            "next" => Action::Player(PlayerCommand::Next),
            "previous" => Action::Player(PlayerCommand::Previous),
            "seekForward" => Action::Player(PlayerCommand::SeekBy(SEEK_STEP)),
            "seekBackward" => Action::Player(PlayerCommand::SeekBy(-SEEK_STEP)),
            "mute" => Action::Player(PlayerCommand::ToggleMute),
            "miniPlayer" => Action::MiniPlayer,
            "sideBySide" => Action::SideBySide,
            "swapPanes" => Action::SwapPanes,
            "otherPane" => Action::OtherPane,
            "showWindow" => Action::ShowWindow,
            // `?` inside `Some(...)`: an unknown site id returns `None`.
            site => Action::Open(Platform::from_id(site)?),
        })
    }
}

/// Why a shortcut could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum ShortcutError {
    /// The name in `shortcuts.keys` is no [`Action`].
    #[error("unknown shortcut action \"{0}\"")]
    UnknownAction(String),
    /// The key could not be read.
    #[error("cannot read the key \"{key}\" for {action}: {source}")]
    BadKey {
        action: String,
        key: String,
        #[source]
        source: HotKeyParseError,
    },
}

/// One `shortcuts.keys` entry as a key and its action.
///
/// # Errors
///
/// Returns [`ShortcutError::UnknownAction`] or [`ShortcutError::BadKey`].
fn parse(name: &str, key: &str) -> Result<(HotKey, Action), ShortcutError> {
    let action =
        Action::from_name(name).ok_or_else(|| ShortcutError::UnknownAction(name.to_owned()))?;
    let hotkey = key.parse().map_err(|source| ShortcutError::BadKey {
        action: name.to_owned(),
        key: key.to_owned(),
        source,
    })?;
    Ok((hotkey, action))
}

/// Every key to register: the media keys (where they are hotkeys and
/// `mediaKeys` is on) and the configured shortcuts, each configured one
/// with its name in `shortcuts.keys`. An entry that cannot be read is
/// skipped with a warning, so one typo costs only that shortcut.
/// The names are borrowed from `cfg`, not copied.
fn bindings(cfg: &ShortcutsConfig) -> Vec<(HotKey, Action, Option<&str>)> {
    #[cfg(not(target_os = "linux"))]
    let media = MEDIA_KEYS
        .into_iter()
        .filter(|_| cfg.media_keys)
        .map(|(code, cmd)| (HotKey::new(None, code), Action::Player(cmd), None));
    #[cfg(target_os = "linux")]
    let media = std::iter::empty();
    let configured = cfg.keys.iter().filter_map(|(name, key)| {
        parse(name, key)
            .map(|(hotkey, action)| (hotkey, action, Some(name.as_str())))
            .map_err(|e| log::warn!(target: "shortcuts", "{e}"))
            .ok()
    });
    media.chain(configured).collect()
}

/// The keys registered now, each with its action. Shared with the hotkey
/// handler, which can be set only once per process (global_hotkey keeps
/// it in a `OnceCell`), so new keys replace the table's contents instead.
type KeyTable = Arc<RwLock<Vec<(HotKey, Action)>>>;

/// The registered keys.
#[derive(Default)]
pub struct Shortcuts {
    /// Started for the first key, then kept: dropping it unregisters every
    /// key. Without keys none is started, which on Linux would need X11.
    manager: Option<GlobalHotKeyManager>,
    /// The keys registered now (see [`KeyTable`]).
    registered: KeyTable,
}

impl Shortcuts {
    /// Register the configured keys, in place of the ones registered
    /// before, and forward their presses to the event loop. A key another
    /// app already owns is skipped with a warning instead of failing the
    /// rest.
    ///
    /// # Arguments
    ///
    /// * `proxy` - Receives `UserEvent::Shortcut` for each press.
    /// * `cfg` - config.json's `shortcuts` section.
    ///
    /// # Returns
    ///
    /// The names (in `shortcuts.keys`) of the shortcuts that could not be
    /// registered: all of them if the hotkey manager could not start.
    pub fn apply(
        &mut self,
        proxy: &EventLoopProxy<UserEvent>,
        cfg: &ShortcutsConfig,
    ) -> Vec<String> {
        // A poisoned lock only means a thread panicked while holding it;
        // the table is still valid, so keep using it.
        let mut table = self
            .registered
            .write()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(manager) = &self.manager
            && !table.is_empty()
        {
            let old: Vec<HotKey> = table.iter().map(|(hotkey, _)| *hotkey).collect();
            if let Err(err) = manager.unregister_all(&old) {
                log::warn!(target: "shortcuts", "could not unregister the old keys: {err}");
            }
        }
        table.clear();
        let wanted = bindings(cfg);
        if wanted.is_empty() {
            return Vec::new();
        }
        // `take` moves the manager out of the `Option` (leaving `None`); it
        // goes back once the keys are registered.
        let manager = match self.manager.take() {
            Some(manager) => manager,
            None => match GlobalHotKeyManager::new() {
                Ok(manager) => {
                    set_handler(proxy.clone(), Arc::clone(&self.registered));
                    manager
                }
                Err(err) => {
                    log::warn!(target: "shortcuts", "cannot start the shortcuts: {err}");
                    return wanted
                        .into_iter()
                        .filter_map(|(_, _, name)| name.map(str::to_owned))
                        .collect();
                }
            },
        };
        let mut failed = Vec::new();
        for (hotkey, action, name) in wanted {
            match manager.register(hotkey) {
                Ok(()) => table.push((hotkey, action)),
                Err(err) => {
                    log::warn!(target: "shortcuts", "could not register {hotkey}: {err}");
                    failed.extend(name.map(str::to_owned));
                }
            }
        }
        self.manager = Some(manager);
        failed
    }
}

/// Forward each press of a key in `table` to the event loop, as
/// `UserEvent::Shortcut`. Called once, when the hotkey manager starts.
fn set_handler(proxy: EventLoopProxy<UserEvent>, table: KeyTable) {
    // Only key *presses* count, so one press does not run twice.
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state != HotKeyState::Pressed {
            return;
        }
        let table = table.read().unwrap_or_else(|poison| poison.into_inner());
        if let Some((_, action)) = table.iter().find(|(hotkey, _)| hotkey.id() == event.id) {
            let _ = proxy.send_event(UserEvent::Shortcut(action.clone()));
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn config(media_keys: bool, keys: &[(&str, &str)]) -> ShortcutsConfig {
        ShortcutsConfig {
            media_keys,
            keys: keys
                .iter()
                .map(|(name, key)| ((*name).to_owned(), (*key).to_owned()))
                .collect::<BTreeMap<_, _>>(),
            ..ShortcutsConfig::default()
        }
    }

    #[test]
    fn names_become_actions() {
        assert_eq!(
            Action::from_name("playPause"),
            Some(Action::Player(PlayerCommand::PlayPause))
        );
        assert_eq!(
            Action::from_name("seekBackward"),
            Some(Action::Player(PlayerCommand::SeekBy(-SEEK_STEP)))
        );
        assert_eq!(Action::from_name("miniPlayer"), Some(Action::MiniPlayer));
        assert_eq!(Action::from_name("sideBySide"), Some(Action::SideBySide));
        assert_eq!(
            Action::from_name("twitch"),
            Some(Action::Open(Platform::Twitch))
        );
        assert_eq!(Action::from_name("rewind"), None);
    }

    #[test]
    fn every_action_the_shortcuts_window_lists_is_known() {
        for (name, _) in streamforge::shortcut_editor::APP_ACTIONS {
            assert!(Action::from_name(name).is_some(), "{name}");
        }
    }

    #[test]
    fn keys_are_read_with_their_modifiers() {
        let (hotkey, action) = parse("next", "Ctrl+Alt+N").expect("valid entry");

        assert_eq!(hotkey, "control+alt+KeyN".parse().expect("valid key"));
        assert_eq!(action, Action::Player(PlayerCommand::Next));
    }

    #[test]
    fn bad_entries_are_skipped_and_the_rest_kept() {
        let cfg = config(
            false,
            &[
                ("rewind", "Ctrl+R"),
                ("next", "Ctrl+Nope"),
                ("youtube", "Ctrl+Shift+Y"),
            ],
        );

        let wanted = bindings(&cfg);

        assert_eq!(wanted.len(), 1);
        assert_eq!(wanted[0].1, Action::Open(Platform::Youtube));
        assert_eq!(wanted[0].2, Some("youtube"));
        assert!(matches!(
            parse("rewind", "Ctrl+R"),
            Err(ShortcutError::UnknownAction(_))
        ));
        assert!(matches!(
            parse("next", "Ctrl+Nope"),
            Err(ShortcutError::BadKey { .. })
        ));
    }

    #[test]
    fn media_keys_are_hotkeys_only_off_linux() {
        let cfg = config(true, &[]);

        let wanted = bindings(&cfg);

        let expected = if cfg!(target_os = "linux") { 0 } else { 3 };
        assert_eq!(wanted.len(), expected);
        assert!(bindings(&config(false, &[])).is_empty());
    }

    #[test]
    fn media_keys_have_distinct_hotkey_ids() {
        let mut ids: Vec<u32> = bindings(&config(true, &[]))
            .iter()
            .map(|(hotkey, ..)| hotkey.id())
            .collect();
        let count = ids.len();
        ids.sort_unstable();
        ids.dedup();

        assert_eq!(ids.len(), count);
    }
}
