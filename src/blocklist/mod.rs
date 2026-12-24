//! Ad and tracker blocking with uBlock Origin / EasyList filter lists, on
//! every site the app shows.
//!
//! Ported from Perry (`src/blocklist.rs`), which uses Brave's `adblock`
//! engine the same way: download the lists, build one engine from them,
//! keep the engine on disk so the next start is instant, and ask it about
//! every request the web view makes (src/blocklist/webview.rs, Windows only).
//!
//! Differences from Perry:
//!
//! * The lists are a plain URL list in config.json (`filterLists.lists`,
//!   default [`DEFAULT_LISTS`]) instead of a downloaded index.
//! * The saved engine records which lists built it, so changing the lists
//!   rebuilds it. Perry skipped the cache whenever extra lists were set.
//! * A partly failed download is used but not saved, so the missing list is
//!   tried again on the next start instead of being missing for a week.
//! * Offline, an out-of-date saved engine is used rather than nothing.
//! * Element hiding covers every platform, through one script that picks
//!   the CSS of the site it runs on ([`Blocklist::hiding_script`]).
//! * On Linux, WebKitGTK cannot be asked about each request. There the
//!   lists become WebKit content-blocker rules instead ([`content_rules`]),
//!   which WebKit compiles once and applies itself (src/blocklist/webkit.rs).
//!
//! Scriptlets (`##+js(...)`) are not run, as in Perry. On YouTube the
//! player-data pruning in src/platform/youtube/adblock.js does that job, and
//! on Twitch the `vaft` port in [`crate::twitch_adblock`] does.

#[cfg(target_os = "linux")]
pub mod webkit;
#[cfg(windows)]
pub mod webview;

use crate::http::{HttpClient, HttpError, HttpRequest};
use crate::platform::Platform;
use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// The lists used when config.json names none: EasyList (ads), EasyPrivacy
/// (trackers), and uBlock Origin's own ad and privacy fixes. They are the
/// core of uBlock Origin's defaults, downloaded from their publishers.
pub const DEFAULT_LISTS: &[&str] = &[
    "https://easylist.to/easylist/easylist.txt",
    "https://easylist.to/easylist/easyprivacy.txt",
    "https://ublockorigin.github.io/uAssets/filters/filters.txt",
    "https://ublockorigin.github.io/uAssets/filters/privacy.txt",
];

/// The saved engine's file name, in the app's data folder.
pub const CACHE_FILE: &str = "filter-lists.bin";

/// A saved engine older than this is rebuilt from fresh downloads (list
/// maintainers publish updates several times a week).
pub const CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// How long one list download may take. Lists are a few MB each.
pub const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);

/// The most rules WebKit compiles into one content filter.
pub const MAX_CONTENT_RULES: usize = 150_000;

/// The `id` of the `<style>` element [`Blocklist::hiding_script`] adds.
const HIDING_STYLE_ID: &str = "streamforge-filter-lists";

/// JavaScript that takes the lists' hiding CSS back out of the current page.
pub const REMOVE_HIDING_JS: &str = "document.getElementById('streamforge-filter-lists')?.remove();";

/// What kind of resource a request loads. Filters can be limited to kinds
/// (`$script`, `$image`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    /// A page (top-level navigation).
    Document,
    /// A page inside a frame.
    Subdocument,
    /// JavaScript.
    Script,
    /// CSS.
    Stylesheet,
    /// A picture.
    Image,
    /// A web font.
    Font,
    /// Audio or video.
    Media,
    /// `XMLHttpRequest`.
    Xhr,
    /// `fetch()`.
    Fetch,
    /// A WebSocket.
    WebSocket,
    /// `navigator.sendBeacon` / `<a ping>`.
    Ping,
    /// Anything else.
    Other,
}

impl ResourceKind {
    /// The type name the filter engine understands.
    fn as_filter_type(self) -> &'static str {
        match self {
            ResourceKind::Document => "document",
            ResourceKind::Subdocument => "sub_frame",
            ResourceKind::Script => "script",
            ResourceKind::Stylesheet => "stylesheet",
            ResourceKind::Image => "image",
            ResourceKind::Font => "font",
            ResourceKind::Media => "media",
            // The engine treats fetch() like XHR, as uBlock Origin does.
            ResourceKind::Xhr | ResourceKind::Fetch => "xmlhttprequest",
            ResourceKind::WebSocket => "websocket",
            ResourceKind::Ping => "ping",
            ResourceKind::Other => "other",
        }
    }
}

