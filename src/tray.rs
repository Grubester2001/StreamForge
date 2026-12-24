//! System tray icon.
//!
//! ORIGIN: ai_youtube_music's src/tray.rs, made platform-neutral.
//!
//! * only created when `options.tray` is true;
//! * left-click shows/hides the window, or toggles play/pause when
//!   `options.trayClickPlayPause` is set;
//! * right-click menu: Play/Pause, Next, Previous, Sleep timer ▸, Mini
//!   player, ─, one `Open <site>` entry per platform (following the
//!   user's changes, [`Tray::set_sites`]), ─, Show, ─, Restart, ─, Quit;
//! * Sleep timer ▸ Off / 15 / 30 / 60 / 90 minutes, the running one checked
//!   (src/sleep_timer.rs);
//! * the icon switches to a "paused" variant and the tooltip shows
//!   "YouTube: Channel - Title" for whatever is playing.
//!
//! Clicks and menu selections arrive as events on the main event loop (see
//! `UserEvent::TrayIcon` / `UserEvent::Menu` in main.rs), which calls
//! [`Tray::action_for_menu`] to work out what was clicked.

use crate::bridge::MediaInfo;
use crate::menu_bar::site_entries;
use crate::platform::Platform;
use crate::sleep_timer;
use crate::window::APP_NAME;
use tray_icon::menu::{
    CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// What a tray menu entry asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    PlayPause,
    Next,
    Previous,
    /// Pause playback after this many minutes, or `None` to stop the timer.
    Sleep(Option<u32>),
    /// The "Mini player" check mark now reads `on`.
    MiniPlayer(bool),
    /// Open this platform's home page.
    Open(Platform),
    Show,
    Restart,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    /// The icon's menu (a handle to the one the icon shows).
    menu: Menu,
    /// One "Open …" entry per site, from [`SITES_AT`] on.
    sites: Vec<(MenuItem, Platform)>,
    /// Normal icon (`tray.png`).
    playing_icon: Icon,
    /// Shown while paused (`tray-paused.png`).
    paused_icon: Icon,
    /// Menu item ids, so events can be mapped back to actions.
    items: Vec<(MenuId, TrayAction)>,
    /// The sleep timer's choices (`None` = Off), for their check marks.
    sleep_items: Vec<(CheckMenuItem, Option<u32>)>,
    /// "Mini player", checked while it is on.
    mini_item: CheckMenuItem,
    /// What the tray shows now; `None` before the first update.
    shown: Option<Shown>,
}

/// What the tray shows: its tooltip, and whether the paused icon is on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shown {
    tooltip: String,
    paused_icon: bool,
}

