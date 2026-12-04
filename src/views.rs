//! The site web views, and which one plays when the user switches site.
//!
//! The window shows one [`SiteView`], the *active* one. Switching to
//! another site while it plays does not stop it: it is hidden and kept as
//! the *background* view, and the new site opens in a view of its own.
//! The background view is closed as soon as the active one starts playing,
//! so at most two views exist and only one of them plays. Opening the
//! background view's site again brings that view back, still playing.
//!
//! Side by side (src/split.rs), both views show and both may play: the
//! background one is never closed then, and a site opens in the active
//! view (or makes the other side active, if it has that site).
//!
//! The decisions are plain functions of each view's [`NowPlaying`]
//! ([`plan_open`], [`controls_background`]), so they are unit tested
//! without a window.

use crate::bridge::MediaInfo;
use crate::platform::Platform;
use wry::WebView;

/// Tells the views apart in the events they send. A newtype (a struct
/// wrapping one value) so it cannot be mixed up with other numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewId(u32);

impl ViewId {
    /// The id of the first view.
    pub const FIRST: ViewId = ViewId(0);

    /// The id after this one.
    pub fn next(self) -> ViewId {
        ViewId(self.0.wrapping_add(1))
    }
}

/// What a view's page last reported.
#[derive(Debug, Clone, PartialEq)]
pub struct NowPlaying {
    pub platform: Platform,
    pub media: Option<MediaInfo>,
    pub paused: bool,
}

impl NowPlaying {
    /// Nothing loaded yet on `platform`.
    pub fn idle(platform: Platform) -> Self {
        Self {
            platform,
            media: None,
            paused: true,
        }
    }

    /// Something is loaded and not paused.
    pub fn is_playing(&self) -> bool {
        self.media.is_some() && !self.paused
    }
}

/// One site web view and what belongs to it.
///
/// Rust drops fields in the order they are declared, so the WebView2 hooks
/// go before the web view they are attached to.
pub struct SiteView {
    /// Answers Twitch's video requests in this view.
    #[cfg(windows)]
    pub twitch_interceptor: Option<crate::twitch_adblock::webview::Interceptor>,
    /// Filter-list blocking in this view.
    #[cfg(windows)]
    pub filter_hook: Option<crate::blocklist::webview::FilterHook>,
    pub webview: WebView,
    pub id: ViewId,
    pub now: NowPlaying,
    /// The page title, for the window when this view is shown.
    pub title: String,
}

/// What opening a site does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenPlan {
    /// Load it in the active view (nothing plays there, or it is the same
    /// site).
    Navigate,
    /// Show the background view, which has this site. The active view
    /// becomes the background view if it plays, and is closed otherwise.
    SwapIn,
    /// The active view plays another site: keep it as the background view
    /// (closing the older one) and open the site in a new view.
    NewView,
}

/// Decide what opening `target` does.
///
/// # Arguments
///
/// * `target` - The site to open.
/// * `active` - The shown view's state.
/// * `background` - The background view's state, if there is one.
/// * `keep_playing` - `options.keepPlayingAcrossSites`; when off, a playing
///   site is replaced like any other.
/// * `side_by_side` - Both views show: the site opens in one of them, as
///   a third view would have no place.
///
/// # Returns
///
/// The plan; see [`OpenPlan`].
pub fn plan_open(
    target: Platform,
    active: &NowPlaying,
    background: Option<&NowPlaying>,
    keep_playing: bool,
    side_by_side: bool,
) -> OpenPlan {
    if active.platform != target && background.is_some_and(|b| b.platform == target) {
        OpenPlan::SwapIn
    } else if keep_playing && !side_by_side && active.platform != target && active.is_playing() {
        OpenPlan::NewView
    } else {
        OpenPlan::Navigate
    }
}

/// Whether play/pause, next and previous (tray, media keys) go to the
/// background view: it is the one kept for playing, unless the shown view
/// plays now.
///
/// # Arguments
///
/// * `active` - The shown view's state.
/// * `background` - The background view's state, if there is one.
pub fn controls_background(active: &NowPlaying, background: Option<&NowPlaying>) -> bool {
    background.is_some() && !active.is_playing()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing(platform: Platform) -> NowPlaying {
        NowPlaying {
            platform,
            media: Some(MediaInfo::default()),
            paused: false,
        }
    }

    #[test]
    fn a_site_that_is_not_playing_is_replaced() {
        let active = NowPlaying::idle(Platform::Youtube);

        assert_eq!(
            plan_open(Platform::Twitch, &active, None, true, false),
            OpenPlan::Navigate
        );
    }

    #[test]
    fn a_playing_site_is_kept_while_another_opens() {
        let active = playing(Platform::Youtube);

        assert_eq!(
            plan_open(Platform::Twitch, &active, None, true, false),
            OpenPlan::NewView
        );
        // The same site's home page replaces it, as before.
        assert_eq!(
            plan_open(Platform::Youtube, &active, None, true, false),
            OpenPlan::Navigate
        );
    }

    #[test]
    fn switched_off_a_playing_site_is_replaced() {
        let active = playing(Platform::Youtube);

        assert_eq!(
            plan_open(Platform::Twitch, &active, None, false, false),
            OpenPlan::Navigate
        );
    }

    #[test]
    fn the_kept_site_comes_back_instead_of_reloading() {
        let active = NowPlaying::idle(Platform::Twitch);
        let background = playing(Platform::Youtube);

        assert_eq!(
            plan_open(Platform::Youtube, &active, Some(&background), true, false),
            OpenPlan::SwapIn
        );
        assert_eq!(
            plan_open(Platform::Kick, &active, Some(&background), true, false),
            OpenPlan::Navigate
        );
    }

    #[test]
    fn side_by_side_a_site_opens_in_one_of_the_two_views() {
        let active = playing(Platform::Youtube);
        let background = playing(Platform::Twitch);

        assert_eq!(
            plan_open(Platform::Kick, &active, Some(&background), true, true),
            OpenPlan::Navigate
        );
        assert_eq!(
            plan_open(Platform::Twitch, &active, Some(&background), true, true),
            OpenPlan::SwapIn
        );
    }

    #[test]
    fn controls_go_to_whichever_view_plays() {
        let background = playing(Platform::Youtube);

        assert!(controls_background(
            &NowPlaying::idle(Platform::Twitch),
            Some(&background)
        ));
        assert!(!controls_background(
            &playing(Platform::Twitch),
            Some(&background)
        ));
        assert!(!controls_background(
            &NowPlaying::idle(Platform::Twitch),
            None
        ));
    }

    #[test]
    fn view_ids_differ() {
        assert_ne!(ViewId::FIRST, ViewId::FIRST.next());
    }
}
