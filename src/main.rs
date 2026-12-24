//! # streamforge
//!
//! A desktop app for watching YouTube, Twitch, Kick, Rumble and Pluto TV, the
//! user's own Jellyfin server, and listening to Pandora, iHeartRadio and Seeburg 1000,
//! built on the architecture of `ai_youtube_music`:
//!
//! | Piece                                     | Module                         |
//! |-------------------------------------------|--------------------------------|
//! | Event loop state and event handling       | [`app`]                        |
//! | Site views kept playing across sites      | [`views`]                      |
//! | `tao` window + `wry` web view (WebView2)  | [`window`], `build_webview` below |
//! | Which sites exist and what differs        | [`platform`]                   |
//! | Page → Rust messages                      | [`bridge`] + `platform/*/bridge.js` |
//! | Rust → page player commands               | [`player`]                     |
//! | Settings file                             | [`config`]                     |
//! | Menu bar (switch site, extension settings)| [`menu_bar`]                   |
//! | Browser extensions (bundled; BetterTTV)   | [`extensions`], [`betterttv`]  |
//! | Twitch ad blocking (port of `vaft`)       | [`twitch_adblock`]             |
//! | Filter-list ad blocking, every site       | [`blocklist`]                  |
//! | Jellyfin servers and the app's own pages  | [`jellyfin`]                   |
//! | Settings window (one page per section)    | [`settings_page`]              |
//! | Your sites page (the user's own sites)    | [`site_editor`]                |
//! | Tray icon / shortcuts / single instance   | [`tray`], [`shortcuts`], [`instance`] |
//!
//! The app does not download or decode video itself. It hosts the real
//! website in a native web view and remote-controls the site's own player
//! through an injected script, which keeps it working with sign-in,
//! subscriptions, quality settings, captions and everything else the site
//! offers.
//!
//! Everything runs on **one main thread** driven by the `tao` event loop
//! below. Other threads and OS callbacks (tray, menu, hotkeys, web-view
//! IPC) never touch the window directly. They post a [`UserEvent`] to the
//! loop, and [`app::App`] handles it.

// In release builds, do not open a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod bridge;
mod instance;
mod logging;
#[cfg(target_os = "linux")]
mod media_keys;
mod menu_bar;
mod mini_player;
mod player;
mod shortcuts;
mod sleep_timer;
mod tray;
mod views;
mod window;

// The platform-independent core is the `streamforge` library (src/lib.rs).
// Importing its modules here makes them reachable as `crate::config` etc.
// from every module of the app, as if they were declared here.
use streamforge::blocklist;
use streamforge::{
    betterttv, config, extensions, http, jellyfin, page_theme, platform, random, settings_page,
    shortcut_editor, site_editor, sponsorblock, twitch_adblock, youtube_tweaks,
};

