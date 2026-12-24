//! The window's menu bar:
//!
//! ```text
//! YouTube  Twitch  Kick  Rumble  Pluto TV  Jellyfin       Settings ▾
//!                               ┌──────────────────────────────────────────┐
//!                               │ Mini player                              │
//!                               │ Swap panes                               │
//!                               │ Jellyfin servers…                        │
//!                               │ Add sites…                               │
//!                               │ Shortcuts…                               │
//!                               │ SponsorBlock…                            │
//!                               │──────────────────────────────────────────│
//!                               │ ✓ Keep playing when switching sites      │
//!                               │ ✓ Block Twitch ads                       │
//!                               │ ✓ Block ads with filter lists            │
//!                               │ ✓ SponsorBlock on YouTube                │
//!                               │   BetterTTV on Twitch                    │
//!                               │──────────────────────────────────────────│
//!                               │ YouTube                                ▸ │
//!                               │ Speed controls                         ▸ │
//!                               │ Sites                                  ▸ │
//!                               │ Page theme                             ▸ │
//!                               │ Restart to apply                         │
//!                               └──────────────────────────────────────────┘
//! ```
//!
//! One entry per platform opens that site's home page. "Settings", on the
//! right, holds the Jellyfin server page, the Add sites and Shortcuts
//! windows (src/site_editor, src/shortcut_editor), the bundled extensions' settings
//! windows (usable while that extension is installed), switches, YouTube's
//! tweaks (quality, theme and hidden parts; src/youtube_tweaks.rs), the
//! speed controls (on or off, and per site), and the sites to show. The
//! sites apply at the next start, hence "Restart to apply"; the other
//! switches take effect immediately.
//!
//! Uses `muda` (the menu crate behind tray-icon), so clicks arrive through
//! the same `MenuEvent` handler as the tray menu (see `UserEvent::Menu` in
//! main.rs). The bar is hidden while a video is fullscreen.
//!
//! On Linux the bar is a GTK menu bar at the top of the window's GTK box.
//! Its Settings menu leaves out the bundled extension and Twitch ad blocking
//! (they need WebView2) and BetterTTV (not yet tried with WebKitGTK).

use crate::config::OverlayCorner;
use crate::extensions::Bundled;
use crate::page_theme::PageTheme;
use crate::platform::Platform;
use crate::youtube_tweaks::{Hide, Quality, Theme, Tweaks};
use tao::window::Window;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem};

/// What a menu-bar entry asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuBarAction {
    Open(Platform),
    /// Open a bundled extension's settings window.
    ExtensionSettings(Bundled),
    /// A bundled extension's checkbox now reads `on`.
    Extension(Bundled, bool),
    /// The "BetterTTV on Twitch" checkbox now reads `on`.
    BetterTtv(bool),
    /// The "Block Twitch ads" checkbox now reads `on`.
    TwitchAdblock(bool),
    /// The "Block ads with filter lists" checkbox now reads `on`.
    FilterLists(bool),
    /// The "Keep playing when switching sites" checkbox now reads `on`.
    KeepPlaying(bool),
    /// The "Speed controls on videos" checkbox now reads `on`.
    SpeedController(bool),
    /// Open the page for changing the Jellyfin server addresses.
    JellyfinServers,
    /// Open the Add sites window (the user's own sites).
    AddSites,
    /// Open the Shortcuts window (the global shortcuts).
    Shortcuts,
    /// Switch to the mini player (the tray switches it back; the bar is
    /// hidden meanwhile).
    MiniPlayer,
    /// The "Side by side" checkbox now reads `on`.
    SideBySide(bool),
    /// Swap the two sites shown side by side.
    SwapPanes,
    /// A site's checkbox under Settings → Sites now reads `visible`.
    SiteVisible(Platform, bool),
    /// A site's checkbox under Settings → Speed controls now reads `on`.
    SiteSpeedController(Platform, bool),
    /// A corner was picked under Settings → Speed controls → Overlay corner.
    SpeedOverlayCorner(OverlayCorner),
    /// A theme was picked under Settings → Page theme.
    PageTheme(PageTheme),
    /// A checkbox under Settings → YouTube now reads `hidden`.
    YoutubeHide(Hide, bool),
    /// A quality was picked under Settings → YouTube → Quality.
    YoutubeQuality(Quality),
    /// A theme was picked under Settings → YouTube → Theme.
    YoutubeTheme(Theme),
    /// Restart the app (to apply Settings → Sites).
    Restart,
}

