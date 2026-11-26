# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/BrandonG2001/ai_youtube_twitch/compare/v1.0.1...HEAD
[1.0.1]: https://github.com/BrandonG2001/ai_youtube_twitch/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/BrandonG2001/ai_youtube_twitch/releases/tag/v1.0.0
