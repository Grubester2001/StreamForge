//! WebView2 glue: route Twitch's video requests through the [`Engine`].
//!
//! WebView2's `WebResourceRequested` event reports every request matching a
//! URL filter, including those made by Twitch's video Web Worker, and lets
//! the app answer them itself. For each one:
//!
//! * not a request the engine cares about → left alone (the network handles it);
//! * an ad segment → answered at once with a blank video;
//! * a playlist → the request is *deferred*, one of the engine's worker
//!   threads fetches and rewrites it, and [`Interceptor::complete`] answers
//!   it later on the UI thread (WebView2 objects may only be used there).

use super::engine::{Engine, PageAction, Reply, RequestKind};
use crate::platform::Platform;
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, ICoreWebView2, ICoreWebView2_2, ICoreWebView2Deferral,
    ICoreWebView2Environment, ICoreWebView2WebResourceRequest,
    ICoreWebView2WebResourceRequestedEventArgs,
};
use webview2_com::WebResourceRequestedEventHandler;
use windows::core::{HSTRING, Interface, PWSTR};

/// URL filters for the hosts that serve Twitch video: usher (master
/// playlists), *.playlist.ttvnw.net (variants) and the segment CDNs. Hosts
/// that later serve ad segments are added as they appear.
const FILTERS: &[&str] = &["*.ttvnw.net/*", "*.live-video.net/*"];

/// A finished background request, to be answered on the UI thread.
#[derive(Debug)]
pub struct Completion {
    id: u64,
    reply: Reply,
    actions: Vec<PageAction>,
}

/// A request waiting for its background thread.
struct Pending {
    args: ICoreWebView2WebResourceRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    origin: Option<String>,
}

/// Answers Twitch's video requests through the [`Engine`]. Lives on the UI
/// thread (it holds WebView2 objects, which may only be used there).
pub struct Interceptor {
    engine: Arc<Engine>,
    webview: ICoreWebView2,
    environment: ICoreWebView2Environment,
    pending: Rc<RefCell<HashMap<u64, Pending>>>,
}

