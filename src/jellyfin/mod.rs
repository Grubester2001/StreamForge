//! Jellyfin: the user's own media server, which may answer at several
//! addresses (for example a LAN address at home and a Tailscale address
//! away from it).
//!
//! Unlike the other sites, Jellyfin has no fixed web address, so the app
//! keeps an ordered list of server addresses (`jellyfin.servers` in the
//! config) and, each time Jellyfin is opened, uses the first one in that
//! order that answers ([`resolve`]).
//!
//! The list is entered on a small page the app serves itself, at
//! [`CONNECT_URL`] and [`SETUP_URL`] ([`page`] builds them). Those pages are
//! answered from Rust through wry's custom protocol: on Windows WebView2
//! shows them at `http://streamforge.localhost/...`, on Linux at
//! `streamforge://localhost/...`.
//!
//! The current list is also kept in a process-wide registry
//! ([`set_servers`]), because the web view's navigation and message
//! handlers, which are created once at startup, must recognise the servers'
//! pages ([`is_server_host`]) after the list changes.

use crate::http::{HttpClient, HttpRequest};
use std::sync::mpsc;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;
use url::Url;

/// The custom protocol (URL scheme) the app's own pages are served under.
pub const SCHEME: &str = "streamforge";

/// Where the app's own pages live, as the web view sees them.
#[cfg(windows)]
pub const PAGES_ORIGIN: &str = "http://streamforge.localhost/";
/// Where the app's own pages live, as the web view sees them.
#[cfg(not(windows))]
pub const PAGES_ORIGIN: &str = "streamforge://localhost/";

/// Opens Jellyfin: connects to the first server that answers, or shows the
/// setup page when no server is set.
#[cfg(windows)]
pub const CONNECT_URL: &str = "http://streamforge.localhost/jellyfin";
/// Opens Jellyfin: connects to the first server that answers, or shows the
/// setup page when no server is set.
#[cfg(not(windows))]
pub const CONNECT_URL: &str = "streamforge://localhost/jellyfin";

/// The page for changing the server addresses.
#[cfg(windows)]
pub const SETUP_URL: &str = "http://streamforge.localhost/jellyfin/setup";
/// The page for changing the server addresses.
#[cfg(not(windows))]
pub const SETUP_URL: &str = "streamforge://localhost/jellyfin/setup";

/// The most addresses the setup page accepts.
pub const MAX_SERVERS: usize = 8;

/// How long one address may take to answer before the next one is used.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// The current server list (see the module docs for why it is global).
/// A `RwLock` lets any number of readers in at once; only a change of the
/// list takes it exclusively.
static SERVERS: RwLock<Vec<Url>> = RwLock::new(Vec::new());

/// A random value only the app's own setup page knows. Saving the list
/// requires it, so a link on another site cannot change the servers.
static SAVE_TOKEN: LazyLock<String> = LazyLock::new(|| crate::random::alphanumeric(32));

/// Replace the server list the web view recognises.
///
/// # Arguments
///
/// * `servers` - The addresses, in the order they are tried.
pub fn set_servers(servers: &[Url]) {
    // A poisoned lock only means another thread panicked while holding it;
    // the list itself is still a valid `Vec`, so keep using it.
    let mut list = SERVERS.write().unwrap_or_else(|poison| poison.into_inner());
    servers.clone_into(&mut list);
}

/// The server list, in the order the addresses are tried.
pub fn servers() -> Vec<Url> {
    SERVERS
        .read()
        .unwrap_or_else(|poison| poison.into_inner())
        .clone()
}

/// True if `host` is the host of one of the configured servers.
///
/// # Arguments
///
/// * `host` - A page's host name or IP address.
pub fn is_server_host(host: &str) -> bool {
    SERVERS
        .read()
        .unwrap_or_else(|poison| poison.into_inner())
        .iter()
        .any(|server| {
            server
                .host_str()
                .is_some_and(|h| h.eq_ignore_ascii_case(host))
        })
}

