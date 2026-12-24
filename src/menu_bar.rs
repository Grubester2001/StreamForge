//! The window's menu bar:
//!
//! ```text
//! YouTube  Twitch  Kick  Rumble  Pluto TV  Jellyfin       Settings ▾
//!                                            ┌─────────────────────┐
//!                                            │ Mini player         │
//!                                            │ ✓ Side by side      │
//!                                            │ Swap panes          │
//!                                            │─────────────────────│
//!                                            │ Settings…           │
//!                                            │ Jellyfin servers…   │
//!                                            │ SponsorBlock…       │
//!                                            └─────────────────────┘
//! ```
//!
//! One entry per platform opens that site's home page. "Settings", on the
//! right, holds the quick switches (the mini player, side by side), the
//! Settings window (every other setting, src/settings_page), the Jellyfin
//! server page, and the bundled extensions' settings windows (Windows only,
//! usable while that extension is installed). The site entries follow the
//! user's changes at once ([`MenuBar::set_sites`]).
//!
//! Uses `muda` (the menu crate behind tray-icon), so clicks arrive through
//! the same `MenuEvent` handler as the tray menu (see `UserEvent::Menu` in
//! main.rs). The bar is hidden while a video is fullscreen.
//!
//! On Linux the bar is a GTK menu bar at the top of the window's GTK box.

use crate::extensions::Bundled;
use crate::platform::Platform;
use tao::window::Window;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem};

/// What a menu-bar entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarAction {
    /// Open this site's home page.
    Open(Platform),
    /// Open a bundled extension's settings window.
    ExtensionSettings(Bundled),
    /// Open the Settings window.
    Settings,
    /// Open the page for changing the Jellyfin server addresses.
    JellyfinServers,
    /// Switch to the mini player (the tray switches it back; the bar is
    /// hidden meanwhile).
    MiniPlayer,
    /// The "Side by side" checkbox now reads `on`.
    SideBySide(bool),
    /// Swap the two sites shown side by side.
    SwapPanes,
}

/// Which entries the bar offers, and the switches' initial states.
///
/// (`'a` is a lifetime: the options borrow the list of sites, so they can be
/// built without copying it.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuBarOptions<'a> {
    /// Initial state of "Side by side".
    pub side_by_side: bool,
    /// The sites to show, in menu order.
    pub visible_sites: &'a [Platform],
}

pub struct MenuBar {
    /// Kept alive for as long as the window shows it.
    menu: Menu,
    /// One entry per site, at the start of the bar.
    sites: Vec<(MenuItem, Platform)>,
    items: Vec<(MenuId, MenuBarAction)>,
    /// "Side by side".
    side_by_side: CheckMenuItem,
    /// The bundled extensions' settings entries, usable only while that
    /// extension is installed (see [`MenuBar::set_installed`]).
    extension_pages: Vec<(MenuItem, Bundled)>,
    /// "Swap panes", usable only side by side.
    swap_panes: MenuItem,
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
    pub fn new(window: &Window, options: MenuBarOptions<'_>) -> Option<Self> {
        let bar = Self::build(options);
        if let Err(e) = attach(&bar.menu, window) {
            log::warn!(target: "menu", "could not attach the menu bar: {e}");
            return None;
        }
        Some(bar)
    }

    /// Build the menu without showing it anywhere.
    ///
    /// Entries this system cannot act on (the extensions' windows need
    /// WebView2) are left out.
    fn build(options: MenuBarOptions<'_>) -> Self {
        use tray_icon::menu::{PredefinedMenuItem, Submenu};

        let menu = Menu::new();
        let mut items = Vec::new();

        let settings = Submenu::new("Settings", true);
        // Adds an entry reporting `action` to the submenu.
        let mut entry = |label: &str, enabled: bool, action: MenuBarAction| {
            let item = MenuItem::new(label, enabled, None);
            items.push((item.id().clone(), action));
            let _ = settings.append(&item);
            item
        };
        entry("Mini player", true, MenuBarAction::MiniPlayer);
        // muda flips the check mark itself on click; `action_for` reads it.
        let side_by_side = CheckMenuItem::new("Side by side", true, options.side_by_side, None);
        let _ = settings.append(&side_by_side);
        let swap_panes = entry("Swap panes", options.side_by_side, MenuBarAction::SwapPanes);
        let _ = settings.append(&PredefinedMenuItem::separator());
        // The "…" says it opens a page or window.
        entry("Settings…", true, MenuBarAction::Settings);
        entry("Jellyfin servers…", true, MenuBarAction::JellyfinServers);
        // `cfg!(windows)` is a plain `bool` constant: unlike `#[cfg(windows)]`
        // the code behind it is still compiled (and checked) everywhere.
        // Disabled until WebView2 reports the extension installed.
        let extension_pages: Vec<(MenuItem, Bundled)> = if cfg!(windows) {
            Bundled::ALL
                .into_iter()
                .map(|ext| {
                    let label = format!("{}…", ext.display_name());
                    let item = entry(&label, false, MenuBarAction::ExtensionSettings(ext));
                    (item, ext)
                })
                .collect()
        } else {
            Vec::new()
        };
        // Last: on Windows `right_justify_last` moves it to the right edge.
        if let Err(e) = menu.append(&settings) {
            log::warn!(target: "menu", "{e}");
        }

        let sites = site_entries(&menu, 0, options.visible_sites, site_label, &[]);

        Self {
            menu,
            sites,
            items,
            side_by_side,
            extension_pages,
            swap_panes,
        }
    }