use app::App;
use config::Config;
use platform::Platform;
use std::sync::LazyLock;
use std::time::Duration;
use tao::event_loop::{EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::Window;
use tray_icon::TrayIconEvent;
use tray_icon::menu::MenuEvent;
use views::ViewId;
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

/// Command-line flag the app passes to itself when restarting (see
/// `app::restart`).
const RESTARTED_FLAG: &str = "--restarted";

/// Command-line flag: write the config in 1.x's layout beside config.json
/// (see [`write_v1_config`]) and exit.
const WRITE_V1_FLAG: &str = "--write-v1-config";

/// User-Agent used when `options.overrideUserAgent` is on. Makes Google
/// treat the window as normal desktop Chrome, which avoids "this browser may
/// not be secure" on sign-in.
///
/// A `LazyLock` is computed once, on first use (like a cached module-level
/// value in Python), so the runtime version is only looked up once.
static OVERRIDE_USER_AGENT: LazyLock<String> = LazyLock::new(|| {
    // WebView2 is Chromium, and its version starts with the Chromium major
    // version ("131.0.2903.70"). WebKitGTK's version means nothing to Google.
    #[cfg(windows)]
    let version = wry::webview_version()
        .map_err(|e| log::warn!(target: "webview", "cannot read the WebView2 version: {e}"))
        .ok();
    #[cfg(not(windows))]
    let version: Option<String> = None;
    chrome_user_agent(UA_PLATFORM, version.as_deref())
});

/// The operating-system part of a desktop Chrome User-Agent.
#[cfg(windows)]
const UA_PLATFORM: &str = "Windows NT 10.0; Win64; x64";
#[cfg(all(not(windows), target_arch = "aarch64"))]
const UA_PLATFORM: &str = "X11; Linux aarch64";
#[cfg(all(not(windows), not(target_arch = "aarch64")))]
const UA_PLATFORM: &str = "X11; Linux x86_64";

/// Chrome major version claimed when the runtime's version is unknown.
const FALLBACK_CHROME_MAJOR: &str = "130";

/// A desktop Chrome User-Agent, in Chrome's own reduced format (only the
/// major version is real: `Chrome/131.0.0.0`).
///
/// # Arguments
///
/// * `platform` - The OS part, e.g. [`UA_PLATFORM`].
/// * `webview_version` - The Chromium-based runtime's version, if known.
///
/// # Returns
///
/// The User-Agent string.
fn chrome_user_agent(platform: &str, webview_version: Option<&str>) -> String {
    let major = webview_version
        .and_then(|v| v.split('.').next())
        .filter(|major| !major.is_empty() && major.bytes().all(|b| b.is_ascii_digit()))
        .unwrap_or(FALLBACK_CHROME_MAJOR);
    format!(
        "Mozilla/5.0 ({platform}) AppleWebKit/537.36 (KHTML, like Gecko) \
         Chrome/{major}.0.0.0 Safari/537.36"
    )
}

/// Everything that can wake up the main event loop besides window events.
#[derive(Debug)]
enum UserEvent {
    /// Raw JSON message from a bridge.js, on a page owned by `platform`,
    /// in the site view `view`.
    Bridge {
        view: ViewId,
        platform: Platform,
        raw: String,
    },
    /// Tray icon clicked.
    TrayIcon(TrayIconEvent),
    /// Tray or menu-bar item chosen.
    Menu(MenuEvent),
    /// A shortcut or media key was pressed (or, on Linux, the desktop's
    /// media widget was used): run this action. See src/shortcuts.rs.
    Shortcut(shortcuts::Action),
    /// Another copy of the app was launched with these arguments.
    SecondInstance(Vec<String>),
    /// Navigate the web view (a link that asked for a new window).
    LoadUrl(String),
    /// The page title of a site view changed.
    TitleChanged(ViewId, String),
    /// WebView2 finished installing (or disabling) the bundled extensions;
    /// these are installed and enabled.
    ExtensionsReady(extensions::Installed),
    /// The BetterTTV download finished: the release tag of the copy on
    /// disk, or why there is none.
    BetterTtvReady(Result<String, String>),
    /// The SponsorBlock segments of a video arrived (Linux, where they go
    /// to a page script; see src/sponsorblock.rs).
    SponsorSegments {
        view: ViewId,
        video_id: String,
        segments: Vec<streamforge::sponsorblock::Segment>,
    },
    /// The Twitch ad blocker finished a request of a site view on a
    /// background thread.
    #[cfg(windows)]
    TwitchAdblock(ViewId, twitch_adblock::webview::Completion),
    /// The Twitch ad blocker finished a routed playlist request on a
    /// background thread (Linux, see src/twitch_adblock/route.rs).
    #[cfg(target_os = "linux")]
    TwitchRouted(twitch_adblock::webkit::Completion),
    /// The filter lists finished loading on their background thread (on
    /// Linux, also: WebKit finished compiling them).
    FilterListsReady,
    /// The Jellyfin connect page opened: find the first server that answers.
    JellyfinConnect {
        /// Reopen the last item instead of Jellyfin's start page.
        resume: bool,
    },
    /// The Jellyfin setup page saved a new server list (already checked).
    JellyfinServers(Vec<url::Url>),
    /// The Jellyfin servers were asked; `server` is the first that answered.
    JellyfinConnected {
        /// The address to use, or `None` when none answered.
        server: Option<url::Url>,
        /// As in [`UserEvent::JellyfinConnect`].
        resume: bool,
    },
    /// The Your sites page saved the user's sites (already checked).
    CustomSites(Vec<platform::CustomSite>),
    /// The Settings window changed these settings (already written into
    /// its own copy of the config; the app applies them).
    Settings(Vec<settings_page::Setting>),
    /// The Shortcuts page saved the keys (already checked): each listed
    /// action's name and key.
    ShortcutKeys(std::collections::BTreeMap<String, String>),
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // Before anything creates files in the data folder (the instance lock,
    // the log): carry the pre-rename folders over. Moving a folder is a
    // single rename, and does nothing once the new folder exists, so a
    // second launch running this too is harmless.
    let migrations = config::migrate_legacy_dirs();
    if args.iter().any(|a| a == WRITE_V1_FLAG) {
        write_v1_config();
        return;
    }
    let app_data = config::data_dir();

    // ---- 1. Single instance -------------------------------------------------
    // If another copy is running, it receives our args (e.g. a video URL)
    // and we exit right away.
    let restarted = args.iter().any(|a| a == RESTARTED_FLAG);
    let lock = match instance::acquire(&app_data, &args, restarted) {
        instance::Lock::Primary(primary) => Ok(primary),
        instance::Lock::Secondary => return,
        instance::Lock::Unlocked(err) => Err(err),
    };

    // Only the copy that keeps running logs, so a second launch never
    // rotates the log file the first one is writing to.
    logging::init(&app_data.join("logs"));
    log::info!(target: "app", "starting version {}", env!("CARGO_PKG_VERSION"));
    for migration in migrations {
        match migration {
            Ok(dir) => log::info!(target: "config", "moved old data to {}", dir.display()),
            Err(err) => log::warn!(target: "config", "could not move old data folder: {err}"),
        }
    }

    // `.map_err(...).ok()` turns the `Result` into an `Option`, logging the
    // error on the way (like `try/except` that logs and returns `None`).
    let instance = lock
        .map_err(|err| {
            log::warn!(target: "instance", "{err}; continuing without the single-instance lock");
        })
        .ok();

    // ---- 2. Window, web view and features ---------------------------------
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let mut app = match App::new(&event_loop, &args, &app_data, instance) {
        Ok(app) => app,
        Err(err) => fatal(&err),
    };

    // ---- 3. Main loop -------------------------------------------------------
    // `move` gives the closure ownership of `app`; the loop never returns.
    event_loop.run(move |event, target, control_flow| app.handle(event, target, control_flow));
}

/// Report an error the app cannot run without, then exit.
///
/// Release builds have no console, so the message goes to the log file and,
/// on Windows, to a message box the user actually sees.
///
/// # Arguments
///
/// * `err` - What failed, with its causes.
fn fatal(err: &anyhow::Error) -> ! {
    // `{:#}` prints the whole chain: "could not create the web view: <cause>".
    let message = format!("{err:#}");
    log::error!(target: "app", "cannot start: {message}");
    show_message_box(&message, true);
    std::process::exit(1);
}

/// `--write-v1-config`: write the config in 1.x's layout to config.v1.json
/// beside config.json, for going back to 1.x, and say where (or why not).
/// Run while the app is closed, so the copy has its last settings.
fn write_v1_config() {
    let path = Config::path();
    let (message, failed) = match Config::load_from(&path).write_v1_copy(&path) {
        Ok(copy) => (
            format!(
                "Wrote {}.\nTo go back to 1.x, install it and rename this file to config.json.",
                copy.display()
            ),
            false,
        ),
        Err(err) => (err.to_string(), true),
    };
    // Shown in the terminal it was run from, and (Windows) in a dialog, as
    // the release build has no console.
    if failed {
        eprintln!("{message}");
    } else {
        println!("{message}");
    }
    show_message_box(&message, failed);
}

/// Show `message` in a native dialog and wait for the user to close it.
///
/// # Arguments
///
/// * `message` - The text.
/// * `error` - Show it as an error (`true`) or for information.
#[cfg(windows)]
fn show_message_box(message: &str, error: bool) {
    use windows::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW,
    };
    use windows::core::HSTRING;
    let icon = if error {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    };
    // SAFETY: both `HSTRING`s are valid, NUL-terminated UTF-16 strings that
    // outlive the call, and a missing owner window (`None`) is allowed.
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            &HSTRING::from(window::APP_NAME),
            MB_OK | icon,
        );
    }
}

/// Other platforms: started from a terminal or a desktop launcher, the
/// message is in the log file (see src/logging.rs).
#[cfg(not(windows))]
fn show_message_box(_message: &str, _error: bool) {}

