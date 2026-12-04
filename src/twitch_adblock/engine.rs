//! The ad-blocking logic, independent of WebView2.
//!
//! Port of the worker half of TwitchAdSolutions' `vaft` script
//! (`hookWorkerFetch` + `processM3U8`). The script ran this inside Twitch's
//! video Web Worker by replacing the worker; here src/twitch_adblock/webview.rs
//! intercepts the same requests in WebView2 and hands them to [`Engine`].
//!
//! How Twitch ads are blocked:
//! 1. **Master playlist** ([`Engine::handle_master`]): remember the stream's
//!    qualities, so its variant playlists can be recognised later.
//! 2. **Variant playlist** ([`Engine::handle_variant`]): when it contains an
//!    ad, request the same stream again as a different *player type*
//!    (`embed`, `popout`, `autoplay`), which Twitch often serves without
//!    ads, and return that playlist instead.
//! 3. Ad segments that still get through are recorded, and their requests
//!    are answered with a blank video ([`BLANK_MP4`]).
//! 4. Tell the page what happened ([`PageAction`]): show the "Blocking ads"
//!    banner, and reload or pause/play the player when the ad ends.
//!
//! **Threads and locks.** Requests are handled on the engine's
//! [`WorkerPool`]. No lock is ever held across a network request: a variant
//! playlist is handled in three steps (decide under the stream's lock, search
//! for a backup without it, then store the result under it again). Locks are
//! always taken in the order *stream, then shared*, so they cannot deadlock.

use super::m3u8::{self, AD_SIGNIFIER, PlaylistUrl, Variant};
use super::options::Options;
use super::pool::WorkerPool;
use crate::http::{HttpClient, HttpError, HttpRequest, HttpResponse, Method, UreqClient};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::borrow::{Borrow, Cow};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

/// Served instead of ad segments: a valid, empty MP4 (from the original).
pub const BLANK_MP4: &[u8] = include_bytes!("blank.mp4");

/// Ad segments are remembered this long (`AdSegmentCache` pruning).
const AD_SEGMENT_TTL: Duration = Duration::from_secs(120);

/// A stream whose playlists were not requested for this long is forgotten
/// when another stream is opened (30 minutes, in milliseconds). A watched
/// stream is requested every ~2 s; the margin covers a long pause.
const STREAM_TTL_MS: u64 = 30 * 60 * 1000;

/// Threads for blocking requests. The player keeps one or two playlist
/// requests in flight per stream; four leaves room for a slow backup search.
const WORKER_THREADS: usize = 4;

/// `ed230aa…`: hash of Twitch's persisted `PlaybackAccessToken` query.
const PLAYBACK_ACCESS_TOKEN_HASH: &str =
    "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9";

/// Content type of HLS playlists.
pub const PLAYLIST_CONTENT_TYPE: &str = "application/vnd.apple.mpegurl";

/// What kind of request a URL is, for the interceptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    /// Not ours: let it through untouched.
    Other,
    /// A stream's master playlist.
    Master,
    /// A variant playlist of a known stream.
    Variant,
    /// A segment recognised as an ad: answer with [`BLANK_MP4`].
    AdSegment,
}

/// The response the interceptor gives the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// HTTP status code.
    pub status: u16,
    /// `Content-Type` header value.
    pub content_type: &'static str,
    /// Response body. `Cow` ("clone on write") holds either borrowed bytes
    /// (the built-in blank video, no copy) or an owned buffer (a playlist).
    pub body: Cow<'static, [u8]>,
}

impl Reply {
    fn playlist(text: String) -> Self {
        Self::upstream(200, text)
    }

    fn upstream(status: u16, body: String) -> Self {
        Self {
            status,
            content_type: PLAYLIST_CONTENT_TYPE,
            body: Cow::Owned(body.into_bytes()),
        }
    }

    fn failed(err: &HttpError) -> Self {
        log::warn!(target: "twitch-adblock", "request failed: {err}");
        Self::error(Cow::Owned(err.to_string().into_bytes()))
    }

    /// The engine itself failed (a bug); the player retries the request.
    fn internal_error() -> Self {
        Self::error(Cow::Borrowed(b"ad blocker error"))
    }

    fn error(body: Cow<'static, [u8]>) -> Self {
        Self {
            status: 502,
            content_type: "text/plain",
            body,
        }
    }

    /// The answer to an ad segment: [`BLANK_MP4`], without copying it.
    ///
    /// # Returns
    ///
    /// A `200 video/mp4` reply.
    pub fn blank_video() -> Self {
        Self {
            status: 200,
            content_type: "video/mp4",
            body: Cow::Borrowed(BLANK_MP4),
        }
    }
}

/// Something the page should do (the original's `postMessage` keys).
#[derive(Debug, Clone, PartialEq)]
pub enum PageAction {
    /// `UpdateAdBlockBanner`.
    Banner(Banner),
    /// `ReloadPlayer`.
    ReloadPlayer,
    /// `PauseResumePlayer`.
    PauseResumePlayer,
}

impl PageAction {
    /// JavaScript that performs this action through
    /// src/platform/twitch/adblock.js. Built with serde_json, so the
    /// arguments are always valid literals.
    ///
    /// # Returns
    ///
    /// A script for `evaluate_script`.
    pub fn to_js(&self) -> String {
        match self {
            PageAction::Banner(b) => format!("window.__appTwitchAdblock?.banner({});", json!(b)),
            PageAction::ReloadPlayer => "window.__appTwitchAdblock?.reloadPlayer();".into(),
            PageAction::PauseResumePlayer => {
                "window.__appTwitchAdblock?.pauseResumePlayer();".into()
            }
        }
    }
}

/// State of the "Blocking ads" banner over the player.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Banner {
    /// The ad break is a mid-roll (not a pre-roll).
    pub is_midroll: bool,
    /// An ad break is in progress.
    pub has_ads: bool,
    /// Ad segments are being answered with a blank video.
    pub is_stripping_ad_segments: bool,
    /// How many ad segments were blanked in this break.
    pub num_stripped_ad_segments: u32,
}

impl Banner {
    fn of(info: &StreamInfo) -> PageAction {
        PageAction::Banner(Self {
            is_midroll: info.is_midroll,
            has_ads: info.is_showing_ad,
            is_stripping_ad_segments: info.is_stripping,
            num_stripped_ad_segments: info.num_stripped,
        })
    }
}

/// Headers the page's own Twitch API requests carry, copied by
/// adblock.js so the backup requests look like the page's. All optional.
///
/// Deserialized straight from the bridge's `twitch-session` message
/// (camelCase keys; a missing key is `None`). The two tokens are
/// [`SecretString`]s: their `Debug` output is `[REDACTED]`, so a stray
/// `{:?}` can never write them to the log file.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    /// `Client-ID`.
    pub client_id: Option<String>,
    /// `X-Device-Id`.
    pub device_id: Option<String>,
    /// `Client-Version`.
    pub client_version: Option<String>,
    /// `Client-Session-Id`.
    pub client_session: Option<String>,
    /// `Client-Integrity`.
    pub client_integrity: Option<SecretString>,
    /// `Authorization` (the signed-in user's token).
    pub authorization: Option<SecretString>,
}

/// A Twitch channel login (`jynxzi`), as it appears in usher URLs.
///
/// A "newtype": a `String` wrapped in its own type, so a channel cannot be
/// passed where a URL or a player type is expected (the compiler checks).
/// It costs nothing at run time.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Channel(String);

impl Channel {
    fn as_str(&self) -> &str {
        &self.0
    }
}

/// Lets a `HashMap<Channel, _>` be looked up with a plain `&str`, like
/// `HashMap<String, _>`. Valid because `Channel` hashes and compares exactly
/// like the `String` inside it.
impl Borrow<str> for Channel {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// `Display` is what `format!("{channel}")` uses (Python's `__str__`).
impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A backup player type from `backupPlayerTypes`, parsed once when the
/// engine starts rather than on every backup search.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PlayerType {
    /// The name Twitch knows: `embed`, `popout`, `autoplay`, ...
    name: String,
    /// Configured with the internal `-CACHED` suffix: its master playlist is
    /// fetched once per ad break and never refetched.
    cached: bool,
}

