//! The streaming sites this app can show, and everything that differs
//! between them.
//!
//! The sites are data: src/platform/sites.toml lists each one's id, name,
//! home page, domain, sign-in domains and scripts, and build.rs turns that
//! file into a [`Platform`] constant per site and their table (included
//! below). Rust code only names a site where the app has a feature of its
//! own for it (YouTube's and Twitch's ad blocking, the Jellyfin pages).
//!
//! The user can add sites in config.json ([`CustomSite`]): [`register`]
//! adds them to the table at startup, with a bridge that works from the
//! page's media elements (generic/bridge.js).
//!
//! The rest of the app never talks to a site directly; it goes through two
//! platform-neutral contracts:
//!
//! * **Rust → page:** `PlayerCommand` (src/player.rs) becomes
//!   `window.__appBridge.run("<command>", ...args)`. Each platform's
//!   `bridge.js` implements the same command names (`play`, `pause`,
//!   `togglePlay`, `next`, `previous`, `seekBy`, `setVolume`, `toggleMute`).
//!   A command that makes no sense on a site (e.g. `seekBy` on a live
//!   stream) is simply a no-op there.
//! * **Page → Rust:** every `bridge.js` posts the same JSON messages,
//!   `BridgeMessage` (src/bridge.rs) (`ready`, `media-changed`,
//!   `play-state`, `fullscreen`).
//!
//! ## Adding another site
//! 1. Write `src/platform/<site>/bridge.js` implementing the command names
//!    above and posting the same messages, returning early on other hosts.
//! 2. Add a `[[site]]` entry to src/platform/sites.toml.
//!
//! The menu bar, the tray and the config (its `sites` map) pick it up from
//! there, through [`Platform::all`].
//!
//! Because every script checks `location.hostname` before doing anything,
//! the web view registers the scripts of **all** platforms at once (see
//! `build_webview` in main.rs). Switching platform is then just a
//! navigation; no web view rebuild is needed.

use crate::config::Config;
use std::sync::{LazyLock, PoisonError, RwLock};

/// A site the app shows: one of [`Platform::BUILT_IN`] (named like
/// `Platform::Youtube`) or one the user added ([`CustomSite`]).
///
/// Its position in the site table, so it is a small `Copy` value that
/// compares like an enum, and a built-in site's constant works in a
/// `match` pattern.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Platform(u16);

// The generated constants, `Platform::BUILT_IN` and the `BUILT_IN_SITES`
// table. `include!` pastes the file's text here at compile time, as if
// written in this file; `concat!` and `env!` build its path from the
// build folder.
include!(concat!(env!("OUT_DIR"), "/sites.rs"));

impl std::fmt::Debug for Platform {
    /// The site's id, as an enum variant would show its name.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

/// The site table.
///
/// It only grows: a site the user removes or changes keeps its entry, so a
/// [`Platform`] handed out earlier (held by an open view, say) still names
/// it. [`Registry::all`] lists the sites in use.
struct Registry {
    /// Indexed by [`Platform`]: the built-in sites, then every site the
    /// user has had while the app runs.
    sites: Vec<&'static Site>,
    /// The sites in use, in menu order.
    all: Vec<Platform>,
}

impl Registry {
    /// The built-in sites alone.
    fn built_in() -> Self {
        Self {
            sites: BUILT_IN_SITES.iter().collect(),
            all: (0..BUILT_IN_SITES.len()).map(platform_at).collect(),
        }
    }

    /// This table with `custom` as the user's sites. A site exactly as an
    /// entry already has it keeps that entry; the others get new entries.
    ///
    /// # Returns
    ///
    /// The new table, and the sites that got a new entry.
    fn refill(&self, custom: &[&CustomSite]) -> (Self, Vec<Platform>) {
        let mut sites = self.sites.clone();
        let mut all: Vec<Platform> = Vec::with_capacity(BUILT_IN_SITES.len() + custom.len());
        all.extend((0..BUILT_IN_SITES.len()).map(platform_at));
        let mut added = Vec::new();
        for &site in custom {
            let existing = self.sites[BUILT_IN_SITES.len()..]
                .iter()
                .position(|entry| entry.is(site))
                .map(|index| platform_at(BUILT_IN_SITES.len() + index));
            let platform = existing.unwrap_or_else(|| {
                sites.push(leak_site(site));
                let platform = platform_at(sites.len() - 1);
                added.push(platform);
                platform
            });
            all.push(platform);
        }
        (Self { sites, all }, added)
    }
}

/// The [`Platform`] at `index` of the table.
fn platform_at(index: usize) -> Platform {
    Platform(u16::try_from(index).expect("fewer than 65536 sites"))
}

/// The table now. Each refill ([`register`]) puts a new one here; the old
/// ones are kept (leaked, like the sites' strings), so a `&'static`
/// borrow of one stays valid. They are small (two lists of pointers), and
/// a new one is made only when the user changes their sites.
static REGISTRY: LazyLock<RwLock<&'static Registry>> =
    LazyLock::new(|| RwLock::new(Box::leak(Box::new(Registry::built_in()))));

fn registry() -> &'static Registry {
    // A poisoned lock only means a thread panicked while holding it; the
    // reference inside is still valid.
    *REGISTRY.read().unwrap_or_else(PoisonError::into_inner)
}

