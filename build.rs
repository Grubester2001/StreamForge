//! Build script. Three jobs:
//!
//! 1. **Embed the bundled browser extensions** (`extensions/*`) into the
//!    binary. It writes `$OUT_DIR/extensions.rs`, a list of
//!    `(relative path, include_bytes!(...))` pairs plus a content hash per
//!    extension folder,
//!    which src/extensions.rs unpacks at runtime. This keeps the app a
//!    single portable `.exe`.
//!
//! 2. **Generate the built-in site table** from `src/platform/sites.toml`:
//!    a `Platform` constant per site (`Platform::Youtube`) and a static
//!    table with each site's details and its scripts' source, written to
//!    `$OUT_DIR/sites.rs` and included by src/platform/mod.rs. Nothing is
//!    parsed at runtime, and a mistake in the file fails the build. Sites
//!    the user adds in config.json join the table at startup.
//!
//! 3. **Embed Windows resources** into the `.exe`:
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
    generate_sites();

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

/// One `[[site]]` of src/platform/sites.toml (see that file for the fields).
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteEntry {
    id: String,
    name: String,
    home: Option<String>,
    domain: Option<String>,
    builtin: Option<String>,
    #[serde(default)]
    sign_in: Vec<String>,
    #[serde(default)]
    forgets_volume: bool,
    scripts: Vec<ScriptEntry>,
}

/// A `scripts` entry: a path, or a table with a condition or a built-in.
#[derive(serde::Deserialize)]
// `untagged`: serde tries each variant in turn, like checking
// `isinstance(entry, str)` and then the dict's keys in Python.
#[serde(untagged, deny_unknown_fields)]
enum ScriptEntry {
    File(String),
    When { file: String, when: String },
    Builtin { builtin: String },
}

/// The whole of sites.toml.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SitesFile {
    site: Vec<SiteEntry>,
}

/// Write `$OUT_DIR/sites.rs` from src/platform/sites.toml.
///
/// The names in `builtin` and `when` become variants of `Place`, `Builtin`
/// and `Setting` (src/platform/mod.rs) in kebab-to-Pascal case, so a name
/// the app does not know is a compile error there.
fn generate_sites() {
    let platform_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"))
        .join("src/platform");
    // The folder, so editing any script also regenerates the table.
    println!("cargo:rerun-if-changed={}", platform_dir.display());
    let text = std::fs::read_to_string(platform_dir.join("sites.toml")).expect("read sites.toml");
    let file: SitesFile = toml::from_str(&text).unwrap_or_else(|e| panic!("sites.toml: {e}"));

    let mut constants = String::new();
    let mut all = String::new();
    let mut table = String::new();
    let mut seen = std::collections::HashSet::new();
    // `enumerate` pairs each entry with its position, like Python's.
    for (index, site) in file.site.iter().enumerate() {
        let id = site.id.as_str();
        assert!(
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "sites.toml: id {id:?} must be lowercase letters and digits"
        );
        assert!(seen.insert(id), "sites.toml: id {id:?} appears twice");
        let constant = pascal_case(id);
        writeln!(
            constants,
            "    /// {}.\n    pub const {constant}: Platform = Platform({index});",
            site.name
        )
        .expect("write to String");
        write!(all, "Platform::{constant}, ").expect("write to String");

        let place = match (&site.builtin, &site.home, &site.domain) {
            (Some(builtin), None, None) => format!("Place::{}", pascal_case(builtin)),
            (None, Some(home), Some(domain)) => {
                format!("Place::Web {{ home: {home:?}, domain: {domain:?} }}")
            }
            _ => panic!("sites.toml: {id:?} needs `home` and `domain`, or only `builtin`"),
        };
        let scripts: Vec<String> = site
            .scripts
            .iter()
            .map(|entry| match entry {
                ScriptEntry::File(path) => {
                    format!(
                        "Script::Always({:?})",
                        script_source(&platform_dir, path, id)
                    )
                }
                ScriptEntry::When { file, when } => format!(
                    "Script::When(Setting::{}, {:?})",
                    pascal_case(when),
                    script_source(&platform_dir, file, id)
                ),
                ScriptEntry::Builtin { builtin } => {
                    format!("Script::Builtin(Builtin::{})", pascal_case(builtin))
                }
            })
            .collect();
        writeln!(
            table,
            "    Site {{ id: {id:?}, name: {:?}, place: {place}, sign_in: &{:?}, \
             forgets_volume: {}, scripts: &[{}] }},",
            site.name,
            site.sign_in,
            site.forgets_volume,
            scripts.join(", ")
        )
        .expect("write to String");
    }
    assert!(!file.site.is_empty(), "sites.toml lists no site");

    // The constants are named like enum variants (`Platform::Youtube`), so
    // the lint for upper-case constant names is allowed on them.
    let out = format!(
        "/// The sites of src/platform/sites.toml, each named by its id,\n\
         /// capitalised.\n\
         #[allow(non_upper_case_globals)]\n\
         impl Platform {{\n{constants}\n    \
         /// The built-in sites, in menu order.\n    \
         pub const BUILT_IN: &[Platform] = &[{all}];\n}}\n\n\
         /// Each built-in site's details, in the order of [`Platform::BUILT_IN`].\n\
         static BUILT_IN_SITES: [Site; {count}] = [\n{table}];\n",
        count = file.site.len()
    );
    let dest = PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo")).join("sites.rs");
    std::fs::write(dest, out).expect("write sites.rs");
}

/// The source of src/platform/`path`, with `__SITE_ID__` replaced by `id`.
fn script_source(platform_dir: &Path, path: &str, id: &str) -> String {
    assert!(
        !path.contains(".."),
        "sites.toml: script {path:?} must be inside src/platform"
    );
    std::fs::read_to_string(platform_dir.join(path))
        .unwrap_or_else(|e| panic!("sites.toml: script {path:?} of {id:?}: {e}"))
        .replace("__SITE_ID__", id)
}

/// `twitch-adblock` -> `TwitchAdblock`, `youtube` -> `Youtube`.
fn pascal_case(name: &str) -> String {
    name.split('-')
        .flat_map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_ascii_uppercase())
                .into_iter()
                .chain(chars)
        })
        .collect()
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
