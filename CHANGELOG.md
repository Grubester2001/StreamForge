# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [4.0.0] - 2026-12-23

### Changed

- **One Settings window** (**Settings → Settings…**) holds every setting
  the Settings menu used to: the switches (now under General), YouTube's
  tweaks, the speed controls, the sites to show, your own sites (formerly
  the Add sites window), the shortcuts and the page theme, one page per
  section with a list of the sections down the side. Each change applies
  as soon as it is made. The menu keeps the sites and the quick switches:
  Mini player, Side by side, Swap panes, Jellyfin servers and the
  extension windows.
- **No more Restart to apply**: adding, changing, removing, showing or
  hiding a site applies at once. The menu bar and the tray follow, the
  open pages get a new site's script (it runs from their next page on),
  and a shortcut for the site works. The Restart to apply entry and the
  Restart now buttons are gone; the tray keeps Restart App.

## [3.2.0] - 2026-12-23

### Added

- **Swap panes** (**Settings → Swap panes**, or the `swapPanes`
  shortcut): side by side, the two sites trade places, each keeping its
  width.
- The `otherPane` shortcut makes the other pane the active one and gives
  it the keyboard, as a click in it would, so side by side works without
  the mouse. Both shortcuts are listed in the Shortcuts window.
- **Page theme** (**Settings → Page theme**): the app's own pages (Add
  sites, Shortcuts, Jellyfin servers) in dark (the default), light, dark
  blue or gray. Saved as `options.pageTheme`; the pages already open
  change at once, without reloading.

### Fixed

- Linux: a page whose WebKit process crashes or runs out of memory is
  reloaded and logged, instead of leaving a blank view with nothing in
  the log. A page that keeps crashing is reloaded at most three times a
  minute.
- Removing one of your sites while it is open no longer leaves a bare
  entry (its last page) for it in config.json: the entries of sites
  removed while the app runs are left out when the config is written.

## [3.1.0] - 2026-12-23

### Added

- **Overlay corner**: **Settings → Speed controls → Overlay corner** puts
  the speed overlay in any corner of the video, so it can stay clear of a
  site's own buttons without switching the controls off. Saved as
  `options.speedOverlayCorner`; applies at once to the open pages.
- **Edit a site** in the Add sites window: each of your sites has an
  **Edit** button that fills the form with it, to change its name, home
  page, domain or sign-in domains in place instead of removing and adding
  it again. The site keeps its last page and its switches unless its
  domain changes.
- **Shortcuts window** (**Settings → Shortcuts…**): every action that can
  have a global shortcut, each with a box that records the keys pressed.
  Saving applies the keys at once, without a restart, and marks any key
  another app already holds. Plain keys without Ctrl, Alt, Shift or Super
  are refused (except F1–F24 and the media keys), as is the same key for
  two actions.

### Changed

- **Speed controls per site**: **Settings → Speed controls** now holds the
  switch for all sites and a checkbox for each site, so the speed overlay
  can be turned off where it covers the site's own buttons (Jellyfin's back
  arrow, for one). Saved as `speedControllerOff` in the site's entry in
  config.json. Both switches apply at once, without a restart: the open
  pages show or hide the controls straight away.
- The tests check that every page script, filled in as the app fills it,
  is valid JavaScript (with `node --check`; skipped where Node.js is not
  installed, required on CI). A script that does not parse fails silently
  in the page.

### Fixed

- iHeartRadio: the track and station are shown again when the player bar has no title link
  (live stations without a page of their own). They are read from the page's media session
  instead.

## [3.0.0] - 2026-12-04

### Added

- **Side by side** (**Settings → Side by side**, or the `sideBySide`
  shortcut): two sites in one window, both playing, with a divider to
  drag between them (each pane keeps 20 % to 80 % of the width). Clicking
  a pane makes it the active one, which the menu bar and the title
  follow, and which the tray and the media keys control while it plays.
  The split, the divider's place and the other
  site are saved in `sideBySide` in config.json and restored at start.
  Site ids in `sites` may now contain dots, as in `ppv.st`.
