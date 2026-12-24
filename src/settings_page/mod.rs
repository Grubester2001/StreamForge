//! The Settings window (Settings → Settings… in the menu bar): every
//! setting that used to be a menu switch, on one page per section, with a
//! list of the sections down the side. The Your sites (src/site_editor) and
//! Shortcuts (src/shortcut_editor) pages show the same list, so the window
//! moves between all of them.
//!
//! Like the app's other pages, the sections are answered from Rust. Each is
//! one form; its script, allowed by a per-response nonce, sends the form as
//! soon as a control changes, so a change applies at once (without the
//! script, a Save button sends it). [`page`] answers each request: it works
//! out which settings the form changed ([`Setting`]) and the app applies
//! them, through the same code the menu bar used.
//!
//! The settings are read from a copy of the config kept process-wide
//! ([`set_config`]), because the page handler has no access to the app's.
//! A save updates that copy at once, so the page it answers already shows
//! the change.

use crate::config::{Config, OverlayCorner};
use crate::extensions::Bundled;
use crate::jellyfin::{PAGES_ORIGIN, escape_html};
use crate::page_theme::PageTheme;
use crate::platform::Platform;
use crate::youtube_tweaks::{Hide, Quality, Theme, Tweaks};
use std::sync::{LazyLock, RwLock};
use url::Url;

/// The Settings window's first page.
#[cfg(windows)]
pub const PAGE_URL: &str = "http://streamforge.localhost/settings";
/// The Settings window's first page.
#[cfg(not(windows))]
pub const PAGE_URL: &str = "streamforge://localhost/settings";

/// One setting the page changed, with its new value. Each matches what a
/// menu bar switch used to report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Setting {
    /// Keep a playing site playing while another one opens.
    KeepPlaying(bool),
    /// Block ads with the filter lists.
    FilterLists(bool),
    /// Block Twitch's ads.
    TwitchAdblock(bool),
    /// A bundled extension (on Linux, its page script) on or off.
    Extension(Bundled, bool),
    /// BetterTTV on Twitch.
    BetterTtv(bool),
    /// YouTube's quality, theme and hidden parts.
    YoutubeTweaks(Tweaks),
    /// The speed controls, for every site.
    SpeedController(bool),
    /// The corner of the video the speed overlay sits in.
    SpeedOverlayCorner(OverlayCorner),
    /// The speed controls on one site.
    SiteSpeedController(Platform, bool),
    /// Whether a site is in the menu bar and the tray (at the next start).
    SiteVisible(Platform, bool),
    /// The colours of the app's own pages.
    PageTheme(PageTheme),
}

impl Setting {
    /// Write the setting into `cfg`, as the app's handler for it does
    /// (without the handler's other work, such as telling the open pages).
    ///
    /// # Arguments
    ///
    /// * `cfg` - The config to change.
    pub fn apply_to(self, cfg: &mut Config) {
        match self {
            Setting::KeepPlaying(on) => cfg.set_keep_playing_across_sites(on),
            Setting::FilterLists(on) => cfg.set_filter_lists_enabled(on),
            Setting::TwitchAdblock(on) => cfg.set_twitch_adblock_enabled(on),
            Setting::Extension(ext, on) => cfg.set_extension(ext, on),
            Setting::BetterTtv(on) => cfg.set_better_ttv(on),
            Setting::YoutubeTweaks(tweaks) => cfg.set_youtube_tweaks(tweaks),
            Setting::SpeedController(on) => cfg.set_speed_controller(on),
            Setting::SpeedOverlayCorner(corner) => cfg.set_speed_overlay_corner(corner),
            Setting::SiteSpeedController(platform, on) => {
                cfg.set_site_speed_controller(platform, on);
            }
            Setting::SiteVisible(platform, visible) => {
                cfg.set_site_visible(platform, visible);
            }
            Setting::PageTheme(theme) => cfg.set_page_theme(theme),
        }
    }
}

/// An entry of the list of sections down the side of every page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Nav {
    /// Switches for the sites' extras and ad blocking.
    General,
    /// YouTube's quality, theme and hidden parts.
    Youtube,
    /// The speed controls.
    Speed,
    /// Which sites are in the menus.
    Sites,
    /// The Add sites page (src/site_editor).
    YourSites,
    /// The Shortcuts page (src/shortcut_editor).
    Shortcuts,
    /// The page theme.
    Appearance,
}