impl Interceptor {
    /// Start intercepting. `notify` is called from background threads with
    /// each finished request; pass it to [`Interceptor::complete`] on the UI
    /// thread.
    pub fn install(
        webview: &wry::WebView,
        engine: Arc<Engine>,
        notify: impl Fn(Completion) + Send + Sync + 'static,
    ) -> windows::core::Result<Self> {
        use wry::WebViewExtWindows;

        let webview = webview.webview();
        // SAFETY: called on the UI thread that owns the web view.
        let environment = unsafe { webview.cast::<ICoreWebView2_2>()?.Environment()? };
        for filter in FILTERS {
            add_filter(&webview, filter)?;
        }

        let pending: Rc<RefCell<HashMap<u64, Pending>>> = Rc::default();
        let next_id = Rc::new(Cell::new(0u64));
        let notify = Arc::new(notify);
        let handler = {
            let (engine, pending, environment) =
                (engine.clone(), pending.clone(), environment.clone());
            WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                // SAFETY: WebView2 calls this on the UI thread with live args.
                let request = unsafe { args.Request()? };
                // The filter lists make WebView2 report *every* request, so
                // the address is checked before anything else is read.
                // SAFETY: as above.
                let uri = unsafe { read_string(|out| request.Uri(out))? };
                let kind = engine.classify(&uri);
                if kind == RequestKind::Other {
                    return Ok(());
                }
                // SAFETY: as above.
                let (method, origin, user_agent) = unsafe { request_details(&request)? };
                if method != "GET" {
                    return Ok(());
                }
                match kind {
                    RequestKind::Other => {}
                    RequestKind::AdSegment => {
                        // SAFETY: as above.
                        unsafe {
                            respond(
                                &environment,
                                &args,
                                &Reply::blank_video(),
                                origin.as_deref(),
                            )?
                        };
                    }
                    kind @ (RequestKind::Master | RequestKind::Variant) => {
                        // SAFETY: as above.
                        let deferral = unsafe { args.GetDeferral()? };
                        let id = next_id.get();
                        next_id.set(id + 1);
                        pending.borrow_mut().insert(
                            id,
                            Pending {
                                args: args.clone(),
                                deferral,
                                origin,
                            },
                        );
                        let (job_engine, notify) = (Arc::clone(&engine), Arc::clone(&notify));
                        engine.run_in_background(move || {
                            // `handle_request` catches panics, so `notify`
                            // always runs and the deferral is always
                            // completed: WebView2 never waits forever.
                            let (reply, actions) =
                                job_engine.handle_request(kind, &uri, user_agent.as_deref());
                            notify(Completion { id, reply, actions });
                        });
                    }
                }
                Ok(())
            }))
        };
        let mut token = 0i64;
        // SAFETY: UI thread, live web view.
        unsafe { webview.add_WebResourceRequested(&handler, &mut token)? };
        Ok(Self {
            engine,
            webview,
            environment,
            pending,
        })
    }

    /// Answer a deferred request (UI thread). Returns what the page should
    /// do as a result.
    pub fn complete(&self, completion: Completion) -> Vec<PageAction> {
        if let Some(p) = self.pending.borrow_mut().remove(&completion.id) {
            // SAFETY: UI thread; the args and deferral stay valid until
            // Complete() is called.
            unsafe {
                if let Err(e) = respond(
                    &self.environment,
                    &p.args,
                    &completion.reply,
                    p.origin.as_deref(),
                ) {
                    log::warn!(target: "twitch-adblock", "could not answer a request: {e}");
                }
                let _ = p.deferral.Complete();
            }
        }
        // Ad segments may come from hosts the filters do not cover yet.
        for host in self.engine.take_new_ad_hosts() {
            let filter = format!("*://{host}/*");
            if !is_video_host(&host) {
                log::info!(target: "twitch-adblock", "watching ad host {host}");
                if let Err(e) = add_filter(&self.webview, &filter) {
                    log::warn!(target: "twitch-adblock", "could not watch {host}: {e}");
                }
            }
        }
        completion.actions
    }
}

fn add_filter(webview: &ICoreWebView2, filter: &str) -> windows::core::Result<()> {
    // SAFETY: UI thread, live web view.
    unsafe {
        webview.AddWebResourceRequestedFilter(
            &HSTRING::from(filter),
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        )
    }
}

/// Whether `host` serves Twitch video (a subdomain of one of
/// [`super::VIDEO_DOMAINS`]). The filter lists leave these requests to this
/// module.
///
/// # Arguments
///
/// * `host` - A request's host name.
///
/// # Returns
///
/// `true` for the playlist and segment hosts.
pub(crate) fn is_video_host(host: &str) -> bool {
    super::VIDEO_DOMAINS.iter().any(|domain| {
        host.strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
    })
}

/// Read a string a WebView2 getter writes through an out-pointer (C style).
///
/// # Arguments
///
/// * `get` - Calls the getter with the out-pointer. The getter is `unsafe`,
///   so the caller writes the closure inside an `unsafe` block.
///
/// # Returns
///
/// The string, copied into Rust and the WebView2 copy freed.
///
/// # Errors
///
/// Returns the getter's COM error.
pub(crate) fn read_string(
    get: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>,
) -> windows::core::Result<String> {
    let mut value = PWSTR::null();
    get(&mut value)?;
    Ok(webview2_com::take_pwstr(value))
}

/// (method, Origin header, User-Agent header) of a request.
unsafe fn request_details(
    request: &ICoreWebView2WebResourceRequest,
) -> windows::core::Result<(String, Option<String>, Option<String>)> {
    // SAFETY: the caller guarantees a live request on the UI thread.
    unsafe {
        let method = read_string(|out| request.Method(out))?;
        let headers = request.Headers()?;
        let header =
            |name: &str| read_string(|out| headers.GetHeader(&HSTRING::from(name), out)).ok();
        Ok((method, header("Origin"), header("User-Agent")))
    }
}

