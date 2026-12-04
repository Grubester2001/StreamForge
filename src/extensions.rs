//! Browser extensions bundled with the app, run by WebView2 itself.
//!
//! One, on YouTube (see extensions/README.md): **SponsorBlock**
//! (`extensions/sponsorblock`), switched with
//! `"youtube": { "sponsorBlock": true }`.
//!
//! Up to 1.x, ImprovedTube was bundled too. The app's own YouTube tweaks
//! (src/youtube_tweaks.rs) replaced it, and [`sync`] switches off the copy
//! an older version installed (see [`RETIRED`]).
//!
//! The extensions' own files run unchanged, as in Chrome or Edge: their
//! content scripts on youtube.com, their background service workers, and
//! their settings pages, which the app opens in a window of their own (see
//! `open_settings` in main.rs).
//!
//! How they get there:
//! 1. build.rs embeds every file under `extensions/` into the binary, with a
//!    stamp per extension that changes whenever one of its files does.
//! 2. [`unpack`] writes an extension to `%LOCALAPPDATA%\streamforge\extensions\`
//!    whenever its embedded files changed (tracked by its stamp file).
//! 3. [`sync`] makes the WebView2 profile match the config (installed and
//!    enabled, or disabled) and reports the extensions' ids, which their
//!    settings windows need for their `chrome-extension://<id>/` URLs.
//!
//! WebView2 supports most extension APIs they rely on (`chrome.storage`,
//! `chrome.runtime` messaging, content scripts). It has no browser toolbar,
//! so features tied to it (the toolbar popup, right-click on the toolbar
//! icon, the side panel) are not available.
//!
//! BetterTTV, on Twitch, is not one of these: its licence does not allow
//! bundling it, so the app downloads it instead (see src/betterttv.rs).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/extensions.rs"));
}

/// Written next to the unpacked files; holds the extension's stamp.
const STAMP_FILE: &str = ".streamforge_stamp";

/// Names (as the profile reports them) of extensions an older version
/// bundled: ImprovedTube, "'Improve YouTube!' 🎧 (for YouTube & Videos)".
/// [`sync`] disables them rather than removing them, as removing one opens
/// its "uninstalled" page.
pub const RETIRED: [&str; 1] = ["Improve YouTube"];

/// A browser extension bundled with the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bundled {
    SponsorBlock,
}

/// Where an extension's settings page is and how big its window is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettingsPage {
    /// The page, relative to the extension's root.
    pub path: &'static str,
    /// Window size in logical pixels.
    pub width: f64,
    pub height: f64,
    /// Whether the user may resize the window: a full options page may, a
    /// fixed-size popup panel may not.
    pub resizable: bool,
}

impl Bundled {
    /// Every bundled extension, in menu order.
    pub const ALL: [Bundled; 1] = [Bundled::SponsorBlock];

    /// Its folder under `extensions/` (and under the unpack root).
    pub fn dir(self) -> &'static str {
        match self {
            Bundled::SponsorBlock => "sponsorblock",
        }
    }

    /// Its name in menus and logs.
    pub fn display_name(self) -> &'static str {
        match self {
            Bundled::SponsorBlock => "SponsorBlock",
        }
    }

    /// Its settings page: SponsorBlock's full options page.
    pub fn settings_page(self) -> SettingsPage {
        match self {
            Bundled::SponsorBlock => SettingsPage {
                path: "options/options.html",
                width: 1000.0,
                height: 760.0,
                resizable: true,
            },
        }
    }

    /// True if `name`, as the WebView2 profile reports it, is this
    /// extension's: SponsorBlock's manifest name is "SponsorBlock for
    /// YouTube - Skip Sponsorships".
    #[cfg_attr(not(windows), allow(dead_code))]
    fn owns_name(self, name: &str) -> bool {
        match self {
            Bundled::SponsorBlock => name.contains("SponsorBlock"),
        }
    }

    /// The stamp of the embedded files (empty if it is not embedded).
    fn stamp(self) -> &'static str {
        embedded::STAMPS
            .iter()
            .find(|(folder, _)| *folder == self.dir())
            .map_or("", |(_, stamp)| stamp)
    }
}

