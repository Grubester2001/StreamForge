# Bundled browser extensions

These folders are embedded into the app at build time (see `build.rs` and
`src/extensions.rs`), unpacked to
`%LOCALAPPDATA%\ai_youtube_twitch\extensions\` on first run, and installed into
the WebView2 profile.

## improvedtube

**ImprovedTube** ("Improve YouTube!"), from
<https://github.com/code-charity/youtube>, Manifest V3 version 4.
Only the files the browser loads are kept: `manifest.json`,
`background.js`, `js&css/`, `menu/`, `_locales/` and `LICENSE`. Its tests,
build scripts and npm files are left out. The files are unmodified.

License: see `improvedtube/LICENSE`. Contributions to the extension are
under GNU AGPL-3.0.

To update: download the repository again, and replace the files listed
above with the new ones. The app reinstalls the extension automatically when
the files change.
