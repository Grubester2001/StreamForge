//! BetterTTV on Twitch (`"twitch": { "betterTtv": true }`).
//!
//! BetterTTV's licence allows using it but not redistributing it, so,
//! unlike the bundled extensions (src/extensions.rs), the app does not ship
//! it. When it is switched on, the app downloads the official release from
//! <https://github.com/night/betterttv/releases> onto the user's computer
//! ([`prepare`]) and checks for a newer one at each start.
//!
//! The release is BetterTTV's web build (`betterttv.js`, `betterttv.css`
//! and `assets/`), the same files its browser extension loads into Twitch.
//! The app loads them the same way: a `<script>` tag on Twitch pages
//! ([`loader_js`]), pointing at the app's own address
//! (`http://streamforge.localhost/betterttv/...`), which answers from the
//! downloaded copy ([`serve`]). BetterTTV finds its CSS and images next to
//! its script, so every file is served from there.
//!
//! Its settings are in Twitch's chat settings, under "BetterTTV", and are
//! kept by BetterTTV itself in the site's storage.

use crate::http::{HttpClient, HttpError, HttpRequest};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// GitHub's description of BetterTTV's latest release (JSON).
const LATEST_RELEASE_API: &str = "https://api.github.com/repos/night/betterttv/releases/latest";

/// The release file the web build comes in.
const RELEASE_ASSET: &str = "betterttv.tar.gz";

/// Written next to the unpacked files; holds the release's tag.
const VERSION_FILE: &str = ".streamforge_version";

/// The script BetterTTV starts from; a release without it is not one.
const ENTRY_SCRIPT: &str = "betterttv.js";

/// The path the app serves the files under, below its own origin.
pub const URL_PATH: &str = "/betterttv/";

