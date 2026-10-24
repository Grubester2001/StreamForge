//! Settings of the Twitch ad blocker: `"twitch": { "adblock": { ... } }` in
//! config.json.
//!
//! Every field is a setting of TwitchAdSolutions' `vaft` script
//! (`declareOptions()`), with the same default. The original name is noted
//! on each field. Fields marked *page* are used by
//! src/platform/twitch/adblock.js; the rest by the Rust engine.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Options {
    /// Master switch. Also toggled from the menu bar (Settings → Block
    /// Twitch ads) while the app runs.
    pub enabled: bool,

    /// `BackupPlayerTypes`: player types whose streams are tried, in order,
    /// when the normal stream shows an ad. Twitch often serves these without
    /// ads. "embed" and "popout" are source quality, "autoplay" 360p.
    pub backup_player_types: Vec<String>,

    /// `FallbackPlayerType`: used when every backup also has ads.
    pub fallback_player_type: String,

    /// `ForceAccessTokenPlayerType` (*page*): the player type the page's
    /// own requests are switched to. Empty = leave them alone.
    pub force_access_token_player_type: String,

    /// `SkipPlayerReloadOnHevc`: do not reload the player for streams with
    /// 2K/4K (HEVC) qualities.
    pub skip_player_reload_on_hevc: bool,

    /// `AlwaysReloadPlayerOnAd`: reload the player when an ad starts.
    pub always_reload_player_on_ad: bool,

    /// `ReloadPlayerAfterAd`: reload the player when the ad ends (otherwise
    /// pause/play).
    pub reload_player_after_ad: bool,

    /// `PlayerReloadMinimalRequestsTime` (ms): right after a player reload,
    /// try only one backup type for this long, to keep loading fast.
    pub player_reload_minimal_requests_time: u64,

    /// `PlayerReloadMinimalRequestsPlayerIndex`: the backup type used then
    /// (index into `backupPlayerTypes`; 2 = "autoplay").
    pub player_reload_minimal_requests_player_index: usize,

    /// `IsAdStrippingEnabled`: replace ad segments that still get through
    /// with a blank video.
    pub ad_stripping: bool,

    /// `PlayerBufferingFix` (*page*): pause/play the player when it gets
    /// stuck buffering.
    pub player_buffering_fix: bool,
    /// `PlayerBufferingDelay` (*page*, ms): how often to check.
    pub player_buffering_delay: u64,
    /// `PlayerBufferingSameStateCount` (*page*): unchanged checks before acting.
    pub player_buffering_same_state_count: u32,
    /// `PlayerBufferingDangerZone` (*page*, s): buffer left below which the
    /// playback position is ignored.
    pub player_buffering_danger_zone: f64,
    /// `PlayerBufferingDoPlayerReload` (*page*): reload instead of pause/play.
    pub player_buffering_do_player_reload: bool,
    /// `PlayerBufferingMinRepeatDelay` (*page*, ms): minimum time between fixes.
    pub player_buffering_min_repeat_delay: u64,
    /// `PlayerBufferingPrerollCheckEnabled` (*page*).
    pub player_buffering_preroll_check_enabled: bool,
    /// `PlayerBufferingPrerollCheckOffset` (*page*, s).
    pub player_buffering_preroll_check_offset: f64,

    /// `ClientID`: Twitch's public web client id, sent with the backup
    /// stream requests. Replaced by the page's own id when it sends one.
    pub client_id: String,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            enabled: true,
            backup_player_types: vec!["embed".into(), "popout".into(), "autoplay".into()],
            fallback_player_type: "embed".into(),
            force_access_token_player_type: "popout".into(),
            skip_player_reload_on_hevc: false,
            always_reload_player_on_ad: false,
            reload_player_after_ad: true,
            player_reload_minimal_requests_time: 1500,
            player_reload_minimal_requests_player_index: 2,
            ad_stripping: true,
            player_buffering_fix: true,
            player_buffering_delay: 600,
            player_buffering_same_state_count: 3,
            player_buffering_danger_zone: 1.0,
            player_buffering_do_player_reload: false,
            player_buffering_min_repeat_delay: 8000,
            player_buffering_preroll_check_enabled: false,
            player_buffering_preroll_check_offset: 5.0,
            client_id: "kimne78kx3ncx6brgo4mv6wki5h1ko".into(),
            extra: Map::new(),
        }
    }
}
