//! WebKitGTK glue (Linux): answer the playlist requests adblock.js routes to
//! the app's URL scheme ([`super::route`]) through the [`Engine`].
//!
//! WebKitGTK cannot hand the app the requests a page makes, so Twitch's
//! video Web Worker is wrapped to ask the app's scheme for its playlists.
//! The app serves that scheme for its whole browser profile and passes the
//! routed requests to [`Interceptor::handle`]. For each one:
//!
//! * the blank video (an ad segment's stand-in) → answered at once;
//! * a playlist → one of the engine's worker threads fetches and rewrites
//!   it, pointing its ad segments at the blank video, and
//!   [`Interceptor::complete`] answers it later on the UI thread (GTK
//!   objects may only be used there), then runs what the page should do in
//!   the web view that asked.

use super::engine::{Engine, PLAYLIST_CONTENT_TYPE, PageAction, Reply, RequestKind};
use super::route::{self, Routed};
use soup::{MessageHeaders, MessageHeadersType};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use url::Url;
use webkit2gtk::{
    URISchemeRequest, URISchemeRequestExt, URISchemeResponse, URISchemeResponseExt, WebViewExt,
    gio, glib,
};

/// A finished background request, to be answered on the UI thread.
#[derive(Debug)]
pub struct Completion {
    id: u64,
    reply: Reply,
    actions: Vec<PageAction>,
}

/// A request waiting for its background thread.
struct Pending {
    request: URISchemeRequest,
    origin: Option<String>,
}

/// Answers the routed playlist requests through the [`Engine`]. Lives on
/// the UI thread (it holds WebKitGTK objects, which may only be used there).
pub struct Interceptor {
    engine: Arc<Engine>,
    /// Hands a finished request to the UI thread. `Arc<dyn Fn>` is a shared,
    /// thread-safe function object, like a Python callable shared between
    /// threads.
    notify: Arc<dyn Fn(Completion) + Send + Sync>,
    pending: RefCell<HashMap<u64, Pending>>,
    next_id: Cell<u64>,
}

impl Interceptor {
    /// Create the interceptor.
    ///
    /// # Arguments
    ///
    /// * `engine` - The ad blocker.
    /// * `notify` - Called from background threads with each finished
    ///   request; pass it to [`Interceptor::complete`] on the UI thread.
    pub fn new(engine: Arc<Engine>, notify: impl Fn(Completion) + Send + Sync + 'static) -> Self {
        Self {
            engine,
            notify: Arc::new(notify),
            pending: RefCell::default(),
            next_id: Cell::new(0),
        }
    }

    /// Answer a routed request (UI thread), at once or, for a playlist,
    /// through [`Interceptor::complete`] once a worker thread has it.
    ///
    /// # Arguments
    ///
    /// * `request` - The scheme request, for an address that
    ///   [`route::is_routed`] accepts.
    /// * `url` - Its address.
    pub fn handle(&self, request: &URISchemeRequest, url: &Url) {
        let origin = header(request, "Origin");
        let target = match route::parse(url) {
            Some(Routed::Playlist(target)) => target,
            Some(Routed::BlankVideo) => {
                return respond(request, Reply::blank_video(), origin.as_deref());
            }
            None => {
                log::debug!(target: "twitch-adblock", "refused route {url}");
                return finish(
                    request,
                    404,
                    &[("Content-Type", "text/plain")],
                    Cow::Borrowed(b"Not found"),
                );
            }
        };
        let kind = self.engine.classify(&target);
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let user_agent = header(request, "User-Agent");
        self.pending.borrow_mut().insert(
            id,
            Pending {
                request: request.clone(),
                origin,
            },
        );
        let (engine, notify) = (Arc::clone(&self.engine), Arc::clone(&self.notify));
        self.engine.run_in_background(move || {
            // `handle_request` catches panics, so `notify` always runs and
            // every request is answered: WebKit never waits forever. Off,
            // the engine fetches the playlist unchanged.
            let (mut reply, actions) = engine.handle_request(kind, &target, user_agent.as_deref());
            redirect_ad_segments(&engine, &mut reply);
            notify(Completion { id, reply, actions });
        });
    }

