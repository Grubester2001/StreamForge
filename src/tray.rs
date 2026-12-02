//! System tray icon.
//!
//! ORIGIN: ai_youtube_music's src/tray.rs, made platform-neutral.
//!
//! * only created when `options.tray` is true;
//! * left-click shows/hides the window, or toggles play/pause when
//!   `options.trayClickPlayPause` is set;
//! * right-click menu: Play/Pause, Next, Previous, ─, one `Open <site>`
//!   entry per platform, Show, ─, Restart, ─, Quit;
//! * the icon switches to a "paused" variant and the tooltip shows
//!   "YouTube: Channel - Title" for whatever is playing.
//!
//! Clicks and menu selections arrive as events on the main event loop (see
//! `UserEvent::TrayIcon` / `UserEvent::Menu` in main.rs), which calls
//! [`Tray::action_for_menu`] to work out what was clicked.

use crate::bridge::MediaInfo;
use crate::platform::Platform;
use crate::window::APP_NAME;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// What a tray menu entry asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    PlayPause,
    Next,
    Previous,
    /// Open this platform's home page.
    Open(Platform),
    Show,
    Restart,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    /// Normal icon (`tray.png`).
    playing_icon: Icon,
    /// Shown while paused (`tray-paused.png`).
    paused_icon: Icon,
    /// Menu item ids, so events can be mapped back to actions.
    items: Vec<(MenuId, TrayAction)>,
    /// What the tray shows now; `None` before the first update.
    shown: Option<Shown>,
}

/// What the tray shows: its tooltip, and whether the paused icon is on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    tooltip: String,
    paused_icon: bool,
}

/// Windows limits tray tooltips to this many characters.
const MAX_TOOLTIP_CHARS: usize = 127;

impl Shown {
    /// What the tray should show for `media` playing on `platform`.
    fn of(platform: Platform, media: Option<&MediaInfo>, paused: bool) -> Self {
        let tooltip = match media {
            Some(m) if m.channel.is_empty() => format!("{}: {}", platform.display_name(), m.title),
            Some(m) => format!("{}: {} - {}", platform.display_name(), m.channel, m.title),
            None => APP_NAME.to_owned(),
        };
        Self {
            tooltip: tooltip.chars().take(MAX_TOOLTIP_CHARS).collect(),
            paused_icon: paused && media.is_some(),
        }
    }
}

/// Tray icon while playing: a fire-coloured play triangle on a forge tile.
const PLAYING_ICON_PNG: &[u8] = include_bytes!("../assets/tray.png");

/// Tray icon while paused: the same tile cooled to steel grey, with pause bars.
const PAUSED_ICON_PNG: &[u8] = include_bytes!("../assets/tray-paused.png");

/// Decode a PNG embedded in the binary into a tray icon.
fn icon_from_png(bytes: &[u8]) -> Icon {
    let img = image::load_from_memory(bytes)
        .expect("embedded tray icon is valid PNG")
        .into_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h).expect("embedded tray icon has valid size")
}

