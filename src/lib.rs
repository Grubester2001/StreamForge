//! The platform-independent core of StreamForge, as a library.
//!
//! The app itself is the `streamforge` binary (src/main.rs), which builds on
//! these modules. Keeping them in a library lets the benchmarks (benches/)
//! and doc tests use them, the way a Python package is imported by its
//! scripts and test suite.
//!
//! | Module              | What it holds                                      |
//! |---------------------|----------------------------------------------------|
//! | [`blocklist`]       | Filter-list ad and tracker blocking, on all sites  |
//! | [`config`]          | The settings file                                  |
//! | [`http`]            | The HTTP client the ad blockers share              |
//! | [`jellyfin`]        | Jellyfin servers: addresses, setup page, choosing  |
//! | [`platform`]        | Which sites exist and what differs between them    |
//! | [`random`]          | Random identifiers                                 |
//! | [`twitch_adblock`]  | Twitch ad blocking (a port of `vaft`)              |

pub mod blocklist;
pub mod config;
pub mod http;
pub mod jellyfin;
pub mod platform;
pub mod random;
pub mod twitch_adblock;