/// Why no engine could be loaded.
#[derive(Debug, thiserror::Error)]
pub enum BlocklistError {
    /// `filterLists.lists` is empty.
    #[error("no filter lists are configured")]
    NoLists,
    /// Every download failed and there is no saved engine for these lists.
    #[error("none of the {0} filter lists could be downloaded, and none are saved")]
    Unavailable(usize),
}

/// Why one list could not be downloaded.
#[derive(Debug, thiserror::Error)]
enum DownloadError {
    /// No response at all.
    #[error(transparent)]
    Http(#[from] HttpError),
    /// The server answered, but not with the list.
    #[error("the server answered with status {0}")]
    Status(u16),
}

/// Where [`load`] got the engine from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The saved engine, still up to date.
    FreshCache,
    /// Built from downloads; `failed` lists could not be downloaded.
    Network {
        /// How many lists were left out.
        failed: usize,
    },
    /// Nothing could be downloaded, so an out-of-date saved engine is used.
    StaleCache,
}

/// A built filter engine.
pub struct Blocklist {
    engine: Engine,
}

impl std::fmt::Debug for Blocklist {
    // The engine holds tens of thousands of filters; printing them helps no one.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Blocklist { .. }")
    }
}

impl Blocklist {
    /// Build an engine from the text of filter lists.
    ///
    /// # Arguments
    ///
    /// * `lists` - Each list's whole text. Taken by value: the engine
    ///   parses the text in place, so no copy of these megabytes is made.
    ///
    /// # Returns
    ///
    /// The engine. Lines it cannot parse are skipped, as browsers do.
    ///
    /// # Examples
    ///
    /// ```
    /// use streamforge::blocklist::{Blocklist, ResourceKind};
    ///
    /// let blocklist = Blocklist::from_lists(["||ads.example^".to_owned()]);
    /// let page = "https://www.youtube.com/";
    /// assert!(blocklist.should_block("https://ads.example/a.js", page, ResourceKind::Script));
    /// ```
    pub fn from_lists(lists: impl IntoIterator<Item = String>) -> Self {
        let mut filters = FilterSet::new(false);
        for list in lists {
            filters.add_filter_list(list, ParseOptions::default());
        }
        Self {
            engine: Engine::new_with_filter_set(filters),
        }
    }

    /// Whether a request should be blocked.
    ///
    /// # Arguments
    ///
    /// * `url` - What is requested.
    /// * `page_url` - The page making the request (decides first/third party).
    /// * `kind` - What kind of resource it is.
    ///
    /// # Returns
    ///
    /// `true` if a filter blocks it and no exception rule allows it. An
    /// address the engine cannot read is never blocked.
    pub fn should_block(&self, url: &str, page_url: &str, kind: ResourceKind) -> bool {
        Request::new(url, page_url, kind.as_filter_type(), "GET")
            .is_ok_and(|request| self.engine.check_network_request(&request).should_block())
    }

    /// CSS hiding what the lists hide on `page_url`.
    ///
    /// # Arguments
    ///
    /// * `page_url` - The page; its host decides which rules apply.
    ///
    /// # Returns
    ///
    /// One `display: none` rule for every hidden selector, or `None` when
    /// the lists hide nothing there.
    pub fn hiding_css(&self, page_url: &str) -> Option<String> {
        let resources = self.engine.url_cosmetic_resources(page_url);
        if resources.hide_selectors.is_empty() {
            return None;
        }
        // Sorted, so the CSS is the same on every call (a HashSet has no order).
        let mut selectors: Vec<&str> = resources
            .hide_selectors
            .iter()
            .map(String::as_str)
            .collect();
        selectors.sort_unstable();
        Some(format!("{}{{display:none!important}}", selectors.join(",")))
    }