impl Tray {
    /// Create the tray icon and its menu.
    ///
    /// Must be called on the main thread after the event loop exists (a
    /// Windows tray icon is tied to the thread that created it).
    ///
    /// # Arguments
    ///
    /// * `sites` - The sites to offer "Open …" entries for, in menu order.
    ///
    /// # Errors
    ///
    /// Returns tray-icon's error if the system refused the icon.
    pub fn new(sites: &[Platform]) -> Result<Self, tray_icon::Error> {
        let playing_icon = icon_from_png(PLAYING_ICON_PNG);
        let paused_icon = icon_from_png(PAUSED_ICON_PNG);

        let mut entries = vec![
            ("Play/Pause".to_owned(), TrayAction::PlayPause),
            ("Next".to_owned(), TrayAction::Next),
            ("Previous".to_owned(), TrayAction::Previous),
        ];
        for &platform in sites {
            entries.push((
                format!("Open {}", platform.display_name()),
                TrayAction::Open(platform),
            ));
        }
        entries.extend([
            ("Show".to_owned(), TrayAction::Show),
            ("Restart App".to_owned(), TrayAction::Restart),
            ("Quit".to_owned(), TrayAction::Quit),
        ]);
        let menu = Menu::new();
        let mut items = Vec::new();
        for (label, action) in entries {
            // Separators before the site list, "Restart" and "Quit".
            let first_site = sites
                .first()
                .is_some_and(|&p| action == TrayAction::Open(p));
            if first_site || matches!(action, TrayAction::Restart | TrayAction::Quit) {
                let _ = menu.append(&PredefinedMenuItem::separator());
            }
            let item = MenuItem::new(label, true, None);
            items.push((item.id().clone(), action));
            let _ = menu.append(&item);
        }

        let icon = TrayIconBuilder::new()
            .with_icon(playing_icon.clone())
            .with_tooltip(APP_NAME)
            .with_menu(Box::new(menu))
            // Left click is handled by us (show/hide); only right click
            // should open the menu.
            .with_menu_on_left_click(false)
            .build()?;

        Ok(Self {
            icon,
            playing_icon,
            paused_icon,
            items,
            shown: None,
        })
    }

    /// Which action a menu event refers to (None if it is not one of ours).
    pub fn action_for_menu(&self, event: &MenuEvent) -> Option<TrayAction> {
        self.items
            .iter()
            .find(|(id, _)| *id == event.id)
            .map(|(_, a)| *a)
    }

    /// Update icon + tooltip from what is playing on `platform`. The page
    /// reports often (every play/pause, every Twitch session update), so the
    /// icon and tooltip are only changed when what they show changes.
    ///
    /// # Arguments
    ///
    /// * `platform` - The site in use.
    /// * `media` - What is loaded there, if anything.
    /// * `paused` - Whether playback is paused.
    pub fn update(&mut self, platform: Platform, media: Option<&MediaInfo>, paused: bool) {
        let next = Shown::of(platform, media, paused);
        let previous = self.shown.as_ref();
        if previous == Some(&next) {
            return;
        }
        if previous.is_none_or(|p| p.tooltip != next.tooltip) {
            let _ = self.icon.set_tooltip(Some(&next.tooltip));
        }
        if previous.is_none_or(|p| p.paused_icon != next.paused_icon) {
            let icon = if next.paused_icon {
                &self.paused_icon
            } else {
                &self.playing_icon
            };
            let _ = self.icon.set_icon(Some(icon.clone()));
        }
        self.shown = Some(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_tray_icons_decode() {
        icon_from_png(PLAYING_ICON_PNG);
        icon_from_png(PAUSED_ICON_PNG);
    }

    fn media(channel: &str, title: &str) -> MediaInfo {
        MediaInfo {
            channel: channel.into(),
            title: title.into(),
            ..MediaInfo::default()
        }
    }

    #[test]
    fn tooltip_names_the_site_channel_and_title() {
        let shown = Shown::of(Platform::YouTube, Some(&media("Chan", "Song")), true);

        assert_eq!(shown.tooltip, "YouTube: Chan - Song");
        assert!(shown.paused_icon);
        assert_eq!(
            Shown::of(Platform::Twitch, Some(&media("", "Live")), false).tooltip,
            "Twitch: Live"
        );
    }

    #[test]
    fn nothing_loaded_shows_the_app_name_and_playing_icon() {
        let shown = Shown::of(Platform::YouTube, None, true);

        assert_eq!(shown.tooltip, APP_NAME);
        assert!(!shown.paused_icon);
    }

    #[test]
    fn long_tooltips_are_cut_to_the_windows_limit() {
        let title = "x".repeat(300);

        let shown = Shown::of(Platform::YouTube, Some(&media("C", &title)), false);

        assert_eq!(shown.tooltip.chars().count(), MAX_TOOLTIP_CHARS);
    }
}