/// What a checkbox of the Settings menu switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    SideBySide,
    KeepPlaying,
    SpeedController,
    TwitchAdblock,
    FilterLists,
    Extension(Bundled),
    BetterTtv,
    /// Whether this site is in the menu bar and the tray.
    Site(Platform),
    /// Whether this site's videos get the speed controls.
    SiteSpeed(Platform),
    /// Whether this part of YouTube's pages is hidden.
    YoutubeHide(Hide),
}

impl Switch {
    /// The action to report once the checkbox reads `on`.
    fn action(self, on: bool) -> MenuBarAction {
        match self {
            Switch::SideBySide => MenuBarAction::SideBySide(on),
            Switch::KeepPlaying => MenuBarAction::KeepPlaying(on),
            Switch::SpeedController => MenuBarAction::SpeedController(on),
            Switch::TwitchAdblock => MenuBarAction::TwitchAdblock(on),
            Switch::FilterLists => MenuBarAction::FilterLists(on),
            Switch::Extension(ext) => MenuBarAction::Extension(ext, on),
            Switch::BetterTtv => MenuBarAction::BetterTtv(on),
            Switch::Site(platform) => MenuBarAction::SiteVisible(platform, on),
            Switch::SiteSpeed(platform) => MenuBarAction::SiteSpeedController(platform, on),
            Switch::YoutubeHide(part) => MenuBarAction::YoutubeHide(part, on),
        }
    }
}

/// A checkbox of the Settings menu, and what it switches.
type Toggle = (CheckMenuItem, Switch);

/// One of a group of entries of which exactly one is checked (Settings →
/// YouTube → Quality and Theme, Settings → Speed controls → Overlay corner,
/// Settings → Page theme).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Choice {
    Quality(Quality),
    Theme(Theme),
    Corner(OverlayCorner),
    PageTheme(PageTheme),
}

impl Choice {
    /// True if `self` and `other` belong to the same group.
    fn same_group(self, other: Choice) -> bool {
        std::mem::discriminant(&self) == std::mem::discriminant(&other)
    }

    /// The action to report when it is picked.
    fn action(self) -> MenuBarAction {
        match self {
            Choice::Quality(quality) => MenuBarAction::YoutubeQuality(quality),
            Choice::Theme(theme) => MenuBarAction::YoutubeTheme(theme),
            Choice::Corner(corner) => MenuBarAction::SpeedOverlayCorner(corner),
            Choice::PageTheme(theme) => MenuBarAction::PageTheme(theme),
        }
    }
}

/// Which entries the bar offers, and the switches' initial states.
///
/// (`'a` is a lifetime: the options borrow the list of sites, so they can be
/// built without copying it.)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuBarOptions<'a> {
    /// Initial state of "Side by side".
    pub side_by_side: bool,
    /// Initial state of "Keep playing when switching sites".
    pub keep_playing: bool,
    /// Initial state of "Speed controls on videos".
    pub speed_controller: bool,
    /// The sites whose checkbox under Settings → Speed controls starts
    /// checked.
    pub speed_controller_sites: &'a [Platform],
    /// The corner checked under Settings → Speed controls → Overlay corner.
    pub speed_overlay_corner: OverlayCorner,
    /// The theme checked under Settings → Page theme.
    pub page_theme: PageTheme,
    /// Initial state of "SponsorBlock on YouTube".
    pub sponsorblock: bool,
    /// Initial state of "BetterTTV on Twitch".
    pub betterttv: bool,
    /// Initial state of "Block Twitch ads".
    pub twitch_adblock: bool,
    /// Initial state of "Block ads with filter lists".
    pub filter_lists: bool,
    /// Initial state of Settings → YouTube.
    pub youtube: Tweaks,
    /// The sites to show, in menu order; the others are only listed, unchecked,
    /// under Settings → Sites.
    pub visible_sites: &'a [Platform],
}

