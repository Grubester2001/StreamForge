//! WebView2 glue: block the requests the filter lists match, and add their
//! element-hiding CSS to every page.
//!
//! WebView2's `WebResourceRequested` event reports each request before it is
//! sent; a blocked one is answered with an empty `403` instead of reaching
//! the network (Perry does the same). Page loads are never blocked, and
//! neither are Twitch's video requests, which [`crate::twitch_adblock`]
//! handles.
//!
//! [`FilterLists`] loads the engine once, on a background thread, for the
//! whole app; each web view gets a [`FilterHook`] from it. Until the engine
//! is ready, and while blocking is switched off, requests pass.

use super::{Blocklist, CACHE_FILE, DOWNLOAD_TIMEOUT, REMOVE_HIDING_JS, ResourceKind};
use crate::http::UreqClient;
use crate::twitch_adblock::is_video_host;
use crate::twitch_adblock::webview::read_string;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST,
    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, ICoreWebView2, ICoreWebView2_2,
    ICoreWebView2_22,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, WebResourceRequestedEventHandler,
};
use windows::core::{HSTRING, Interface};

/// What the request handlers (UI thread) and the loading thread share.
#[derive(Debug, Default)]
struct State {
    /// Filled once, by the loading thread. (`OnceLock` is a slot that can
    /// be written a single time and then read from any thread, lock-free.)
    engine: OnceLock<Blocklist>,
    /// The menu switch.
    enabled: AtomicBool,
}

impl State {
    /// The engine, when it is loaded and blocking is on.
    fn active(&self) -> Option<&Blocklist> {
        // Relaxed: the flag guards nothing else; a request racing a toggle
        // may go either way, which is fine.
        if self.enabled.load(Ordering::Relaxed) {
            self.engine.get()
        } else {
            None
        }
    }
}

/// The filter engine, shared by every web view of the app.
pub struct FilterLists {
    state: Arc<State>,
}

impl FilterLists {
    /// Start loading the engine on a background thread, switched on.
    ///
    /// # Arguments
    ///
    /// * `lists` - Filter list URLs (config.json `filterLists.lists`).
    /// * `data_dir` - The app's data folder; the engine is saved there.
    /// * `ready` - Called from the loading thread once the engine is in
    ///   place; then call [`FilterHook::show`] for each web view on the UI
    ///   thread. A failed load is logged, and nothing is blocked.
    ///
    /// # Returns
    ///
    /// The lists; give each web view a [`FilterLists::hook`].
    pub fn start(
        lists: Vec<String>,
        data_dir: &Path,
        ready: impl FnOnce() + Send + 'static,
    ) -> Self {
        let state = Arc::new(State {
            engine: OnceLock::new(),
            enabled: AtomicBool::new(true),
        });
        let (loaded, cache_file) = (Arc::clone(&state), data_dir.join(CACHE_FILE));
        let spawned = std::thread::Builder::new()
            .name("filter-lists".into())
            .spawn(move || {
                let started = Instant::now();
                let client = UreqClient::with_timeout(DOWNLOAD_TIMEOUT);
                match super::load(&client, &lists, &cache_file) {
                    Ok((engine, origin)) => {
                        log::info!(
                            target: "filter-lists",
                            "ready in {:.1?} ({origin:?})", started.elapsed()
                        );
                        // Only this thread fills the slot, so it is empty.
                        let _ = loaded.engine.set(engine);
                        ready();
                    }
                    Err(e) => log::warn!(target: "filter-lists", "nothing is blocked: {e}"),
                }
            });
        if let Err(e) = spawned {
            log::error!(target: "filter-lists", "could not start loading the lists: {e}");
        }
        Self { state }
    }