impl Nav {
    /// Every entry, in list order.
    pub const ALL: [Nav; 7] = [
        Nav::General,
        Nav::Youtube,
        Nav::Speed,
        Nav::Sites,
        Nav::YourSites,
        Nav::Shortcuts,
        Nav::Appearance,
    ];

    /// The entry's label, also its page's heading.
    pub fn label(self) -> &'static str {
        match self {
            Nav::General => "General",
            Nav::Youtube => "YouTube",
            Nav::Speed => "Speed controls",
            Nav::Sites => "Sites",
            Nav::YourSites => "Your sites",
            Nav::Shortcuts => "Shortcuts",
            Nav::Appearance => "Appearance",
        }
    }

    /// The page's path.
    fn path(self) -> &'static str {
        match self {
            Nav::General => "/settings",
            Nav::Youtube => "/settings/youtube",
            Nav::Speed => "/settings/speed",
            Nav::Sites => "/settings/sites",
            Nav::YourSites => "/sites",
            Nav::Shortcuts => "/shortcuts",
            Nav::Appearance => "/settings/appearance",
        }
    }

    /// The section a path of this module names, as the page or its save.
    fn of_path(path: &str) -> Option<(Nav, bool)> {
        let (page, save) = match path.strip_suffix("/save") {
            Some(page) => (page, true),
            None => (path, false),
        };
        Nav::ALL
            .into_iter()
            .filter(|nav| !matches!(nav, Nav::YourSites | Nav::Shortcuts))
            .find(|nav| nav.path() == page)
            .map(|nav| (nav, save))
    }
}

/// The list of sections, with `current` marked, for the top of a page's
/// `<body>`. Carries its own styles, which lay the page out as the list
/// beside the page's `<main>`.
///
/// # Arguments
///
/// * `current` - The page it is shown on.
pub fn nav(current: Nav) -> String {
    let links: String = Nav::ALL
        .into_iter()
        .map(|nav| {
            let here = if nav == current {
                " aria-current=\"page\""
            } else {
                ""
            };
            let path = nav.path().trim_start_matches('/');
            format!("<a href=\"{PAGES_ORIGIN}{path}\"{here}>{}</a>", nav.label())
        })
        .collect();
    format!("{NAV_CSS}<nav class=\"sections\">{links}</nav>")
}

/// The list's styles (see [`nav`]).
const NAV_CSS: &str = "<style>
  body { display: flex; align-items: flex-start; }
  nav.sections { position: sticky; top: 0; flex: none; width: 11rem; min-height: 100vh;
    box-sizing: border-box; padding: 1.5rem .75rem; background: var(--card);
    border-right: 1px solid var(--card-border); }
  nav.sections a { display: block; padding: .4rem .7rem; margin: .1rem 0; border-radius: 6px;
    color: var(--muted); text-decoration: none; }
  nav.sections a:hover { background: var(--secondary); color: var(--on-secondary); }
  nav.sections a[aria-current] { background: var(--accent); color: var(--on-accent); }
  body > main { flex: 1; min-width: 0; padding: 0 1.5rem; }
</style>";

/// The copy of the config the pages are drawn from (see the module docs).
static STATE: LazyLock<RwLock<Config>> = LazyLock::new(|| RwLock::new(Config::default()));

/// A random value only the app's own page knows: a link on another site
/// cannot change settings without it.
static TOKEN: LazyLock<String> = LazyLock::new(|| crate::random::alphanumeric(32));

/// Record the settings the pages show: at startup and after the app has
/// applied a change.
///
/// # Arguments
///
/// * `cfg` - The app's config.
pub fn set_config(cfg: &Config) {
    // A poisoned lock only means another thread panicked while holding
    // it; the config is still valid, so keep using it.
    let mut state = STATE.write().unwrap_or_else(|poison| poison.into_inner());
    cfg.clone_into(&mut state);
}

/// True if `path` is one of this module's pages.
///
/// # Arguments
///
/// * `path` - The path of a request for one of the app's pages.
pub fn is_page(path: &str) -> bool {
    path == "/settings" || path.starts_with("/settings/")
}

/// What the app should do for a request to the Settings pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageAction {
    /// Show this HTML; nothing else to do.
    Show(String),
    /// Show this HTML and apply `changes`.
    Apply {
        /// The page, already showing the changes.
        html: String,
        /// What the form changed, in page order.
        changes: Vec<Setting>,
    },
    /// Show this HTML and restart the app, so the sites apply.
    Restart(String),
    /// The request lacked the page's token.
    Forbidden,
    /// No such page.
    NotFound,
}