/// Why a typed-in server list was refused. The messages are shown on the
/// setup page as they are.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ServerListError {
    /// Nothing was entered.
    #[error("Enter at least one server address.")]
    Empty,
    /// This entry is not an `http://` or `https://` address.
    #[error("\"{0}\" is not a server address like http://192.168.1.20:8096.")]
    Invalid(String),
    /// More than [`MAX_SERVERS`] addresses.
    #[error("Enter at most {MAX_SERVERS} addresses.")]
    TooMany,
}

/// Read server addresses typed into the setup page.
///
/// Entries are separated by line breaks, commas or spaces. `http://` is
/// assumed when no scheme is given, and only the scheme, host and port are
/// kept (Jellyfin's own `/web/` path is added when connecting). Repeated
/// addresses are dropped.
///
/// # Arguments
///
/// * `text` - What the user typed.
///
/// # Returns
///
/// The addresses in the order they were entered.
///
/// # Errors
///
/// Returns [`ServerListError`] for an empty list, an entry that is not an
/// http(s) address, or more than [`MAX_SERVERS`] addresses.
///
/// # Examples
///
/// ```
/// use streamforge::jellyfin::parse_servers;
///
/// let servers = parse_servers("192.168.1.20:8096\nhttp://100.64.0.7:8096/web/").unwrap();
/// assert_eq!(servers[0].as_str(), "http://192.168.1.20:8096/");
/// assert_eq!(servers[1].as_str(), "http://100.64.0.7:8096/");
/// ```
pub fn parse_servers(text: &str) -> Result<Vec<Url>, ServerListError> {
    let mut servers: Vec<Url> = Vec::new();
    for entry in text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|entry| !entry.is_empty())
    {
        let server = parse_server(entry)?;
        if !servers.contains(&server) {
            servers.push(server);
        }
    }
    match servers.len() {
        0 => Err(ServerListError::Empty),
        n if n > MAX_SERVERS => Err(ServerListError::TooMany),
        _ => Ok(servers),
    }
}

/// One address: `http://` added if missing, reduced to scheme, host, port.
fn parse_server(entry: &str) -> Result<Url, ServerListError> {
    let invalid = || ServerListError::Invalid(entry.to_owned());
    // `Cow` (clone-on-write) borrows `entry` when it already has a scheme
    // and only allocates when "http://" has to be added.
    let text: std::borrow::Cow<'_, str> = if entry.contains("://") {
        entry.into()
    } else {
        format!("http://{entry}").into()
    };
    let mut url = Url::parse(&text).map_err(|_| invalid())?;
    let usable = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none();
    if !usable {
        return Err(invalid());
    }
    url.set_path("/");
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// True if a Jellyfin server answers at `server`.
///
/// Asks for `/System/Info/Public`, which every Jellyfin server answers
/// without signing in, and checks the reply carries a server id.
///
/// # Arguments
///
/// * `client` - Sends the request (the real network, or a test's fake).
/// * `server` - The address, as returned by [`parse_servers`].
pub fn probe(client: &dyn HttpClient, server: &Url) -> bool {
    let Ok(url) = server.join("System/Info/Public") else {
        return false;
    };
    let Ok(response) = client.send(&HttpRequest::get(url.as_str(), &[])) else {
        return false;
    };
    response.status == 200
        && serde_json::from_slice::<serde_json::Value>(&response.body)
            .ok()
            .and_then(|info| info.get("Id")?.as_str().map(|id| !id.is_empty()))
            .unwrap_or(false)
}

