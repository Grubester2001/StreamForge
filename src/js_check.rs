//! Test helper: check that page scripts, as Rust fills them, are valid
//! JavaScript.
//!
//! A page script that does not parse fails silently in the web view, so a
//! unit test that only looks for strings in it passes all the same (a
//! duplicate `const` once broke the speed controller everywhere). Node's
//! `node --check` parses a file without running it.
//!
//! Where Node is not installed the check is skipped with a note, except on
//! CI (GitHub sets `CI`), whose runners have Node, so it fails there.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Numbers the calls of [`assert_parse`] in this test process.
static CALLS: AtomicUsize = AtomicUsize::new(0);

/// Panic unless every script in `scripts` parses.
///
/// # Arguments
///
/// * `scripts` - Each script's name (for the failure message) and source.
///
/// # Panics
///
/// When a script does not parse, when it cannot be written to the temp
/// folder, or when Node is missing on CI.
pub(crate) fn assert_parse(scripts: &[(&str, &str)]) {
    // One folder per call, so tests running in parallel never share a
    // file. `fetch_add` returns the old value and adds 1 in one step, so
    // two threads never get the same number.
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "streamforge-js-check-{}-{call}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("the temp folder is writable");
    let mut failures = Vec::new();
    for (index, (name, source)) in scripts.iter().enumerate() {
        let file = dir.join(format!("{index}.js"));
        std::fs::write(&file, source).expect("the temp folder is writable");
        let output = match Command::new("node").arg("--check").arg(&file).output() {
            Ok(output) => output,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let _ = std::fs::remove_dir_all(&dir);
                assert!(
                    std::env::var_os("CI").is_none(),
                    "node is needed to check the page scripts on CI"
                );
                eprintln!("node not found: page scripts not checked");
                return;
            }
            Err(e) => panic!("could not run node: {e}"),
        };
        if !output.status.success() {
            failures.push(format!(
                "{name}:\n{}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        failures.is_empty(),
        "scripts that do not parse:\n{}",
        failures.join("\n")
    );
}