    /// What a menu event asks for (None if it is not one of ours).
    pub fn action_for(&self, event: &MenuEvent) -> Option<MenuBarAction> {
        if event.id == *self.side_by_side.id() {
            return Some(MenuBarAction::SideBySide(self.side_by_side.is_checked()));
        }
        if let Some((_, platform)) = self.sites.iter().find(|(item, _)| event.id == *item.id()) {
            return Some(MenuBarAction::Open(*platform));
        }
        self.items
            .iter()
            .find(|(id, _)| *id == event.id)
            .map(|(_, a)| *a)
    }

    /// Set the "Side by side" checkbox (after a shortcut switched it, or
    /// when it could not be switched on), and make "Swap panes" usable
    /// only while it is checked.
    ///
    /// # Arguments
    ///
    /// * `checked` - The state to show.
    pub fn set_side_by_side_checked(&self, checked: bool) {
        self.swap_panes.set_enabled(checked);
        self.side_by_side.set_checked(checked);
    }

    /// Show an entry for each of `sites` (after the user changed which
    /// sites there are, or which show), in place of the current ones.
    ///
    /// # Arguments
    ///
    /// * `sites` - The sites to show, in menu order.
    pub fn set_sites(&mut self, sites: &[Platform]) {
        self.sites = site_entries(&self.menu, 0, sites, site_label, &self.sites);
    }

    /// Make the settings entries of exactly the `installed` extensions
    /// usable.
    ///
    /// # Arguments
    ///
    /// * `installed` - The extensions WebView2 has installed and enabled.
    pub fn set_installed(&self, installed: &[Bundled]) {
        for (item, ext) in &self.extension_pages {
            item.set_enabled(installed.contains(ext));
        }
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

/// A site's entry in the bar: its name.
fn site_label(platform: Platform) -> String {
    platform.display_name().to_owned()
}

/// Put an entry for each of `sites` into `menu` from position `at` on,
/// in place of the entries in `old` (which are taken out). Shared by the
/// menu bar and the tray, whose site entries follow the user's changes.
///
/// # Arguments
///
/// * `menu` - The menu to change.
/// * `at` - Where the first site's entry goes.
/// * `sites` - The sites, in menu order.
/// * `label` - Each entry's text.
/// * `old` - The entries to replace (none when building the menu).
///
/// # Returns
///
/// The new entries, each with its site.
pub fn site_entries(
    menu: &Menu,
    at: usize,
    sites: &[Platform],
    label: fn(Platform) -> String,
    old: &[(MenuItem, Platform)],
) -> Vec<(MenuItem, Platform)> {
    for (item, _) in old {
        if let Err(e) = menu.remove(item) {
            log::warn!(target: "menu", "{e}");
        }
    }
    sites
        .iter()
        .enumerate()
        .map(|(offset, &platform)| {
            let item = MenuItem::new(label(platform), true, None);
            if let Err(e) = menu.insert(&item, at + offset) {
                log::warn!(target: "menu", "{e}");
            }
            (item, platform)
        })
        .collect()
}

/// Show `menu` as `window`'s bar, dark to match both sites' dark themes.
#[cfg(windows)]
fn attach(menu: &Menu, window: &Window) -> tray_icon::menu::Result<()> {
    use tao::platform::windows::WindowExtWindows;
    use tray_icon::menu::MenuTheme;

    let hwnd = window.hwnd();
    // Before the menu is attached, so its first layout is already roomy.
    // Logical pixels scaled to the monitor, like the rest of the window.
    let scale = window.scale_factor();
    let padding = roomy::Padding {
        width: (ITEM_PADDING_WIDTH * scale).round() as u16,
        height: (ITEM_PADDING_HEIGHT * scale).round() as u16,
    };
    // SAFETY: `hwnd` is the live main window, and we are on its UI thread.
    unsafe { roomy::install(hwnd, padding) };
    // SAFETY: as above.
    unsafe { menu.init_for_hwnd_with_theme(hwnd, MenuTheme::Dark)? };
    // SAFETY: as above; muda has just attached its menu to this window.
    unsafe { right_justify_last(hwnd) };
    Ok(())
}

/// Extra width of each menu-bar entry, in logical pixels, so the entries
/// are easier to hit than Windows' tight default.
#[cfg(windows)]
const ITEM_PADDING_WIDTH: f64 = 18.0;
/// Extra height of the menu bar, in logical pixels.
#[cfg(windows)]
const ITEM_PADDING_HEIGHT: f64 = 10.0;

/// A roomier menu bar on Windows.
///
/// Windows sizes menu-bar entries itself; the only hook is the undocumented
/// `WM_UAHMEASUREMENUITEM` message, which it sends to the window for each
/// entry of a themed menu bar, and which the window may answer with a bigger
/// size (the technique of the "win32 custom menubar aero theme" samples).
/// muda's dark theme draws each entry's text centred in whatever rectangle
/// results, so the entries simply get more room around their text.
#[cfg(windows)]
mod roomy {
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};

    /// Undocumented (uxtheme.dll), stable since Windows Vista.
    const WM_UAHMEASUREMENUITEM: u32 = 0x0094;
    /// Our subclass's id on the window ("SFMB"); muda uses its own.
    const SUBCLASS_ID: usize = 0x5346_4D42;

    /// How much to add to each entry, in physical pixels.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Padding {
        pub width: u16,
        pub height: u16,
    }