/// The first server, in list order, that answers.
///
/// Every address is asked at once, each on its own thread, so an address
/// that is unreachable (the LAN address away from home) costs at most one
/// timeout. An earlier address still wins over a later one that answered
/// sooner, and the answer is returned as soon as it is certain: when the
/// first address answers, the others are not waited for.
///
/// # Arguments
///
/// * `servers` - The addresses, in order of preference.
/// * `client` - Sends the requests; its timeout bounds the wait.
///
/// # Returns
///
/// The address to use, or `None` when none answered.
pub fn resolve(servers: &[Url], client: Arc<dyn HttpClient>) -> Option<Url> {
    let (sender, results) = mpsc::channel();
    for (index, server) in servers.iter().enumerate() {
        // The thread's own handles: `move` hands these copies to it.
        let (thread_sender, client, server) = (sender.clone(), Arc::clone(&client), server.clone());
        // Plain (not scoped) threads, so returning early does not wait for
        // slower addresses; they finish on their own within the timeout.
        let spawned = std::thread::Builder::new()
            .name(format!("jellyfin-probe-{index}"))
            .spawn(move || {
                // The receiver may be gone after an early answer; that is fine.
                let _ = thread_sender.send((index, probe(client.as_ref(), &server)));
            });
        if spawned.is_err() {
            // No thread: count the address as not answering.
            let _ = sender.send((index, false));
        }
    }
    drop(sender);

    // `answers[i]` is None until address i has replied.
    let mut answers: Vec<Option<bool>> = vec![None; servers.len()];
    for (index, ok) in results {
        answers[index] = Some(ok);
        // The first address that has not failed decides: if it answered,
        // use it; if it is still pending, keep waiting.
        match answers.iter().position(|answer| *answer != Some(false)) {
            Some(first) if answers[first] == Some(true) => return Some(servers[first].clone()),
            Some(_) => {}
            None => return None,
        }
    }
    None
}

/// `last_url` (a page on one of the server's addresses) moved to `server`,
/// so resuming works through whichever address answered this time.
///
/// # Arguments
///
/// * `last_url` - The remembered page; may be empty or from another address.
/// * `server` - The address that answered.
///
/// # Returns
///
/// The page on `server`, or Jellyfin's start page when `last_url` is not a
/// Jellyfin web page.
pub fn rebase(last_url: &str, server: &Url) -> Url {
    let home = || server.join("web/").unwrap_or_else(|_| server.clone());
    let Ok(mut url) = Url::parse(last_url) else {
        return home();
    };
    if !url.path().starts_with("/web/") {
        return home();
    }
    // Scheme, host and port come from `server`; path, query and fragment
    // (where Jellyfin keeps its in-app route) stay.
    let moved = url.set_scheme(server.scheme()).is_ok()
        && url.set_host(server.host_str()).is_ok()
        && url.set_port(server.port()).is_ok();
    if moved { url } else { home() }
}

/// What the app should do for a request to one of its own pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageAction {
    /// Show this HTML; nothing else to do.
    Show(String),
    /// Show this HTML ("Connecting...") and connect to the first server that
    /// answers. `resume` asks for the remembered page instead of the start
    /// page.
    Connect {
        /// The page to show meanwhile.
        html: String,
        /// Reopen the last page (`resumeOnStart`).
        resume: bool,
    },
    /// Show this HTML, save `servers` as the new list, then connect.
    Save {
        /// The page to show meanwhile.
        html: String,
        /// The new list, already checked.
        servers: Vec<Url>,
    },
    /// The request lacked the setup page's token.
    Forbidden,
    /// No such page.
    NotFound,
}

/// Answer a request for one of the app's own pages, using the current
/// server list.
///
/// # Arguments
///
/// * `url` - The requested URL, `streamforge://localhost/jellyfin...`.
///
/// # Returns
///
/// What to show and do.
pub fn page(url: &str) -> PageAction {
    page_for(url, &servers(), &SAVE_TOKEN)
}

/// [`page`] with the server list and token passed in, for testing.
fn page_for(url: &str, servers: &[Url], token: &str) -> PageAction {
    let Ok(url) = Url::parse(url) else {
        return PageAction::NotFound;
    };
    // `query_pairs` decodes `%20`, `+` and the like, as a browser would.
    let param = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    match url.path().trim_end_matches('/') {
        "/jellyfin" if servers.is_empty() => PageAction::Show(setup_html(servers, token, None)),
        "/jellyfin" => PageAction::Connect {
            html: connecting_html(servers),
            resume: param("resume").is_some(),
        },
        "/jellyfin/setup" => {
            let error = param("error").map(|_| UNREACHABLE);
            PageAction::Show(setup_html(servers, token, error))
        }
        "/jellyfin/save" if param("token").as_deref() != Some(token) => PageAction::Forbidden,
        "/jellyfin/save" => match parse_servers(&param("servers").unwrap_or_default()) {
            Ok(servers) => PageAction::Save {
                html: connecting_html(&servers),
                servers,
            },
            Err(err) => PageAction::Show(setup_html(servers, token, Some(&err.to_string()))),
        },
        _ => PageAction::NotFound,
    }
}