- **Sites of your own**: an entry under `sites` in config.json with a
  `name`, a `home` page and a `domain` adds a site to the menus and the
  tray at the next start, without a new build. A general page script
  finds its player, so the media keys, the shortcuts and resume on start
  work there too. The site table is now filled at startup instead of
  being fixed when the app is built.
- **Settings → Add sites…**: a window to add and remove those sites
  without editing config.json. A name and a home page are enough (the
  domain comes from the home page); a site the app would refuse is
  refused there with the reason, and **Restart now** applies the
  changes. A domain that is, or is under, a built-in site's is now
  refused, from config.json too.

- **SponsorBlock on Linux**: WebKitGTK runs no browser extensions, so a
  page script skips the segments instead. The app fetches each video's
  segments from the SponsorBlock API, naming the video only by a hash
  prefix as the extension does, and shows "Skipped: sponsor" when it skips
  one. **Settings → SponsorBlock on YouTube** now shows on Linux, and
  `youtube.sponsorBlockCategories` picks the kinds of segment to skip
  (sponsors only by default).
- **BetterTTV on Linux**: the app already served BetterTTV from its own
  address and added its script to Twitch's pages, which WebKitGTK runs as
  well; **Settings → BetterTTV on Twitch** now shows on Linux too.
- **Zoom on Linux**: Ctrl+scroll, Ctrl+= / Ctrl+- and Ctrl+0 zoom the page
  in the browser's steps (25 % to 500 %), and the level is saved and
  restored, as on Windows. WebKitGTK reports the level itself, which wry
  cannot.
