//! The Your sites page of the Settings window (src/settings_page): the
//! user's own sites, added, changed and removed without editing config.json.
//!
//! The page is one of the app's own, answered from Rust like the Jellyfin
//! pages (src/jellyfin): [`PAGE_URL`] lists the sites and has a form for a
//! new one, or for the site being edited, and its buttons send plain form
//! requests back to the app, guarded by a token. [`page`] answers each request; the app
//! saves the new list ([`PageAction::Save`]) and restarts on request, as
//! the site table is filled once at startup (src/platform).
//!
//! The current list is kept in a process-wide registry ([`init`],
//! [`set_sites`]) because the page handler, created with the web views,
//! has no access to the app's config.

use crate::jellyfin::{PAGES_ORIGIN, escape_html};
use crate::platform::{self, CustomSite, CustomSiteError};
use crate::settings_page::{Nav, nav};
use std::sync::{LazyLock, RwLock};
use url::Url;

/// The Add sites page.
#[cfg(windows)]
pub const PAGE_URL: &str = "http://streamforge.localhost/sites";
/// The Add sites page.
#[cfg(not(windows))]
pub const PAGE_URL: &str = "streamforge://localhost/sites";

/// The user's sites: as registered at startup, and as saved since.
struct State {
    started: Vec<CustomSite>,
    current: Vec<CustomSite>,
}

/// The registry (see the module docs). A `RwLock` lets readers in at once.
static STATE: RwLock<State> = RwLock::new(State {
    started: Vec::new(),
    current: Vec::new(),
});

/// A random value only the app's own page knows: a link on another site
/// cannot add, remove or restart without it.
static TOKEN: LazyLock<String> = LazyLock::new(|| crate::random::alphanumeric(32));

/// Record the user's sites at startup (config.json's, as registered).
///
/// # Arguments
///
/// * `sites` - [`crate::config::Config::custom_sites`].
pub fn init(sites: &[CustomSite]) {
    let mut state = STATE.write().unwrap_or_else(|poison| poison.into_inner());
    sites.clone_into(&mut state.started);
    sites.clone_into(&mut state.current);
}

/// Record the sites just saved, so the page lists them and offers to
/// restart.
///
/// # Arguments
///
/// * `sites` - The list from [`PageAction::Save`].
pub fn set_sites(sites: &[CustomSite]) {
    // A poisoned lock only means another thread panicked while holding
    // it; the lists are still valid, so keep using them.
    let mut state = STATE.write().unwrap_or_else(|poison| poison.into_inner());
    sites.clone_into(&mut state.current);
}

/// Why a new site was refused. The messages are shown on the page.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SiteFormError {
    /// The name was left empty.
    #[error("Enter a name for the site.")]
    NoName,
    /// The home page was left empty.
    #[error("Enter the site's home page, like https://watch.example.com/live.")]
    NoHome,
    /// The home page is not a web address.
    #[error("\"{0}\" is not a web address like https://watch.example.com/live.")]
    BadHome(String),
    /// A site with this id (its domain) is already in the list.
    #[error("{0} is already added; use its Edit button to change it.")]
    Taken(String),
    /// The site table would refuse it.
    #[error("{0}")]
    Site(#[from] CustomSiteError),
}

/// What was typed into the site form.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SiteForm {
    /// The site's name, for the menus.
    pub name: String,
    /// The home page; `https://` is assumed when no scheme is given.
    pub home: String,
    /// The domain; empty for the home page's, without `www.`.
    pub domain: String,
    /// Sign-in domains, separated by spaces or commas.
    pub sign_in: String,
    /// The id of the site being changed; empty for a new site.
    pub editing: String,
}

impl SiteForm {
    /// The form filled in to change `site`.
    fn from_site(site: &CustomSite) -> Self {
        Self {
            name: site.name.clone(),
            home: site.home.clone(),
            domain: site.domain.clone(),
            sign_in: site.sign_in.join(" "),
            editing: site.id.clone(),
        }
    }

