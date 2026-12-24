//! The running app: everything the `tao` event loop works with
//! ([`App`]), and what it does for each event.
//!
//! [`App::new`] builds the window, the first site view and the optional
//! features once at startup; [`App::handle`] is then called for every event
//! until the app quits. Bridge messages are applied by
//! [`apply_bridge_message`], which needs no window, so it is unit tested.
//! Which site view is shown, kept or closed is decided in src/views.rs.

use crate::blocklist;
use crate::bridge::BridgeMessage;
use crate::config::Config;
#[cfg(target_os = "linux")]
use crate::media_keys::MediaKeys;
use crate::menu_bar::{MenuBar, MenuBarAction, MenuBarOptions};
use crate::platform::Platform;
use crate::player::PlayerCommand;
use crate::shortcuts::{Action, Shortcuts};
use crate::sleep_timer::SleepTimer;
use crate::tray::{Tray, TrayAction};
use crate::views::{NowPlaying, OpenPlan, SiteView, ViewId, controls_background, plan_open};
use crate::{
    RESTARTED_FLAG, SettingsWindow, SiteViewSpec, UserEvent, betterttv, build_webview, config,
    create_webview_with_retry, extensions, forward_os_events, jellyfin, mini_player, open_settings,
    platform_for_url, shortcut_editor, site_editor, sponsorblock, twitch_adblock, url_from_args,
    window, youtube_tweaks,
};
use anyhow::Context;
use std::path::Path;
#[cfg(target_os = "linux")]
use std::rc::Rc;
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

/// Everything the event loop works with. It lives on the main thread for
/// the whole run, and each [`UserEvent`] has a method below.
///
/// Rust drops fields in the order they are declared, so the web views come
/// before the profile and the windows that host them.
pub struct App {
    /// The settings window (an extension's, or Add sites), while it is
    /// open. One at a time: opening another replaces it.
    settings: Option<(Settings, Window, WebView)>,
    /// The site view on screen.
    active: SiteView,
    /// A site view kept playing, hidden, while another site is shown.
    background: Option<SiteView>,
    /// The id the next site view gets.
    next_view: ViewId,
    /// Filter-list blocking, once it was first switched on.
    filter_lists: Option<FilterLists>,
    /// WebView2's profile folder (sign-ins, cache, installed extensions),
    /// shared by every web view.
    web_context: WebContext,
    menu_bar: Option<MenuBar>,
    window: Window,
    tray: Option<Tray>,
    /// The global shortcuts (and, off Linux, the media keys).
    shortcuts: Shortcuts,
    /// Linux: the MPRIS player the desktop's media keys reach.
    #[cfg(target_os = "linux")]
    media_keys: Option<MediaKeys>,
    twitch_adblock: Option<Arc<twitch_adblock::Engine>>,
    /// Answers the Twitch playlists routed to the app's URL scheme (Linux).
    /// `Rc` (a single-threaded shared pointer) because the scheme handler
    /// holds it too.
    #[cfg(target_os = "linux")]
    twitch_routes: Option<Rc<twitch_adblock::webkit::Interceptor>>,
    proxy: EventLoopProxy<UserEvent>,
    cfg: Config,
    saver: window::GeometrySaver,
    /// The start page, while it waits for extensions (until the deadline).
    pending_start: Option<(String, Instant)>,
    /// The bundled extensions WebView2 has installed and enabled, with
    /// their ids (for their settings windows).
    extension_ids: extensions::Installed,
    /// Reload the YouTube views once the extensions are synced (after a
    /// Settings switch, so the change shows without a restart).
    reload_youtube_after_sync: bool,
    /// The BetterTTV release on disk, once ready to load into Twitch pages.
    betterttv: Option<String>,
    /// A BetterTTV download is under way.
    betterttv_loading: bool,
    /// Tray → Sleep timer: when to pause every site.
    sleep: SleepTimer,
    /// The mini player is on; holds the window geometry to restore.
    mini: Option<mini_player::Restore>,
    /// Two sites side by side: the active view and the background one
    /// both show.
    side_by_side: Option<SideBySide>,
    /// Set when the user really wants to quit (tray "Quit"), so the close
    /// handler does not just hide the window.
    quitting: bool,
}

/// Which settings window is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Settings {
    /// A bundled extension's settings page.
    Extension(extensions::Bundled),
    /// Settings → Add sites… (src/site_editor).
    Sites,
    /// Settings → Shortcuts… (src/shortcut_editor).
    Shortcuts,
}

/// The state of side by side.
#[derive(Debug, Clone, Copy)]
struct SideBySide {
    /// The view on the left (Windows; on Linux GTK keeps the order).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    left: ViewId,
    /// The divider is being dragged (Windows).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    dragging: bool,
}

impl App {
    /// Create the window, the first site view and the optional features.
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
        // The user's sites join the table before anything asks for a site,
        // and the Add sites window starts from them.
        let custom_sites = cfg.custom_sites();
        for err in crate::platform::register(&custom_sites) {
            log::warn!(target: "config", "{err}");
        }
        site_editor::init(&custom_sites);
        // Before the web view exists, so its handlers know the servers' pages.
        jellyfin::set_servers(&cfg.jellyfin_servers());
        let proxy = event_loop.create_proxy();
        forward_os_events(&proxy, instance);

        let window =
            window::create(event_loop, &cfg).context("could not create the main window")?;
        // Settings → Sites; read once, as the change applies at the next start.
        let sites = cfg.visible_sites();
        let speed_controller_sites: Vec<Platform> = Platform::all()
            .iter()
            .copied()
            .filter(|&platform| cfg.site_speed_controller(platform))
            .collect();
        // Before the web view, so the view is laid out below the bar.
        let menu_bar = MenuBar::new(
            &window,
            MenuBarOptions {
                keep_playing: cfg.options().keep_playing_across_sites,
                speed_controller: cfg.options().speed_controller,
                speed_controller_sites: &speed_controller_sites,
                speed_overlay_corner: cfg.options().speed_overlay_corner,
                page_theme: cfg.options().page_theme,
                sponsorblock: cfg.youtube().sponsor_block,
                betterttv: cfg.twitch().better_ttv,
                twitch_adblock: cfg.twitch().adblock.enabled,
                filter_lists: cfg.filter_lists().enabled,
                youtube: cfg.youtube().tweaks,
                visible_sites: &sites,
                side_by_side: cfg.side_by_side().on,
            },
        );

        // A URL on the command line (e.g. from a shortcut) wins over the config.
        let start_url = url_from_args(args).unwrap_or_else(|| cfg.start_url());

        // The bundled extensions: unpack the embedded copies of those switched
        // on (only rewritten when they changed).
        let wanted = wanted_extensions(&cfg, app_data);

        let mut web_context = WebContext::new(Some(app_data.join("webview")));
        // With an extension to install, the first page waits for it (see
        // `pending_start`), so its content scripts run on that page too.
        // (Only WebView2 installs extensions.)
        let defer_start = cfg!(windows) && wanted.iter().any(|(_, folder)| folder.is_some());
        let first = ViewId::FIRST;
        let spec = SiteViewSpec {
            window: &window,
            cfg: &cfg,
            url: (!defer_start).then_some(start_url.as_str()),
            proxy: &proxy,
            id: first,
        };
        let webview = create_webview_with_retry(&spec, &mut web_context).context(WEBVIEW_FAILED)?;

