//! YouTube's tweaks: the preferred video quality, a dark or black theme, and
//! hiding parts of the page (Shorts, Playables, the AI features, promotions,
//! the voice search button, comments, end-screen cards, the chat replay,
//! ambient mode, the video's last frame).
//!
//! They replaced the bundled ImprovedTube extension in 2.0.0: a page script
//! (src/platform/youtube/tweaks.js) does the few things the app used it
//! for, the same on Windows and Linux, where WebKitGTK runs no extensions.
//!
//! The settings are part of config.json's `youtube` section ([`Tweaks`]),
//! are switched under **Settings → YouTube**, and apply at once:
//! [`apply_js`] hands the new settings to the open pages.

use serde::{Deserialize, Serialize};

/// The video quality to play at: the best the video has, up to this one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Quality {
    /// YouTube's own choice, by window size and connection.
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "hd2160")]
    Hd2160,
    #[serde(rename = "hd1440")]
    Hd1440,
    #[serde(rename = "hd1080")]
    Hd1080,
    #[serde(rename = "hd720")]
    Hd720,
    #[serde(rename = "large")]
    Sd480,
}

impl Quality {
    /// Every choice, in menu order.
    pub const ALL: [Quality; 6] = [
        Quality::Auto,
        Quality::Hd2160,
        Quality::Hd1440,
        Quality::Hd1080,
        Quality::Hd720,
        Quality::Sd480,
    ];

    /// The menu entry's label.
    pub fn label(self) -> &'static str {
        match self {
            Quality::Auto => "Auto",
            Quality::Hd2160 => "2160p (4K)",
            Quality::Hd1440 => "1440p",
            Quality::Hd1080 => "1080p",
            Quality::Hd720 => "720p",
            Quality::Sd480 => "480p",
        }
    }
}

/// YouTube's colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// As set in YouTube's own appearance setting.
    #[default]
    Youtube,
    /// YouTube's dark theme.
    Dark,
    /// The dark theme with black instead of grey.
    Black,
}

impl Theme {
    /// Every choice, in menu order.
    pub const ALL: [Theme; 3] = [Theme::Youtube, Theme::Dark, Theme::Black];

    /// The menu entry's label.
    pub fn label(self) -> &'static str {
        match self {
            Theme::Youtube => "YouTube's own",
            Theme::Dark => "Dark",
            Theme::Black => "Black",
        }
    }
}

/// A part of YouTube's pages the tweaks can hide.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hide {
    /// The Shorts shelves on the home page, in search and beside videos.
    Shorts,
    /// The Playables (games) shelf on the home page.
    Playables,
    /// The AI summary under a video and the "Ask YouTube" button in the
    /// search box.
    Ai,
    /// Sponsored videos, banners, "Includes paid promotion", "View
    /// products", the merch shelf and YouTube Premium pop-ups.
    Promotions,
    /// The microphone button beside the search box.
    VoiceSearch,
    /// The comments under a video.
    Comments,
    /// The videos and channels laid over the end of a video, and the info
    /// cards' teaser and button.
    EndCards,
    /// The chat beside a past live stream (a stream that is live keeps it).
    ChatReplay,
    /// Ambient mode: the glow of the video's colours around the player in
    /// the dark theme.
    Ambient,
    /// The last frame left behind the end screen when a video ends.
    EndFrame,
}

impl Hide {
    /// Every part, in menu order.
    pub const ALL: [Hide; 10] = [
        Hide::Shorts,
        Hide::Playables,
        Hide::Ai,
        Hide::Promotions,
        Hide::VoiceSearch,
        Hide::Comments,
        Hide::EndCards,
        Hide::ChatReplay,
        Hide::Ambient,
        Hide::EndFrame,
    ];

    /// The menu entry's label.
    pub fn label(self) -> &'static str {
        match self {
            Hide::Shorts => "Hide Shorts",
            Hide::Playables => "Hide Playables",
            Hide::Ai => "Hide AI (summary, Ask YouTube)",
            Hide::Promotions => "Hide promotions",
            Hide::VoiceSearch => "Hide voice search",
            Hide::Comments => "Hide comments",
            Hide::EndCards => "Hide end-screen cards",
            Hide::ChatReplay => "Hide chat replay",
            Hide::Ambient => "Hide ambient mode",
            Hide::EndFrame => "Hide the last frame",
        }
    }
}

/// The tweaks' settings, in config.json's `youtube` section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Tweaks {
    pub quality: Quality,
    pub theme: Theme,
    pub hide_shorts: bool,
    pub hide_playables: bool,
    pub hide_ai: bool,
    pub hide_promotions: bool,
    pub hide_voice_search: bool,
    pub hide_comments: bool,
    pub hide_end_cards: bool,
    pub hide_chat_replay: bool,
    pub hide_ambient: bool,
    pub hide_end_frame: bool,
}

impl Default for Tweaks {
    /// YouTube as it is, less the promotions (the app blocks ads too).
    fn default() -> Self {
        Self {
            quality: Quality::Auto,
            theme: Theme::Youtube,
            hide_shorts: false,
            hide_playables: false,
            hide_ai: false,
            hide_promotions: true,
            hide_voice_search: false,
            hide_comments: false,
            hide_end_cards: false,
            hide_chat_replay: false,
            hide_ambient: false,
            hide_end_frame: false,
        }
    }
}

