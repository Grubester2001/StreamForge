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
}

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
    pub fn new() -> Result<Self, tray_icon::Error> {
        let playing_icon = icon_from_png(include_bytes!("../assets/tray.png"));
        let paused_icon = icon_from_png(include_bytes!("../assets/tray-paused.png"));

        let mut entries = vec![
            ("Play/Pause".to_owned(), TrayAction::PlayPause),
            ("Next".to_owned(), TrayAction::Next),
            ("Previous".to_owned(), TrayAction::Previous),
        ];
        for &platform in Platform::ALL {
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
            let first_site = action == TrayAction::Open(Platform::ALL[0]);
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
        })
    }

    /// Which action a menu event refers to (None if it is not one of ours).
    pub fn action_for_menu(&self, event: &MenuEvent) -> Option<TrayAction> {
        self.items
            .iter()
            .find(|(id, _)| *id == event.id)
            .map(|(_, a)| *a)
    }

    /// Update icon + tooltip from what is playing on `platform`.
    pub fn update(&self, platform: Platform, media: Option<&MediaInfo>, paused: bool) {
        let tip = match media {
            Some(m) if m.channel.is_empty() => format!("{}: {}", platform.display_name(), m.title),
            Some(m) => format!("{}: {} - {}", platform.display_name(), m.channel, m.title),
            None => APP_NAME.to_owned(),
        };
        // Windows limits tray tooltips to 127 characters.
        let tip: String = tip.chars().take(127).collect();
        let _ = self.icon.set_tooltip(Some(tip));
        let icon = if paused && media.is_some() {
            &self.paused_icon
        } else {
            &self.playing_icon
        };
        let _ = self.icon.set_icon(Some(icon.clone()));
    }
}