/// Why BetterTTV could not be downloaded or unpacked.
#[derive(Debug, thiserror::Error)]
pub enum BetterTtvError {
    /// No response from GitHub.
    #[error(transparent)]
    Http(#[from] HttpError),
    /// GitHub answered, but not with the file.
    #[error("GitHub answered {status} for {url}")]
    Status { status: u16, url: String },
    /// The release description was not the JSON GitHub documents.
    #[error("unexpected release description from GitHub: {0}")]
    BadJson(#[from] serde_json::Error),
    /// The download held no `betterttv.js`.
    #[error("the download is not a BetterTTV release (it has no {ENTRY_SCRIPT})")]
    NotARelease,
    /// Writing the files failed (or the archive was damaged).
    #[error("could not unpack BetterTTV: {0}")]
    Io(#[from] io::Error),
}

/// The folder BetterTTV is unpacked to.
///
/// # Arguments
///
/// * `data_dir` - The app's local data folder.
pub fn install_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("betterttv")
}

/// The release tag of the copy in `dir`, if a complete one is there.
///
/// # Arguments
///
/// * `dir` - The install folder ([`install_dir`]).
pub fn installed_version(dir: &Path) -> Option<String> {
    if !dir.join(ENTRY_SCRIPT).is_file() {
        return None;
    }
    fs::read_to_string(dir.join(VERSION_FILE))
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

/// Make sure a copy of BetterTTV is in `dir`, updated to the latest release
/// when GitHub can be reached. Blocking: run it on a background thread.
///
/// # Arguments
///
/// * `client` - Reaches GitHub.
/// * `dir` - The install folder ([`install_dir`]).
///
/// # Returns
///
/// The release tag of the copy now in `dir`. Without a connection, the copy
/// already there (an update failure is logged).
///
/// # Errors
///
/// Returns the download or unpack error when there is no usable copy.
pub fn prepare(client: &dyn HttpClient, dir: &Path) -> Result<String, BetterTtvError> {
    match update(client, dir) {
        Ok(version) => Ok(version),
        Err(e) => match installed_version(dir) {
            Some(version) => {
                log::warn!(target: "betterttv", "could not check for an update, using {version}: {e}");
                Ok(version)
            }
            None => Err(e),
        },
    }
}

/// Download and unpack the latest release, unless `dir` already has it.
fn update(client: &dyn HttpClient, dir: &Path) -> Result<String, BetterTtvError> {
    let latest = latest_tag(client)?;
    if installed_version(dir).as_deref() == Some(latest.as_str()) {
        return Ok(latest);
    }
    log::info!(target: "betterttv", "downloading {latest}");
    let url =
        format!("https://github.com/night/betterttv/releases/download/{latest}/{RELEASE_ASSET}");
    let archive = get(client, &url)?;
    install(&archive, dir, &latest)?;
    log::info!(target: "betterttv", "installed {latest}");
    Ok(latest)
}

/// The latest release's tag, from GitHub's API.
fn latest_tag(client: &dyn HttpClient) -> Result<String, BetterTtvError> {
    /// The one field read from GitHub's release description.
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
    }
    let body = get(client, LATEST_RELEASE_API)?;
    let release: Release = serde_json::from_slice(&body)?;
    Ok(release.tag_name)
}

/// GET `url`, failing on any status but 200.
fn get(client: &dyn HttpClient, url: &str) -> Result<Vec<u8>, BetterTtvError> {
    // GitHub's API refuses requests without a User-Agent.
    const HEADERS: &[(&str, &str)] = &[("User-Agent", "StreamForge")];
    let response = client.send(&HttpRequest::get(url, HEADERS))?;
    if response.status != 200 {
        return Err(BetterTtvError::Status {
            status: response.status,
            url: url.to_owned(),
        });
    }
    Ok(response.body)
}

/// Unpack the `.tar.gz` `archive` into `dir`, replacing what was there.
///
/// The files go to a folder beside `dir` first, which replaces `dir` only
/// once they are all there, so a failed or interrupted unpack never leaves
/// a half-written copy in use.
fn install(archive: &[u8], dir: &Path, version: &str) -> Result<(), BetterTtvError> {
    let staging = dir.with_extension("new");
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging)?;

    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?;
        // Source maps (7.8 MB) are for debugging BetterTTV itself.
        if path.extension().is_some_and(|ext| ext == "map") {
            continue;
        }
        // `unpack_in` refuses paths that would leave `staging` (`..`,
        // absolute paths), so a damaged archive cannot write elsewhere.
        entry.unpack_in(&staging)?;
    }
    if !staging.join(ENTRY_SCRIPT).is_file() {
        fs::remove_dir_all(&staging)?;
        return Err(BetterTtvError::NotARelease);
    }
    fs::write(staging.join(VERSION_FILE), version)?;

    if dir.exists() {
        fs::remove_dir_all(dir)?;
    }
    fs::rename(&staging, dir)?;
    Ok(())
}

/// A file of the downloaded copy, for the app's own address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedFile {
    pub body: Vec<u8>,
    pub content_type: &'static str,
}

/// Answer a request for `url_path` (below [`URL_PATH`]) from the copy in
/// `dir`.
///
/// # Arguments
///
/// * `dir` - The install folder ([`install_dir`]).
/// * `url_path` - The request's path, such as `/betterttv/betterttv.js`.
///
/// # Returns
///
/// The file, or `None` if the path is not one of BetterTTV's file types, is
/// not below [`URL_PATH`], tries to leave the folder, or does not exist.
pub fn serve(dir: &Path, url_path: &str) -> Option<ServedFile> {
    let relative = Path::new(url_path.strip_prefix(URL_PATH)?);
    // Only plain names: no `..`, no root, no drive letters.
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let content_type = content_type(relative)?;
    let body = fs::read(dir.join(relative)).ok()?;
    Some(ServedFile { body, content_type })
}

/// The MIME type of the file types BetterTTV's web build contains.
fn content_type(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ext.as_str() {
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "ogg" => "audio/ogg",
        _ => return None,
    })
}