impl Tweaks {
    /// Whether `part` is hidden.
    ///
    /// # Arguments
    ///
    /// * `part` - The part of the page.
    pub fn hides(&self, part: Hide) -> bool {
        *self.hide_field(part)
    }

    /// Hide `part` or show it again.
    ///
    /// # Arguments
    ///
    /// * `part` - The part of the page.
    /// * `hidden` - Hide (`true`) or show (`false`) it.
    pub fn set_hidden(&mut self, part: Hide, hidden: bool) {
        // `*` writes through the `&mut bool` the helper returns, like
        // assigning to an attribute picked by name in Python.
        *self.hide_field_mut(part) = hidden;
    }

    fn hide_field(&self, part: Hide) -> &bool {
        match part {
            Hide::Shorts => &self.hide_shorts,
            Hide::Playables => &self.hide_playables,
            Hide::Ai => &self.hide_ai,
            Hide::Promotions => &self.hide_promotions,
            Hide::VoiceSearch => &self.hide_voice_search,
            Hide::Comments => &self.hide_comments,
            Hide::EndCards => &self.hide_end_cards,
            Hide::ChatReplay => &self.hide_chat_replay,
            Hide::Ambient => &self.hide_ambient,
            Hide::EndFrame => &self.hide_end_frame,
        }
    }

    fn hide_field_mut(&mut self, part: Hide) -> &mut bool {
        match part {
            Hide::Shorts => &mut self.hide_shorts,
            Hide::Playables => &mut self.hide_playables,
            Hide::Ai => &mut self.hide_ai,
            Hide::Promotions => &mut self.hide_promotions,
            Hide::VoiceSearch => &mut self.hide_voice_search,
            Hide::Comments => &mut self.hide_comments,
            Hide::EndCards => &mut self.hide_end_cards,
            Hide::ChatReplay => &mut self.hide_chat_replay,
            Hide::Ambient => &mut self.hide_ambient,
            Hide::EndFrame => &mut self.hide_end_frame,
        }
    }
}

/// The settings as the page script reads them: [`Tweaks`] plus `stamp`,
/// when they were made (milliseconds since 1970), so the page can tell
/// them from a newer copy it was given since.
#[derive(Serialize)]
struct Stamped<'a> {
    #[serde(flatten)]
    tweaks: &'a Tweaks,
    stamp: u128,
}

/// tweaks.js with `tweaks` written in, stamped now.
///
/// # Arguments
///
/// * `tweaks` - The settings at startup.
///
/// # Returns
///
/// The script's source.
pub fn page_script(tweaks: &Tweaks) -> String {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis());
    page_script_at(tweaks, stamp)
}

/// [`page_script`] with a given stamp, for the tests.
fn page_script_at(tweaks: &Tweaks, stamp: u128) -> String {
    // JSON is also a valid JavaScript object literal.
    let settings =
        serde_json::to_string(&Stamped { tweaks, stamp }).expect("plain fields always serialise");
    include_str!("platform/youtube/tweaks.js").replacen("__SETTINGS__", &settings, 1)
}

/// JavaScript that hands new settings to an open YouTube page (a no-op on
/// other sites).
///
/// # Arguments
///
/// * `tweaks` - The settings now.
pub fn apply_js(tweaks: &Tweaks) -> String {
    let settings = serde_json::to_string(tweaks).expect("plain fields always serialise");
    format!("window.__appYoutubeTweaks?.apply({settings});")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_written_into_the_script() {
        let tweaks = Tweaks {
            quality: Quality::Hd1440,
            theme: Theme::Black,
            ..Tweaks::default()
        };

        let script = page_script_at(&tweaks, 42);

        assert!(!script.contains("__SETTINGS__"));
        assert!(script.contains(r#""quality":"hd1440","theme":"black""#));
        assert!(script.contains(r#""stamp":42}"#));
    }

    #[test]
    fn apply_reaches_only_pages_that_have_the_script() {
        let js = apply_js(&Tweaks::default());

        assert!(js.starts_with("window.__appYoutubeTweaks?.apply({"));
        assert!(js.contains(r#""hidePromotions":true"#));
        assert!(!js.contains("stamp"));
    }

    #[test]
    fn each_part_has_its_own_switch() {
        let mut tweaks = Tweaks {
            hide_promotions: false,
            ..Tweaks::default()
        };

        for (i, part) in Hide::ALL.into_iter().enumerate() {
            tweaks.set_hidden(part, true);
            let hidden = Hide::ALL.iter().filter(|&&p| tweaks.hides(p)).count();
            assert_eq!(hidden, i + 1, "{part:?}");
        }
    }

    #[test]
    fn quality_and_theme_use_the_players_names() {
        let json = serde_json::to_value(Tweaks {
            quality: Quality::Sd480,
            theme: Theme::Youtube,
            ..Tweaks::default()
        })
        .expect("serialises");

        assert_eq!(json["quality"], "large");
        assert_eq!(json["theme"], "youtube");
        let back: Tweaks = serde_json::from_value(json).expect("deserialises");
        assert_eq!(back.quality, Quality::Sd480);
    }
}