/// A site the user added: an entry of config.json's `sites` with `name`,
/// `home` and `domain` (see [`crate::config::Config::custom_sites`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomSite {
    /// The entry's key: lowercase letters, digits, `-` and `.` (so a
    /// domain such as `ppv.st` works as one).
    pub id: String,
    /// Shown in the menus and the tray tooltip.
    pub name: String,
    /// The page shown when nothing else is asked for.
    pub home: String,
    /// The site's registrable domain (`example.com`): pages on it and its
    /// subdomains run the bridge and stay in the app.
    pub domain: String,
    /// Other domains that may show pages in the app, for signing in.
    pub sign_in: Vec<String>,
}

/// Why a [`CustomSite`] was left out.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CustomSiteError {
    /// The id has characters other than lowercase letters, digits, `-` and
    /// `.`.
    #[error("site \"{0}\": the id must be lowercase letters, digits, '-' and '.'")]
    BadId(String),
    /// The id is a built-in site's.
    #[error("site \"{0}\" is built in; give the new site another id")]
    BuiltIn(String),
    /// `domain` (or a `signIn` entry) is not a domain name.
    #[error("site \"{id}\": \"{domain}\" is not a domain name like example.com")]
    BadDomain { id: String, domain: String },
    /// `domain` is, contains or is under a built-in site's domain, whose
    /// pages that site already answers for.
    #[error("site \"{id}\": {domain} belongs to {site}, which is built in")]
    TakenDomain {
        id: String,
        domain: String,
        site: &'static str,
    },
    /// `home` is not an http(s) address on the site's domain.
    #[error("site \"{id}\": home \"{home}\" must be an http(s) address on {domain}")]
    BadHome {
        id: String,
        home: String,
        domain: String,
    },
}

/// What [`register`] did.
#[derive(Debug, Default, PartialEq)]
pub struct Registration {
    /// The sites that are new to the table (or changed), whose scripts the
    /// open views do not have yet.
    pub added: Vec<Platform>,
    /// Why each site that was left out was.
    pub errors: Vec<CustomSiteError>,
}

/// Make `custom` the user's sites in the site table, after the built-in
/// ones: at startup, and whenever the user changes them. A site no longer
/// listed leaves [`Platform::all`] at once.
///
/// # Arguments
///
/// * `custom` - The sites from config.json.
///
/// # Returns
///
/// The sites added, and why each one left out was.
pub fn register(custom: &[CustomSite]) -> Registration {
    let mut errors = Vec::new();
    let valid: Vec<&CustomSite> = custom
        .iter()
        .filter(|site| validate(site).map_err(|e| errors.push(e)).is_ok())
        .collect();
    // Held while refilling, so two refills cannot lose each other's sites.
    let mut table = REGISTRY.write().unwrap_or_else(PoisonError::into_inner);
    let (next, added) = table.refill(&valid);
    *table = Box::leak(Box::new(next));
    Registration { added, errors }
}

/// Whether `id` is, or was while the app runs, a site the user added.
///
/// # Arguments
///
/// * `id` - A site id, e.g. a key of config.json's `sites`.
pub fn was_custom(id: &str) -> bool {
    registry().sites[BUILT_IN_SITES.len()..]
        .iter()
        .any(|site| site.id.eq_ignore_ascii_case(id))
}