impl PlayerType {
    /// The configuration suffix that sets [`PlayerType::cached`].
    const CACHED_SUFFIX: &str = "-CACHED";

    /// Parse a configured value such as `"embed"` or `"embed-CACHED"`.
    fn parse(configured: &str) -> Self {
        match configured.strip_suffix(Self::CACHED_SUFFIX) {
            Some(name) => Self {
                name: name.to_owned(),
                cached: true,
            },
            None => Self {
                name: configured.to_owned(),
                cached: false,
            },
        }
    }
}

impl fmt::Display for PlayerType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

/// Why one backup player type gave no master playlist. Logged at `debug`
/// level, then the search moves on to the next type.
#[derive(Debug, thiserror::Error)]
enum BackupError {
    /// No complete response (DNS, connect, TLS, timeout).
    #[error(transparent)]
    Http(#[from] HttpError),
    /// Twitch answered, but not with 200.
    #[error("{request} request returned HTTP {status}")]
    UpstreamStatus {
        /// Which request: `"access token"` or `"usher"`.
        request: &'static str,
        /// The HTTP status code.
        status: u16,
    },
    /// The access-token response is not JSON.
    #[error("access token response is not JSON: {0}")]
    BadJson(#[from] serde_json::Error),
    /// The access-token response lacks the signature or the token.
    #[error("access token response has no signature or token")]
    MissingToken,
    /// The usher URL built for the backup does not parse.
    #[error("invalid usher URL: {0}")]
    BadUrl(#[from] url::ParseError),
}

/// One live stream (`StreamInfos[channel]`).
#[derive(Debug)]
struct StreamInfo {
    channel: Channel,
    /// Usher's newer API (`V2API`), as used by this stream's master playlist.
    v2: bool,
    is_showing_ad: bool,
    last_player_reload: Instant,
    /// The master playlist the player was given (`EncodingsM3U8`).
    encodings: String,
    /// HEVC-free copy, see [`m3u8::hevc_free_master`] (`ModifiedM3U8`).
    modified: Option<String>,
    is_using_modified: bool,
    /// `?…` of the usher URL, reused for backup requests (`UsherParams`).
    usher_params: String,
    /// Ad segments already fetched once in this ad break (`RequestedAds`).
    requested_ads: HashSet<String>,
    /// Variant URL → its quality (`Urls`).
    qualities: HashMap<PlaylistUrl, Variant>,
    /// Backup master playlists by player type (`BackupEncodingsM3U8Cache`).
    backup_cache: HashMap<PlayerType, String>,
    active_backup_player_type: Option<PlayerType>,
    is_midroll: bool,
    is_stripping: bool,
    num_stripped: u32,
}

/// A stream's state plus when it was last used. `last_used_ms` is an atomic
/// so it can be updated and read without taking the state's lock.
#[derive(Debug)]
struct Stream {
    state: Mutex<StreamInfo>,
    /// [`Engine::now_ms`] of the latest request for this stream.
    last_used_ms: AtomicU64,
}

impl Stream {
    fn lock(&self) -> MutexGuard<'_, StreamInfo> {
        // A panic while this was locked must not take ad blocking down with
        // it: take the state as it is (`into_inner` ignores the "poison").
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn touch(&self, now_ms: u64) {
        self.last_used_ms.store(now_ms, Ordering::Relaxed);
    }
}

#[derive(Default)]
struct Shared {
    streams: HashMap<Channel, Arc<Stream>>,
    /// Variant URL → its stream (`StreamInfosByUrl`).
    by_url: HashMap<PlaylistUrl, Arc<Stream>>,
    /// Ad segment URL → when it was seen (`AdSegmentCache`).
    ad_segments: HashMap<String, Instant>,
    /// Hosts that served ad segments; the interceptor must watch them.
    ad_hosts: HashSet<String>,
    new_ad_hosts: Vec<String>,
    session: Session,
    /// The page reloaded the player (`HasTriggeredPlayerReload`).
    triggered_reload: bool,
}

/// What a backup search needs from its stream. It is moved out of
/// [`StreamInfo`] so that the stream's lock is free during the search's
/// network requests, and the cache is moved back in afterwards.
struct BackupSearch {
    channel: Channel,
    usher_params: String,
    v2: bool,
    /// The quality the player is on.
    current: Variant,
    /// Right after a player reload: try only one player type.
    minimal: bool,
    /// Taken from, and put back into, [`StreamInfo::backup_cache`].
    cache: HashMap<PlayerType, String>,
}

/// The ad blocker. Shared between the UI thread (which classifies requests)
/// and the worker threads (which handle them), so every method takes `&self`
/// and the state lives behind locks.
pub struct Engine {
    opts: Options,
    /// `opts.backup_player_types`, parsed.
    backup_types: Vec<PlayerType>,
    /// `opts.fallback_player_type`, parsed.
    fallback_type: PlayerType,
    /// Debugging (`SimulatedAdsDepth`): treat every playlist as an ad, and
    /// only accept backup types from this position on (1 = first). Set with
    /// the `STREAMFORGE_SIMULATE_ADS` environment variable; 0 = off.
    simulate_ads_depth: usize,
    enabled: AtomicBool,
    http: Arc<dyn HttpClient>,
    /// `RwLock`: many readers at once (the UI thread's [`Engine::classify`]
    /// runs for every video request) or one writer.
    shared: RwLock<Shared>,
    pool: WorkerPool,
    /// Zero point of [`Engine::now_ms`].
    started: Instant,
}

impl Engine {
    /// Create the engine with the real network client.
    ///
    /// # Arguments
    ///
    /// * `opts` - The `twitch.adblock` settings.
    ///
    /// # Returns
    ///
    /// The engine, with its worker threads running.
    ///
    /// # Errors
    ///
    /// Returns the OS error if the worker threads cannot be started.
    pub fn new(opts: Options) -> io::Result<Self> {
        Self::with_http(opts, Arc::new(UreqClient::default()))
    }

    /// Like [`Engine::new`], with any [`HttpClient`] (tests and benchmarks
    /// pass a fake network).
    ///
    /// # Arguments
    ///
    /// * `opts` - The `twitch.adblock` settings.
    /// * `http` - What performs the requests.
    ///
    /// # Returns
    ///
    /// The engine, with its worker threads running.
    ///
    /// # Errors
    ///
    /// Returns the OS error if the worker threads cannot be started.
    pub fn with_http(opts: Options, http: Arc<dyn HttpClient>) -> io::Result<Self> {
        let simulate_ads_depth = std::env::var("STREAMFORGE_SIMULATE_ADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if simulate_ads_depth > 0 {
            log::info!(target: "twitch-adblock", "simulating ads (depth {simulate_ads_depth})");
        }
        Ok(Self {
            enabled: AtomicBool::new(opts.enabled),
            backup_types: opts
                .backup_player_types
                .iter()
                .map(|t| PlayerType::parse(t))
                .collect(),
            fallback_type: PlayerType::parse(&opts.fallback_player_type),
            opts,
            simulate_ads_depth,
            http,
            shared: RwLock::new(Shared::default()),
            pool: WorkerPool::new("twitch-adblock", WORKER_THREADS)?,
            started: Instant::now(),
        })
    }

    /// Whether ad blocking is on.
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Switch ad blocking on or off (menu bar). Takes effect for the next
    /// request.
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    // A panic on another thread must not take ad blocking down with it, so
    // both accessors ignore lock "poisoning" (see `Stream::lock`).
    fn read_shared(&self) -> RwLockReadGuard<'_, Shared> {
        self.shared.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write_shared(&self) -> RwLockWriteGuard<'_, Shared> {
        self.shared.write().unwrap_or_else(|e| e.into_inner())
    }

    /// Milliseconds since the engine started (a monotonic clock).
    fn now_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Update the copied page headers (`hookFetch`'s `postTwitchWorkerMessage`s).
    ///
    /// # Arguments
    ///
    /// * `session` - Headers seen on the page; `None` fields keep their old
    ///   value.
    pub fn update_session(&self, session: Session) {
        // Keep values the page did not send this time. A generic `fn`
        // (closures cannot be generic) so it takes both `String` and
        // `SecretString` fields.
        fn merge<T>(new: Option<T>, old: &mut Option<T>) {
            if new.is_some() {
                *old = new;
            }
        }
        let mut s = self.write_shared();
        merge(session.client_id, &mut s.session.client_id);
        merge(session.device_id, &mut s.session.device_id);
        merge(session.client_version, &mut s.session.client_version);
        merge(session.client_session, &mut s.session.client_session);
        merge(session.client_integrity, &mut s.session.client_integrity);
        merge(session.authorization, &mut s.session.authorization);
    }

    /// The page reloaded the player (`TriggeredPlayerReload`).
    pub fn player_reloaded(&self) {
        self.write_shared().triggered_reload = true;
    }

    /// Hosts that started serving ad segments since the last call.
    ///
    /// # Returns
    ///
    /// Host names the interceptor should start watching.
    pub fn take_new_ad_hosts(&self) -> Vec<String> {
        std::mem::take(&mut self.write_shared().new_ad_hosts)
    }

    /// Run `job` on the engine's worker threads.
    ///
    /// # Arguments
    ///
    /// * `job` - Typically a call to [`Engine::handle_request`] plus sending
    ///   its result back to the UI thread.
    pub fn run_in_background(&self, job: impl FnOnce() + Send + 'static) {
        self.pool.execute(job);
    }

    /// Fast check on the UI thread: what is this request?
    ///
    /// # Arguments
    ///
    /// * `url` - The request URL.
    ///
    /// # Returns
    ///
    /// How the request must be handled; always [`RequestKind::Other`] while
    /// ad blocking is off.
    pub fn classify(&self, url: &str) -> RequestKind {
        if !self.is_enabled() {
            return RequestKind::Other;
        }
        if is_master_url(url) {
            return RequestKind::Master;
        }
        let s = self.read_shared();
        let url = url.trim_end();
        if s.ad_segments.contains_key(url) {
            RequestKind::AdSegment
        } else if s.by_url.contains_key(url) {
            RequestKind::Variant
        } else {
            RequestKind::Other
        }
    }

    /// Answer one intercepted request (worker thread). Never panics: a panic
    /// while handling it is caught and answered with a 502, so WebView2,
    /// which waits for every deferred request, is always answered.
    ///
    /// # Arguments
    ///
    /// * `kind` - What [`Engine::classify`] said about `url`.
    /// * `url` - The request URL.
    /// * `user_agent` - The page's `User-Agent`, reused for our requests.
    ///
    /// # Returns
    ///
    /// The response for the player, and what the page should do.
    pub fn handle_request(
        &self,
        kind: RequestKind,
        url: &str,
        user_agent: Option<&str>,
    ) -> (Reply, Vec<PageAction>) {
        let handled = panic::catch_unwind(AssertUnwindSafe(|| match kind {
            RequestKind::Master => (self.handle_master(url, user_agent), Vec::new()),
            RequestKind::Variant => self.handle_variant(url, user_agent),
            RequestKind::AdSegment => (Reply::blank_video(), Vec::new()),
            RequestKind::Other => (self.passthrough(url, user_agent), Vec::new()),
        }));
        handled.unwrap_or_else(|_| {
            log::error!(target: "twitch-adblock", "handling {url} panicked");
            (Reply::internal_error(), Vec::new())
        })
    }

    // -------------------------------------------------------------------------
    // Master playlist (`hookWorkerFetch`, the `/channel/hls/` branch)
    // -------------------------------------------------------------------------

    /// Fetch a stream's master playlist and remember its qualities.
    ///
    /// # Arguments
    ///
    /// * `url` - The usher master playlist URL.
    /// * `user_agent` - The page's `User-Agent`.
    ///
    /// # Returns
    ///
    /// The master playlist for the player (the HEVC-free copy while one is
    /// in use), or Twitch's error response.
    pub fn handle_master(&self, url: &str, user_agent: Option<&str>) -> Reply {
        let Some(channel) = channel_from_master_url(url) else {
            return self.passthrough(url, user_agent);
        };
        let v2 = url.contains("/api/v2/");

        // `parent_domains` marks embedded players, which get fake ads.
        let url: Cow<'_, str> = if self.opts.force_access_token_player_type.is_empty() {
            Cow::Borrowed(url)
        } else {
            Cow::Owned(without_query_param(url, "parent_domains"))
        };

        let text = match self.get(&url, user_agent) {
            Ok((200, text)) => text,
            Ok((status, body)) => return Reply::upstream(status, body),
            Err(e) => return Reply::failed(&e),
        };
        let server_time = m3u8::server_time(&text, v2);

        // Reuse what we know about this stream, unless its playlists are
        // gone (the stream restarted).
        let known = self.read_shared().streams.get(&channel).cloned();
        let stream = match known {
            Some(stream) if self.is_current(&stream, &text, user_agent) => stream,
            _ => self.register_stream(&channel, &url, text, v2),
        };
        stream.touch(self.now_ms());

        let mut info = stream.lock();
        info.v2 = v2;
        info.last_player_reload = Instant::now();
        let master = match (&info.modified, info.is_using_modified) {
            (Some(modified), true) => modified,
            _ => &info.encodings,
        };
        Reply::playlist(m3u8::replace_server_time(
            master,
            server_time.as_deref(),
            v2,
        ))
    }

    /// Whether a known stream is still the one `master` describes: its
    /// variant URLs are unchanged (no request needed, the common case when
    /// the player restarts), or its old first variant playlist still loads.
    /// The request is made without holding the stream's lock.
    fn is_current(&self, stream: &Stream, master: &str, user_agent: Option<&str>) -> bool {
        let first_variant = {
            let info = stream.lock();
            if m3u8::same_variant_urls(&info.encodings, master) {
                return true;
            }
            info.encodings
                .lines()
                .find(|l| l.starts_with("https:") && l.trim_end().ends_with(".m3u8"))
                .map(str::to_owned)
        };
        first_variant.is_some_and(|u| matches!(self.get(&u, user_agent), Ok((200, _))))
    }

    /// Remember a newly opened (or restarted) stream and its qualities, and
    /// forget streams that are no longer watched.
    fn register_stream(
        &self,
        channel: &Channel,
        url: &str,
        encodings: String,
        v2: bool,
    ) -> Arc<Stream> {
        let variants = m3u8::variants(&encodings);
        let has_avc = variants.iter().any(|v| !v.is_hevc());
        let has_hevc = variants.iter().any(Variant::is_hevc);
        let modified = if self.opts.always_reload_player_on_ad
            || (has_avc && has_hevc && !self.opts.skip_player_reload_on_hevc)
        {
            m3u8::hevc_free_master(&encodings).or_else(|| {
                (has_avc || self.opts.always_reload_player_on_ad).then(|| encodings.clone())
            })
        } else {
            None
        };
        let usher_params = url::Url::parse(url)
            .ok()
            .and_then(|u| u.query().map(|q| format!("?{q}")))
            .unwrap_or_default();
        let urls = m3u8::variant_urls(&encodings);
        log::info!(target: "twitch-adblock", "watching {channel}: {} qualities", urls.len());

        let now_ms = self.now_ms();
        let stream = Arc::new(Stream {
            state: Mutex::new(StreamInfo {
                channel: channel.clone(),
                v2,
                is_showing_ad: false,
                last_player_reload: Instant::now(),
                encodings,
                modified,
                is_using_modified: false,
                usher_params,
                requested_ads: HashSet::new(),
                qualities: variants.into_iter().map(|v| (v.url.clone(), v)).collect(),
                backup_cache: HashMap::new(),
                active_backup_player_type: None,
                is_midroll: false,
                is_stripping: false,
                num_stripped: 0,
            }),
            last_used_ms: AtomicU64::new(now_ms),
        });
        let mut s = self.write_shared();
        // A restarted stream: its old variant URLs are dead, forget them.
        if let Some(old) = s.streams.insert(channel.clone(), Arc::clone(&stream)) {
            s.by_url.retain(|_, v| !Arc::ptr_eq(v, &old));
        }
        s.by_url
            .extend(urls.into_iter().map(|u| (u, Arc::clone(&stream))));
        prune_streams(&mut s, now_ms);
        stream
    }

    // -------------------------------------------------------------------------
    // Variant playlist (`processM3U8`)
    // -------------------------------------------------------------------------

    /// Fetch a variant playlist and, during an ad break, swap it for an
    /// ad-free backup.
    ///
    /// # Arguments
    ///
    /// * `url` - The variant playlist URL.
    /// * `user_agent` - The page's `User-Agent`.
    ///
    /// # Returns
    ///
    /// The playlist for the player, and what the page should do.
    pub fn handle_variant(&self, url: &str, user_agent: Option<&str>) -> (Reply, Vec<PageAction>) {
        let url = url.trim_end();
        // The shared lock is released at the end of this statement, before
        // any request is made.
        let known = {
            let mut s = self.write_shared();
            let stream = s.by_url.get(url).cloned();
            stream.map(|stream| (stream, std::mem::take(&mut s.triggered_reload)))
        };
        let Some((stream, triggered_reload)) = known else {
            return (self.passthrough(url, user_agent), Vec::new());
        };
        stream.touch(self.now_ms());
        let text = match self.get(url, user_agent) {
            Ok((200, text)) => text,
            Ok((status, body)) => return (Reply::upstream(status, body), Vec::new()),
            Err(e) => return (Reply::failed(&e), Vec::new()),
        };

        let mut actions = Vec::new();
        let mut info = stream.lock();
        if triggered_reload {
            info.last_player_reload = Instant::now();
        }
        if !text.contains(AD_SIGNIFIER) && self.simulate_ads_depth == 0 {
            if info.is_showing_ad {
                self.end_ad(&mut info, &mut actions);
            }
            actions.push(Banner::of(&info));
            return (Reply::playlist(text), actions);
        }

        // 1. Under the lock: update the ad state, take what the search needs.
        let Some(mut search) = self.begin_ad(&mut info, url, &text, user_agent, &mut actions)
        else {
            return (Reply::playlist(text), actions);
        };
        drop(info);
        // 2. No lock held: the search makes up to a few dozen requests.
        let backup = self.find_backup(&mut search, user_agent);
        // 3. Under the lock again: store the outcome.
        let mut info = stream.lock();
        let text = self.finish_ad(&mut info, search, backup, text);
        actions.push(Banner::of(&info));
        (Reply::playlist(text), actions)
    }

    /// An ad is in `playlist`: update the stream's ad state and prepare the
    /// backup search. `None` when the quality is unknown (the ad leaks).
    fn begin_ad(
        &self,
        info: &mut StreamInfo,
        url: &str,
        playlist: &str,
        user_agent: Option<&str>,
        actions: &mut Vec<PageAction>,
    ) -> Option<BackupSearch> {
        info.is_midroll = playlist.contains("\"MIDROLL\"") || playlist.contains("\"midroll\"");
        if !info.is_showing_ad {
            info.is_showing_ad = true;
            actions.push(PageAction::Banner(Banner {
                is_midroll: info.is_midroll,
                has_ads: true,
                is_stripping_ad_segments: false,
                num_stripped_ad_segments: 0,
            }));
        }
        if !info.is_midroll {
            self.consume_one_ad_segment(info, playlist, user_agent);
        }

        let Some(current) = info.qualities.get(url).cloned() else {
            log::warn!(target: "twitch-adblock", "ads will leak: no quality info for {url}");
            return None;
        };
        if ((current.is_hevc() && !self.opts.skip_player_reload_on_hevc)
            || self.opts.always_reload_player_on_ad)
            && info.modified.is_some()
            && !info.is_using_modified
        {
            info.is_using_modified = true;
            info.last_player_reload = Instant::now();
            actions.push(PageAction::ReloadPlayer);
        }
        // Right after a player reload the player sends many requests; trying
        // only one type keeps the backup stream from loading slowly.
        let minimal = info.last_player_reload.elapsed()
            < Duration::from_millis(self.opts.player_reload_minimal_requests_time);
        Some(BackupSearch {
            channel: info.channel.clone(),
            usher_params: info.usher_params.clone(),
            v2: info.v2,
            current,
            minimal,
            // `mem::take` moves the map out and leaves an empty one: no copy.
            cache: std::mem::take(&mut info.backup_cache),
        })
    }

    /// Store a finished backup search and build the playlist for the player.
    fn finish_ad(
        &self,
        info: &mut StreamInfo,
        search: BackupSearch,
        backup: Option<(PlayerType, String)>,
        playlist: String,
    ) -> String {
        info.backup_cache = search.cache;
        let mut playlist = playlist;
        if let Some((player_type, backup)) = backup {
            playlist = backup;
            if info.active_backup_player_type.as_ref() != Some(&player_type) {
                let kind = if info.is_midroll { " midroll " } else { " " };
                log::info!(target: "twitch-adblock", "blocking{kind}ads ({player_type})");
                info.active_backup_player_type = Some(player_type);
            }
        }
        let strip_hevc = search.current.is_hevc() && info.modified.is_some();
        if self.opts.ad_stripping || strip_hevc {
            playlist = self.strip(info, &playlist, strip_hevc);
        }
        playlist
    }

    /// The ad break is over: reset the stream and tell the player.
    fn end_ad(&self, info: &mut StreamInfo, actions: &mut Vec<PageAction>) {
        log::info!(target: "twitch-adblock", "finished blocking ads");
        info.is_showing_ad = false;
        info.is_stripping = false;
        info.num_stripped = 0;
        info.active_backup_player_type = None;
        // The next break has new segment URLs.
        info.requested_ads.clear();
        if info.is_using_modified || self.opts.reload_player_after_ad {
            info.is_using_modified = false;
            info.last_player_reload = Instant::now();
            actions.push(PageAction::ReloadPlayer);
        } else {
            actions.push(PageAction::PauseResumePlayer);
        }
    }

    /// Before a pre-roll: fetch one ad segment per playlist (and discard it),
    /// as a real player would, so Twitch counts the ad as played.
    fn consume_one_ad_segment(
        &self,
        info: &mut StreamInfo,
        playlist: &str,
        user_agent: Option<&str>,
    ) {
        // Each `#EXTINF` tag line is followed by its segment URL.
        let segment = m3u8::line_pairs(playlist).find_map(|(tag, uri)| {
            let uri = uri.trim();
            (tag.starts_with("#EXTINF")
                && !tag.contains(",live")
                && !info.requested_ads.contains(uri))
            .then_some(uri)
        });
        let Some(segment) = segment else { return };
        info.requested_ads.insert(segment.to_owned());
        let (http, segment, user_agent) = (
            Arc::clone(&self.http),
            segment.to_owned(),
            user_agent.map(str::to_owned),
        );
        self.pool.execute(move || {
            let _ = get(http.as_ref(), &segment, user_agent.as_deref());
        });
    }

    /// Try the backup player types in order until one serves this quality
    /// without ads. Returns (player type, its variant playlist).
    fn find_backup(
        &self,
        search: &mut BackupSearch,
        user_agent: Option<&str>,
    ) -> Option<(PlayerType, String)> {
        let types = &self.backup_types;
        if types.is_empty() {
            return None;
        }
        let start = if search.minimal {
            self.opts
                .player_reload_minimal_requests_player_index
                .min(types.len() - 1)
        } else {
            0
        };

        let mut fallback: Option<String> = None;
        for (index, player_type) in types.iter().enumerate().skip(start) {
            // Twice: a cached master whose stream has ads is refetched once.
            for _ in 0..2 {
                let mut fresh = false;
                if !search.cache.contains_key(player_type) {
                    fresh = true;
                    match self.fetch_backup_master(search, player_type, user_agent) {
                        Ok(master) => {
                            search.cache.insert(player_type.clone(), master);
                        }
                        Err(e) => log::debug!(
                            target: "twitch-adblock",
                            "no {player_type} backup for {}: {e}",
                            search.channel
                        ),
                    }
                }
                let stream_url = search
                    .cache
                    .get(player_type)
                    .and_then(|m| m3u8::stream_url_for_resolution(m, &search.current));
                if let Some(Ok((200, playlist))) =
                    stream_url.map(|u| self.get(u.as_str(), user_agent))
                    && !playlist.is_empty()
                {
                    if *player_type == self.fallback_type {
                        fallback = Some(playlist.clone());
                    }
                    let last = index + 1 >= types.len();
                    let simulated_ok =
                        self.simulate_ads_depth == 0 || index + 1 >= self.simulate_ads_depth;
                    if (!playlist.contains(AD_SIGNIFIER) && simulated_ok)
                        || (fallback.is_none() && last)
                    {
                        return Some((player_type.clone(), playlist));
                    }
                    if player_type.cached {
                        break;
                    }
                    if search.minimal {
                        return Some((player_type.clone(), playlist));
                    }
                }
                search.cache.remove(player_type);
                if fresh {
                    break;
                }
            }
        }
        fallback.map(|playlist| (self.fallback_type.clone(), playlist))
    }

    /// Get a fresh access token for `player_type` and the master playlist
    /// it unlocks (`getAccessToken` + the usher request).
    ///
    /// # Errors
    ///
    /// Returns the [`BackupError`] of whichever of the two requests failed.
    fn fetch_backup_master(
        &self,
        search: &BackupSearch,
        player_type: &PlayerType,
        user_agent: Option<&str>,
    ) -> Result<String, BackupError> {
        let token = self.access_token(&search.channel, &player_type.name, user_agent)?;
        let base = format!(
            "https://usher.ttvnw.net/api/{}channel/hls/{}.m3u8{}",
            if search.v2 { "v2/" } else { "" },
            search.channel,
            search.usher_params
        );
        let mut url = url::Url::parse(&base)?;
        set_query_param(&mut url, "sig", &token.signature);
        set_query_param(&mut url, "token", &token.value);
        // `?` here converts the `HttpError` into `BackupError::Http` through
        // the `#[from]` attribute on that variant.
        match self.get(url.as_str(), user_agent)? {
            (200, master) => Ok(master),
            (status, _) => Err(BackupError::UpstreamStatus {
                request: "usher",
                status,
            }),
        }
    }

    /// `PlaybackAccessToken` GraphQL request (`getAccessToken` + `gqlRequest`).
    ///
    /// # Errors
    ///
    /// Returns [`BackupError`] when the request fails, is refused, or its
    /// answer holds no token.
    fn access_token(
        &self,
        channel: &Channel,
        player_type: &str,
        user_agent: Option<&str>,
    ) -> Result<AccessToken, BackupError> {
        let body = json!({
            "operationName": "PlaybackAccessToken",
            "variables": {
                "isLive": true,
                "login": channel.as_str(),
                "isVod": false,
                "vodID": "",
                "playerType": player_type,
                "platform": if player_type == "autoplay" { "android" } else { "web" },
            },
            "extensions": {
                "persistedQuery": { "version": 1, "sha256Hash": PLAYBACK_ACCESS_TOKEN_HASH }
            },
        })
        .to_string();
        let session = {
            let mut s = self.write_shared();
            if s.session.device_id.is_none() {
                s.session.device_id = Some(random_device_id());
            }
            s.session.clone()
        };
        // `expose_secret` is the one deliberate place the tokens are read:
        // they go into the request headers and nowhere else.
        let optional = [
            (
                "Authorization",
                session.authorization.as_ref().map(|t| t.expose_secret()),
            ),
            (
                "Client-Integrity",
                session.client_integrity.as_ref().map(|t| t.expose_secret()),
            ),
            ("Client-Version", session.client_version.as_deref()),
            ("Client-Session-Id", session.client_session.as_deref()),
            ("User-Agent", user_agent),
        ];
        // At most 3 fixed + 5 optional headers: one allocation, no regrowth.
        let mut headers = Vec::with_capacity(3 + optional.len());
        headers.extend([
            (
                "Client-ID",
                session.client_id.as_deref().unwrap_or(&self.opts.client_id),
            ),
            (
                "X-Device-Id",
                session.device_id.as_deref().unwrap_or_default(),
            ),
            ("Content-Type", "text/plain;charset=UTF-8"),
        ]);
        headers.extend(
            optional
                .iter()
                .filter_map(|(name, value)| value.map(|v| (*name, v))),
        );
        let response = self.http.send(&HttpRequest {
            method: Method::Post { body: &body },
            url: "https://gql.twitch.tv/gql",
            headers: &headers,
        })?;
        if response.status != 200 {
            return Err(BackupError::UpstreamStatus {
                request: "access token",
                status: response.status,
            });
        }
        let json: serde_json::Value = serde_json::from_slice(&response.body)?;
        let token = &json["data"]["streamPlaybackAccessToken"];
        let field = |name: &str| {
            token[name]
                .as_str()
                .map(str::to_owned)
                .ok_or(BackupError::MissingToken)
        };
        Ok(AccessToken {
            signature: field("signature")?,
            value: field("value")?,
        })
    }

    /// Record ad segments and neutralise the playlist (`stripAdSegments`).
    fn strip(&self, info: &mut StreamInfo, playlist: &str, strip_all: bool) -> String {
        let stripped = m3u8::strip_ad_segments(playlist, strip_all);
        let now = Instant::now();
        let mut s = self.write_shared();
        for segment in &stripped.ad_segments {
            if s.ad_segments.insert(segment.clone(), now).is_none() {
                info.num_stripped += 1;
            }
            if let Some(host) = url::Url::parse(segment)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                && s.ad_hosts.insert(host.clone())
            {
                s.new_ad_hosts.push(host);
            }
        }
        if !stripped.had_ads {
            info.num_stripped = 0;
        }
        info.is_stripping = stripped.had_ads;
        s.ad_segments
            .retain(|_, seen| seen.elapsed() < AD_SEGMENT_TTL);
        stripped.playlist
    }

    // -------------------------------------------------------------------------
    // HTTP
    // -------------------------------------------------------------------------

    /// GET `url` → (status, body text).
    fn get(&self, url: &str, user_agent: Option<&str>) -> Result<(u16, String), HttpError> {
        let response = get(self.http.as_ref(), url, user_agent)?;
        Ok((response.status, response.into_text()))
    }

    /// Fetch and return unchanged (a request that turned out not to be ours).
    fn passthrough(&self, url: &str, user_agent: Option<&str>) -> Reply {
        match self.get(url, user_agent) {
            Ok((status, body)) => Reply::upstream(status, body),
            Err(e) => Reply::failed(&e),
        }
    }
}

struct AccessToken {
    signature: String,
    value: String,
}

/// GET `url` with the page's `User-Agent`, if known.
fn get(
    http: &dyn HttpClient,
    url: &str,
    user_agent: Option<&str>,
) -> Result<HttpResponse, HttpError> {
    match user_agent {
        Some(user_agent) => http.send(&HttpRequest::get(url, &[("User-Agent", user_agent)])),
        None => http.send(&HttpRequest::get(url, &[])),
    }
}

/// Forget streams not requested for [`STREAM_TTL_MS`], and their variant
/// URLs. Runs when a stream is opened, so its cost is paid rarely.
fn prune_streams(shared: &mut Shared, now_ms: u64) {
    let mut removed = Vec::new();
    shared.streams.retain(|_, stream| {
        let idle_ms = now_ms.saturating_sub(stream.last_used_ms.load(Ordering::Relaxed));
        let keep = idle_ms <= STREAM_TTL_MS;
        if !keep {
            removed.push(Arc::clone(stream));
        }
        keep
    });
    if !removed.is_empty() {
        shared
            .by_url
            .retain(|_, stream| !removed.iter().any(|r| Arc::ptr_eq(r, stream)));
    }
}

/// `https://usher.ttvnw.net/[api/v2/]channel/hls/<channel>.m3u8?...`, but not
/// the small "picture-by-picture" player above chat.
///
/// # Arguments
///
/// * `url` - Any request URL.
///
/// # Returns
///
/// Whether it is a stream's master playlist.
pub fn is_master_url(url: &str) -> bool {
    // Nearly every request is a segment or variant on another host. Parsing
    // allocates, so first a quick, allocation-free look for usher's name
    // (any letter case, as the parser would accept).
    const USHER: &[u8] = b"usher.ttvnw.net";
    if !url
        .as_bytes()
        .windows(USHER.len())
        .any(|w| w.eq_ignore_ascii_case(USHER))
    {
        return false;
    }
    url::Url::parse(url).is_ok_and(|u| {
        u.host_str() == Some("usher.ttvnw.net")
            && u.path().contains("/channel/hls/")
            && u.path().ends_with(".m3u8")
    }) && !url.contains("picture-by-picture")
}

/// `.../channel/hls/somechannel.m3u8` → `somechannel`.
fn channel_from_master_url(url: &str) -> Option<Channel> {
    let parsed = url::Url::parse(url).ok()?;
    let file = parsed.path().rsplit('/').next()?;
    let channel = file.strip_suffix(".m3u8")?;
    (!channel.is_empty()).then(|| Channel(channel.to_owned()))
}

fn without_query_param(url: &str, name: &str) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.to_owned();
    };
    let kept: Vec<(String, String)> = parsed
        .query_pairs()
        .filter(|(k, _)| k != name)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    parsed.query_pairs_mut().clear().extend_pairs(kept);
    parsed.into()
}