/// Answer a request for a Settings page, using the registry.
///
/// # Arguments
///
/// * `url` - The requested URL, [`PAGE_URL`] or a page under it.
/// * `nonce` - The value the response's Content-Security-Policy allows
///   the page's script by.
///
/// # Returns
///
/// What to show and do.
pub fn page(url: &str, nonce: &str) -> PageAction {
    let Ok(url) = Url::parse(url) else {
        return PageAction::NotFound;
    };
    let page = Page {
        token: &TOKEN,
        nonce,
    };
    if url.path() == "/settings/restart" {
        return if page.has_token(&url) {
            PageAction::Restart(crate::page_theme::fill(RESTARTING))
        } else {
            PageAction::Forbidden
        };
    }
    let Some((nav, save)) = Nav::of_path(url.path().trim_end_matches('/')) else {
        return PageAction::NotFound;
    };
    if !save {
        let state = STATE.read().unwrap_or_else(|poison| poison.into_inner());
        return PageAction::Show(page.html(nav, &state));
    }
    if !page.has_token(&url) {
        return PageAction::Forbidden;
    }
    let mut state = STATE.write().unwrap_or_else(|poison| poison.into_inner());
    let changes = changes(nav, &Form(&url), &state);
    for change in &changes {
        change.apply_to(&mut state);
    }
    PageAction::Apply {
        html: page.html(nav, &state),
        changes,
    }
}

/// A submitted form's fields.
struct Form<'a>(&'a Url);

impl Form<'_> {
    /// The value of field `name`, if sent.
    fn value(&self, name: &str) -> Option<String> {
        self.0
            .query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    }

    /// Whether checkbox `name` is checked: a checked box is sent, an
    /// unchecked one is not.
    fn checked(&self, name: &str) -> bool {
        self.0.query_pairs().any(|(key, _)| key == name)
    }

    /// The entry of `all` chosen in select `name` (sent as its index), or
    /// `current` if none was.
    fn choice<T: Copy>(&self, name: &str, all: &[T], current: T) -> T {
        self.value(name)
            .and_then(|index| index.parse::<usize>().ok())
            .and_then(|index| all.get(index).copied())
            .unwrap_or(current)
    }
}

/// The settings of section `nav` that `form` sets differently from `cfg`.
fn changes(nav: Nav, form: &Form<'_>, cfg: &Config) -> Vec<Setting> {
    let mut changes = Vec::new();
    // `extend` with an `Option` adds its value if there is one.
    let push_if = |changes: &mut Vec<Setting>, now, name: &str, make: &dyn Fn(bool) -> Setting| {
        changes.extend(switched(form, now, name, make));
    };
    match nav {
        Nav::General => {
            push_if(
                &mut changes,
                cfg.options().keep_playing_across_sites,
                "keepPlaying",
                &Setting::KeepPlaying,
            );
            push_if(
                &mut changes,
                cfg.filter_lists().enabled,
                "filterLists",
                &Setting::FilterLists,
            );
            push_if(
                &mut changes,
                cfg.twitch().adblock.enabled,
                "twitchAdblock",
                &Setting::TwitchAdblock,
            );
            for ext in Bundled::ALL {
                push_if(
                    &mut changes,
                    extension_on(cfg, ext),
                    &extension_field(ext),
                    &|on| Setting::Extension(ext, on),
                );
            }
            push_if(
                &mut changes,
                cfg.twitch().better_ttv,
                "betterTtv",
                &Setting::BetterTtv,
            );
        }
        Nav::Youtube => {
            let now = cfg.youtube().tweaks;
            let mut tweaks = Tweaks {
                quality: form.choice("quality", &Quality::ALL, now.quality),
                theme: form.choice("theme", &Theme::ALL, now.theme),
                ..now
            };
            for part in Hide::ALL {
                tweaks.set_hidden(part, form.checked(&hide_field(part)));
            }
            if tweaks != now {
                changes.push(Setting::YoutubeTweaks(tweaks));
            }
        }
        Nav::Speed => {
            push_if(
                &mut changes,
                cfg.options().speed_controller,
                "speedController",
                &Setting::SpeedController,
            );
            let now = cfg.options().speed_overlay_corner;
            let corner = form.choice("corner", &OverlayCorner::ALL, now);
            if corner != now {
                changes.push(Setting::SpeedOverlayCorner(corner));
            }
            for &platform in Platform::all() {
                push_if(
                    &mut changes,
                    cfg.site_speed_controller(platform),
                    &format!("speed.{}", platform.id()),
                    &|on| Setting::SiteSpeedController(platform, on),
                );
            }
        }
        Nav::Sites => {
            let visible = cfg.visible_sites();
            for &platform in Platform::all() {
                push_if(
                    &mut changes,
                    visible.contains(&platform),
                    &format!("show.{}", platform.id()),
                    &|on| Setting::SiteVisible(platform, on),
                );
            }
        }
        Nav::Appearance => {
            let now = cfg.options().page_theme;
            let theme = form.choice("pageTheme", &PageTheme::ALL, now);
            if theme != now {
                changes.push(Setting::PageTheme(theme));
            }
        }
        // Their own modules answer these.
        Nav::YourSites | Nav::Shortcuts => {}
    }
    changes
}

