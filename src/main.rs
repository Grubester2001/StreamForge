//! # duostream
//!
//! A desktop app for watching YouTube videos and Twitch live streams,
//! built on the architecture of `ai_youtube_music`:
//!
//! | Piece                                     | Module                         |
//! |-------------------------------------------|--------------------------------|
//! | `tao` window + `wry` web view (WebView2)  | [`window`], `build_webview` below |
//! | Which sites exist and what differs        | [`platform`]                   |
//! | Page → Rust messages                      | [`bridge`] + `platform/*/bridge.js` |
//! | Rust → page player commands               | [`player`]                     |
//! | Settings file                             | [`config`]                     |
//! | Menu bar (switch site, extension settings)| [`menu_bar`]                   |
//! | Bundled browser extensions (ImprovedTube) | [`extensions`]                 |
//! | Twitch ad blocking (port of `vaft`)       | [`twitch_adblock`]             |
//! | Tray icon / media keys / single instance  | [`tray`], [`media_keys`], [`instance`] |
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
//! loop, which handles it here.

// In release builds, do not open a console window next to the app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod config;
mod extensions;
mod instance;
mod logging;
mod media_keys;
mod menu_bar;
mod platform;
mod player;
mod tray;
mod twitch_adblock;
mod window;

use bridge::{BridgeMessage, MediaInfo};
use config::Config;
use global_hotkey::GlobalHotKeyEvent;
use media_keys::MediaKeys;
use menu_bar::{MenuBar, MenuBarAction};
use platform::Platform;
use player::PlayerCommand;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Fullscreen, Window};
use tray::{Tray, TrayAction};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use wry::{NewWindowResponse, WebContext, WebView, WebViewBuilder};

/// Command-line flag the app passes to itself when restarting (see [`restart`]).
const RESTARTED_FLAG: &str = "--restarted";

/// User-Agent used when `options.overrideUserAgent` is on. Makes Google
/// treat the window as normal desktop Chrome, which avoids "this browser may
/// not be secure" on sign-in.
const OVERRIDE_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.6723.152 Safari/537.36";

/// The first page waits this long at most for the bundled extensions to be
/// installed (so their scripts run on it) before loading anyway.
const EXTENSION_WAIT: Duration = Duration::from_secs(5);

/// Everything that can wake up the main event loop besides window events.
#[derive(Debug)]
enum UserEvent {
    /// Raw JSON message from a bridge.js, on a page owned by `platform`.
    Bridge { platform: Platform, raw: String },
    /// Tray icon clicked.
    TrayIcon(TrayIconEvent),
    /// Tray or menu-bar item chosen.
    Menu(MenuEvent),
    /// A global media key was pressed.
    HotKey(GlobalHotKeyEvent),
    /// Another copy of the app was launched with these arguments.
    SecondInstance(Vec<String>),
    /// Navigate the web view (a link that asked for a new window).
    LoadUrl(String),
    /// The page title changed.
    TitleChanged(String),
    /// WebView2 finished installing (or removing) the bundled extensions.
    ExtensionsReady(extensions::SyncResult),
    /// The Twitch ad blocker finished a request on a background thread.
    #[cfg(windows)]
    TwitchAdblock(twitch_adblock::webview::Completion),
}

/// What is playing, as last reported by the page.
struct NowPlaying {
    platform: Platform,
    media: Option<MediaInfo>,
    paused: bool,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // ---- 1. Single instance -------------------------------------------------
    // If another copy is running, it receives our args (e.g. a video URL)
    // and we exit right away.
    let restarted = args.iter().any(|a| a == RESTARTED_FLAG);
    let lock = match instance::acquire(&args, restarted) {
        instance::Lock::Primary(listener) => Ok(listener),
        instance::Lock::Secondary => return,
        instance::Lock::Unlocked(err) => Err(err),
    };

    // Before the log file opens: carry the pre-rename folders over.
    let migrations = config::migrate_legacy_dirs();

    // Only the copy that keeps running logs, so a second launch never
    // rotates the log file the first one is writing to.
    let app_data = config::data_dir();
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
    let instance_listener = lock
        .map_err(|err| {
            log::warn!(
                target: "instance",
                "port {} busy and unreachable ({err}); continuing without lock",
                instance::INSTANCE_PORT
            );
        })
        .ok();

    let mut cfg = Config::load();

