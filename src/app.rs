//! The running app: everything the `tao` event loop works with
//! ([`App`]), and what it does for each event.
//!
//! [`App::new`] builds the window, the web view and the optional features
//! once at startup; [`App::handle`] is then called for every event until
//! the app quits. Bridge messages are applied by [`apply_bridge_message`],
//! which needs no window, so it is unit tested.

use crate::bridge::{BridgeMessage, MediaInfo};
use crate::config::Config;
use crate::media_keys::MediaKeys;
use crate::menu_bar::{MenuBar, MenuBarAction, MenuBarOptions};
use crate::platform::Platform;
use crate::player::PlayerCommand;
use crate::tray::{Tray, TrayAction};
use crate::{
    RESTARTED_FLAG, UserEvent, create_webview_with_retry, extensions, forward_os_events, jellyfin,
    open_settings, twitch_adblock, url_from_args, window,
};
#[cfg(windows)]
use crate::{blocklist, config};
use anyhow::Context;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Fullscreen, Window};
use tray_icon::menu::MenuEvent;
use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
use wry::{WebContext, WebView};

/// The first page waits this long at most for the bundled extensions to be
/// installed (so their scripts run on it) before loading anyway.
const EXTENSION_WAIT: Duration = Duration::from_secs(5);

/// What is playing, as last reported by the page.
#[derive(Debug, Clone, PartialEq)]
struct NowPlaying {
    platform: Platform,
    media: Option<MediaInfo>,
    paused: bool,
}

/// Everything the event loop works with. It lives on the main thread for
/// the whole run, and each [`UserEvent`] has a method below.
///
/// Rust drops fields in the order they are declared, so the web views come
/// before the windows that host them.
pub struct App {
    /// ImprovedTube's settings window, while it is open.
    settings: Option<(Window, WebView)>,
    #[cfg(windows)]
    twitch_interceptor: Option<twitch_adblock::webview::Interceptor>,
    /// Filter-list blocking, once it was first switched on.
    #[cfg(windows)]
    filter_lists: Option<blocklist::webview::FilterBlocker>,
    webview: WebView,
    /// WebView2's profile folder (sign-ins, cache, installed extensions).
    web_context: WebContext,
    menu_bar: Option<MenuBar>,
    window: Window,
    tray: Option<Tray>,
    media_keys: Option<MediaKeys>,
    twitch_adblock: Option<Arc<twitch_adblock::Engine>>,
    proxy: EventLoopProxy<UserEvent>,
    cfg: Config,
    saver: window::GeometrySaver,
    now: NowPlaying,
    /// The start page, while it waits for extensions (until the deadline).
    pending_start: Option<(String, Instant)>,
    /// ImprovedTube's extension id, once installed.
    improvedtube_id: Option<String>,
    /// Set when the user really wants to quit (tray "Quit"), so the close
    /// handler does not just hide the window.
    quitting: bool,
}