    /// A script that adds the lists' hiding CSS to a page of any platform.
    ///
    /// It carries the CSS of every site in [`Platform::all`] and uses the one
    /// for the host it runs on; elsewhere (sign-in pages, frames of other
    /// sites) it does nothing. It can run before the page has any elements,
    /// and running it twice leaves one `<style>` element.
    ///
    /// # Returns
    ///
    /// The script, or `None` when the lists hide nothing on any platform.
    pub fn hiding_script(&self) -> Option<String> {
        let rules: Vec<(&str, String)> = Platform::all()
            .iter()
            // Sites with a fixed domain only: the lists have no rules for
            // a self-hosted Jellyfin server.
            .filter_map(|p| Some((p.domain()?, self.hiding_css(p.home_url())?)))
            .collect();
        if rules.is_empty() {
            return None;
        }
        // serde_json output is a valid JS literal: [["youtube.com","css"],...].
        let rules = serde_json::to_string(&rules).ok()?;
        Some(
            include_str!("hiding.js")
                .replacen("__RULES__", &rules, 1)
                .replacen("__STYLE_ID__", HIDING_STYLE_ID, 1),
        )
    }

    /// The engine in its compact binary form, for the cache.
    fn to_bytes(&self) -> Vec<u8> {
        self.engine.serialize()
    }

    /// An engine saved with [`Self::to_bytes`]; `None` if the bytes are
    /// corrupt or from another version of the engine.
    fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut engine = Engine::default();
        engine.deserialize(bytes).ok()?;
        Some(Self { engine })
    }
}

/// The lists as WebKit content-blocker rules (the JSON format Safari uses),
/// for WebKitGTK's content filters.
///
/// Blocking and hiding rules come first, then the exceptions, which in that
/// format undo the rules before them: the lists' own, one keeping Twitch's
/// video hosts (see [`crate::twitch_adblock::VIDEO_DOMAINS`]) for the Twitch
/// ad blocker, and one never blocking a site's own pages.
///
/// # Arguments
///
/// * `lists` - Each list's whole text.
///
/// # Returns
///
/// The rules as a JSON array, and how many there are. Past
/// [`MAX_CONTENT_RULES`], the last blocking and hiding rules are left out
/// so the exceptions still fit (logged).
pub fn content_rules(lists: impl IntoIterator<Item = String>) -> (String, usize) {
    content_rules_up_to(lists, MAX_CONTENT_RULES)
}

/// [`content_rules`] with at most `max` rules.
fn content_rules_up_to(lists: impl IntoIterator<Item = String>, max: usize) -> (String, usize) {
    use adblock::content_blocking::{CbAction, CbRule, CbTrigger, CbType};

    // Debug mode keeps each filter's text, which the conversion needs.
    let mut filters = FilterSet::new(true);
    for list in lists {
        filters.add_filter_list(list, ParseOptions::default());
    }
    // `Err` only comes from a set made without debug mode.
    let mut rules = filters
        .into_content_blocking()
        .map(|(rules, _)| rules)
        .unwrap_or_default();
    // WebKit's patterns have no `|`, so one exception per domain.
    let video = crate::twitch_adblock::VIDEO_DOMAINS
        .iter()
        .map(|domain| CbRule {
            trigger: CbTrigger {
                // `r"..."` is a raw string: backslashes are kept as written,
                // like Python's r"...".
                url_filter: format!(r"^https?://([^/]+\.)?{}/", domain.replace('.', r"\.")),
                ..CbTrigger::default()
            },
            action: CbAction {
                typ: CbType::IgnorePreviousRules,
                selector: None,
            },
        });
    // The conversion ends with its exceptions; ours go after them.
    let first_exception = rules
        .iter()
        .position(|rule| rule.action.typ == CbType::IgnorePreviousRules)
        .unwrap_or(rules.len());
    rules.extend(video);
    let excess = rules.len().saturating_sub(max);
    if excess > 0 {
        log::warn!(
            target: "filter-lists",
            "{} rules is more than WebKit takes; leaving out {excess}", rules.len()
        );
        // `drain` removes a range in place, like `del rules[a:b]` in Python.
        rules.drain(first_exception.saturating_sub(excess)..first_exception);
    }
    let count = rules.len();
    // Plain strings and enums: serialising cannot fail.
    let json = serde_json::to_string(&rules).unwrap_or_else(|_| "[]".to_owned());
    (json, count)
}