    /// Block `webview`'s requests with the lists, and hide elements on its
    /// pages once the engine is ready.
    ///
    /// # Arguments
    ///
    /// * `webview` - A site web view.
    ///
    /// # Returns
    ///
    /// The view's hook; keep it as long as the view.
    ///
    /// # Errors
    ///
    /// Returns the COM error if WebView2 refuses the request subscription.
    pub fn hook(&self, webview: &wry::WebView) -> windows::core::Result<FilterHook> {
        use wry::WebViewExtWindows;

        let core = webview.webview();
        hook_requests(&core, Arc::clone(&self.state))?;
        let hook = FilterHook {
            state: Arc::clone(&self.state),
            webview: core,
            hiding_script: Rc::default(),
        };
        hook.show(webview);
        Ok(hook)
    }

    /// The menu switch.
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    ///
    /// # Returns
    ///
    /// `true` if it changed; then call [`FilterHook::show`] (on) or
    /// [`FilterHook::hide`] (off) for each web view.
    pub fn set_enabled(&self, on: bool) -> bool {
        self.state.enabled.swap(on, Ordering::Relaxed) != on
    }
}

/// One web view's link to the [`FilterLists`]. Lives on the UI thread (it
/// holds WebView2 objects, which may only be used there).
pub struct FilterHook {
    state: Arc<State>,
    webview: ICoreWebView2,
    /// The id WebView2 gave the hiding script, so it can be taken out again.
    hiding_script: Rc<RefCell<Option<String>>>,
}

impl FilterHook {
    /// Add the hiding CSS to the open page and to every page loaded later,
    /// if the engine is ready and blocking is on (otherwise nothing).
    ///
    /// # Arguments
    ///
    /// * `webview` - The web view this hook belongs to.
    pub fn show(&self, webview: &wry::WebView) {
        let Some(script) = self.state.active().and_then(Blocklist::hiding_script) else {
            return;
        };
        if self.hiding_script.borrow().is_some() {
            return; // already added
        }
        run_script(webview, &script);

        let (slot, state, core) = (
            Rc::clone(&self.hiding_script),
            Arc::clone(&self.state),
            self.webview.clone(),
        );
        let handler = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
            move |result, id| {
                result?;
                // Switched off while WebView2 was adding it: take it out again.
                let keep = state.enabled.load(Ordering::Relaxed);
                let stale = if keep {
                    slot.replace(Some(id))
                } else {
                    Some(id)
                };
                if let Some(stale) = stale {
                    // SAFETY: WebView2 calls this on the UI thread; `core` is live.
                    unsafe { core.RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(stale))? };
                }
                Ok(())
            },
        ));
        // SAFETY: UI thread, live web view; the HSTRING outlives the call.
        let added = unsafe {
            self.webview
                .AddScriptToExecuteOnDocumentCreated(&HSTRING::from(script), &handler)
        };
        if let Err(e) = added {
            log::warn!(target: "filter-lists", "could not add the hiding CSS to new pages: {e}");
        }
    }

    /// Take the hiding CSS out of the open page and stop adding it.
    ///
    /// # Arguments
    ///
    /// * `webview` - The web view this hook belongs to.
    pub fn hide(&self, webview: &wry::WebView) {
        if let Some(id) = self.hiding_script.take() {
            // SAFETY: UI thread, live web view.
            let removed = unsafe {
                self.webview
                    .RemoveScriptToExecuteOnDocumentCreated(&HSTRING::from(id))
            };
            if let Err(e) = removed {
                log::warn!(target: "filter-lists", "could not remove the hiding CSS: {e}");
            }
        }
        run_script(webview, REMOVE_HIDING_JS);
    }
}

/// Run our own JavaScript in the open page, logging a failure.
fn run_script(webview: &wry::WebView, js: &str) {
    if let Err(e) = webview.evaluate_script(js) {
        log::warn!(target: "filter-lists", "evaluate_script failed: {e}");
    }
}