        // Twitch ad blocking: the engine decides, each view's interceptor
        // feeds it Twitch's video requests and answers them. Without the
        // engine (its threads could not start) Twitch simply plays with ads.
        let twitch_adblock = twitch_adblock::Engine::new(cfg.twitch().adblock.clone())
            .map(Arc::new)
            .map_err(|e| log::error!(target: "twitch-adblock", "could not start: {e}"))
            .ok();
        // Linux: WebKitGTK cannot intercept requests, so Twitch's video
        // worker sends its playlists to the app's URL scheme, served here
        // for every view (src/twitch_adblock/route.rs).
        #[cfg(target_os = "linux")]
        let twitch_routes = twitch_adblock.as_ref().map(|engine| {
            let p = proxy.clone();
            Rc::new(twitch_adblock::webkit::Interceptor::new(
                Arc::clone(engine),
                move |done| {
                    let _ = p.send_event(UserEvent::TwitchRouted(done));
                },
            ))
        });
        #[cfg(target_os = "linux")]
        crate::serve_app_scheme(&webview, &proxy, twitch_routes.clone());
        // Filter lists: loaded now, so the first page is already filtered
        // once the engine is ready (seconds on a first run, instant later).
        let filter_lists = cfg
            .filter_lists()
            .enabled
            .then(|| start_filter_lists(&cfg, app_data, &proxy));
        let p = proxy.clone();
        extensions::sync(&webview, wanted, move |installed| {
            let _ = p.send_event(UserEvent::ExtensionsReady(installed));
        });
        // BetterTTV: its saved copy is checked for a newer release.
        let betterttv_loading = cfg.twitch().better_ttv;
        if betterttv_loading {
            start_betterttv_download(app_data, &proxy);
        }
        let active = into_site_view(
            webview,
            first,
            cfg.platform(),
            &ViewHooks {
                cfg: &cfg,
                #[cfg(windows)]
                proxy: &proxy,
                #[cfg(windows)]
                twitch_adblock: twitch_adblock.as_ref(),
                filter_lists: filter_lists.as_ref(),
            },
        );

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
        let mut shortcuts = Shortcuts::default();
        let unregistered = shortcuts.apply(&proxy, cfg.shortcuts());
        shortcut_editor::set_keys(&cfg.shortcuts().keys, &unregistered);
        crate::page_theme::set_current(cfg.options().page_theme);
        #[cfg(target_os = "linux")]
        let media_keys = if cfg.shortcuts().media_keys {
            MediaKeys::register(&proxy)
                .map_err(|e| log::warn!(target: "media-keys", "{e}"))
                .ok()
        } else {
            None
        };

