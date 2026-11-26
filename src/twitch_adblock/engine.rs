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
//! Everything blocking (network) runs on background threads. Locks are never
//! held across a request, except a stream's own lock while its playlist is
//! being processed (the original processed each playlist in turn too).

use super::m3u8::{self, AD_SIGNIFIER, Variant};
use super::options::Options;
use serde::Serialize;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Served instead of ad segments: a valid, empty MP4 (from the original).
pub const BLANK_MP4: &[u8] = include_bytes!("blank.mp4");

/// Ad segments are remembered this long (`AdSegmentCache` pruning).
const AD_SEGMENT_TTL: Duration = Duration::from_secs(120);

/// `ed230aa…`: hash of Twitch's persisted `PlaybackAccessToken` query.
const PLAYBACK_ACCESS_TOKEN_HASH: &str =
    "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9";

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
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl Reply {
    fn playlist(text: String) -> Self {
        Self {
            status: 200,
            content_type: "application/vnd.apple.mpegurl",
            body: text.into_bytes(),
        }
    }
    fn upstream(status: u16, body: String) -> Self {
        Self {
            status,
            content_type: "application/vnd.apple.mpegurl",
            body: body.into_bytes(),
        }
    }
    fn failed(err: &str) -> Self {
        log::warn!(target: "twitch-adblock", "request failed: {err}");
        Self {
            status: 502,
            content_type: "text/plain",
            body: err.as_bytes().to_vec(),
        }
    }
    pub fn blank_video() -> Self {
        Self {
            status: 200,
            content_type: "video/mp4",
            body: BLANK_MP4.to_vec(),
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

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Banner {
    pub is_midroll: bool,
    pub has_ads: bool,
    pub is_stripping_ad_segments: bool,
    pub num_stripped_ad_segments: u32,
}

/// Headers the page's own Twitch API requests carry, copied by
/// adblock.js so the backup requests look like the page's. All optional.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Session {
    pub client_id: Option<String>,
    pub device_id: Option<String>,
    pub client_version: Option<String>,
    pub client_session: Option<String>,
    pub client_integrity: Option<String>,
    pub authorization: Option<String>,
}

/// One live stream (`StreamInfos[channel]`).
#[derive(Debug)]
struct StreamInfo {
    channel: String,
    is_showing_ad: bool,
    last_player_reload: Instant,
    /// The master playlist the player was given (`EncodingsM3U8`).
    encodings: String,
    /// HEVC-free copy, see [`m3u8::hevc_free_master`] (`ModifiedM3U8`).
    modified: Option<String>,
    is_using_modified: bool,
    /// `?…` of the usher URL, reused for backup requests (`UsherParams`).
    usher_params: String,
    /// Ad segments already fetched once (`RequestedAds`).
    requested_ads: HashSet<String>,
    /// Variant URL → its quality (`Urls`).
    qualities: HashMap<String, Variant>,
    /// Backup master playlists by player type (`BackupEncodingsM3U8Cache`).
    backup_cache: HashMap<String, String>,
    active_backup_player_type: Option<String>,
    is_midroll: bool,
    is_stripping: bool,
    num_stripped: u32,
}

#[derive(Default)]
struct Shared {
    streams: HashMap<String, Arc<Mutex<StreamInfo>>>,
    /// Variant URL → its stream (`StreamInfosByUrl`).
    by_url: HashMap<String, Arc<Mutex<StreamInfo>>>,
    /// Ad segment URL → when it was seen (`AdSegmentCache`).
    ad_segments: HashMap<String, Instant>,
    /// Hosts that served ad segments; the interceptor must watch them.
    ad_hosts: HashSet<String>,
    new_ad_hosts: Vec<String>,
    session: Session,
    /// Usher's newer API (`V2API`).
    v2: bool,
    /// The page reloaded the player (`HasTriggeredPlayerReload`).
    triggered_reload: bool,
}

pub struct Engine {
    opts: Options,
    /// Debugging (`SimulatedAdsDepth`): treat every playlist as an ad, and
    /// only accept backup types from this position on (1 = first). Set with
    /// the `AI_YOUTUBE_TWITCH_SIMULATE_ADS` environment variable; 0 = off.
    simulate_ads_depth: usize,
    enabled: AtomicBool,
    http: ureq::Agent,
    shared: Mutex<Shared>,
}

impl Engine {
    pub fn new(opts: Options) -> Self {
        let http = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(Duration::from_secs(10)))
                .build(),
        );
        let enabled = AtomicBool::new(opts.enabled);
        let simulate_ads_depth = std::env::var("AI_YOUTUBE_TWITCH_SIMULATE_ADS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        if simulate_ads_depth > 0 {
            log::info!(target: "twitch-adblock", "simulating ads (depth {simulate_ads_depth})");
        }
        Self {
            opts,
            simulate_ads_depth,
            enabled,
            http,
            shared: Mutex::new(Shared::default()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, on: bool) {
        self.enabled.store(on, Ordering::Relaxed);
    }

    fn shared(&self) -> std::sync::MutexGuard<'_, Shared> {
        // A panic on another thread must not take ad blocking down with it.
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Update the copied page headers (`hookFetch`'s `postTwitchWorkerMessage`s).
    pub fn update_session(&self, session: Session) {
        let mut s = self.shared();
        // Keep values the page did not send this time.
        let merge = |new: Option<String>, old: &mut Option<String>| {
            if new.is_some() {
                *old = new;
            }
        };
        merge(session.client_id, &mut s.session.client_id);
        merge(session.device_id, &mut s.session.device_id);
        merge(session.client_version, &mut s.session.client_version);
        merge(session.client_session, &mut s.session.client_session);
        merge(session.client_integrity, &mut s.session.client_integrity);
        merge(session.authorization, &mut s.session.authorization);
    }

    /// The page reloaded the player (`TriggeredPlayerReload`).
    pub fn player_reloaded(&self) {
        self.shared().triggered_reload = true;
    }

    /// Hosts that started serving ad segments since the last call.
    pub fn take_new_ad_hosts(&self) -> Vec<String> {
        std::mem::take(&mut self.shared().new_ad_hosts)
    }

    /// Fast check on the UI thread: what is this request?
    pub fn classify(&self, url: &str) -> RequestKind {
        if !self.is_enabled() {
            return RequestKind::Other;
        }
        if is_master_url(url) {
            return RequestKind::Master;
        }
        let s = self.shared();
        let url = url.trim_end();
        if s.ad_segments.contains_key(url) {
            RequestKind::AdSegment
        } else if s.by_url.contains_key(url) {
            RequestKind::Variant
        } else {
            RequestKind::Other
        }
    }

    // -------------------------------------------------------------------------
    // Master playlist (`hookWorkerFetch`, the `/channel/hls/` branch)
    // -------------------------------------------------------------------------

    pub fn handle_master(&self, url: &str, user_agent: Option<&str>) -> Reply {
        let v2 = url.contains("/api/v2/");
        self.shared().v2 = v2;
        let Some(channel) = channel_from_master_url(url) else {
            return self.passthrough(url, user_agent);
        };

        // `parent_domains` marks embedded players, which get fake ads.
        let url = if self.opts.force_access_token_player_type.is_empty() {
            url.to_owned()
        } else {
            without_query_param(url, "parent_domains")
        };

        let text = match self.get(&url, user_agent) {
            Ok((200, text)) => text,
            Ok((status, body)) => return Reply::upstream(status, body),
            Err(e) => return Reply::failed(&e),
        };
        let server_time = m3u8::server_time(&text, v2);

        // Reuse what we know about this stream, unless its playlists are
        // gone (the stream restarted).
        let mut info = self.shared().streams.get(&channel).cloned();
        if let Some(existing) = &info {
            let first_variant = lock(existing)
                .encodings
                .lines()
                .find(|l| l.starts_with("https:") && l.trim_end().ends_with(".m3u8"))
                .map(str::to_owned);
            let alive =
                first_variant.is_some_and(|u| matches!(self.get(&u, user_agent), Ok((200, _))));
            if !alive {
                info = None;
            }
        }
        let info = match info {
            Some(info) => info,
            None => self.register_stream(&channel, &url, text),
        };

        let mut info = lock(&info);
        info.last_player_reload = Instant::now();
        let master = if info.is_using_modified {
            info.modified.as_ref()
        } else {
            None
        }
        .unwrap_or(&info.encodings);
        Reply::playlist(m3u8::replace_server_time(
            master,
            server_time.as_deref(),
            v2,
        ))
    }

    /// Remember a newly opened stream and its qualities.
    fn register_stream(
        &self,
        channel: &str,
        url: &str,
        encodings: String,
    ) -> Arc<Mutex<StreamInfo>> {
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
        log::info!(
            target: "twitch-adblock", "watching {channel}: {} qualities",
            urls.len()
        );

        let info = Arc::new(Mutex::new(StreamInfo {
            channel: channel.to_owned(),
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
        }));
        let mut s = self.shared();
        for u in urls {
            s.by_url.insert(u, info.clone());
        }
        s.streams.insert(channel.to_owned(), info.clone());
        info
    }

    // -------------------------------------------------------------------------
    // Variant playlist (`processM3U8`)
    // -------------------------------------------------------------------------

    pub fn handle_variant(&self, url: &str, user_agent: Option<&str>) -> (Reply, Vec<PageAction>) {
        let url = url.trim_end();
        let (info, v2, triggered_reload) = {
            let mut s = self.shared();
            let Some(info) = s.by_url.get(url).cloned() else {
                return (self.passthrough(url, user_agent), Vec::new());
            };
            (info, s.v2, std::mem::take(&mut s.triggered_reload))
        };
        let text = match self.get(url, user_agent) {
            Ok((200, text)) => text,
            Ok((status, body)) => return (Reply::upstream(status, body), Vec::new()),
            Err(e) => return (Reply::failed(&e), Vec::new()),
        };

        let mut info = lock(&info);
        let mut actions = Vec::new();
        if triggered_reload {
            info.last_player_reload = Instant::now();
        }

        let mut text = text;
        if text.contains(AD_SIGNIFIER) || self.simulate_ads_depth > 0 {
            info.is_midroll = text.contains("\"MIDROLL\"") || text.contains("\"midroll\"");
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
                self.consume_one_ad_segment(&mut info, &text, user_agent);
            }

            let Some(current) = info.qualities.get(url).cloned() else {
                log::warn!(target: "twitch-adblock", "ads will leak: no quality info for {url}");
                return (Reply::playlist(text), actions);
            };
            let hevc = current.is_hevc();
            if ((hevc && !self.opts.skip_player_reload_on_hevc)
                || self.opts.always_reload_player_on_ad)
                && info.modified.is_some()
                && !info.is_using_modified
            {
                info.is_using_modified = true;
                info.last_player_reload = Instant::now();
                actions.push(PageAction::ReloadPlayer);
            }

            if let Some((player_type, backup)) =
                self.find_backup(&mut info, &current, v2, user_agent)
            {
                text = backup;
                if info.active_backup_player_type.as_deref() != Some(player_type.as_str()) {
                    log::info!(
                        target: "twitch-adblock", "blocking{}ads ({player_type})",
                        if info.is_midroll { " midroll " } else { " " }
                    );
                    info.active_backup_player_type = Some(player_type);
                }
            }

            let strip_hevc = hevc && info.modified.is_some();
            if self.opts.ad_stripping || strip_hevc {
                text = self.strip(&mut info, &text, strip_hevc);
            }
        } else if info.is_showing_ad {
            log::info!(target: "twitch-adblock", "finished blocking ads");
            info.is_showing_ad = false;
            info.is_stripping = false;
            info.num_stripped = 0;
            info.active_backup_player_type = None;
            if info.is_using_modified || self.opts.reload_player_after_ad {
                info.is_using_modified = false;
                info.last_player_reload = Instant::now();
                actions.push(PageAction::ReloadPlayer);
            } else {
                actions.push(PageAction::PauseResumePlayer);
            }
        }

        actions.push(PageAction::Banner(Banner {
            is_midroll: info.is_midroll,
            has_ads: info.is_showing_ad,
            is_stripping_ad_segments: info.is_stripping,
            num_stripped_ad_segments: info.num_stripped,
        }));
        (Reply::playlist(text), actions)
    }

    /// Before a pre-roll: fetch one ad segment per playlist (and discard it),
    /// as a real player would, so Twitch counts the ad as played.
    fn consume_one_ad_segment(
        &self,
        info: &mut StreamInfo,
        playlist: &str,
        user_agent: Option<&str>,
    ) {
        let lines: Vec<&str> = playlist.lines().collect();
        for pair in lines.windows(2) {
            let segment = pair[1].trim();
            if pair[0].starts_with("#EXTINF")
                && !pair[0].contains(",live")
                && !info.requested_ads.contains(segment)
            {
                info.requested_ads.insert(segment.to_owned());
                let (http, segment, ua) = (
                    self.http.clone(),
                    segment.to_owned(),
                    user_agent.map(str::to_owned),
                );
                std::thread::spawn(move || {
                    let mut req = http.get(&segment);
                    if let Some(ua) = ua {
                        req = req.header("User-Agent", ua);
                    }
                    let _ = req.call().map(|r| r.into_body().read_to_vec());
                });
                break;
            }
        }
    }

    /// Try the backup player types in order until one serves this quality
    /// without ads. Returns (player type, its variant playlist).
    fn find_backup(
        &self,
        info: &mut StreamInfo,
        current: &Variant,
        v2: bool,
        user_agent: Option<&str>,
    ) -> Option<(String, String)> {
        let types = &self.opts.backup_player_types;
        if types.is_empty() {
            return None;
        }
        // Right after a player reload the player sends many requests; trying
        // only one type keeps the backup stream from loading slowly.
        let minimal = info.last_player_reload.elapsed()
            < Duration::from_millis(self.opts.player_reload_minimal_requests_time);
        let start = if minimal {
            self.opts
                .player_reload_minimal_requests_player_index
                .min(types.len() - 1)
        } else {
            0
        };

        let mut fallback: Option<String> = None;
        for (index, player_type) in types.iter().enumerate().skip(start) {
            // A "-CACHED" suffix (internal) means: never refetch this type.
            let real_type = player_type.replace("-CACHED", "");
            let fully_cached = *player_type != real_type;
            // Twice: a cached master whose stream has ads is refetched once.
            for _ in 0..2 {
                let mut fresh = false;
                if !info.backup_cache.contains_key(player_type) {
                    fresh = true;
                    if let Some(master) = self.fetch_backup_master(info, &real_type, v2, user_agent)
                    {
                        info.backup_cache.insert(player_type.clone(), master);
                    }
                }
                let stream_url = info
                    .backup_cache
                    .get(player_type)
                    .and_then(|m| m3u8::stream_url_for_resolution(m, current));
                if let Some(Ok((200, playlist))) = stream_url.map(|u| self.get(&u, user_agent))
                    && !playlist.is_empty()
                {
                    if *player_type == self.opts.fallback_player_type {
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
                    if fully_cached {
                        break;
                    }
                    if minimal {
                        return Some((player_type.clone(), playlist));
                    }
                }
                info.backup_cache.remove(player_type);
                if fresh {
                    break;
                }
            }
        }
        fallback.map(|playlist| (self.opts.fallback_player_type.clone(), playlist))
    }

    /// Get a fresh access token for `player_type` and the master playlist
    /// it unlocks (`getAccessToken` + the usher request).
    fn fetch_backup_master(
        &self,
        info: &StreamInfo,
        player_type: &str,
        v2: bool,
        user_agent: Option<&str>,
    ) -> Option<String> {
        let token = self.access_token(&info.channel, player_type, user_agent)?;
        let base = format!(
            "https://usher.ttvnw.net/api/{}channel/hls/{}.m3u8{}",
            if v2 { "v2/" } else { "" },
            info.channel,
            info.usher_params
        );
        let mut url = url::Url::parse(&base).ok()?;
        set_query_param(&mut url, "sig", &token.signature);
        set_query_param(&mut url, "token", &token.value);
        match self.get(url.as_str(), user_agent) {
            Ok((200, master)) => Some(master),
            _ => None,
        }
    }

    /// `PlaybackAccessToken` GraphQL request (`getAccessToken` + `gqlRequest`).
    fn access_token(
        &self,
        channel: &str,
        player_type: &str,
        user_agent: Option<&str>,
    ) -> Option<AccessToken> {
        let body = json!({
            "operationName": "PlaybackAccessToken",
            "variables": {
                "isLive": true,
                "login": channel,
                "isVod": false,
                "vodID": "",
                "playerType": player_type,
                "platform": if player_type == "autoplay" { "android" } else { "web" },
            },
            "extensions": { "persistedQuery": { "version": 1, "sha256Hash": PLAYBACK_ACCESS_TOKEN_HASH } },
        });
        let session = {
            let mut s = self.shared();
            if s.session.device_id.is_none() {
                s.session.device_id = Some(random_device_id());
            }
            s.session.clone()
        };
        let mut req = self
            .http
            .post("https://gql.twitch.tv/gql")
            .header(
                "Client-ID",
                session.client_id.as_deref().unwrap_or(&self.opts.client_id),
            )
            .header(
                "X-Device-Id",
                session.device_id.as_deref().unwrap_or_default(),
            )
            .header("Content-Type", "text/plain;charset=UTF-8");
        for (name, value) in [
            ("Authorization", &session.authorization),
            ("Client-Integrity", &session.client_integrity),
            ("Client-Version", &session.client_version),
            ("Client-Session-Id", &session.client_session),
        ] {
            if let Some(v) = value {
                req = req.header(name, v);
            }
        }
        if let Some(ua) = user_agent {
            req = req.header("User-Agent", ua);
        }
        let response = req.send(body.to_string()).ok()?;
        if response.status() != 200 {
            return None;
        }
        let json: serde_json::Value =
            serde_json::from_str(&response.into_body().read_to_string().ok()?).ok()?;
        let token = &json["data"]["streamPlaybackAccessToken"];
        Some(AccessToken {
            signature: token["signature"].as_str()?.to_owned(),
            value: token["value"].as_str()?.to_owned(),
        })
    }

    /// Record ad segments and neutralise the playlist (`stripAdSegments`).
    fn strip(&self, info: &mut StreamInfo, playlist: &str, strip_all: bool) -> String {
        let stripped = m3u8::strip_ad_segments(playlist, strip_all);
        let now = Instant::now();
        let mut s = self.shared();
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
    fn get(&self, url: &str, user_agent: Option<&str>) -> Result<(u16, String), String> {
        let mut req = self.http.get(url);
        if let Some(ua) = user_agent {
            req = req.header("User-Agent", ua);
        }
        let response = req.call().map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        let body = response
            .into_body()
            .read_to_string()
            .map_err(|e| e.to_string())?;
        Ok((status, body))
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

fn lock(m: &Mutex<StreamInfo>) -> std::sync::MutexGuard<'_, StreamInfo> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `https://usher.ttvnw.net/[api/v2/]channel/hls/<channel>.m3u8?...`, but not
/// the small "picture-by-picture" player above chat.
pub fn is_master_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.host_str() == Some("usher.ttvnw.net")
            && u.path().contains("/channel/hls/")
            && u.path().ends_with(".m3u8")
    }) && !url.contains("picture-by-picture")
}

/// `.../channel/hls/somechannel.m3u8` → `somechannel`.
fn channel_from_master_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let file = parsed.path().rsplit('/').next()?;
    let channel = file.strip_suffix(".m3u8")?;
    (!channel.is_empty()).then(|| channel.to_owned())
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
    use std::hash::{BuildHasher, Hasher};
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    // std's RandomState is randomly seeded per process; good enough for an
    // id that only has to look like a browser's.
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    (0..32)
        .map(|i| {
            hasher.write_u32(i);
            CHARS[(hasher.finish() % CHARS.len() as u64) as usize] as char
        })
        .collect()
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
                .as_deref(),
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
        });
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
}
