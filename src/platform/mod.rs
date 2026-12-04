//! The streaming sites this app can show, and everything that differs
//! between them.
//!
//! The sites are data: src/platform/sites.toml lists each one's id, name,
//! home page, domain, sign-in domains and scripts, and build.rs turns that
//! file into the [`Platform`] enum and its table (included below). Rust
//! code only names a site where the app has a feature of its own for it
//! (YouTube's and Twitch's ad blocking, the Jellyfin pages).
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
//! there.
//!
//! Because every script checks `location.hostname` before doing anything,
//! the web view registers the scripts of **all** platforms at once (see
//! `build_webview` in main.rs). Switching platform is then just a
//! navigation; no web view rebuild is needed.

use crate::config::Config;

// The generated `Platform` enum, `Platform::ALL` and the `SITES` table.
// `include!` pastes the file's text here at compile time, as if written in
// this file; `concat!` and `env!` build its path from the build folder.
include!(concat!(env!("OUT_DIR"), "/sites.rs"));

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
    /// This site's entry in the table. `self as usize` is the variant's
    /// position, which build.rs keeps equal to the entry's.
    fn site(self) -> &'static Site {
        &SITES[self as usize]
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
        Self::ALL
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
/// sites that forget the volume, then the speed controller when
/// `options.speedController` is on.
///
/// # Arguments
///
/// * `cfg` - Decides which optional scripts are included.
///
/// # Returns
///
/// The scripts' source code.
pub fn page_scripts(cfg: &Config) -> Vec<String> {
    let mut scripts: Vec<String> = Platform::ALL
        .iter()
        .flat_map(|platform| platform.init_scripts(cfg))
        .collect();
    scripts.push(volume_memory_script());
    if cfg.options().speed_controller {
        scripts.push(include_str!("speed_controller.js").to_owned());
    }
    scripts
}

/// volume_memory.js, told the domains of the sites that forget the volume.
fn volume_memory_script() -> String {
    let hosts: Vec<&str> = Platform::ALL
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
    Platform::ALL.iter().copied().find(|p| p.owns_host(host))
}

/// The platform that may show a page on `host` in the app, if any.
pub fn allowing(host: &str) -> Option<Platform> {
    Platform::ALL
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
    fn speed_controller_follows_its_option() {
        let has_speed_controller = |cfg: &Config| {
            page_scripts(cfg)
                .iter()
                .any(|s| s.contains("__speedController"))
        };
        let off: Config = serde_json::from_str(r#"{ "options": { "speedController": false } }"#)
            .expect("valid config");

        assert!(has_speed_controller(&Config::default()));
        assert!(!has_speed_controller(&off));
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
        assert_eq!(Platform::ALL[0], Platform::Youtube);
        assert_eq!(Platform::Pluto.display_name(), "Pluto TV");
        assert_eq!(Platform::Jellyfin.home_url(), crate::jellyfin::CONNECT_URL);
        assert_eq!(Platform::Jellyfin.domain(), None);
        assert!(
            Platform::ALL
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
        for p in Platform::ALL {
            assert_eq!(Platform::from_id(p.id()), Some(*p));
        }
        assert_eq!(Platform::from_id("YouTube"), Some(Platform::Youtube));
        assert_eq!(Platform::from_id("myspace"), None);
    }
}