/// A script that starts BetterTTV in a Twitch page, once per document.
///
/// # Arguments
///
/// * `origin` - The app's own origin, ending in `/` (for example
///   `http://streamforge.localhost/`).
/// * `version` - The release tag, so a new release is not served from the
///   web view's cache.
///
/// # Returns
///
/// JavaScript for `evaluate_script`.
pub fn loader_js(origin: &str, version: &str) -> String {
    let src = format!(
        "{}{}{ENTRY_SCRIPT}?v={version}",
        origin.trim_end_matches('/'),
        URL_PATH
    );
    // `{src:?}` below writes a quoted, escaped string (Rust's debug format),
    // which is also a valid JavaScript string literal.
    format!(
        r#"(() => {{
  const host = location.hostname;
  if (host !== 'twitch.tv' && !host.endsWith('.twitch.tv')) return;
  if (window.__appBetterTtv) return;
  window.__appBetterTtv = true;
  const script = document.createElement('script');
  script.src = {src:?};
  (document.head ?? document.documentElement).appendChild(script);
}})();"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::HttpResponse;
    use std::sync::Mutex;

    /// Answers each URL from a fixed list, and records what was asked.
    struct FakeGitHub {
        answers: Vec<(&'static str, u16, Vec<u8>)>,
        asked: Mutex<Vec<String>>,
    }

    impl FakeGitHub {
        fn new(answers: Vec<(&'static str, u16, Vec<u8>)>) -> Self {
            Self {
                answers,
                asked: Mutex::new(Vec::new()),
            }
        }

        fn asked(&self) -> Vec<String> {
            self.asked.lock().expect("not poisoned").clone()
        }
    }

    impl HttpClient for FakeGitHub {
        fn send(&self, request: &HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
            self.asked
                .lock()
                .expect("not poisoned")
                .push(request.url.to_owned());
            self.answers
                .iter()
                .find(|(url, _, _)| request.url.ends_with(url))
                .map(|(_, status, body)| HttpResponse {
                    status: *status,
                    body: body.clone(),
                })
                .ok_or_else(|| HttpError::new(io::Error::other("offline")))
        }
    }

    /// A `.tar.gz` holding `files`.
    fn archive(files: &[(&str, &str)]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, text) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(text.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, text.as_bytes())
                .expect("in-memory write");
        }
        tar.into_inner()
            .and_then(|gz| gz.finish())
            .expect("in-memory write")
    }

    fn release_json(tag: &str) -> Vec<u8> {
        format!(r#"{{"tag_name":"{tag}","name":"BetterTTV"}}"#).into_bytes()
    }

    fn test_dir(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("streamforge_bttv_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        install_dir(&root)
    }

    const RELEASE_FILES: &[(&str, &str)] = &[
        ("betterttv.js", "console.log('bttv')"),
        ("betterttv.js.map", "{}"),
        ("betterttv.css", ".bttv{}"),
        ("assets/logos/bttv_logo.png", "png"),
    ];

    #[test]
    fn first_run_downloads_and_unpacks_the_latest_release() {
        // Arrange
        let dir = test_dir("first");
        let github = FakeGitHub::new(vec![
            ("/releases/latest", 200, release_json("7.7.35")),
            (
                "/download/7.7.35/betterttv.tar.gz",
                200,
                archive(RELEASE_FILES),
            ),
        ]);

        // Act
        let version = prepare(&github, &dir).expect("installs");

        // Assert
        assert_eq!(version, "7.7.35");
        assert_eq!(installed_version(&dir).as_deref(), Some("7.7.35"));
        assert!(dir.join("betterttv.css").is_file());
        assert!(dir.join("assets/logos/bttv_logo.png").is_file());
        assert!(!dir.join("betterttv.js.map").exists(), "source map skipped");
        fs::remove_dir_all(dir.parent().expect("has a parent")).unwrap();
    }

    #[test]
    fn an_installed_release_is_not_downloaded_again() {
        let dir = test_dir("again");
        let first = FakeGitHub::new(vec![
            ("/releases/latest", 200, release_json("7.7.35")),
            (
                "/download/7.7.35/betterttv.tar.gz",
                200,
                archive(RELEASE_FILES),
            ),
        ]);
        prepare(&first, &dir).expect("installs");
        let second = FakeGitHub::new(vec![("/releases/latest", 200, release_json("7.7.35"))]);

        let version = prepare(&second, &dir).expect("still there");

        assert_eq!(version, "7.7.35");
        assert_eq!(second.asked().len(), 1, "only the version check");
        fs::remove_dir_all(dir.parent().expect("has a parent")).unwrap();
    }

    #[test]
    fn offline_keeps_the_copy_already_there() {
        let dir = test_dir("offline");
        let online = FakeGitHub::new(vec![
            ("/releases/latest", 200, release_json("7.7.35")),
            (
                "/download/7.7.35/betterttv.tar.gz",
                200,
                archive(RELEASE_FILES),
            ),
        ]);
        prepare(&online, &dir).expect("installs");

        let version = prepare(&FakeGitHub::new(Vec::new()), &dir);

        assert_eq!(version.expect("old copy"), "7.7.35");
        fs::remove_dir_all(dir.parent().expect("has a parent")).unwrap();
    }

    #[test]
    fn offline_without_a_copy_is_an_error() {
        let dir = test_dir("nothing");

        let result = prepare(&FakeGitHub::new(Vec::new()), &dir);

        assert!(matches!(result, Err(BetterTtvError::Http(_))));
        assert!(!dir.exists());
    }

    #[test]
    fn a_download_without_betterttv_js_is_refused_and_leaves_nothing() {
        let dir = test_dir("bogus");
        let github = FakeGitHub::new(vec![
            ("/releases/latest", 200, release_json("7.7.36")),
            (
                "/download/7.7.36/betterttv.tar.gz",
                200,
                archive(&[("readme.txt", "hi")]),
            ),
        ]);

        let result = prepare(&github, &dir);

        assert!(matches!(result, Err(BetterTtvError::NotARelease)));
        assert!(!dir.exists());
        assert!(!dir.with_extension("new").exists());
        let _ = fs::remove_dir_all(dir.parent().expect("has a parent"));
    }

    #[test]
    fn github_errors_say_what_failed() {
        let github = FakeGitHub::new(vec![("/releases/latest", 403, b"rate limited".to_vec())]);

        let result = prepare(&github, &test_dir("status"));

        assert!(matches!(
            result,
            Err(BetterTtvError::Status { status: 403, .. })
        ));
    }

    #[test]
    fn serves_only_files_inside_the_folder() {
        let dir = test_dir("serve");
        let github = FakeGitHub::new(vec![
            ("/releases/latest", 200, release_json("7.7.35")),
            (
                "/download/7.7.35/betterttv.tar.gz",
                200,
                archive(RELEASE_FILES),
            ),
        ]);
        prepare(&github, &dir).expect("installs");

        let script = serve(&dir, "/betterttv/betterttv.js").expect("served");
        let logo = serve(&dir, "/betterttv/assets/logos/bttv_logo.png").expect("served");

        assert_eq!(script.body, b"console.log('bttv')");
        assert_eq!(script.content_type, "text/javascript; charset=utf-8");
        assert_eq!(logo.content_type, "image/png");
        assert_eq!(serve(&dir, "/betterttv/../config.json"), None);
        assert_eq!(serve(&dir, "/betterttv/.streamforge_version"), None);
        assert_eq!(serve(&dir, "/jellyfin/betterttv.js"), None);
        assert_eq!(serve(&dir, "/betterttv/missing.js"), None);
        fs::remove_dir_all(dir.parent().expect("has a parent")).unwrap();
    }

    #[test]
    fn loader_points_at_the_app_and_only_runs_on_twitch() {
        let js = loader_js("http://streamforge.localhost/", "7.7.35");

        assert!(js.contains(r#""http://streamforge.localhost/betterttv/betterttv.js?v=7.7.35""#));
        assert!(js.contains("endsWith('.twitch.tv')"));
        assert!(js.contains("__appBetterTtv"));
    }
}
