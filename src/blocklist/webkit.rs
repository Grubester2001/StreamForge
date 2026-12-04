//! WebKitGTK glue: the filter lists as a WebKit content filter (Linux).
//!
//! WebKitGTK cannot ask the app about each request the way WebView2 can.
//! Instead it takes content-blocker rules ([`super::content_rules`]),
//! compiles them once into a filter it keeps on disk, and applies that
//! filter itself, requests and element hiding alike, in every web view whose
//! content manager has it.
//!
//! [`FilterLists`] prepares the rules on a background thread (downloading
//! the lists, unless the compiled filter on disk is still fresh), then, back
//! on the UI thread, has WebKit compile or load the filter, and hands it to
//! the web views. A compiled filter is used for [`super::CACHE_MAX_AGE`], as
//! the saved engine is on Windows.
//!
//! The safe `webkit2gtk` crate does not wrap content filters, so this module
//! calls WebKitGTK's C functions directly (`webkit2gtk_sys`). Each `unsafe`
//! block says why the call is sound.

use super::{BlocklistError, DOWNLOAD_TIMEOUT, cache_key, content_rules, download_all, is_fresh};
use crate::http::UreqClient;
use gtk::gio::ffi::{GAsyncResult, GCancellable};
use gtk::glib;
use gtk::glib::ffi::{GError, gpointer};
use gtk::glib::gobject_ffi::GObject;
use gtk::glib::prelude::ObjectType;
use gtk::glib::translate::{FromGlibPtrFull, ToGlibPtr};
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use webkit2gtk_sys as ffi;

/// The filter's name in the store.
const FILTER_ID: &str = "filter-lists";

/// The store's folder, in the app's data folder.
const STORE_DIR: &str = "content-filters";

/// Beside the compiled filter: the list URLs it was built from. Its age is
/// the filter's age.
const STAMP_FILE: &str = "filter-lists.stamp";

/// Wakes the event loop; called from the loading thread and the UI thread.
type Notify = Arc<dyn Fn() + Send + Sync>;

/// What the loading thread got ready for the UI thread.
#[derive(Debug)]
enum Prepared {
    /// The compiled filter on disk is current (or, offline, the best there is).
    Saved,
    /// Rules to compile.
    Rules {
        json: String,
        count: usize,
        /// Every list downloaded; only then is the filter stamped as current.
        complete: bool,
    },
}

/// One reference to a compiled content filter, given back when dropped.
struct Filter(NonNull<ffi::WebKitUserContentFilter>);

impl Drop for Filter {
    fn drop(&mut self) {
        // SAFETY: `Filter` owns exactly one reference, taken in `finished`.
        unsafe { ffi::webkit_user_content_filter_unref(self.0.as_ptr()) };
    }
}

/// What the UI thread keeps.
struct State {
    /// The list URLs.
    urls: Vec<String>,
    /// The store's folder.
    store_dir: PathBuf,
    /// Filled by the loading thread, taken by the UI thread.
    prepared: Arc<Mutex<Option<Prepared>>>,
    /// The compiled filter, once WebKit has it.
    filter: RefCell<Option<Filter>>,
    /// The menu switch.
    enabled: Cell<bool>,
    notify: Notify,
}

/// The filter lists, shared by every web view of the app. Lives on the UI
/// thread (it holds WebKit objects, which may only be used there).
pub struct FilterLists {
    state: Rc<State>,
}

