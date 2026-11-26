//! The window's menu bar:
//!
//! ```text
//! YouTube  Twitch                                              Settings ▾
//!                                                   ┌──────────────────────┐
//!                                                   │ ImprovedTube…        │
//!                                                   │──────────────────────│
//!                                                   │ ✓ Block Twitch ads   │
//!                                                   └──────────────────────┘
//! ```
//!
//! One entry per platform opens that site's home page. "Settings", on the
//! right, holds ImprovedTube's settings window (when that extension is
//! enabled) and switches that take effect immediately.
//!
//! Uses `muda` (the menu crate behind tray-icon), so clicks arrive through
//! the same `MenuEvent` handler as the tray menu (see `UserEvent::Menu` in
//! main.rs). The bar is hidden while a video is fullscreen.
//!
//! Windows only for now: on other systems `MenuBar::new` returns `None` and
//! the tray menu is the way to switch.

use crate::platform::Platform;
use tao::window::Window;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem};

/// What a menu-bar entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarAction {
    Open(Platform),
    ImprovedTubeSettings,
    /// The "Block Twitch ads" checkbox now reads `on`.
    TwitchAdblock(bool),
}

pub struct MenuBar {
    /// Kept alive for as long as the window shows it.
    #[cfg_attr(not(windows), allow(dead_code))]
    menu: Menu,
    #[cfg_attr(not(windows), allow(dead_code))]
    hwnd: isize,
    items: Vec<(MenuId, MenuBarAction)>,
    twitch_adblock: CheckMenuItem,
}

impl MenuBar {
    #[cfg(windows)]
    pub fn new(window: &Window, improvedtube: bool, twitch_adblock: bool) -> Option<Self> {
        use tao::platform::windows::WindowExtWindows;
        use tray_icon::menu::{MenuTheme, PredefinedMenuItem, Submenu};

        let menu = Menu::new();
        let mut items = Vec::new();
        for &platform in Platform::ALL {
            let item = MenuItem::new(platform.display_name(), true, None);
            items.push((item.id().clone(), MenuBarAction::Open(platform)));
            if let Err(e) = menu.append(&item) {
                log::warn!(target: "menu", "{e}");
            }
        }

        let settings = Submenu::new("Settings", true);
        if improvedtube {
            // The "…" says it opens a window.
            let item = MenuItem::new("ImprovedTube…", true, None);
            items.push((item.id().clone(), MenuBarAction::ImprovedTubeSettings));
            let _ = settings.append(&item);
            let _ = settings.append(&PredefinedMenuItem::separator());
        }
        // muda flips the check mark itself on click; `action_for` reads it.
        let twitch_adblock = CheckMenuItem::new("Block Twitch ads", true, twitch_adblock, None);
        let _ = settings.append(&twitch_adblock);
        // Last: `right_justify_last` moves it to the right edge.
        if let Err(e) = menu.append(&settings) {
            log::warn!(target: "menu", "{e}");
        }

        let hwnd = window.hwnd();
        // Dark, to match both sites' dark themes.
        // SAFETY: `hwnd` is the live main window, and we are on its UI thread.
        if let Err(e) = unsafe { menu.init_for_hwnd_with_theme(hwnd, MenuTheme::Dark) } {
            log::warn!(target: "menu", "could not attach the menu bar: {e}");
            return None;
        }
        // SAFETY: as above; muda has just attached its menu to this window.
        unsafe { right_justify_last(hwnd) };
        Some(Self {
            menu,
            hwnd,
            items,
            twitch_adblock,
        })
    }

    #[cfg(not(windows))]
    pub fn new(_window: &Window, _improvedtube: bool, _twitch_adblock: bool) -> Option<Self> {
        None
    }

    /// What a menu event asks for (None if it is not one of ours).
    pub fn action_for(&self, event: &MenuEvent) -> Option<MenuBarAction> {
        if event.id == *self.twitch_adblock.id() {
            return Some(MenuBarAction::TwitchAdblock(
                self.twitch_adblock.is_checked(),
            ));
        }
        self.items
            .iter()
            .find(|(id, _)| *id == event.id)
            .map(|(_, a)| *a)
    }

    /// Hide the bar for fullscreen video, show it again afterwards.
    pub fn set_visible(&self, visible: bool) {
        #[cfg(windows)]
        {
            // SAFETY: same window and thread as in `new`.
            let result = unsafe {
                if visible {
                    self.menu.show_for_hwnd(self.hwnd)
                } else {
                    self.menu.hide_for_hwnd(self.hwnd)
                }
            };
            if let Err(e) = result {
                log::warn!(target: "menu", "could not change menu bar visibility: {e}");
            }
        }
        #[cfg(not(windows))]
        let _ = visible;
    }
}

/// Put the bar's last entry (Settings) at the right edge of the window.
///
/// muda has no option for this, but Windows does: an entry flagged
/// `MFT_RIGHTJUSTIFY` (and every entry after it) is drawn right-aligned.
/// The flag stays on the menu, so hiding and showing the bar for
/// fullscreen keeps it.
#[cfg(windows)]
unsafe fn right_justify_last(hwnd: isize) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        DrawMenuBar, GetMenu, GetMenuItemCount, GetMenuItemInfoW, MENUITEMINFOW, MFT_RIGHTJUSTIFY,
        MIIM_FTYPE, SetMenuItemInfoW,
    };

    let hwnd = HWND(hwnd as *mut _);
    // SAFETY: the caller guarantees a live window with a menu, on its thread.
    unsafe {
        let hmenu = GetMenu(hwnd);
        let count = GetMenuItemCount(Some(hmenu));
        if hmenu.is_invalid() || count < 1 {
            return;
        }
        let index = (count - 1) as u32;
        let mut info = MENUITEMINFOW {
            cbSize: size_of::<MENUITEMINFOW>() as u32,
            fMask: MIIM_FTYPE,
            ..Default::default()
        };
        if GetMenuItemInfoW(hmenu, index, true, &mut info).is_err() {
            return;
        }
        info.fType |= MFT_RIGHTJUSTIFY;
        if let Err(e) = SetMenuItemInfoW(hmenu, index, true, &info) {
            log::warn!(target: "menu", "could not move Settings to the right: {e}");
            return;
        }
        let _ = DrawMenuBar(hwnd);
    }
}
