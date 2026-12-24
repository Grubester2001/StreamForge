//! The Shortcuts page of the Settings window (src/settings_page): the
//! global shortcuts, set by pressing the keys instead of editing
//! config.json.
//!
//! Like the Your sites page (src/site_editor), this is one of the app's
//! own pages, answered from Rust: [`PAGE_URL`] lists every action with its
//! key, and Save sends them back as a plain form request, guarded by a
//! token. The page's one script, allowed by a nonce the app gives each
//! response, turns a key press into the key's name; without it the names
//! can still be typed. [`page`] answers each request.
//!
//! The app saves the keys ([`PageAction::Save`]), registers them at once
//! and reports the ones it could not take ([`set_keys`]). The saved page
//! reloads a moment later to show those, since registering happens after
//! the page is answered.
//!
//! The keys are kept in a process-wide registry because the page handler,
//! created with the web views, has no access to the app's config.

use crate::jellyfin::{PAGES_ORIGIN, escape_html};
use crate::platform::Platform;
use crate::settings_page::{Nav, nav};
use global_hotkey::hotkey::{HotKey, Modifiers};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{LazyLock, RwLock};
use url::Url;

/// The Shortcuts page.
#[cfg(windows)]
pub const PAGE_URL: &str = "http://streamforge.localhost/shortcuts";
/// The Shortcuts page.
#[cfg(not(windows))]
pub const PAGE_URL: &str = "streamforge://localhost/shortcuts";

/// The actions other than switching to a site: each one's name in
/// `shortcuts.keys` and its label on the page. Every site's id is an
/// action too (see [`is_action`]).
pub const APP_ACTIONS: [(&str, &str); 11] = [
    ("playPause", "Play / pause"),
    ("next", "Next"),
    ("previous", "Previous"),
    ("seekForward", "Forward 10 seconds"),
    ("seekBackward", "Back 10 seconds"),
    ("mute", "Mute"),
    ("miniPlayer", "Mini player"),
    ("sideBySide", "Side by side"),
    ("swapPanes", "Side by side: swap the sites"),
    ("otherPane", "Side by side: switch to the other site"),
    ("showWindow", "Show the window"),
];

/// The keys saved, and the actions whose key could not be registered.
struct State {
    keys: BTreeMap<String, String>,
    unregistered: Vec<String>,
}

/// The registry (see the module docs). A `RwLock` lets readers in at once.
static STATE: RwLock<State> = RwLock::new(State {
    keys: BTreeMap::new(),
    unregistered: Vec::new(),
});

/// A random value only the app's own page knows: a link on another site
/// cannot change the shortcuts without it.
static TOKEN: LazyLock<String> = LazyLock::new(|| crate::random::alphanumeric(32));

/// Record the keys in use, at startup and after each save.
///
/// # Arguments
///
/// * `keys` - config.json's `shortcuts.keys`.
/// * `unregistered` - The names of the actions whose key the app could
///   not register (another app holds it, or there is no X11 session).
pub fn set_keys(keys: &BTreeMap<String, String>, unregistered: &[String]) {
    // A poisoned lock only means another thread panicked while holding
    // it; the data is still valid, so keep using it.
    let mut state = STATE.write().unwrap_or_else(|poison| poison.into_inner());
    keys.clone_into(&mut state.keys);
    unregistered.clone_into(&mut state.unregistered);
}

/// True if `name` is an action the page lists: one of [`APP_ACTIONS`] or a
/// site's id.
///
/// # Arguments
///
/// * `name` - A key of `shortcuts.keys`.
pub fn is_action(name: &str) -> bool {
    APP_ACTIONS.iter().any(|(action, _)| *action == name) || Platform::from_id(name).is_some()
}

/// Why a key was refused. The messages are shown next to the key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    /// Not a key the app can register.
    #[error("\"{0}\" is not a key. Click the box and press the keys instead.")]
    Unreadable(String),
    /// A plain key, which would be taken from every other app.
    #[error("Add Ctrl, Alt, Shift or Super: on its own, {0} would stop working in other apps.")]
    NoModifier(String),
    /// Another action has the same key.
    #[error("Also set for {0}.")]
    Duplicate(String),
}