/// Forward the callbacks of tray-icon, muda and the
/// single-instance listener to the event loop, so all handling happens in
/// one place ([`App::handle`]). The shortcuts and media keys forward
/// their own (see src/shortcuts.rs and src/media_keys.rs).
fn forward_os_events(proxy: &EventLoopProxy<UserEvent>, instance: Option<instance::Primary>) {
    let p = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::TrayIcon(e));
    }));
    let p = proxy.clone();
    MenuEvent::set_event_handler(Some(move |e| {
        let _ = p.send_event(UserEvent::Menu(e));
    }));
    if let Some(primary) = instance {
        let p = proxy.clone();
        let listening = instance::listen(primary, move |args| {
            let _ = p.send_event(UserEvent::SecondInstance(args));
        });
        if let Err(err) = listening {
            log::warn!(target: "instance", "cannot listen for other copies: {err}");
        }
    }
}

/// What a new site web view needs to know.
struct SiteViewSpec<'a> {
    /// The main window, which hosts every site view.
    window: &'a Window,
    cfg: &'a Config,
    /// The page to open; `None` leaves the view blank until `load_url`.
    url: Option<&'a str>,
    proxy: &'a EventLoopProxy<UserEvent>,
    /// Sent along with the view's bridge messages and title changes.
    id: ViewId,
}

/// Create a site web view, retrying for a while if WebView2's data folder
/// is still locked.
///
/// WHY: WebView2 runs helper processes (`msedgewebview2.exe`) that keep the
/// data folder locked for a moment after the previous copy of the app exits.
/// Right after "Restart App", or after a crash, building the web view can
/// fail with `0x800700AA` ("The requested resource is in use"). Waiting a
/// few seconds lets those helpers finish shutting down.
///
/// # Arguments
///
/// * `spec` - The view to create.
/// * `web_context` - The shared browser profile.
///
/// # Errors
///
/// Returns wry's error from the last attempt if every attempt failed.
fn create_webview_with_retry(
    spec: &SiteViewSpec<'_>,
    web_context: &mut WebContext,
) -> wry::Result<WebView> {
    const ATTEMPTS: u32 = 20;
    const DELAY: Duration = Duration::from_millis(500);
    let mut attempt = 1;
    loop {
        match build_webview(spec, web_context) {
            Err(e) if attempt < ATTEMPTS => {
                log::warn!(
                    target: "webview", "creation failed (attempt {attempt}/{ATTEMPTS}): {e}; retrying"
                );
                attempt += 1;
                std::thread::sleep(DELAY);
            }
            result => return result,
        }
    }
}

/// Create a site web view inside the main window.
fn build_webview(spec: &SiteViewSpec<'_>, web_context: &mut WebContext) -> wry::Result<WebView> {
    let (view, proxy) = (spec.id, spec.proxy);
    let ipc_proxy = proxy.clone();
    let title_proxy = proxy.clone();

    let mut builder = with_shared_settings(
        WebViewBuilder::new_with_web_context(web_context),
        spec.cfg,
        proxy,
    );
    if let Some(url) = spec.url {
        builder = builder.with_url(url);
    }

    for script in platform::page_scripts(spec.cfg) {
        builder = builder.with_initialization_script(script);
    }

    builder = builder
        // Let a resumed video start without a click.
        .with_autoplay(true)
        // JS -> Rust messages. Only trusted from a platform's own pages,
        // not from sign-in pages, ads or other frames.
        .with_ipc_handler(move |req| {
            if let Some(platform) = bridge_sender(req.uri()) {
                let _ = ipc_proxy.send_event(UserEvent::Bridge {
                    view,
                    platform,
                    raw: req.into_body(),
                });
            }
        })
        // Keep the app on its sites; send every other link to the browser.
        .with_navigation_handler(|url| match route(&url) {
            Route::InApp => true,
            Route::External => {
                open_external(&url);
                false
            }
            Route::Block => false,
        })
        .with_document_title_changed_handler(move |title| {
            let _ = title_proxy.send_event(UserEvent::TitleChanged(view, title));
        });
    attach_site_view(with_app_pages(builder, proxy), spec.window)
}

/// Serve the app's own pages (Jellyfin's, the Settings window's) to the web view
/// `builder` describes. On Linux the scheme is served once for every view
/// instead ([`serve_app_scheme`]): WebKitGTK registers a scheme for the
/// whole browser profile, and wry refuses to register it a second time.
///
/// # Arguments
///
/// * `builder` - The web view being built.
/// * `proxy` - Where the pages' actions go.
#[cfg(not(target_os = "linux"))]
fn with_app_pages<'a>(
    builder: WebViewBuilder<'a>,
    proxy: &EventLoopProxy<UserEvent>,
) -> WebViewBuilder<'a> {
    let proxy = proxy.clone();
    builder.with_custom_protocol(jellyfin::SCHEME.to_owned(), move |_id, request| {
        app_page(&request.uri().to_string(), &proxy)
    })
}

/// Linux: the scheme is already served for the whole profile (see the
/// other platforms' version), so the builder is returned as it is.
#[cfg(target_os = "linux")]
fn with_app_pages<'a>(
    builder: WebViewBuilder<'a>,
    _proxy: &EventLoopProxy<UserEvent>,
) -> WebViewBuilder<'a> {
    builder
}

/// Add `script` to the scripts `webview` runs at the start of every page,
/// as `with_initialization_script` does when the view is built: for a
/// site the user added while the view was open. It runs from the next page
/// load on.
///
/// # Arguments
///
/// * `webview` - A site view.
/// * `script` - The script's source.
#[cfg(windows)]
fn add_page_script(webview: &WebView, script: &str) {
    use webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler;
    use windows::core::HSTRING;
    use wry::WebViewExtWindows;

    // WebView2 reports the script's id when done; the script stays for the
    // view's lifetime, so the id is not needed.
    let handler =
        AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|result, _id| result));
    // SAFETY: called on the UI thread with a live web view; the HSTRING
    // outlives the call, which copies it.
    let added = unsafe {
        webview
            .webview()
            .AddScriptToExecuteOnDocumentCreated(&HSTRING::from(script), &handler)
    };
    if let Err(e) = added {
        log::warn!(target: "webview", "could not add a page script: {e}");
    }
}

/// Linux version of the function above, through WebKitGTK's content
/// manager (top frame only, as wry adds its initialization scripts).
#[cfg(target_os = "linux")]
fn add_page_script(webview: &WebView, script: &str) {
    use webkit2gtk::{
        UserContentInjectedFrames, UserContentManagerExt, UserScript, UserScriptInjectionTime,
        WebViewExt,
    };
    use wry::WebViewExtUnix;

    let Some(manager) = webview.webview().user_content_manager() else {
        log::warn!(target: "webview", "a web view has no content manager");
        return;
    };
    let script = UserScript::new(
        script,
        UserContentInjectedFrames::TopFrame,
        UserScriptInjectionTime::Start,
        &[],
        &[],
    );
    manager.add_script(&script);
}