pub struct MenuBar {
    /// Kept alive for as long as the window shows it.
    menu: Menu,
    items: Vec<(MenuId, MenuBarAction)>,
    toggles: Vec<Toggle>,
    /// Settings → YouTube → Quality and Theme, and the overlay corners.
    choices: Vec<(CheckMenuItem, Choice)>,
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
    /// Entries this system cannot act on (everything that needs WebView2)
    /// are left out.
    fn build(options: MenuBarOptions<'_>) -> Self {
        use tray_icon::menu::{PredefinedMenuItem, Submenu};

        let menu = Menu::new();
        let mut items = Vec::new();
        for &platform in options.visible_sites {
            let item = MenuItem::new(platform.display_name(), true, None);
            items.push((item.id().clone(), MenuBarAction::Open(platform)));
            if let Err(e) = menu.append(&item) {
                log::warn!(target: "menu", "{e}");
            }
        }

        // muda flips the check mark itself on click; `action_for` reads it.
        let mut toggles: Vec<Toggle> = vec![
            (
                CheckMenuItem::new("Side by side", true, options.side_by_side, None),
                Switch::SideBySide,
            ),
            (
                CheckMenuItem::new(
                    "Keep playing when switching sites",
                    true,
                    options.keep_playing,
                    None,
                ),
                Switch::KeepPlaying,
            ),
        ];
        // Windows asks the lists about each request, Linux has WebKit apply
        // them as a content filter (src/blocklist).
        toggles.push((
            CheckMenuItem::new(
                "Block ads with filter lists",
                true,
                options.filter_lists,
                None,
            ),
            Switch::FilterLists,
        ));
        // Windows intercepts Twitch's video requests, Linux has its video
        // worker route them to the app (src/twitch_adblock).
        toggles.push((
            CheckMenuItem::new("Block Twitch ads", true, options.twitch_adblock, None),
            Switch::TwitchAdblock,
        ));
        // An extension on Windows, a page script on Linux (src/sponsorblock.rs).
        for ext in Bundled::ALL {
            let on = match ext {
                Bundled::SponsorBlock => options.sponsorblock,
            };
            let label = format!("{} on YouTube", ext.display_name());
            toggles.push((
                CheckMenuItem::new(label, true, on, None),
                Switch::Extension(ext),
            ));
        }
        // A page script served by the app itself, on every system.
        toggles.push((
            CheckMenuItem::new("BetterTTV on Twitch", true, options.betterttv, None),
            Switch::BetterTtv,
        ));

        let settings = Submenu::new("Settings", true);
        let mini = MenuItem::new("Mini player", true, None);
        items.push((mini.id().clone(), MenuBarAction::MiniPlayer));
        let _ = settings.append(&mini);
        let swap_panes = MenuItem::new("Swap panes", options.side_by_side, None);
        items.push((swap_panes.id().clone(), MenuBarAction::SwapPanes));
        let _ = settings.append(&swap_panes);
        // The "…" says it opens a page or window.
        let jellyfin = MenuItem::new("Jellyfin servers…", true, None);
        items.push((jellyfin.id().clone(), MenuBarAction::JellyfinServers));
        let _ = settings.append(&jellyfin);
        let add_sites = MenuItem::new("Add sites…", true, None);
        items.push((add_sites.id().clone(), MenuBarAction::AddSites));
        let _ = settings.append(&add_sites);
        let shortcuts = MenuItem::new("Shortcuts…", true, None);
        items.push((shortcuts.id().clone(), MenuBarAction::Shortcuts));
        let _ = settings.append(&shortcuts);
        // `cfg!(windows)` is a plain `bool` constant: unlike `#[cfg(windows)]`
        // the code behind it is still compiled (and checked) everywhere.
        // Disabled until WebView2 reports the extension installed.
        let extension_pages: Vec<(MenuItem, Bundled)> = if cfg!(windows) {
            Bundled::ALL
                .into_iter()
                .map(|ext| {
                    let label = format!("{}…", ext.display_name());
                    (MenuItem::new(label, false, None), ext)
                })
                .collect()
        } else {
            Vec::new()
        };
        for (item, ext) in &extension_pages {
            items.push((item.id().clone(), MenuBarAction::ExtensionSettings(*ext)));
            let _ = settings.append(item);
        }
        let _ = settings.append(&PredefinedMenuItem::separator());
        for (item, _) in &toggles {
            let _ = settings.append(item);
        }
        let _ = settings.append(&PredefinedMenuItem::separator());
        let mut choices = Vec::new();
        let _ = settings.append(&youtube_submenu(
            &options.youtube,
            &mut toggles,
            &mut choices,
        ));
        let _ = settings.append(&speed_submenu(&options, &mut toggles, &mut choices));
        let _ = settings.append(&sites_submenu(options.visible_sites, &mut toggles));
        let _ = settings.append(&page_theme_submenu(options.page_theme, &mut choices));
        let restart = MenuItem::new("Restart to apply", true, None);
        items.push((restart.id().clone(), MenuBarAction::Restart));
        let _ = settings.append(&restart);
        // Last: on Windows `right_justify_last` moves it to the right edge.
        if let Err(e) = menu.append(&settings) {
            log::warn!(target: "menu", "{e}");
        }

        Self {
            menu,
            items,
            toggles,
            choices,
            extension_pages,
            swap_panes,
        }
    }

