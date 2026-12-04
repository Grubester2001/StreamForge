//! The streaming sites this app can show, and everything that differs
//! between them.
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
//! 1. Add it to [`Platform`] and [`Platform::ALL`], and fill in each `match`
//!    below.
//! 2. Write `src/platform/<site>/bridge.js` implementing the command names
//!    above and posting the same messages. Return it from
//!    [`Platform::init_scripts`].
//! 3. Add a section to [`crate::config::Config`] for its settings and
//!    resume URL, and handle it in [`crate::config::Config::last_url`] and
//!    [`crate::config::Config::set_last_url`].
//!
//! The menu bar and tray list every entry of [`Platform::ALL`] automatically.
//!
//! Because every init script checks `location.hostname` before doing
//! anything, the web view registers the scripts of **all** platforms at
//! once (see `build_webview` in main.rs). Switching platform is then just a
//! navigation; no web view rebuild is needed.

use crate::config::Config;

/// A streaming site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    YouTube,
    Twitch,
    Kick,
    Rumble,
    Pluto,
    Jellyfin,
    Pandora,
    IHeartRadio,
    Seeburg,
}

impl Platform {
    /// Every supported platform, in menu order.
    pub const ALL: &[Platform] = &[
        Platform::YouTube,
        Platform::Twitch,
        Platform::Kick,
        Platform::Rumble,
        Platform::Pluto,
        Platform::Jellyfin,
        Platform::Pandora,
        Platform::IHeartRadio,
        Platform::Seeburg,
    ];