/// CORS headers for a reply to a request sent from `origin`.
///
/// Twitch's video worker fetches playlists across origins, so its pages
/// need these headers to read the answers. Only Twitch's own pages
/// (`https://*.twitch.tv`) get them; for any other origin none are sent, and
/// the browser withholds the response from that page. A request without an
/// `Origin` header is not a cross-origin read, so `*` is harmless there.
///
/// # Arguments
///
/// * `origin` - The request's `Origin` header, if any.
///
/// # Returns
///
/// Header lines, each starting with CR LF; empty for a foreign origin.
fn cors_headers(origin: Option<&str>) -> Cow<'static, str> {
    match origin {
        None => Cow::Borrowed("\r\nAccess-Control-Allow-Origin: *"),
        Some(origin) if is_twitch_origin(origin) => Cow::Owned(format!(
            "\r\nAccess-Control-Allow-Origin: {origin}\r\nAccess-Control-Allow-Credentials: true"
        )),
        Some(origin) => {
            log::debug!(target: "twitch-adblock", "no CORS headers for origin {origin}");
            Cow::Borrowed("")
        }
    }
}

/// `https://` plus `twitch.tv` or one of its subdomains.
fn is_twitch_origin(origin: &str) -> bool {
    url::Url::parse(origin).is_ok_and(|url| {
        url.scheme() == "https"
            && url
                .host_str()
                .is_some_and(|h| Platform::Twitch.owns_host(h))
    })
}

/// Answer a request with `reply`, with CORS headers from [`cors_headers`].
unsafe fn respond(
    environment: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    reply: &Reply,
    origin: Option<&str>,
) -> windows::core::Result<()> {
    let mut headers = format!(
        "Content-Type: {}\r\nCache-Control: no-cache, no-store",
        reply.content_type
    );
    headers.push_str(&cors_headers(origin));
    // SAFETY: the caller guarantees the UI thread and live objects.
    unsafe {
        let stream = windows::Win32::UI::Shell::SHCreateMemStream(Some(reply.body.as_ref()));
        let response = environment.CreateWebResourceResponse(
            stream.as_ref(),
            i32::from(reply.status),
            &HSTRING::from(reason_phrase(reply.status)),
            &HSTRING::from(headers),
        )?;
        args.SetResponse(&response)
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        403 => "Forbidden",
        404 => "Not Found",
        502 => "Bad Gateway",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_host_matching() {
        assert!(is_video_host("video-edge-1.abs.hls.ttvnw.net"));
        assert!(!is_video_host("ads.example.com"));
        assert!(is_video_host("video-weaver.fra05.hls.ttvnw.net"));
        assert!(is_video_host("d1m7jfoe9zdc1j.live-video.net"));
        assert!(!is_video_host("www.twitch.tv"));
        assert!(!is_video_host("evilttvnw.net"));
        // Every watched host family is one of the video domains.
        for filter in FILTERS {
            let domain = filter.trim_start_matches("*.").trim_end_matches("/*");
            assert!(super::super::VIDEO_DOMAINS.contains(&domain), "{filter}");
        }
    }

    #[test]
    fn cors_headers_only_for_twitch_pages() {
        let allowed = cors_headers(Some("https://www.twitch.tv"));
        assert!(allowed.contains("Access-Control-Allow-Origin: https://www.twitch.tv"));
        assert!(cors_headers(Some("https://player.twitch.tv")).contains("player.twitch.tv"));

        assert_eq!(cors_headers(Some("https://evil.example")), "");
        assert_eq!(cors_headers(Some("https://twitch.tv.evil.example")), "");
        assert_eq!(cors_headers(Some("http://www.twitch.tv")), "");
        assert_eq!(cors_headers(Some("null")), "");
        assert!(cors_headers(None).contains("Access-Control-Allow-Origin: *"));
    }
}
