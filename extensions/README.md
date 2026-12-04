# Bundled browser extensions

These folders are embedded into the app at build time (see `build.rs` and
`src/extensions.rs`), unpacked to
`%LOCALAPPDATA%\streamforge\extensions\` on first run, and installed into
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

## sponsorblock

**SponsorBlock**, from <https://github.com/ajayyy/SponsorBlock>, release
6.1.7: the contents of that release's `ChromeExtension.zip`, unmodified,
plus the repository's `LICENSE`.

License: GNU GPL-3.0 (`sponsorblock/LICENSE`). The source code of the
release is at <https://github.com/ajayyy/SponsorBlock/releases/tag/6.1.7>.

To update: replace the folder's contents with the new release's
`ChromeExtension.zip` (keep `LICENSE`), and update the version here and in
THIRD-PARTY-NOTICES.md. Each extension has its own stamp, so updating it
does not reinstall ImprovedTube.

BetterTTV is not here: its license does not allow redistributing it, so the
app downloads it when it is switched on (src/betterttv.rs).
