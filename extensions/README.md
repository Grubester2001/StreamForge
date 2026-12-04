# Bundled browser extensions

These folders are embedded into the app at build time (see `build.rs` and
`src/extensions.rs`), unpacked to
`%LOCALAPPDATA%\streamforge\extensions\` on first run, and installed into
the WebView2 profile.

## sponsorblock

**SponsorBlock**, from <https://github.com/ajayyy/SponsorBlock>, release
6.1.7: the contents of that release's `ChromeExtension.zip`, unmodified,
plus the repository's `LICENSE`.

License: GNU GPL-3.0 (`sponsorblock/LICENSE`). The source code of the
release is at <https://github.com/ajayyy/SponsorBlock/releases/tag/6.1.7>.

To update: replace the folder's contents with the new release's
`ChromeExtension.zip` (keep `LICENSE`), and update the version here and in
THIRD-PARTY-NOTICES.md. Each extension has its own stamp, so updating one
does not reinstall the others.

ImprovedTube was bundled here up to 1.x. StreamForge 2.0.0 replaced it with
its own YouTube tweaks (src/youtube_tweaks.rs), which also run on Linux.

BetterTTV is not here: its license does not allow redistributing it, so the
app downloads it when it is switched on (src/betterttv.rs).
