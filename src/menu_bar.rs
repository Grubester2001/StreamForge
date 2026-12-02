//! The window's menu bar:
//!
//! ```text
//! YouTube  Twitch  Kick  Rumble  Jellyfin                 Settings ▾
//!                                          ┌───────────────────────────────┐
//!                                          │ Jellyfin servers…             │
//!                                          │ ImprovedTube…                 │
//!                                          │───────────────────────────────│
//!                                          │ ✓ Block Twitch ads            │
//!                                          │ ✓ Block ads with filter lists │
//!                                          └───────────────────────────────┘
//! ```
//!
//! One entry per platform opens that site's home page. "Settings", on the
//! right, holds the Jellyfin server page, ImprovedTube's settings window
//! (when that extension is enabled) and switches that take effect
//! immediately.
//!
//! Uses `muda` (the menu crate behind tray-icon), so clicks arrive through
//! the same `MenuEvent` handler as the tray menu (see `UserEvent::Menu` in
//! main.rs). The bar is hidden while a video is fullscreen.
//!
//! On Linux the bar is a GTK menu bar at the top of the window's GTK box.
//! Its Settings menu has only "Jellyfin servers…": ImprovedTube and both ad
//! blockers need WebView2.

use crate::platform::Platform;
use tao::window::Window;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId};

/// What a menu-bar entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarAction {
    Open(Platform),
    ImprovedTubeSettings,
    /// The "Block Twitch ads" checkbox now reads `on`.
    TwitchAdblock(bool),
    /// The "Block ads with filter lists" checkbox now reads `on`.
    FilterLists(bool),
    /// Open the page for changing the Jellyfin server addresses.
    JellyfinServers,
}

/// A checkbox of the Settings menu, and the action it reports with its new
/// state. (`fn(bool) -> MenuBarAction` is a plain function pointer; an enum
/// variant that holds one value, like `MenuBarAction::TwitchAdblock`, is
/// such a function.)
type Toggle = (CheckMenuItem, fn(bool) -> MenuBarAction);

/// Which entries the bar offers, and the switches' initial states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuBarOptions {
    /// Offer ImprovedTube's settings window.
    pub improvedtube: bool,
    /// Initial state of "Block Twitch ads".
    pub twitch_adblock: bool,
    /// Initial state of "Block ads with filter lists".
    pub filter_lists: bool,
}

pub struct MenuBar {
    /// Kept alive for as long as the window shows it.
    menu: Menu,
    items: Vec<(MenuId, MenuBarAction)>,
    toggles: Vec<Toggle>,
}

impl MenuBar {
    /// Attach the bar to `window`.
    ///
    /// # Arguments
    ///
    /// * `window` - The main window.
    /// * `options` - Which entries to offer, and the switches' states.
    ///
    /// # Returns
    ///
    /// The bar, or `None` if the system refused it (logged).
    pub fn new(window: &Window, options: MenuBarOptions) -> Option<Self> {
        let bar = Self::build(options);
        if let Err(e) = attach(&bar.menu, window) {
            log::warn!(target: "menu", "could not attach the menu bar: {e}");
            return None;
        }
        Some(bar)
    }

    /// Build the menu without showing it anywhere.
    ///
    /// Entries this system cannot act on (everything that needs WebView2)
    /// are left out.
    fn build(options: MenuBarOptions) -> Self {
        use tray_icon::menu::{MenuItem, PredefinedMenuItem, Submenu};

        let menu = Menu::new();
        let mut items = Vec::new();
        for &platform in Platform::ALL {
            let item = MenuItem::new(platform.display_name(), true, None);
            items.push((item.id().clone(), MenuBarAction::Open(platform)));
            if let Err(e) = menu.append(&item) {
                log::warn!(target: "menu", "{e}");
            }
        }

        // `cfg!(windows)` is a plain `bool` constant, unlike `#[cfg(windows)]`
        // the code behind it is still compiled (and checked) everywhere.
        let improvedtube = options.improvedtube && cfg!(windows);
        // muda flips the check mark itself on click; `action_for` reads it.
        let toggles: Vec<Toggle> = if cfg!(windows) {
            vec![
                (
                    CheckMenuItem::new("Block Twitch ads", true, options.twitch_adblock, None),
                    MenuBarAction::TwitchAdblock,
                ),
                (
                    CheckMenuItem::new(
                        "Block ads with filter lists",
                        true,
                        options.filter_lists,
                        None,
                    ),
                    MenuBarAction::FilterLists,
                ),
            ]
        } else {
            Vec::new()
        };

        let settings = Submenu::new("Settings", true);
        // The "…" says it opens a page or window.
        let jellyfin = MenuItem::new("Jellyfin servers…", true, None);
        items.push((jellyfin.id().clone(), MenuBarAction::JellyfinServers));
        let _ = settings.append(&jellyfin);
        if improvedtube {
            let item = MenuItem::new("ImprovedTube…", true, None);
            items.push((item.id().clone(), MenuBarAction::ImprovedTubeSettings));
            let _ = settings.append(&item);
        }
        if !toggles.is_empty() {
            let _ = settings.append(&PredefinedMenuItem::separator());
        }
        for (item, _) in &toggles {
            let _ = settings.append(item);
        }
        // Last: on Windows `right_justify_last` moves it to the right edge.
        if let Err(e) = menu.append(&settings) {
            log::warn!(target: "menu", "{e}");
        }

        Self {
            menu,
            items,
            toggles,
        }
    }