impl FilterLists {
    /// Start preparing the filter on a background thread, switched on.
    ///
    /// # Arguments
    ///
    /// * `urls` - Filter list URLs (config.json `filterLists.lists`).
    /// * `data_dir` - The app's data folder; the compiled filter is kept
    ///   there.
    /// * `ready` - Called (from any thread) each time there is a step to
    ///   take; then call [`FilterLists::on_ready`] on the UI thread.
    ///
    /// # Returns
    ///
    /// The lists; once [`FilterLists::on_ready`] says so, [`show`] them in
    /// each web view.
    ///
    /// [`show`]: FilterLists::show
    pub fn start(
        urls: Vec<String>,
        data_dir: &Path,
        ready: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let state = Rc::new(State {
            urls,
            store_dir: data_dir.join(STORE_DIR),
            prepared: Arc::default(),
            filter: RefCell::default(),
            enabled: Cell::new(true),
            notify: Arc::new(ready),
        });
        prepare_in_background(&state, false);
        Self { state }
    }

    /// Take the next step (UI thread): compile or load what the loading
    /// thread prepared.
    ///
    /// # Returns
    ///
    /// `true` once the filter is ready; then [`FilterLists::show`] it in
    /// every web view.
    pub fn on_ready(&self) -> bool {
        if self.state.filter.borrow().is_some() {
            return true;
        }
        // A poisoned lock only means the loading thread panicked mid-write.
        let prepared = self
            .state
            .prepared
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        match prepared {
            Some(Prepared::Saved) => load(&self.state),
            Some(Prepared::Rules {
                json,
                count,
                complete,
            }) => save(&self.state, json, count, complete),
            None => {}
        }
        false
    }

    /// The menu switch.
    ///
    /// # Arguments
    ///
    /// * `on` - The new state.
    ///
    /// # Returns
    ///
    /// `true` if it changed; then call [`FilterLists::show`] (on) or
    /// [`FilterLists::hide`] (off) for each web view.
    pub fn set_enabled(&self, on: bool) -> bool {
        self.state.enabled.replace(on) != on
    }

    /// Apply the filter to `webview`, if it is ready and blocking is on.
    ///
    /// # Arguments
    ///
    /// * `webview` - A site web view.
    pub fn show(&self, webview: &wry::WebView) {
        if !self.state.enabled.get() {
            return;
        }
        if let Some(filter) = self.state.filter.borrow().as_ref() {
            with_manager(webview, |manager| {
                // SAFETY: both are live objects on the UI thread. Adding a
                // filter with the same identifier again replaces it, so
                // showing twice is harmless.
                unsafe { ffi::webkit_user_content_manager_add_filter(manager, filter.0.as_ptr()) };
            });
        }
    }

    /// Take the filter out of `webview`. Pages already loaded keep what was
    /// hidden until they are reloaded.
    ///
    /// # Arguments
    ///
    /// * `webview` - A site web view.
    pub fn hide(&self, webview: &wry::WebView) {
        if let Some(filter) = self.state.filter.borrow().as_ref() {
            with_manager(webview, |manager| {
                // SAFETY: as in `show`; removing a filter the manager does
                // not have is a no-op.
                unsafe {
                    ffi::webkit_user_content_manager_remove_filter(manager, filter.0.as_ptr());
                };
            });
        }
    }
}

/// Run `apply` with `webview`'s content manager, if it has one.
fn with_manager(webview: &wry::WebView, apply: impl FnOnce(*mut ffi::WebKitUserContentManager)) {
    use webkit2gtk::WebViewExt;
    use wry::WebViewExtUnix;

    match webview.webview().user_content_manager() {
        Some(manager) => apply(manager.to_glib_none().0),
        None => log::warn!(target: "filter-lists", "a web view has no content manager"),
    }
}