/// Other systems: the script arrives with the next view built.
#[cfg(not(any(windows, target_os = "linux")))]
fn add_page_script(_webview: &WebView, _script: &str) {}

/// Reload `webview`'s page when its web process dies (Linux): WebKitGTK
/// leaves a blank view behind otherwise, with nothing in the log. A page
/// that keeps dying is left blank after a few tries a minute
/// ([`streamforge::recovery::ReloadBudget`]).
///
/// # Arguments
///
/// * `webview` - A site view or a settings window's view.
#[cfg(target_os = "linux")]
fn add_crash_recovery(webview: &WebView) {
    use std::cell::Cell;
    use std::time::Instant;
    use streamforge::recovery::ReloadBudget;
    use webkit2gtk::{WebProcessTerminationReason as Reason, WebViewExt};
    use wry::WebViewExtUnix;

    // `Cell` lets the handler update the budget without `mut`.
    let budget = Cell::new(ReloadBudget::default());
    webview
        .webview()
        .connect_web_process_terminated(move |view, reason| {
            let page = view.uri().map(|uri| uri.to_string()).unwrap_or_default();
            let why = match reason {
                Reason::Crashed => "crashed",
                Reason::ExceededMemoryLimit => "ran out of memory",
                // The app's own doing, or a reason a newer WebKit added
                // (the enum is `#[non_exhaustive]`, so a catch-all is
                // required): leave it.
                _ => return,
            };
            let mut next = budget.get();
            let reload = next.try_reload(Instant::now());
            budget.set(next);
            if reload {
                log::warn!(target: "webview", "the page process {why} on {page}; reloading");
                view.reload();
            } else {
                log::error!(
                    target: "webview",
                    "the page process {why} on {page} again; not reloading it any more this minute"
                );
            }
        });
}

/// Ctrl+scroll, Ctrl+= / Ctrl+- and Ctrl+0 page zoom for a site view
/// (Linux), which wry offers only on Windows. The level moves between the
/// browser's steps ([`streamforge::zoom::step`]) and is read back when
/// the config is saved.
///
/// # Arguments
///
/// * `webview` - A site view.
#[cfg(target_os = "linux")]
fn add_zoom_controls(webview: &WebView) {
    use gtk::gdk::keys::constants as key;
    use gtk::gdk::{ModifierType, ScrollDirection};
    use gtk::glib::Propagation;
    use gtk::prelude::WidgetExt;
    use std::cell::Cell;
    use streamforge::zoom::step;
    use webkit2gtk::WebViewExt;
    use wry::WebViewExtUnix;

    let view = webview.webview();
    // Touchpads scroll in many small deltas: they add up to one step per
    // whole wheel notch. `Cell` lets the closure change it without `mut`.
    let scrolled = Cell::new(0.0_f64);
    view.connect_scroll_event(move |view, event| {
        if !event.state().contains(ModifierType::CONTROL_MASK) {
            return Propagation::Proceed;
        }
        let larger = match event.direction() {
            ScrollDirection::Up => Some(true),
            ScrollDirection::Down => Some(false),
            ScrollDirection::Smooth => {
                let total = scrolled.get() + event.delta().1;
                scrolled.set(if total.abs() < 1.0 { total } else { 0.0 });
                (total.abs() >= 1.0).then_some(total < 0.0)
            }
            // Sideways scrolling does not zoom.
            _ => None,
        };
        if let Some(larger) = larger {
            view.set_zoom_level(step(view.zoom_level(), larger));
        }
        Propagation::Stop
    });
    view.connect_key_press_event(|view, event| {
        if !event.state().contains(ModifierType::CONTROL_MASK) {
            return Propagation::Proceed;
        }
        let pressed = event.keyval();
        let zoom = if [key::equal, key::plus, key::KP_Add].contains(&pressed) {
            step(view.zoom_level(), true)
        } else if [key::minus, key::KP_Subtract].contains(&pressed) {
            step(view.zoom_level(), false)
        } else if [key::_0, key::KP_0].contains(&pressed) {
            1.0
        } else {
            return Propagation::Proceed;
        };
        view.set_zoom_level(zoom);
        Propagation::Stop
    });
}

/// Serve the app's URL scheme for every web view of `webview`'s browser
/// profile (Linux): the app's own pages, and the Twitch ad blocker's routed
/// playlists. Call once, right after the first view is built and before
/// the event loop runs, so its first page can already use it.
///
/// # Arguments
///
/// * `webview` - Any web view of the profile.
/// * `proxy` - Wakes the event loop for the pages' actions.
/// * `twitch` - Answers the routed playlists; `None` without the Twitch
///   ad blocker (its threads could not start).
#[cfg(target_os = "linux")]
fn serve_app_scheme(
    webview: &WebView,
    proxy: &EventLoopProxy<UserEvent>,
    twitch: Option<std::rc::Rc<twitch_adblock::webkit::Interceptor>>,
) {
    // Traits that add WebKitGTK's methods to its objects, and wry's
    // `webview()` accessor to its web view.
    use webkit2gtk::{SecurityManagerExt, URISchemeRequestExt, WebContextExt, WebViewExt};
    use wry::WebViewExtUnix;

    let Some(context) = webview.webview().context() else {
        log::error!(target: "webview", "no web context: the app's pages are unavailable");
        return;
    };
    if let Some(security) = context.security_manager() {
        // A secure context, as https pages are, and (for Twitch's video
        // worker) one that pages of other origins may fetch from, subject
        // to the CORS headers of each answer.
        security.register_uri_scheme_as_secure(jellyfin::SCHEME);
        security.register_uri_scheme_as_cors_enabled(jellyfin::SCHEME);
    }
    let proxy = proxy.clone();
    context.register_uri_scheme(jellyfin::SCHEME, move |request| {
        use std::borrow::Cow;
        use twitch_adblock::webkit::finish;

        let Some(url) = request.uri().and_then(|uri| url::Url::parse(&uri).ok()) else {
            return finish(request, 400, &[], Cow::Borrowed(b""));
        };
        if twitch_adblock::route::is_routed(&url) {
            match &twitch {
                Some(twitch) => twitch.handle(request, &url),
                None => finish(request, 502, &[], Cow::Borrowed(b"")),
            }
            return;
        }
        // `into_parts` splits the response, so the body moves on uncopied.
        let (page, body) = app_page(url.as_str(), &proxy).into_parts();
        let headers: Vec<(&str, &str)> = page
            .headers
            .iter()
            .filter_map(|(name, value)| Some((name.as_str(), value.to_str().ok()?)))
            .collect();
        finish(request, page.status.as_u16(), &headers, body);
    });
}

