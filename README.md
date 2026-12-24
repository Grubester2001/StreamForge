# StreamForge

A Rust desktop app for watching **YouTube**, **Twitch**, **Kick**,
**Rumble** and **Pluto TV** videos and live streams, your own **Jellyfin** server, and
listening to **Pandora**, **iHeartRadio** and **Seeburg 1000**.

```
cargo run            # debug build, logs to the console and the log file, devtools enabled
cargo run --release  # release build, no console window
cargo test           # unit tests (config, platforms, bridge, link routing, ...); with Node.js
                     # installed, also checks that every page script parses
cargo bench          # benchmarks of the ad blockers' hot paths
pwsh scripts/ci.ps1  # every CI check locally: Windows, then Linux in WSL
```

**Platforms.** Windows 10/11 is the supported platform; it needs the
WebView2 Runtime (preinstalled on Windows 11). Linux runs with WebKitGTK
(checked on Ubuntu in WSL; CI builds and tests x86-64 and ARM64), with the
menu bar, Jellyfin, the media keys (through MPRIS, which needs a D-Bus
session bus, as every desktop session has), YouTube's tweaks, Twitch ad
blocking, the filter lists, SponsorBlock (as a page script), BetterTTV and
the saved zoom level (Ctrl+scroll, Ctrl+= / Ctrl+- / Ctrl+0). A page
whose WebKit process crashes is reloaded (up to three times a minute)
and logged, instead of staying blank.
Video needs GStreamer's codecs (`gstreamer1.0-plugins-good`, `-bad` and
`gstreamer1.0-libav` on Debian and Ubuntu). Building there needs
`libwebkit2gtk-4.1-dev`, `libgtk-3-dev`,
`libayatana-appindicator3-dev` and `libxdo-dev`.

The finished program is `target\release\streamforge.exe` (about 10 MB,
with the bundled SponsorBlock extension inside).

**Installing.** Each GitHub release has:

| File | For |
|---|---|
| `streamforge-<version>-windows-x64-setup.exe` | Windows installer: Start-menu entry, uninstaller, and the WebView2 runtime if it is missing |
| `streamforge-v<version>-windows-x64.exe` | Windows, portable: run it from anywhere |
| `streamforge-v<version>-linux-<arch>.deb` | Debian and Ubuntu (`x86_64` or `arm64`): `sudo apt install ./streamforge-....deb` |
| `streamforge-v<version>-linux-<arch>.AppImage` | Any Linux distribution, no install: `chmod +x` it and run it. WebKitGTK and GTK are inside; video playback still uses the system's GStreamer plugins (`gstreamer1.0-plugins-good`, `-bad` and `gstreamer1.0-libav` on Debian and Ubuntu) |
| `streamforge-v<version>-linux-<arch>.tar.gz` | Other Linux distributions: unpack and run `./streamforge` (needs WebKitGTK 4.1, GTK 3 and libayatana-appindicator installed) |

Uninstalling keeps the settings and sign-ins in `%APPDATA%\streamforge`
and `%LOCALAPPDATA%\streamforge`.

To publish a release, set the version in `Cargo.toml`, give it a dated
section in `CHANGELOG.md`, and push a tag such as `v1.2.0`. The Release
workflow checks that the three agree, runs the tests on Windows and Linux,
builds the files above and attaches them to a GitHub release with that
changelog section as its notes. To build the installer locally (with
[Inno Setup 6](https://jrsoftware.org/isinfo.php)), run
`iscc /DAppVersion=1.2.0 installer\streamforge.iss` after a release build.
The AppImage is built on Linux by
[packaging/linux/build-appimage.sh](packaging/linux/build-appimage.sh)
(`build-appimage.sh target/release/streamforge streamforge.AppImage`); it
downloads the pinned linuxdeploy tools it uses.

## Features

- YouTube, Twitch, Kick, Rumble, Pluto TV, Jellyfin, Pandora, iHeartRadio
  and Seeburg 1000 in a native window (WebView2).
  Sign-in, subscriptions, follows, chat, quality, captions and Shorts work,
  because they are the real sites.
- **Switch sites** with the menu bar (one entry per site) at the top of
  the window, or the tray's "Open ..." entries. The app reopens
  the site you used last.
- **One Settings window** (**Settings → Settings…**): every setting on one
  page per section (General, YouTube, Speed controls, Sites, Your sites,
  Shortcuts, Appearance), listed down the side. Changes apply as you make
  them. The menu bar's Settings menu keeps the quick switches (Mini
  player, Side by side, Swap panes), the Jellyfin servers and the
  extension windows. Below, **Settings… → General** means the General
  section of that window.
- **Keep listening while you browse another site**: switching site while a
  video or song plays keeps it playing, hidden. Opening that site again
  shows it where it is; once something starts playing on the site you are
  on, the hidden one is closed. Play/Pause, Next and Previous (tray, media
  keys) go to the hidden one until then. Switch it off with **Settings… →
  General → Keep playing when switching sites**.
- **Two sites side by side** (**Settings → Side by side**): a stream and a
  video, or a video and its chat, in two panes of the window, both
  playing. Clicking a pane makes it the active one: the menu bar opens
  sites there, the title follows it, and the tray and media keys control
  it (or the other pane, while only that one plays). Drag the
  divider between them to share the width differently (each pane keeps
  at least a fifth). **Settings → Swap panes** puts each site on the
  other side, keeping its width. The shortcuts `swapPanes` and
  `otherPane` (the other pane becomes the active one and gets the
  keyboard) work without the mouse. The split, its divider and the other site are
  remembered between runs. The mini player and fullscreen show only the
  active pane.
- **Themes for the app's own pages** (the Settings window, Jellyfin
  servers): dark by default, or light, dark blue or gray, under
  **Settings… → Appearance**. The pages already open change at once.