    impl Padding {
        /// Both values in one `usize`, the subclass's reference data.
        fn pack(self) -> usize {
            (usize::from(self.width) << 16) | usize::from(self.height)
        }

        fn unpack(data: usize) -> Self {
            // `as u16` keeps the low 16 bits: exactly what `pack` stored.
            Self {
                width: (data >> 16) as u16,
                height: data as u16,
            }
        }
    }

    /// The start of the message's `UAHMEASUREMENUITEM` structure: a Win32
    /// `MEASUREITEMSTRUCT` (the rest of the structure is not needed).
    /// `#[repr(C)]` lays the fields out exactly as C does.
    #[repr(C)]
    struct MeasureItem {
        ctl_type: u32,
        ctl_id: u32,
        item_id: u32,
        item_width: u32,
        item_height: u32,
        item_data: usize,
    }

    /// Add `padding` to every menu-bar entry of `hwnd` from now on.
    ///
    /// # Safety
    ///
    /// `hwnd` must be a live window owned by the calling (UI) thread.
    pub unsafe fn install(hwnd: isize, padding: Padding) {
        let hwnd = HWND(hwnd as *mut _);
        // SAFETY: the caller guarantees a live window on this thread, and
        // `measure` matches the SUBCLASSPROC signature.
        let ok = unsafe { SetWindowSubclass(hwnd, Some(measure), SUBCLASS_ID, padding.pack()) };
        if !ok.as_bool() {
            log::warn!(target: "menu", "could not enlarge the menu bar");
        }
    }

    /// The subclass procedure: Windows (and muda) measure the entry first,
    /// then the padding is added to their answer.
    unsafe extern "system" fn measure(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        data: usize,
    ) -> LRESULT {
        // SAFETY: forwarding the message unchanged to the next procedure.
        let result = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
        if msg == WM_UAHMEASUREMENUITEM && lparam.0 != 0 {
            let padding = Padding::unpack(data);
            let item = lparam.0 as *mut MeasureItem;
            // SAFETY: for this message `lparam` points to a
            // UAHMEASUREMENUITEM, which starts with a MEASUREITEMSTRUCT that
            // Windows reads back after the call returns.
            unsafe {
                (*item).item_width += u32::from(padding.width);
                (*item).item_height += u32::from(padding.height);
            }
        }
        result
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn padding_survives_the_reference_data() {
            let padding = Padding {
                width: 27,
                height: 15,
            };

            assert_eq!(Padding::unpack(padding.pack()), padding);
        }
    }
}

/// Show `menu` as `window`'s bar, above the web view in the window's box.
#[cfg(target_os = "linux")]
fn attach(menu: &Menu, window: &Window) -> tray_icon::menu::Result<()> {
    // Rust only allows calling a trait's methods once the trait is imported;
    // this one adds `gtk_window` and `default_vbox` to tao's window.
    use tao::platform::unix::WindowExtUnix;
    roomy_gtk_menu_bar();
    // muda puts the bar first in the box, so it sits above the web view
    // whichever is added first.
    menu.init_for_gtk_window(window.gtk_window(), window.default_vbox())
}