/// An extension folder on disk, from [`unpack`]. Only WebView2 installs it.
#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Unpacked {
    pub dir: PathBuf,
    /// The files were (re)written just now: a first run, or a new version
    /// of the app with different extension files.
    pub changed: bool,
}

/// Unpack the embedded extension `ext` under `root` (if it is not already
/// there in this exact version) and return its folder.
///
/// # Arguments
///
/// * `root` - The folder that holds every unpacked extension.
/// * `ext` - Which extension.
///
/// # Returns
///
/// Its folder, and whether the files were written just now.
///
/// # Errors
///
/// Returns an I/O error if the files cannot be written, or `NotFound` if
/// this build has no files for `ext`.
pub fn unpack(root: &Path, ext: Bundled) -> io::Result<Unpacked> {
    let dir = root.join(ext.dir());
    let stamp_path = dir.join(STAMP_FILE);
    let stamp = ext.stamp();
    if fs::read_to_string(&stamp_path).is_ok_and(|s| s == stamp) {
        return Ok(Unpacked {
            dir,
            changed: false,
        });
    }

    let prefix = format!("{}/", ext.dir());
    let files: Vec<_> = embedded::FILES
        .iter()
        .filter(|(rel, _)| rel.starts_with(&prefix))
        .collect();
    if files.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("extension {:?} is not embedded", ext.dir()),
        ));
    }

    // Start clean, so files removed in a newer version do not linger. This
    // folder belongs to the app alone (it is not the user's download).
    if dir.exists() {
        fs::remove_dir_all(&dir)?;
    }
    for (rel, bytes) in files {
        // Embedded paths come from our own build and never contain `..`.
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, bytes)?;
    }
    fs::write(&stamp_path, stamp)?;
    Ok(Unpacked { dir, changed: true })
}

/// The extensions [`sync`] left installed and enabled, with their ids.
pub type Installed = Vec<(Bundled, String)>;

/// Make the web view's profile match the config, for every bundled
/// extension: installed and enabled when its entry in `wanted` has a folder,
/// disabled when it has `None`.
///
/// * Already installed and the files did not change: only make sure it is
///   enabled. (Adding the folder again would make WebView2 uninstall and
///   reinstall it, which loses its settings and opens its "uninstalled" page.)
/// * Not installed yet, or new files: add the folder.
/// * Turned off: disabled, not removed, so its settings survive (and,
///   again, no "uninstalled" page).
///
/// WebView2 does this asynchronously; `done` is called once, on the UI
/// thread, after every extension's state has actually changed (failures
/// are logged and leave that extension out of the result).
///
/// # Arguments
///
/// * `webview` - Any web view of the profile.
/// * `wanted` - Each extension, with its unpacked folder when it is wanted.
/// * `done` - Receives the extensions that are installed and enabled.
#[cfg(windows)]
pub fn sync(
    webview: &wry::WebView,
    wanted: Vec<(Bundled, Option<Unpacked>)>,
    done: impl FnOnce(Installed) + 'static,
) {
    use std::cell::RefCell;
    use std::rc::Rc;
    use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_13, ICoreWebView2Profile7};
    use webview2_com::ProfileGetBrowserExtensionsCompletedHandler;
    use windows::core::Interface;
    use wry::WebViewExtWindows;

    // SAFETY: all calls are made on the UI thread that owns the web view,
    // as WebView2 requires; the handlers run later on that same thread.
    let result = unsafe {
        webview
            .webview()
            .cast::<ICoreWebView2_13>()
            .and_then(|w| w.Profile())
            .and_then(|p| p.cast::<ICoreWebView2Profile7>())
    };
    let profile = match result {
        Ok(p) => p,
        Err(e) => {
            log::warn!(target: "extensions", "this WebView2 Runtime does not support extensions: {e}");
            return done(Vec::new());
        }
    };

    let profile_for_add = profile.clone();
    let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(
        move |result, list| {
            // `Rc<RefCell<..>>`: shared, mutable state for the completion
            // handlers below, which all run later on this one thread (the
            // single-threaded counterpart of `Arc<Mutex<..>>`).
            let progress = Rc::new(RefCell::new(Progress {
                left: wanted.len(),
                installed: Vec::new(),
                done: Some(Box::new(done)),
            }));
            if wanted.is_empty() {
                Progress::finish_one(&progress, None);
            }
            let list = match result {
                Ok(()) => list,
                Err(_) => None,
            };
            if let Some(list) = &list {
                // SAFETY: as below.
                for retired in unsafe { find_retired(list) } {
                    log::info!(target: "extensions", "no longer bundled: switching off the copy installed before");
                    set_enabled(retired, false, |_| ());
                }
            }
            for (ext, folder) in wanted {
                // SAFETY: called by WebView2 on the UI thread with a live list.
                let existing = list.as_ref().and_then(|l| unsafe { find(l, ext) });
                let progress = Rc::clone(&progress);
                let finish = move |id: Option<String>| {
                    Progress::finish_one(&progress, id.map(|id| (ext, id)));
                };
                match (folder, existing) {
                    (Some(Unpacked { changed: false, .. }), Some(found)) => {
                        set_enabled(found, true, finish);
                    }
                    (Some(Unpacked { dir, .. }), _) => add(&profile_for_add, &dir, finish),
                    (None, Some(found)) => set_enabled(found, false, finish),
                    (None, None) => finish(None),
                }
            }
            Ok(())
        },
    ));
    // SAFETY: see above.
    if let Err(e) = unsafe { profile.GetBrowserExtensions(&handler) } {
        log::warn!(target: "extensions", "could not list extensions: {e}");
    }
}