/// The setting `make` builds if checkbox `name` reads otherwise than
/// `now`, the setting's value.
fn switched(
    form: &Form<'_>,
    now: bool,
    name: &str,
    make: &dyn Fn(bool) -> Setting,
) -> Option<Setting> {
    let wanted = form.checked(name);
    (wanted != now).then(|| make(wanted))
}

/// Whether bundled extension `ext` is switched on in `cfg`.
fn extension_on(cfg: &Config, ext: Bundled) -> bool {
    match ext {
        Bundled::SponsorBlock => cfg.youtube().sponsor_block,
    }
}

/// The form field of extension `ext`'s switch.
fn extension_field(ext: Bundled) -> String {
    format!("ext.{ext:?}")
}

/// The form field of the switch that hides `part`.
fn hide_field(part: Hide) -> String {
    format!("hide.{part:?}")
}

/// Shown while the app restarts (the window closes with it).
const RESTARTING: &str = "<!doctype html><html lang=\"en\" data-theme=\"{{THEME}}\">\
     <meta charset=\"utf-8\"><title>Settings</title><style>{{THEME_CSS}}\
     body { background: var(--bg); color: var(--fg); font: 15px system-ui, sans-serif;\
     display: grid; place-items: center; min-height: 90vh; }</style>\
     <body><p>Restarting StreamForge…</p></body></html>";

/// What every rendering of a page shares.
struct Page<'a> {
    token: &'a str,
    nonce: &'a str,
}

impl Page<'_> {
    /// Whether `url` carries the page's token.
    fn has_token(&self, url: &Url) -> bool {
        Form(url).value("token").as_deref() == Some(self.token)
    }

    /// Section `section`'s page, showing `cfg`.
    fn html(&self, section: Nav, cfg: &Config) -> String {
        let (intro, fields) = match section {
            Nav::General => (GENERAL_INTRO, general_fields(cfg)),
            Nav::Youtube => (YOUTUBE_INTRO, youtube_fields(cfg)),
            Nav::Speed => (SPEED_INTRO, speed_fields(cfg)),
            Nav::Sites => (SITES_INTRO, sites_fields(cfg)),
            Nav::Appearance => (APPEARANCE_INTRO, appearance_fields(cfg)),
            Nav::YourSites | Nav::Shortcuts => ("", String::new()),
        };
        let extra = if section == Nav::Sites {
            format!(
                "<form method=\"get\" action=\"{PAGES_ORIGIN}settings/restart\" class=\"restart\">\
                 <input type=\"hidden\" name=\"token\" value=\"{}\">\
                 <button type=\"submit\" class=\"secondary\">Restart now</button></form>",
                self.token
            )
        } else {
            String::new()
        };
        let path = section.path().trim_start_matches('/');
        crate::page_theme::fill(include_str!("page.html"))
            .replace("{{NAV}}", &nav(section))
            .replace("{{TITLE}}", section.label())
            .replace("{{INTRO}}", intro)
            .replace("{{SAVE_URL}}", &format!("{PAGES_ORIGIN}{path}/save"))
            .replace("{{TOKEN}}", self.token)
            .replace("{{NONCE}}", self.nonce)
            .replace("{{EXTRA}}", &extra)
            .replace("{{FIELDS}}", &fields)
    }
}

const GENERAL_INTRO: &str = "Ad blocking and the extras the app adds to the sites. Each \
                             change applies at once.";