    /// The form's fields from a request's query (`name`, `home`,
    /// `domain`, `signIn`, `editing`); missing ones are empty.
    fn from_url(url: &Url) -> Self {
        let mut form = Self::default();
        // `query_pairs` decodes `%20`, `+` and the like, as a browser would.
        for (key, value) in url.query_pairs() {
            let field = match key.as_ref() {
                "name" => &mut form.name,
                "home" => &mut form.home,
                "domain" => &mut form.domain,
                "signIn" => &mut form.sign_in,
                "editing" => &mut form.editing,
                _ => continue,
            };
            value.as_ref().clone_into(field);
        }
        form
    }
}

/// The site `form` describes, checked against the table's rules and the
/// sites already added.
///
/// The site's id is its domain (`ppv.st`, `watch.example.com`), so each
/// domain is added once. The site being edited (`form.editing`) may keep
/// its own.
///
/// # Arguments
///
/// * `form` - What was typed.
/// * `existing` - The sites already in the list, the edited one included.
///
/// # Returns
///
/// The new site.
///
/// # Errors
///
/// Returns [`SiteFormError`] for a missing name or home page, a home page
/// that is not a web address, a domain already in the list, or a site the
/// table refuses ([`platform::validate`]).
///
/// # Examples
///
/// ```
/// use streamforge::site_editor::{SiteForm, new_site};
///
/// let form = SiteForm {
///     name: "PPV".into(),
///     home: "www.ppv.st/live".into(),
///     ..SiteForm::default()
/// };
/// let site = new_site(&form, &[]).unwrap();
/// assert_eq!((site.id.as_str(), site.home.as_str()), ("ppv.st", "https://www.ppv.st/live"));
/// ```
pub fn new_site(form: &SiteForm, existing: &[CustomSite]) -> Result<CustomSite, SiteFormError> {
    let name = form.name.trim();
    if name.is_empty() {
        return Err(SiteFormError::NoName);
    }
    let typed_home = form.home.trim();
    if typed_home.is_empty() {
        return Err(SiteFormError::NoHome);
    }
    let home = parse_home(typed_home)?;
    let domain = match form.domain.trim() {
        "" => {
            let host = home.host_str().unwrap_or_default();
            host.strip_prefix("www.").unwrap_or(host).to_owned()
        }
        typed => typed.to_ascii_lowercase(),
    };
    let mut sign_in: Vec<String> = Vec::new();
    for entry in form
        .sign_in
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|entry| !entry.is_empty())
        .map(str::to_ascii_lowercase)
    {
        if !sign_in.contains(&entry) {
            sign_in.push(entry);
        }
    }
    let site = CustomSite {
        id: domain.clone(),
        name: name.to_owned(),
        home: home.into(),
        domain,
        sign_in,
    };
    if let Some(taken) = existing
        .iter()
        .find(|other| other.id == site.id && other.id != form.editing)
    {
        return Err(SiteFormError::Taken(taken.name.clone()));
    }
    platform::validate(&site)?;
    Ok(site)
}

/// A typed home page as an address: `https://` added if no scheme is
/// given. Whether it is http(s) and on the domain is checked later, by
/// [`platform::validate`].
fn parse_home(typed: &str) -> Result<Url, SiteFormError> {
    // `Cow` (clone-on-write) borrows `typed` when it already has a scheme
    // and only allocates when "https://" has to be added.
    let text: std::borrow::Cow<'_, str> = if typed.contains("://") {
        typed.into()
    } else {
        format!("https://{typed}").into()
    };
    Url::parse(&text)
        .ok()
        .filter(|url| url.host_str().is_some())
        .ok_or_else(|| SiteFormError::BadHome(typed.to_owned()))
}