/// Make the web view's profile match the config. Only WebView2 runs
/// browser extensions, so elsewhere nothing is installed.
///
/// # Arguments
///
/// * `_webview` - Unused.
/// * `_wanted` - Unused.
/// * `done` - Called at once with no extensions.
#[cfg(not(windows))]
pub fn sync(
    _webview: &wry::WebView,
    _wanted: Vec<(Bundled, Option<Unpacked>)>,
    done: impl FnOnce(Installed) + 'static,
) {
    done(Vec::new());
}

/// How far a [`sync`] has got: it reports once every extension is done.
#[cfg(windows)]
struct Progress {
    /// Extensions still waiting for WebView2.
    left: usize,
    installed: Installed,
    /// `sync`'s callback, until it has been called.
    done: Option<Box<dyn FnOnce(Installed)>>,
}

#[cfg(windows)]
impl Progress {
    /// Record one finished extension (`Some` if it is now enabled), and
    /// report the result after the last one.
    fn finish_one(
        progress: &std::rc::Rc<std::cell::RefCell<Self>>,
        enabled: Option<(Bundled, String)>,
    ) {
        // The borrow ends before `done` runs, so `done` may start another
        // sync without a "already borrowed" panic.
        let report = {
            let mut p = progress.borrow_mut();
            p.installed.extend(enabled);
            p.left = p.left.saturating_sub(1);
            if p.left == 0 {
                p.done
                    .take()
                    .map(|done| (done, std::mem::take(&mut p.installed)))
            } else {
                None
            }
        };
        if let Some((done, installed)) = report {
            done(installed);
        }
    }
}

#[cfg(windows)]
type Extension = webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2BrowserExtension;

/// The installed copy of `ext`, if any.
#[cfg(windows)]
unsafe fn find(
    list: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2BrowserExtensionList,
    ext: Bundled,
) -> Option<Extension> {
    let mut count = 0;
    // SAFETY: the caller guarantees a live list on the UI thread.
    unsafe {
        let _ = list.Count(&mut count);
        (0..count)
            .filter_map(|i| list.GetValueAtIndex(i).ok())
            .find(|found| ext.owns_name(&read_string(|p| found.Name(p))))
    }
}

