//! Browser extensions bundled with the app, run by WebView2 itself.
//!
//! Currently one: **ImprovedTube** (`extensions/improvedtube`, see
//! extensions/README.md), enabled with `"youtube": { "improvedTube": true }`.
//! The extension's own files run unchanged, as in Chrome or Edge: its
//! content scripts on youtube.com, its background service worker, and its
//! settings page (`menu/index.html`), which the app opens in a separate
//! window (see `open_settings` in main.rs).
//!
//! How it gets there:
//! 1. build.rs embeds every file under `extensions/` into the binary.
//! 2. [`unpack`] writes them to `%LOCALAPPDATA%\streamforge\extensions\`
//!    whenever the embedded files changed (tracked by a stamp file).
//! 3. [`sync`] makes the WebView2 profile match the config (installed and
//!    enabled, or disabled) and reports the extension id, which the settings
//!    window needs for its `chrome-extension://<id>/` URL.
//!
//! WebView2 supports most extension APIs ImprovedTube relies on
//! (`chrome.storage`, `chrome.runtime` messaging, content scripts). It has no
//! browser toolbar, so features tied to it (the toolbar popup, right-click on
//! the toolbar icon, the side panel) are not available.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/extensions.rs"));
}

/// Folder name of ImprovedTube under `extensions/`.
pub const IMPROVEDTUBE_DIR: &str = "improvedtube";

/// ImprovedTube's settings page, relative to its extension root.
pub const IMPROVEDTUBE_SETTINGS_PAGE: &str = "menu/index.html";

/// Written next to the unpacked files; holds [`embedded::STAMP`].
const STAMP_FILE: &str = ".streamforge_stamp";

/// An extension folder on disk, from [`unpack`]. Only WebView2 installs it.
#[derive(Debug)]
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Unpacked {
    pub dir: PathBuf,
    /// The files were (re)written just now: a first run, or a new version
    /// of the app with different extension files.
    pub changed: bool,
}

/// Unpack the embedded extension `name` under `root` (if it is not already
/// there in this exact version) and return its folder.
pub fn unpack(root: &Path, name: &str) -> io::Result<Unpacked> {
    let dir = root.join(name);
    let stamp_path = dir.join(STAMP_FILE);
    if fs::read_to_string(&stamp_path).is_ok_and(|s| s == embedded::STAMP) {
        return Ok(Unpacked {
            dir,
            changed: false,
        });
    }

    let prefix = format!("{name}/");
    let files: Vec<_> = embedded::FILES
        .iter()
        .filter(|(rel, _)| rel.starts_with(&prefix))
        .collect();
    if files.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("extension {name:?} is not embedded"),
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
    fs::write(&stamp_path, embedded::STAMP)?;
    Ok(Unpacked { dir, changed: true })
}

/// The result of [`sync`], delivered later on the event loop.
#[derive(Debug)]
pub enum SyncResult {
    /// Installed and enabled; this is its id.
    #[cfg_attr(not(windows), allow(dead_code))]
    Installed(String),
    /// Not wanted (any installed copy was disabled), or installing failed.
    None,
}

/// Make the web view's profile match the config: ImprovedTube installed and
/// enabled when `wanted` is `Some`, disabled when `None`.
///
/// * Already installed and the files did not change: only make sure it is
///   enabled. (Adding the folder again would make WebView2 uninstall and
///   reinstall it, which loses its settings and opens its "uninstalled" page.)
/// * Not installed yet, or new files: add the folder.
/// * Turned off: disabled, not removed, so its settings survive (and,
///   again, no "uninstalled" page).
///
/// WebView2 does this asynchronously; `done` is called once, on the UI
/// thread, after the extension's state has actually changed (or on failure).
#[cfg(windows)]
pub fn sync(
    webview: &wry::WebView,
    wanted: Option<&Unpacked>,
    done: impl FnOnce(SyncResult) + 'static,
) {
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
            return done(SyncResult::None);
        }
    };

    let wanted = wanted.map(|u| (u.dir.clone(), u.changed));
    let profile_for_add = profile.clone();
    let handler =
        ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |result, list| {
            // SAFETY: called by WebView2 on the UI thread with a live list.
            let existing = match (result, list) {
                (Ok(()), Some(list)) => unsafe { find_improvedtube(&list) },
                _ => None,
            };
            match (wanted, existing) {
                (Some((_, false)), Some(ext)) => set_enabled(ext, true, done),
                (Some((dir, _)), _) => add(&profile_for_add, &dir, done),
                (None, Some(ext)) => set_enabled(ext, false, done),
                (None, None) => done(SyncResult::None),
            }
            Ok(())
        }));
    // SAFETY: see above.
    if let Err(e) = unsafe { profile.GetBrowserExtensions(&handler) } {
        log::warn!(target: "extensions", "could not list extensions: {e}");
    }
}

#[cfg(not(windows))]
pub fn sync(
    _webview: &wry::WebView,
    _wanted: Option<&Unpacked>,
    done: impl FnOnce(SyncResult) + 'static,
) {
    done(SyncResult::None);
}

#[cfg(windows)]
type Extension = webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2BrowserExtension;