/// Check `site` as [`register`] does before it joins the table (also used
/// by the Add sites window, to refuse a site before it is saved).
///
/// # Arguments
///
/// * `site` - The site to check.
///
/// # Errors
///
/// The first [`CustomSiteError`] that applies.
pub fn validate(site: &CustomSite) -> Result<(), CustomSiteError> {
    let id = &site.id;
    if id.is_empty()
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return Err(CustomSiteError::BadId(id.clone()));
    }
    // The built-in table itself: asking a `Platform` would fill the
    // registry before this call sets it.
    if BUILT_IN_SITES.iter().any(|site| site.id == id) {
        return Err(CustomSiteError::BuiltIn(id.clone()));
    }
    if let Some(domain) = std::iter::once(&site.domain)
        .chain(&site.sign_in)
        .find(|domain| !is_domain_name(domain))
    {
        return Err(CustomSiteError::BadDomain {
            id: id.clone(),
            domain: domain.clone(),
        });
    }
    // Pages belong to the first site that owns their host, so a built-in
    // site's domain (or one around it, or under it) would never be this one's.
    if let Some(taken) = BUILT_IN_SITES.iter().find(|built_in| match built_in.place {
        Place::Web { domain, .. } => {
            is_domain_or_subdomain(&site.domain, domain)
                || is_domain_or_subdomain(domain, &site.domain)
        }
        Place::Jellyfin => false,
    }) {
        return Err(CustomSiteError::TakenDomain {
            id: id.clone(),
            domain: site.domain.clone(),
            site: taken.name,
        });
    }
    let home_ok = url::Url::parse(&site.home).is_ok_and(|home| {
        matches!(home.scheme(), "http" | "https")
            && home
                .host_str()
                .is_some_and(|host| is_domain_or_subdomain(host, &site.domain))
    });
    if !home_ok {
        return Err(CustomSiteError::BadHome {
            id: id.clone(),
            home: site.home.clone(),
            domain: site.domain.clone(),
        });
    }
    Ok(())
}

/// The built-in sites' ids, in menu order, read without filling the site
/// table: the config uses them before [`register`] adds the user's sites.
pub fn built_in_ids() -> impl Iterator<Item = &'static str> {
    BUILT_IN_SITES.iter().map(|site| site.id)
}

/// A lowercase domain name with at least two labels of letters, digits
/// and `-` (`example.com`, `tv.example.co.uk`).
fn is_domain_name(domain: &str) -> bool {
    let labels: Vec<&str> = domain.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

/// `site` as a table entry that lives as long as the app.
///
/// The table holds `&'static` data, as the built-in entries are compiled
/// in. A user's site is made when it joins the table and kept until the
/// app quits, so its strings are deliberately leaked (handed to the
/// program for good) rather than freed.
fn leak_site(site: &CustomSite) -> &'static Site {
    // `String::leak` turns an owned string into a `&'static str`.
    let leak = |text: &str| -> &'static str { text.to_owned().leak() };
    let json = |text: &str| serde_json::to_string(text).expect("a string serialises");
    let bridge = include_str!("generic/bridge.js")
        .replacen("__SITE_DOMAIN__", &json(&site.domain), 1)
        .replacen("__SITE_NAME__", &json(&site.name), 1);
    let entry = Site {
        id: leak(&site.id),
        name: leak(&site.name),
        place: Place::Web {
            home: leak(&site.home),
            domain: leak(&site.domain),
        },
        sign_in: site
            .sign_in
            .iter()
            .map(|domain| leak(domain))
            .collect::<Vec<_>>()
            .leak(),
        forgets_volume: false,
        scripts: vec![Script::Always(bridge.leak())].leak(),
    };
    Box::leak(Box::new(entry))
}

/// One site's entry in the generated table.
#[derive(Debug)]
struct Site {
    id: &'static str,
    name: &'static str,
    place: Place,
    /// Other domains whose pages may show in the app (signing in).
    sign_in: &'static [&'static str],
    /// The site does not keep the volume itself (see volume_memory.js).
    forgets_volume: bool,
    scripts: &'static [Script],
}

impl Site {
    /// Whether this entry is `custom`, exactly as the user gave it.
    fn is(&self, custom: &CustomSite) -> bool {
        let same_place = match self.place {
            Place::Web { home, domain } => home == custom.home && domain == custom.domain,
            Place::Jellyfin => false,
        };
        self.id == custom.id
            && self.name == custom.name
            && same_place
            && self.sign_in.iter().eq(custom.sign_in.iter())
    }
}

/// Where a site lives.
#[derive(Debug)]
enum Place {
    /// A website: its home page and registrable domain.
    Web {
        home: &'static str,
        domain: &'static str,
    },
    /// The user's own Jellyfin server, at the addresses entered on the
    /// app's setup page (src/jellyfin).
    Jellyfin,
}