/// The installed extensions whose names are in [`RETIRED`].
#[cfg(windows)]
unsafe fn find_retired(
    list: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2BrowserExtensionList,
) -> Vec<Extension> {
    let mut count = 0;
    // SAFETY: the caller guarantees a live list on the UI thread.
    unsafe {
        let _ = list.Count(&mut count);
        (0..count)
            .filter_map(|i| list.GetValueAtIndex(i).ok())
            .filter(|found| is_retired(&read_string(|p| found.Name(p))))
            .collect()
    }
}

/// True if `name` is one of the [`RETIRED`] extensions'.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_retired(name: &str) -> bool {
    RETIRED.iter().any(|retired| name.contains(retired))
}

/// Install the unpacked folder `dir`, then make sure it is enabled.
#[cfg(windows)]
fn add(
    profile: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Profile7,
    dir: &Path,
    done: impl FnOnce(Option<String>) + 'static,
) {
    use webview2_com::ProfileAddBrowserExtensionCompletedHandler;
    use windows::core::HSTRING;

    // WebView2 may never call a handler it failed to start, so `done` is
    // shared between the handler and the error path below; whichever runs
    // takes it.
    let done = std::rc::Rc::new(std::cell::Cell::new(Some(done)));
    let done_later = std::rc::Rc::clone(&done);
    let handler =
        ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, extension| {
            let Some(done) = done_later.take() else {
                return Ok(());
            };
            match (result, extension) {
                (Ok(()), Some(ext)) => set_enabled(ext, true, done),
                (Err(e), _) => {
                    log::warn!(target: "extensions", "install failed: {e}");
                    done(None);
                }
                (Ok(()), None) => done(None),
            }
            Ok(())
        }));
    // SAFETY: called on the UI thread that owns the profile.
    if let Err(e) = unsafe { profile.AddBrowserExtension(&HSTRING::from(dir), &handler) } {
        log::warn!(target: "extensions", "install failed: {e}");
        if let Some(done) = done.take() {
            done(None);
        }
    }
}

/// Enable or disable `ext` if needed, then report its id (when enabled)
/// via `done`.
#[cfg(windows)]
fn set_enabled(ext: Extension, enable: bool, done: impl FnOnce(Option<String>) + 'static) {
    use webview2_com::BrowserExtensionEnableCompletedHandler;
    use windows::core::BOOL;

    // SAFETY: called on the UI thread with a live extension.
    let (id, name, is_enabled) = unsafe {
        let mut enabled = BOOL(0);
        let _ = ext.IsEnabled(&mut enabled);
        (
            read_string(|p| ext.Id(p)),
            read_string(|p| ext.Name(p)),
            enabled.as_bool(),
        )
    };
    let outcome = move || enable.then_some(id);

    if is_enabled == enable {
        if enable {
            log::info!(target: "extensions", "{name} is installed");
        }
        return done(outcome());
    }

    if enable {
        log::info!(target: "extensions", "enabling {name}");
    } else {
        log::info!(target: "extensions", "disabling {name}");
    }
    // As in `add`: whichever of the handler and the error path runs calls
    // `done`.
    let done = std::rc::Rc::new(std::cell::Cell::new(Some((done, outcome))));
    let done_later = std::rc::Rc::clone(&done);
    let handler = BrowserExtensionEnableCompletedHandler::create(Box::new(move |result| {
        if let Err(e) = result {
            log::warn!(target: "extensions", "could not change the extension's state: {e}");
        }
        if let Some((done, outcome)) = done_later.take() {
            done(outcome());
        }
        Ok(())
    }));
    // SAFETY: as above.
    if let Err(e) = unsafe { ext.Enable(enable, &handler) } {
        log::warn!(target: "extensions", "could not change the extension's state: {e}");
        if let Some((done, _)) = done.take() {
            done(None);
        }
    }
}

