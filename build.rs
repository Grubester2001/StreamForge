//! Build script: embeds Windows *resources* into the `.exe`:
//!
//! * the **icon** (`assets/icon.ico`) that Explorer, the taskbar, Alt+Tab
//!   and desktop shortcuts show for the file;
//! * **version info** (the "Details" tab of the file's Properties dialog).
//!
//! This is separate from the window icon set in src/window.rs, which is
//! applied at runtime to the open window.
//!
//! `winresource` compiles the resources with `rc.exe` from the Windows SDK
//! (installed with Visual Studio Build Tools), which the MSVC Rust toolchain
//! already requires.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    // Check the *target* OS, not the host, so cross-compiling to Linux does
    // not try to embed Windows resources.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set("FileDescription", "YouTube & Twitch Player")
        .set("ProductName", "YouTube & Twitch Player (ai_youtube_twitch)")
        .set("OriginalFilename", "ai_youtube_twitch.exe");
    // A broken resource should fail the build loudly rather than silently
    // produce an exe without an icon.
    res.compile().expect("failed to embed Windows resources (icon / version info)");
}