/// Create the site web view `builder` describes, filling `window`.
///
/// Several site views share the main window (see src/views.rs), so on
/// Windows each is a child view the app places itself ([`place_view`]):
/// wry's full-window views would each take over the window's resizing.
///
/// # Errors
///
/// Returns wry's error if the web view cannot be created.
#[cfg(not(target_os = "linux"))]
fn attach_site_view(builder: WebViewBuilder<'_>, window: &Window) -> wry::Result<WebView> {
    builder
        .with_bounds(window_bounds(window.inner_size()))
        .build_as_child(window)
}

/// Create the site web view `builder` describes, in the window's
/// [`site_panes`]. GTK lays out the views itself: a hidden one gives its
/// space to the other, and two shown ones share the width (side by side).
///
/// # Errors
///
/// Returns wry's error if the web view cannot be created.
#[cfg(target_os = "linux")]
fn attach_site_view(builder: WebViewBuilder<'_>, window: &Window) -> wry::Result<WebView> {
    use gtk::prelude::{ContainerExt, PanedExt};
    use wry::WebViewBuilderExtUnix;
    let panes = site_panes(window);
    let webview = builder.build_gtk(&panes)?;
    // Both sides grow with the window, keeping the split's ratio (by
    // default only the right one would).
    for child in panes.children() {
        panes.set_child_resize(&child, true);
    }
    Ok(webview)
}

/// The two-pane box with a draggable divider that the site views go in
/// (Linux), made inside the window's box the first time. It holds at most
/// two views, which is all the app keeps (see src/views.rs).
#[cfg(target_os = "linux")]
fn site_panes(window: &Window) -> gtk::Paned {
    use gtk::prelude::{BoxExt, Cast, ContainerExt, PanedExt, WidgetExt};
    use tao::platform::unix::WindowExtUnix;
    let vbox = window
        .default_vbox()
        .expect("tao windows are created with their default GTK box");
    // `downcast` is a checked cast, like `isinstance` followed by a cast.
    if let Some(paned) = vbox
        .children()
        .into_iter()
        .find_map(|child| child.downcast::<gtk::Paned>().ok())
    {
        return paned;
    }
    let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
    // The default handle is a hairline, hard to catch with the mouse.
    paned.set_wide_handle(true);
    // Keep the divider in the range Windows keeps it in (src/split.rs):
    // GTK lets a web view shrink to almost nothing. Setting the position
    // notifies again, but then nothing changes, so this does not loop.
    paned.connect_position_notify(|paned| {
        let Some(width) = laid_out_width(paned) else {
            return;
        };
        let ratio = streamforge::split::clamp_ratio(f64::from(paned.position()) / width);
        // `as` from a float saturates; the value is within the width here.
        let position = (width * ratio).round() as i32;
        if position != paned.position() {
            paned.set_position(position);
        }
    });
    vbox.pack_start(&paned, true, true, 0);
    paned.show();
    paned
}

/// Put the divider between the site views at `ratio` of the window's
/// width (Linux).
///
/// # Arguments
///
/// * `window` - The main window.
/// * `ratio` - The left view's share of the width.
#[cfg(target_os = "linux")]
fn set_split_ratio(window: &Window, ratio: f64) {
    use gtk::prelude::PanedExt;
    // GTK counts in logical pixels. The window's size, as the box may not
    // be laid out yet right after startup.
    let width = window
        .inner_size()
        .to_logical::<f64>(window.scale_factor())
        .width;
    // `as` from a float saturates; a window is far narrower than i32::MAX.
    site_panes(window).set_position((width * ratio).round() as i32);
}

/// Swap the two site views in the window's [`site_panes`] (Linux), so
/// each shows on the other side. The views are only moved between the two
/// slots: their pages keep running.
///
/// # Arguments
///
/// * `window` - The main window.
#[cfg(target_os = "linux")]
fn swap_site_panes(window: &Window) {
    use gtk::prelude::{ContainerExt, PanedExt};
    let panes = site_panes(window);
    // `child1` and `child2` hand back references that keep the views
    // alive while they are out of the box.
    let (Some(left), Some(right)) = (panes.child1(), panes.child2()) else {
        return;
    };
    panes.remove(&left);
    panes.remove(&right);
    // Both sides grow with the window, as in `attach_site_view`.
    panes.pack1(&right, true, true);
    panes.pack2(&left, true, true);
}

/// The divider's place as a share of the width (Linux), or `None` before
/// the views are laid out.
#[cfg(target_os = "linux")]
fn split_ratio(window: &Window) -> Option<f64> {
    use gtk::prelude::PanedExt;
    let panes = site_panes(window);
    laid_out_width(&panes).map(|width| f64::from(panes.position()) / width)
}

/// The site panes' width in logical pixels, or `None` before GTK has laid
/// them out (it reports a placeholder 1 x 1 size until then).
#[cfg(target_os = "linux")]
fn laid_out_width(panes: &gtk::Paned) -> Option<f64> {
    use gtk::prelude::WidgetExt;
    let width = panes.allocated_width();
    (width > 1).then(|| f64::from(width))
}

/// The bounds that make a child view fill a window client area of `size`.
#[cfg(not(target_os = "linux"))]
fn window_bounds(size: tao::dpi::PhysicalSize<u32>) -> wry::Rect {
    pane_bounds(0, size.width, size.height)
}

/// The bounds of a child view `width` wide at `x`, the full `height`
/// tall (physical pixels).
#[cfg(not(target_os = "linux"))]
fn pane_bounds(x: u32, width: u32, height: u32) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::PhysicalPosition::new(x, 0).into(),
        size: wry::dpi::PhysicalSize::new(width, height).into(),
    }
}

/// Place a site view `width` wide at `x`, the full `height` of the
/// window's client area (physical pixels). (Not on Linux, where GTK lays
/// out the views by itself.) A minimized window reports zero, which is
/// skipped so the page keeps its layout.
///
/// # Arguments
///
/// * `webview` - A site view.
/// * `x` - Its left edge.
/// * `width` - Its width.
/// * `height` - The client area's height.
#[cfg(not(target_os = "linux"))]
fn place_view(webview: &WebView, x: u32, width: u32, height: u32) {
    if width > 0
        && height > 0
        && let Err(e) = webview.set_bounds(pane_bounds(x, width, height))
    {
        log::warn!(target: "webview", "could not resize: {e}");
    }
}