/// Give the GTK menu bar's entries more room, like on Windows, with a CSS
/// rule for the app's whole screen (the app has only this one menu bar).
#[cfg(target_os = "linux")]
fn roomy_gtk_menu_bar() {
    // `prelude::*` brings in the traits that add GTK's methods
    // (`load_from_data`, ...), the usual way GTK's Rust bindings are used.
    use gtk::prelude::*;

    const CSS: &[u8] = b"menubar > menuitem { padding: 6px 12px; }";
    let provider = gtk::CssProvider::new();
    if let Err(e) = provider.load_from_data(CSS) {
        log::warn!(target: "menu", "could not style the menu bar: {e}");
        return;
    }
    if let Some(screen) = gtk::gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(
            &screen,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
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

    const ALL_ON: MenuBarOptions<'static> = MenuBarOptions {
        side_by_side: true,
        visible_sites: Platform::BUILT_IN,
    };

    /// The sites the bar has an entry for, in order.
    fn sites(bar: &MenuBar) -> Vec<Platform> {
        bar.sites.iter().map(|(_, platform)| *platform).collect()
    }

    /// The event a click on the entry reporting `action` sends.
    fn click(bar: &MenuBar, action: MenuBarAction) -> MenuEvent {
        let (id, _) = bar
            .items
            .iter()
            .find(|(_, a)| *a == action)
            .expect("an entry for the action");
        MenuEvent { id: id.clone() }
    }

    #[test]
    fn every_platform_has_an_entry() {
        let bar = MenuBar::build(ALL_ON);

        assert_eq!(sites(&bar), Platform::BUILT_IN);
        for (item, platform) in &bar.sites {
            let event = MenuEvent {
                id: item.id().clone(),
            };
            assert_eq!(bar.action_for(&event), Some(MenuBarAction::Open(*platform)));
        }
    }

    #[test]
    fn hidden_sites_get_no_entry() {
        let visible = [Platform::Youtube, Platform::Jellyfin];
        let bar = MenuBar::build(MenuBarOptions {
            visible_sites: &visible,
            ..ALL_ON
        });

        assert_eq!(sites(&bar), visible);
    }

    #[test]
    fn the_site_entries_can_be_replaced() {
        let mut bar = MenuBar::build(ALL_ON);
        let old = bar.sites[0].0.id().clone();

        bar.set_sites(&[Platform::Twitch, Platform::Youtube]);

        assert_eq!(sites(&bar), [Platform::Twitch, Platform::Youtube]);
        assert_eq!(bar.action_for(&MenuEvent { id: old }), None);
        // The sites, then Settings.
        assert_eq!(bar.menu.items().len(), 3);
    }

    #[test]
    fn settings_holds_the_windows_and_restart() {
        let bar = MenuBar::build(ALL_ON);

        for action in [
            MenuBarAction::Settings,
            MenuBarAction::JellyfinServers,
            MenuBarAction::MiniPlayer,
        ] {
            assert_eq!(bar.action_for(&click(&bar, action)), Some(action));
        }
    }

    #[test]
    fn extension_windows_only_where_webview2_backs_them() {
        let bar = MenuBar::build(ALL_ON);

        let pages: Vec<Bundled> = bar.extension_pages.iter().map(|(_, ext)| *ext).collect();
        let expected: &[Bundled] = if cfg!(windows) { &Bundled::ALL } else { &[] };
        assert_eq!(pages, expected);
    }

    #[test]
    fn extension_settings_follow_what_is_installed() {
        let bar = MenuBar::build(ALL_ON);

        bar.set_installed(&[Bundled::SponsorBlock]);

        for (item, ext) in &bar.extension_pages {
            assert_eq!(item.is_enabled(), *ext == Bundled::SponsorBlock);
        }
    }

    #[test]
    fn side_by_side_reports_its_check_state() {
        let bar = MenuBar::build(MenuBarOptions {
            side_by_side: false,
            ..ALL_ON
        });
        let event = MenuEvent {
            id: bar.side_by_side.id().clone(),
        };

        assert_eq!(
            bar.action_for(&event),
            Some(MenuBarAction::SideBySide(false))
        );
    }

    #[test]
    fn swap_panes_is_usable_only_side_by_side() {
        let bar = MenuBar::build(MenuBarOptions {
            side_by_side: false,
            ..ALL_ON
        });
        assert!(!bar.swap_panes.is_enabled());

        bar.set_side_by_side_checked(true);

        assert!(bar.swap_panes.is_enabled());
        assert!(bar.side_by_side.is_checked());
        assert_eq!(
            bar.action_for(&click(&bar, MenuBarAction::SwapPanes)),
            Some(MenuBarAction::SwapPanes)
        );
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