/// Prepare the filter on a background thread, then notify.
///
/// # Arguments
///
/// * `state` - Where the result goes.
/// * `rebuild` - Download and convert the lists even if the compiled filter
///   is current (it could not be loaded).
fn prepare_in_background(state: &State, rebuild: bool) {
    let (urls, stamp, slot, notify) = (
        state.urls.clone(),
        state.store_dir.join(STAMP_FILE),
        Arc::clone(&state.prepared),
        Arc::clone(&state.notify),
    );
    let spawned = std::thread::Builder::new()
        .name("filter-lists".into())
        .spawn(move || {
            let started = Instant::now();
            match prepare(&urls, &stamp, rebuild) {
                Ok(prepared) => {
                    log::info!(
                        target: "filter-lists",
                        "prepared in {:.1?}: {}",
                        started.elapsed(),
                        match &prepared {
                            Prepared::Saved => "the compiled filter is current".to_owned(),
                            Prepared::Rules { count, .. } => format!("{count} rules"),
                        }
                    );
                    if let Ok(mut slot) = slot.lock() {
                        *slot = Some(prepared);
                    }
                    notify();
                }
                Err(e) => log::warn!(target: "filter-lists", "nothing is blocked: {e}"),
            }
        });
    if let Err(e) = spawned {
        log::error!(target: "filter-lists", "could not start loading the lists: {e}");
    }
}

/// Decide what to compile (loading thread): nothing, when the compiled
/// filter is current; otherwise the rules of freshly downloaded lists.
/// **Blocking**: downloads the lists.
///
/// # Arguments
///
/// * `urls` - The filter list URLs.
/// * `stamp` - The compiled filter's stamp file.
/// * `rebuild` - Ignore the compiled filter.
///
/// # Errors
///
/// [`BlocklistError::NoLists`] for no URLs; [`BlocklistError::Unavailable`]
/// when nothing downloads and there is no compiled filter for these lists.
fn prepare(urls: &[String], stamp: &Path, rebuild: bool) -> Result<Prepared, BlocklistError> {
    if urls.is_empty() {
        return Err(BlocklistError::NoLists);
    }
    let saved = !rebuild && fs::read_to_string(stamp).is_ok_and(|key| key == cache_key(urls));
    if saved && is_fresh(stamp) {
        return Ok(Prepared::Saved);
    }
    let client = UreqClient::with_timeout(DOWNLOAD_TIMEOUT);
    let (lists, failed) = download_all(&client, urls);
    if lists.is_empty() {
        // Offline: an out-of-date filter is better than none.
        return if saved {
            Ok(Prepared::Saved)
        } else {
            Err(BlocklistError::Unavailable(urls.len()))
        };
    }
    let (json, count) = content_rules(lists);
    Ok(Prepared::Rules {
        json,
        count,
        complete: failed == 0,
    })
}

/// Have WebKit compile `json` into the filter and keep it on disk.
fn save(state: &Rc<State>, json: String, count: usize, complete: bool) {
    let started = Instant::now();
    let bytes = glib::Bytes::from_owned(json.into_bytes());
    let state_later = Rc::clone(state);
    let done = Box::new(move |result: Result<Filter, glib::Error>| match result {
        Ok(filter) => {
            log::info!(
                target: "filter-lists",
                "compiled {count} rules in {:.1?}", started.elapsed()
            );
            if complete {
                write_stamp(&state_later);
            }
            ready(&state_later, filter);
        }
        Err(e) => log::warn!(target: "filter-lists", "WebKit refused the rules: {e}"),
    });
    with_store(state, |store, id| {
        // SAFETY: UI thread; `store`, `id` and `bytes` are live for the
        // call (WebKit takes its own reference to the bytes); `finished`
        // receives `done` back exactly once.
        unsafe {
            ffi::webkit_user_content_filter_store_save(
                store,
                id,
                bytes.to_glib_none().0,
                ptr::null_mut::<GCancellable>(),
                Some(finished),
                pending(ffi::webkit_user_content_filter_store_save_finish, done),
            );
        }
    });
}

