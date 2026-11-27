# Duostream

A Rust desktop app for watching **YouTube** videos and **Twitch** live
streams. Built on the architecture of [`ai_youtube_music`](../ai_youtube_music).

```
cargo run            # debug build, logs to the console and the log file, devtools enabled
cargo run --release  # release build, no console window
cargo test           # unit tests (config, platforms, bridge, link routing, ...)
cargo bench          # benchmarks of the Twitch ad blocker's hot paths
```

Requires Windows 10/11 with the WebView2 Runtime (preinstalled on Windows 11).
The finished program is `target\release\duostream.exe` (about 7.5 MB,
with the bundled ImprovedTube extension inside).

To publish a release, set the version in `Cargo.toml`, give it a dated
section in `CHANGELOG.md`, and push a tag such as `v1.2.0`. The Release
workflow checks that the three agree, runs the tests, builds the app and
attaches it to a GitHub release with that changelog section as its notes.

## Features

- YouTube and Twitch in a native window (WebView2). Sign-in, subscriptions,
  follows, chat, quality, captions and Shorts work, because they are the real sites.
- **Switch sites** with the **YouTube | Twitch** menu bar at the top of the
  window, or the tray's "Open YouTube" / "Open Twitch". The app reopens the
  site you used last.
- **Fullscreen video covers the screen.** The player's fullscreen button
  (or `f`) also makes the window fullscreen and hides the menu bar. Esc
  exits both.
- **Tray icon**: left-click shows/hides the window. The right-click menu has
  Play/Pause, Next, Previous, Open YouTube, Open Twitch, Show, Restart and
  Quit. The tooltip shows "YouTube: Channel - Title" or "Twitch: Streamer -
  Stream title", and the icon turns grey when paused. Closing the window
  quits the app. Set `closeToTray` to make the X button hide the window
  instead, with **audio still playing**; then use the tray's Quit to exit.
- **YouTube ad blocking** (on by default), ported from ai_youtube_music: removes the
  ad entries from YouTube's player data so the player never schedules them.
