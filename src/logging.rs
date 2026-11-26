//! Log file.
//!
//! Release builds have no console (`windows_subsystem = "windows"` in
//! main.rs), so anything printed to stderr is lost. This module installs a
//! [`log`] backend that appends to
//! `%LOCALAPPDATA%\ai_youtube_twitch\logs\app.log`
//! (`~/.local/share/ai_youtube_twitch/logs/app.log` on Linux). Debug builds
//! also echo every line to stderr.
//!
//! The rest of the app logs through the `log` crate's macros, with the old
//! `[tag]` prefixes as targets, e.g.
//! `log::warn!(target: "config", "...")`. (A Rust *macro* such as `warn!`
//! is expanded at compile time, a bit like a Python decorator that writes
//! code; the `target:` part is the macro's own syntax, not a keyword
//! argument.)
//!
//! * **Rotation**: at startup, a log of [`MAX_LOG_BYTES`] or more is renamed
//!   to `app.log.1` (replacing the previous one), so at most two files exist.
//! * **Level**: `info` by default. Set the [`LEVEL_ENV`] environment variable
//!   to `error`, `warn`, `info`, `debug`, `trace` or `off` to change it.

use log::{LevelFilter, Log, Metadata, Record};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::time::SystemTime;

/// Environment variable that overrides the log level.
pub const LEVEL_ENV: &str = "AI_YOUTUBE_TWITCH_LOG";

/// A log at least this large is rotated at startup (1 MiB).
pub const MAX_LOG_BYTES: u64 = 1024 * 1024;

/// Name of the current log file inside the logs folder.
const FILE_NAME: &str = "app.log";

/// Name the previous log file is rotated to.
const ROTATED_FILE_NAME: &str = "app.log.1";

/// The installed backend: an optional file plus an optional stderr echo.
struct FileLogger {
    /// `None` when the file could not be opened; lines then only reach
    /// stderr (debug builds).
    file: Option<File>,
    level: LevelFilter,
    echo_to_stderr: bool,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format_line(SystemTime::now(), record);
        if let Some(file) = &self.file {
            // `Write` is implemented for `&File`, so several threads can
            // write through a shared reference without a Mutex. Each line is
            // one `write_all` on a file opened in append mode, so lines from
            // different threads do not interleave. A failed log write is
            // deliberately ignored: logging must never take the app down.
            let _ = (&*file).write_all(line.as_bytes());
        }
        if self.echo_to_stderr {
            eprint!("{line}");
        }
    }

    fn flush(&self) {
        // Nothing is buffered: every line is written straight to the file.
    }
}

/// Install the logger. Call once, first thing in `main`.
///
/// # Arguments
///
/// * `dir` - Folder for the log files; created if missing.
///
/// Never fails: if the file cannot be opened the logger is still installed
/// (stderr only, in debug builds) and the reason is logged as a warning.
pub fn init(dir: &Path) {
    let level = level_from(std::env::var(LEVEL_ENV).ok().as_deref());
    let opened = open_log_file(dir);
    let (file, open_error) = match opened {
        Ok(file) => (Some(file), None),
        Err(err) => (None, Some(err)),
    };
    let logger = FileLogger {
        file,
        level,
        echo_to_stderr: cfg!(debug_assertions),
    };
    // `log` needs a logger that lives for the whole program (`'static`).
    // `Box::leak` hands the heap allocation over for good; it is made once
    // per run, so nothing actually leaks over time.
    if log::set_logger(Box::leak(Box::new(logger))).is_ok() {
        log::set_max_level(level);
    }
    if let Some(err) = open_error {
        log::warn!(target: "log", "could not open the log file in {}: {err}", dir.display());
    }
}

/// Parse a level name (case-insensitive); unknown or missing means `Info`.
///
/// # Arguments
///
/// * `value` - The [`LEVEL_ENV`] value, if set.
///
/// # Returns
///
/// The level to log at.
fn level_from(value: Option<&str>) -> LevelFilter {
    value
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(LevelFilter::Info)
}