/// Have WebKit load the compiled filter from disk; if it cannot (a newer
/// WebKit reads older filters as invalid), build it again.
fn load(state: &Rc<State>) {
    let state_later = Rc::clone(state);
    let done = Box::new(move |result: Result<Filter, glib::Error>| match result {
        Ok(filter) => {
            log::info!(target: "filter-lists", "loaded the compiled filter");
            ready(&state_later, filter);
        }
        Err(e) => {
            log::info!(target: "filter-lists", "compiling again: the saved filter did not load ({e})");
            prepare_in_background(&state_later, true);
        }
    });
    with_store(state, |store, id| {
        // SAFETY: as in `save`.
        unsafe {
            ffi::webkit_user_content_filter_store_load(
                store,
                id,
                ptr::null_mut::<GCancellable>(),
                Some(finished),
                pending(ffi::webkit_user_content_filter_store_load_finish, done),
            );
        }
    });
}

/// Keep the filter and tell the app it can show it.
fn ready(state: &State, filter: Filter) {
    state.filter.replace(Some(filter));
    (state.notify)();
}

/// Record that the compiled filter matches the configured lists, as of now.
fn write_stamp(state: &State) {
    let stamp = state.store_dir.join(STAMP_FILE);
    let written = fs::create_dir_all(&state.store_dir)
        .and_then(|()| fs::write(&stamp, cache_key(&state.urls)));
    if let Err(e) = written {
        log::warn!(target: "filter-lists", "cannot save {}: {e}", stamp.display());
    }
}

/// Run `operation` with a store in [`State::store_dir`] and the filter's
/// identifier, as C pointers valid during the call.
fn with_store(
    state: &State,
    operation: impl FnOnce(*mut ffi::WebKitUserContentFilterStore, *const std::ffi::c_char),
) {
    let dir = state.store_dir.to_string_lossy();
    // `to_glib_none` makes NUL-terminated copies that live as long as these
    // `Stash` values, i.e. to the end of this function.
    let dir_c = dir.as_ref().to_glib_none();
    let id_c = FILTER_ID.to_glib_none();
    // SAFETY: a valid path; the store is a new object we own one reference
    // to, which `glib::Object` gives back when dropped. Pending operations
    // keep their own reference, so dropping it early is fine.
    let store: glib::Object = unsafe {
        glib::Object::from_glib_full(
            ffi::webkit_user_content_filter_store_new(dir_c.0).cast::<GObject>(),
        )
    };
    operation(store.as_ptr().cast(), id_c.0);
}

/// Finishes a store operation and returns the filter (`save_finish` or
/// `load_finish`).
type Finish = unsafe extern "C" fn(
    *mut ffi::WebKitUserContentFilterStore,
    *mut GAsyncResult,
    *mut *mut GError,
) -> *mut ffi::WebKitUserContentFilter;

/// What runs when a store operation ends.
type Done = Box<dyn FnOnce(Result<Filter, glib::Error>)>;

/// A store operation's `finish` function and what to do with its result,
/// boxed into the `user_data` pointer C callbacks get.
fn pending(finish: Finish, done: Done) -> gpointer {
    Box::into_raw(Box::new((finish, done))).cast()
}

/// The callback of every store operation: finish it and hand the result on.
///
/// # Safety
///
/// Called by GLib on the UI thread, once per operation, with the `user_data`
/// made by [`pending`].
unsafe extern "C" fn finished(source: *mut GObject, result: *mut GAsyncResult, data: gpointer) {
    // SAFETY: `data` is the box `pending` leaked, given back exactly once.
    let (finish, done) = *unsafe { Box::from_raw(data.cast::<(Finish, Done)>()) };
    let mut error: *mut GError = ptr::null_mut();
    // SAFETY: `source` is the store the operation was started on, and
    // `result` its result, as GLib promises.
    let filter = unsafe { finish(source.cast(), result, &mut error) };
    let outcome = match NonNull::new(filter) {
        Some(filter) => Ok(Filter(filter)),
        None if error.is_null() => Err(glib::Error::new(
            glib::FileError::Failed,
            "WebKit returned no filter",
        )),
        // SAFETY: on failure WebKit sets `error`, which we now own.
        None => Err(unsafe { glib::Error::from_glib_full(error) }),
    };
    done(outcome);
}