    /// What a menu event asks for (None if it is not one of ours).
    pub fn action_for(&self, event: &MenuEvent) -> Option<MenuBarAction> {
        if let Some((item, switch)) = self.toggles.iter().find(|(item, _)| event.id == *item.id()) {
            return Some(switch.action(item.is_checked()));
        }
        if let Some(&(_, picked)) = self.choices.iter().find(|(item, _)| event.id == *item.id()) {
            // muda flipped only the clicked entry; check it alone in its
            // group, as a radio button would be.
            for (item, choice) in &self.choices {
                if choice.same_group(picked) {
                    item.set_checked(*choice == picked);
                }
            }
            return Some(picked.action());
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
        if let Some((item, _)) = self
            .toggles
            .iter()
            .find(|(_, switch)| *switch == Switch::SideBySide)
        {
            item.set_checked(checked);
        }
    }

    /// Set a site's checkbox under Settings → Sites (to undo a refused
    /// click).
    ///
    /// # Arguments
    ///
    /// * `platform` - Whose checkbox.
    /// * `checked` - The state to show.
    pub fn set_site_checked(&self, platform: Platform, checked: bool) {
        if let Some((item, _)) = self
            .toggles
            .iter()
            .find(|(_, switch)| *switch == Switch::Site(platform))
        {
            item.set_checked(checked);
        }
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

/// Settings → YouTube: Quality and Theme (each a group of which one is
/// checked), then a checkbox per part of the page the tweaks can hide.
/// Everything applies at once.
///
/// # Arguments
///
/// * `tweaks` - The settings now.
/// * `toggles` - Gets the checkboxes.
/// * `choices` - Gets the Quality and Theme entries.
///
/// # Returns
///
/// The submenu, to be added to Settings.
fn youtube_submenu(
    tweaks: &Tweaks,
    toggles: &mut Vec<Toggle>,
    choices: &mut Vec<(CheckMenuItem, Choice)>,
) -> tray_icon::menu::Submenu {
    use tray_icon::menu::{PredefinedMenuItem, Submenu};

    // One submenu per group; `group` holds (label, choice, checked).
    let mut group = |title: &str, entries: Vec<(&str, Choice, bool)>| {
        let submenu = Submenu::new(title, true);
        for (label, choice, checked) in entries {
            let item = CheckMenuItem::new(label, true, checked, None);
            let _ = submenu.append(&item);
            choices.push((item, choice));
        }
        submenu
    };
    let quality = group(
        "Quality",
        Quality::ALL
            .into_iter()
            .map(|q| (q.label(), Choice::Quality(q), q == tweaks.quality))
            .collect(),
    );
    let theme = group(
        "Theme",
        Theme::ALL
            .into_iter()
            .map(|t| (t.label(), Choice::Theme(t), t == tweaks.theme))
            .collect(),
    );

    let youtube = Submenu::new("YouTube", true);
    let _ = youtube.append(&quality);
    let _ = youtube.append(&theme);
    let _ = youtube.append(&PredefinedMenuItem::separator());
    for part in Hide::ALL {
        let item = CheckMenuItem::new(part.label(), true, tweaks.hides(part), None);
        let _ = youtube.append(&item);
        toggles.push((item, Switch::YoutubeHide(part)));
    }
    youtube
}

/// Settings → Sites: a checkbox per site (checked = in the menu bar and the
/// tray). The change applies at the next start (Settings → Restart to
/// apply).
///
/// # Arguments
///
/// * `visible` - The sites shown now.
/// * `toggles` - Gets each site's checkbox.
///
/// # Returns
///
/// The submenu, to be added to Settings.
fn sites_submenu(visible: &[Platform], toggles: &mut Vec<Toggle>) -> tray_icon::menu::Submenu {
    use tray_icon::menu::Submenu;

    let sites = Submenu::new("Sites", true);
    for &platform in Platform::all() {
        let item = CheckMenuItem::new(
            platform.display_name(),
            true,
            visible.contains(&platform),
            None,
        );
        let _ = sites.append(&item);
        toggles.push((item, Switch::Site(platform)));
    }
    sites
}

/// Settings → Speed controls: the switch for all sites, the overlay's
/// corner (a group of which one is checked), then one checkbox per site.
/// All apply at once: the app hands the change to the open pages.
///
/// # Arguments
///
/// * `options` - The initial states.
/// * `toggles` - Gets the checkboxes.
/// * `choices` - Gets the corner entries.
///
/// # Returns
///
/// The submenu, to be added to Settings.
fn speed_submenu(
    options: &MenuBarOptions<'_>,
    toggles: &mut Vec<Toggle>,
    choices: &mut Vec<(CheckMenuItem, Choice)>,
) -> tray_icon::menu::Submenu {
    use tray_icon::menu::{PredefinedMenuItem, Submenu};

    let speed = Submenu::new("Speed controls", true);
    let all = CheckMenuItem::new(
        "Speed controls on videos",
        true,
        options.speed_controller,
        None,
    );
    let _ = speed.append(&all);
    toggles.push((all, Switch::SpeedController));
    let corner = Submenu::new("Overlay corner", true);
    for choice in OverlayCorner::ALL {
        let checked = choice == options.speed_overlay_corner;
        let item = CheckMenuItem::new(choice.label(), true, checked, None);
        let _ = corner.append(&item);
        choices.push((item, Choice::Corner(choice)));
    }
    let _ = speed.append(&corner);
    let _ = speed.append(&PredefinedMenuItem::separator());
    for &platform in Platform::all() {
        let item = CheckMenuItem::new(
            platform.display_name(),
            true,
            options.speed_controller_sites.contains(&platform),
            None,
        );
        let _ = speed.append(&item);
        toggles.push((item, Switch::SiteSpeed(platform)));
    }
    speed
}

/// Settings → Page theme: the colours of the app's own pages, one of which
/// is checked. Applies at once.
///
/// # Arguments
///
/// * `current` - The theme now.
/// * `choices` - Gets the entries.
///
/// # Returns
///
/// The submenu, to be added to Settings.
fn page_theme_submenu(
    current: PageTheme,
    choices: &mut Vec<(CheckMenuItem, Choice)>,
) -> tray_icon::menu::Submenu {
    let submenu = tray_icon::menu::Submenu::new("Page theme", true);
    for theme in PageTheme::ALL {
        let item = CheckMenuItem::new(theme.label(), true, theme == current, None);
        let _ = submenu.append(&item);
        choices.push((item, Choice::PageTheme(theme)));
    }
    submenu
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
        keep_playing: true,
        speed_controller: true,
        speed_controller_sites: Platform::BUILT_IN,
        speed_overlay_corner: OverlayCorner::TopLeft,
        page_theme: PageTheme::Dark,
        sponsorblock: true,
        betterttv: true,
        twitch_adblock: true,
        filter_lists: true,
        youtube: Tweaks {
            quality: Quality::Auto,
            theme: Theme::Youtube,
            hide_shorts: true,
            hide_playables: true,
            hide_ai: true,
            hide_promotions: true,
            hide_voice_search: true,
            hide_comments: true,
            hide_end_cards: true,
            hide_chat_replay: true,
            hide_ambient: true,
            hide_end_frame: true,
        },
        visible_sites: Platform::BUILT_IN,
    };

    /// The checkboxes that are not one per site or per part of YouTube.
    fn other_switches(bar: &MenuBar) -> usize {
        bar.toggles
            .iter()
            .filter(|(_, switch)| {
                !matches!(
                    switch,
                    Switch::Site(_) | Switch::SiteSpeed(_) | Switch::YoutubeHide(_)
                )
            })
            .count()
    }

    #[test]
    fn every_platform_has_an_entry() {
        let bar = MenuBar::build(ALL_ON);

        for &platform in Platform::all() {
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
    fn extension_windows_only_where_webview2_backs_them() {
        let bar = MenuBar::build(ALL_ON);

        let pages: Vec<Bundled> = bar
            .items
            .iter()
            .filter_map(|(_, action)| match action {
                MenuBarAction::ExtensionSettings(ext) => Some(*ext),
                _ => None,
            })
            .collect();
        let expected: &[Bundled] = if cfg!(windows) { &Bundled::ALL } else { &[] };
        assert_eq!(pages, expected);
        // Side by side, keep playing, the speed controls, the filter lists, Twitch ad
        // blocking, SponsorBlock and BetterTTV: the same on every system.
        assert_eq!(other_switches(&bar), 7);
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
    fn hidden_sites_get_no_entry_but_keep_their_checkbox() {
        let visible = [Platform::Youtube, Platform::Jellyfin];
        let bar = MenuBar::build(MenuBarOptions {
            visible_sites: &visible,
            ..ALL_ON
        });

        let opened: Vec<Platform> = bar
            .items
            .iter()
            .filter_map(|(_, action)| match action {
                MenuBarAction::Open(platform) => Some(*platform),
                _ => None,
            })
            .collect();
        assert_eq!(opened, visible);
        for (item, switch) in &bar.toggles {
            if let Switch::Site(platform) = switch {
                assert_eq!(item.is_checked(), visible.contains(platform));
            }
        }
        assert_eq!(
            bar.toggles.len() - other_switches(&bar),
            2 * Platform::all().len() + Hide::ALL.len()
        );
        assert!(bar.items.iter().any(|(_, a)| *a == MenuBarAction::Restart));
    }

    #[test]
    fn speed_controls_have_a_checkbox_per_site() {
        let on = [Platform::Youtube, Platform::Twitch];
        let bar = MenuBar::build(MenuBarOptions {
            speed_controller_sites: &on,
            ..ALL_ON
        });

        let (item, _) = bar
            .toggles
            .iter()
            .find(|(_, switch)| *switch == Switch::SiteSpeed(Platform::Jellyfin))
            .expect("a checkbox for Jellyfin");
        let event = MenuEvent {
            id: item.id().clone(),
        };

        assert!(!item.is_checked());
        for (item, switch) in &bar.toggles {
            if let Switch::SiteSpeed(platform) = switch {
                assert_eq!(item.is_checked(), on.contains(platform));
            }
        }
        // A click toggles the checkbox before the event arrives, so the
        // action reports the state it reads now.
        assert_eq!(
            bar.action_for(&event),
            Some(MenuBarAction::SiteSpeedController(
                Platform::Jellyfin,
                false
            ))
        );
    }

    #[test]
    fn jellyfin_servers_entry_is_everywhere() {
        let bar = MenuBar::build(MenuBarOptions {
            sponsorblock: false,
            betterttv: false,
            twitch_adblock: false,
            filter_lists: false,
            ..ALL_ON
        });

        assert!(
            bar.items
                .iter()
                .any(|(_, action)| *action == MenuBarAction::JellyfinServers)
        );
        assert!(
            bar.items
                .iter()
                .any(|(_, action)| *action == MenuBarAction::AddSites)
        );
        assert!(
            bar.items
                .iter()
                .any(|(_, action)| *action == MenuBarAction::Shortcuts)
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
        assert_eq!(
            bar.action_for(&MenuEvent {
                id: bar.swap_panes.id().clone()
            }),
            Some(MenuBarAction::SwapPanes)
        );
    }

    #[test]
    fn toggles_report_their_check_state() {
        let bar = MenuBar::build(MenuBarOptions {
            twitch_adblock: false,
            ..ALL_ON
        });

        for (item, switch) in &bar.toggles {
            let event = MenuEvent {
                id: item.id().clone(),
            };
            assert_eq!(
                bar.action_for(&event),
                Some(switch.action(item.is_checked()))
            );
        }
    }

    #[test]
    fn youtube_choices_check_one_entry_per_group() {
        let bar = MenuBar::build(ALL_ON);
        let id_of = |wanted: Choice| {
            bar.choices
                .iter()
                .find(|(_, choice)| *choice == wanted)
                .map(|(item, _)| item.id().clone())
                .expect("every choice has an entry")
        };

        let picked = bar.action_for(&MenuEvent {
            id: id_of(Choice::Quality(Quality::Hd1440)),
        });

        assert_eq!(picked, Some(MenuBarAction::YoutubeQuality(Quality::Hd1440)));
        let checked: Vec<Choice> = bar
            .choices
            .iter()
            .filter(|(item, _)| item.is_checked())
            .map(|(_, choice)| *choice)
            .collect();
        assert_eq!(
            checked,
            [
                Choice::Quality(Quality::Hd1440),
                Choice::Theme(Theme::Youtube),
                Choice::Corner(OverlayCorner::TopLeft),
                Choice::PageTheme(PageTheme::Dark)
            ]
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