    /// What a menu event asks for (None if it is not one of ours).
    pub fn action_for(&self, event: &MenuEvent) -> Option<MenuBarAction> {
        if let Some((item, action)) = self.toggles.iter().find(|(item, _)| event.id == *item.id()) {
            return Some(action(item.is_checked()));
        }
        self.items
            .iter()
            .find(|(id, _)| *id == event.id)
            .map(|(_, a)| *a)
    }

    /// Hide the bar for fullscreen video, show it again afterwards.
    ///
    /// # Arguments
    ///
    /// * `window` - The window the bar was attached to in [`MenuBar::new`].
    /// * `visible` - Show (`true`) or hide (`false`) the bar.
    pub fn set_visible(&self, window: &Window, visible: bool) {
        if let Err(e) = set_visible(&self.menu, window, visible) {
            log::warn!(target: "menu", "could not change menu bar visibility: {e}");
        }
    }
}

/// Show `menu` as `window`'s bar, dark to match both sites' dark themes.
#[cfg(windows)]
fn attach(menu: &Menu, window: &Window) -> tray_icon::menu::Result<()> {
    use tao::platform::windows::WindowExtWindows;
    use tray_icon::menu::MenuTheme;

    let hwnd = window.hwnd();
    // SAFETY: `hwnd` is the live main window, and we are on its UI thread.
    unsafe { menu.init_for_hwnd_with_theme(hwnd, MenuTheme::Dark)? };
    // SAFETY: as above; muda has just attached its menu to this window.
    unsafe { right_justify_last(hwnd) };
    Ok(())
}

/// Show `menu` as `window`'s bar, above the web view in the window's box.
#[cfg(target_os = "linux")]
fn attach(menu: &Menu, window: &Window) -> tray_icon::menu::Result<()> {
    // Rust only allows calling a trait's methods once the trait is imported;
    // this one adds `gtk_window` and `default_vbox` to tao's window.
    use tao::platform::unix::WindowExtUnix;
    // muda puts the bar first in the box, so it sits above the web view
    // whichever is added first.
    menu.init_for_gtk_window(window.gtk_window(), window.default_vbox())
}

/// Other systems (macOS) get no window menu bar; the tray menu switches
/// sites there.
#[cfg(not(any(windows, target_os = "linux")))]
fn attach(_menu: &Menu, _window: &Window) -> tray_icon::menu::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn set_visible(menu: &Menu, window: &Window, visible: bool) -> tray_icon::menu::Result<()> {
    use tao::platform::windows::WindowExtWindows;

    let hwnd = window.hwnd();
    // SAFETY: the same window and UI thread as in `attach`.
    unsafe {
        if visible {
            menu.show_for_hwnd(hwnd)
        } else {
            menu.hide_for_hwnd(hwnd)
        }
    }
}

#[cfg(target_os = "linux")]
fn set_visible(menu: &Menu, window: &Window, visible: bool) -> tray_icon::menu::Result<()> {
    use tao::platform::unix::WindowExtUnix;

    if visible {
        menu.show_for_gtk_window(window.gtk_window())
    } else {
        menu.hide_for_gtk_window(window.gtk_window())
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
fn set_visible(_menu: &Menu, _window: &Window, _visible: bool) -> tray_icon::menu::Result<()> {
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_ON: MenuBarOptions = MenuBarOptions {
        improvedtube: true,
        twitch_adblock: true,
        filter_lists: true,
    };

    #[test]
    fn every_platform_has_an_entry() {
        let bar = MenuBar::build(ALL_ON);

        for &platform in Platform::ALL {
            let (id, _) = bar
                .items
                .iter()
                .find(|(_, action)| *action == MenuBarAction::Open(platform))
                .expect("one entry per platform");
            let event = MenuEvent { id: id.clone() };
            assert_eq!(bar.action_for(&event), Some(MenuBarAction::Open(platform)));
        }
    }

    #[test]
    fn settings_only_where_webview2_backs_them() {
        let bar = MenuBar::build(ALL_ON);

        let has_improvedtube = bar
            .items
            .iter()
            .any(|(_, action)| *action == MenuBarAction::ImprovedTubeSettings);
        assert_eq!(has_improvedtube, cfg!(windows));
        assert_eq!(bar.toggles.len(), if cfg!(windows) { 2 } else { 0 });
    }

    #[test]
    fn jellyfin_servers_entry_is_everywhere() {
        let bar = MenuBar::build(MenuBarOptions {
            improvedtube: false,
            twitch_adblock: false,
            filter_lists: false,
        });

        assert!(
            bar.items
                .iter()
                .any(|(_, action)| *action == MenuBarAction::JellyfinServers)
        );
    }

    #[test]
    fn toggles_report_their_check_state() {
        let bar = MenuBar::build(MenuBarOptions {
            twitch_adblock: false,
            ..ALL_ON
        });

        for (item, action) in &bar.toggles {
            let event = MenuEvent {
                id: item.id().clone(),
            };
            assert_eq!(bar.action_for(&event), Some(action(item.is_checked())));
        }
    }

    #[test]
    fn foreign_events_are_ignored() {
        let bar = MenuBar::build(ALL_ON);

        let event = MenuEvent {
            id: MenuId::new("not-ours"),
        };
        assert_eq!(bar.action_for(&event), None);
    }
}