    /// Stable id used in config.json (`"platform": "youtube"`). The music
    /// sites' ids are also their keys in platform/music/bridge.js.
    pub fn id(self) -> &'static str {
        match self {
            Platform::YouTube => "youtube",
            Platform::Twitch => "twitch",
            Platform::Kick => "kick",
            Platform::Rumble => "rumble",
            Platform::Pluto => "pluto",
            Platform::Jellyfin => "jellyfin",
            Platform::Pandora => "pandora",
            Platform::IHeartRadio => "iheartradio",
            Platform::Seeburg => "seeburg",
        }
    }

    /// Human-readable name, for menus and the tray tooltip.
    pub fn display_name(self) -> &'static str {
        match self {
            Platform::YouTube => "YouTube",
            Platform::Twitch => "Twitch",
            Platform::Kick => "Kick",
            Platform::Rumble => "Rumble",
            Platform::Pluto => "Pluto TV",
            Platform::Jellyfin => "Jellyfin",
            Platform::Pandora => "Pandora",
            Platform::IHeartRadio => "iHeartRadio",
            Platform::Seeburg => "Seeburg 1000",
        }
    }

    /// Inverse of [`Platform::id`].
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|p| p.id().eq_ignore_ascii_case(id))
    }

    /// The page shown when nothing else is requested.
    pub fn home_url(self) -> &'static str {
        match self {
            Platform::YouTube => "https://www.youtube.com/",
            Platform::Twitch => "https://www.twitch.tv/",
            Platform::Kick => "https://kick.com/",
            Platform::Rumble => "https://rumble.com/",
            // Live TV: the guide, which starts the featured channel.
            Platform::Pluto => "https://pluto.tv/us/watch/live-tv/",
            // The app's own page, which connects to the first server that
            // answers (see src/jellyfin).
            Platform::Jellyfin => crate::jellyfin::CONNECT_URL,
            Platform::Pandora => "https://www.pandora.com/",
            Platform::IHeartRadio => "https://www.iheart.com/",
            Platform::Seeburg => "https://seeburg1000.com/player/",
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
        match self {
            Platform::YouTube => Some("youtube.com"),
            // www.twitch.tv, m.twitch.tv, clips.twitch.tv, and the sign-in
            // pages id.twitch.tv / passport.twitch.tv.
            Platform::Twitch => Some("twitch.tv"),
            // kick.com, and its player and sign-in pages on the same host.
            Platform::Kick => Some("kick.com"),
            Platform::Rumble => Some("rumble.com"),
            Platform::Pluto => Some("pluto.tv"),
            Platform::Jellyfin => None,
            Platform::Pandora => Some("pandora.com"),
            Platform::IHeartRadio => Some("iheart.com"),
            Platform::Seeburg => Some("seeburg1000.com"),
        }
    }

    /// True if pages on `host` run this platform's bridge.js, so their IPC
    /// messages can be trusted. Deliberately narrow: other sites' sign-in
    /// pages and ads are excluded.
    pub fn owns_host(self, host: &str) -> bool {
        match self.domain() {
            Some(domain) => is_domain_or_subdomain(host, domain),
            None => crate::jellyfin::is_server_host(host),
        }
    }

    /// True if a top-level navigation to `host` should stay inside the app.
    /// Wider than [`Platform::owns_host`] because signing in visits other
    /// sites. Everything else opens in the default browser.
    pub fn allows_navigation(self, host: &str) -> bool {
        if self.owns_host(host) {
            return true;
        }
        match self {
            // youtu.be short links, plus Google sign-in, which hops between
            // accounts.google.com, accounts.youtube.com and sometimes a
            // country domain such as www.google.co.uk.
            Platform::YouTube => is_domain_or_subdomain(host, "youtu.be") || is_google_domain(host),
            // These sign in on their own domain (covered above).
            Platform::Twitch
            | Platform::Kick
            | Platform::Rumble
            | Platform::Pluto
            | Platform::Jellyfin
            | Platform::Pandora
            | Platform::IHeartRadio
            | Platform::Seeburg => false,
        }
    }

    /// Whether the site remembers the volume between videos and visits by
    /// itself. Those that do not get volume_memory.js. Checked in the app
    /// on 2026-12-04: Kick starts every video at 50 % and Pluto TV at its
    /// own default, with nothing stored; the others keep a volume setting
    /// of their own (Pandora and Seeburg 1000 could not be checked, and are
    /// left alone rather than risk fighting their players).
    pub fn keeps_volume(self) -> bool {
        match self {
            Platform::Kick | Platform::Pluto => false,
            Platform::YouTube
            | Platform::Twitch
            | Platform::Rumble
            | Platform::Jellyfin
            | Platform::Pandora
            | Platform::IHeartRadio
            | Platform::Seeburg => true,
        }
    }

    /// Scripts injected into every document before the page's own scripts.
    /// Each one must return early on hosts it is not meant for.
    pub fn init_scripts(self, cfg: &Config) -> Vec<String> {
        match self {
            Platform::YouTube => {
                let mut scripts = Vec::new();
                // Ad pruning goes first so it is in place before YouTube's
                // scripts parse any player data.
                if cfg.youtube().adblock {
                    scripts.push(include_str!("youtube/adblock.js").to_owned());
                }
                scripts.push(include_str!("youtube/bridge.js").to_owned());
                scripts
            }
            Platform::Twitch => vec![
                // Always registered, even when ad blocking is off at start,
                // so it can be switched on from the menu without a restart.
                crate::twitch_adblock::page_script(&cfg.twitch().adblock),
                include_str!("twitch/bridge.js").to_owned(),
            ],
            Platform::Kick => vec![include_str!("kick/bridge.js").to_owned()],
            Platform::Rumble => vec![include_str!("rumble/bridge.js").to_owned()],
            Platform::Pluto => vec![include_str!("pluto/bridge.js").to_owned()],
            Platform::Jellyfin => vec![include_str!("jellyfin/bridge.js").to_owned()],
            // One shared script, told which site's selectors to use.
            Platform::Pandora | Platform::IHeartRadio | Platform::Seeburg => {
                vec![include_str!("music/bridge.js").replacen("__SITE_ID__", self.id(), 1)]
            }
        }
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
        .filter(|p| !p.keeps_volume())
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

/// `google.com`, `*.google.com`, and country domains like `google.de`,
/// `www.google.co.uk` or `google.com.au`.
fn is_google_domain(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let Some(pos) = labels.iter().position(|l| *l == "google") else {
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
        let yt = Platform::YouTube;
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
        assert_eq!(owner_of("www.youtube.com"), Some(Platform::YouTube));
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

        for platform in [Platform::Pandora, Platform::IHeartRadio, Platform::Seeburg] {
            let scripts = platform.init_scripts(&cfg);

            assert_eq!(scripts.len(), 1);
            assert!(scripts[0].contains(&format!("SITES['{}']", platform.id())));
            assert!(!scripts[0].contains("__SITE_ID__"));
        }
        assert_eq!(owner_of("www.pandora.com"), Some(Platform::Pandora));
        assert_eq!(owner_of("www.iheart.com"), Some(Platform::IHeartRadio));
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
        assert_eq!(allowing("accounts.google.com"), Some(Platform::YouTube));
        assert_eq!(allowing("www.google.co.uk"), Some(Platform::YouTube));
        assert_eq!(allowing("google.de"), Some(Platform::YouTube));
        assert_eq!(allowing("youtu.be"), Some(Platform::YouTube));
        assert_eq!(allowing("passport.twitch.tv"), Some(Platform::Twitch));
        assert_eq!(allowing("github.com"), None);
        assert_eq!(allowing("google.evil.com"), None);
        assert_eq!(allowing("notgoogle.com"), None);
    }

    #[test]
    fn ids_round_trip() {
        for p in Platform::ALL {
            assert_eq!(Platform::from_id(p.id()), Some(*p));
        }
        assert_eq!(Platform::from_id("YouTube"), Some(Platform::YouTube));
        assert_eq!(Platform::from_id("myspace"), None);
    }
}