/// Create the web view `builder` describes, filling `window`.
///
/// On Linux it goes into the GTK box tao gives every window, which works on
/// both X11 and Wayland; wry's plain `build` supports only X11 there.
///
/// # Errors
///
/// Returns wry's error if the web view cannot be created.
#[cfg(target_os = "linux")]
fn attach<'a>(builder: WebViewBuilder<'a>, window: &'a Window) -> wry::Result<WebView> {
    // Traits that add the GTK-specific methods (`default_vbox`, `build_gtk`)
    // to tao's window and wry's builder; Rust only allows calling a trait's
    // methods once the trait is imported.
    use tao::platform::unix::WindowExtUnix;
    use wry::WebViewBuilderExtUnix;
    let vbox = window
        .default_vbox()
        .expect("tao windows are created with their default GTK box");
    builder.build_gtk(vbox)
}

/// Create the web view `builder` describes, filling `window`.
///
/// # Errors
///
/// Returns wry's error if the web view cannot be created.
#[cfg(not(target_os = "linux"))]
fn attach(builder: WebViewBuilder<'_>, window: &Window) -> wry::Result<WebView> {
    builder.build(window)
}

/// Settings every web view of the app shares. The browser switches and the
/// extensions flag are *environment* options: WebView2 refuses a second web
/// view on the same data folder whose options differ, so the main view and
/// the settings window must get exactly the same ones.
fn with_shared_settings<'a>(
    mut builder: WebViewBuilder<'a>,
    cfg: &Config,
    proxy: &EventLoopProxy<UserEvent>,
) -> WebViewBuilder<'a> {
    let new_window_proxy = proxy.clone();
    builder = builder
        // Dark, like both sites' players, so there is no white flash.
        .with_background_color((15, 15, 15, 255))
        // Right-click > Inspect only in debug builds.
        .with_devtools(cfg!(debug_assertions))
        // Ctrl+scroll, Ctrl+= / Ctrl+- / Ctrl+0 and pinch-to-zoom.
        .with_hotkeys_zoom(true)
        // `target="_blank"` links and `window.open`: never open another
        // window. Our own sites load in the main one, others in the browser.
        .with_new_window_req_handler(move |url, _features| {
            match route(&url) {
                Route::InApp => {
                    let _ = new_window_proxy.send_event(UserEvent::LoadUrl(url));
                }
                Route::External => open_external(&url),
                Route::Block => {}
            }
            NewWindowResponse::Deny
        });

    if cfg.options().override_user_agent {
        builder = builder.with_user_agent(OVERRIDE_USER_AGENT.as_str());
    }

    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        // Always on, even with every extension off, so the environment
        // options never change between runs or between web views.
        builder = builder.with_browser_extensions_enabled(true);
        if let Some(args) = browser_args(cfg) {
            builder = builder.with_additional_browser_args(args);
        }
    }
    builder
}

/// What a settings window shows: a bundled extension's settings page, or
/// the app's own Settings pages.
#[derive(Debug, Clone, PartialEq)]
struct SettingsWindow {
    /// The title bar text.
    title: String,
    /// The page it opens at.
    url: String,
    /// Pages whose URL starts with this stay in the window (the page's
    /// own links and forms).
    own_prefix: String,
    /// The window's inner size, in logical pixels.
    width: f64,
    height: f64,
    /// Whether the user may resize the window.
    resizable: bool,
}

impl SettingsWindow {
    /// A bundled extension's settings page.
    ///
    /// # Arguments
    ///
    /// * `ext` - Whose settings.
    /// * `extension_id` - The id WebView2 gave the extension.
    fn extension(ext: extensions::Bundled, extension_id: &str) -> Self {
        let page = ext.settings_page();
        Self {
            title: format!("{} settings", ext.display_name()),
            url: extensions::page_url(extension_id, page.path),
            own_prefix: extensions::page_url(extension_id, ""),
            width: page.width,
            height: page.height,
            resizable: page.resizable,
        }
    }

    /// The Settings window (src/settings_page), whose list of sections
    /// also leads to the Your sites and Shortcuts pages: every app page
    /// stays in it.
    fn app_settings() -> Self {
        Self {
            title: "Settings".to_owned(),
            url: settings_page::PAGE_URL.to_owned(),
            own_prefix: jellyfin::PAGES_ORIGIN.to_owned(),
            width: 820.0,
            height: 780.0,
            resizable: true,
        }
    }
}

/// Open a settings page in a window of its own. Same profile as the main
/// view, so an extension's settings reach the YouTube page right away
/// through `chrome.storage`.
///
/// # Arguments
///
/// * `target` - Creates the window.
/// * `page` - What the window shows.
/// * `cfg` - The shared web view settings.
/// * `proxy` - Where links and the app pages' actions go.
/// * `web_context` - The main view's profile.
///
/// # Returns
///
/// The window and its web view, or `None` if either could not be created
/// (logged).
fn open_settings(
    target: &EventLoopWindowTarget<UserEvent>,
    page: &SettingsWindow,
    cfg: &Config,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
) -> Option<(Window, WebView)> {
    let SettingsWindow {
        title,
        url,
        own_prefix,
        ..
    } = page;
    let settings_window =
        window::create_secondary(target, title, page.width, page.height, page.resizable)?;
    let own_prefix = own_prefix.clone();
    let nav_proxy = proxy.clone();
    let builder = with_app_pages(
        with_shared_settings(
            WebViewBuilder::new_with_web_context(web_context),
            cfg,
            proxy,
        ),
        proxy,
    )
    .with_url(url)
    // Its own pages stay here; a YouTube link opens in the main window,
    // anything else in the browser.
    .with_navigation_handler(move |url| {
        if url.starts_with(&own_prefix) {
            return true;
        }
        match route(&url) {
            Route::InApp => {
                let _ = nav_proxy.send_event(UserEvent::LoadUrl(url));
            }
            Route::External => open_external(&url),
            Route::Block => {}
        }
        false
    });
    match attach(builder, &settings_window) {
        Ok(view) => {
            #[cfg(target_os = "linux")]
            {
                add_zoom_controls(&view);
                add_crash_recovery(&view);
            }
            settings_window.set_visible(true);
            Some((settings_window, view))
        }
        Err(e) => {
            log::warn!(target: "window", "could not open {title:?}: {e}");
            None
        }
    }
}