/// What the app should do for a request to the Add sites page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageAction {
    /// Show this HTML; nothing else to do.
    Show(String),
    /// Show this HTML and save `sites` as the user's sites.
    Save {
        /// The page, already listing `sites`.
        html: String,
        /// The new list, already checked.
        sites: Vec<CustomSite>,
    },
    /// Show this HTML and restart the app, so the saved sites take effect.
    Restart(String),
    /// The request lacked the page's token.
    Forbidden,
    /// No such page.
    NotFound,
}

/// Answer a request for the Add sites page, using the registry.
///
/// # Arguments
///
/// * `url` - The requested URL, [`PAGE_URL`] or a page under it.
///
/// # Returns
///
/// What to show and do.
pub fn page(url: &str) -> PageAction {
    let state = STATE.read().unwrap_or_else(|poison| poison.into_inner());
    page_for(url, &state, &TOKEN)
}

/// True if `path` is one of this module's pages (as opposed to Jellyfin's).
///
/// # Arguments
///
/// * `path` - The path of a request for one of the app's pages.
pub fn is_page(path: &str) -> bool {
    path == "/sites" || path.starts_with("/sites/")
}

/// [`page`] with the registry and token passed in, for testing.
fn page_for(url: &str, state: &State, token: &str) -> PageAction {
    let Ok(url) = Url::parse(url) else {
        return PageAction::NotFound;
    };
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let show = |sites: &[CustomSite], form: &SiteForm, error: Option<&str>| {
        page_html(sites, &state.started, token, form, error)
    };
    let path = url.path().trim_end_matches('/');
    if path != "/sites" && is_page(path) && param("token").as_deref() != Some(token) {
        return PageAction::Forbidden;
    }
    match path {
        "/sites" => PageAction::Show(show(&state.current, &SiteForm::default(), None)),
        "/sites/edit" => {
            let id = param("id").unwrap_or_default();
            // A site removed meanwhile (in another window) leaves the form
            // empty, for a new site.
            let form = state
                .current
                .iter()
                .find(|site| site.id == id)
                .map(SiteForm::from_site)
                .unwrap_or_default();
            PageAction::Show(show(&state.current, &form, None))
        }
        "/sites/add" => {
            let form = SiteForm::from_url(&url);
            match new_site(&form, &state.current) {
                Ok(site) => {
                    let mut sites = state.current.clone();
                    // An edit replaces the site in place; one removed
                    // meanwhile is added again.
                    match sites.iter_mut().find(|old| old.id == form.editing) {
                        Some(old) => *old = site,
                        None => sites.push(site),
                    }
                    // The order config.json gives them at the next start.
                    sites.sort_by(|a, b| a.id.cmp(&b.id));
                    let html = show(&sites, &SiteForm::default(), None);
                    if sites == state.current {
                        PageAction::Show(html)
                    } else {
                        PageAction::Save { html, sites }
                    }
                }
                Err(err) => PageAction::Show(show(&state.current, &form, Some(&err.to_string()))),
            }
        }
        "/sites/remove" => {
            let id = param("id").unwrap_or_default();
            let sites: Vec<CustomSite> = state
                .current
                .iter()
                .filter(|site| site.id != id)
                .cloned()
                .collect();
            let html = show(&sites, &SiteForm::default(), None);
            if sites.len() == state.current.len() {
                PageAction::Show(html)
            } else {
                PageAction::Save { html, sites }
            }
        }
        "/sites/restart" => PageAction::Restart(crate::page_theme::fill(RESTARTING)),
        _ => PageAction::NotFound,
    }
}

/// Shown while the app restarts (the window closes with it).
const RESTARTING: &str = "<!doctype html><html lang=\"en\" data-theme=\"{{THEME}}\">\
     <meta charset=\"utf-8\"><title>Add sites</title><style>{{THEME_CSS}}\
     body { background: var(--bg); color: var(--fg); font: 15px system-ui, sans-serif;\
     display: grid; place-items: center; min-height: 90vh; }</style>\
     <body><p>Restarting StreamForge…</p></body></html>";

