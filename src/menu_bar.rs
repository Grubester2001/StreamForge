//! The window's menu bar: one entry per platform ("YouTube  Twitch"), which
//! opens that site's home page, plus "ImprovedTube" (its settings window)
//! when that extension is enabled.
//!
//! Uses `muda` (the menu crate behind tray-icon), so clicks arrive through
//! the same `MenuEvent` handler as the tray menu (see `UserEvent::Menu` in
//! main.rs). The bar is hidden while a video is fullscreen.
//!
//! Windows only for now: on other systems `MenuBar::new` returns `None` and
//! the tray menu is the way to switch.

use crate::platform::Platform;
use tao::window::Window;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem};

/// What a menu-bar entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarAction {
    Open(Platform),
    ImprovedTubeSettings,
}

pub struct MenuBar {
    /// Kept alive for as long as the window shows it.
    #[cfg_attr(not(windows), allow(dead_code))]
    menu: Menu,
    #[cfg_attr(not(windows), allow(dead_code))]
    hwnd: isize,
    items: Vec<(MenuId, MenuBarAction)>,
}

impl MenuBar {
    #[cfg(windows)]
    pub fn new(window: &Window, improvedtube: bool) -> Option<Self> {
        use tao::platform::windows::WindowExtWindows;
        use tray_icon::menu::MenuTheme;

        let mut entries: Vec<(&str, MenuBarAction)> =
            Platform::ALL.iter().map(|&p| (p.display_name(), MenuBarAction::Open(p))).collect();
        if improvedtube {
            entries.push(("ImprovedTube", MenuBarAction::ImprovedTubeSettings));
        }

        let menu = Menu::new();
        let mut items = Vec::new();
        for (label, action) in entries {
            let item = MenuItem::new(label, true, None);
            items.push((item.id().clone(), action));
            if let Err(e) = menu.append(&item) {
                eprintln!("[menu] {e}");
            }
        }
        let hwnd = window.hwnd();
        // Dark, to match both sites' dark themes.
        // SAFETY: `hwnd` is the live main window, and we are on its UI thread.
        if let Err(e) = unsafe { menu.init_for_hwnd_with_theme(hwnd, MenuTheme::Dark) } {
            eprintln!("[menu] could not attach the menu bar: {e}");
            return None;
        }
        Some(Self { menu, hwnd, items })
    }

    #[cfg(not(windows))]
    pub fn new(_window: &Window, _improvedtube: bool) -> Option<Self> {
        None
    }

    /// What a menu event asks for (None if it is not one of ours).
    pub fn action_for(&self, event: &MenuEvent) -> Option<MenuBarAction> {
        self.items.iter().find(|(id, _)| *id == event.id).map(|(_, a)| *a)
    }

    /// Hide the bar for fullscreen video, show it again afterwards.
    pub fn set_visible(&self, visible: bool) {
        #[cfg(windows)]
        {
            // SAFETY: same window and thread as in `new`.
            let result = unsafe {
                if visible { self.menu.show_for_hwnd(self.hwnd) } else { self.menu.hide_for_hwnd(self.hwnd) }
            };
            if let Err(e) = result {
                eprintln!("[menu] could not change menu bar visibility: {e}");
            }
        }
        #[cfg(not(windows))]
        let _ = visible;
    }
}