/// Load the engine for `urls`: the saved one if it is up to date, else built
/// from fresh downloads (made in parallel, then saved). **Blocking**: a few
/// seconds without an up-to-date saved engine, so call it off the UI thread.
///
/// # Arguments
///
/// * `client` - The network ([`crate::http::UreqClient`] in the app).
/// * `urls` - The filter lists to use.
/// * `cache_file` - Where the engine is saved between runs.
///
/// # Returns
///
/// The engine and where it came from. Lists that fail to download are left
/// out (and logged); [`Origin::Network`] says how many.
///
/// # Errors
///
/// Returns [`BlocklistError::NoLists`] when `urls` is empty, and
/// [`BlocklistError::Unavailable`] when nothing downloads and no saved
/// engine for these lists exists.
pub fn load(
    client: &dyn HttpClient,
    urls: &[String],
    cache_file: &Path,
) -> Result<(Blocklist, Origin), BlocklistError> {
    if urls.is_empty() {
        return Err(BlocklistError::NoLists);
    }
    let key = cache_key(urls);
    if is_fresh(cache_file)
        && let Some(blocklist) = read_cache(cache_file, &key)
    {
        return Ok((blocklist, Origin::FreshCache));
    }

    let (lists, failed) = download_all(client, urls);
    if lists.is_empty() {
        return read_cache(cache_file, &key)
            .map(|blocklist| (blocklist, Origin::StaleCache))
            .ok_or(BlocklistError::Unavailable(urls.len()));
    }
    let blocklist = Blocklist::from_lists(lists);
    if failed == 0 {
        write_cache(cache_file, &key, &blocklist.to_bytes());
    }
    Ok((blocklist, Origin::Network { failed }))
}

/// Download every list at once. Downloads wait on the network, not the CPU,
/// so a plain thread each is enough.
///
/// # Returns
///
/// The texts that arrived, and how many lists failed.
fn download_all(client: &dyn HttpClient, urls: &[String]) -> (Vec<String>, usize) {
    // `thread::scope` lets the threads borrow `client` and `urls`: Rust
    // checks that every thread is joined before the scope ends.
    std::thread::scope(|scope| {
        let downloads: Vec<_> = urls
            .iter()
            .map(|url| (url, scope.spawn(move || download(client, url))))
            .collect();
        let mut lists = Vec::with_capacity(urls.len());
        for (url, download) in downloads {
            match download.join() {
                Ok(Ok(text)) => lists.push(text),
                Ok(Err(e)) => log::warn!(target: "filter-lists", "skipping {url}: {e}"),
                Err(_) => log::warn!(target: "filter-lists", "skipping {url}: download crashed"),
            }
        }
        let failed = urls.len() - lists.len();
        (lists, failed)
    })
}

/// Download one list.
fn download(client: &dyn HttpClient, url: &str) -> Result<String, DownloadError> {
    let response = client.send(&HttpRequest::get(url, &[]))?;
    if response.status != 200 {
        return Err(DownloadError::Status(response.status));
    }
    Ok(response.into_text())
}

/// What the saved engine was built from: the list URLs, one per line.
fn cache_key(urls: &[String]) -> String {
    urls.join("\n")
}

/// Whether `file` exists and is younger than [`CACHE_MAX_AGE`].
fn is_fresh(file: &Path) -> bool {
    fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|modified| SystemTime::now().duration_since(modified).ok())
        .is_some_and(|age| age < CACHE_MAX_AGE)
}

/// The saved engine, if `file` holds one built from the lists in `key`.
fn read_cache(file: &Path, key: &str) -> Option<Blocklist> {
    let bytes = fs::read(file).ok()?;
    decode_cache(&bytes, key).and_then(Blocklist::from_bytes)
}

/// Save the engine. A failure only costs a slower next start, so it is
/// logged, not returned.
fn write_cache(file: &Path, key: &str, engine: &[u8]) {
    let written = file
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::write(file, encode_cache(key, engine)));
    if let Err(e) = written {
        log::warn!(target: "filter-lists", "cannot save {}: {e}", file.display());
    }
}