impl App {
    /// Create the window, the web view and the optional features.
    ///
    /// # Arguments
    ///
    /// * `event_loop` - The loop that will run the app.
    /// * `args` - Command-line arguments (a URL to open, `--restarted`).
    /// * `app_data` - The app's local data folder.
    /// * `instance` - The single-instance lock, if it was taken.
    ///
    /// # Returns
    ///
    /// The app, its window shown if `options.appVisible` is on.
    ///
    /// # Errors
    ///
    /// Returns an error if the main window or the web view cannot be
    /// created; without them there is nothing to show. Optional features
    /// that fail (tray, media keys, ad blocking) are logged and left out.
    pub fn new(
        event_loop: &EventLoop<UserEvent>,
        args: &[String],
        app_data: &Path,
        instance: Option<crate::instance::Primary>,
    ) -> anyhow::Result<Self> {
        let cfg = Config::load();
        // Before the web view exists, so its handlers know the servers' pages.
        jellyfin::set_servers(&cfg.jellyfin_servers());
        let proxy = event_loop.create_proxy();
        forward_os_events(&proxy, instance);

        let window =
            window::create(event_loop, &cfg).context("could not create the main window")?;
        // Settings → Sites; read once, as the change applies at the next start.
        let sites = cfg.visible_sites();
        // Before the web view, so the view is laid out below the bar.
        let menu_bar = MenuBar::new(
            &window,
            MenuBarOptions {
                improvedtube: cfg.youtube().improved_tube,
                twitch_adblock: cfg.twitch().adblock.enabled,
                filter_lists: cfg.filter_lists().enabled,
                visible_sites: &sites,
            },
        );

        // A URL on the command line (e.g. from a shortcut) wins over the config.
        let start_url = url_from_args(args).unwrap_or_else(|| cfg.start_url());

        // ImprovedTube: unpack the embedded copy (only rewritten when it changed).
        let improvedtube = if cfg.youtube().improved_tube {
            extensions::unpack(&app_data.join("extensions"), extensions::IMPROVEDTUBE_DIR)
                .map_err(|e| log::warn!(target: "extensions", "could not unpack ImprovedTube: {e}"))
                .ok()
        } else {
            None
        };

        let mut web_context = WebContext::new(Some(app_data.join("webview")));
        // With an extension to install, the first page waits for it (see
        // `pending_start`), so its content scripts run on that page too.
        let defer_start = improvedtube.is_some();
        let first_url = (!defer_start).then_some(start_url.as_str());
        let webview = create_webview_with_retry(&window, &cfg, first_url, &proxy, &mut web_context)
            .context(WEBVIEW_FAILED)?;
        restore_zoom(&webview, &cfg);

        // Twitch ad blocking: the engine decides, the interceptor feeds it
        // Twitch's video requests and answers them. Without the engine (its
        // threads could not start) Twitch simply plays with ads.
        let twitch_adblock = twitch_adblock::Engine::new(cfg.twitch().adblock.clone())
            .map(Arc::new)
            .map_err(|e| log::error!(target: "twitch-adblock", "could not start: {e}"))
            .ok();
        #[cfg(windows)]
        let twitch_interceptor = twitch_adblock.as_ref().and_then(|engine| {
            let p = proxy.clone();
            twitch_adblock::webview::Interceptor::install(
                &webview,
                Arc::clone(engine),
                move |done| {
                    let _ = p.send_event(UserEvent::TwitchAdblock(done));
                },
            )
            .map_err(|e| log::error!(target: "twitch-adblock", "could not intercept requests: {e}"))
            .ok()
        });
        // Filter lists: hooked now, so the first page is already filtered
        // once the engine is ready (seconds on a first run, instant later).
        #[cfg(windows)]
        let filter_lists = if cfg.filter_lists().enabled {
            start_filter_lists(&webview, &cfg, app_data, &proxy)
        } else {
            None
        };
        #[cfg(not(windows))]
        if cfg.filter_lists().enabled {
            log::info!(target: "filter-lists", "not available on this system yet (needs WebView2)");
        }
        let p = proxy.clone();
        extensions::sync(&webview, improvedtube.as_ref(), move |result| {
            let _ = p.send_event(UserEvent::ExtensionsReady(result));
        });

        if cfg.options().app_visible {
            window.set_visible(true);
        }

        let tray = if cfg.options().tray {
            Tray::new(&sites)
                .map_err(|e| log::warn!(target: "tray", "{e}"))
                .ok()
        } else {
            None
        };
        let media_keys = if cfg.shortcuts().media_keys {
            MediaKeys::register()
                .map_err(|e| log::warn!(target: "media-keys", "{e}"))
                .ok()
        } else {
            None
        };

        let now = NowPlaying {
            platform: cfg.platform(),
            media: None,
            paused: true,
        };
        Ok(Self {
            settings: None,
            #[cfg(windows)]
            twitch_interceptor,
            #[cfg(windows)]
            filter_lists,
            webview,
            web_context,
            menu_bar,
            window,
            tray,
            media_keys,
            twitch_adblock,
            proxy,
            cfg,
            saver: window::GeometrySaver::default(),
            now,
            pending_start: defer_start.then(|| (start_url, Instant::now() + EXTENSION_WAIT)),
            improvedtube_id: None,
            quitting: false,
        })
    }