const YOUTUBE_INTRO: &str = "How YouTube plays and looks. Changes apply at once, also to the \
                             pages already open.";
const SPEED_INTRO: &str = "Playback-speed keys (S, D, R, G, Z, X, V) and an overlay on the \
                           sites' videos. Changes apply at once.";
const SITES_INTRO: &str = "The sites in the menu bar and the tray. Changes apply at the next \
                           start.";
const APPEARANCE_INTRO: &str = "The colours of the app's own pages, such as this one.";

/// A checkbox with its label.
fn checkbox(name: &str, label: &str, checked: bool) -> String {
    let checked = if checked { " checked" } else { "" };
    format!(
        "<label class=\"check\"><input type=\"checkbox\" name=\"{name}\"{checked}> {}</label>",
        escape_html(label)
    )
}

/// A select of `options` (sent as their index), `current` selected.
fn select<T: Copy + PartialEq>(
    name: &str,
    label: &str,
    options: &[T],
    current: T,
    label_of: fn(T) -> &'static str,
) -> String {
    let options: String = options
        .iter()
        .enumerate()
        .map(|(index, &option)| {
            let selected = if option == current { " selected" } else { "" };
            format!(
                "<option value=\"{index}\"{selected}>{}</option>",
                label_of(option)
            )
        })
        .collect();
    format!("<label class=\"select\">{label}<select name=\"{name}\">{options}</select></label>")
}

/// A heading inside a section.
fn subheading(text: &str) -> String {
    format!("<h2>{text}</h2>")
}

fn general_fields(cfg: &Config) -> String {
    let mut fields = vec![
        checkbox(
            "keepPlaying",
            "Keep playing when switching sites",
            cfg.options().keep_playing_across_sites,
        ),
        checkbox(
            "filterLists",
            "Block ads with filter lists",
            cfg.filter_lists().enabled,
        ),
        checkbox(
            "twitchAdblock",
            "Block Twitch ads",
            cfg.twitch().adblock.enabled,
        ),
    ];
    fields.extend(Bundled::ALL.into_iter().map(|ext| {
        let label = format!("{} on YouTube", ext.display_name());
        checkbox(&extension_field(ext), &label, extension_on(cfg, ext))
    }));
    fields.push(checkbox(
        "betterTtv",
        "BetterTTV on Twitch",
        cfg.twitch().better_ttv,
    ));
    fields.concat()
}

fn youtube_fields(cfg: &Config) -> String {
    let tweaks = cfg.youtube().tweaks;
    let mut fields = vec![
        select(
            "quality",
            "Quality",
            &Quality::ALL,
            tweaks.quality,
            Quality::label,
        ),
        select("theme", "Theme", &Theme::ALL, tweaks.theme, Theme::label),
        subheading("Hide"),
    ];
    fields.extend(
        Hide::ALL
            .into_iter()
            .map(|part| checkbox(&hide_field(part), part.label(), tweaks.hides(part))),
    );
    fields.concat()
}

fn speed_fields(cfg: &Config) -> String {
    let mut fields = vec![
        checkbox(
            "speedController",
            "Speed controls on videos",
            cfg.options().speed_controller,
        ),
        select(
            "corner",
            "Overlay corner",
            &OverlayCorner::ALL,
            cfg.options().speed_overlay_corner,
            OverlayCorner::label,
        ),
        subheading("On these sites"),
    ];
    fields.extend(Platform::all().iter().map(|&platform| {
        checkbox(
            &format!("speed.{}", platform.id()),
            platform.display_name(),
            cfg.site_speed_controller(platform),
        )
    }));
    fields.concat()
}

fn sites_fields(cfg: &Config) -> String {
    let visible = cfg.visible_sites();
    Platform::all()
        .iter()
        .map(|&platform| {
            checkbox(
                &format!("show.{}", platform.id()),
                platform.display_name(),
                visible.contains(&platform),
            )
        })
        .collect()
}