fn set_query_param(url: &mut url::Url, name: &str, value: &str) {
    let mut pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != name)
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    pairs.push((name.to_owned(), value.to_owned()));
    url.query_pairs_mut().clear().extend_pairs(pairs);
}

/// 32 random `[a-z0-9]` characters, like the original's `GQLDeviceID`.
fn random_device_id() -> String {
    crate::random::alphanumeric(32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_master_urls() {
        assert!(is_master_url(
            "https://usher.ttvnw.net/api/v2/channel/hls/jynxzi.m3u8?acmb=x&sig=y"
        ));
        assert!(is_master_url(
            "https://usher.ttvnw.net/api/channel/hls/jynxzi.m3u8?sig=y"
        ));
        // The quick pre-check must not reject what the parser accepts.
        assert!(is_master_url(
            "https://USHER.TTVNW.NET/api/channel/hls/jynxzi.m3u8?sig=y"
        ));
        assert!(!is_master_url(
            "https://usher.ttvnw.net/api/channel/hls/jynxzi.m3u8?player_type=picture-by-picture"
        ));
        assert!(!is_master_url(
            "https://use23.playlist.ttvnw.net/v1/playlist/abc.m3u8"
        ));
        assert!(!is_master_url(
            "https://usher.ttvnw.net.evil.example/channel/hls/x.m3u8"
        ));
        assert_eq!(
            channel_from_master_url("https://usher.ttvnw.net/api/v2/channel/hls/jynxzi.m3u8?a=1")
                .as_ref()
                .map(Channel::as_str),
            Some("jynxzi")
        );
    }

    #[test]
    fn query_params() {
        let u = without_query_param(
            "https://usher.ttvnw.net/x.m3u8?a=1&parent_domains=foo&b=2",
            "parent_domains",
        );
        assert_eq!(u, "https://usher.ttvnw.net/x.m3u8?a=1&b=2");
        let mut url = url::Url::parse("https://usher.ttvnw.net/x.m3u8?sig=old&a=1").unwrap();
        set_query_param(&mut url, "sig", "new");
        assert_eq!(url.as_str(), "https://usher.ttvnw.net/x.m3u8?a=1&sig=new");
    }

    #[test]
    fn device_ids_look_right() {
        let id = random_device_id();
        assert_eq!(id.len(), 32);
        assert!(
            id.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
    }

    #[test]
    fn disabled_engine_ignores_everything() {
        let engine = Engine::new(Options {
            enabled: false,
            ..Options::default()
        })
        .expect("start engine");
        assert_eq!(
            engine.classify("https://usher.ttvnw.net/api/v2/channel/hls/x.m3u8"),
            RequestKind::Other
        );
        engine.set_enabled(true);
        assert_eq!(
            engine.classify("https://usher.ttvnw.net/api/v2/channel/hls/x.m3u8"),
            RequestKind::Master
        );
        assert_eq!(
            engine.classify("https://use23.playlist.ttvnw.net/v1/playlist/unknown.m3u8"),
            RequestKind::Other
        );
    }

    #[test]
    fn page_actions_are_safe_js() {
        let js = PageAction::Banner(Banner {
            is_midroll: true,
            has_ads: true,
            is_stripping_ad_segments: false,
            num_stripped_ad_segments: 2,
        })
        .to_js();
        assert_eq!(
            js,
            r#"window.__appTwitchAdblock?.banner({"hasAds":true,"isMidroll":true,"isStrippingAdSegments":false,"numStrippedAdSegments":2});"#
        );
    }

    #[test]
    fn blank_video_is_an_mp4() {
        assert_eq!(&BLANK_MP4[4..8], b"ftyp");
    }

    // ---------------------------------------------------------------------
    // Behaviour tests against a scripted Twitch (no network)
    // ---------------------------------------------------------------------

    use crate::http::HttpResponse;
    use std::sync::atomic::AtomicU32;
    use std::sync::{OnceLock, Weak};

    const CHANNEL: &str = "streamer";
    const MASTER_URL: &str = "https://usher.ttvnw.net/api/v2/channel/hls/streamer.m3u8\
                              ?sig=s&token=t&parent_domains=example.com";
    const BACKUP_TYPES: [&str; 3] = ["embed", "popout", "autoplay"];
    const NO_ADS: Banner = Banner {
        is_midroll: false,
        has_ads: false,
        is_stripping_ad_segments: false,
        num_stripped_ad_segments: 0,
    };

    /// URL of a main variant playlist: `<channel>-<generation>-<height>`.
    /// The generation changes when the stream restarts.
    fn variant_url(channel: &str, generation: u32, height: u32) -> String {
        format!("https://use1.playlist.ttvnw.net/v1/playlist/{channel}-{generation}-{height}.m3u8")
    }

    /// A master playlist with 720p60 and 480p30 variants named `<prefix>-<height>`.
    fn master_playlist(prefix: &str) -> String {
        format!(
            "#EXTM3U\n\
             #EXT-X-SESSION-DATA:DATA-ID=\"SERVER-TIME\",VALUE=\"1792807122.44\"\n\
             #EXT-X-STREAM-INF:BANDWIDTH=3422999,RESOLUTION=1280x720,\
             CODECS=\"avc1.4D401F,mp4a.40.2\",FRAME-RATE=60.000\n\
             https://use1.playlist.ttvnw.net/v1/playlist/{prefix}-720.m3u8\n\
             #EXT-X-STREAM-INF:BANDWIDTH=1427999,RESOLUTION=852x480,\
             CODECS=\"avc1.4D401F,mp4a.40.2\",FRAME-RATE=30.000\n\
             https://use1.playlist.ttvnw.net/v1/playlist/{prefix}-480.m3u8\n"
        )
    }

    /// A variant playlist in an ad break; `source` marks who served it.
    fn ad_playlist(source: &str) -> String {
        format!(
            "#EXTM3U\n#X-SOURCE:{source}\n\
             #EXT-X-DATERANGE:ID=\"stitched-ad-1\",CLASS=\"twitch-stitched-ad\"\n\
             #EXTINF:2.000,\nhttps://edge.ttvnw.net/{source}-ad1.ts\n\
             #EXTINF:2.000,live\nhttps://edge.ttvnw.net/{source}-live1.ts\n"
        )
    }

    /// A variant playlist without ads; `source` marks who served it.
    fn clean_playlist(source: &str) -> String {
        format!(
            "#EXTM3U\n#X-SOURCE:{source}\n\
             #EXTINF:2.000,live\nhttps://edge.ttvnw.net/{source}-live1.ts\n"
        )
    }

    /// A scripted Twitch: usher (master playlists), GQL (access tokens) and
    /// the playlist servers. Tests change what it serves while they run.
    #[derive(Default)]
    struct FakeTwitch {
        /// Main variant playlists are in an ad break.
        main_has_ad: AtomicBool,
        /// Bumped when the stream restarts; older variant URLs answer 404.
        generation: AtomicU32,
        /// Backup player types whose playlists are in an ad break too.
        backups_with_ads: Mutex<HashSet<String>>,
        /// Every request, as `GET <url>` or `POST <url> <playerType>`.
        requests: Mutex<Vec<String>>,
        /// The engine under test, to look at it from inside a request.
        engine: OnceLock<Weak<Engine>>,
        /// A backup request ran while its stream's lock was held.
        lock_held_during_request: AtomicBool,
    }

    impl FakeTwitch {
        fn requests(&self) -> Vec<String> {
            self.requests.lock().expect("requests lock").clone()
        }

        fn set_backups_with_ads(&self, player_types: &[&str]) {
            let mut set = self.backups_with_ads.lock().expect("backups lock");
            set.extend(player_types.iter().map(|t| (*t).to_owned()));
        }

        /// Record whether the stream's lock is held right now (called while
        /// the engine waits for a backup request).
        fn note_lock_state(&self) {
            if let Some(engine) = self.engine.get().and_then(Weak::upgrade)
                && stream_is_locked(&engine, CHANNEL)
            {
                self.lock_held_during_request.store(true, Ordering::SeqCst);
            }
        }

        fn gql(&self, url: &str, body: &str) -> HttpResponse {
            let json: serde_json::Value = serde_json::from_str(body).expect("GQL body is JSON");
            let player_type = json["variables"]["playerType"].as_str().unwrap_or_default();
            self.requests
                .lock()
                .expect("requests lock")
                .push(format!("POST {url} {player_type}"));
            self.note_lock_state();
            let token = json!({ "data": { "streamPlaybackAccessToken": {
                "signature": format!("sig-{player_type}"),
                "value": format!("tok-{player_type}"),
            } } });
            ok(token.to_string())
        }

        fn usher(&self, url: &str) -> HttpResponse {
            let parsed = url::Url::parse(url).expect("usher URL");
            let token = parsed
                .query_pairs()
                .find(|(k, _)| k == "token")
                .map(|(_, v)| v);
            match token.as_deref().and_then(|t| t.strip_prefix("tok-")) {
                Some(player_type) => ok(master_playlist(&format!("backup-{player_type}"))),
                None => {
                    let channel = channel_from_master_url(url).expect("channel in URL");
                    let generation = self.generation.load(Ordering::SeqCst);
                    ok(master_playlist(&format!("{channel}-{generation}")))
                }
            }
        }

        fn variant(&self, name: &str) -> HttpResponse {
            if let Some(rest) = name.strip_prefix("backup-") {
                let player_type = rest.split('-').next().unwrap_or_default();
                let with_ads = self.backups_with_ads.lock().expect("backups lock");
                return ok(if with_ads.contains(player_type) {
                    ad_playlist(player_type)
                } else {
                    clean_playlist(player_type)
                });
            }
            let generation = self.generation.load(Ordering::SeqCst).to_string();
            let current = name.split('-').nth(1) == Some(generation.as_str());
            match (current, self.main_has_ad.load(Ordering::SeqCst)) {
                (false, _) => HttpResponse {
                    status: 404,
                    body: Vec::new(),
                },
                (true, true) => ok(ad_playlist("main")),
                (true, false) => ok(clean_playlist("main")),
            }
        }
    }

    impl HttpClient for FakeTwitch {
        fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            let url = request.url;
            if let Method::Post { body } = request.method {
                return Ok(self.gql(url, body));
            }
            self.requests
                .lock()
                .expect("requests lock")
                .push(format!("GET {url}"));
            if url.starts_with("https://usher.ttvnw.net/") {
                return Ok(self.usher(url));
            }
            if let Some(name) = url.strip_prefix("https://use1.playlist.ttvnw.net/v1/playlist/") {
                return Ok(self.variant(name));
            }
            Ok(HttpResponse {
                status: 404,
                body: Vec::new(),
            })
        }
    }

    fn ok(text: String) -> HttpResponse {
        HttpResponse {
            status: 200,
            body: text.into_bytes(),
        }
    }

    fn text(reply: &Reply) -> String {
        String::from_utf8_lossy(&reply.body).into_owned()
    }

    /// Whether `channel`'s stream state is locked at this moment.
    fn stream_is_locked(engine: &Engine, channel: &str) -> bool {
        let stream = engine
            .read_shared()
            .streams
            .get(channel)
            .cloned()
            .expect("stream registered");
        stream.state.try_lock().is_err()
    }

    /// An engine on a fresh fake Twitch, with the "minimal requests after a
    /// player reload" shortcut off so every backup type is tried.
    fn engine_on(fake: &Arc<FakeTwitch>) -> Arc<Engine> {
        let opts = Options {
            player_reload_minimal_requests_time: 0,
            ..Options::default()
        };
        // `fake.clone()` copies the Arc pointer, not the fake; the engine
        // sees it as an `Arc<dyn HttpClient>`.
        let engine = Arc::new(Engine::with_http(opts, fake.clone()).expect("start engine"));
        fake.engine
            .set(Arc::downgrade(&engine))
            .expect("engine set once");
        engine
    }

    /// A fake Twitch and an engine that has opened [`CHANNEL`].
    fn open_stream() -> (Arc<FakeTwitch>, Arc<Engine>) {
        let fake = Arc::new(FakeTwitch::default());
        let engine = engine_on(&fake);
        assert_eq!(engine.handle_master(MASTER_URL, None).status, 200);
        (fake, engine)
    }

    #[test]
    fn master_registers_the_stream() {
        let (fake, engine) = open_stream();

        let reply = engine.handle_master(MASTER_URL, None);

        assert!(text(&reply).contains("streamer-0-720.m3u8"));
        assert_eq!(
            engine.classify(&variant_url(CHANNEL, 0, 720)),
            RequestKind::Variant
        );
        assert_eq!(
            engine.classify(&variant_url(CHANNEL, 0, 480)),
            RequestKind::Variant
        );
        // The embedded-player marker is dropped before asking Twitch.
        assert!(
            fake.requests()
                .iter()
                .all(|r| !r.contains("parent_domains"))
        );
    }

    #[test]
    fn clean_playlists_pass_through() {
        let (_fake, engine) = open_stream();

        let (reply, actions) = engine.handle_variant(&variant_url(CHANNEL, 0, 720), None);

        assert_eq!(text(&reply), clean_playlist("main"));
        assert_eq!(actions, vec![PageAction::Banner(NO_ADS)]);
    }

    #[test]
    fn ads_are_replaced_by_an_ad_free_backup() {
        let (fake, engine) = open_stream();
        fake.main_has_ad.store(true, Ordering::SeqCst);

        let (reply, actions) = engine.handle_variant(&variant_url(CHANNEL, 0, 720), None);

        let body = text(&reply);
        assert!(body.contains("#X-SOURCE:embed") && !body.contains(AD_SIGNIFIER));
        assert_eq!(
            actions.first(),
            Some(&PageAction::Banner(Banner {
                has_ads: true,
                ..NO_ADS
            }))
        );
        assert!(
            fake.requests()
                .contains(&"POST https://gql.twitch.tv/gql embed".to_owned())
        );
    }

    #[test]
    fn the_player_reloads_when_the_ad_ends() {
        let (fake, engine) = open_stream();
        let url = variant_url(CHANNEL, 0, 720);
        fake.main_has_ad.store(true, Ordering::SeqCst);
        engine.handle_variant(&url, None);
        fake.main_has_ad.store(false, Ordering::SeqCst);

        let (reply, actions) = engine.handle_variant(&url, None);

        assert_eq!(text(&reply), clean_playlist("main"));
        assert_eq!(
            actions,
            vec![PageAction::ReloadPlayer, PageAction::Banner(NO_ADS)]
        );
    }

    #[test]
    fn falls_back_and_blanks_ads_when_every_backup_has_them() {
        let (fake, engine) = open_stream();
        fake.set_backups_with_ads(&BACKUP_TYPES);
        fake.main_has_ad.store(true, Ordering::SeqCst);

        let (reply, _) = engine.handle_variant(&variant_url(CHANNEL, 0, 720), None);

        assert!(text(&reply).contains("#X-SOURCE:embed"));
        assert_eq!(
            engine.classify("https://edge.ttvnw.net/embed-ad1.ts"),
            RequestKind::AdSegment
        );
    }

    #[test]
    fn reopening_an_unchanged_stream_makes_no_extra_request() {
        let (fake, engine) = open_stream();
        let before = fake.requests().len();

        engine.handle_master(MASTER_URL, None);

        // Only the master playlist itself: no liveness check of a variant.
        let new_requests = &fake.requests()[before..];
        assert_eq!(new_requests.len(), 1, "{new_requests:?}");
        assert!(new_requests[0].contains("usher.ttvnw.net"));
    }

    #[test]
    fn a_restarted_stream_forgets_its_old_variants() {
        let (fake, engine) = open_stream();
        fake.generation.store(1, Ordering::SeqCst);

        engine.handle_master(MASTER_URL, None);

        assert_eq!(
            engine.classify(&variant_url(CHANNEL, 1, 720)),
            RequestKind::Variant
        );
        assert_eq!(
            engine.classify(&variant_url(CHANNEL, 0, 720)),
            RequestKind::Other
        );
    }

    #[test]
    fn each_stream_keeps_its_own_api_version() {
        let (fake, engine) = open_stream();
        // A second stream on the older usher API, opened last.
        engine.handle_master(
            "https://usher.ttvnw.net/api/channel/hls/other.m3u8?sig=s",
            None,
        );
        fake.main_has_ad.store(true, Ordering::SeqCst);

        engine.handle_variant(&variant_url(CHANNEL, 0, 720), None);

        assert!(fake.requests().iter().any(|r| {
            r.starts_with("GET https://usher.ttvnw.net/api/v2/channel/hls/streamer.m3u8")
                && r.contains("token=tok-embed")
        }));
    }

    #[test]
    fn backup_requests_do_not_hold_the_stream_lock() {
        let (fake, engine) = open_stream();
        fake.main_has_ad.store(true, Ordering::SeqCst);

        engine.handle_variant(&variant_url(CHANNEL, 0, 720), None);

        assert!(fake.requests().iter().any(|r| r.starts_with("POST ")));
        assert!(!fake.lock_held_during_request.load(Ordering::SeqCst));
    }

    #[test]
    fn an_ad_break_end_forgets_its_consumed_segments() {
        let (fake, engine) = open_stream();
        let url = variant_url(CHANNEL, 0, 720);
        fake.main_has_ad.store(true, Ordering::SeqCst);
        engine.handle_variant(&url, None);
        let stream = engine
            .read_shared()
            .streams
            .get(CHANNEL)
            .cloned()
            .expect("stream");
        assert_eq!(stream.lock().requested_ads.len(), 1);
        fake.main_has_ad.store(false, Ordering::SeqCst);

        engine.handle_variant(&url, None);

        assert!(stream.lock().requested_ads.is_empty());
    }

    #[test]
    fn idle_streams_are_forgotten() {
        let (_fake, engine) = open_stream();
        let stream = engine
            .read_shared()
            .streams
            .get(CHANNEL)
            .cloned()
            .expect("stream");
        stream.touch(0);

        prune_streams(&mut engine.write_shared(), STREAM_TTL_MS + 1);

        assert!(engine.read_shared().streams.is_empty());
        assert_eq!(
            engine.classify(&variant_url(CHANNEL, 0, 720)),
            RequestKind::Other
        );
    }

    #[test]
    fn recently_used_streams_are_kept() {
        let (_fake, engine) = open_stream();
        let stream = engine
            .read_shared()
            .streams
            .get(CHANNEL)
            .cloned()
            .expect("stream");
        stream.touch(1_000);

        prune_streams(&mut engine.write_shared(), 1_000 + STREAM_TTL_MS);

        assert_eq!(
            engine.classify(&variant_url(CHANNEL, 0, 720)),
            RequestKind::Variant
        );
    }

    /// A network that panics: stands in for any bug inside the engine.
    struct PanickingHttp;

    impl HttpClient for PanickingHttp {
        fn send(&self, _request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            panic!("simulated bug");
        }
    }

    #[test]
    fn a_panic_while_handling_still_answers_the_request() {
        let engine =
            Engine::with_http(Options::default(), Arc::new(PanickingHttp)).expect("start engine");

        let (reply, actions) = engine.handle_request(RequestKind::Master, MASTER_URL, None);

        assert_eq!(reply.status, 502);
        assert!(actions.is_empty());
    }

    #[test]
    fn ad_segments_are_answered_without_the_network() {
        let engine =
            Engine::with_http(Options::default(), Arc::new(PanickingHttp)).expect("start engine");

        let (reply, _) =
            engine.handle_request(RequestKind::AdSegment, "https://edge.ttvnw.net/a.ts", None);

        assert_eq!((reply.status, reply.content_type), (200, "video/mp4"));
        // `Cow::Borrowed`: the built-in video is served without copying it.
        assert!(matches!(reply.body, Cow::Borrowed(BLANK_MP4)));
    }

    #[test]
    fn background_jobs_run_on_the_pool() {
        let (_fake, engine) = open_stream();
        let (done, finished) = crossbeam_channel::unbounded();

        engine.run_in_background(move || done.send(()).expect("report"));

        assert!(finished.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn player_types_parse_the_cached_suffix() {
        assert_eq!(
            PlayerType::parse("embed-CACHED"),
            PlayerType {
                name: "embed".into(),
                cached: true
            }
        );
        assert_eq!(
            PlayerType::parse("popout"),
            PlayerType {
                name: "popout".into(),
                cached: false
            }
        );
    }

    #[test]
    fn session_tokens_never_reach_debug_output() {
        let session: Session = serde_json::from_str(
            r#"{"deviceId":"dev","authorization":"OAuth hunter2","clientIntegrity":"v4.x"}"#,
        )
        .expect("parse session");

        let printed = format!("{session:?}");

        assert_eq!(session.device_id.as_deref(), Some("dev"));
        assert!(!printed.contains("hunter2") && !printed.contains("v4.x"));
    }

    #[test]
    fn a_session_update_keeps_values_it_does_not_resend() {
        let engine =
            Engine::with_http(Options::default(), Arc::new(PanickingHttp)).expect("start engine");
        engine.update_session(Session {
            authorization: Some("OAuth first".into()),
            client_version: Some("v1".into()),
            ..Session::default()
        });

        engine.update_session(Session {
            client_version: Some("v2".into()),
            ..Session::default()
        });

        let shared = engine.read_shared();
        let token = shared
            .session
            .authorization
            .as_ref()
            .map(|t| t.expose_secret());
        assert_eq!(token, Some("OAuth first"));
        assert_eq!(shared.session.client_version.as_deref(), Some("v2"));
    }

    /// A network that answers every request with the same response, and
    /// records the headers of the last one.
    struct CannedHttp {
        status: u16,
        body: &'static str,
        last_headers: Mutex<Vec<(String, String)>>,
    }

    impl CannedHttp {
        fn new(status: u16, body: &'static str) -> Arc<Self> {
            Arc::new(Self {
                status,
                body,
                last_headers: Mutex::new(Vec::new()),
            })
        }
    }

    impl HttpClient for CannedHttp {
        fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            *self.last_headers.lock().expect("headers lock") = request
                .headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect();
            Ok(HttpResponse {
                status: self.status,
                body: self.body.as_bytes().to_vec(),
            })
        }
    }

    fn token_from(http: Arc<CannedHttp>) -> Result<AccessToken, BackupError> {
        let engine = Engine::with_http(Options::default(), http).expect("start engine");
        engine.access_token(&Channel("streamer".into()), "embed", None)
    }

    #[test]
    fn access_token_errors_say_what_went_wrong() {
        assert!(matches!(
            token_from(CannedHttp::new(403, "")),
            Err(BackupError::UpstreamStatus {
                request: "access token",
                status: 403
            })
        ));
        assert!(matches!(
            token_from(CannedHttp::new(200, "<html>")),
            Err(BackupError::BadJson(_))
        ));
        assert!(matches!(
            token_from(CannedHttp::new(200, r#"{"data":{}}"#)),
            Err(BackupError::MissingToken)
        ));
    }

    #[test]
    fn access_token_sends_the_page_authorization() {
        let http = CannedHttp::new(
            200,
            r#"{"data":{"streamPlaybackAccessToken":{"signature":"s","value":"v"}}}"#,
        );
        let engine = Engine::with_http(Options::default(), http.clone()).expect("start engine");
        engine.update_session(Session {
            authorization: Some("OAuth abc".into()),
            ..Session::default()
        });

        let token = engine
            .access_token(&Channel("streamer".into()), "embed", None)
            .expect("token");

        assert_eq!((token.signature.as_str(), token.value.as_str()), ("s", "v"));
        let headers = http.last_headers.lock().expect("headers lock");
        assert!(
            headers
                .iter()
                .any(|(k, v)| k == "Authorization" && v == "OAuth abc")
        );
    }
}