/// Where the first "Open …" entry goes in the menu: after Play/Pause,
/// Next, Previous, Sleep timer, Mini player and a separator.
const SITES_AT: usize = 6;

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

        let menu = Menu::new();
        let mut items = Vec::new();
        let mut sleep_items = Vec::new();
        let mini_item = CheckMenuItem::new("Mini player", true, false, None);
        for (label, action) in [
            ("Play/Pause", TrayAction::PlayPause),
            ("Next", TrayAction::Next),
            ("Previous", TrayAction::Previous),
        ] {
            append_entry(&menu, &mut items, label, action);
        }
        let _ = menu.append(&sleep_submenu(&mut items, &mut sleep_items));
        let _ = menu.append(&mini_item);
        let _ = menu.append(&PredefinedMenuItem::separator());
        // The sites go here (SITES_AT), before this separator.
        let _ = menu.append(&PredefinedMenuItem::separator());
        append_entry(&menu, &mut items, "Show", TrayAction::Show);
        let _ = menu.append(&PredefinedMenuItem::separator());
        append_entry(&menu, &mut items, "Restart App", TrayAction::Restart);
        let _ = menu.append(&PredefinedMenuItem::separator());
        append_entry(&menu, &mut items, "Quit", TrayAction::Quit);
        let sites = site_entries(&menu, SITES_AT, sites, open_label, &[]);

        let icon = TrayIconBuilder::new()
            .with_icon(playing_icon.clone())
            .with_tooltip(APP_NAME)
            // `clone` gives the icon a handle to the same menu.
            .with_menu(Box::new(menu.clone()))
            // Left click is handled by us (show/hide); only right click
            // should open the menu.
            .with_menu_on_left_click(false)
            .build()?;

        Ok(Self {
            icon,
            menu,
            sites,
            playing_icon,
            paused_icon,
            items,
            sleep_items,
            mini_item,
            shown: None,
        })
    }

    /// Offer an "Open …" entry for each of `sites` (after the user changed
    /// which sites there are, or which show), in place of the current ones.
    ///
    /// # Arguments
    ///
    /// * `sites` - The sites to offer, in menu order.
    pub fn set_sites(&mut self, sites: &[Platform]) {
        self.sites = site_entries(&self.menu, SITES_AT, sites, open_label, &self.sites);
    }

    /// Show whether the mini player is on (it can also be switched from
    /// the menu bar).
    pub fn show_mini_player(&self, on: bool) {
        self.mini_item.set_checked(on);
    }

    /// Check the sleep timer's running choice (and only that one). muda
    /// flips a check mark on every click, so this also undoes a click
    /// that unchecked the running choice.
    ///
    /// # Arguments
    ///
    /// * `minutes` - The running length, or `None` for Off.
    pub fn show_sleep(&self, minutes: Option<u32>) {
        for (item, choice) in &self.sleep_items {
            item.set_checked(*choice == minutes);
        }
    }

    /// Which action a menu event refers to (None if it is not one of ours).
    pub fn action_for_menu(&self, event: &MenuEvent) -> Option<TrayAction> {
        // muda has already flipped the check mark: it reads the new state.
        if event.id == *self.mini_item.id() {
            return Some(TrayAction::MiniPlayer(self.mini_item.is_checked()));
        }
        if let Some((_, platform)) = self.sites.iter().find(|(item, _)| event.id == *item.id()) {
            return Some(TrayAction::Open(*platform));
        }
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

/// Add an entry reporting `action` at the end of `menu`.
fn append_entry(
    menu: &Menu,
    items: &mut Vec<(MenuId, TrayAction)>,
    label: &str,
    action: TrayAction,
) {
    let item = MenuItem::new(label, true, None);
    items.push((item.id().clone(), action));
    let _ = menu.append(&item);
}

/// A site's "Open …" entry.
fn open_label(platform: Platform) -> String {
    format!("Open {}", platform.display_name())
}

/// Sleep timer ▸ Off, 15 minutes, ...: Off checked, as the timer starts off.
///
/// # Arguments
///
/// * `items` - Gets each entry's action.
/// * `sleep_items` - Gets each entry, for [`Tray::show_sleep`].
///
/// # Returns
///
/// The submenu, to be added to the tray menu.
fn sleep_submenu(
    items: &mut Vec<(MenuId, TrayAction)>,
    sleep_items: &mut Vec<(CheckMenuItem, Option<u32>)>,
) -> Submenu {
    let submenu = Submenu::new("Sleep timer", true);
    // `once(None).chain(...)`: Off first, then each length as `Some(m)`.
    for choice in std::iter::once(None).chain(sleep_timer::CHOICES.map(Some)) {
        let label = match choice {
            Some(minutes) => format!("{minutes} minutes"),
            None => "Off".to_owned(),
        };
        let item = CheckMenuItem::new(label, true, choice.is_none(), None);
        items.push((item.id().clone(), TrayAction::Sleep(choice)));
        let _ = submenu.append(&item);
        sleep_items.push((item, choice));
    }
    submenu
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_submenu_offers_off_and_every_length() {
        let mut items = Vec::new();
        let mut sleep_items = Vec::new();

        sleep_submenu(&mut items, &mut sleep_items);

        let actions: Vec<TrayAction> = items.iter().map(|(_, action)| *action).collect();
        assert_eq!(
            actions,
            [
                TrayAction::Sleep(None),
                TrayAction::Sleep(Some(15)),
                TrayAction::Sleep(Some(30)),
                TrayAction::Sleep(Some(60)),
                TrayAction::Sleep(Some(90)),
            ]
        );
        let checked: Vec<bool> = sleep_items.iter().map(|(i, _)| i.is_checked()).collect();
        assert_eq!(checked, [true, false, false, false, false]);
    }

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
        let shown = Shown::of(Platform::Youtube, Some(&media("Chan", "Song")), true);

        assert_eq!(shown.tooltip, "YouTube: Chan - Song");
        assert!(shown.paused_icon);
        assert_eq!(
            Shown::of(Platform::Twitch, Some(&media("", "Live")), false).tooltip,
            "Twitch: Live"
        );
    }

    #[test]
    fn nothing_loaded_shows_the_app_name_and_playing_icon() {
        let shown = Shown::of(Platform::Youtube, None, true);

        assert_eq!(shown.tooltip, APP_NAME);
        assert!(!shown.paused_icon);
    }

    #[test]
    fn long_tooltips_are_cut_to_the_windows_limit() {
        let title = "x".repeat(300);

        let shown = Shown::of(Platform::Youtube, Some(&media("C", &title)), false);

        assert_eq!(shown.tooltip.chars().count(), MAX_TOOLTIP_CHARS);
    }
}