/// The installed ImprovedTube, if any.
#[cfg(windows)]
unsafe fn find_improvedtube(
    list: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2BrowserExtensionList,
) -> Option<Extension> {
    let mut count = 0;
    // SAFETY: the caller guarantees a live list on the UI thread.
    unsafe {
        let _ = list.Count(&mut count);
        (0..count)
            .filter_map(|i| list.GetValueAtIndex(i).ok())
            .find(|ext| is_improvedtube_name(&read_string(|p| ext.Name(p))))
    }
}

/// Install the unpacked folder `dir`, then make sure it is enabled.
#[cfg(windows)]
fn add(
    profile: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Profile7,
    dir: &Path,
    done: impl FnOnce(SyncResult) + 'static,
) {
    use webview2_com::ProfileAddBrowserExtensionCompletedHandler;
    use windows::core::HSTRING;

    let handler =
        ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, extension| {
            match (result, extension) {
                (Ok(()), Some(ext)) => set_enabled(ext, true, done),
                (Err(e), _) => {
                    log::warn!(target: "extensions", "install failed: {e}");
                    done(SyncResult::None);
                }
                (Ok(()), None) => done(SyncResult::None),
            }
            Ok(())
        }));
    // SAFETY: called on the UI thread that owns the profile.
    if let Err(e) = unsafe { profile.AddBrowserExtension(&HSTRING::from(dir), &handler) } {
        log::warn!(target: "extensions", "install failed: {e}");
    }
}

/// Enable or disable `ext` if needed, then report the outcome via `done`.
#[cfg(windows)]
fn set_enabled(ext: Extension, enable: bool, done: impl FnOnce(SyncResult) + 'static) {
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
    let outcome = move || {
        if enable {
            SyncResult::Installed(id)
        } else {
            SyncResult::None
        }
    };

    if is_enabled == enable {
        if enable {
            log::info!(target: "extensions", "{name} is installed");
        }
        return done(outcome());
    }

    if enable {
        log::info!(target: "extensions", "enabling {name}");
    } else {
        log::info!(target: "extensions", "disabling {name} (turned off in config)");
    }
    let handler = BrowserExtensionEnableCompletedHandler::create(Box::new(move |result| {
        if let Err(e) = result {
            log::warn!(target: "extensions", "could not change the extension's state: {e}");
        }
        done(outcome());
        Ok(())
    }));
    // SAFETY: as above.
    if let Err(e) = unsafe { ext.Enable(enable, &handler) } {
        log::warn!(target: "extensions", "could not change the extension's state: {e}");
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

/// ImprovedTube's manifest name is "'Improve YouTube!' 🎧 (for YouTube & Videos)".
#[cfg_attr(not(windows), allow(dead_code))]
fn is_improvedtube_name(name: &str) -> bool {
    name.contains("Improve YouTube")
}

/// `chrome-extension://<id>/<page>`, for the settings window.
pub fn page_url(id: &str, page: &str) -> String {
    format!("chrome-extension://{id}/{page}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn improvedtube_is_embedded() {
        let manifest = embedded::FILES
            .iter()
            .find(|(rel, _)| *rel == "improvedtube/manifest.json")
            .expect("extensions/improvedtube/manifest.json is embedded");
        let json: serde_json::Value = serde_json::from_slice(manifest.1).unwrap();
        assert_eq!(json["manifest_version"], 3);
        assert!(is_improvedtube_name(json["name"].as_str().unwrap()));
        assert!(
            embedded::FILES
                .iter()
                .any(|(rel, _)| *rel == format!("improvedtube/{IMPROVEDTUBE_SETTINGS_PAGE}"))
        );
    }

    #[test]
    fn unpack_writes_once_per_version() {
        let root = std::env::temp_dir().join(format!("streamforge_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let first = unpack(&root, IMPROVEDTUBE_DIR).unwrap();
        assert!(first.changed);
        let dir = first.dir;
        assert!(dir.join("manifest.json").is_file());
        assert!(dir.join("js&css/extension/core.js").is_file());

        // A stray file is kept while the stamp matches (no rewrite)...
        fs::write(dir.join("stray.txt"), "x").unwrap();
        assert!(!unpack(&root, IMPROVEDTUBE_DIR).unwrap().changed);
        assert!(dir.join("stray.txt").exists());
        // ...and cleared when the version changes.
        fs::write(dir.join(STAMP_FILE), "old").unwrap();
        assert!(unpack(&root, IMPROVEDTUBE_DIR).unwrap().changed);
        assert!(!dir.join("stray.txt").exists());

        assert!(unpack(&root, "missing").is_err());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn interrupted_unpack_is_redone_on_next_start() {
        // Arrange: an unpack that stopped before writing its stamp (the app
        // was closed or the disk filled), leaving a partial folder.
        let root = std::env::temp_dir().join(format!(
            "streamforge_test_interrupted_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let dir = root.join(IMPROVEDTUBE_DIR);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("manifest.json"), "{ truncated").unwrap();

        // Act
        let unpacked = unpack(&root, IMPROVEDTUBE_DIR).unwrap();

        // Assert: rewritten whole, and stamped so the next start skips it.
        assert!(unpacked.changed);
        let manifest = fs::read(dir.join("manifest.json")).unwrap();
        assert!(serde_json::from_slice::<serde_json::Value>(&manifest).is_ok());
        assert_eq!(
            fs::read_to_string(dir.join(STAMP_FILE)).unwrap(),
            embedded::STAMP
        );
        assert!(!unpack(&root, IMPROVEDTUBE_DIR).unwrap().changed);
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