/// The page: `sites` listed, a restart notice when they differ from
/// `started`, and the form filled with `form` and `error`: for a new
/// site, or for changing the one `form.editing` names.
fn page_html(
    sites: &[CustomSite],
    started: &[CustomSite],
    token: &str,
    form: &SiteForm,
    error: Option<&str>,
) -> String {
    let notice = if sites == started {
        String::new()
    } else {
        format!(
            "<div class=\"notice\"><p>Restart StreamForge to see the changes in the menus.</p>\
             <form method=\"get\" action=\"{PAGES_ORIGIN}sites/restart\">\
             <input type=\"hidden\" name=\"token\" value=\"{token}\">\
             <button type=\"submit\">Restart now</button></form></div>"
        )
    };
    let list = if sites.is_empty() {
        "<p class=\"empty\">None yet.</p>".to_owned()
    } else {
        let items: String = sites.iter().map(|site| site_item(site, token)).collect();
        format!("<ul>{items}</ul>")
    };
    let error = error
        .map(|e| format!("<p class=\"error\">{}</p>", escape_html(e)))
        .unwrap_or_default();
    let (form_title, submit, cancel) = if form.editing.is_empty() {
        ("New site", "Add site", String::new())
    } else {
        (
            "Edit site",
            "Save changes",
            format!("<a class=\"cancel\" href=\"{PAGES_ORIGIN}sites\">Cancel</a>"),
        )
    };
    // The app's own values first and the typed ones last, so nothing typed
    // can stand in for a placeholder that is still to be filled.
    crate::page_theme::fill(include_str!("page.html"))
        .replace("{{NAV}}", &nav(Nav::YourSites))
        .replace("{{ADD_URL}}", &format!("{PAGES_ORIGIN}sites/add"))
        .replace("{{TOKEN}}", token)
        .replace("{{FORM_TITLE}}", form_title)
        .replace("{{SUBMIT}}", submit)
        .replace("{{CANCEL}}", &cancel)
        .replace("{{NOTICE}}", &notice)
        .replace("{{ERROR}}", &error)
        .replace("{{SITES}}", &list)
        .replace("{{NAME}}", &escape_html(&form.name))
        .replace("{{HOME}}", &escape_html(&form.home))
        .replace("{{DOMAIN}}", &escape_html(&form.domain))
        .replace("{{SIGN_IN}}", &escape_html(&form.sign_in))
        .replace("{{EDITING}}", &escape_html(&form.editing))
}