    /// Handle one event of the `tao` event loop, then decide when the loop
    /// wakes up next.
    ///
    /// # Arguments
    ///
    /// * `event` - What happened.
    /// * `target` - The loop itself, for creating windows.
    /// * `control_flow` - Set to `Exit` to quit.
    pub fn handle(
        &mut self,
        event: Event<'_, UserEvent>,
        target: &EventLoopWindowTarget<UserEvent>,
        control_flow: &mut ControlFlow,
    ) {
        match event {
            Event::WindowEvent {
                event, window_id, ..
            } if window_id == self.window.id() => self.on_window_event(&event, control_flow),
            // The settings window only needs closing; dropping it destroys
            // its web view too.
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                window_id,
                ..
            } if self
                .settings
                .as_ref()
                .is_some_and(|(w, _)| w.id() == window_id) =>
            {
                self.settings = None;
            }
            Event::UserEvent(user_event) => self.on_user_event(user_event, target, control_flow),
            Event::LoopDestroyed => self.save_now(),
            _ => {}
        }
        self.schedule_wake_up(control_flow);
    }

    fn on_window_event(&mut self, event: &WindowEvent<'_>, control_flow: &mut ControlFlow) {
        match event {
            WindowEvent::CloseRequested => {
                // Closing quits, unless `closeToTray` asks for the window to
                // only be hidden (playback then continues in the background).
                if self.tray.is_some() && self.cfg.options().close_to_tray && !self.quitting {
                    self.window.set_visible(false);
                } else {
                    self.exit(control_flow);
                }
            }
            WindowEvent::Moved(_) => self.saver.on_moved(&self.window),
            WindowEvent::Resized(_) if self.saver.on_resized(&self.window, &mut self.cfg) => {
                self.save_now();
            }
            _ => {}
        }
    }

    fn on_user_event(
        &mut self,
        event: UserEvent,
        target: &EventLoopWindowTarget<UserEvent>,
        control_flow: &mut ControlFlow,
    ) {
        match event {
            UserEvent::Bridge { platform, raw } => self.on_bridge(platform, &raw),
            UserEvent::TrayIcon(event) => self.on_tray_icon(&event),
            UserEvent::Menu(event) => self.on_menu(&event, target, control_flow),
            UserEvent::HotKey(event) => {
                if let Some(cmd) = self.media_keys.as_ref().and_then(|m| m.command_for(&event)) {
                    run_command(&cmd, &self.webview);
                }
            }
            UserEvent::SecondInstance(args) => self.on_second_instance(&args),
            UserEvent::LoadUrl(url) => load_url(&self.webview, &url),
            UserEvent::TitleChanged(title) => {
                // The window follows the page title unless
                // `options.customWindowTitle` is set.
                if self.cfg.options().custom_window_title.is_none() {
                    self.window.set_title(&title);
                }
            }
            UserEvent::ExtensionsReady(result) => self.on_extensions_ready(result),
            #[cfg(windows)]
            UserEvent::TwitchAdblock(done) => {
                if let Some(interceptor) = &self.twitch_interceptor {
                    for action in interceptor.complete(done) {
                        run_script(&self.webview, &action.to_js());
                    }
                }
            }
            #[cfg(windows)]
            UserEvent::FilterListsReady => {
                if let Some(blocker) = &self.filter_lists {
                    blocker.on_ready(&self.webview);
                }
            }
            UserEvent::JellyfinConnect { resume } => self.connect_jellyfin(resume),
            UserEvent::JellyfinServers(servers) => self.set_jellyfin_servers(&servers),
            UserEvent::JellyfinConnected { server, resume } => {
                self.on_jellyfin_connected(server.as_ref(), resume);
            }
        }
    }

    /// A message from a platform's bridge.js.
    fn on_bridge(&mut self, platform: Platform, raw: &str) {
        let msg = match BridgeMessage::parse(raw) {
            Ok(m) => m,
            Err(e) => {
                log::warn!(target: "bridge", "bad message ({e}): {:.200}", raw);
                return;
            }
        };
        let fullscreen = apply_bridge_message(
            msg,
            platform,
            &mut BridgeState {
                now: &mut self.now,
                cfg: &mut self.cfg,
                saver: &mut self.saver,
                twitch_adblock: self.twitch_adblock.as_deref(),
            },
        );
        if let Some(tray) = &mut self.tray {
            tray.update(self.now.platform, self.now.media.as_ref(), self.now.paused);
        }
        if let Some(on) = fullscreen {
            // Borderless on the window's current monitor, without the menu bar.
            self.window
                .set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
            if let Some(bar) = &self.menu_bar {
                bar.set_visible(&self.window, !on);
            }
        }
    }

    /// A left click on the tray icon: play/pause, or show/hide the window.
    fn on_tray_icon(&self, event: &TrayIconEvent) {
        let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = event
        else {
            return;
        };
        if self.cfg.options().tray_click_play_pause {
            run_command(&PlayerCommand::PlayPause, &self.webview);
        } else if self.window.is_visible() {
            self.window.set_visible(false);
        } else {
            show_window(&self.window);
        }
    }

    /// A menu-bar or tray menu entry was chosen.
    fn on_menu(
        &mut self,
        event: &MenuEvent,
        target: &EventLoopWindowTarget<UserEvent>,
        control_flow: &mut ControlFlow,
    ) {
        // Menu bar entries first; otherwise it is a tray entry.
        if let Some(action) = self.menu_bar.as_ref().and_then(|b| b.action_for(event)) {
            self.on_menu_bar_action(action, target, control_flow);
        } else if let Some(action) = self.tray.as_ref().and_then(|t| t.action_for_menu(event)) {
            self.on_tray_action(action, control_flow);
        }
    }

    fn on_menu_bar_action(
        &mut self,
        action: MenuBarAction,
        target: &EventLoopWindowTarget<UserEvent>,
        control_flow: &mut ControlFlow,
    ) {
        match action {
            MenuBarAction::Open(platform) => load_url(&self.webview, platform.home_url()),
            MenuBarAction::ImprovedTubeSettings => self.show_improvedtube_settings(target),
            MenuBarAction::TwitchAdblock(on) => self.set_twitch_adblock(on),
            MenuBarAction::FilterLists(on) => self.set_filter_lists(on),
            MenuBarAction::JellyfinServers => load_url(&self.webview, jellyfin::SETUP_URL),
            MenuBarAction::SiteVisible(platform, visible) => {
                self.set_site_visible(platform, visible);
            }
            MenuBarAction::Restart => self.restart_app(control_flow),
        }
    }

    /// Settings → Sites: remember the choice for the next start. Hiding the
    /// last visible site is refused, and its checkmark put back.
    fn set_site_visible(&mut self, platform: Platform, visible: bool) {
        if self.cfg.set_site_visible(platform, visible) {
            self.save_now();
        } else if !visible && let Some(bar) = &self.menu_bar {
            bar.set_site_checked(platform, true);
        }
    }

    /// Save, then start a new copy of the app and quit this one.
    fn restart_app(&mut self, control_flow: &mut ControlFlow) {
        // Saved first, so the new copy starts from the current state.
        self.exit(control_flow);
        restart();
    }

    fn on_tray_action(&mut self, action: TrayAction, control_flow: &mut ControlFlow) {
        match action {
            TrayAction::PlayPause => run_command(&PlayerCommand::PlayPause, &self.webview),
            TrayAction::Next => run_command(&PlayerCommand::Next, &self.webview),
            TrayAction::Previous => run_command(&PlayerCommand::Previous, &self.webview),
            TrayAction::Open(platform) => {
                load_url(&self.webview, platform.home_url());
                show_window(&self.window);
            }
            TrayAction::Show => show_window(&self.window),
            TrayAction::Restart => self.restart_app(control_flow),
            TrayAction::Quit => {
                self.quitting = true;
                self.exit(control_flow);
            }
        }
    }

    /// Ask every Jellyfin address at once, on a background thread, and
    /// report the first that answers as [`UserEvent::JellyfinConnected`].
    fn connect_jellyfin(&self, resume: bool) {
        let servers = jellyfin::servers();
        let proxy = self.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("jellyfin-connect".into())
            .spawn(move || {
                let client = Arc::new(crate::http::UreqClient::with_timeout(
                    jellyfin::PROBE_TIMEOUT,
                ));
                let server = jellyfin::resolve(&servers, client);
                let _ = proxy.send_event(UserEvent::JellyfinConnected { server, resume });
            });
        if let Err(e) = spawned {
            log::error!(target: "jellyfin", "cannot start connecting: {e}");
        }
    }

    /// The setup page saved a new server list: keep it, then connect.
    fn set_jellyfin_servers(&mut self, servers: &[url::Url]) {
        jellyfin::set_servers(servers);
        if self.cfg.set_jellyfin_servers(servers) {
            self.save_now();
        }
        self.connect_jellyfin(false);
    }

    /// Open Jellyfin at the address that answered, or go back to the setup
    /// page with an explanation when none did.
    fn on_jellyfin_connected(&self, server: Option<&url::Url>, resume: bool) {
        let Some(server) = server else {
            log::warn!(target: "jellyfin", "no server address answered");
            load_url(
                &self.webview,
                &format!("{}?error=unreachable", jellyfin::SETUP_URL),
            );
            return;
        };
        log::info!(target: "jellyfin", "using {server}");
        let last = if resume {
            self.cfg.last_url(Platform::Jellyfin)
        } else {
            ""
        };
        load_url(&self.webview, jellyfin::rebase(last, server).as_str());
    }

    /// Bring the settings window forward, or open it.
    fn show_improvedtube_settings(&mut self, target: &EventLoopWindowTarget<UserEvent>) {
        if let Some((window, _)) = &self.settings {
            show_window(window);
        } else if let Some(id) = &self.improvedtube_id {
            self.settings =
                open_settings(target, id, &self.cfg, &self.proxy, &mut self.web_context);
        } else {
            log::warn!(target: "extensions", "ImprovedTube is not installed (see the log above)");
        }
    }

    /// Settings → Block Twitch ads.
    fn set_twitch_adblock(&mut self, on: bool) {
        log::info!(
            target: "twitch-adblock",
            "ad blocking turned {}",
            if on { "on" } else { "off" }
        );
        if let Some(engine) = &self.twitch_adblock {
            engine.set_enabled(on);
        }
        self.cfg.set_twitch_adblock_enabled(on);
        self.saver.request_save();
        run_script(&self.webview, &twitch_adblock::set_enabled_js(on));
    }

    /// Settings → Block ads with filter lists. The first time it is switched
    /// on, the lists are loaded.
    fn set_filter_lists(&mut self, on: bool) {
        log::info!(
            target: "filter-lists",
            "blocking turned {}",
            if on { "on" } else { "off" }
        );
        self.cfg.set_filter_lists_enabled(on);
        self.saver.request_save();
        #[cfg(windows)]
        match &self.filter_lists {
            Some(blocker) => blocker.set_enabled(on, &self.webview),
            None if on => {
                self.filter_lists =
                    start_filter_lists(&self.webview, &self.cfg, &config::data_dir(), &self.proxy);
            }
            None => {}
        }
    }

    /// A second launch: open its URL, if any, and bring the window forward.
    fn on_second_instance(&self, args: &[String]) {
        if let Some(url) = url_from_args(args) {
            load_url(&self.webview, &url);
        }
        show_window(&self.window);
    }

    /// WebView2 finished installing the extensions: the start page can load.
    fn on_extensions_ready(&mut self, result: extensions::SyncResult) {
        if let extensions::SyncResult::Installed(id) = result {
            self.improvedtube_id = Some(id);
        }
        if let Some((url, _)) = self.pending_start.take() {
            load_url(&self.webview, &url);
        }
    }

    /// Run what is due (a debounced save, an overdue start page), then sleep
    /// until the next deadline or until something happens.
    fn schedule_wake_up(&mut self, control_flow: &mut ControlFlow) {
        if self.saver.take_due() {
            self.save_now();
        }
        // Extensions took too long (or their callback never came): load the
        // start page without waiting any longer.
        if self
            .pending_start
            .as_ref()
            .is_some_and(|(_, deadline)| Instant::now() >= *deadline)
            && let Some((url, _)) = self.pending_start.take()
        {
            log::warn!(
                target: "extensions",
                "not ready after {EXTENSION_WAIT:?}; loading the page anyway"
            );
            load_url(&self.webview, &url);
        }
        if *control_flow != ControlFlow::Exit {
            let deadline = [
                self.saver.deadline(),
                self.pending_start.as_ref().map(|(_, d)| *d),
            ]
            .into_iter()
            .flatten()
            .min();
            *control_flow = match deadline {
                Some(deadline) => ControlFlow::WaitUntil(deadline),
                None => ControlFlow::Wait,
            };
        }
    }

    /// Save, then leave the event loop.
    fn exit(&mut self, control_flow: &mut ControlFlow) {
        self.save_now();
        *control_flow = ControlFlow::Exit;
    }

    /// Save from inside the event loop: first fold the debounced window
    /// position and the current zoom into the config, then write it.
    fn save_now(&mut self) {
        self.saver.commit(&self.window, &mut self.cfg);
        capture_zoom(&self.webview, &mut self.cfg);
        if let Err(e) = self.cfg.save() {
            log::error!(target: "config", "failed to save {}: {e}", Config::path().display());
        }
    }
}