/// One of a site's page scripts.
#[derive(Debug)]
enum Script {
    /// Always run (the source).
    Always(&'static str),
    /// Run while a setting is on (the setting, the source).
    When(Setting, &'static str),
    /// A script the app writes from the config.
    Builtin(Builtin),
}

/// Settings a script can depend on (`when` in sites.toml).
#[derive(Debug, Clone, Copy)]
enum Setting {
    /// `youtube.adblock`.
    YoutubeAdblock,
}

impl Setting {
    /// Whether the setting is on in `cfg`.
    fn is_on(self, cfg: &Config) -> bool {
        match self {
            Setting::YoutubeAdblock => cfg.youtube().adblock,
        }
    }
}

/// Scripts the app writes (`builtin` in sites.toml).
#[derive(Debug, Clone, Copy)]
enum Builtin {
    /// The Twitch ad blocker's page side, with the configured options.
    TwitchAdblock,
    /// YouTube's tweaks, with the configured settings.
    YoutubeTweaks,
    /// SponsorBlock's page script, where it runs instead of the extension.
    Sponsorblock,
}

impl Builtin {
    /// The script's source for `cfg`, or `None` where it does not run.
    fn source(self, cfg: &Config) -> Option<String> {
        match self {
            Builtin::TwitchAdblock => {
                Some(crate::twitch_adblock::page_script(&cfg.twitch().adblock))
            }
            Builtin::YoutubeTweaks => {
                Some(crate::youtube_tweaks::page_script(&cfg.youtube().tweaks))
            }
            Builtin::Sponsorblock => crate::sponsorblock::RUNS_AS_SCRIPT
                .then(|| crate::sponsorblock::page_script(cfg.youtube().sponsor_block)),
        }
    }
}

impl Platform {
    /// Every site, in menu order: the built-in ones, then the user's.
    pub fn all() -> &'static [Platform] {
        &registry().all
    }

    /// This site's entry in the table.
    fn site(self) -> &'static Site {
        registry().sites[usize::from(self.0)]
    }

    /// Whether the user added this site (see [`CustomSite`]).
    pub fn is_custom(self) -> bool {
        usize::from(self.0) >= Platform::BUILT_IN.len()
    }

    /// Stable id used in config.json (`"site": "youtube"`, the `sites`
    /// map). The music sites' ids are also their keys in
    /// platform/music/bridge.js.
    pub fn id(self) -> &'static str {
        self.site().id
    }

    /// Human-readable name, for menus and the tray tooltip.
    pub fn display_name(self) -> &'static str {
        self.site().name
    }

    /// Inverse of [`Platform::id`], ignoring case.
    ///
    /// # Arguments
    ///
    /// * `id` - A site id, e.g. from config.json.
    ///
    /// # Returns
    ///
    /// The site, or `None` if this build does not know it.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all()
            .iter()
            .copied()
            .find(|p| p.id().eq_ignore_ascii_case(id))
    }

    /// The page shown when nothing else is requested.
    pub fn home_url(self) -> &'static str {
        match self.site().place {
            Place::Web { home, .. } => home,
            // The app's own page, which connects to the first server that
            // answers (see src/jellyfin).
            Place::Jellyfin => crate::jellyfin::CONNECT_URL,
        }
    }

    /// The site's registrable domain; every host it owns is this domain or
    /// one of its subdomains (see [`Platform::owns_host`]).
    ///
    /// # Returns
    ///
    /// The domain, or `None` for Jellyfin, which lives at whichever
    /// addresses the user entered (see [`crate::jellyfin`]).
    pub fn domain(self) -> Option<&'static str> {
        match self.site().place {
            Place::Web { domain, .. } => Some(domain),
            Place::Jellyfin => None,
        }
    }

    /// True if pages on `host` run this platform's bridge.js, so their IPC
    /// messages can be trusted. Deliberately narrow: other sites' sign-in
    /// pages and ads are excluded.
    ///
    /// # Arguments
    ///
    /// * `host` - A page's host name.
    pub fn owns_host(self, host: &str) -> bool {
        match self.site().place {
            Place::Web { domain, .. } => is_domain_or_subdomain(host, domain),
            Place::Jellyfin => crate::jellyfin::is_server_host(host),
        }
    }

    /// True if a top-level navigation to `host` should stay inside the app.
    /// Wider than [`Platform::owns_host`] because signing in may visit other
    /// sites (`sign_in` in sites.toml). Everything else opens in the default
    /// browser.
    ///
    /// # Arguments
    ///
    /// * `host` - The link's host name.
    pub fn allows_navigation(self, host: &str) -> bool {
        self.owns_host(host)
            || self.site().sign_in.iter().any(|&domain| {
                // `strip_suffix` returns `Some(rest)` when the text ends
                // with the suffix, like Python's `removesuffix` but telling
                // you whether it matched.
                match domain.strip_suffix(".*") {
                    Some(name) => is_country_domain(host, name),
                    None => is_domain_or_subdomain(host, domain),
                }
            })
    }

    /// Scripts injected into every document before the page's own scripts.
    /// Each one returns early on hosts it is not meant for.
    ///
    /// # Arguments
    ///
    /// * `cfg` - Decides the scripts that depend on a setting.
    pub fn init_scripts(self, cfg: &Config) -> Vec<String> {
        self.site()
            .scripts
            .iter()
            .filter_map(|script| match *script {
                Script::Always(source) => Some(source.to_owned()),
                Script::When(setting, source) => setting.is_on(cfg).then(|| source.to_owned()),
                Script::Builtin(builtin) => builtin.source(cfg),
            })
            .collect()
    }
}