/// One site's row: name, home page, why it was not added (a hand edit
/// the table refused), and its Edit and Remove buttons.
fn site_item(site: &CustomSite, token: &str) -> String {
    let refused = platform::validate(site)
        .err()
        .map(|e| {
            format!(
                "<span class=\"error\">Not added: {}</span>",
                escape_html(&e.to_string())
            )
        })
        .unwrap_or_default();
    format!(
        "<li><div><strong>{name}</strong><span class=\"url\">{home}</span>{refused}</div>\
         <form method=\"get\" action=\"{PAGES_ORIGIN}sites/edit\">\
         <input type=\"hidden\" name=\"id\" value=\"{id}\">\
         <input type=\"hidden\" name=\"token\" value=\"{token}\">\
         <button type=\"submit\" class=\"secondary\">Edit</button></form>\
         <form method=\"get\" action=\"{PAGES_ORIGIN}sites/remove\">\
         <input type=\"hidden\" name=\"id\" value=\"{id}\">\
         <input type=\"hidden\" name=\"token\" value=\"{token}\">\
         <button type=\"submit\" class=\"secondary\">Remove</button></form></li>",
        name = escape_html(&site.name),
        home = escape_html(&site.home),
        id = escape_html(&site.id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(id: &str, name: &str) -> CustomSite {
        CustomSite {
            id: id.to_owned(),
            name: name.to_owned(),
            home: format!("https://{id}/"),
            domain: id.to_owned(),
            sign_in: Vec::new(),
        }
    }

    fn state(started: &[CustomSite], current: &[CustomSite]) -> State {
        State {
            started: started.to_vec(),
            current: current.to_vec(),
        }
    }

    fn at(path_and_query: &str) -> String {
        format!("streamforge://localhost{path_and_query}")
    }

    #[test]
    fn a_new_site_takes_its_id_and_domain_from_the_home_page() {
        let form = SiteForm {
            name: "  My TV ".into(),
            home: "https://www.Example.com/live".into(),
            sign_in: "auth.example.net, Auth.example.net login.example.org".into(),
            ..SiteForm::default()
        };

        let site = new_site(&form, &[]).expect("valid");

        assert_eq!(
            site,
            CustomSite {
                id: "example.com".into(),
                name: "My TV".into(),
                home: "https://www.example.com/live".into(),
                domain: "example.com".into(),
                sign_in: vec!["auth.example.net".into(), "login.example.org".into()],
            }
        );
    }

    #[test]
    fn a_typed_domain_wins() {
        let form = SiteForm {
            name: "TV".into(),
            home: "watch.example.com".into(),
            domain: "Example.com".into(),
            ..SiteForm::default()
        };

        let site = new_site(&form, &[]).expect("valid");

        assert_eq!(
            (site.id.as_str(), site.domain.as_str()),
            ("example.com", "example.com")
        );
        assert_eq!(site.home, "https://watch.example.com/");
    }

    #[test]
    fn bad_forms_are_refused_with_a_reason() {
        let form = |name: &str, home: &str, domain: &str| SiteForm {
            name: name.into(),
            home: home.into(),
            domain: domain.into(),
            ..SiteForm::default()
        };
        let existing = [site("ppv.st", "PPV")];

        assert_eq!(
            new_site(&form(" ", "ppv.st", ""), &[]),
            Err(SiteFormError::NoName)
        );
        assert_eq!(
            new_site(&form("X", "", ""), &[]),
            Err(SiteFormError::NoHome)
        );
        assert!(matches!(
            new_site(&form("X", "https://", ""), &[]),
            Err(SiteFormError::BadHome(_))
        ));
        assert_eq!(
            new_site(&form("Again", "ppv.st", ""), &existing),
            Err(SiteFormError::Taken("PPV".into()))
        );
        assert!(matches!(
            new_site(&form("YT", "m.youtube.com", ""), &[]),
            Err(SiteFormError::Site(CustomSiteError::TakenDomain { .. }))
        ));
        assert!(matches!(
            new_site(&form("X", "https://evil.com/", "example.com"), &[]),
            Err(SiteFormError::Site(CustomSiteError::BadHome { .. }))
        ));
    }

    #[test]
    fn changes_need_the_token() {
        let saved = [site("ppv.st", "PPV")];
        let state = state(&saved, &saved);

        for path in [
            "/sites/add?name=X&home=x.com",
            "/sites/remove?id=ppv.st",
            "/sites/edit?id=ppv.st",
            "/sites/restart",
        ] {
            assert_eq!(page_for(&at(path), &state, "secret"), PageAction::Forbidden);
        }
        assert!(matches!(
            page_for(&at("/sites"), &state, "secret"),
            PageAction::Show(html) if html.contains("PPV") && !html.contains("Restart now")
        ));
        assert_eq!(
            page_for(&at("/sitesx"), &state, "secret"),
            PageAction::NotFound
        );
    }

    #[test]
    fn adding_saves_the_sorted_list_and_offers_a_restart() {
        let state = state(&[], &[site("zz.example.com", "Z")]);

        let action = page_for(
            &at("/sites/add?name=My+TV&home=tv.example.org%2Flive&token=t"),
            &state,
            "t",
        );

        let PageAction::Save { html, sites } = action else {
            panic!("expected a save, got {action:?}");
        };
        let ids: Vec<&str> = sites.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["tv.example.org", "zz.example.com"]);
        assert!(html.contains("My TV") && html.contains("Restart now"));
    }

    #[test]
    fn a_refused_site_keeps_what_was_typed() {
        let state = state(&[], &[]);

        let action = page_for(&at("/sites/add?name=%3Cb%3E&home=&token=t"), &state, "t");

        assert!(matches!(
            action,
            PageAction::Show(html) if html.contains("value=\"&lt;b&gt;\"")
                && html.contains("Enter the site&#39;s home page")
        ));
    }

    #[test]
    fn removing_saves_the_rest_and_back_to_the_start_needs_no_restart() {
        let both = [site("a.example.com", "A"), site("b.example.com", "B")];
        let only_a = [site("a.example.com", "A")];

        let removed = page_for(
            &at("/sites/remove?id=b.example.com&token=t"),
            &state(&only_a, &both),
            "t",
        );
        let unknown = page_for(
            &at("/sites/remove?id=c.example.com&token=t"),
            &state(&only_a, &both),
            "t",
        );

        assert!(matches!(
            removed,
            PageAction::Save { html, sites } if sites == only_a && !html.contains("Restart now")
        ));
        assert!(matches!(unknown, PageAction::Show(_)));
    }

    #[test]
    fn edit_fills_the_form_with_the_site() {
        let saved = [CustomSite {
            sign_in: vec!["auth.ppv.st".into(), "login.ppv.st".into()],
            ..site("ppv.st", "PPV")
        }];

        let action = page_for(
            &at("/sites/edit?id=ppv.st&token=t"),
            &state(&saved, &saved),
            "t",
        );

        let PageAction::Show(html) = action else {
            panic!("expected a page, got {action:?}");
        };
        assert!(html.contains("Edit site") && html.contains("Save changes"));
        assert!(html.contains("name=\"editing\" value=\"ppv.st\""));
        assert!(html.contains("value=\"auth.ppv.st login.ppv.st\""));
        assert!(html.contains(">Cancel</a>"));
    }

    #[test]
    fn saving_an_edit_replaces_the_site_in_place() {
        let saved = [site("a.example.com", "A"), site("b.example.com", "B")];
        let state = state(&saved, &saved);

        let renamed = page_for(
            &at("/sites/add?editing=a.example.com&name=Alpha&home=a.example.com%2Ftv&token=t"),
            &state,
            "t",
        );
        let unchanged = page_for(
            &at(
                "/sites/add?editing=b.example.com&name=B&home=https%3A%2F%2Fb.example.com%2F&token=t",
            ),
            &state,
            "t",
        );
        let onto_another = page_for(
            &at("/sites/add?editing=a.example.com&name=A&home=b.example.com&token=t"),
            &state,
            "t",
        );

        let PageAction::Save { html, sites } = renamed else {
            panic!("expected a save, got {renamed:?}");
        };
        assert_eq!(sites.len(), 2);
        assert_eq!(
            (sites[0].name.as_str(), sites[0].home.as_str()),
            ("Alpha", "https://a.example.com/tv")
        );
        assert!(html.contains("New site") && html.contains("Restart now"));
        assert!(matches!(unchanged, PageAction::Show(html) if !html.contains("Restart now")));
        assert!(matches!(
            onto_another,
            PageAction::Show(html) if html.contains("B is already added")
                && html.contains("name=\"editing\" value=\"a.example.com\"")
        ));
    }

    #[test]
    fn restarting_is_asked_for_with_the_token() {
        let action = page_for(&at("/sites/restart?token=t"), &state(&[], &[]), "t");

        assert!(matches!(action, PageAction::Restart(html) if html.contains("Restarting")));
    }

    #[test]
    fn a_hand_edited_site_the_table_refused_says_why() {
        let refused = CustomSite {
            domain: "m.youtube.com".into(),
            ..site("yt", "YT")
        };

        let html = site_item(&refused, "t");

        assert!(html.contains("Not added:") && html.contains("YouTube"));
    }
}