- **Twitch ad blocking** (on by default; **menu bar → Settings → Block
  Twitch ads** switches it live): a Rust port of
  [TwitchAdSolutions](https://github.com/pixeltris/TwitchAdSolutions)'
  `vaft` script. When an ad starts, the stream is swapped for an ad-free
  copy, and a "Blocking ads" notice shows over the player. See
  [Twitch ad blocking](#twitch-ad-blocking) below.
- **ImprovedTube** (on by default): the
  [ImprovedTube](https://github.com/code-charity/youtube) browser extension
  runs on YouTube, unmodified, as it does in Chrome or Edge. Its buttons
  appear under the player, and **Settings → ImprovedTube…** opens its
  settings (themes, player, shortcuts, playlist, channel, blocklist, ...).
  See [ImprovedTube](#improvedtube) below.
- **Media keys** (Play/Pause, Next, Previous) work system-wide.
- **Links to other sites open in your default browser**. Google and
  Twitch sign-in stay in the app.
- **Open a video or stream from the command line**:
  `duostream.exe https://youtu.be/jNQXAC9IVRw` or
  `duostream.exe https://www.twitch.tv/somechannel`. If the app is
  already running, the link opens in that window.
- Window size, position, maximized state and zoom (Ctrl+scroll, Ctrl+=/-/0)
  are remembered between runs.
- Only one copy of the app runs at a time.

### What the controls do on each site

| Control | YouTube | Twitch |
|---|---|---|
| Play/Pause | ✓ | ✓ (live, past broadcasts, clips) |
| Next / Previous | next / previous in a playlist (Previous goes back a page outside one); next / previous Short | — (Twitch has no queue) |
| Tray tooltip | channel - video title | streamer - stream or video title |

## Configuration

`%APPDATA%\duostream\config.json` is created on first exit.
Unknown keys are preserved. **Quit the app before editing it**, or your
changes are overwritten when the app saves on exit.

```jsonc
{
  "platform": "youtube",             // site to open on start; follows the last one used
  "options": {
    "tray": true,                    // tray icon with playback controls
    "closeToTray": false,            // true = X hides to tray, video keeps playing
    "appVisible": true,              // false = start hidden in the tray
    "alwaysOnTop": false,            // picture-in-picture-like corner window
    "trayClickPlayPause": false,
    "resumeOnStart": false,          // reopen the last video / stream on start
    "disableHardwareAcceleration": false,
    "proxy": "",                     // e.g. "socks5://127.0.0.1:1080"
    "overrideUserAgent": false,      // try this if Google sign-in refuses the app
    "customWindowTitle": "My Player",// optional; default follows the page title
    "zoomFactor": 1.0
  },
  "shortcuts": { "mediaKeys": true },
  "youtube": {
    "lastUrl": "https://www.youtube.com/watch?v=...",  // updated automatically
    "adblock": true,                 // strip ads from YouTube's player data
    "improvedTube": true             // run the bundled ImprovedTube extension
  },
  "twitch": {
    "lastUrl": "https://www.twitch.tv/somechannel",    // updated automatically
    "adblock": {
      "enabled": true,                                  // also: menu bar → Settings
      "backupPlayerTypes": ["embed", "popout", "autoplay"],
      "fallbackPlayerType": "embed",
      "forceAccessTokenPlayerType": "popout",
      "reloadPlayerAfterAd": true,
      "adStripping": true,
      "playerBufferingFix": true
      // ...and the rest of the script's settings, see below
    }
  }
}
```

Login cookies, the WebView2 cache and ImprovedTube's own settings live in
`%LOCALAPPDATA%\duostream\webview`.

Up to version 1.0.1 the app was called `ai_youtube_twitch`. On first start,
Duostream moves the old `ai_youtube_twitch` folders to the new names, unless
`duostream` folders already exist.

### Logs

The app writes warnings, errors and notable events (extensions installed,
Twitch ads blocked, ...) to `%LOCALAPPDATA%\duostream\logs\app.log`.
Attach it to bug reports. At startup a log of 1 MiB or more is moved to
`app.log.1`, so at most two files are kept.

The level is `info` by default. To change it, set the `DUOSTREAM_LOG`
environment variable to `error`, `warn`, `info`, `debug`, `trace` or `off`
before starting the app. At `debug`, the titles of what you watch are logged
too.

## Twitch ad blocking

A port of TwitchAdSolutions' `vaft` user script (version 37.0.0). Twitch
inserts ads into the video stream on its servers, so they cannot be
filtered out of the page like YouTube's. Instead:

1. Twitch's video player fetches *playlists* (lists of 2-second video
   segments) every couple of seconds. The app intercepts those requests in
   WebView2 and answers them itself, from Rust.
2. When a playlist contains an ad, Rust asks Twitch for the same stream as
   a different kind of player (`embed`, `popout`, `autoplay`), which Twitch
   usually serves without ads, and gives the player that playlist instead.
3. Ad segments that still get through are answered with a blank video.
4. When the ad ends, the player is reloaded back onto the normal stream.

| File | Ports |
|---|---|
| [src/twitch_adblock/engine.rs](src/twitch_adblock/engine.rs) | `processM3U8`, the master-playlist hook, `getAccessToken`, the backup-stream loop |
| [src/twitch_adblock/m3u8.rs](src/twitch_adblock/m3u8.rs) | `parseAttributes`, `stripAdSegments`, `getStreamUrlForResolution`, server time, the HEVC swap (unit-tested) |
| [src/twitch_adblock/options.rs](src/twitch_adblock/options.rs) | `declareOptions`: every setting, with its original name and default |
| [src/twitch_adblock/webview.rs](src/twitch_adblock/webview.rs) | replaces the script's Web Worker hijack: WebView2 request interception |
| [src/twitch_adblock/http.rs](src/twitch_adblock/http.rs) | (new) the network, behind a trait so the engine is tested against a scripted fake Twitch |
| [src/twitch_adblock/pool.rs](src/twitch_adblock/pool.rs) | (new) the four worker threads that make the blocking requests |
| [src/platform/twitch/adblock.js](src/platform/twitch/adblock.js) | the page-side parts: API header capture, `popout` player type, player reload, banner, buffering fix |

**Changing it**: every setting is in `config.json` under `twitch.adblock`
(field docs in [options.rs](src/twitch_adblock/options.rs)). The logic
lives in [engine.rs](src/twitch_adblock/engine.rs), and each Rust function
names the original function it replaces, so upstream updates can be compared
side by side.

**Testing without waiting for an ad**: start the app with the environment
variable `DUOSTREAM_SIMULATE_ADS=1` (the original's `simulateAds(1)`).
Every playlist is then treated as an ad, so the backup-stream path, the
banner and the player reloads all run on any live stream.

```powershell
$env:DUOSTREAM_SIMULATE_ADS = "1"; cargo run
```

Not ported: the script's debug helper `allSegmentsAreAdSegments`. One
small fix: the original meant to blank out the ad click-tracking URLs in
the playlists, but never stored the change; the port does.

## ImprovedTube

The extension's files live in [extensions/improvedtube](extensions/improvedtube)
and are compiled into the `.exe` (see [build.rs](build.rs)). On first run,
and whenever those files change, the app unpacks them to
`%LOCALAPPDATA%\duostream\extensions\improvedtube` and installs them
into WebView2 ([src/extensions.rs](src/extensions.rs)). The extension runs
exactly as in a browser: its content scripts on youtube.com, its background
service worker, and its settings page, which opens in a small window from
the menu bar. Changes made there apply to the YouTube page immediately.

- **Turning it off**: quit the app, set `"improvedTube": false`, restart.
  The extension is *disabled*, not removed, so its settings come back
  when you turn it on again.
- **Updating it**: download the repository again and replace the files in
  `extensions/improvedtube` (see [extensions/README.md](extensions/README.md)),
  then rebuild. The app reinstalls it on the next start and keeps its
  settings.
- **Not available in WebView2**: the toolbar button and its right-click
  menu (there is no toolbar; Settings → ImprovedTube… replaces it), the side
  panel, and **exporting settings to a file** (WebView2 has no `downloads`
  API). Everything that runs on the YouTube page works.
- **License**: ImprovedTube's own license applies to the files in
  `extensions/improvedtube` (see its `LICENSE`; contributions are under GNU
  AGPL-3.0). Keep that in mind if you distribute the app.

## How it works

```
 ┌──────────── Rust (one thread) ─────────────────┐        ┌──── WebView2 page ───────────────┐
 │ menu_bar.rs / tray.rs / media_keys.rs / ...    │        │                                  │
 │        ──► UserEvent ──► main.rs event loop    │ eval   │ platform/<site>/bridge.js        │
 │   PlayerCommand::to_js ────────────────────────┼───────▶│  window.__appBridge.run(...)     │
 │   on_bridge_message ◀── BridgeMessage (JSON) ──┼────────│  window.ipc.postMessage(...)     │
 └────────────────────────────────────────────────┘        └──────────────────────────────────┘
```

The app does not download video itself. It remote-controls the site's own
player through an injected script, as ai_youtube_music does for
music.youtube.com. Each site has its own `bridge.js`, but all of them accept
the same commands and send the same messages. The tray, media keys and
config code never need to know which site is open.

- **YouTube**: the page's `#movie_player` / `#shorts-player` element *is*
  YouTube's player API (`playVideo()`, `getVideoData()`, ...).
- **Twitch** has no public player object. Its React component tree passes
  the real player (`mediaPlayerInstance`: `play()`, `pause()`,
  `setVolume()`, `seekTo()`, ...) down as a prop, and the bridge finds it
  there. That is an internal detail of Twitch, so each command falls back
  to clicking Twitch's own buttons if it ever moves.

| File | Purpose |
|---|---|
| [src/main.rs](src/main.rs) | wiring, event loop, web view setup, link routing |
| [src/platform/mod.rs](src/platform/mod.rs) | **the platform abstraction**: hosts, home URL, scripts per site |
| [src/platform/youtube/bridge.js](src/platform/youtube/bridge.js) | drives/observes YouTube's player |
| [src/platform/youtube/adblock.js](src/platform/youtube/adblock.js) | "In player" ad blocking, on by default (from ai_youtube_music) |
| [src/platform/twitch/bridge.js](src/platform/twitch/bridge.js) | drives/observes Twitch's player (live, past broadcasts, clips) |
| [src/bridge.rs](src/bridge.rs) | page → Rust messages (`ready`, `media-changed`, `play-state`, `fullscreen`) |
| [src/player.rs](src/player.rs) | Rust → page commands (`play`, `togglePlay`, `next`, `seekBy`, ...) |
| [src/config.rs](src/config.rs) | settings file |
| [src/window.rs](src/window.rs) | window creation, off-screen check, debounced geometry saving |
| [src/menu_bar.rs](src/menu_bar.rs) | the menu bar: YouTube, Twitch, and Settings on the right |
| [src/extensions.rs](src/extensions.rs) | unpacks and installs the bundled ImprovedTube extension |
| [src/twitch_adblock/](src/twitch_adblock) | Twitch ad blocking (see [above](#twitch-ad-blocking)) |
| [extensions/improvedtube/](extensions/improvedtube) | ImprovedTube's files, unmodified |
| [src/tray.rs](src/tray.rs), [src/media_keys.rs](src/media_keys.rs), [src/instance.rs](src/instance.rs) | tray, media keys, single instance |

To add another site, follow the steps at the top of
[src/platform/mod.rs](src/platform/mod.rs). The menu bar and tray pick it
up automatically.

## Known limitations

- **Twitch ad blocking is a cat-and-mouse game.** It works by asking Twitch
  for ad-free copies of the stream; when Twitch changes that, ads can get
  through (shown as the stream briefly pausing or a short blank) until the
  port is updated from a newer `vaft` version. Subscribers and Turbo users
  do not get ads anyway.
- The Twitch bridge depends on Twitch's internal page structure. If a Twitch
  update breaks it, the tray tooltip and media keys stop following Twitch
  until the bridge is updated. The site itself keeps working.
- YouTube may show a "Watch YouTube videos with Chrome" banner because
  WebView2 identifies as Edge. Dismiss it, or set `overrideUserAgent`.
- `adblock` relies on YouTube's current player data format and may stop
  working when YouTube changes it. If videos stop loading, set it to `false`.
- Hard-killing the app can leave the WebView2 profile locked
  (`0x800700AA`). Startup retries for 10 s.

## License

The app's own code is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.

The bundled extension in `extensions/improvedtube` keeps its own license
(see [ImprovedTube](#improvedtube) above), and that license applies to those
files inside the built `.exe` too. The Twitch ad blocker is a port of
[TwitchAdSolutions](https://github.com/pixeltris/TwitchAdSolutions)' `vaft`
script.

See [CHANGELOG.md](CHANGELOG.md) for release notes.