/// One action on the page: its name, label and key (empty for none).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    name: &'static str,
    label: Cow<'static, str>,
    key: String,
}

/// Every action, in page order, with the key `key_of` gives it.
fn rows(key_of: impl Fn(&str) -> Option<String>) -> Vec<Row> {
    let app = APP_ACTIONS
        .iter()
        .map(|&(name, label)| (name, Cow::Borrowed(label)));
    let sites = Platform::all().iter().map(|platform| {
        let label = format!("Open {}", platform.display_name());
        (platform.id(), Cow::Owned(label))
    });
    app.chain(sites)
        .map(|(name, label)| Row {
            name,
            label,
            key: key_of(name).unwrap_or_default(),
        })
        .collect()
}

/// True for the keys that may be a shortcut without a modifier: F1 to F24
/// and the media and volume keys, which no app types with.
fn stands_alone(hotkey: &HotKey) -> bool {
    // `Code` displays as its W3C name ("F9", "MediaPlayPause"), which is
    // shorter to test than listing the variants.
    let name = hotkey.key.to_string();
    name.starts_with("Media")
        || name.starts_with("AudioVolume")
        || name
            .strip_prefix('F')
            .is_some_and(|number| number.parse::<u8>().is_ok())
}

/// Check each row's key.
///
/// # Returns
///
/// The refused keys, by action name; empty if all are fine.
fn check(rows: &[Row]) -> BTreeMap<&'static str, KeyError> {
    let mut errors = BTreeMap::new();
    // (hotkey id, label) of the keys checked so far.
    let mut seen: Vec<(u32, &str)> = Vec::with_capacity(rows.len());
    for row in rows.iter().filter(|row| !row.key.is_empty()) {
        let Ok(hotkey) = row.key.parse::<HotKey>() else {
            errors.insert(row.name, KeyError::Unreadable(row.key.clone()));
            continue;
        };
        if hotkey.mods == Modifiers::empty() && !stands_alone(&hotkey) {
            errors.insert(row.name, KeyError::NoModifier(row.key.clone()));
        } else if let Some((_, other)) = seen.iter().find(|(id, _)| *id == hotkey.id()) {
            errors.insert(row.name, KeyError::Duplicate((*other).to_owned()));
        } else {
            seen.push((hotkey.id(), &row.label));
        }
    }
    errors
}

/// What the app should do for a request to the Shortcuts page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageAction {
    /// Show this HTML; nothing else to do.
    Show(String),
    /// Show this HTML and make `keys` the shortcuts.
    Save {
        /// The page, already showing `keys`.
        html: String,
        /// Each action's key, the actions without one left out.
        keys: BTreeMap<String, String>,
    },
    /// The request lacked the page's token.
    Forbidden,
    /// No such page.
    NotFound,
}

/// Answer a request for the Shortcuts page, using the registry.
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
    let state = STATE.read().unwrap_or_else(|poison| poison.into_inner());
    page_for(url, &state, &TOKEN, nonce)
}

/// True if `path` is one of this module's pages.
///
/// # Arguments
///
/// * `path` - The path of a request for one of the app's pages.
pub fn is_page(path: &str) -> bool {
    path == "/shortcuts" || path.starts_with("/shortcuts/")
}

/// What the page says above the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Notice {
    None,
    Saved,
    /// Saved, and reload in a moment to show the keys the app could not
    /// register.
    SavedThenReload,
}

