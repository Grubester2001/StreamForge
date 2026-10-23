# ai_youtube_twitch

A Rust desktop app for watching **YouTube** videos and **Twitch** live
streams. Built on the architecture of [`ai_youtube_music`](../ai_youtube_music).

```
cargo run            # debug build, logs to the console, devtools enabled
cargo run --release  # release build, no console window
cargo test           # unit tests (config, platforms, bridge, link routing, ...)
```

Requires Windows 10/11 with the WebView2 Runtime (preinstalled on Windows 11).
The finished program is `target\release\ai_youtube_twitch.exe` (about 2 MB).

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
- **Media keys** (Play/Pause, Next, Previous) work system-wide.
- **Links to other sites open in your default browser**. Google and
  Twitch sign-in stay in the app.
- **Open a video or stream from the command line**:
  `ai_youtube_twitch.exe https://youtu.be/jNQXAC9IVRw` or
  `ai_youtube_twitch.exe https://www.twitch.tv/somechannel`. If the app is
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

`%APPDATA%\ai_youtube_twitch\config.json` is created on first exit.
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
    "adblock": true                  // strip ads from YouTube's player data
  },
  "twitch": {
    "lastUrl": "https://www.twitch.tv/somechannel"     // updated automatically
  }
}
```

Login cookies and the WebView2 cache live in
`%LOCALAPPDATA%\ai_youtube_twitch\webview`.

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
| [src/menu_bar.rs](src/menu_bar.rs) | the YouTube / Twitch menu bar |
| [src/tray.rs](src/tray.rs), [src/media_keys.rs](src/media_keys.rs), [src/instance.rs](src/instance.rs) | tray, media keys, single instance |

To add another site, follow the steps at the top of
[src/platform/mod.rs](src/platform/mod.rs). The menu bar and tray pick it
up automatically.

## Known limitations

- **Twitch ads are not blocked.** Twitch inserts ads into the video stream on
  its servers, so the YouTube approach (removing them from the page's data) does
  not apply.
- The Twitch bridge depends on Twitch's internal page structure. If a Twitch
  update breaks it, the tray tooltip and media keys stop following Twitch
  until the bridge is updated. The site itself keeps working.
- YouTube may show a "Watch YouTube videos with Chrome" banner because
  WebView2 identifies as Edge. Dismiss it, or set `overrideUserAgent`.
- `adblock` relies on YouTube's current player data format and may stop
  working when YouTube changes it. If videos stop loading, set it to `false`.
- Hard-killing the app can leave the WebView2 profile locked
  (`0x800700AA`). Startup retries for 10 s.