/// Read a COM string out-parameter.
#[cfg(windows)]
unsafe fn read_string(
    get: impl FnOnce(*mut windows::core::PWSTR) -> windows::core::Result<()>,
) -> String {
    let mut value = windows::core::PWSTR::null();
    match get(&mut value) {
        Ok(()) => webview2_com::take_pwstr(value),
        Err(_) => String::new(),
    }
}

/// `chrome-extension://<id>/<page>`, for the settings windows.
pub fn page_url(id: &str, page: &str) -> String {
    format!("chrome-extension://{id}/{page}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty unpack root for one test.
    fn test_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("streamforge_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        root
    }

    #[test]
    fn every_extension_is_embedded_with_its_settings_page() {
        for ext in Bundled::ALL {
            let manifest = embedded::FILES
                .iter()
                .find(|(rel, _)| *rel == format!("{}/manifest.json", ext.dir()))
                .expect("manifest.json is embedded");
            let json: serde_json::Value = serde_json::from_slice(manifest.1).unwrap();

            assert_eq!(json["manifest_version"], 3, "{ext:?}");
            assert!(
                embedded::FILES
                    .iter()
                    .any(|(rel, _)| *rel == format!("{}/{}", ext.dir(), ext.settings_page().path)),
                "{ext:?} settings page"
            );
            assert!(!ext.stamp().is_empty(), "{ext:?} stamp");
        }
    }

    #[test]
    fn installed_names_are_told_apart() {
        let improvedtube = "'Improve YouTube!' 🎧 (for YouTube & Videos)";
        let sponsorblock = "SponsorBlock for YouTube - Skip Sponsorships";

        assert!(Bundled::SponsorBlock.owns_name(sponsorblock));
        assert!(!Bundled::SponsorBlock.owns_name(improvedtube));
        assert!(is_retired(improvedtube));
        assert!(!is_retired(sponsorblock));
    }

    #[test]
    fn retired_extensions_are_no_longer_embedded() {
        assert!(
            !embedded::FILES
                .iter()
                .any(|(rel, _)| rel.starts_with("improvedtube/"))
        );
    }

    #[test]
    fn unpack_writes_once_per_version() {
        let root = test_root("unpack");
        let first = unpack(&root, Bundled::SponsorBlock).unwrap();
        assert!(first.changed);
        let dir = first.dir;
        assert!(dir.join("manifest.json").is_file());
        assert!(dir.join("options/options.html").is_file());

        // A stray file is kept while the stamp matches (no rewrite)...
        fs::write(dir.join("stray.txt"), "x").unwrap();
        assert!(!unpack(&root, Bundled::SponsorBlock).unwrap().changed);
        assert!(dir.join("stray.txt").exists());
        // ...and cleared when the version changes.
        fs::write(dir.join(STAMP_FILE), "old").unwrap();
        assert!(unpack(&root, Bundled::SponsorBlock).unwrap().changed);
        assert!(!dir.join("stray.txt").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn interrupted_unpack_is_redone_on_next_start() {
        // Arrange: an unpack that stopped before writing its stamp (the app
        // was closed or the disk filled), leaving a partial folder.
        let root = test_root("interrupted");
        let dir = root.join(Bundled::SponsorBlock.dir());
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("manifest.json"), "{ truncated").unwrap();

        // Act
        let unpacked = unpack(&root, Bundled::SponsorBlock).unwrap();

        // Assert: rewritten whole, and stamped so the next start skips it.
        assert!(unpacked.changed);
        let manifest = fs::read(dir.join("manifest.json")).unwrap();
        assert!(serde_json::from_slice::<serde_json::Value>(&manifest).is_ok());
        assert_eq!(
            fs::read_to_string(dir.join(STAMP_FILE)).unwrap(),
            Bundled::SponsorBlock.stamp()
        );
        assert!(!unpack(&root, Bundled::SponsorBlock).unwrap().changed);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn page_urls() {
        assert_eq!(
            page_url("abc", "menu/index.html"),
            "chrome-extension://abc/menu/index.html"
        );
    }
}