    // ---- 2. Event loop + routing of OS callbacks into it ---------------------
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    // tray-icon / muda / global-hotkey invoke these from OS callbacks; we just
    // forward each one to the event loop so all handling happens in one place.
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(UserEvent::TrayIcon(e));
        }));
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(UserEvent::Menu(e));
        }));
        let p = proxy.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(UserEvent::HotKey(e));
        }));
        if let Some(listener) = instance_listener {
            let p = proxy.clone();
            instance::listen(listener, move |args| {
                let _ = p.send_event(UserEvent::SecondInstance(args));
            });
        }
    }

    // ---- 3. Window + web view -------------------------------------------------
    let window = window::create(&event_loop, &cfg);
    // Before the web view, so the view is laid out below the bar.
    let menu_bar = MenuBar::new(
        &window,
        cfg.youtube.improved_tube,
        cfg.twitch.adblock.enabled,
    );

    // A URL on the command line (e.g. from a shortcut) wins over the config.
    let start_url = url_from_args(&args).unwrap_or_else(|| cfg.start_url());

    // ImprovedTube: unpack the embedded copy (only rewritten when it changed).
    let improvedtube = if cfg.youtube.improved_tube {
        extensions::unpack(&app_data.join("extensions"), extensions::IMPROVEDTUBE_DIR)
            .map_err(|e| log::warn!(target: "extensions", "could not unpack ImprovedTube: {e}"))
            .ok()
    } else {
        None
    };

    // WebView2 keeps cookies (your sign-ins), cache, installed extensions,
    // etc. in this folder.
    let mut web_context = WebContext::new(Some(app_data.join("webview")));
    // With an extension to install, the first page waits for it (see
    // `pending_start` below), so its content scripts run on that page too.
    let defer_start = improvedtube.is_some();
    let first_url = (!defer_start).then_some(start_url.as_str());
    let webview = create_webview_with_retry(&window, &cfg, first_url, &proxy, &mut web_context);
    restore_zoom(&webview, &cfg);

    // Twitch ad blocking: the engine decides, the interceptor feeds it
    // Twitch's video requests and answers them. Without the engine (its
    // threads could not start) Twitch simply plays with ads.
    let twitch_adblock = twitch_adblock::Engine::new(cfg.twitch.adblock.clone())
        .map(Arc::new)
        .map_err(|e| log::error!(target: "twitch-adblock", "could not start: {e}"))
        .ok();
    #[cfg(windows)]
    let twitch_interceptor = twitch_adblock.as_ref().and_then(|engine| {
        let p = proxy.clone();
        twitch_adblock::webview::Interceptor::install(&webview, Arc::clone(engine), move |done| {
            let _ = p.send_event(UserEvent::TwitchAdblock(done));
        })
        .map_err(|e| log::error!(target: "twitch-adblock", "could not intercept requests: {e}"))
        .ok()
    });
    {
        let p = proxy.clone();
        extensions::sync(&webview, improvedtube.as_ref(), move |result| {
            let _ = p.send_event(UserEvent::ExtensionsReady(result));
        });
    }

    if cfg.options.app_visible {
        window.set_visible(true);
    }

    // ---- 4. Optional features ---------------------------------------------------
    let tray = if cfg.options.tray {
        Tray::new()
            .map_err(|e| log::warn!(target: "tray", "{e}"))
            .ok()
    } else {
        None
    };

    let media_keys = if cfg.shortcuts.media_keys {
        MediaKeys::register()
            .map_err(|e| log::warn!(target: "media-keys", "{e}"))
            .ok()
    } else {
        None
    };

    // ---- 5. Main loop -----------------------------------------------------------
    let mut saver = window::GeometrySaver::default();
    // Set when the user really wants to quit (tray "Quit"), so the close
    // handler does not just hide the window.
    let mut quitting = false;
    let mut now = NowPlaying {
        platform: cfg.platform(),
        media: None,
        paused: true,
    };
    // The start page, while it waits for extensions (until the deadline).
    let mut pending_start =
        defer_start.then(|| (start_url.clone(), Instant::now() + EXTENSION_WAIT));
    // ImprovedTube's id once installed, and its settings window when open.
    let mut improvedtube_id: Option<String> = None;
    let mut settings: Option<(Window, WebView)> = None;

    event_loop.run(move |event, target, control_flow| {
        match event {
            Event::NewEvents(StartCause::Init) => {}

            // ---------------- window events ----------------
            Event::WindowEvent { event, window_id, .. } if window_id == window.id() => match event {
                WindowEvent::CloseRequested => {
                    // Closing quits, unless `closeToTray` asks for the window
                    // to only be hidden (playback then continues in the
                    // background, like "listen with the screen off").
                    if tray.is_some() && cfg.options.close_to_tray && !quitting {
                        window.set_visible(false);
                    } else {
                        save_now(&mut saver, &window, &webview, &mut cfg);
                        *control_flow = ControlFlow::Exit;
                    }
                }
                WindowEvent::Moved(_) => saver.on_moved(&window),
                WindowEvent::Resized(_) if saver.on_resized(&window, &mut cfg) => {
                    save_now(&mut saver, &window, &webview, &mut cfg);
                }
                _ => {}
            },

            // The settings window only needs closing; dropping it destroys
            // its web view too.
            Event::WindowEvent { event: WindowEvent::CloseRequested, window_id, .. }
                if settings.as_ref().is_some_and(|(w, _)| w.id() == window_id) =>
            {
                settings = None;
            }

            // ---------------- our own events ----------------
            Event::UserEvent(user_event) => match user_event {
                UserEvent::Bridge { platform, raw } => {
                    let fullscreen =
                        on_bridge_message(platform, &raw, &mut now, &mut cfg, tray.as_ref(), &mut saver, twitch_adblock.as_deref());
                    if let Some(on) = fullscreen {
                        // Borderless on the window's current monitor, without
                        // the menu bar.
                        window.set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
                        if let Some(bar) = &menu_bar {
                            bar.set_visible(!on);
                        }
                    }
                }

                UserEvent::TrayIcon(TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }) => {
                    if cfg.options.tray_click_play_pause {
                        run_command(&PlayerCommand::PlayPause, &webview);
                    } else if window.is_visible() {
                        window.set_visible(false);
                    } else {
                        show_window(&window);
                    }
                }
                UserEvent::TrayIcon(_) => {}

                UserEvent::Menu(event) => {
                    // Menu bar entries first; otherwise it is a tray entry.
                    if let Some(action) = menu_bar.as_ref().and_then(|b| b.action_for(&event)) {
                        match action {
                            MenuBarAction::Open(platform) => load_url(&webview, platform.home_url()),
                            MenuBarAction::ImprovedTubeSettings => {
                                if let Some((w, _)) = &settings {
                                    show_window(w);
                                } else if let Some(id) = &improvedtube_id {
                                    settings = open_settings(target, id, &cfg, &proxy, &mut web_context);
                                } else {
                                    log::warn!(target: "extensions", "ImprovedTube is not installed (see the log above)");
                                }
                            }
                            MenuBarAction::TwitchAdblock(on) => {
                                log::info!(target: "twitch-adblock", "ad blocking turned {}", if on { "on" } else { "off" });
                                if let Some(engine) = &twitch_adblock {
                                    engine.set_enabled(on);
                                }
                                cfg.twitch.adblock.enabled = on;
                                saver.request_save();
                                run_script(&webview, &twitch_adblock::set_enabled_js(on));
                            }
                        }
                    } else {
                        match tray.as_ref().and_then(|t| t.action_for_menu(&event)) {
                            Some(TrayAction::PlayPause) => run_command(&PlayerCommand::PlayPause, &webview),
                            Some(TrayAction::Next) => run_command(&PlayerCommand::Next, &webview),
                            Some(TrayAction::Previous) => run_command(&PlayerCommand::Previous, &webview),
                            Some(TrayAction::Open(platform)) => {
                                load_url(&webview, platform.home_url());
                                show_window(&window);
                            }
                            Some(TrayAction::Show) => show_window(&window),
                            Some(TrayAction::Restart) => {
                                save_now(&mut saver, &window, &webview, &mut cfg);
                                restart();
                                *control_flow = ControlFlow::Exit;
                            }
                            Some(TrayAction::Quit) => {
                                quitting = true;
                                save_now(&mut saver, &window, &webview, &mut cfg);
                                *control_flow = ControlFlow::Exit;
                            }
                            None => {}
                        }
                    }
                }

                UserEvent::HotKey(event) => {
                    if let Some(cmd) = media_keys.as_ref().and_then(|m| m.command_for(&event)) {
                        run_command(&cmd, &webview);
                    }
                }

                // A second launch: open its URL, if any, and bring the window forward.
                UserEvent::SecondInstance(args) => {
                    if let Some(url) = url_from_args(&args) {
                        load_url(&webview, &url);
                    }
                    show_window(&window);
                }

                UserEvent::LoadUrl(url) => load_url(&webview, &url),

                // The window follows the page title unless
                // `options.customWindowTitle` is set.
                UserEvent::TitleChanged(title) if cfg.options.custom_window_title.is_none() => {
                    window.set_title(&title);
                }
                UserEvent::TitleChanged(_) => {}

                #[cfg(windows)]
                UserEvent::TwitchAdblock(done) => {
                    if let Some(interceptor) = &twitch_interceptor {
                        for action in interceptor.complete(done) {
                            run_script(&webview, &action.to_js());
                        }
                    }
                }

                UserEvent::ExtensionsReady(result) => {
                    if let extensions::SyncResult::Installed(id) = result {
                        improvedtube_id = Some(id);
                    }
                    if let Some((url, _)) = pending_start.take() {
                        load_url(&webview, &url);
                    }
                }
            },

            Event::LoopDestroyed => save_now(&mut saver, &window, &webview, &mut cfg),
            _ => {}
        }

        // Flush a pending (debounced) config save if its time has come, then
        // sleep until the next deadline, or until something happens.
        if saver.take_due() {
            save_now(&mut saver, &window, &webview, &mut cfg);
        }
        // Extensions took too long (or their callback never came): load the
        // start page without waiting any longer.
        if pending_start.as_ref().is_some_and(|(_, deadline)| Instant::now() >= *deadline)
            && let Some((url, _)) = pending_start.take()
        {
            log::warn!(target: "extensions", "not ready after {EXTENSION_WAIT:?}; loading the page anyway");
            load_url(&webview, &url);
        }
        if *control_flow != ControlFlow::Exit {
            let deadline = [saver.deadline(), pending_start.as_ref().map(|(_, d)| *d)].into_iter().flatten().min();
            *control_flow = match deadline {
                Some(deadline) => ControlFlow::WaitUntil(deadline),
                None => ControlFlow::Wait,
            };
        }
    });
}