- **More YouTube switches** under **Settings → YouTube**: hide the
  comments, the end-screen cards (with the info cards' teaser and button),
  and the chat replay beside a past live stream (a live stream keeps its
  chat). All off by default.
- **Global shortcuts**: `shortcuts.keys` in config.json gives play/pause,
  next, previous, seeking, mute, the mini player, showing the window or
  switching to a site a key that works from any app, e.g.
  `"playPause": "Ctrl+Alt+Space"`. None by default. On Linux they need an
  X11 session.
- **`--write-v1-config`**: writes the current settings to
  `config.v1.json` in 1.x's layout, for going back to 1.x when the copy
  kept at the upgrade is gone or out of date. Other settings are kept, so
  coming back to 2.x loses nothing.

### Changed

- The GitHub workflows use the Node.js 24 versions of GitHub's actions
  (checkout v7, upload-artifact v7, download-artifact v8).

## [2.0.0] - 2026-12-04

### Added

- **Sleep timer** in the tray menu: pause after 15, 30, 60 or 90 minutes.
  When the time is up, every site is paused, including one kept playing in
  the background, and the timer shows Off again. Choosing a length again
  restarts it.
- **Mini player** (tray, or **Settings → Mini player**): a small
  always-on-top window in the bottom-right corner of the screen that shows
  only the playing video. Unchecking it in the tray puts the window back as
  it was.
- **Volume remembered on Kick and Pluto TV**, which start every video at
  their own default: the volume and mute state are saved when they change
  and given to each newly loaded video. The other sites already remember
  the volume and are left alone.
- **YouTube tweaks** (**Settings → YouTube**), on Windows and Linux: the
  video quality to play at, YouTube's dark theme or a black one, and
  switches that hide Shorts, Playables, the AI summary and "Ask YouTube",
  promotions, the voice search button, ambient mode and the video's last
  frame. Changes
  apply to open pages at once. Promotions are hidden by default.
- **Filter lists on Linux**: the lists are converted into WebKitGTK's
  content-blocker rules and compiled into a content filter, which blocks ad
  and tracker requests and hides ad elements on every site, like on
  Windows. The compiled filter is saved, so only the first start (and one
  a week later) takes the few seconds to build it. **Settings → Block ads
  with filter lists** now shows on Linux too.
- **Twitch ad blocking on Linux**: WebKitGTK cannot intercept a page's
  requests, so the page script wraps Twitch's video Web Worker and the
  worker asks the app's own URL scheme for its playlists, which the same
  Rust engine as on Windows answers (ad segments point at a blank video).
  **Settings → Block Twitch ads** now shows on Linux too.

### Changed

- **config.json layout, version 2** (breaking): the window's size, position
  and maximized state are under `window`, the start site is `site`, and
  each site's resume link and hidden state are under `sites.<id>` as
  `lastUrl` and `hidden` (`options.hiddenSites` and the `kick`,
  `rumble`, `pluto`, `pandora`, `iheartradio` and `seeburg` sections
  are gone). A 1.x file is converted on the first start, and the original
  is kept as `config.v1.json`; 1.x cannot read the new layout, so rename
  that copy back to go back to 1.x.
- **Sites are data**: src/platform/sites.toml lists every site's name, home
  page, domains and scripts, and the build turns it into the site table, so
  adding a site takes an entry there and its bridge script.

### Removed

- **ImprovedTube** is no longer bundled: the YouTube tweaks do what the app
  used it for, also on Linux, where WebKitGTK runs no extensions. The copy
  an older version installed is switched off on the first start (its
  settings stay in the profile, unused), and `youtube.improvedTube` leaves
  config.json. Set the quality, theme and hidden parts again under
  **Settings → YouTube**.

### Fixed

- **Linux: opening another site while one plays** failed to create the
  second view ("Duplicate custom protocol"), because each view registered
  the app's URL scheme on the shared browser profile. The scheme is now
  served once for every view.

## [1.10.0] - 2026-12-04

### Added

- **Pluto TV** (pluto.tv): free live TV channels and on-demand movies and
  shows, as a site of its own in the menu bar and the tray. Play/Pause works
  from the tray and the media keys, and the tray tooltip shows the channel
  and the programme on now (or the movie or show's title). On live TV,
  Next/Previous switch to the channel below/above in the guide. The app
  reopens the last channel or title with `resumeOnStart` (`pluto.lastUrl`).
- **Kick clips** (`kick.com/<channel>/clips/clip_...`): Play/Pause, seeking,
  the tray tooltip and resume work for clips as they do for past broadcasts.
- **Rumble Next/Previous**: Next (tray, media keys) opens the first video in
  Rumble's up-next list, skipping its sponsored entries; Previous goes back a
  page.
- **Windows installer** (`streamforge-<version>-windows-x64-setup.exe`):
  installs for the current user without an administrator prompt (or for all
  users), adds a Start-menu entry and an uninstaller, and downloads and
  installs the WebView2 runtime when it is missing. Uninstalling keeps the
  settings and sign-ins. The portable `.exe` is still published.
- **Linux downloads**: a `.deb` package (with a desktop entry and icon), an
  AppImage that carries its own WebKitGTK and GTK (it runs on distributions
  without them; video still uses the system's GStreamer plugins) and a
  `.tar.gz`, for x86-64 and ARM64, attached to every release.
- **SponsorBlock** for YouTube, bundled (release 6.1.7, GPL-3.0), on by
  default: skips sponsor segments and other marked parts of videos.
  **Settings → SponsorBlock…** opens its options in a resizable window.
- **BetterTTV** for Twitch, off by default. Switching it on downloads its
  official release from GitHub (its license does not allow bundling it),
  checks for updates at each start, and runs it in every Twitch page.
  Windows only for now.
- **Settings switches for the extensions**: ImprovedTube, SponsorBlock and
  BetterTTV are switched on and off from the menu bar, immediately; the
  open YouTube or Twitch pages reload to apply it. The extensions' settings
  entries are available once the extension is installed.
- Tests for the Windows media-key bindings, malformed and oversized bridge
  messages, and an extension unpack that was interrupted before finishing.
- Tests and benchmarks on real Twitch playlists (a master and a live
  variant playlist captured from a stream, with the viewer's details and
  signed tokens replaced), in `src/twitch_adblock/fixtures`.

### Changed

- Each bundled extension is reinstalled only when its own files change, so
  updating one keeps the other's settings.

## [1.9.0] - 2026-12-02

### Added

- **Media keys on Linux**: the app is an MPRIS player
  (`org.mpris.MediaPlayer2.streamforge`), so Play/Pause, Next and Previous
  reach it through the desktop, as they do for other players. The desktop's
  media widget shows the site, channel and title, and its buttons work.
  Grabbing the keys as global hotkeys, as on Windows, did not work under
  X11 (Play/Pause never registered).
- **Playback carries on across sites**: switching to another site while a
  video or song plays keeps it playing in a hidden view of its own. Opening
  its site again brings it back without reloading, and it is closed once
  something starts playing on the site on screen. Until then the tray and
  the media keys control it. Switched with **Settings → Keep playing when
  switching sites** (`options.keepPlayingAcrossSites`), immediately.
- **Playback speed on every site**: the keys of the VideoSpeed Controller
  extension (`S`/`D` slower/faster, `R` reset, `G` 1.8x, `Z`/`X` 10 s back
  and forward, `V` overlay) and a small speed overlay on each video. The
  speed is remembered per site; live streams are left alone. A page script,
  so it works on Linux too. Switched with **Settings → Speed controls on
  videos** (`options.speedController`), at the next start.
- **Settings → Sites**: a checkbox per site. Unchecked sites leave the menu
  bar and the tray once the app restarts (**Settings → Restart to apply**);
  the last visible site cannot be hidden. Saved as
  `options.hiddenSites`.
- **Kick** (kick.com): a third site in the menu bar and the tray. Play/Pause
  works from the tray and the media keys, and the tray tooltip shows the
  streamer and stream title, for live streams and past broadcasts.
  The app reopens the last Kick stream with `resumeOnStart` (`kick.lastUrl`).
  The filter lists also block Kick's ad and tracker scripts.
- **Rumble** (rumble.com): a fourth site, for uploads and live streams, with
  the same Play/Pause, tray tooltip and resume (`rumble.lastUrl`) support.
  A clicked upload starts playing by itself, as live streams do, instead of
  waiting behind Rumble's play button.
- **Jellyfin**: your own media server as a fifth site. Enter its addresses
  once on the app's own setup page (**Settings → Jellyfin servers…**), for
  example the home network address and then the Tailscale address; opening
  Jellyfin uses the first one that answers, so it works at home and away.
  Play/Pause, Next and Previous (through Jellyfin's queue) and the tray
  tooltip work for videos and music.
- **Pandora** and **iHeartRadio**: two music and radio sites, sharing one
  page script that reads their player bar. Play/Pause from the tray and the
  media keys, Next/Previous on Pandora (skip and replay), and the artist and
  track in the tray tooltip. Sign in to Pandora in the app to listen.
- **Seeburg 1000**: the background-music internet radio station, through the
  same script. It starts playing when opened; Play/Pause works from the tray
  and media keys, and the tooltip names the song whenever the stream server
  reports one.
- Linux: the window has the menu bar too, with the site entries and a
  Settings menu (Jellyfin servers, the playback switches and Sites). Only
  ImprovedTube and the two ad-blocking switches are left out, since they
  need WebView2.

### Changed

- The menu bar is roomier: each entry has more space around its name, on
  Windows and on Linux, so the row of sites is easier to read and click.
- CI: the Linux x86-64 and ARM64 jobs now fail the run when Linux stops
  building or a test fails there.

## [1.5.0] - 2026-12-01

### Changed

- The app is renamed to **StreamForge**, ahead of support for more sites.
  The program is now `streamforge.exe`, its folders are
  `%APPDATA%\streamforge` and `%LOCALAPPDATA%\streamforge`, and the
  environment variables are `STREAMFORGE_LOG` and
  `STREAMFORGE_SIMULATE_ADS`. On first start the old `duostream` folders
  (or, from 1.0.x, `ai_youtube_twitch`) are moved to the new names, so
  settings and sign-ins carry over.
- New icons: an anvil with a play button. The taskbar and the `.exe` show
  the square icon; on Windows the title bar shows the gear icon. The tray
  icon matches: a fire-coloured play triangle on a dark forge tile, which
  cools to steel grey with pause bars while paused.
- Twitch: the ad blocker reads a request's headers only for Twitch video
  requests, instead of for every request it is shown.
- If the window or the web view cannot be created at startup (for example
  when the WebView2 Runtime is missing), the app shows an error dialog
  instead of closing without a word. The reason is also in the log file.
- Twitch: when a backup stream cannot be used, the reason (refused request,
  missing token, network error) is logged at the `debug` level instead of
  being dropped.
- Twitch: the sign-in token and integrity token copied from the page are
  kept in a type that never prints them, so they cannot reach the log file
  by mistake.
- The "Sign in with Google" User-Agent override (`options.overrideUserAgent`)
  now names the Chrome version of the installed WebView2 runtime instead of
  a fixed Chrome 130, so it does not look outdated as time passes.
- Twitch: the ad blocker's check on every video request is about six times
  faster (30 to 50 ns instead of 220 to 310 ns), playlists in an ad break
  are rewritten three times faster, and quality lists are read twice as
  fast.
- Twitch: reopening a stream whose playlists have not changed no longer
  makes an extra request to check that the stream is still live.
- The tray icon and tooltip are only updated when what they show changes,
  instead of on every message from the page.
- The release build is about 450 KB smaller (full link-time optimisation).

### Added

- Filter lists on every site, ported from Perry's "With blocklists" mode:
  ad and tracker requests matching EasyList, EasyPrivacy and uBlock
  Origin's filter and privacy lists are refused, and the lists' hiding rules
  for YouTube and Twitch are applied as CSS. Brave's `adblock` engine does
  the matching, in about 1 µs per request. On by default. Switch it live
  from **Settings → Block ads with filter lists**, and set your own lists
  with `filterLists.lists`. The lists download in parallel on first start
  (a couple of seconds) and are saved for a week, so later starts load them
  in milliseconds. Changing the lists rebuilds the saved copy, and offline
  an out-of-date copy is used. Windows only, like the Twitch ad blocker.
- Linux: the app builds and runs with WebKitGTK, on X11 and Wayland. The
  menu bar, ImprovedTube, Twitch ad blocking and the saved zoom level stay
  Windows-only.
- `scripts/ci.ps1` runs every CI check locally, the Linux ones through WSL.
- `THIRD-PARTY-NOTICES.md`, with the MIT notice of the `vaft` code the
  Twitch ad blocker is ported from. Releases include it next to the `.exe`.
- Benchmarks (`cargo bench`) of the ad blockers' hot paths, also run
  in CI.
- A Release workflow: pushing a version tag builds the app and publishes it
  as a GitHub release, with that version's changelog section as its notes.

### Fixed

- Another program using port 26641 no longer stops the app from starting.
  Only one copy still runs at a time, now through a lock file in the app's
  data folder, and a second launch hands its link to the running copy over
  a random local port.

### Security

- Only a program that can read the user's own files can make the running
  app open a link or come to the front: a later copy must present a random
  token that the running copy stores in a file private to the user.
- Twitch: the ad blocker's answers are readable only by Twitch's own pages
  (`https://*.twitch.tv`), instead of by any page that asked.

## [1.1.0] - 2026-11-26

### Fixed

- Twitch: a playlist request is always answered, even if handling it fails
  unexpectedly. Before, a crash on the background thread left the player
  waiting on that request until the page was reloaded.
- Twitch: while searching for an ad-free backup stream (up to 18 requests),
  the stream is no longer locked, so the player's other requests for it are
  not held up.
- Twitch: when a stream restarts, its old playlist URLs are forgotten instead
  of still pointing at the dead stream.
- Twitch: each stream remembers which version of Twitch's playlist API it
  uses, so watching two streams at once (for example a raid preview) no
  longer sends one of them to the wrong API.
- Twitch: an unknown playlist URL is fetched without holding the ad
  blocker's shared lock.

### Changed

- The app is renamed to **Duostream**. The program is now `duostream.exe`,
  its folders are `%APPDATA%\duostream` and `%LOCALAPPDATA%\duostream`, and
  the environment variables are `DUOSTREAM_LOG` and
  `DUOSTREAM_SIMULATE_ADS`. On first start the old `ai_youtube_twitch`
  folders are moved over, so settings and sign-ins are kept.
- Twitch ad blocking runs on a fixed pool of 4 worker threads instead of a
  new thread for every playlist request (about one every 2 seconds per
  stream).
- Twitch: streams not watched for 30 minutes are forgotten when another is
  opened, and an ad break's consumed segments are forgotten when it ends, so
  memory no longer grows over a long session.
- Twitch: ad segments are answered with the built-in blank video without
  copying it, and request classification on the UI thread no longer waits
  behind background writers.
- If the ad blocker cannot start, Twitch plays normally (with ads) and the
  reason is logged, instead of the app failing.

## [1.0.1] - 2026-11-25

### Added

- Log file at `%LOCALAPPDATA%\ai_youtube_twitch\logs\app.log`
  (`~/.local/share/ai_youtube_twitch/logs/app.log` on Linux). Release builds
  have no console, so warnings and errors were lost before. The log is
  rotated to `app.log.1` at startup once it reaches 1 MiB. Set
  `AI_YOUTUBE_TWITCH_LOG` to `error`, `warn`, `info`, `debug`, `trace` or
  `off` to change the level (default `info`).
- Continuous integration (GitHub Actions): formatting, Clippy with
  `-D warnings`, tests and docs on Windows, a build check for the minimum
  supported Rust version, and a non-blocking Linux build (x86-64 and ARM64)
  that reports progress toward Linux support.
- `LICENSE-MIT` and `LICENSE-APACHE`: the app's own code is available under
  either license. The bundled ImprovedTube files keep their own license.
- This changelog.

### Changed

- The titles of videos and streams being watched are logged only at the
  `debug` level, so viewing history is not written to disk by default.
- `Cargo.toml` now declares the license, repository, authors and minimum
  Rust version (1.90), and the description no longer calls Twitch support
  "planned".
- Source formatted with `rustfmt`.

## [1.0.0] - 2026-10-23

### Added

- Desktop player for YouTube and Twitch in a native WebView2 window, with a
  menu bar to switch sites, a tray icon, global media keys, single-instance
  handoff of URLs, and saved window geometry and zoom.
- YouTube in-player ad blocking.
- Bundled ImprovedTube extension for YouTube, with its settings in a window
  of their own.
- Twitch ad blocking, a Rust port of TwitchAdSolutions' `vaft` script
  (version 37.0.0), toggled from Settings in the menu bar.

[Unreleased]: https://github.com/Grubester2001/StreamForge/compare/v4.0.0...HEAD
[4.0.0]: https://github.com/Grubester2001/StreamForge/compare/v3.2.0...v4.0.0
[3.2.0]: https://github.com/Grubester2001/StreamForge/compare/v3.1.0...v3.2.0
[3.1.0]: https://github.com/Grubester2001/StreamForge/compare/v3.0.0...v3.1.0
[3.0.0]: https://github.com/Grubester2001/StreamForge/compare/v2.0.0...v3.0.0
[2.0.0]: https://github.com/Grubester2001/StreamForge/compare/v1.10.0...v2.0.0
[1.10.0]: https://github.com/Grubester2001/StreamForge/compare/v1.9.0...v1.10.0
[1.9.0]: https://github.com/Grubester2001/StreamForge/compare/v1.5.0...v1.9.0
[1.5.0]: https://github.com/Grubester2001/StreamForge/compare/v1.1.0...v1.5.0
[1.1.0]: https://github.com/Grubester2001/StreamForge/compare/v1.0.1...v1.1.0
[1.0.1]: https://github.com/Grubester2001/StreamForge/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/Grubester2001/StreamForge/releases/tag/v1.0.0