        let mut app = Self {
            settings: None,
            active,
            background: None,
            next_view: first.next(),
            filter_lists,
            web_context,
            menu_bar,
            window,
            tray,
            shortcuts,
            #[cfg(target_os = "linux")]
            media_keys,
            twitch_adblock,
            #[cfg(target_os = "linux")]
            twitch_routes,
            proxy,
            cfg,
            saver: window::GeometrySaver::default(),
            pending_start: defer_start.then(|| (start_url, Instant::now() + EXTENSION_WAIT)),
            extension_ids: Vec::new(),
            reload_youtube_after_sync: false,
            betterttv: None,
            betterttv_loading,
            sleep: SleepTimer::default(),
            mini: None,
            side_by_side: None,
            quitting: false,
        };
        if app.cfg.side_by_side().on {
            app.set_side_by_side(true);
        }
        Ok(app)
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
                .is_some_and(|(_, w, _)| w.id() == window_id) =>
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
            // The mini player's size and place are not the window's own:
            // they are never saved.
            WindowEvent::Moved(_) if self.mini.is_none() => self.saver.on_moved(&self.window),
            // `_size` is only read on Windows; the underscore keeps Linux
            // builds free of an "unused" warning.
            WindowEvent::Resized(_) => {
                #[cfg(not(target_os = "linux"))]
                self.place_views();
                if self.mini.is_none() && self.saver.on_resized(&self.window, &mut self.cfg) {
                    self.save_now();
                }
            }
            // Child views do not take the keyboard focus by themselves when
            // the window gets it back (Alt+Tab, a click on the title bar).
            #[cfg(not(target_os = "linux"))]
            WindowEvent::Focused(true) => focus(&self.active.webview),
            // Side by side, the window itself shows only in the divider
            // between the views, so its mouse events are the divider's.
            #[cfg(not(target_os = "linux"))]
            WindowEvent::MouseInput {
                state,
                button: tao::event::MouseButton::Left,
                ..
            } => self.drag_divider(*state == tao::event::ElementState::Pressed),
            #[cfg(not(target_os = "linux"))]
            WindowEvent::CursorMoved { position, .. } => self.move_divider(position.x),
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
            UserEvent::Bridge {
                view,
                platform,
                raw,
            } => self.on_bridge(view, platform, &raw),
            UserEvent::TrayIcon(event) => self.on_tray_icon(&event),
            UserEvent::Menu(event) => self.on_menu(&event, target, control_flow),
            UserEvent::Shortcut(action) => self.on_shortcut(action),
            UserEvent::SecondInstance(args) => self.on_second_instance(&args),
            UserEvent::LoadUrl(url) => self.open_url(&url),
            UserEvent::TitleChanged(view, title) => self.on_title_changed(view, title),
            UserEvent::ExtensionsReady(installed) => self.on_extensions_ready(installed),
            UserEvent::BetterTtvReady(result) => self.on_betterttv_ready(result),
            UserEvent::SponsorSegments {
                view,
                video_id,
                segments,
            } => {
                if let Some(site) = self.views().find(|v| v.id == view) {
                    run_script(&site.webview, &sponsorblock::load_js(&video_id, &segments));
                }
            }
            #[cfg(windows)]
            UserEvent::TwitchAdblock(view, done) => {
                let site = self.views().find(|v| v.id == view);
                if let Some(site) = site
                    && let Some(interceptor) = &site.twitch_interceptor
                {
                    for action in interceptor.complete(done) {
                        run_script(&site.webview, &action.to_js());
                    }
                }
            }
            #[cfg(target_os = "linux")]
            UserEvent::TwitchRouted(done) => {
                if let Some(routes) = &self.twitch_routes {
                    routes.complete(done);
                }
            }
            #[cfg(windows)]
            UserEvent::FilterListsReady => {
                for view in self.views() {
                    if let Some(hook) = &view.filter_hook {
                        hook.show(&view.webview);
                    }
                }
            }
            #[cfg(not(windows))]
            UserEvent::FilterListsReady => {
                if let Some(lists) = self.filter_lists.as_ref().filter(|lists| lists.on_ready()) {
                    for view in self.views() {
                        lists.show(&view.webview);
                    }
                }
            }
            UserEvent::JellyfinConnect { resume } => self.connect_jellyfin(resume),
            UserEvent::JellyfinServers(servers) => self.set_jellyfin_servers(&servers),
            UserEvent::JellyfinConnected { server, resume } => {
                self.on_jellyfin_connected(server.as_ref(), resume);
            }
            UserEvent::CustomSites(sites) => self.set_custom_sites(&sites),
            UserEvent::Restart => self.restart_app(control_flow),
            UserEvent::ShortcutKeys(keys) => self.set_shortcut_keys(keys),
        }
    }

    /// Both site views, the one on screen first.
    fn views(&self) -> impl Iterator<Item = &SiteView> {
        std::iter::once(&self.active).chain(self.background.as_ref())
    }

    /// The site view with id `view`, if it is still open.
    fn view_mut(&mut self, view: ViewId) -> Option<&mut SiteView> {
        std::iter::once(&mut self.active)
            .chain(self.background.as_mut())
            .find(|v| v.id == view)
    }

    /// The view that play/pause, next and previous go to, and that the tray
    /// describes: see [`controls_background`].
    fn controlled(&self) -> &SiteView {
        self.background
            .as_ref()
            .filter(|bg| controls_background(&self.active.now, Some(&bg.now)))
            .unwrap_or(&self.active)
    }

    /// Perform a player command in the controlled view.
    fn run_command(&self, cmd: &PlayerCommand) {
        run_script(&self.controlled().webview, &cmd.to_js());
    }

    /// A message from a platform's bridge.js in site view `view`.
    fn on_bridge(&mut self, view: ViewId, platform: Platform, raw: &str) {
        let msg = match BridgeMessage::parse(raw) {
            Ok(m) => m,
            Err(e) => {
                log::warn!(target: "bridge", "bad message ({e}): {:.200}", raw);
                return;
            }
        };
        if matches!(msg, BridgeMessage::Clicked) {
            self.activate(view);
            return;
        }
        // A fresh page gets the speed settings as they are now: its script
        // was filled when the view was made. A fresh Twitch page also
        // starts BetterTTV (when on).
        let ready = matches!(msg, BridgeMessage::Ready);
        let twitch_ready = ready && platform == Platform::Twitch;
        let on_screen = view == self.active.id;
        // A new page or video on screen: the mini view must follow it.
        let refresh_mini = on_screen
            && self.mini.is_some()
            && matches!(
                msg,
                BridgeMessage::Ready
                    | BridgeMessage::MediaChanged { .. }
                    | BridgeMessage::PlayState { .. }
            );
        // Fields borrowed one by one (not through a `&mut self` method), so
        // the view and the config can be changed at the same time.
        let site = if on_screen {
            &mut self.active
        } else if let Some(bg) = self.background.as_mut().filter(|bg| bg.id == view) {
            bg
        } else {
            return; // from a view that was just closed
        };
        // A different YouTube video: its SponsorBlock segments are fetched.
        let new_video = match &msg {
            BridgeMessage::MediaChanged { media: Some(media) }
                if platform == Platform::Youtube
                    && !media.is_live
                    && site.now.media.as_ref().is_none_or(|old| old.id != media.id) =>
            {
                Some(media.id.clone())
            }
            _ => None,
        };
        let fullscreen = apply_bridge_message(
            msg,
            platform,
            &mut BridgeState {
                now: &mut site.now,
                cfg: &mut self.cfg,
                saver: &mut self.saver,
                twitch_adblock: self.twitch_adblock.as_deref(),
                on_screen,
            },
        );
        if ready && let Some(site) = self.views().find(|v| v.id == view) {
            run_script(
                &site.webview,
                &crate::platform::speed_controller_apply_js(&self.cfg),
            );
            if twitch_ready {
                self.load_betterttv(&site.webview);
            }
        }
        if let Some(video_id) = new_video {
            self.fetch_sponsor_segments(view, video_id);
        }
        // The site on screen plays now: the one kept playing goes (unless
        // both show, side by side).
        if on_screen
            && self.side_by_side.is_none()
            && self.active.now.is_playing()
            && let Some(old) = self.background.take()
        {
            log::info!(
                target: "views",
                "{} plays; closing {} in the background",
                self.active.now.platform.display_name(),
                old.now.platform.display_name()
            );
        }
        self.show_now_playing();
        if refresh_mini {
            run_script(&self.active.webview, &mini_player::page_js(true));
        }
        // No fullscreen from the mini player: it would leave its size and
        // place behind.
        if on_screen
            && self.mini.is_none()
            && let Some(on) = fullscreen
        {
            // Borderless on the window's current monitor, without the menu bar.
            self.window
                .set_fullscreen(on.then_some(Fullscreen::Borderless(None)));
            if let Some(bar) = &self.menu_bar {
                bar.set_visible(&self.window, !on);
            }
            // Side by side, the fullscreen site takes the whole window.
            self.layout();
        }
    }

    /// Show what the controlled view plays in the tray, and (Linux) in the
    /// desktop's media widget.
    fn show_now_playing(&mut self) {
        let now = self.controlled().now.clone();
        if let Some(tray) = &mut self.tray {
            tray.update(now.platform, now.media.as_ref(), now.paused);
        }
        #[cfg(target_os = "linux")]
        if let Some(keys) = &mut self.media_keys {
            keys.show(&now);
        }
    }

    /// A site view's page title changed. The window follows the shown
    /// view's title unless `options.customWindowTitle` is set.
    fn on_title_changed(&mut self, view: ViewId, title: String) {
        if let Some(site) = self.view_mut(view) {
            site.title = title;
            if view == self.active.id {
                self.show_title();
            }
        }
    }

    /// Put the shown view's page title on the window.
    fn show_title(&self) {
        if self.cfg.options().custom_window_title.is_none() && !self.active.title.is_empty() {
            self.window.set_title(&self.active.title);
        }
    }

    /// Open `url`: through [`App::open`] when it belongs to one of the
    /// sites, otherwise in the view on screen.
    fn open_url(&mut self, url: &str) {
        match platform_for_url(url) {
            Some(platform) => self.open(platform, Some(url)),
            None => load_url(&self.active.webview, url),
        }
    }

    /// Open `platform` at `url`, or at its home page, keeping a site that
    /// plays (see [`plan_open`]).
    ///
    /// # Arguments
    ///
    /// * `platform` - The site to show.
    /// * `url` - A page of that site; `None` opens its home page, or shows
    ///   the kept view of that site as it is.
    fn open(&mut self, platform: Platform, url: Option<&str>) {
        let background = self.background.as_ref().map(|bg| &bg.now);
        let keep_playing = self.cfg.options().keep_playing_across_sites;
        let side_by_side = self.side_by_side.is_some();
        match plan_open(
            platform,
            &self.active.now,
            background,
            keep_playing,
            side_by_side,
        ) {
            OpenPlan::Navigate => self.navigate(platform, url.unwrap_or(platform.home_url())),
            OpenPlan::SwapIn => {
                let Some(kept) = self.background.take() else {
                    return; // the plan is only SwapIn with a background view
                };
                let previous = std::mem::replace(&mut self.active, kept);
                // `then_some` moves `previous` in; when it is not playing
                // (and not shown beside), the `None` result means it is
                // dropped (closed) right here.
                self.background = (side_by_side || previous.now.is_playing()).then_some(previous);
                if let Some(url) = url {
                    load_url(&self.active.webview, url);
                }
                self.show_active();
            }
            OpenPlan::NewView => {
                let url = url.unwrap_or(platform.home_url());
                match self.create_view(platform, url) {
                    Some(view) => {
                        log::info!(
                            target: "views",
                            "keeping {} playing in the background",
                            self.active.now.platform.display_name()
                        );
                        // Replaces (closes) an older background view.
                        self.background = Some(std::mem::replace(&mut self.active, view));
                        self.show_active();
                    }
                    None => self.navigate(platform, url),
                }
            }
        }
        if self.cfg.set_platform(platform) {
            self.saver.request_save();
        }
        self.show_now_playing();
    }

    /// Load `url`, a page of `platform`, in the view on screen.
    fn navigate(&mut self, platform: Platform, url: &str) {
        load_url(&self.active.webview, url);
        // What played there is gone; the new page reports itself.
        self.active.now = NowPlaying::idle(platform);
    }

    /// A new site view for `platform`, opening `url`, or `None` if it could
    /// not be created (logged).
    fn create_view(&mut self, platform: Platform, url: &str) -> Option<SiteView> {
        // The new view starts at the zoom the shown one has now.
        capture_zoom(&self.active.webview, &mut self.cfg);
        let id = self.next_view;
        self.next_view = id.next();
        let spec = SiteViewSpec {
            window: &self.window,
            cfg: &self.cfg,
            url: Some(url),
            proxy: &self.proxy,
            id,
        };
        let webview = build_webview(&spec, &mut self.web_context)
            .map_err(|e| log::error!(target: "views", "could not open another view: {e}"))
            .ok()?;
        Some(into_site_view(
            webview,
            id,
            platform,
            &ViewHooks {
                cfg: &self.cfg,
                #[cfg(windows)]
                proxy: &self.proxy,
                #[cfg(windows)]
                twitch_adblock: self.twitch_adblock.as_ref(),
                filter_lists: self.filter_lists.as_ref(),
            },
        ))
    }

    /// Show the active view, and the background one beside it or hidden
    /// (see [`App::layout`]), and give the active one the focus.
    fn show_active(&self) {
        self.layout();
        if self.mini.is_some() {
            if let Some(bg) = &self.background {
                run_script(&bg.webview, &mini_player::page_js(false));
            }
            run_script(&self.active.webview, &mini_player::page_js(true));
        }
        focus(&self.active.webview);
        self.show_title();
    }

    /// Whether both views show: side by side, outside the mini player and
    /// fullscreen, which show the active one alone.
    fn shows_both(&self) -> bool {
        self.side_by_side.is_some()
            && self.background.is_some()
            && self.mini.is_none()
            && self.window.fullscreen().is_none()
    }

    /// Show the active view, and the background one when both show (else
    /// hide it), then place them.
    fn layout(&self) {
        if let Some(bg) = &self.background
            && let Err(e) = bg.webview.set_visible(self.shows_both())
        {
            log::warn!(target: "views", "could not show or hide a view: {e}");
        }
        if let Err(e) = self.active.webview.set_visible(true) {
            log::warn!(target: "views", "could not show a view: {e}");
        }
        #[cfg(not(target_os = "linux"))]
        self.place_views();
    }

    /// Size the views to the window (Windows): side by side each on its
    /// side of the divider, else each filling the window.
    #[cfg(not(target_os = "linux"))]
    fn place_views(&self) {
        let size = self.window.inner_size();
        let (Some(split), Some(bg), true) =
            (self.side_by_side, &self.background, self.shows_both())
        else {
            for view in self.views() {
                crate::place_view(&view.webview, 0, size.width, size.height);
            }
            return;
        };
        let panes = streamforge::split::panes(
            size.width,
            self.cfg.side_by_side().ratio,
            self.divider_width(),
        );
        let (left, right) = if bg.id == split.left {
            (bg, &self.active)
        } else {
            (&self.active, bg)
        };
        crate::place_view(&left.webview, 0, panes.left, size.height);
        crate::place_view(&right.webview, panes.right_x, panes.right, size.height);
    }

    /// The divider's width in physical pixels at the window's scale.
    #[cfg(not(target_os = "linux"))]
    fn divider_width(&self) -> u32 {
        // `as` from a float saturates; the value is a few pixels.
        (streamforge::split::DIVIDER * self.window.scale_factor()).round() as u32
    }

    /// A left mouse button went down (`pressed`) or up on the window
    /// itself, which side by side is the divider (Windows). Letting go
    /// saves where it was put.
    #[cfg(not(target_os = "linux"))]
    fn drag_divider(&mut self, pressed: bool) {
        let shows_both = self.shows_both();
        let Some(split) = self.side_by_side.as_mut() else {
            return;
        };
        if pressed && shows_both {
            split.dragging = true;
        } else if !pressed && split.dragging {
            split.dragging = false;
            self.saver.request_save();
        }
    }

    /// The pointer moved to `x` over the window, or anywhere while it
    /// drags the divider (the window holds on to the mouse meanwhile).
    #[cfg(not(target_os = "linux"))]
    fn move_divider(&mut self, x: f64) {
        if !self.side_by_side.is_some_and(|split| split.dragging) {
            return;
        }
        let ratio =
            streamforge::split::ratio_at(x, self.window.inner_size().width, self.divider_width());
        if self.cfg.set_side_by_side_ratio(ratio) {
            self.place_views();
        }
    }

    /// Settings → Side by side (or its shortcut): show a second site beside
    /// the active one, or show the active one alone again.
    ///
    /// Switched on, the site kept in the background is the second one; with
    /// none, the remembered (or another) site opens. Switched off, the other
    /// side keeps playing in the background if it plays and
    /// `keepPlayingAcrossSites` is on; otherwise it is closed.
    fn set_side_by_side(&mut self, on: bool) {
        if on == self.side_by_side.is_some() {
            return;
        }
        if on {
            if self.background.is_none() {
                let platform = self.cfg.side_by_side_site(self.active.now.platform);
                let url = self.cfg.start_url_for(platform);
                let Some(view) = self.create_view(platform, &url) else {
                    if let Some(bar) = &self.menu_bar {
                        bar.set_side_by_side_checked(false);
                    }
                    return;
                };
                self.background = Some(view);
            }
            self.side_by_side = Some(SideBySide {
                left: self.active.id,
                dragging: false,
            });
            #[cfg(target_os = "linux")]
            crate::set_split_ratio(&self.window, self.cfg.side_by_side().ratio);
        } else {
            self.side_by_side = None;
            let keep = self.cfg.options().keep_playing_across_sites;
            self.background = self
                .background
                .take()
                .filter(|bg| keep && bg.now.is_playing());
        }
        // Side by side, the window shows only between the views: there
        // the pointer is the divider's.
        #[cfg(not(target_os = "linux"))]
        self.window.set_cursor_icon(if on {
            tao::window::CursorIcon::ColResize
        } else {
            tao::window::CursorIcon::Default
        });
        log::info!(target: "views", "side by side {}", if on { "on" } else { "off" });
        if let Some(bar) = &self.menu_bar {
            bar.set_side_by_side_checked(on);
        }
        let other = self.background.as_ref().map(|bg| bg.now.platform);
        if self.cfg.set_side_by_side(on, other) {
            self.save_now();
        }
        self.show_active();
        self.show_now_playing();
    }

    /// Side by side, a click in `view`'s page makes it the active one:
    /// the menus open sites there, and the window title and the tray
    /// follow it. Nothing moves on screen.
    fn activate(&mut self, view: ViewId) {
        if self.side_by_side.is_none() || view == self.active.id {
            return;
        }
        let Some(bg) = self.background.as_mut().filter(|bg| bg.id == view) else {
            return;
        };
        // Swaps the two values in place, like `a, b = b, a` in Python.
        std::mem::swap(&mut self.active, bg);
        if self.cfg.set_platform(self.active.now.platform) {
            self.saver.request_save();
        }
        self.show_title();
        self.show_now_playing();
    }

    /// Settings → Swap panes (or its shortcut): the two sites trade
    /// places, each keeping its width.
    fn swap_panes(&mut self) {
        if !self.shows_both() {
            return;
        }
        #[cfg(not(target_os = "linux"))]
        if let (Some(split), Some(bg)) = (self.side_by_side.as_mut(), &self.background) {
            split.left = if split.left == bg.id {
                self.active.id
            } else {
                bg.id
            };
        }
        #[cfg(target_os = "linux")]
        crate::swap_site_panes(&self.window);
        // The left pane's share becomes the right one's, so each site keeps
        // its width. GTK moved its divider itself; read back where it is.
        #[cfg(target_os = "linux")]
        if let Some(ratio) = crate::split_ratio(&self.window) {
            self.cfg.set_side_by_side_ratio(ratio);
        }
        let ratio = 1.0 - self.cfg.side_by_side().ratio;
        self.cfg.set_side_by_side_ratio(ratio);
        #[cfg(target_os = "linux")]
        crate::set_split_ratio(&self.window, ratio);
        self.layout();
        self.saver.request_save();
    }

    /// The `otherPane` shortcut: side by side, the other site becomes the
    /// active one, as a click in it would make it, and gets the keyboard.
    fn activate_other_pane(&mut self) {
        let Some(other) = self.background.as_ref().filter(|_| self.shows_both()) else {
            return;
        };
        self.activate(other.id);
        focus(&self.active.webview);
    }

    /// Settings → Page theme: save it, and switch the app's pages that are
    /// open (the settings window's, and a site view showing a Jellyfin
    /// page) without reloading them, which could send a form again.
    fn set_page_theme(&mut self, theme: crate::page_theme::PageTheme) {
        self.cfg.set_page_theme(theme);
        self.save_now();
        crate::page_theme::set_current(theme);
        let js = crate::page_theme::apply_js(theme);
        let site_views = self.views().map(|view| &view.webview);
        let settings = self.settings.as_ref().map(|(_, _, view)| view);
        for webview in site_views.chain(settings) {
            // Only the app's own pages: the theme attribute means nothing
            // to the sites, and could clash with theirs.
            if webview
                .url()
                .is_ok_and(|url| url.starts_with(jellyfin::PAGES_ORIGIN))
            {
                run_script(webview, &js);
            }
        }
    }

    /// A shortcut or media key was pressed.
    fn on_shortcut(&mut self, action: Action) {
        log::debug!(target: "shortcuts", "{action:?}");
        match action {
            Action::Player(cmd) => self.run_command(&cmd),
            Action::MiniPlayer => self.set_mini_player(self.mini.is_none()),
            Action::SideBySide => self.set_side_by_side(self.side_by_side.is_none()),
            Action::SwapPanes => self.swap_panes(),
            Action::OtherPane => self.activate_other_pane(),
            Action::ShowWindow => show_window(&self.window),
            Action::Open(platform) => self.open(platform, None),
        }
    }

    /// Switch the mini player on or off (tray or menu bar).
    fn set_mini_player(&mut self, on: bool) {
        if on == self.mini.is_some() {
            return;
        }
        if on {
            // From a fullscreen video, back to the window first.
            self.window.set_fullscreen(None);
            self.mini = Some(mini_player::enter(&self.window));
            show_window(&self.window);
        } else if let Some(restore) = self.mini.take() {
            mini_player::leave(&self.window, restore);
        }
        log::info!(target: "views", "mini player {}", if on { "on" } else { "off" });
        if let Some(bar) = &self.menu_bar {
            bar.set_visible(&self.window, !on);
        }
        if let Some(tray) = &self.tray {
            tray.show_mini_player(on);
        }
        // Only the view on screen is shown small; any other is reset.
        let on_screen_js = mini_player::page_js(on);
        let off_js = mini_player::page_js(false);
        for view in self.views() {
            let js = if view.id == self.active.id {
                &on_screen_js
            } else {
                &off_js
            };
            run_script(&view.webview, js);
        }
        // Side by side, the mini player shows the active site alone.
        self.layout();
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
            self.run_command(&PlayerCommand::PlayPause);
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
            MenuBarAction::Open(platform) => self.open(platform, None),
            MenuBarAction::ExtensionSettings(ext) => self.show_extension_settings(ext, target),
            MenuBarAction::Extension(ext, on) => self.set_extension(ext, on),
            MenuBarAction::BetterTtv(on) => self.set_betterttv(on),
            MenuBarAction::TwitchAdblock(on) => self.set_twitch_adblock(on),
            MenuBarAction::FilterLists(on) => self.set_filter_lists(on),
            MenuBarAction::KeepPlaying(on) => self.set_keep_playing(on),
            MenuBarAction::SpeedController(on) => {
                self.cfg.set_speed_controller(on);
                self.save_now();
                self.apply_speed_controller();
            }
            MenuBarAction::MiniPlayer => self.set_mini_player(true),
            MenuBarAction::SideBySide(on) => self.set_side_by_side(on),
            MenuBarAction::SwapPanes => self.swap_panes(),
            MenuBarAction::JellyfinServers => {
                self.open(Platform::Jellyfin, Some(jellyfin::SETUP_URL));
            }
            MenuBarAction::AddSites => {
                self.show_settings(Settings::Sites, &SettingsWindow::site_editor(), target);
            }
            MenuBarAction::Shortcuts => {
                let page = SettingsWindow::shortcut_editor();
                self.show_settings(Settings::Shortcuts, &page, target);
            }
            MenuBarAction::SiteVisible(platform, visible) => {
                self.set_site_visible(platform, visible);
            }
            MenuBarAction::SiteSpeedController(platform, on) => {
                if self.cfg.set_site_speed_controller(platform, on) {
                    self.save_now();
                    self.apply_speed_controller();
                }
            }
            MenuBarAction::SpeedOverlayCorner(corner) => {
                self.cfg.set_speed_overlay_corner(corner);
                self.save_now();
                self.apply_speed_controller();
            }
            MenuBarAction::PageTheme(theme) => self.set_page_theme(theme),
            MenuBarAction::Restart => self.restart_app(control_flow),
            MenuBarAction::YoutubeHide(part, hidden) => {
                let mut tweaks = self.cfg.youtube().tweaks;
                tweaks.set_hidden(part, hidden);
                self.set_youtube_tweaks(tweaks);
            }
            MenuBarAction::YoutubeQuality(quality) => {
                let tweaks = youtube_tweaks::Tweaks {
                    quality,
                    ..self.cfg.youtube().tweaks
                };
                self.set_youtube_tweaks(tweaks);
            }
            MenuBarAction::YoutubeTheme(theme) => {
                let tweaks = youtube_tweaks::Tweaks {
                    theme,
                    ..self.cfg.youtube().tweaks
                };
                self.set_youtube_tweaks(tweaks);
            }
        }
    }

    /// Settings → YouTube: save the tweaks and hand them to the open pages,
    /// which apply them at once (pages loaded later get them too).
    fn set_youtube_tweaks(&mut self, tweaks: youtube_tweaks::Tweaks) {
        self.cfg.set_youtube_tweaks(tweaks);
        self.saver.request_save();
        let js = youtube_tweaks::apply_js(&tweaks);
        for view in self.views() {
            run_script(&view.webview, &js);
        }
    }

    /// Settings → Keep playing when switching sites. Switched off, a site
    /// already kept in the background stops now.
    fn set_keep_playing(&mut self, on: bool) {
        self.cfg.set_keep_playing_across_sites(on);
        self.save_now();
        if !on
            && self.side_by_side.is_none()
            && let Some(old) = self.background.take()
        {
            log::info!(
                target: "views",
                "keeping sites switched off; closing {} in the background",
                old.now.platform.display_name()
            );
            self.show_now_playing();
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
            TrayAction::PlayPause => self.run_command(&PlayerCommand::PlayPause),
            TrayAction::Next => self.run_command(&PlayerCommand::Next),
            TrayAction::Previous => self.run_command(&PlayerCommand::Previous),
            TrayAction::Sleep(minutes) => self.set_sleep(minutes),
            TrayAction::MiniPlayer(on) => self.set_mini_player(on),
            TrayAction::Open(platform) => {
                self.open(platform, None);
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

    /// Tray → Sleep timer: start, restart or stop it.
    fn set_sleep(&mut self, minutes: Option<u32>) {
        self.sleep.set(minutes, Instant::now());
        match minutes {
            Some(m) => log::info!(target: "sleep", "pausing in {m} minutes"),
            None => log::info!(target: "sleep", "timer off"),
        }
        if let Some(tray) = &self.tray {
            tray.show_sleep(self.sleep.minutes());
        }
    }

    /// The sleep timer ran out: pause every site (the one on screen and
    /// one kept playing in the background), and show the timer as off.
    fn sleep_now(&self) {
        log::info!(target: "sleep", "time is up; pausing");
        let pause = PlayerCommand::Pause.to_js();
        for view in self.views() {
            run_script(&view.webview, &pause);
        }
        if let Some(tray) = &self.tray {
            tray.show_sleep(self.sleep.minutes());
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
    /// page with an explanation when none did. Only in a view that still
    /// shows Jellyfin; one the user has left meanwhile is not touched.
    fn on_jellyfin_connected(&self, server: Option<&url::Url>, resume: bool) {
        let Some(view) = self.views().find(|v| v.now.platform == Platform::Jellyfin) else {
            return;
        };
        let Some(server) = server else {
            log::warn!(target: "jellyfin", "no server address answered");
            load_url(
                &view.webview,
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
        load_url(&view.webview, jellyfin::rebase(last, server).as_str());
    }

    /// Bring `ext`'s settings window forward, or open it.
    fn show_extension_settings(
        &mut self,
        ext: extensions::Bundled,
        target: &EventLoopWindowTarget<UserEvent>,
    ) {
        let Some((_, id)) = self.extension_ids.iter().find(|(e, _)| *e == ext) else {
            log::warn!(
                target: "extensions",
                "{} is not installed (see the log above)",
                ext.display_name()
            );
            return;
        };
        let page = SettingsWindow::extension(ext, id);
        self.show_settings(Settings::Extension(ext), &page, target);
    }

    /// Bring the `which` settings window forward, or open it showing
    /// `page` (closing another settings window).
    fn show_settings(
        &mut self,
        which: Settings,
        page: &SettingsWindow,
        target: &EventLoopWindowTarget<UserEvent>,
    ) {
        if let Some((open, window, _)) = &self.settings
            && *open == which
        {
            show_window(window);
            return;
        }
        self.settings = open_settings(target, page, &self.cfg, &self.proxy, &mut self.web_context)
            .map(|(window, view)| (which, window, view));
    }

    /// Settings → Speed controls changed: the open pages show or hide the
    /// speed controls at once.
    fn apply_speed_controller(&self) {
        let js = crate::platform::speed_controller_apply_js(&self.cfg);
        for view in self.views() {
            run_script(&view.webview, &js);
        }
    }

    /// The Add sites window saved the user's sites: into config.json, for
    /// the next start.
    fn set_custom_sites(&mut self, sites: &[crate::platform::CustomSite]) {
        site_editor::set_sites(sites);
        if self.cfg.set_custom_sites(sites) {
            log::info!(target: "config", "{} site(s) of your own saved", sites.len());
            self.save_now();
        }
    }

    /// The Shortcuts window saved the keys: into config.json, and
    /// registered at once in place of the old ones. The window learns which
    /// keys could not be registered.
    fn set_shortcut_keys(&mut self, keys: std::collections::BTreeMap<String, String>) {
        if self.cfg.set_shortcut_keys(keys) {
            self.save_now();
        }
        let unregistered = self.shortcuts.apply(&self.proxy, self.cfg.shortcuts());
        shortcut_editor::set_keys(&self.cfg.shortcuts().keys, &unregistered);
    }

    /// Settings → a bundled extension's switch: install or enable it, or
    /// disable it, now. The YouTube views reload once WebView2 is done, so
    /// the change shows right away.
    fn set_extension(&mut self, ext: extensions::Bundled, on: bool) {
        log::info!(
            target: "extensions",
            "{} turned {}",
            ext.display_name(),
            if on { "on" } else { "off" }
        );
        self.cfg.set_extension(ext, on);
        self.save_now();
        if sponsorblock::RUNS_AS_SCRIPT {
            // No extensions here: SponsorBlock is a page script.
            match ext {
                extensions::Bundled::SponsorBlock => self.set_sponsorblock_script(on),
            }
            return;
        }
        if !on
            && self
                .settings
                .as_ref()
                .is_some_and(|(open, _, _)| *open == Settings::Extension(ext))
        {
            self.settings = None;
        }
        self.reload_youtube_after_sync = true;
        let wanted = wanted_extensions(&self.cfg, &config::data_dir());
        let proxy = self.proxy.clone();
        extensions::sync(&self.active.webview, wanted, move |installed| {
            let _ = proxy.send_event(UserEvent::ExtensionsReady(installed));
        });
    }

    /// Settings → SponsorBlock on YouTube where it is a page script: switch
    /// it in the open pages, and fetch the segments of the videos they show
    /// when it is switched on.
    fn set_sponsorblock_script(&self, on: bool) {
        let js = sponsorblock::set_enabled_js(on);
        for view in self.views() {
            run_script(&view.webview, &js);
            if on
                && view.now.platform == Platform::Youtube
                && let Some(media) = view.now.media.as_ref().filter(|m| !m.is_live)
            {
                self.fetch_sponsor_segments(view.id, media.id.clone());
            }
        }
    }

    /// Fetch the SponsorBlock segments of `video_id` on a background thread
    /// and hand them to view `view` ([`UserEvent::SponsorSegments`]). Only
    /// where SponsorBlock is a page script, and only while it is on.
    ///
    /// # Arguments
    ///
    /// * `view` - The view showing the video.
    /// * `video_id` - The YouTube video id.
    fn fetch_sponsor_segments(&self, view: ViewId, video_id: String) {
        let youtube = self.cfg.youtube();
        if !sponsorblock::RUNS_AS_SCRIPT || !youtube.sponsor_block {
            return;
        }
        let categories = youtube.sponsor_block_categories.clone();
        let proxy = self.proxy.clone();
        let spawned = std::thread::Builder::new()
            .name("sponsorblock".to_owned())
            .spawn(move || {
                let client = crate::http::UreqClient::default();
                match sponsorblock::segments(&client, &video_id, &categories) {
                    Ok(segments) => {
                        log::debug!(target: "sponsorblock", "{} segments", segments.len());
                        let _ = proxy.send_event(UserEvent::SponsorSegments {
                            view,
                            video_id,
                            segments,
                        });
                    }
                    Err(e) => log::warn!(target: "sponsorblock", "no segments: {e}"),
                }
            });
        if let Err(e) = spawned {
            log::warn!(target: "sponsorblock", "could not start a request: {e}");
        }
    }

    /// Settings → BetterTTV on Twitch. Switched on, it is loaded into the
    /// open Twitch pages (after downloading it, the first time); switched
    /// off, those pages reload without it.
    fn set_betterttv(&mut self, on: bool) {
        log::info!(target: "betterttv", "turned {}", if on { "on" } else { "off" });
        self.cfg.set_better_ttv(on);
        self.save_now();
        if !on {
            for view in self.views().filter(|v| v.now.platform == Platform::Twitch) {
                if let Err(e) = view.webview.reload() {
                    log::warn!(target: "betterttv", "could not reload Twitch: {e}");
                }
            }
        } else if self.betterttv.is_some() {
            self.load_betterttv_everywhere();
        } else if !self.betterttv_loading {
            self.betterttv_loading = true;
            start_betterttv_download(&config::data_dir(), &self.proxy);
        }
    }

    /// The BetterTTV download finished.
    fn on_betterttv_ready(&mut self, result: Result<String, String>) {
        self.betterttv_loading = false;
        match result {
            Ok(version) => {
                log::info!(target: "betterttv", "{version} ready");
                self.betterttv = Some(version);
                if self.cfg.twitch().better_ttv {
                    self.load_betterttv_everywhere();
                }
            }
            Err(e) => log::warn!(target: "betterttv", "not available: {e}"),
        }
    }

    /// Start BetterTTV in every open Twitch page.
    fn load_betterttv_everywhere(&self) {
        for view in self.views().filter(|v| v.now.platform == Platform::Twitch) {
            self.load_betterttv(&view.webview);
        }
    }

    /// Start BetterTTV in `webview`'s page, if it is switched on and
    /// downloaded. Does nothing on pages that are not Twitch's, or where it
    /// already runs.
    fn load_betterttv(&self, webview: &WebView) {
        if let Some(version) = self.betterttv.as_deref()
            && self.cfg.twitch().better_ttv
        {
            run_script(
                webview,
                &betterttv::loader_js(jellyfin::PAGES_ORIGIN, version),
            );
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
        let js = twitch_adblock::set_enabled_js(on);
        for view in self.views() {
            run_script(&view.webview, &js);
        }
    }

    /// Settings → Block ads with filter lists. The first time it is switched
    /// on, the lists are loaded and every site view is hooked up to them.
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
            Some(lists) if lists.set_enabled(on) => {
                for view in self.views() {
                    if let Some(hook) = &view.filter_hook {
                        if on {
                            hook.show(&view.webview);
                        } else {
                            hook.hide(&view.webview);
                        }
                    }
                }
            }
            Some(_) => {}
            None if on => {
                let lists = start_filter_lists(&self.cfg, &config::data_dir(), &self.proxy);
                let views = std::iter::once(&mut self.active).chain(self.background.as_mut());
                for view in views {
                    view.filter_hook = hook_filter_lists(&lists, &view.webview);
                }
                self.filter_lists = Some(lists);
            }
            None => {}
        }
        #[cfg(not(windows))]
        match &self.filter_lists {
            Some(lists) if lists.set_enabled(on) => {
                for view in self.views() {
                    if on {
                        lists.show(&view.webview);
                    } else {
                        lists.hide(&view.webview);
                    }
                }
            }
            Some(_) => {}
            None if on => {
                self.filter_lists = Some(start_filter_lists(
                    &self.cfg,
                    &config::data_dir(),
                    &self.proxy,
                ));
            }
            None => {}
        }
    }

    /// A second launch: open its URL, if any, and bring the window forward.
    fn on_second_instance(&mut self, args: &[String]) {
        if let Some(url) = url_from_args(args) {
            self.open_url(&url);
        }
        show_window(&self.window);
    }

    /// WebView2 finished installing the extensions: the start page can load
    /// (or, after a Settings switch, the YouTube pages reload).
    fn on_extensions_ready(&mut self, installed: extensions::Installed) {
        self.extension_ids = installed;
        if let Some(bar) = &self.menu_bar {
            let exts: Vec<extensions::Bundled> =
                self.extension_ids.iter().map(|(ext, _)| *ext).collect();
            bar.set_installed(&exts);
        }
        if let Some((url, _)) = self.pending_start.take() {
            load_url(&self.active.webview, &url);
        }
        if std::mem::take(&mut self.reload_youtube_after_sync) {
            for view in self.views().filter(|v| v.now.platform == Platform::Youtube) {
                if let Err(e) = view.webview.reload() {
                    log::warn!(target: "extensions", "could not reload YouTube: {e}");
                }
            }
        }
    }

    /// Run what is due (a debounced save, an overdue start page, the sleep
    /// timer), then sleep until the next deadline or until something
    /// happens.
    fn schedule_wake_up(&mut self, control_flow: &mut ControlFlow) {
        if self.saver.take_due() {
            self.save_now();
        }
        if self.sleep.take_due(Instant::now()) {
            self.sleep_now();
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
            load_url(&self.active.webview, &url);
        }
        if *control_flow != ControlFlow::Exit {
            let deadline = [
                self.saver.deadline(),
                self.pending_start.as_ref().map(|(_, d)| *d),
                self.sleep.deadline(),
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
        capture_zoom(&self.active.webview, &mut self.cfg);
        if self.side_by_side.is_some() {
            let other = self.background.as_ref().map(|bg| bg.now.platform);
            self.cfg.set_side_by_side(true, other);
            // GTK moves its divider itself; read back where it is.
            #[cfg(target_os = "linux")]
            if let Some(ratio) = crate::split_ratio(&self.window) {
                self.cfg.set_side_by_side_ratio(ratio);
            }
        }
        if let Err(e) = self.cfg.save() {
            log::error!(target: "config", "failed to save {}: {e}", Config::path().display());
        }
    }
}

/// What a new site view is hooked up to. Borrowed from [`App`] (or from
/// its parts, before it exists).
struct ViewHooks<'a> {
    /// Supplies the zoom.
    cfg: &'a Config,
    /// Wakes the event loop with the view's finished Twitch requests.
    #[cfg(windows)]
    proxy: &'a EventLoopProxy<UserEvent>,
    #[cfg(windows)]
    twitch_adblock: Option<&'a Arc<twitch_adblock::Engine>>,
    filter_lists: Option<&'a FilterLists>,
}

/// Give a freshly built web view the saved zoom and the ad blockers, and
/// wrap it as site view `id`, showing `platform`.
fn into_site_view(
    webview: WebView,
    id: ViewId,
    platform: Platform,
    hooks: &ViewHooks<'_>,
) -> SiteView {
    restore_zoom(&webview, hooks.cfg);
    #[cfg(target_os = "linux")]
    {
        crate::add_zoom_controls(&webview);
        crate::add_crash_recovery(&webview);
    }
    #[cfg(windows)]
    let twitch_interceptor = hooks.twitch_adblock.and_then(|engine| {
        let proxy = hooks.proxy.clone();
        twitch_adblock::webview::Interceptor::install(&webview, Arc::clone(engine), move |done| {
            let _ = proxy.send_event(UserEvent::TwitchAdblock(id, done));
        })
        .map_err(|e| log::error!(target: "twitch-adblock", "could not intercept requests: {e}"))
        .ok()
    });
    #[cfg(windows)]
    let filter_hook = hooks
        .filter_lists
        .and_then(|lists| hook_filter_lists(lists, &webview));
    #[cfg(not(windows))]
    if let Some(lists) = hooks.filter_lists {
        lists.show(&webview);
    }
    SiteView {
        #[cfg(windows)]
        twitch_interceptor,
        #[cfg(windows)]
        filter_hook,
        webview,
        id,
        now: NowPlaying::idle(platform),
        title: String::new(),
    }
}

/// Filter-list blocking: WebView2 asks the app about each request (Windows),
/// WebKitGTK applies a compiled content filter (Linux).
#[cfg(windows)]
type FilterLists = blocklist::webview::FilterLists;
#[cfg(not(windows))]
type FilterLists = blocklist::webkit::FilterLists;

/// Load the filter lists in the background; [`UserEvent::FilterListsReady`]
/// arrives when they are ready (on Linux, at each step until then).
///
/// # Arguments
///
/// * `cfg` - Supplies the list URLs.
/// * `app_data` - The app's data folder, where the engine is saved.
/// * `proxy` - Wakes the event loop once the lists are ready.
fn start_filter_lists(
    cfg: &Config,
    app_data: &Path,
    proxy: &EventLoopProxy<UserEvent>,
) -> FilterLists {
    let p = proxy.clone();
    FilterLists::start(cfg.filter_lists().lists.clone(), app_data, move || {
        let _ = p.send_event(UserEvent::FilterListsReady);
    })
}

/// Every bundled extension, with its unpacked folder when it is switched on
/// (`None` when off, or when unpacking failed, which is logged).
///
/// # Arguments
///
/// * `cfg` - Says which extensions are switched on.
/// * `app_data` - The app's data folder; they unpack into `extensions/`.
fn wanted_extensions(
    cfg: &Config,
    app_data: &Path,
) -> Vec<(extensions::Bundled, Option<extensions::Unpacked>)> {
    let root = app_data.join("extensions");
    extensions::Bundled::ALL
        .into_iter()
        .map(|ext| {
            // `bool::then` + `and_then`: `Some(folder)` only when switched on
            // and unpacked, like Python's `x if cond else None`.
            let folder = cfg
                .extension(ext)
                .then(|| extensions::unpack(&root, ext))
                .and_then(|result| {
                    result
                        .map_err(|e| {
                            log::error!(
                                target: "extensions",
                                "could not unpack {}: {e}",
                                ext.display_name()
                            );
                        })
                        .ok()
                });
            (ext, folder)
        })
        .collect()
}

/// Download (or update) BetterTTV on a background thread;
/// [`UserEvent::BetterTtvReady`] carries its version, or why it is not
/// available.
///
/// # Arguments
///
/// * `app_data` - The app's data folder, where it is kept.
/// * `proxy` - Wakes the event loop with the result.
fn start_betterttv_download(app_data: &Path, proxy: &EventLoopProxy<UserEvent>) {
    let dir = betterttv::install_dir(app_data);
    let thread_proxy = proxy.clone();
    // `move` hands `dir` and `thread_proxy` to the thread (Rust closures
    // borrow by default; a thread may outlive this function, so it must own
    // them).
    let spawned = std::thread::Builder::new()
        .name("betterttv".into())
        .spawn(move || {
            let result = betterttv::prepare(&crate::http::UreqClient::default(), &dir)
                .map_err(|e| e.to_string());
            let _ = thread_proxy.send_event(UserEvent::BetterTtvReady(result));
        });
    if let Err(e) = spawned {
        let reason = format!("could not start the download: {e}");
        let _ = proxy.send_event(UserEvent::BetterTtvReady(Err(reason)));
    }
}

/// Block `webview`'s requests with `lists`.
///
/// # Returns
///
/// The view's hook, or `None` if WebView2 refused it (logged); that view
/// then runs without filter lists.
#[cfg(windows)]
fn hook_filter_lists(
    lists: &blocklist::webview::FilterLists,
    webview: &WebView,
) -> Option<blocklist::webview::FilterHook> {
    lists
        .hook(webview)
        .map_err(|e| log::error!(target: "filter-lists", "could not intercept requests: {e}"))
        .ok()
}

/// Give `webview` the keyboard focus, logging a failure.
fn focus(webview: &WebView) {
    if let Err(e) = webview.focus() {
        log::warn!(target: "views", "could not focus a view: {e}");
    }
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
    /// The message comes from the view on screen, not a background one.
    on_screen: bool,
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
                // The user moved to another platform's site. The next start
                // opens the site on screen.
                state.now.platform = platform;
                state.now.media = None;
                if state.on_screen && state.cfg.set_platform(platform) {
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
        // Handled by `App::on_bridge` before it gets here.
        BridgeMessage::Clicked => {}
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

/// Linux: WebKitGTK reports the zoom level itself (wry has no getter).
#[cfg(target_os = "linux")]
fn capture_zoom(webview: &WebView, cfg: &mut Config) {
    use webkit2gtk::WebViewExt;
    use wry::WebViewExtUnix;
    cfg.set_zoom_factor(webview.webview().zoom_level());
}

/// Other systems: wry cannot read the zoom there, so keep the saved value.
#[cfg(not(any(windows, target_os = "linux")))]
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
                now: NowPlaying::idle(Platform::Youtube),
                cfg: Config::default(),
                saver: window::GeometrySaver::default(),
            }
        }

        /// Apply a message from the view on screen.
        fn apply(&mut self, platform: Platform, raw: &str) -> Option<bool> {
            self.apply_from(true, platform, raw)
        }

        fn apply_from(&mut self, on_screen: bool, platform: Platform, raw: &str) -> Option<bool> {
            let msg = BridgeMessage::parse(raw).expect("valid message");
            apply_bridge_message(
                msg,
                platform,
                &mut BridgeState {
                    now: &mut self.now,
                    cfg: &mut self.cfg,
                    saver: &mut self.saver,
                    twitch_adblock: None,
                    on_screen,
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
    fn a_background_view_does_not_change_the_start_site() {
        let mut fixture = BridgeFixture::new();

        fixture.apply_from(false, Platform::Twitch, r#"{"type":"ready"}"#);

        assert_eq!(fixture.now.platform, Platform::Twitch);
        assert_eq!(fixture.cfg.platform(), Platform::Youtube);
        assert!(fixture.saver.deadline().is_none());
    }

    #[test]
    fn ready_on_the_same_site_saves_nothing() {
        let mut fixture = BridgeFixture::new();

        fixture.apply(Platform::Youtube, r#"{"type":"ready"}"#);

        assert!(fixture.saver.deadline().is_none());
    }

    #[test]
    fn media_change_remembers_the_resume_url() {
        let mut fixture = BridgeFixture::new();

        fixture.apply(
            Platform::Youtube,
            r#"{"type":"media-changed","media":{"id":"abc","title":"T","channel":"C",
                "url":"https://www.youtube.com/watch?v=abc"}}"#,
        );

        assert_eq!(
            fixture.cfg.last_url(Platform::Youtube),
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

        fixture.apply(Platform::Youtube, r#"{"type":"play-state","paused":false}"#);
        let fullscreen = fixture.apply(Platform::Youtube, r#"{"type":"fullscreen","on":true}"#);

        assert!(!fixture.now.paused);
        assert_eq!(fullscreen, Some(true));
    }
}