/// The filter engine's name for a WebView2 resource context.
fn resource_kind(context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> ResourceKind {
    match context {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => ResourceKind::Document,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => ResourceKind::Script,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => ResourceKind::Stylesheet,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => ResourceKind::Image,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => ResourceKind::Font,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => ResourceKind::Media,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST => ResourceKind::Xhr,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => ResourceKind::Fetch,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => ResourceKind::WebSocket,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => ResourceKind::Ping,
        // WebView2 reports frames as documents too; the rest (manifests,
        // text tracks, event sources, ...) the lists rarely target.
        _ => ResourceKind::Other,
    }
}

/// Whether `uri` is Twitch video, which the Twitch ad blocker answers.
fn is_twitch_video(uri: &str) -> bool {
    url::Url::parse(uri)
        .ok()
        .and_then(|url| url.host_str().map(is_video_host))
        .unwrap_or(false)
}

/// Subscribe to every request of `webview` and answer the blocked ones.
fn hook_requests(webview: &ICoreWebView2, state: Arc<State>) -> windows::core::Result<()> {
    // SAFETY: UI thread, live web view.
    let environment = unsafe { webview.cast::<ICoreWebView2_2>()?.Environment()? };
    let reason = HSTRING::from("Blocked by a filter list");
    let no_headers = HSTRING::new();

    let handler = WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
        let (Some(args), Some(engine)) = (args, state.active()) else {
            return Ok(());
        };
        let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
        // SAFETY: WebView2 calls this on the UI thread with live args, and
        // `context` is a valid out-pointer.
        unsafe { args.ResourceContext(&mut context)? };
        let kind = resource_kind(context);
        if kind == ResourceKind::Document {
            return Ok(());
        }
        // SAFETY: as above.
        let uri = unsafe { read_string(|out| args.Request()?.Uri(out))? };
        let page = match &sender {
            // SAFETY: as above; `sender` is the live web view.
            Some(sender) => unsafe { read_string(|out| sender.Source(out))? },
            None => String::new(),
        };
        // The Twitch check parses the URL, so it only runs for the few
        // requests the lists would block.
        if engine.should_block(&uri, &page, kind) && !is_twitch_video(&uri) {
            log::debug!(target: "filter-lists", "blocked {kind:?} {uri:.120}");
            // SAFETY: as above; the HSTRINGs outlive the call.
            unsafe {
                let response =
                    environment.CreateWebResourceResponse(None, 403, &reason, &no_headers)?;
                args.SetResponse(&response)?;
            }
        }
        Ok(())
    }));

    let everything = HSTRING::from("*");
    let mut token = 0_i64;
    // SAFETY: UI thread, live web view; `token` is a valid out-pointer.
    unsafe {
        // Newer WebView2 can also report requests of workers, which plain
        // filters miss.
        match webview.cast::<ICoreWebView2_22>() {
            Ok(webview22) => webview22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                &everything,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?,
            Err(_) => webview.AddWebResourceRequestedFilter(
                &everything,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            )?,
        }
        webview.add_WebResourceRequested(&handler, &mut token)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twitch_video_is_left_to_the_twitch_blocker() {
        assert!(is_twitch_video(
            "https://video-weaver.fra05.hls.ttvnw.net/v1/playlist/x.m3u8"
        ));
        assert!(!is_twitch_video("https://www.twitch.tv/somechannel"));
        assert!(!is_twitch_video("https://ads.example/x.js"));
        assert!(!is_twitch_video("not a url"));
    }

    #[test]
    fn contexts_map_to_filter_kinds() {
        assert_eq!(
            resource_kind(COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH),
            ResourceKind::Fetch
        );
        assert_eq!(
            resource_kind(COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT),
            ResourceKind::Document
        );
        assert_eq!(
            resource_kind(COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL),
            ResourceKind::Other
        );
    }

    #[test]
    fn a_switched_off_blocker_offers_no_engine() {
        let state = State::default();
        let _ = state
            .engine
            .set(Blocklist::from_lists(["||ads.example^".to_owned()]));

        assert!(state.active().is_none());
        state.enabled.store(true, Ordering::Relaxed);
        assert!(state.active().is_some());
    }
}