/// Create the web view, retrying for a while if WebView2's data folder is
/// still locked.
///
/// WHY: WebView2 runs helper processes (`msedgewebview2.exe`) that keep the
/// data folder locked for a moment after the previous copy of the app exits.
/// Right after "Restart App", or after a crash, building the web view can
/// fail with `0x800700AA` ("The requested resource is in use"). Waiting a
/// few seconds lets those helpers finish shutting down.
fn create_webview_with_retry(
    window: &Window,
    cfg: &Config,
    start_url: Option<&str>,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
) -> WebView {
    const ATTEMPTS: u32 = 20;
    const DELAY: std::time::Duration = std::time::Duration::from_millis(500);
    let mut attempt = 1;
    loop {
        match build_webview(window, cfg, start_url, proxy, web_context) {
            Ok(webview) => return webview,
            Err(e) if attempt < ATTEMPTS => {
                log::warn!(
                    target: "webview", "creation failed (attempt {attempt}/{ATTEMPTS}): {e}; retrying"
                );
                attempt += 1;
                std::thread::sleep(DELAY);
            }
            Err(e) => {
                // Without a web view there is nothing to show. The reason is
                // in the log file (see src/logging.rs).
                log::error!(target: "webview", "giving up: {e}. Is WebView2 Runtime installed?");
                std::process::exit(1);
            }
        }
    }
}