/// Shown on the setup page after no address answered.
const UNREACHABLE: &str = "None of these addresses answered. Check that the \
     server is running and that this computer can reach it (for a Tailscale \
     address, that Tailscale is connected).";

/// The setup page, with the current list filled in.
fn setup_html(servers: &[Url], token: &str, error: Option<&str>) -> String {
    let list = servers
        .iter()
        .map(|s| s.as_str().trim_end_matches('/'))
        .collect::<Vec<_>>()
        .join("\n");
    let error = error
        .map(|e| format!("<p class=\"error\">{}</p>", escape_html(e)))
        .unwrap_or_default();
    crate::page_theme::fill(include_str!("setup.html"))
        .replace("{{ERROR}}", &error)
        .replace("{{SERVERS}}", &escape_html(&list))
        .replace("{{TOKEN}}", token)
        .replace("{{SAVE_URL}}", &format!("{PAGES_ORIGIN}jellyfin/save"))
}

/// The page shown while the addresses are tried.
fn connecting_html(servers: &[Url]) -> String {
    let list: String = servers
        .iter()
        .map(|s| format!("<li>{}</li>", escape_html(s.as_str().trim_end_matches('/'))))
        .collect();
    crate::page_theme::fill(include_str!("connecting.html"))
        .replace("{{SERVERS}}", &list)
        .replace("{{SETUP_URL}}", SETUP_URL)
}