/// [`page`] with the registry, token and nonce passed in, for testing.
fn page_for(url: &str, state: &State, token: &str, nonce: &str) -> PageAction {
    let Ok(url) = Url::parse(url) else {
        return PageAction::NotFound;
    };
    let page = Page { token, nonce };
    match url.path().trim_end_matches('/') {
        "/shortcuts" => {
            let rows = rows(|name| state.keys.get(name).cloned());
            let messages = state
                .unregistered
                .iter()
                .map(|name| (name.as_str(), UNREGISTERED.to_owned()))
                .collect();
            let saved = url.query_pairs().any(|(key, _)| key == "saved");
            let notice = if saved { Notice::Saved } else { Notice::None };
            PageAction::Show(page.html(&rows, &messages, notice))
        }
        "/shortcuts/save" => {
            let query: BTreeMap<_, _> = url.query_pairs().collect();
            if query.get("token").is_none_or(|value| *value != token) {
                return PageAction::Forbidden;
            }
            let rows = rows(|name| query.get(name).map(|key| key.trim().to_owned()));
            let errors = check(&rows);
            if !errors.is_empty() {
                let messages = errors
                    .iter()
                    .map(|(name, error)| (*name, error.to_string()))
                    .collect();
                return PageAction::Show(page.html(&rows, &messages, Notice::None));
            }
            let keys = rows
                .iter()
                .filter(|row| !row.key.is_empty())
                .map(|row| (row.name.to_owned(), row.key.clone()))
                .collect();
            let html = page.html(&rows, &BTreeMap::new(), Notice::SavedThenReload);
            PageAction::Save { html, keys }
        }
        _ => PageAction::NotFound,
    }
}

/// Shown next to a key the app could not register.
const UNREGISTERED: &str = "Not working: another app may already use this key (on Linux, \
                            shortcuts also need an X11 session).";

/// What every rendering of the page shares.
struct Page<'a> {
    token: &'a str,
    nonce: &'a str,
}

impl Page<'_> {
    /// The page: `rows` with their keys, a message under the ones in
    /// `messages` (by action name), and `notice` at the top.
    fn html(&self, rows: &[Row], messages: &BTreeMap<&str, String>, notice: Notice) -> String {
        let list: String = rows
            .iter()
            .map(|row| row_html(row, messages.get(row.name).map(String::as_str)))
            .collect();
        let (head, notice) = match notice {
            Notice::None => (String::new(), ""),
            Notice::Saved => (String::new(), "<p class=\"notice\">Saved.</p>"),
            Notice::SavedThenReload => (
                format!(
                    "<meta http-equiv=\"refresh\" content=\"1; url={PAGES_ORIGIN}shortcuts?saved\">"
                ),
                "<p class=\"notice\">Saved.</p>",
            ),
        };
        // The app's own values first and the typed ones (in the rows) last,
        // so nothing typed can stand in for a placeholder still to be
        // filled.
        crate::page_theme::fill(include_str!("page.html"))
            .replace("{{NAV}}", &nav(Nav::Shortcuts))
            .replace("{{HEAD}}", &head)
            .replace("{{SAVE_URL}}", &format!("{PAGES_ORIGIN}shortcuts/save"))
            .replace("{{TOKEN}}", self.token)
            .replace("{{NONCE}}", self.nonce)
            .replace("{{NOTICE}}", notice)
            .replace("{{ROWS}}", &list)
    }
}