/// Every script a site web view runs on each page, in order: the scripts
/// of all platforms (each returns early on hosts that are not its own, so
/// switching site needs no web view rebuild), the volume memory for the
/// sites that forget the volume, the click report (for side by side),
/// then the speed controller (idle where it is switched off).
///
/// # Arguments
///
/// * `cfg` - Decides which optional scripts are included.
///
/// # Returns
///
/// The scripts' source code.
pub fn page_scripts(cfg: &Config) -> Vec<String> {
    let mut scripts: Vec<String> = Platform::all()
        .iter()
        .flat_map(|platform| platform.init_scripts(cfg))
        .collect();
    scripts.push(volume_memory_script());
    scripts.push(include_str!("clicks.js").to_owned());
    scripts.push(speed_controller_script(cfg));
    scripts
}

/// speed_controller.js, with the settings in `cfg`.
fn speed_controller_script(cfg: &Config) -> String {
    include_str!("speed_controller.js").replacen("__SETTINGS__", &speed_settings(cfg), 1)
}

/// JavaScript that hands the speed settings in `cfg` to an open page,
/// which shows or hides the speed controls at once (a no-op on a page
/// without the speed controller).
///
/// # Arguments
///
/// * `cfg` - The settings now.
pub fn speed_controller_apply_js(cfg: &Config) -> String {
    format!(
        "window.__appSpeedController?.apply({});",
        speed_settings(cfg)
    )
}

/// The speed controller's settings as a JavaScript object literal: whether
/// it is on, the overlay's corner, and the hosts of the sites it is switched off for (each
/// site's domain, or for Jellyfin, which has none, its servers' hosts).
fn speed_settings(cfg: &Config) -> String {
    // `Cow` holds the built-in domains borrowed and the server hosts owned,
    // so only the latter allocate.
    let mut off_hosts: Vec<std::borrow::Cow<'static, str>> = Vec::new();
    for &platform in Platform::all() {
        if cfg.site_speed_controller(platform) {
            continue;
        }
        match platform.domain() {
            Some(domain) => off_hosts.push(domain.into()),
            None => off_hosts.extend(
                crate::jellyfin::servers()
                    .iter()
                    .filter_map(|server| server.host_str().map(|host| host.to_owned().into())),
            ),
        }
    }
    // JSON is also a valid JavaScript object literal.
    let options = cfg.options();
    serde_json::json!({
        "on": options.speed_controller,
        "corner": options.speed_overlay_corner,
        "offHosts": off_hosts,
    })
    .to_string()
}

/// volume_memory.js, told the domains of the sites that forget the volume.
fn volume_memory_script() -> String {
    let hosts: Vec<&str> = Platform::all()
        .iter()
        .filter(|p| p.site().forgets_volume)
        .filter_map(|p| p.domain())
        .collect();
    // A JSON array of strings is also a valid JavaScript array literal.
    let hosts = serde_json::to_string(&hosts).expect("a list of strings serialises");
    include_str!("volume_memory.js").replacen("__HOSTS__", &hosts, 1)
}

/// The platform whose bridge runs on `host`, if any.
pub fn owner_of(host: &str) -> Option<Platform> {
    Platform::all().iter().copied().find(|p| p.owns_host(host))
}

/// The platform that may show a page on `host` in the app, if any.
pub fn allowing(host: &str) -> Option<Platform> {
    Platform::all()
        .iter()
        .copied()
        .find(|p| p.allows_navigation(host))
}

/// `host` is `domain` itself or ends in `.domain` (so `evil-youtube.com`
/// does not match `youtube.com`).
fn is_domain_or_subdomain(host: &str, domain: &str) -> bool {
    let host = host.to_ascii_lowercase();
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
}