/// Hook filter-list blocking into `webview` and load the lists in the
/// background; [`UserEvent::FilterListsReady`] arrives when they are ready.
///
/// # Arguments
///
/// * `webview` - The main web view.
/// * `cfg` - Supplies the list URLs.
/// * `app_data` - The app's data folder, where the engine is saved.
/// * `proxy` - Wakes the event loop once the lists are ready.
///
/// # Returns
///
/// The blocker, or `None` if WebView2 refused the hook (logged); the app
/// then runs without filter lists.
#[cfg(windows)]
fn start_filter_lists(
    webview: &WebView,
    cfg: &Config,
    app_data: &Path,
    proxy: &EventLoopProxy<UserEvent>,
) -> Option<blocklist::webview::FilterBlocker> {
    let p = proxy.clone();
    blocklist::webview::FilterBlocker::start(
        webview,
        cfg.filter_lists().lists.clone(),
        app_data,
        move || {
            let _ = p.send_event(UserEvent::FilterListsReady);
        },
    )
    .map_err(|e| log::error!(target: "filter-lists", "could not intercept requests: {e}"))
    .ok()
}

/// Why startup stops when the web view cannot be created.
#[cfg(windows)]
const WEBVIEW_FAILED: &str = "could not create the web view. Is the WebView2 Runtime installed?";
#[cfg(not(windows))]
const WEBVIEW_FAILED: &str = "could not create the web view. Is WebKitGTK installed?";