- **Hide sites you do not use**: **Settings… → Sites** has a checkbox per
  site; unchecked sites leave the menu bar and the tray at once.
- **Playback speed on every site**, with the keys of the VideoSpeed Controller
  extension: `S` / `D` slower / faster, `R` reset, `G` preferred speed (1.8),
  `Z` / `X` back / forward 10 s, `V` show or hide the overlay. See
  [Playback speed](#playback-speed).
- **Fullscreen video covers the screen.** The player's fullscreen button
  (or `f`) also makes the window fullscreen and hides the menu bar. Esc
  exits both.
- **Tray icon**: left-click shows/hides the window. The right-click menu has
  Play/Pause, Next, Previous, a **Sleep timer** (pause after 15, 30, 60 or
  90 minutes; choosing again restarts it), **Mini player**, an "Open ..."
  entry per site, Show, Restart and Quit. The tooltip shows the site,
  channel and title, such as "Twitch: Streamer - Stream title", and the
  icon turns grey when paused. Closing the window quits the app. Set
  `closeToTray` to make the X button hide the window instead, with **audio
  still playing**; then use the tray's Quit to exit.
- **Mini player** (tray, or **Settings → Mini player**): the window becomes
  a small 480 x 270 window, always on top, in the bottom-right corner of
  its screen, showing only the video that plays, without the menu bar.
  Uncheck **Mini player** in the tray to get the window back as it was
  (size, place, maximized). The mini window's own size and place are not
  saved.
- **YouTube ad blocking** (on by default), ported from ai_youtube_music: removes the
  ad entries from YouTube's player data so the player never schedules them.
- **Twitch ad blocking** (on by default; **Settings… → General → Block
  Twitch ads** switches it live): a Rust port of
  [TwitchAdSolutions](https://github.com/pixeltris/TwitchAdSolutions)'
  `vaft` script, on Windows and Linux. When an ad starts, the stream is
  swapped for an ad-free copy, and a "Blocking ads" notice shows over the
  player. See
  [Twitch ad blocking](#twitch-ad-blocking) below.
- **Filter lists** (on by default; **Settings… → General → Block ads
  with filter lists** switches it live): the lists uBlock Origin uses (EasyList,
  EasyPrivacy, uBlock filters and uBlock privacy) block ad and tracker
  requests and hide ad elements on every site, with Brave's ad-block
  engine, on Windows and Linux. See [Filter lists](#filter-lists) below.
- **YouTube tweaks** (**Settings… → YouTube**, applied at once, also on
  Linux): the video quality to play at (the best the video has, up to the
  one picked), YouTube's own dark theme or a black one, and switches that
  hide Shorts, Playables, the AI summary and "Ask YouTube", promotions
  (sponsored videos, banners, "Includes paid promotion", "View products",
  the merch shelf, Premium pop-ups), the voice search button, the
  comments, the end-screen cards (and the info cards), the chat beside a
  past live stream, ambient mode (the glow around the player in the dark
  theme), and the video's last frame when it ends. Promotions are hidden by default. They
  replaced the bundled ImprovedTube extension in 2.0.0; see
  [YouTube tweaks](#youtube-tweaks) below.
- **SponsorBlock** (on by default): the
  [SponsorBlock](https://sponsor.ajay.app/) extension skips sponsor
  segments, intros and other parts of YouTube videos that its users have
  marked. **Settings → SponsorBlock…** opens its options. On Linux a page
  script skips the segments instead (sponsors only, by default). See
  [SponsorBlock and BetterTTV](#sponsorblock-and-betterttv) below.
- **BetterTTV** (off by default; **Settings… → General**): more
  emotes and chat features on Twitch. Switching it on downloads it from its
  official release.
- **Jellyfin** at home and away: enter your server's addresses once
  (**Settings → Jellyfin servers…**), for example the home network address
  and then the Tailscale address. Opening Jellyfin uses the first that
  answers. See [Jellyfin](#jellyfin) below.
- **Media keys** (Play/Pause, Next, Previous) work system-wide. On Linux the
  app is an MPRIS player, so the keys come through the desktop, and its
  media widget (GNOME, KDE, ...) shows the site, channel and title and has
  working buttons.
- **Sites of your own**: any video or music site that plays in the page
  can be added under **Settings… → Your sites** (or in config.json) and gets
  a menu entry, the tray, the media keys and resume on start. See
  [Your own sites](#your-own-sites) below.
- **Global shortcuts** of your own, for play/pause, next, previous,
  seeking, mute, the mini player, showing the window and switching sites.
  None are set by default; set them under **Settings… → Shortcuts**, see
  [Shortcuts](#shortcuts) below.
- **Links to other sites open in your default browser**. Google and
  Twitch sign-in stay in the app.
- **Open a video or stream from the command line**:
  `streamforge.exe https://youtu.be/jNQXAC9IVRw` or
  `streamforge.exe https://www.twitch.tv/somechannel`. If the app is
  already running, the link opens in that window.
- Window size, position, maximized state and zoom (Ctrl+scroll, Ctrl+=/-/0)
  are remembered between runs.
- Only one copy of the app runs at a time.

### What the controls do on each site

| Control | YouTube | Twitch | Kick | Rumble | Pluto TV | Jellyfin | Pandora, iHeartRadio, Seeburg 1000 |
|---|---|---|---|---|---|---|---|
| Play/Pause | ✓ | ✓ (live, past broadcasts, clips) | ✓ (live, past broadcasts, clips) | ✓ (videos and live) | ✓ (live TV, movies, episodes) | ✓ (videos and music) | ✓ |
| Next / Previous | next / previous in a playlist (Previous goes back a page outside one); next / previous Short | — (Twitch has no queue) | — (Kick has no queue) | next: the first video in Rumble's up-next list; previous: back a page | live TV: channel down / up in the guide; on demand: — | next / previous in Jellyfin's queue | Pandora: skip / replay; iHeartRadio: — |
| Tray tooltip | channel - video title | streamer - stream or video title | streamer - stream or video title | channel - video or stream title | channel - programme; on demand: "Pluto TV" - title | series or artist - episode or track | artist - track (or station); Seeburg: "Background music, 24/7" |

## Configuration

`%APPDATA%\streamforge\config.json` is created on first exit.
Unknown keys are preserved. **Quit the app before editing it**, or your
changes are overwritten when the app saves on exit.

```jsonc
{
  "version": 2,                      // the file's layout; leave it alone
  "window": {                        // where the window was; updated automatically
    "size": { "width": 1280, "height": 760 },
    "position": { "x": -1, "y": -1 },
    "maximized": false
  },
  "site": "youtube",                 // site to open on start; follows the last one used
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
    "zoomFactor": 1.0,
    "speedController": true,         // playback-speed keys and overlay (Settings… → Speed controls)
    "speedOverlayCorner": "top-left", // or top-right, bottom-left, bottom-right
    "pageTheme": "dark",             // the app's own pages: dark, light, dark-blue or gray
    "keepPlayingAcrossSites": true   // a playing site keeps playing while you open another
  },
  "sideBySide": {                    // two sites at once (Settings → Side by side)
    "on": false,
    "ratio": 0.5,                    // the left pane's share of the width, 0.2 to 0.8
    "site": "twitch"                 // the site beside the active one; updated automatically
  },
  "shortcuts": {
    "mediaKeys": true,               // answer the hardware media keys
    "keys": {}                       // global shortcuts, see Shortcuts below
  },
  "sites": {                         // one entry per site, by id
    "kick": {
      "lastUrl": "https://kick.com/somechannel",  // reopened by resumeOnStart; updated automatically
      "hidden": false,               // left out of the menu bar and tray (Settings… → Sites)
      "speedControllerOff": true     // no speed controls here (Settings… → Speed controls); only written when true
    }
    // ...and "youtube", "twitch", "rumble", "pluto", "jellyfin", "pandora",
    // "iheartradio", "seeburg", and any site you add (see Your own sites)
  },
  "youtube": {
    "adblock": true,                 // strip ads from YouTube's player data
    "sponsorBlock": true,            // SponsorBlock: the extension (Windows), a page script (Linux)
    "sponsorBlockCategories": ["sponsor"], // Linux: the segment kinds to skip
    "quality": "auto",               // or "hd2160", "hd1440", "hd1080", "hd720", "large" (480p)
    "theme": "youtube",              // or "dark", "black"
    "hideShorts": false,             // the switches under Settings… → YouTube
    "hidePlayables": false,
    "hideAi": false,
    "hidePromotions": true,
    "hideVoiceSearch": false,
    "hideComments": false,
    "hideEndCards": false,
    "hideChatReplay": false,
    "hideAmbient": false,
    "hideEndFrame": false
  },
  "twitch": {
    "adblock": {
      "enabled": true,                                  // also: Settings… → General
      "backupPlayerTypes": ["embed", "popout", "autoplay"],
      "fallbackPlayerType": "embed",
      "forceAccessTokenPlayerType": "popout",
      "reloadPlayerAfterAd": true,
      "adStripping": true,
      "playerBufferingFix": true
      // ...and the rest of the script's settings, see below
    },
    "betterTtv": false                 // download and run BetterTTV (Settings… → General)
  },
  "jellyfin": {
    "servers": [                     // tried in this order; set on the app's Jellyfin page
      "http://192.168.1.20:8096",    // home network
      "http://100.64.0.7:8096"       // Tailscale
    ]
  },
  "filterLists": {
    "enabled": true,                 // also: Settings… → General
    "lists": [                       // any uBlock Origin / Adblock Plus list URLs
      "https://easylist.to/easylist/easylist.txt",
      "https://easylist.to/easylist/easyprivacy.txt",
      "https://ublockorigin.github.io/uAssets/filters/filters.txt",
      "https://ublockorigin.github.io/uAssets/filters/privacy.txt"
    ]
  }
}
```

StreamForge 2.0.0 changed the file's layout (version 2). A file from 1.x is
converted when 2.0.0 first starts, and the original is kept beside it as
`config.v1.json`; to go back to 1.x, quit and rename that copy to
`config.json`. Without that copy, or to keep the settings made since,
quit and run `streamforge --write-v1-config`: it writes the current
settings to `config.v1.json` in 1.x's layout (never over a copy already
there), to rename the same way.

Login cookies, the WebView2 cache and the extensions' own settings live in
`%LOCALAPPDATA%\streamforge\webview`.

The app was called `ai_youtube_twitch` up to version 1.0.1 and Duostream
in 1.1.x. On first start, StreamForge moves the old `duostream` (or, if
there are none, `ai_youtube_twitch`) folders to the new names, unless
`streamforge` folders already exist.

### Logs

The app writes warnings, errors and notable events (extensions installed,
Twitch ads blocked, ...) to `%LOCALAPPDATA%\streamforge\logs\app.log`.
Attach it to bug reports. At startup a log of 1 MiB or more is moved to
`app.log.1`, so at most two files are kept.

The level is `info` by default. To change it, set the `STREAMFORGE_LOG`
environment variable to `error`, `warn`, `info`, `debug`, `trace` or `off`
before starting the app. At `debug`, the titles of what you watch are logged
too.

## Twitch ad blocking

A port of TwitchAdSolutions' `vaft` user script (version 37.0.0). Twitch
inserts ads into the video stream on its servers, so they cannot be
filtered out of the page like YouTube's. Instead:

1. Twitch's video player fetches *playlists* (lists of 2-second video
   segments) every couple of seconds. The app answers those requests
   itself, from Rust. On Windows it intercepts them in WebView2. WebKitGTK
   (Linux) cannot intercept a page's requests, so there adblock.js wraps
   the player's Web Worker, as the original script does, and the worker
   asks the app's own URL scheme for each playlist
   (`streamforge://localhost/twitch-adblock/playlist?url=...`).
2. When a playlist contains an ad, Rust asks Twitch for the same stream as
   a different kind of player (`embed`, `popout`, `autoplay`), which Twitch
   usually serves without ads, and gives the player that playlist instead.
3. Ad segments that still get through are answered with a blank video (on
   Linux, the playlist points them at the app's blank video instead).
4. When the ad ends, the player is reloaded back onto the normal stream.

| File | Ports |
|---|---|
| [src/twitch_adblock/engine.rs](src/twitch_adblock/engine.rs) | `processM3U8`, the master-playlist hook, `getAccessToken`, the backup-stream loop |
| [src/twitch_adblock/m3u8.rs](src/twitch_adblock/m3u8.rs) | `parseAttributes`, `stripAdSegments`, `getStreamUrlForResolution`, server time, the HEVC swap (unit-tested) |
| [src/twitch_adblock/options.rs](src/twitch_adblock/options.rs) | `declareOptions`: every setting, with its original name and default |
| [src/twitch_adblock/webview.rs](src/twitch_adblock/webview.rs) | Windows: replaces the script's Web Worker hijack with WebView2 request interception |
| [src/twitch_adblock/route.rs](src/twitch_adblock/route.rs) | Linux: the routed playlist addresses and pointing ad segments at the blank video (unit-tested) |
| [src/twitch_adblock/webkit.rs](src/twitch_adblock/webkit.rs) | Linux: answers the routed playlists through the engine |
| [src/http.rs](src/http.rs) | (new) the network, behind a trait so the engine is tested against a scripted fake Twitch |
| [src/twitch_adblock/pool.rs](src/twitch_adblock/pool.rs) | (new) the four worker threads that make the blocking requests |
| [src/platform/twitch/adblock.js](src/platform/twitch/adblock.js) | the page-side parts: API header capture, `popout` player type, player reload, banner, buffering fix, and on Linux the Web Worker wrapper |

**Changing it**: every setting is in `config.json` under `twitch.adblock`
(field docs in [options.rs](src/twitch_adblock/options.rs)). The logic
lives in [engine.rs](src/twitch_adblock/engine.rs), and each Rust function
names the original function it replaces, so upstream updates can be compared
side by side.

**Testing without waiting for an ad**: start the app with the environment
variable `STREAMFORGE_SIMULATE_ADS=1` (the original's `simulateAds(1)`).
Every playlist is then treated as an ad, so the backup-stream path, the
banner and the player reloads all run on any live stream.

```powershell
$env:STREAMFORGE_SIMULATE_ADS = "1"; cargo run
```

Not ported: the script's debug helper `allSegmentsAreAdSegments`. One
small fix: the original meant to blank out the ad click-tracking URLs in
the playlists, but never stored the change; the port does.

## Filter lists

Requests from every site the app shows are checked against uBlock
Origin-style filter lists before they are sent, and matching ad and tracker
requests are refused. This is the "With blocklists" mode of Perry, using
Brave's [`adblock`](https://github.com/brave/adblock-rust) engine (the one
inside the Brave browser).

- **Windows**: WebView2 asks the engine about each request. The lists'
  element-hiding rules for YouTube and Twitch are added to their pages as
  CSS.
- **Linux**: WebKitGTK cannot ask the app about each request, so the
  engine converts the lists into WebKit's content-blocker rules once, and
  WebKit compiles them into a filter that blocks requests and hides
  elements itself (the default lists make about 137 000 rules; WebKit takes
  at most 150 000, so past that the last blocking rules are dropped and
  every exception is kept).

- **Lists**: `filterLists.lists` in `config.json`, any list URLs in uBlock
  Origin / Adblock Plus syntax. The defaults are EasyList, EasyPrivacy, and
  uBlock Origin's own filters and privacy lists.
- **Start-up**: the first start downloads the lists (all at once; a couple
  of seconds) and builds the engine. It is saved as
  `%LOCALAPPDATA%\streamforge\filter-lists.bin` on Windows, and as
  WebKit's compiled filter in `~/.local/share/streamforge/content-filters/`
  on Linux (compiling takes about 5 seconds), so later starts load it in
  milliseconds. It is rebuilt after a week, or as soon as the list URLs
  change. Offline, an out-of-date copy is used rather than none. Until the
  engine is ready, nothing is blocked.
- **Left alone**: page loads themselves, and Twitch's video playlists and
  segments, which the [Twitch ad blocker](#twitch-ad-blocking) handles.
- **Not run**: scriptlet rules (`##+js(...)`). YouTube's player-data
  pruning (`youtube.adblock`) and the Twitch ad blocker do that work.
- **Cost**: about 1 µs per request (`cargo bench --bench blocklist`, with
  40 000 rules).

| File | Purpose |
|---|---|
| [src/blocklist/mod.rs](src/blocklist/mod.rs) | the engine: downloading, the saved copy, `should_block`, hiding CSS (unit-tested) |
| [src/blocklist/webview.rs](src/blocklist/webview.rs) | WebView2 request interception and the hiding script for new pages |
| [src/blocklist/webkit.rs](src/blocklist/webkit.rs) | Linux: compiling, saving and loading WebKit's content filter, and adding it to the web views |
| [src/blocklist/hiding.js](src/blocklist/hiding.js) | adds the hiding CSS for the site it runs on |

## Your own sites

**Settings… → Your sites** is the page for this: enter the site's name
and home page (the domain is taken from the home page unless you give
one), and **Add site**. The page lists the sites you added, each with
**Edit** and **Remove** buttons, and says why one it lists was not added.
**Edit** fills the form with the site, to change its name, home page,
domain or sign-in domains in place; it keeps its last page and its
switches unless its domain changes. Changes apply at once: the menu bar
and the tray follow, and the open pages get a new site's script from
their next page on.

The window writes config.json, where an entry under `sites` with a
`name`, a `home` page and a `domain` adds a site, after the built-in
ones (a hand edit applies at the next start):

```jsonc
"sites": {
  "odysee": {
    "name": "Odysee",                  // in the menus and the tray
    "home": "https://odysee.com/",     // opened when nothing else is asked for
    "domain": "odysee.com",            // its pages, subdomains included, stay in the app
    "signIn": ["accounts.google.com"]  // optional: other domains its sign-in uses
  }
}
```

The key (`odysee`) is the site's id: lowercase letters, digits, `-` and `.`,
and not a built-in site's (the window uses the domain). The domain may
not be, or be under, a built-in site's (`m.youtube.com` belongs to
YouTube). An entry the app cannot use is left out with a warning in the
log.

The built-in sites have a script written for each
([src/platform/sites.toml](src/platform/sites.toml)); an added site gets a
general one ([src/platform/generic/bridge.js](src/platform/generic/bridge.js))
that works from what every page has: the `<video>` or `<audio>` element
that played last, and the title and artist the page gives the system's
media controls (else the page title). Next and Previous use the page's own
media controls where it has them; otherwise Previous goes back a page. A
player inside a frame from another domain (an embedded player) is not
seen.

## Shortcuts

A shortcut gives an action a key that works from anywhere, also while the
window is hidden or another app has the focus
([src/shortcuts.rs](src/shortcuts.rs)).

**Settings… → Shortcuts** lists every action: click an
action's box and press the keys (Backspace clears it), then **Save**. The
keys apply at once, and the window marks any key the app could not take
(another app already uses it). A key needs `Ctrl`, `Alt`, `Shift` or
`Super` unless it is `F1`–`F24` or a media key, so a plain letter is
never taken from every other app.

The window writes `shortcuts.keys` in config.json, which can also be
edited by hand (then the change applies at the next start):

```jsonc
"shortcuts": {
  "mediaKeys": true,
  "keys": {
    "playPause": "Ctrl+Alt+Space",
    "next": "Ctrl+Alt+Right",
    "youtube": "Ctrl+Alt+Y"
  }
}
```

| Action | Does |
|--------|------|
| `playPause`, `next`, `previous` | as the media keys |
| `seekForward`, `seekBackward` | move 10 seconds |
| `mute` | mute or unmute |
| `miniPlayer` | switch the mini player on or off |
| `sideBySide` | switch side by side on or off |
| `swapPanes` | side by side, swap the two sites |
| `otherPane` | side by side, make the other site active and give it the keyboard |
| `showWindow` | show the window (also from the tray) and focus it |
| a site's id (`youtube`, `twitch`, `kick`, ...) | switch to that site |

A key is modifiers (`Ctrl`, `Alt`, `Shift`, `Super`) and one key joined
by `+`: a letter, a digit, `F1`–`F24`, `Space`, `Right`, `MediaStop`
and so on. An entry the app cannot read, or a key another app already
owns, is skipped with a warning in the log; the others still work. On
Linux the shortcuts need an X11 session (Wayland lets no app take keys for
itself).

## YouTube tweaks

A page script, [src/platform/youtube/tweaks.js](src/platform/youtube/tweaks.js),
written into every YouTube page with the settings from `config.json`
([src/youtube_tweaks.rs](src/youtube_tweaks.rs)). Changing a setting under
**Settings… → YouTube** saves it and hands it to the open pages at once.

- **Quality**: when a video loads, the player is set to the best quality the
  video has, up to the one picked. "Auto" leaves it to YouTube.
- **Theme**: Dark and Black switch YouTube to its own dark theme, for this
  page and (through YouTube's appearance setting) the next ones; Black also
  turns its greys black. "YouTube's own" leaves YouTube as you set it there.
- **Hiding**: each switch hides its part of the pages with CSS. YouTube
  changes its pages now and then; when a part comes back, its selector in
  tweaks.js needs updating. Only the page's data tells a chat replay from a
  live chat, so the script marks the page when it finds a replay there.

Up to 1.x the app bundled the ImprovedTube extension for this. 2.0.0 does
the few things it was used for itself, the same on Windows and Linux, and
switches off the copy an older version installed (its settings are kept in
the WebView2 profile, unused).

## SponsorBlock and BetterTTV

**SponsorBlock** is bundled: its unmodified release files live in [extensions/sponsorblock](extensions/sponsorblock), are
compiled into the `.exe`, and are installed into WebView2 on first run.
**Settings… → General → SponsorBlock on YouTube** switches it (`"sponsorBlock"`), and
**Settings → SponsorBlock…** opens its options page in a window. Each
extension is reinstalled only when its own files change, so updating one
keeps the other's settings. SponsorBlock is GPL-3.0; its source is at
<https://github.com/ajayyy/SponsorBlock>.

**BetterTTV** is not bundled: its license does not allow redistributing it.
Switching on **Settings… → General → BetterTTV on Twitch** (`"betterTtv"`) makes the
app download the latest `betterttv.tar.gz` from
[its GitHub releases](https://github.com/night/betterttv/releases) to
`%LOCALAPPDATA%\streamforge\betterttv` (Linux: `~/.local/share/streamforge/betterttv`;
[src/betterttv.rs](src/betterttv.rs)),
and checks for a newer release at each start (the saved copy is used when
offline). The app serves those files from its own address and adds
BetterTTV's script to Twitch's pages, as BetterTTV's own browser extension
does. Its settings are in Twitch's chat settings, under BetterTTV. Switching
it off reloads the Twitch pages without it.

**On Linux**, where WebKitGTK runs no browser extensions, SponsorBlock is a
page script instead ([src/sponsorblock.rs](src/sponsorblock.rs),
[sponsorblock.js](src/platform/youtube/sponsorblock.js)). When a YouTube
video opens, the app asks the SponsorBlock API for its segments, naming the
video only by the first four characters of its SHA-256 hash (as the
extension does), and the page skips them as the video plays, with a short
"Skipped: sponsor" notice. The same **SponsorBlock on YouTube**
switch turns it on and off; `youtube.sponsorBlockCategories` picks which
kinds of segment are skipped (`sponsor` by default; also `selfpromo`,
`interaction`, `intro`, `outro`, `preview`, `filler`,
`music_offtopic`). It has no options window, and it only skips: no seek
bar marks and no submitting segments.

## Playback speed

Every site's videos get a speed controller modelled on the
[VideoSpeed Controller](https://github.com/igrigorik/videospeed) extension
([src/platform/speed_controller.js](src/platform/speed_controller.js)). It is
a page script rather than the extension itself, so it works on Linux too,
where WebKitGTK cannot load extensions.

| Key | Does |
|---|---|
| `S` / `D` | 0.1x slower / faster |
| `R` | back to 1.0x, or from 1.0x to the last other speed |
| `G` | the preferred speed, 1.8x, or back to 1.0x |
| `Z` / `X` | 10 seconds back / forward |
| `V` | show or hide the overlay |

- The overlay in the video's top-left corner shows the speed; hover it for
  `-` and `+` buttons, and click the number to reset. To move it to
  another corner (away from a site's own buttons), pick one under
  **Settings… → Speed controls → Overlay corner** (saved as
  `options.speedOverlayCorner`).
- The keys act on the largest video on the page, and are ignored while you
  type and while Ctrl, Alt, Shift or the Windows key is held.
- The speed is remembered per site and given to each newly loaded video
  once, so a speed chosen in the site's own menu is left alone.
- Live streams are left at 1.0x and get no overlay.
- To turn it off on one site (for example where the overlay covers the
  site's own buttons), uncheck that site under **Settings… → Speed
  controls** (saved as `sites.<id>.speedControllerOff`). To turn it off
  everywhere, uncheck **Settings… → Speed controls → Speed controls on
  videos** (saved as `options.speedController`). Each of these changes
  applies at once, to the pages already open too.

**Volume.** Kick and Pluto TV start every video at their own default
volume, so the app remembers the volume and mute state there
([src/platform/volume_memory.js](src/platform/volume_memory.js)) and gives
them to each newly loaded video, like the speed. The other sites remember
the volume themselves and are left alone.

## Jellyfin

Jellyfin is your own server, so it has no fixed address. Open
**Jellyfin** in the menu bar the first time, or **Settings → Jellyfin
servers…** later, and enter its addresses, one per line, in order of
preference: for example `http://192.168.1.20:8096` for the home network,
then `http://100.64.0.7:8096` for Tailscale.

Each time Jellyfin is opened, the app asks every address at once
(`/System/Info/Public`, up to 3 seconds) and opens the first one in your
order that answers. At home that is the home address straight away; away
from home it is the Tailscale address once the home one has given up. If
none answers, the setup page says so. With `resumeOnStart`, the last item
reopens through whichever address answered.

Jellyfin keeps its sign-in per address, so sign in once on each.

The tray, media keys and tooltip work for videos and music. Next /
Previous follow Jellyfin's play queue, because the app calls the same
handlers Jellyfin gives the browser's media keys.

## How it works

```
 ┌──────────── Rust (one thread) ─────────────────┐        ┌──── WebView2 page ───────────────┐
 │ menu_bar.rs / tray.rs / shortcuts.rs / ...     │        │                                  │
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
| [src/platform/sites.toml](src/platform/sites.toml) | **the site registry**: each site's id, name, home page, domains and scripts |
| [src/platform/mod.rs](src/platform/mod.rs) | the platform abstraction built from it (build.rs generates the table) |
| [src/platform/youtube/bridge.js](src/platform/youtube/bridge.js) | drives/observes YouTube's player |
| [src/platform/youtube/adblock.js](src/platform/youtube/adblock.js) | "In player" ad blocking, on by default (from ai_youtube_music) |
| [src/platform/twitch/bridge.js](src/platform/twitch/bridge.js) | drives/observes Twitch's player (live, past broadcasts, clips) |
| [src/bridge.rs](src/bridge.rs) | page → Rust messages (`ready`, `media-changed`, `play-state`, `fullscreen`) |
| [src/player.rs](src/player.rs) | Rust → page commands (`play`, `togglePlay`, `next`, `seekBy`, ...) |
| [src/config.rs](src/config.rs) | settings file |
| [src/window.rs](src/window.rs) | window creation, off-screen check, debounced geometry saving |
| [src/views.rs](src/views.rs) | the site views: which one is shown, kept playing or closed |
| [src/menu_bar.rs](src/menu_bar.rs) | the menu bar: one entry per site, and Settings on the right |
| [src/settings_page/](src/settings_page) | the Settings window: one page per section, applied as you change it |
| [src/extensions.rs](src/extensions.rs) | unpacks and installs the bundled extension (SponsorBlock) |
| [src/youtube_tweaks.rs](src/youtube_tweaks.rs), [src/platform/youtube/tweaks.js](src/platform/youtube/tweaks.js) | YouTube's quality, theme and hidden parts |
| [src/betterttv.rs](src/betterttv.rs) | downloads BetterTTV and serves its files to Twitch |
| [src/twitch_adblock/](src/twitch_adblock) | Twitch ad blocking (see [above](#twitch-ad-blocking)) |
| [src/blocklist/](src/blocklist) | filter-list ad blocking on every site (see [above](#filter-lists)) |
| [src/http.rs](src/http.rs) | the HTTP client both ad blockers use, behind a trait for tests |
| [extensions/sponsorblock/](extensions/sponsorblock) | the extension's files, unmodified |
| [src/tray.rs](src/tray.rs), [src/shortcuts.rs](src/shortcuts.rs), [src/media_keys.rs](src/media_keys.rs), [src/instance.rs](src/instance.rs) | tray, global shortcuts and media keys (MPRIS on Linux), single instance |

To build another site in, write its `bridge.js` and add an entry to
[src/platform/sites.toml](src/platform/sites.toml); no Rust change is
needed (the steps are at the top of
[src/platform/mod.rs](src/platform/mod.rs)). The menu bar, the tray and the
config pick it up automatically.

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
- A filter list can occasionally break part of a site. Switch **Settings… →
  General → Block ads with filter lists** off to check; if that fixes it, remove the
  list responsible from `filterLists.lists`.
- While a site plays in the background, the app runs a second web view,
  which uses as much memory as another browser tab (a few hundred MB).
- Hard-killing the app can leave the WebView2 profile locked
  (`0x800700AA`). Startup retries for 10 s.

## License

The app's own code is licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.

The bundled SponsorBlock in `extensions/sponsorblock` is under GPL-3.0 (its
`LICENSE` is next to it, and its source is at
<https://github.com/ajayyy/SponsorBlock>). BetterTTV is not part of the app:
it is downloaded from its publisher when switched on. The Twitch
ad blocker is a port of
[TwitchAdSolutions](https://github.com/pixeltris/TwitchAdSolutions)' `vaft`
script, under the MIT License. The filter-list engine is Brave's `adblock`
crate (MPL-2.0); the lists themselves are downloaded at run time from their
publishers, not shipped with the app. These notices are in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md), which every release
includes.

See [CHANGELOG.md](CHANGELOG.md) for release notes.
