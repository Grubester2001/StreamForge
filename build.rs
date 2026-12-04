//! Build script. Two jobs:
//!
//! 1. **Embed the bundled browser extensions** (`extensions/*`) into the
//!    binary. It writes `$OUT_DIR/extensions.rs`, a list of
//!    `(relative path, include_bytes!(...))` pairs plus a content hash per
//!    extension folder,
//!    which src/extensions.rs unpacks at runtime. This keeps the app a
//!    single portable `.exe`.
//!
//! 2. **Embed Windows resources** into the `.exe`:
//!    * the **icon** (`assets/icon.ico`) that Explorer, the taskbar, Alt+Tab
//!      and desktop shortcuts show for the file;
//!    * **version info** (the "Details" tab of the file's Properties dialog).
//!
//!    This is separate from the window icon set in src/window.rs, which is
//!    applied at runtime to the open window. `winresource` compiles the
//!    resources with `rc.exe` from the Windows SDK (installed with Visual
//!    Studio Build Tools), which the MSVC Rust toolchain already requires.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    embed_extensions();

    // Check the *target* OS, not the host, so cross-compiling to Linux does
    // not try to embed Windows resources.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set(
            "FileDescription",
            "StreamForge: video, live stream and radio player",
        )
        .set("ProductName", "StreamForge")
        .set("OriginalFilename", "streamforge.exe");
    // A broken resource should fail the build loudly rather than silently
    // produce an exe without an icon.
    res.compile()
        .expect("failed to embed Windows resources (icon / version info)");
}

/// Write `$OUT_DIR/extensions.rs` with every file under `extensions/<name>/`.
fn embed_extensions() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("extensions");
    // A directory path makes cargo rescan everything under it for changes.
    println!("cargo:rerun-if-changed={}", root.display());

    let mut files = Vec::new();
    if root.is_dir() {
        for entry in std::fs::read_dir(&root).expect("read extensions/") {
            let path = entry.expect("read extensions/ entry").path();
            // Only extension folders; loose files (README.md) are not embedded.
            if path.is_dir() {
                collect(&path, &mut files);
            }
        }
    }
    // Sorted, so the generated file and the hash do not depend on the order
    // the OS lists directories in.
    files.sort();

    // One hash per extension folder, so changing one extension does not make
    // the app reinstall the others (which would lose their settings).
    // `BTreeMap` keeps the folders sorted, for a stable generated file.
    let mut hashes: std::collections::BTreeMap<String, Fnv> = std::collections::BTreeMap::new();
    let mut out = String::from("/// (path relative to `extensions/`, file contents)\n");
    out.push_str("pub static FILES: &[(&str, &[u8])] = &[\n");
    for path in &files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = std::fs::read(path).expect("read extension file");
        let folder = rel.split('/').next().unwrap_or_default().to_owned();
        let hash = hashes.entry(folder).or_insert_with(Fnv::new);
        hash.write(rel.as_bytes());
        hash.write(&bytes);
        // `{:?}` produces an escaped string literal, safe for any file name.
        writeln!(
            out,
            "    ({:?}, include_bytes!({:?})),",
            rel,
            path.to_string_lossy()
        )
        .unwrap();
    }
    out.push_str("];\n");
    out.push_str(
        "/// (extension folder, a stamp that changes whenever one of its files \
         changes)\npub static STAMPS: &[(&str, &str)] = &[\n",
    );
    for (folder, hash) in &hashes {
        writeln!(out, "    ({folder:?}, \"{:016x}\"),", hash.0).unwrap();
    }
    out.push_str("];\n");

    let dest = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("extensions.rs");
    std::fs::write(dest, out).expect("write extensions.rs");
}

fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read extension dir") {
        let path = entry.expect("read extension dir entry").path();
        if path.is_dir() {
            collect(&path, files);
        } else {
            files.push(path);
        }
    }
}

/// FNV-1a: tiny, dependency-free and stable across Rust versions.
struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
}