/// Navigate the web view, logging a failure.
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
    run_script(webview, &cmd.to_js());
}

/// Show, un-minimize and focus the window.
fn show_window(window: &Window) {
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
}

/// The parts of the app a bridge message can change. Borrowed from [`App`],
/// so [`apply_bridge_message`] can be tested without a window or web view.
struct BridgeState<'a> {
    now: &'a mut NowPlaying,
    cfg: &'a mut Config,
    saver: &'a mut window::GeometrySaver,
    twitch_adblock: Option<&'a twitch_adblock::Engine>,
}

/// Apply one message from a platform's bridge.js.
///
/// # Arguments
///
/// * `msg` - The parsed message.
/// * `platform` - Whose page sent it.
/// * `state` - What the message may change.
///
/// # Returns
///
/// `Some(on)` when the page entered or left fullscreen, for the caller to
/// apply to the window.
fn apply_bridge_message(
    msg: BridgeMessage,
    platform: Platform,
    state: &mut BridgeState<'_>,
) -> Option<bool> {
    match msg {
        BridgeMessage::Ready => {
            log::info!(target: "bridge", "{} bridge ready", platform.display_name());
            if state.now.platform != platform {
                // The user moved to another platform's site.
                state.now.platform = platform;
                state.now.media = None;
                if state.cfg.set_platform(platform) {
                    state.saver.request_save();
                }
            }
        }

        BridgeMessage::MediaChanged { media } => {
            if let Some(m) = &media {
                log::debug!(target: "media", "{} - {}", m.channel, m.title);
                // Remember it for `resumeOnStart`.
                if state.cfg.set_last_url(platform, &m.url) {
                    state.saver.request_save();
                }
            }
            state.now.platform = platform;
            state.now.media = media;
        }

        BridgeMessage::PlayState { paused } => {
            log::debug!(target: "media", "{}", if paused { "paused" } else { "playing" });
            state.now.paused = paused;
        }

        BridgeMessage::Fullscreen { on } => return Some(on),

        BridgeMessage::TwitchSession(session) => {
            if let Some(engine) = state.twitch_adblock {
                engine.update_session(session);
            }
        }

        BridgeMessage::TwitchPlayerReloaded => {
            if let Some(engine) = state.twitch_adblock {
                engine.player_reloaded();
            }
        }
    }
    None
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
        cfg.set_zoom_factor(zoom);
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

    /// What [`apply_bridge_message`] works on, fresh for each test: on
    /// YouTube, nothing playing, nothing to save.
    struct BridgeFixture {
        now: NowPlaying,
        cfg: Config,
        saver: window::GeometrySaver,
    }

    impl BridgeFixture {
        fn new() -> Self {
            Self {
                now: NowPlaying {
                    platform: Platform::YouTube,
                    media: None,
                    paused: true,
                },
                cfg: Config::default(),
                saver: window::GeometrySaver::default(),
            }
        }

        fn apply(&mut self, platform: Platform, raw: &str) -> Option<bool> {
            let msg = BridgeMessage::parse(raw).expect("valid message");
            apply_bridge_message(
                msg,
                platform,
                &mut BridgeState {
                    now: &mut self.now,
                    cfg: &mut self.cfg,
                    saver: &mut self.saver,
                    twitch_adblock: None,
                },
            )
        }
    }

    #[test]
    fn ready_on_another_site_switches_platform_and_saves() {
        let mut fixture = BridgeFixture::new();

        let fullscreen = fixture.apply(Platform::Twitch, r#"{"type":"ready"}"#);

        assert_eq!(fullscreen, None);
        assert_eq!(fixture.now.platform, Platform::Twitch);
        assert_eq!(fixture.cfg.platform(), Platform::Twitch);
        assert!(fixture.saver.deadline().is_some());
    }

    #[test]
    fn ready_on_the_same_site_saves_nothing() {
        let mut fixture = BridgeFixture::new();

        fixture.apply(Platform::YouTube, r#"{"type":"ready"}"#);

        assert!(fixture.saver.deadline().is_none());
    }

    #[test]
    fn media_change_remembers_the_resume_url() {
        let mut fixture = BridgeFixture::new();

        fixture.apply(
            Platform::YouTube,
            r#"{"type":"media-changed","media":{"id":"abc","title":"T","channel":"C",
                "url":"https://www.youtube.com/watch?v=abc"}}"#,
        );

        assert_eq!(
            fixture.cfg.last_url(Platform::YouTube),
            "https://www.youtube.com/watch?v=abc"
        );
        assert_eq!(
            fixture.now.media.as_ref().map(|m| m.id.as_str()),
            Some("abc")
        );
        assert!(fixture.saver.deadline().is_some());
    }

    #[test]
    fn play_state_and_fullscreen_are_reported() {
        let mut fixture = BridgeFixture::new();

        fixture.apply(Platform::YouTube, r#"{"type":"play-state","paused":false}"#);
        let fullscreen = fixture.apply(Platform::YouTube, r#"{"type":"fullscreen","on":true}"#);

        assert!(!fixture.now.paused);
        assert_eq!(fullscreen, Some(true));
    }
}