/// Extra Chromium switches for WebView2 (Windows only). Setting any
/// additional args replaces wry's defaults, so those are repeated here.
#[cfg(windows)]
fn browser_args(cfg: &Config) -> Option<String> {
    let mut extra = Vec::new();
    if cfg.options().disable_hardware_acceleration {
        extra.push("--disable-gpu".to_owned());
    }
    let proxy = cfg.options().proxy.trim();
    if !proxy.is_empty() {
        // Refuse values with whitespace or quotes: they could sneak extra
        // switches into the browser command line.
        if proxy.chars().any(|c| c.is_whitespace() || c == '"') {
            log::warn!(target: "config", "ignoring invalid options.proxy value");
        } else {
            extra.push(format!("--proxy-server={proxy}"));
        }
    }
    if extra.is_empty() {
        return None;
    }
    // wry's own default switches (see wry's WebViewBuilderExtWindows docs).
    let mut args =
        vec!["--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".to_owned()];
    args.extend(extra);
    Some(args.join(" "))
}

/// The platform whose page sent a bridge message, judged by the host of
/// the page that sent it. Messages from any other page (sign-in pages, ads,
/// a frame embedded from another site) give `None` and are dropped.
///
/// # Arguments
///
/// * `sender` - The URL of the page that posted the message.
///
/// # Returns
///
/// The trusted platform, or `None`.
fn bridge_sender(sender: &wry::http::Uri) -> Option<Platform> {
    sender.host().and_then(platform::owner_of)
}

/// Answer a request for one of the app's own pages, and start whatever the
/// page asks for (connecting to Jellyfin, saving its servers or the user's
/// sites, restarting).
///
/// Runs inside the web view's request callback, so the work itself is only
/// posted to the event loop.
///
/// # Arguments
///
/// * `uri` - The requested URL, `streamforge://localhost/...`.
/// * `proxy` - Where to post the follow-up event.
///
/// # Returns
///
/// The HTTP response for the web view.
fn app_page(
    uri: &str,
    proxy: &EventLoopProxy<UserEvent>,
) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    let url = url::Url::parse(uri).ok();
    // `map_or` gives "" for an unparsable URL, which no page answers.
    let path = url.as_ref().map_or("", url::Url::path);
    if path.starts_with(betterttv::URL_PATH) {
        return betterttv_file(path);
    }
    // Only the Shortcuts and Settings pages have a script: allowed by a
    // value made for this response alone, which a page could not guess.
    let nonce = (shortcut_editor::is_page(path) || settings_page::is_page(path))
        .then(|| random::alphanumeric(32));
    let (status, html) = if let Some(nonce) = &nonce {
        if settings_page::is_page(path) {
            settings_page_page(uri, nonce, proxy)
        } else {
            shortcut_editor_page(uri, nonce, proxy)
        }
    } else if site_editor::is_page(path) {
        site_editor_page(uri, proxy)
    } else {
        jellyfin_page(uri, proxy)
    };
    let script_src = nonce
        .map(|nonce| format!("; script-src 'nonce-{nonce}'"))
        .unwrap_or_default();
    wry::http::Response::builder()
        .status(status)
        .header("Content-Type", "text/html; charset=utf-8")
        // No scripts but the Shortcuts and Settings pages' own, and the
        // forms may only send to the app itself.
        .header(
            "Content-Security-Policy",
            format!(
                "default-src 'none'; style-src 'unsafe-inline'; form-action {}{script_src}",
                jellyfin::PAGES_ORIGIN
            ),
        )
        .body(std::borrow::Cow::Owned(html.into_bytes()))
        .unwrap_or_else(|_| empty_response())
}

/// Answer a request for one of the Jellyfin pages (see [`app_page`]).
///
/// # Returns
///
/// The HTTP status and the page.
fn jellyfin_page(uri: &str, proxy: &EventLoopProxy<UserEvent>) -> (u16, String) {
    match jellyfin::page(uri) {
        jellyfin::PageAction::Show(html) => (200, html),
        jellyfin::PageAction::Connect { html, resume } => {
            let _ = proxy.send_event(UserEvent::JellyfinConnect { resume });
            (200, html)
        }
        jellyfin::PageAction::Save { html, servers } => {
            let _ = proxy.send_event(UserEvent::JellyfinServers(servers));
            (200, html)
        }
        jellyfin::PageAction::Forbidden => (403, "Forbidden".to_owned()),
        jellyfin::PageAction::NotFound => (404, "Not found".to_owned()),
    }
}

/// Answer a request for one of the Your sites pages (see [`app_page`]).
///
/// # Returns
///
/// The HTTP status and the page.
fn site_editor_page(uri: &str, proxy: &EventLoopProxy<UserEvent>) -> (u16, String) {
    match site_editor::page(uri) {
        site_editor::PageAction::Show(html) => (200, html),
        site_editor::PageAction::Save { html, sites } => {
            let _ = proxy.send_event(UserEvent::CustomSites(sites));
            (200, html)
        }
        site_editor::PageAction::Forbidden => (403, "Forbidden".to_owned()),
        site_editor::PageAction::NotFound => (404, "Not found".to_owned()),
    }
}

/// Answer a request for one of the Shortcuts pages (see [`app_page`]).
///
/// # Returns
///
/// The HTTP status and the page.
fn shortcut_editor_page(
    uri: &str,
    nonce: &str,
    proxy: &EventLoopProxy<UserEvent>,
) -> (u16, String) {
    match shortcut_editor::page(uri, nonce) {
        shortcut_editor::PageAction::Show(html) => (200, html),
        shortcut_editor::PageAction::Save { html, keys } => {
            let _ = proxy.send_event(UserEvent::ShortcutKeys(keys));
            (200, html)
        }
        shortcut_editor::PageAction::Forbidden => (403, "Forbidden".to_owned()),
        shortcut_editor::PageAction::NotFound => (404, "Not found".to_owned()),
    }
}

/// Answer a request for one of the Settings pages (see [`app_page`]).
///
/// # Returns
///
/// The HTTP status and the page.
fn settings_page_page(uri: &str, nonce: &str, proxy: &EventLoopProxy<UserEvent>) -> (u16, String) {
    match settings_page::page(uri, nonce) {
        settings_page::PageAction::Show(html) => (200, html),
        settings_page::PageAction::Apply { html, changes } => {
            if !changes.is_empty() {
                let _ = proxy.send_event(UserEvent::Settings(changes));
            }
            (200, html)
        }
        settings_page::PageAction::Forbidden => (403, "Forbidden".to_owned()),
        settings_page::PageAction::NotFound => (404, "Not found".to_owned()),
    }
}