/// Create the main web view inside `window`. Without a `start_url` it
/// stays blank until something calls `load_url`.
fn build_webview(
    window: &Window,
    cfg: &Config,
    start_url: Option<&str>,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
) -> wry::Result<WebView> {
    let ipc_proxy = proxy.clone();
    let title_proxy = proxy.clone();

    let mut builder = with_shared_settings(
        WebViewBuilder::new_with_web_context(web_context),
        cfg,
        proxy,
    );
    if let Some(url) = start_url {
        builder = builder.with_url(url);
    }

    // Scripts of *every* platform: each one checks the page's host first, so
    // only the right one activates, and switching site needs no rebuild.
    for platform in Platform::ALL {
        for script in platform.init_scripts(cfg) {
            builder = builder.with_initialization_script(script);
        }
    }

    builder = builder
        // Let a resumed video start without a click.
        .with_autoplay(true)
        // JS -> Rust messages. Only trusted from a platform's own pages,
        // not from sign-in pages, ads or other frames.
        .with_ipc_handler(move |req| {
            if let Some(platform) = req.uri().host().and_then(platform::owner_of) {
                let _ = ipc_proxy.send_event(UserEvent::Bridge {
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
            let _ = title_proxy.send_event(UserEvent::TitleChanged(title));
        });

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

    if cfg.options.override_user_agent {
        builder = builder.with_user_agent(OVERRIDE_USER_AGENT);
    }

    #[cfg(windows)]
    {
        use wry::WebViewBuilderExtWindows;
        // Always on, even when ImprovedTube is off, so the environment
        // options never change between runs or between web views.
        builder = builder.with_browser_extensions_enabled(true);
        if let Some(args) = browser_args(cfg) {
            builder = builder.with_additional_browser_args(args);
        }
    }
    builder
}

/// Open ImprovedTube's settings page (its toolbar popup in Chrome) in a
/// small window of its own. Same profile as the main view, so settings
/// changes reach the YouTube page right away through `chrome.storage`.
fn open_settings(
    target: &EventLoopWindowTarget<UserEvent>,
    extension_id: &str,
    cfg: &Config,
    proxy: &EventLoopProxy<UserEvent>,
    web_context: &mut WebContext,
) -> Option<(Window, WebView)> {
    // ImprovedTube's settings are a fixed 320 x 584 panel (its popup in
    // Chrome; its CSS caps `body` at that size even in a tab), so the
    // window is made exactly that size.
    let settings_window = window::create_secondary(target, "ImprovedTube settings", 320.0, 584.0)?;
    let page = extensions::page_url(extension_id, extensions::IMPROVEDTUBE_SETTINGS_PAGE);
    let own_origin = extensions::page_url(extension_id, "");
    let nav_proxy = proxy.clone();
    let built = with_shared_settings(
        WebViewBuilder::new_with_web_context(web_context),
        cfg,
        proxy,
    )
    .with_url(&page)
    // Its own pages stay here; a YouTube link opens in the main window,
    // anything else in the browser.
    .with_navigation_handler(move |url| {
        if url.starts_with(&own_origin) {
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
    })
    .build(&settings_window);
    match built {
        Ok(view) => {
            settings_window.set_visible(true);
            Some((settings_window, view))
        }
        Err(e) => {
            log::warn!(target: "extensions", "could not open the ImprovedTube settings: {e}");
            None
        }
    }
}

/// Extra Chromium switches for WebView2 (Windows only). Setting any
/// additional args replaces wry's defaults, so those are repeated here.
#[cfg(windows)]
fn browser_args(cfg: &Config) -> Option<String> {
    let mut extra = Vec::new();
    if cfg.options.disable_hardware_acceleration {
        extra.push("--disable-gpu".to_owned());
    }
    let proxy = cfg.options.proxy.trim();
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

/// Open a link in the default browser / mail app.
fn open_external(url: &str) {
    if let Err(e) = open::that_detached(url) {
        log::warn!(target: "links", "could not open {url}: {e}");
    }
}

/// The first command-line argument that is a link the app can show, e.g.
/// `duostream.exe https://youtu.be/dQw4w9WgXcQ`.
fn url_from_args(args: &[String]) -> Option<String> {
    args.iter()
        .skip(1)
        .find(|a| route(a) == Route::InApp && !a.starts_with("about:"))
        .cloned()
}

fn load_url(webview: &WebView, url: &str) {
    if let Err(e) = webview.load_url(url) {
        log::warn!(target: "webview", "load_url failed: {e}");
    }
}

/// Run a snippet of our own JavaScript in the page.
fn run_script(webview: &WebView, js: &str) {
    if let Err(e) = webview.evaluate_script(js) {
        log::warn!(target: "webview", "evaluate_script failed: {e}");
    }
}

/// Perform a player command in the page.
fn run_command(cmd: &PlayerCommand, webview: &WebView) {
    if let Err(e) = webview.evaluate_script(&cmd.to_js()) {
        log::warn!(target: "webview", "evaluate_script failed: {e}");
    }
}

/// Show, un-minimize and focus the window.
fn show_window(window: &Window) {
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
}

/// Handle one message from a platform's bridge.js. Returns `Some(on)` when
/// the page entered or left fullscreen, for the caller to apply to the window.
fn on_bridge_message(
    platform: Platform,
    raw: &str,
    now: &mut NowPlaying,
    cfg: &mut Config,
    tray: Option<&Tray>,
    saver: &mut window::GeometrySaver,
    twitch_adblock: Option<&twitch_adblock::Engine>,
) -> Option<bool> {
    let msg = match BridgeMessage::parse(raw) {
        Ok(m) => m,
        Err(e) => {
            log::warn!(target: "bridge", "bad message ({e}): {:.200}", raw);
            return None;
        }
    };
    let mut fullscreen = None;
    match msg {
        BridgeMessage::Ready => {
            log::info!(target: "bridge", "{} bridge ready", platform.display_name());
            if now.platform != platform {
                // The user moved to another platform's site.
                now.platform = platform;
                now.media = None;
                if cfg.platform != platform.id() {
                    cfg.platform = platform.id().to_owned();
                    saver.request_save();
                }
            }
        }

        BridgeMessage::MediaChanged { media } => {
            if let Some(m) = &media {
                log::debug!(target: "media", "{} - {}", m.channel, m.title);
                // Remember it for `resumeOnStart`.
                let last_url = cfg.last_url_mut(platform);
                if !m.url.is_empty() && *last_url != m.url {
                    *last_url = m.url.clone();
                    saver.request_save();
                }
            }
            now.platform = platform;
            now.media = media;
        }

        BridgeMessage::PlayState { paused } => now.paused = paused,

        BridgeMessage::Fullscreen { on } => fullscreen = Some(on),

        BridgeMessage::TwitchSession(s) => {
            if let Some(engine) = twitch_adblock {
                engine.update_session(twitch_adblock::engine::Session {
                    client_id: s.client_id,
                    device_id: s.device_id,
                    client_version: s.client_version,
                    client_session: s.client_session,
                    client_integrity: s.client_integrity,
                    authorization: s.authorization,
                });
            }
        }

        BridgeMessage::TwitchPlayerReloaded => {
            if let Some(engine) = twitch_adblock {
                engine.player_reloaded();
            }
        }
    }
    if let Some(t) = tray {
        t.update(now.platform, now.media.as_ref(), now.paused);
    }
    fullscreen
}

/// Save from inside the event loop: first fold the debounced window
/// position into the config (see `GeometrySaver::commit`), then write it.
fn save_now(
    saver: &mut window::GeometrySaver,
    window: &Window,
    webview: &WebView,
    cfg: &mut Config,
) {
    saver.commit(window, cfg);
    capture_zoom(webview, cfg);
    if let Err(e) = cfg.save() {
        log::error!(target: "config", "failed to save {}: {e}", Config::path().display());
    }
}

/// Copy the web view's current zoom into the config.
///
/// WebView2 changes zoom by itself (Ctrl+scroll etc.) and wry has no "zoom
/// changed" callback, so instead of tracking changes we read the current
/// value whenever the config is about to be saved.
#[cfg(windows)]
fn capture_zoom(webview: &WebView, cfg: &mut Config) {
    use wry::WebViewExtWindows;
    // The COM getter writes its result through an out-pointer (C style).
    let mut zoom = 1.0_f64;
    // SAFETY: `&mut zoom` is a valid, writable f64 for the duration of the
    // call. The controller is owned by wry, and we are on the UI thread that
    // created it, as WebView2 requires.
    if unsafe { webview.controller().ZoomFactor(&mut zoom) }.is_ok() {
        cfg.options.zoom_factor = zoom;
    }
}

/// Other platforms: wry cannot read the zoom there, so keep the saved value.
#[cfg(not(windows))]
fn capture_zoom(_webview: &WebView, _cfg: &mut Config) {}

/// Apply the saved zoom right after the web view is created.
fn restore_zoom(webview: &WebView, cfg: &Config) {
    let zoom = cfg.zoom();
    if zoom != 1.0
        && let Err(e) = webview.zoom(zoom)
    {
        log::warn!(target: "webview", "could not restore zoom {zoom}: {e}");
    }
}

/// "Restart App" from the tray. Starts a fresh copy with [`RESTARTED_FLAG`]
/// so it waits for this one to release the single-instance lock, then the
/// caller exits the loop.
fn restart() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| a != RESTARTED_FLAG)
        .collect();
    args.push(RESTARTED_FLAG.to_owned());
    if let Err(e) = std::process::Command::new(exe).args(args).spawn() {
        log::warn!(target: "restart", "failed to relaunch: {e}");
    }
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