/// `name` under a top-level or country domain, with any subdomains:
/// for `google`, `google.com`, `accounts.google.com`, `google.de`,
/// `www.google.co.uk` or `google.com.au`.
fn is_country_domain(host: &str, name: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let Some(pos) = labels.iter().position(|l| *l == name) else {
        return false;
    };
    match &labels[pos + 1..] {
        [tld] => tld.chars().all(|c| c.is_ascii_alphabetic()),
        [second, tld] => matches!(*second, "co" | "com") && tld.len() == 2,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_hosts() {
        let yt = Platform::Youtube;
        assert!(yt.owns_host("www.youtube.com"));
        assert!(yt.owns_host("m.youtube.com"));
        assert!(yt.owns_host("youtube.com"));
        assert!(!yt.owns_host("evil-youtube.com"));
        assert!(!yt.owns_host("youtube.com.evil.net"));
        assert!(!yt.owns_host("accounts.google.com"));
    }

    #[test]
    fn twitch_hosts() {
        let tw = Platform::Twitch;
        assert!(tw.owns_host("www.twitch.tv"));
        assert!(tw.owns_host("clips.twitch.tv"));
        assert!(tw.owns_host("id.twitch.tv"));
        assert!(!tw.owns_host("nottwitch.tv"));
        assert!(!tw.owns_host("www.youtube.com"));
        assert_eq!(owner_of("www.twitch.tv"), Some(Platform::Twitch));
        assert_eq!(owner_of("www.youtube.com"), Some(Platform::Youtube));
    }

    #[test]
    fn kick_hosts() {
        let kick = Platform::Kick;
        assert!(kick.owns_host("kick.com"));
        assert!(kick.owns_host("www.kick.com"));
        assert!(!kick.owns_host("notkick.com"));
        assert!(!kick.owns_host("kick.com.evil.net"));
        assert_eq!(owner_of("kick.com"), Some(Platform::Kick));
        assert_eq!(allowing("kick.com"), Some(Platform::Kick));
    }

    #[test]
    fn rumble_hosts() {
        let rumble = Platform::Rumble;
        assert!(rumble.owns_host("rumble.com"));
        assert!(rumble.owns_host("auth.rumble.com"));
        assert!(!rumble.owns_host("notrumble.com"));
        assert!(!rumble.owns_host("rumble.com.evil.net"));
        assert_eq!(owner_of("rumble.com"), Some(Platform::Rumble));
    }

    #[test]
    fn pluto_hosts() {
        let pluto = Platform::Pluto;

        assert!(pluto.owns_host("pluto.tv"));
        assert!(pluto.owns_host("www.pluto.tv"));
        assert!(!pluto.owns_host("notpluto.tv"));
        assert!(!pluto.owns_host("pluto.tv.evil.net"));
        assert_eq!(owner_of("pluto.tv"), Some(Platform::Pluto));
        assert_eq!(allowing("pluto.tv"), Some(Platform::Pluto));
    }

    #[test]
    fn music_sites_share_one_script_with_their_own_key() {
        let cfg = Config::default();

        for platform in [Platform::Pandora, Platform::Iheartradio, Platform::Seeburg] {
            let scripts = platform.init_scripts(&cfg);

            assert_eq!(scripts.len(), 1);
            assert!(scripts[0].contains(&format!("SITES['{}']", platform.id())));
            assert!(!scripts[0].contains("__SITE_ID__"));
        }
        assert_eq!(owner_of("www.pandora.com"), Some(Platform::Pandora));
        assert_eq!(owner_of("www.iheart.com"), Some(Platform::Iheartradio));
    }

    #[test]
    fn speed_controller_runs_everywhere_and_follows_its_option() {
        let off: Config = serde_json::from_str(r#"{ "options": { "speedController": false } }"#)
            .expect("valid config");

        let script = speed_controller_script(&off);

        assert!(
            script.contains(r#"let settings = {"corner":"top-left","offHosts":[],"on":false};"#)
        );
        assert!(
            page_scripts(&off)
                .iter()
                .any(|s| s.contains("__speedController"))
        );
        assert_eq!(
            speed_controller_apply_js(&off),
            r#"window.__appSpeedController?.apply({"corner":"top-left","offHosts":[],"on":false});"#
        );
    }

    #[test]
    fn every_page_script_parses() {
        // The defaults switch every optional script on. SponsorBlock's
        // script is only in the list where it replaces the extension, and
        // the generic bridge only for sites the user added.
        let mut scripts = page_scripts(&Config::default());
        scripts.push(crate::sponsorblock::page_script(true));
        let added = leak_site(&custom("tv", "https://tv.example.com/", "example.com"));
        scripts.extend(added.scripts.iter().filter_map(|script| match *script {
            Script::Always(source) => Some(source.to_owned()),
            Script::When(..) | Script::Builtin(_) => None,
        }));
        // Each script names itself in its first line.
        let named: Vec<(&str, &str)> = scripts
            .iter()
            .map(|source| (source.lines().next().unwrap_or_default(), source.as_str()))
            .collect();

        crate::js_check::assert_parse(&named);
    }

    #[test]
    fn speed_controller_skips_the_sites_it_is_off_for() {
        let mut cfg = Config::default();
        cfg.set_site_speed_controller(Platform::Kick, false);

        let none_off = speed_controller_script(&Config::default());
        let kick_off = speed_controller_script(&cfg);

        assert!(none_off.contains(r#""offHosts":[],"on":true}"#));
        assert!(kick_off.contains(r#""offHosts":["kick.com"],"on":true}"#));
        assert!(!kick_off.contains("__SETTINGS__"));
    }

    #[test]
    fn speed_controller_is_told_the_overlay_corner() {
        let mut cfg = Config::default();
        cfg.set_speed_overlay_corner(crate::config::OverlayCorner::BottomRight);

        assert!(speed_controller_script(&cfg).contains(r#"{"corner":"bottom-right","#));
        assert!(speed_controller_apply_js(&cfg).contains(r#"{"corner":"bottom-right","#));
    }

    #[test]
    fn volume_memory_runs_only_where_the_site_forgets() {
        let script = volume_memory_script();

        assert!(script.contains(r#"const HOSTS = ["kick.com","pluto.tv"];"#));
        assert!(!script.contains("__HOSTS__"));
        assert_eq!(
            page_scripts(&Config::default())
                .iter()
                .filter(|s| s.contains("__volumeMemory"))
                .count(),
            1
        );
    }

    #[test]
    fn sign_in_stays_in_app() {
        assert_eq!(allowing("accounts.google.com"), Some(Platform::Youtube));
        assert_eq!(allowing("www.google.co.uk"), Some(Platform::Youtube));
        assert_eq!(allowing("google.de"), Some(Platform::Youtube));
        assert_eq!(allowing("youtu.be"), Some(Platform::Youtube));
        assert_eq!(allowing("passport.twitch.tv"), Some(Platform::Twitch));
        assert_eq!(allowing("github.com"), None);
        assert_eq!(allowing("google.evil.com"), None);
        assert_eq!(allowing("notgoogle.com"), None);
    }

    #[test]
    fn the_table_follows_sites_toml() {
        assert_eq!(Platform::BUILT_IN[0], Platform::Youtube);
        assert_eq!(
            &Platform::all()[..Platform::BUILT_IN.len()],
            Platform::BUILT_IN
        );
        assert!(!Platform::Seeburg.is_custom());
        assert_eq!(Platform::Pluto.display_name(), "Pluto TV");
        assert_eq!(Platform::Jellyfin.home_url(), crate::jellyfin::CONNECT_URL);
        assert_eq!(Platform::Jellyfin.domain(), None);
        assert!(
            Platform::all()
                .iter()
                .all(|p| !p.init_scripts(&Config::default()).is_empty())
        );
    }

    #[test]
    fn a_script_behind_a_setting_follows_it() {
        let off: Config =
            serde_json::from_str(r#"{ "youtube": { "adblock": false } }"#).expect("valid config");

        let on_scripts = Platform::Youtube.init_scripts(&Config::default());
        let off_scripts = Platform::Youtube.init_scripts(&off);

        // Ad pruning, tweaks, (Linux: SponsorBlock,) bridge.
        let expected = if crate::sponsorblock::RUNS_AS_SCRIPT {
            4
        } else {
            3
        };
        assert_eq!(
            (on_scripts.len(), off_scripts.len()),
            (expected, expected - 1)
        );
        assert_eq!(on_scripts.last(), off_scripts.last());
    }

    #[test]
    fn ids_round_trip() {
        for p in Platform::all() {
            assert_eq!(Platform::from_id(p.id()), Some(*p));
        }
        assert_eq!(Platform::from_id("YouTube"), Some(Platform::Youtube));
        assert_eq!(Platform::from_id("myspace"), None);
    }

    #[test]
    fn a_refill_keeps_unchanged_sites_and_adds_changed_ones() {
        let kept = custom("kept", "https://kept.example.com/", "example.com");
        let before = custom("edited", "https://a.example.org/", "example.org");
        let (first, added) = Registry::built_in().refill(&[&kept, &before]);
        assert_eq!(added.len(), 2);
        let after = CustomSite {
            name: "Renamed".to_owned(),
            ..before.clone()
        };

        let (second, added) = first.refill(&[&kept, &after]);

        // The kept site has the same Platform; the edited one a new entry,
        // while the old entry still answers for the Platform held before.
        assert_eq!(
            second.all[..first.all.len() - 1],
            first.all[..first.all.len() - 1]
        );
        assert_eq!(added, [platform_at(first.sites.len())]);
        assert_eq!(second.all.last(), added.first());
        assert_eq!(second.sites.len(), first.sites.len() + 1);
        assert_eq!(second.sites[first.sites.len()].name, "Renamed");
        assert_eq!(second.sites[first.sites.len() - 1].name, before.name);
    }

    #[test]
    fn a_removed_site_leaves_the_list_but_keeps_its_entry() {
        let site = custom("gone", "https://gone.example.com/", "example.com");
        let (first, _) = Registry::built_in().refill(&[&site]);

        let (second, added) = first.refill(&[]);

        assert!(added.is_empty());
        assert_eq!(second.all.len(), Platform::BUILT_IN.len());
        assert_eq!(second.sites.len(), first.sites.len());
        // Adding it back as it was reuses its entry.
        let (third, added) = second.refill(&[&site]);
        assert!(added.is_empty());
        assert_eq!(third.all, first.all);
    }

    fn custom(id: &str, home: &str, domain: &str) -> CustomSite {
        CustomSite {
            id: id.to_owned(),
            name: "Odd \"Name\"".to_owned(),
            home: home.to_owned(),
            domain: domain.to_owned(),
            sign_in: vec!["auth.example.net".to_owned()],
        }
    }

    #[test]
    fn a_custom_site_is_checked_before_it_is_added() {
        let good = custom("my-tv", "https://watch.example.com/live", "example.com");
        let dotted = custom("ppv.st", "https://ppv.st/", "ppv.st");
        let bad_id = custom("My TV", "https://example.com/", "example.com");
        let built_in = custom("kick", "https://example.com/", "example.com");
        let bad_domain = custom("tv", "https://example.com/", "example");
        let off_site = custom("tv", "https://evil.com/", "example.com");
        let not_http = custom("tv", "file:///C:/x.html", "example.com");
        let under_youtube = custom("yt", "https://m.youtube.com/", "m.youtube.com");

        assert_eq!(validate(&good), Ok(()));
        assert_eq!(validate(&dotted), Ok(()));
        assert!(matches!(
            validate(&under_youtube),
            Err(CustomSiteError::TakenDomain {
                site: "YouTube",
                ..
            })
        ));
        assert!(matches!(validate(&bad_id), Err(CustomSiteError::BadId(_))));
        assert!(matches!(
            validate(&built_in),
            Err(CustomSiteError::BuiltIn(_))
        ));
        assert!(matches!(
            validate(&bad_domain),
            Err(CustomSiteError::BadDomain { .. })
        ));
        assert!(matches!(
            validate(&off_site),
            Err(CustomSiteError::BadHome { .. })
        ));
        assert!(matches!(
            validate(&not_http),
            Err(CustomSiteError::BadHome { .. })
        ));
    }

    #[test]
    fn domain_names_are_lowercase_labels() {
        assert!(is_domain_name("example.com"));
        assert!(is_domain_name("tv.example.co.uk"));
        assert!(is_domain_name("my-site.io"));
        assert!(!is_domain_name("localhost"));
        assert!(!is_domain_name("Example.com"));
        assert!(!is_domain_name("example..com"));
        assert!(!is_domain_name("-bad.com"));
        assert!(!is_domain_name("ex ample.com"));
    }

    #[test]
    fn custom_sites_follow_the_built_in_ones() {
        let site = custom("my-tv", "https://example.com/", "example.com");

        let (table, added) = Registry::built_in().refill(&[&site]);

        assert_eq!(added, [platform_at(Platform::BUILT_IN.len())]);
        assert_eq!(table.all.len(), Platform::BUILT_IN.len() + 1);
        let added = table.sites[Platform::BUILT_IN.len()];
        assert_eq!(added.id, "my-tv");
        assert_eq!(added.sign_in, ["auth.example.net"]);
        assert!(matches!(
            added.place,
            Place::Web {
                domain: "example.com",
                ..
            }
        ));
    }

    #[test]
    fn a_custom_site_runs_the_generic_bridge_with_its_details() {
        let site = leak_site(&custom("my-tv", "https://example.com/", "example.com"));

        let [Script::Always(bridge)] = site.scripts else {
            panic!("one script expected");
        };

        assert!(bridge.contains(r#"const DOMAIN = "example.com";"#));
        assert!(bridge.contains(r#"const NAME = "Odd \"Name\"";"#));
        assert!(!bridge.contains("__SITE_"));
    }
}