fn appearance_fields(cfg: &Config) -> String {
    select(
        "pageTheme",
        "Page theme",
        &PageTheme::ALL,
        cfg.options().page_theme,
        PageTheme::label,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path_and_query: &str) -> Url {
        Url::parse(&format!("streamforge://localhost{path_and_query}")).expect("valid URL")
    }

    fn page() -> Page<'static> {
        Page {
            token: "t",
            nonce: "n",
        }
    }

    #[test]
    fn every_section_has_its_page_and_save_path() {
        for nav in Nav::ALL {
            let expected = !matches!(nav, Nav::YourSites | Nav::Shortcuts);
            assert_eq!(Nav::of_path(nav.path()) == Some((nav, false)), expected);
            assert_eq!(
                Nav::of_path(&format!("{}/save", nav.path())) == Some((nav, true)),
                expected
            );
        }
        assert_eq!(Nav::of_path("/settings/nope"), None);
    }

    #[test]
    fn the_general_page_shows_each_switch_with_its_state() {
        let mut cfg = Config::default();
        cfg.set_better_ttv(false);

        let html = page().html(Nav::General, &cfg);

        assert!(html.contains("name=\"keepPlaying\" checked"));
        assert!(html.contains("name=\"betterTtv\">"));
        assert!(html.contains("<script nonce=\"n\">"));
        assert!(html.contains("aria-current=\"page\">General</a>"));
        assert!(!html.contains("{{"));
    }

    #[test]
    fn unchecked_boxes_switch_settings_off_and_only_changes_are_reported() {
        let mut cfg = Config::default();
        cfg.set_better_ttv(true);
        // Everything checked but BetterTTV.
        let url = at(concat!(
            "/settings/save?token=t&keepPlaying=on&filterLists=on",
            "&twitchAdblock=on&ext.SponsorBlock=on"
        ));

        let changes = changes(Nav::General, &Form(&url), &cfg);

        assert_eq!(changes, [Setting::BetterTtv(false)]);
    }

    #[test]
    fn youtube_changes_become_one_tweaks_value() {
        let cfg = Config::default();
        let quality = Quality::ALL
            .iter()
            .position(|&q| q == Quality::Hd1080)
            .expect("listed");
        // Every part hidden but the comments.
        let hides: String = Hide::ALL
            .into_iter()
            .filter(|&part| part != Hide::Comments)
            .map(|part| format!("&{}=on", hide_field(part)))
            .collect();
        let url = at(&format!(
            "/settings/youtube/save?quality={quality}&theme=0{hides}"
        ));

        let changes = changes(Nav::Youtube, &Form(&url), &cfg);

        let [Setting::YoutubeTweaks(tweaks)] = changes.as_slice() else {
            panic!("expected one tweaks change, got {changes:?}");
        };
        assert_eq!(tweaks.quality, Quality::Hd1080);
        assert!(!tweaks.hides(Hide::Comments));
        assert!(tweaks.hides(Hide::Shorts));
    }

    #[test]
    fn a_site_can_be_switched_off_for_the_speed_controls() {
        let cfg = Config::default();
        let on: String = Platform::all()
            .iter()
            .filter(|&&platform| platform != Platform::Jellyfin)
            .map(|platform| format!("&speed.{}=on", platform.id()))
            .collect();
        let url = at(&format!(
            "/settings/speed/save?speedController=on&corner=3{on}"
        ));

        let changes = changes(Nav::Speed, &Form(&url), &cfg);

        assert_eq!(
            changes,
            [
                Setting::SpeedOverlayCorner(OverlayCorner::BottomRight),
                Setting::SiteSpeedController(Platform::Jellyfin, false)
            ]
        );
    }

    #[test]
    fn applying_a_setting_writes_it_into_the_config() {
        let mut cfg = Config::default();

        Setting::PageTheme(PageTheme::Light).apply_to(&mut cfg);
        Setting::KeepPlaying(false).apply_to(&mut cfg);

        assert_eq!(cfg.options().page_theme, PageTheme::Light);
        assert!(!cfg.options().keep_playing_across_sites);
    }

    #[test]
    fn saving_and_restarting_need_the_token() {
        assert_eq!(
            super::page("streamforge://localhost/settings/save?keepPlaying=on", "n"),
            PageAction::Forbidden
        );
        assert_eq!(
            super::page("streamforge://localhost/settings/restart", "n"),
            PageAction::Forbidden
        );
        assert_eq!(
            super::page("streamforge://localhost/settings/nope", "n"),
            PageAction::NotFound
        );
    }

    #[test]
    fn the_page_script_parses() {
        let template = include_str!("page.html");
        let script = template
            .split_once("<script nonce=\"{{NONCE}}\">")
            .and_then(|(_, rest)| rest.split_once("</script>"))
            .map(|(script, _)| script)
            .expect("the page has its script");

        crate::js_check::assert_parse(&[("settings_page/page.html", script)]);
    }
}