/// Create `dir`, rotate an oversized log, and open the current one for
/// appending.
///
/// # Arguments
///
/// * `dir` - Folder for the log files.
///
/// # Returns
///
/// The open log file.
///
/// # Errors
///
/// Returns the I/O error if the folder cannot be created or the file cannot
/// be opened. A failed rotation is not an error: the old file is appended to.
fn open_log_file(dir: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    let path = dir.join(FILE_NAME);
    rotate_if_large(&path, &dir.join(ROTATED_FILE_NAME));
    OpenOptions::new().create(true).append(true).open(path)
}

/// Rename `current` to `rotated` if it has reached [`MAX_LOG_BYTES`].
/// `fs::rename` replaces an existing `rotated` on both Windows and Linux.
fn rotate_if_large(current: &Path, rotated: &Path) {
    let is_large = fs::metadata(current).is_ok_and(|m| m.len() >= MAX_LOG_BYTES);
    if is_large {
        let _ = fs::rename(current, rotated);
    }
}

/// One log line: `2026-11-25T10:00:00.123Z WARN  config: message\n`.
///
/// # Arguments
///
/// * `time` - When the record was logged (UTC in the output).
/// * `record` - The record from the `log` macros.
///
/// # Returns
///
/// The formatted line, ending in a newline.
fn format_line(time: SystemTime, record: &Record<'_>) -> String {
    format!(
        "{} {:<5} {}: {}\n",
        humantime::format_rfc3339_millis(time),
        record.level(),
        record.target(),
        record.args()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use log::Level;
    use std::path::PathBuf;
    use std::time::Duration;

    /// A fresh, empty folder under the OS temp dir for one test.
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ai_youtube_twitch_test_logging_{name}"));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn parses_levels() {
        assert_eq!(level_from(None), LevelFilter::Info);
        assert_eq!(level_from(Some("debug")), LevelFilter::Debug);
        assert_eq!(level_from(Some(" WARN ")), LevelFilter::Warn);
        assert_eq!(level_from(Some("off")), LevelFilter::Off);
        assert_eq!(level_from(Some("nonsense")), LevelFilter::Info);
    }

    #[test]
    fn formats_a_line() {
        let time = SystemTime::UNIX_EPOCH + Duration::from_millis(1_764_064_800_123);
        let line = format_line(
            time,
            &Record::builder()
                .level(Level::Warn)
                .target("config")
                .args(format_args!("bad value {}", 42))
                .build(),
        );
        assert_eq!(
            line,
            "2025-11-25T10:00:00.123Z WARN  config: bad value 42\n"
        );
    }

    #[test]
    fn creates_and_appends() {
        let dir = temp_dir("append");
        (&open_log_file(&dir).expect("open log"))
            .write_all(b"one\n")
            .expect("write");
        (&open_log_file(&dir).expect("reopen log"))
            .write_all(b"two\n")
            .expect("write");
        assert_eq!(
            fs::read_to_string(dir.join(FILE_NAME)).expect("read"),
            "one\ntwo\n"
        );
        fs::remove_dir_all(&dir).expect("clean up");
    }

    #[test]
    fn rotates_only_large_logs() {
        let dir = temp_dir("rotate");
        fs::create_dir_all(&dir).expect("create dir");
        let current = dir.join(FILE_NAME);
        let rotated = dir.join(ROTATED_FILE_NAME);

        fs::write(&current, b"small").expect("write");
        rotate_if_large(&current, &rotated);
        assert!(current.exists() && !rotated.exists());

        fs::write(&rotated, b"older").expect("write");
        let large_size = usize::try_from(MAX_LOG_BYTES).expect("fits in usize");
        fs::write(&current, vec![b'x'; large_size]).expect("write");
        rotate_if_large(&current, &rotated);
        assert!(!current.exists());
        assert_eq!(
            fs::metadata(&rotated).expect("rotated").len(),
            MAX_LOG_BYTES
        );
        fs::remove_dir_all(&dir).expect("clean up");
    }
}