    /// Answer a request a worker thread finished (UI thread), then do what
    /// the page should do as a result, in the web view that asked.
    ///
    /// # Arguments
    ///
    /// * `done` - What `notify` was given.
    pub fn complete(&self, done: Completion) {
        // Windows starts watching the hosts ad segments come from; here the
        // playlists point every ad segment at the blank video instead.
        self.engine.take_new_ad_hosts();
        let Some(pending) = self.pending.borrow_mut().remove(&done.id) else {
            return;
        };
        respond(&pending.request, done.reply, pending.origin.as_deref());
        let Some(webview) = pending.request.web_view() else {
            return;
        };
        for action in &done.actions {
            webview.run_javascript(&action.to_js(), None::<&gio::Cancellable>, |result| {
                if let Err(e) = result {
                    log::warn!(target: "twitch-adblock", "page action failed: {e}");
                }
            });
        }
    }
}

/// Point a rewritten playlist's ad segments at the blank video: on Linux the
/// worker fetches segments itself, so the app cannot answer them as it does
/// on Windows.
///
/// # Arguments
///
/// * `engine` - The engine that wrote the playlist (it knows its ad segments).
/// * `reply` - Its answer; changed only if it is a playlist with ads.
fn redirect_ad_segments(engine: &Engine, reply: &mut Reply) {
    if reply.content_type != PLAYLIST_CONTENT_TYPE {
        return;
    }
    let Ok(playlist) = std::str::from_utf8(&reply.body) else {
        return;
    };
    let redirected = route::redirect_ad_segments(playlist, |url| {
        engine.classify(url) == RequestKind::AdSegment
    });
    // `Cow::Owned` only when something changed; then the borrow of the
    // body has ended and the new text can replace it.
    if let Cow::Owned(playlist) = redirected {
        reply.body = Cow::Owned(playlist.into_bytes());
    }
}

/// A request header's value.
fn header(request: &URISchemeRequest, name: &str) -> Option<String> {
    request.http_headers()?.one(name).map(String::from)
}

/// Answer a request with `reply`, adding CORS headers for `origin` from
/// [`super::allowed_origin`].
fn respond(request: &URISchemeRequest, reply: Reply, origin: Option<&str>) {
    let mut headers = Vec::with_capacity(4);
    headers.push(("Content-Type", reply.content_type));
    headers.push(("Cache-Control", "no-cache, no-store"));
    match super::allowed_origin(origin) {
        None => {}
        Some("*") => headers.push(("Access-Control-Allow-Origin", "*")),
        Some(allowed) => {
            headers.push(("Access-Control-Allow-Origin", allowed));
            headers.push(("Access-Control-Allow-Credentials", "true"));
        }
    }
    finish(request, reply.status, &headers, reply.body);
}

/// Answer a request of the app's URL scheme.
///
/// # Arguments
///
/// * `request` - The scheme request.
/// * `status` - The HTTP status code.
/// * `headers` - Response headers; a `Content-Type` among them also sets
///   the response's content type.
/// * `body` - The response body. Borrowed bytes (the built-in blank video)
///   are handed to WebKit without a copy.
pub fn finish(
    request: &URISchemeRequest,
    status: u16,
    headers: &[(&str, &str)],
    body: Cow<'static, [u8]>,
) {
    let bytes = match body {
        Cow::Borrowed(bytes) => glib::Bytes::from_static(bytes),
        Cow::Owned(bytes) => glib::Bytes::from_owned(bytes),
    };
    let length = i64::try_from(bytes.len()).unwrap_or(i64::MAX);
    let stream = gio::MemoryInputStream::from_bytes(&bytes);
    let response = URISchemeResponse::new(&stream, length);
    response.set_status(u32::from(status), None);
    let http_headers = MessageHeaders::new(MessageHeadersType::Response);
    for &(name, value) in headers {
        if name.eq_ignore_ascii_case("Content-Type") {
            response.set_content_type(value);
        }
        http_headers.append(name, value);
    }
    response.set_http_headers(http_headers);
    request.finish_with_response(&response);
}