/// `text` with the characters that mean something in HTML escaped (also
/// used by the app's other pages, src/site_editor).
pub(crate) fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpError, HttpResponse};
    use std::collections::HashMap;

    /// Answers `/System/Info/Public` per host: `Some(delay)` answers like a
    /// server after `delay`, `None` fails after a short delay.
    struct FakeServers(HashMap<&'static str, Option<Duration>>);

    impl HttpClient for FakeServers {
        fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            let host = Url::parse(request.url).expect("absolute URL");
            let host = host.host_str().expect("host");
            match self.0.get(host).copied().flatten() {
                Some(delay) => {
                    std::thread::sleep(delay);
                    Ok(HttpResponse {
                        status: 200,
                        body: br#"{"Id":"fd65f6ca","ServerName":"test"}"#.to_vec(),
                    })
                }
                None => {
                    std::thread::sleep(Duration::from_millis(20));
                    Err(HttpError::new(std::io::Error::other("unreachable")))
                }
            }
        }
    }

    fn urls(list: &[&str]) -> Vec<Url> {
        list.iter().map(|u| Url::parse(u).expect("valid")).collect()
    }

    #[test]
    fn parses_typed_addresses() {
        let servers =
            parse_servers(" 192.168.12.177:8096 ,\nhttps://jf.example.ts.net/web/#/home \n")
                .expect("valid list");

        assert_eq!(
            servers,
            urls(&["http://192.168.12.177:8096/", "https://jf.example.ts.net/"])
        );
    }

    #[test]
    fn drops_repeated_addresses() {
        let servers = parse_servers("10.0.0.2:8096 http://10.0.0.2:8096/").expect("valid");

        assert_eq!(servers, urls(&["http://10.0.0.2:8096/"]));
    }

    #[test]
    fn refuses_bad_lists() {
        assert_eq!(parse_servers(" \n "), Err(ServerListError::Empty));
        assert_eq!(
            parse_servers("ftp://10.0.0.2"),
            Err(ServerListError::Invalid("ftp://10.0.0.2".into()))
        );
        assert!(matches!(
            parse_servers("http://user:pw@10.0.0.2"),
            Err(ServerListError::Invalid(_))
        ));
        let many = (1..=MAX_SERVERS + 1)
            .map(|i| format!("10.0.0.{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(parse_servers(&many), Err(ServerListError::TooMany));
    }

    #[test]
    fn earlier_address_wins_when_both_answer() {
        let client = FakeServers(HashMap::from([
            ("192.168.1.20", Some(Duration::from_millis(60))),
            ("100.64.0.7", Some(Duration::ZERO)),
        ]));
        let servers = urls(&["http://192.168.1.20:8096/", "http://100.64.0.7:8096/"]);

        let chosen = resolve(&servers, Arc::new(client));

        assert_eq!(chosen, Some(servers[0].clone()));
    }

    #[test]
    fn later_address_is_used_when_the_first_fails() {
        let client = FakeServers(HashMap::from([
            ("192.168.1.20", None),
            ("100.64.0.7", Some(Duration::ZERO)),
        ]));
        let servers = urls(&["http://192.168.1.20:8096/", "http://100.64.0.7:8096/"]);

        assert_eq!(
            resolve(&servers, Arc::new(client)),
            Some(servers[1].clone())
        );
    }

    #[test]
    fn nothing_answering_gives_none() {
        let client = FakeServers(HashMap::new());
        let servers = urls(&["http://192.168.1.20:8096/", "http://100.64.0.7:8096/"]);

        assert_eq!(resolve(&servers, Arc::new(client)), None);
        assert_eq!(resolve(&[], Arc::new(FakeServers(HashMap::new()))), None);
    }

    #[test]
    fn non_jellyfin_answers_do_not_count() {
        struct NotJellyfin;
        impl HttpClient for NotJellyfin {
            fn send(&self, _: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
                Ok(HttpResponse {
                    status: 200,
                    body: b"<html>router login</html>".to_vec(),
                })
            }
        }

        assert!(!probe(&NotJellyfin, &urls(&["http://192.168.1.1/"])[0]));
    }

    #[test]
    fn rebase_moves_the_page_to_the_answering_address() {
        let tailscale = Url::parse("http://100.64.0.7:8096/").expect("valid");

        let moved = rebase(
            "http://192.168.1.20:8096/web/#/details?id=abc&serverId=fd65",
            &tailscale,
        );
        let fallback = rebase("https://evil.example/", &tailscale);

        assert_eq!(
            moved.as_str(),
            "http://100.64.0.7:8096/web/#/details?id=abc&serverId=fd65"
        );
        assert_eq!(fallback.as_str(), "http://100.64.0.7:8096/web/");
        assert_eq!(
            rebase("", &tailscale).as_str(),
            "http://100.64.0.7:8096/web/"
        );
    }

    #[test]
    fn pages_route_by_path() {
        let servers = urls(&["http://192.168.1.20:8096/"]);
        let at = |path: &str| format!("streamforge://localhost{path}");

        assert!(matches!(
            page_for(&at("/jellyfin"), &[], "t"),
            PageAction::Show(_)
        ));
        assert!(matches!(
            page_for(&at("/jellyfin?resume=1"), &servers, "t"),
            PageAction::Connect { resume: true, .. }
        ));
        assert!(matches!(
            page_for(&at("/jellyfin/setup"), &servers, "t"),
            PageAction::Show(html) if html.contains("192.168.1.20:8096")
        ));
        assert_eq!(page_for(&at("/other"), &servers, "t"), PageAction::NotFound);
    }

    #[test]
    fn saving_needs_the_token() {
        let at = |query: &str| format!("streamforge://localhost/jellyfin/save?{query}");

        assert_eq!(
            page_for(&at("servers=10.0.0.2%3A8096&token=wrong"), &[], "secret"),
            PageAction::Forbidden
        );
        assert!(matches!(
            page_for(&at("servers=10.0.0.2%3A8096&token=secret"), &[], "secret"),
            PageAction::Save { servers, .. } if servers == urls(&["http://10.0.0.2:8096/"])
        ));
        assert!(matches!(
            page_for(&at("servers=ftp%3A%2F%2Fx&token=secret"), &[], "secret"),
            PageAction::Show(html) if html.contains("is not a server address")
        ));
    }

    /// The only test that touches the process-wide list (tests run in
    /// parallel, so a second one could see this one's values).
    #[test]
    fn registry_recognises_server_hosts() {
        let list = urls(&["http://192.168.12.177:8096/", "http://100.123.86.14:8096/"]);

        set_servers(&list);

        assert_eq!(servers(), list);
        assert!(is_server_host("192.168.12.177"));
        assert!(is_server_host("100.123.86.14"));
        assert!(!is_server_host("192.168.12.17"));
        assert!(!is_server_host("example.com"));
    }

    #[test]
    fn page_text_is_escaped() {
        assert_eq!(
            escape_html("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }
}
