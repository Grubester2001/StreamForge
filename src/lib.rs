//! The platform-independent core of Duostream, as a library.
//!
//! The app itself is the `duostream` binary (src/main.rs), which builds on
//! these modules. Keeping them in a library lets the benchmarks (benches/)
//! and doc tests use them, the way a Python package is imported by its
//! scripts and test suite.
//!
//! | Module              | What it holds                                      |
//! |---------------------|----------------------------------------------------|
//! | [`config`]          | The settings file                                  |
//! | [`platform`]        | Which sites exist and what differs between them    |
//! | [`random`]          | Random identifiers                                 |
//! | [`twitch_adblock`]  | Twitch ad blocking (a port of `vaft`)              |

pub mod config;
pub mod platform;
pub mod random;
pub mod twitch_adblock;