/// One action's row: label, key box and `message`, if any.
fn row_html(row: &Row, message: Option<&str>) -> String {
    let message = message
        .map(|text| format!("<span class=\"error\">{}</span>", escape_html(text)))
        .unwrap_or_default();
    format!(
        "<li><label for=\"k-{name}\">{label}</label>\
         <input type=\"text\" class=\"key\" id=\"k-{name}\" name=\"{name}\" value=\"{key}\" \
         placeholder=\"None\" spellcheck=\"false\" autocomplete=\"off\">{message}</li>",
        name = escape_html(row.name),
        label = escape_html(&row.label),
        key = escape_html(&row.key),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(keys: &[(&str, &str)], unregistered: &[&str]) -> State {
        State {
            keys: keys
                .iter()
                .map(|(name, key)| ((*name).to_owned(), (*key).to_owned()))
                .collect(),
            unregistered: unregistered.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    fn at(path_and_query: &str) -> String {
        format!("streamforge://localhost{path_and_query}")
    }

    fn row(name: &'static str, key: &str) -> Row {
        Row {
            name,
            label: Cow::Borrowed(name),
            key: key.to_owned(),
        }
    }

    #[test]
    fn every_action_and_site_is_listed_with_its_key() {
        let state = state(&[("playPause", "Ctrl+Alt+Space")], &[]);

        let PageAction::Show(html) = page_for(&at("/shortcuts"), &state, "t", "n") else {
            panic!("expected a page");
        };

        assert!(html.contains("name=\"playPause\" value=\"Ctrl+Alt+Space\""));
        assert!(html.contains("name=\"next\" value=\"\""));
        for platform in Platform::all() {
            assert!(html.contains(&format!("name=\"{}\"", platform.id())));
        }
        assert!(html.contains("<script nonce=\"n\">"));
        assert!(!html.contains("{{"));
    }

    #[test]
    fn the_key_recorder_parses() {
        let page = include_str!("page.html");
        let script = page
            .split_once("<script nonce=\"{{NONCE}}\">")
            .and_then(|(_, rest)| rest.split_once("</script>"))
            .map(|(script, _)| script)
            .expect("the page has its script");

        crate::js_check::assert_parse(&[("shortcut_editor/page.html", script)]);
    }

    #[test]
    fn only_listed_names_are_actions() {
        assert!(is_action("showWindow"));
        assert!(is_action("youtube"));
        assert!(!is_action("rewind"));
    }

    #[test]
    fn saving_needs_the_token() {
        let state = state(&[], &[]);

        assert_eq!(
            page_for(&at("/shortcuts/save?next=Ctrl%2BN"), &state, "t", "n"),
            PageAction::Forbidden
        );
        assert_eq!(
            page_for(&at("/shortcutsx"), &state, "t", "n"),
            PageAction::NotFound
        );
    }

    #[test]
    fn saving_keeps_the_keys_set_and_reloads_to_show_what_failed() {
        let state = state(&[("next", "Ctrl+N")], &[]);

        let action = page_for(
            &at("/shortcuts/save?token=t&playPause=+Ctrl%2BAlt%2BSpace+&next=&youtube=F9"),
            &state,
            "t",
            "n",
        );

        let PageAction::Save { html, keys } = action else {
            panic!("expected a save, got {action:?}");
        };
        let keys: Vec<(&str, &str)> = keys.iter().map(|(n, k)| (n.as_str(), k.as_str())).collect();
        assert_eq!(keys, [("playPause", "Ctrl+Alt+Space"), ("youtube", "F9")]);
        assert!(html.contains("http-equiv=\"refresh\"") && html.contains("Saved."));
    }

    #[test]
    fn keys_another_app_holds_are_marked() {
        let state = state(&[("mute", "Ctrl+M")], &["mute"]);

        let PageAction::Show(html) = page_for(&at("/shortcuts?saved"), &state, "t", "n") else {
            panic!("expected a page");
        };

        assert!(html.contains("Saved.") && html.contains("Not working"));
        assert!(!html.contains("http-equiv"));
    }

    #[test]
    fn bad_keys_are_refused_and_what_was_typed_is_kept() {
        let state = state(&[], &[]);

        let action = page_for(
            &at("/shortcuts/save?token=t&mute=%3Cb%3E&next=Ctrl%2BN"),
            &state,
            "t",
            "n",
        );

        assert!(matches!(
            action,
            PageAction::Show(html) if html.contains("value=\"&lt;b&gt;\"")
                && html.contains("is not a key")
                && html.contains("value=\"Ctrl+N\"")
        ));
    }

    #[test]
    fn plain_keys_need_a_modifier_but_function_and_media_keys_do_not() {
        let errors = check(&[
            row("a", "N"),
            row("b", "Space"),
            row("c", "F9"),
            row("d", "MediaStop"),
            row("e", "AudioVolumeMute"),
            row("f", "Shift+N"),
        ]);

        let refused: Vec<&str> = errors.keys().copied().collect();
        assert_eq!(refused, ["a", "b"]);
        assert_eq!(errors["a"], KeyError::NoModifier("N".into()));
    }

    #[test]
    fn a_key_set_twice_is_refused_the_second_time() {
        let errors = check(&[
            row("first", "Ctrl+Alt+N"),
            row("second", "control+alt+KeyN"),
        ]);

        assert_eq!(
            errors.into_iter().collect::<Vec<_>>(),
            [("second", KeyError::Duplicate("first".into()))]
        );
    }
}