/// BetterTTV's downloaded copy, kept in the app's data folder.
static BETTERTTV_DIR: LazyLock<std::path::PathBuf> =
    LazyLock::new(|| betterttv::install_dir(&config::data_dir()));

/// Answer a request for one of BetterTTV's files (see src/betterttv.rs).
///
/// # Arguments
///
/// * `path` - The URL's path, starting with [`betterttv::URL_PATH`].
///
/// # Returns
///
/// The file, or a 404 when it is not one of BetterTTV's.
fn betterttv_file(path: &str) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    let Some(file) = betterttv::serve(&BETTERTTV_DIR, path) else {
        return wry::http::Response::builder()
            .status(404)
            .body(std::borrow::Cow::Borrowed(b"Not found".as_slice()))
            .unwrap_or_else(|_| empty_response());
    };
    wry::http::Response::builder()
        .header("Content-Type", file.content_type)
        // Twitch's page loads the script, and its CSS the fonts, from
        // another origin; fonts need CORS to be used.
        .header("Access-Control-Allow-Origin", "*")
        .body(std::borrow::Cow::Owned(file.body))
        .unwrap_or_else(|_| empty_response())
}

/// An empty answer, for a response that could not be built. Only reachable
/// with an invalid header value, which the constant ones used are not.
fn empty_response() -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
    wry::http::Response::new(std::borrow::Cow::Borrowed(b"".as_slice()))
}

/// Where a link should open.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    /// One of our platforms (or its sign-in pages): show it in the app.
    InApp,
    /// Some other web page or a mail link: hand it to the OS.
    External,
    /// Anything else (`javascript:`, `file:`, unknown schemes): ignore.
    Block,
}

fn route(raw: &str) -> Route {
    // The app's own pages; on Linux they are not even http(s).
    if raw.starts_with(jellyfin::PAGES_ORIGIN) {
        return Route::InApp;
    }
    let Ok(url) = url::Url::parse(raw) else {
        return Route::Block;
    };
    match url.scheme() {
        "http" | "https" => match url.host_str() {
            Some(host) if platform::allowing(host).is_some() => Route::InApp,
            Some(_) => Route::External,
            None => Route::Block,
        },
        // about:blank is used internally by the sites.
        "about" => Route::InApp,
        "mailto" => Route::External,
        _ => Route::Block,
    }
}

/// The site a link opens in the app, which decides the site view it goes
/// to (see src/views.rs).
///
/// # Arguments
///
/// * `raw` - The link.
///
/// # Returns
///
/// Jellyfin for the app's own pages, otherwise the site whose pages may
/// show the link's host; `None` for anything else.
fn platform_for_url(raw: &str) -> Option<Platform> {
    if raw.starts_with(jellyfin::PAGES_ORIGIN) {
        return Some(Platform::Jellyfin);
    }
    url::Url::parse(raw)
        .ok()?
        .host_str()
        .and_then(platform::allowing)
}

/// Open a link in the default browser / mail app.
fn open_external(url: &str) {
    if let Err(e) = open::that_detached(url) {
        log::warn!(target: "links", "could not open {url}: {e}");
    }
}

/// The first command-line argument that is a link the app can show, e.g.
/// `streamforge.exe https://youtu.be/dQw4w9WgXcQ`.
fn url_from_args(args: &[String]) -> Option<String> {
    args.iter()
        .skip(1)
        .find(|a| route(a) == Route::InApp && !a.starts_with("about:"))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_links() {
        assert_eq!(route("https://www.youtube.com/watch?v=abc"), Route::InApp);
        assert_eq!(
            route("https://accounts.google.com/ServiceLogin"),
            Route::InApp
        );
        assert_eq!(route("https://github.com/"), Route::External);
        assert_eq!(route("mailto:someone@example.com"), Route::External);
        assert_eq!(route("javascript:alert(1)"), Route::Block);
        assert_eq!(route("file:///C:/Windows/win.ini"), Route::Block);
        assert_eq!(route("not a url"), Route::Block);
        assert_eq!(route(jellyfin::SETUP_URL), Route::InApp);
    }

    #[test]
    fn bridge_messages_are_trusted_only_from_platform_pages() {
        let sender = |url: &'static str| bridge_sender(&wry::http::Uri::from_static(url));

        assert_eq!(
            sender("https://www.youtube.com/watch?v=abc"),
            Some(Platform::Youtube)
        );
        assert_eq!(
            sender("https://www.twitch.tv/somechannel"),
            Some(Platform::Twitch)
        );
        // Frames and pages from other hosts, including look-alikes.
        assert_eq!(
            sender("https://googleads.g.doubleclick.net/pagead/ads"),
            None
        );
        assert_eq!(sender("https://accounts.google.com/ServiceLogin"), None);
        assert_eq!(sender("https://www.youtube.com.evil.example/"), None);
        assert_eq!(sender("https://evil-youtube.com/"), None);
        assert_eq!(sender("https://twitch.tv.evil.example/"), None);
    }

    #[test]
    fn user_agent_follows_the_runtime_version() {
        assert_eq!(
            chrome_user_agent("Windows NT 10.0; Win64; x64", Some("131.0.2903.70")),
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
             (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
        );
        let fallback = format!("Chrome/{FALLBACK_CHROME_MAJOR}.0.0.0 ");
        assert!(chrome_user_agent(UA_PLATFORM, None).contains(&fallback));
        assert!(chrome_user_agent(UA_PLATFORM, Some("garbage")).contains(&fallback));
        assert!(chrome_user_agent(UA_PLATFORM, Some("")).contains(&fallback));
    }

    #[test]
    fn links_name_their_site() {
        assert_eq!(
            platform_for_url("https://youtu.be/abc"),
            Some(Platform::Youtube)
        );
        assert_eq!(
            platform_for_url("https://www.twitch.tv/somechannel"),
            Some(Platform::Twitch)
        );
        assert_eq!(
            platform_for_url(jellyfin::SETUP_URL),
            Some(Platform::Jellyfin)
        );
        assert_eq!(platform_for_url("https://github.com/"), None);
        assert_eq!(platform_for_url("about:blank"), None);
    }

    #[test]
    fn url_from_command_line() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            url_from_args(&args(&["app.exe", "--restarted", "https://youtu.be/abc"])),
            Some("https://youtu.be/abc".into())
        );
        assert_eq!(
            url_from_args(&args(&["app.exe", "https://evil.example/"])),
            None
        );
        assert_eq!(url_from_args(&args(&["app.exe", "about:blank"])), None);
        assert_eq!(url_from_args(&args(&["https://www.youtube.com/"])), None); // argv[0] is skipped
    }
}