/// The cache file's bytes: the key's length (4 bytes, little-endian), the
/// key, then the engine.
fn encode_cache(key: &str, engine: &[u8]) -> Vec<u8> {
    // A config with gigabytes of list URLs is not a real case; such a key
    // just never matches, so the engine is rebuilt each start.
    let key_len = u32::try_from(key.len()).unwrap_or(u32::MAX);
    let mut bytes = Vec::with_capacity(4 + key.len() + engine.len());
    bytes.extend_from_slice(&key_len.to_le_bytes());
    bytes.extend_from_slice(key.as_bytes());
    bytes.extend_from_slice(engine);
    bytes
}

/// The engine part of a cache file, if the file was written for `key`.
fn decode_cache<'a>(bytes: &'a [u8], key: &str) -> Option<&'a [u8]> {
    // `split_first_chunk` splits off a fixed-size array, like `bytes[:4]`
    // in Python, but returns `None` instead of a shorter slice.
    let (key_len, rest) = bytes.split_first_chunk::<4>()?;
    let key_len = usize::try_from(u32::from_le_bytes(*key_len)).ok()?;
    let (saved_key, engine) = rest.split_at_checked(key_len)?;
    (saved_key == key.as_bytes()).then_some(engine)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Mutex;

    const PAGE: &str = "https://www.youtube.com/watch?v=abc";
    const LIST: &str = "\
||doubleclick.net^
||youtube.com/api/stats/ads$xmlhttprequest
/pagead/*$script
youtube.com##.ytd-promoted-sparkles-web-renderer
twitch.tv##.stream-display-ad
@@||doubleclick.net/allowed^
";

    fn blocklist() -> Blocklist {
        Blocklist::from_lists([LIST.to_owned()])
    }

    /// The rules [`content_rules_up_to`] makes from [`LIST`], as JSON values.
    fn webkit_rules(max: usize) -> Vec<serde_json::Value> {
        let (json, count) = content_rules_up_to([LIST.to_owned()], max);
        let rules: Vec<serde_json::Value> = serde_json::from_str(&json).expect("a JSON array");
        assert_eq!(rules.len(), count);
        rules
    }

    #[test]
    fn webkit_rules_block_hide_and_then_make_exceptions() {
        let rules = webkit_rules(MAX_CONTENT_RULES);
        let kinds: Vec<&str> = rules
            .iter()
            .map(|r| r["action"]["type"].as_str().expect("every rule has a type"))
            .collect();

        assert!(kinds.contains(&"block"));
        assert!(
            rules
                .iter()
                .any(|r| r["action"]["type"] == "css-display-none"
                    && r["action"]["selector"] == ".ytd-promoted-sparkles-web-renderer")
        );
        // Exceptions undo what came before them, so they come last.
        let first_exception = kinds
            .iter()
            .position(|k| *k == "ignore-previous-rules")
            .expect("the lists have an exception");
        assert!(
            kinds[first_exception..]
                .iter()
                .all(|k| *k == "ignore-previous-rules")
        );
        let filters: Vec<&str> = rules
            .iter()
            .filter_map(|r| r["trigger"]["url-filter"].as_str())
            .collect();
        assert!(filters.contains(&r"^https?://([^/]+\.)?ttvnw\.net/"));
        assert!(filters.contains(&r"^https?://([^/]+\.)?live-video\.net/"));
    }

    #[test]
    fn webkit_rules_past_the_limit_keep_the_exceptions() {
        let all = webkit_rules(MAX_CONTENT_RULES);
        let exceptions = all
            .iter()
            .filter(|r| r["action"]["type"] == "ignore-previous-rules")
            .count();

        let capped = webkit_rules(exceptions + 1);

        assert_eq!(capped.len(), exceptions + 1);
        assert_eq!(capped[0], all[0]);
        assert_eq!(capped.last(), all.last());
    }

    #[test]
    fn blocks_matching_requests_only() {
        let b = blocklist();

        let blocked = [
            ("https://ad.doubleclick.net/x.js", ResourceKind::Script),
            (
                "https://www.youtube.com/api/stats/ads?v=2",
                ResourceKind::Xhr,
            ),
            (
                "https://www.youtube.com/api/stats/ads?v=2",
                ResourceKind::Fetch,
            ),
        ];
        let allowed = [
            // `$xmlhttprequest` only: the same address as an image loads.
            (
                "https://www.youtube.com/api/stats/ads?v=2",
                ResourceKind::Image,
            ),
            // Exception rules win.
            ("https://doubleclick.net/allowed", ResourceKind::Script),
            (PAGE, ResourceKind::Document),
            (
                "https://www.youtube.com/youtubei/v1/next",
                ResourceKind::Fetch,
            ),
            ("not a url", ResourceKind::Other),
        ];

        for (url, kind) in blocked {
            assert!(b.should_block(url, PAGE, kind), "{url} as {kind:?}");
        }
        for (url, kind) in allowed {
            assert!(!b.should_block(url, PAGE, kind), "{url} as {kind:?}");
        }
    }

    #[test]
    fn hiding_css_is_per_site() {
        let b = blocklist();

        assert_eq!(
            b.hiding_css(PAGE).as_deref(),
            Some(".ytd-promoted-sparkles-web-renderer{display:none!important}")
        );
        assert_eq!(
            b.hiding_css("https://www.twitch.tv/").as_deref(),
            Some(".stream-display-ad{display:none!important}")
        );
        assert_eq!(b.hiding_css("https://example.com/"), None);
    }

    #[test]
    fn hiding_script_carries_every_platform() {
        let script = blocklist().hiding_script().expect("rules exist");
        crate::js_check::assert_parse(&[("hiding.js", &script)]);

        assert!(script.contains(r#"["youtube.com",".ytd-promoted-sparkles-web-renderer"#));
        assert!(script.contains(r#"["twitch.tv",".stream-display-ad"#));
        assert!(script.contains(HIDING_STYLE_ID));
        assert!(!script.contains("__RULES__") && !script.contains("__STYLE_ID__"));
        assert!(REMOVE_HIDING_JS.contains(HIDING_STYLE_ID));
        assert_eq!(
            Blocklist::from_lists(["||ads.example^".to_owned()]).hiding_script(),
            None
        );
    }

    #[test]
    fn engine_round_trips_through_bytes() {
        let bytes = blocklist().to_bytes();

        let b = Blocklist::from_bytes(&bytes).expect("valid engine");

        assert!(b.should_block(
            "https://ad.doubleclick.net/x.js",
            PAGE,
            ResourceKind::Script
        ));
        assert!(Blocklist::from_bytes(b"garbage").is_none());
    }

    #[test]
    fn cache_files_only_match_their_own_lists() {
        let bytes = encode_cache("a\nb", b"engine");

        assert_eq!(decode_cache(&bytes, "a\nb"), Some(&b"engine"[..]));
        assert_eq!(decode_cache(&bytes, "a"), None);
        assert_eq!(decode_cache(&bytes[..3], "a\nb"), None);
        assert_eq!(decode_cache(&[255, 255, 255, 255], ""), None);
    }

    /// Serves fixed bodies, counts requests, and fails every other address.
    struct FakeWeb {
        pages: HashMap<&'static str, &'static str>,
        hits: Mutex<Vec<String>>,
    }

    impl FakeWeb {
        fn new(pages: &[(&'static str, &'static str)]) -> Self {
            Self {
                pages: pages.iter().copied().collect(),
                hits: Mutex::new(Vec::new()),
            }
        }

        fn hits(&self) -> usize {
            self.hits.lock().expect("lock").len()
        }
    }

    impl HttpClient for FakeWeb {
        fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            self.hits.lock().expect("lock").push(request.url.to_owned());
            match self.pages.get(request.url) {
                Some(body) => Ok(HttpResponse {
                    status: 200,
                    body: body.as_bytes().to_vec(),
                }),
                None if request.url.ends_with("/404") => Ok(HttpResponse {
                    status: 404,
                    body: Vec::new(),
                }),
                None => Err(HttpError::new(std::io::Error::other("offline"))),
            }
        }
    }

    const ADS: &str = "https://lists/ads.txt";
    const TRACKERS: &str = "https://lists/trackers.txt";

    fn web() -> FakeWeb {
        FakeWeb::new(&[
            (ADS, "||doubleclick.net^"),
            (TRACKERS, "||tracker.example^"),
        ])
    }

    fn urls(list: &[&str]) -> Vec<String> {
        list.iter().map(|u| (*u).to_owned()).collect()
    }

    /// A cache path in a fresh temp folder of its own.
    fn cache_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("streamforge_test_blocklist_{name}"));
        let _ = fs::remove_dir_all(&dir);
        dir.join("nested").join(CACHE_FILE)
    }

    fn blocks(b: &Blocklist, url: &str) -> bool {
        b.should_block(url, PAGE, ResourceKind::Script)
    }

    #[test]
    fn downloads_and_saves_every_list() {
        let cache = cache_path("downloads");
        let web = web();

        let (b, origin) = load(&web, &urls(&[ADS, TRACKERS]), &cache).expect("loads");

        assert_eq!(origin, Origin::Network { failed: 0 });
        assert!(blocks(&b, "https://doubleclick.net/"));
        assert!(blocks(&b, "https://tracker.example/"));
        assert_eq!(web.hits(), 2);
        assert!(cache.is_file());
        let _ = fs::remove_dir_all(cache.ancestors().nth(2).expect("temp dir"));
    }

    #[test]
    fn a_fresh_cache_skips_the_network() {
        let cache = cache_path("fresh");
        let lists = urls(&[ADS]);
        load(&web(), &lists, &cache).expect("builds and saves");
        let offline = FakeWeb::new(&[]);

        let (b, origin) = load(&offline, &lists, &cache).expect("from cache");

        assert_eq!(origin, Origin::FreshCache);
        assert!(blocks(&b, "https://doubleclick.net/"));
        assert_eq!(offline.hits(), 0);
        let _ = fs::remove_dir_all(cache.ancestors().nth(2).expect("temp dir"));
    }

    #[test]
    fn changed_lists_ignore_the_cache() {
        let cache = cache_path("changed");
        load(&web(), &urls(&[ADS]), &cache).expect("builds and saves");
        let web = web();

        let (b, origin) = load(&web, &urls(&[TRACKERS]), &cache).expect("loads");

        assert_eq!(origin, Origin::Network { failed: 0 });
        assert!(!blocks(&b, "https://doubleclick.net/"));
        assert!(blocks(&b, "https://tracker.example/"));
        let _ = fs::remove_dir_all(cache.ancestors().nth(2).expect("temp dir"));
    }

    #[test]
    fn a_partial_download_is_used_but_not_saved() {
        let cache = cache_path("partial");
        let web = web();

        let (b, origin) = load(
            &web,
            &urls(&[ADS, "https://lists/404", "https://gone/x"]),
            &cache,
        )
        .expect("loads");

        assert_eq!(origin, Origin::Network { failed: 2 });
        assert!(blocks(&b, "https://doubleclick.net/"));
        assert!(!cache.exists());
    }

    #[test]
    fn offline_falls_back_to_a_stale_cache() {
        let cache = cache_path("stale");
        let lists = urls(&[ADS]);
        let key = cache_key(&lists);
        let engine = Blocklist::from_lists(["||doubleclick.net^".to_owned()]).to_bytes();
        write_cache(&cache, &key, &engine);
        let old = SystemTime::now() - CACHE_MAX_AGE - Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(&cache)
            .and_then(|f| f.set_modified(old))
            .expect("age the cache");
        let offline = FakeWeb::new(&[]);

        let (b, origin) = load(&offline, &lists, &cache).expect("stale cache");

        assert_eq!(origin, Origin::StaleCache);
        assert!(blocks(&b, "https://doubleclick.net/"));
        assert_eq!(offline.hits(), 1);
        let _ = fs::remove_dir_all(cache.ancestors().nth(2).expect("temp dir"));
    }

    #[test]
    fn nothing_loadable_is_an_error() {
        let cache = cache_path("nothing");
        let offline = FakeWeb::new(&[]);

        assert!(matches!(
            load(&offline, &urls(&[ADS]), &cache),
            Err(BlocklistError::Unavailable(1))
        ));
        assert!(matches!(
            load(&offline, &[], &cache),
            Err(BlocklistError::NoLists)
        ));
    }
}
