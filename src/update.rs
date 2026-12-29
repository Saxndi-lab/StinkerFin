//! Updates from the releases of the project's GitHub repository.
//!
//! Like the Jellyfin client, `check` and `download` block and belong on a worker thread.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::api::make_agent;
use crate::config::data_dir;
use crate::tasks::Load;

const RELEASES: &str = "https://api.github.com/repos/Saxndi-lab/StinkerFin/releases?per_page=10";
const CHECK_EVERY: Duration = Duration::from_secs(12 * 3600);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Update {
    pub version: String,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Asset {
    name: String,
    url: String,
    size: u64,
    /// "sha256:" and the checksum.
    digest: Option<String>,
}

type Version = [u32; 3];

fn version(text: &str) -> Option<Version> {
    let mut parts = text.trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let version = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(version)
}

/// The newest release above version `current` that has an installer.
fn newest(releases: Vec<Release>, current: Version) -> Option<Update> {
    releases
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| Some((version(&r.tag_name)?, r)))
        .filter(|(v, _)| *v > current)
        .filter_map(|(v, r)| {
            let asset = r.assets.into_iter().find(|a| a.name.ends_with(".exe"))?;
            let sha256 = asset.digest?.strip_prefix("sha256:")?.to_owned();
            let name = v.map(|n| n.to_string()).join(".");
            Some((v, Update { version: name, url: asset.url, size: asset.size, sha256 }))
        })
        .max_by_key(|(v, _)| *v)
        .map(|(_, update)| update)
}

fn request(url: &str, token: &str, accept: &str, timeout: Duration) -> Result<ureq::Body, String> {
    let mut request = make_agent(timeout)
        .get(url)
        // GitHub redirects within itself if the repository is renamed, which needs the token
        // again. The files are elsewhere, where it must not go.
        .config()
        .redirect_auth_headers(ureq::config::RedirectAuthHeaders::SameHost)
        .build()
        .header("User-Agent", crate::APP_NAME)
        .header("Accept", accept)
        .header("X-GitHub-Api-Version", "2022-11-28");
    if !token.is_empty() {
        request = request.header("Authorization", format!("Bearer {token}"));
    }
    let answer = request.call().map_err(|e| match e {
        ureq::Error::StatusCode(401) => "GitHub didn't accept the token.".to_owned(),
        // What GitHub says about private repositories.
        ureq::Error::StatusCode(404) if token.is_empty() => {
            "The repository is private. Add a token below, or make it public.".to_owned()
        }
        ureq::Error::StatusCode(404) => "The token doesn't give access to the repository.".to_owned(),
        ureq::Error::StatusCode(403 | 429) => "GitHub wants us to wait. Try again in an hour.".to_owned(),
        _ => "Couldn't reach GitHub.".to_owned(),
    })?;
    Ok(answer.into_body())
}

fn check(token: &str) -> Result<Option<Update>, String> {
    // Another address is for testing.
    let releases = std::env::var("STINKERFIN_RELEASES").unwrap_or(RELEASES.into());
    let mut body = request(&releases, token, "application/vnd.github+json", Duration::from_secs(30))?;
    let releases: Vec<Release> = body.read_json().map_err(|_| "Unexpected answer from GitHub.".to_owned())?;
    Ok(newest(releases, version(env!("CARGO_PKG_VERSION")).unwrap_or_default()))
}

fn folder() -> PathBuf {
    data_dir().join("update")
}

fn installer(version: &str) -> PathBuf {
    folder().join(format!("{}-Setup-{version}.exe", crate::APP_NAME))
}

/// Clears away the installers of versions that are installed by now, and what is incomplete.
pub fn tidy() {
    let current = version(env!("CARGO_PKG_VERSION"));
    let keep = |path: &Path| {
        let name = path.file_stem().and_then(|n| n.to_str()).and_then(|n| n.rsplit_once('-'));
        path.extension().is_some_and(|e| e == "exe") && name.and_then(|(_, v)| version(v)) > current
    };
    for file in std::fs::read_dir(folder()).into_iter().flatten().flatten() {
        if !keep(&file.path()) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Whether a file is what GitHub lists.
fn is_intact(path: &Path, sha256: &str) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else { return false };
    let mut sum = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut buffer = vec![0; 128 * 1024];
    loop {
        match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => sum.update(&buffer[..n]),
            Err(_) => return false,
        }
    }
    sum.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>() == sha256
}

/// Fetches the installer and makes sure that it is complete and unchanged.
fn download(update: &Update, token: &str, done: &AtomicU64) -> Result<String, String> {
    let path = installer(&update.version);
    if is_intact(&path, &update.sha256) {
        return Ok(update.version.clone());
    }
    let body = request(&update.url, token, "application/octet-stream", Duration::from_secs(3600))?;
    let _ = std::fs::remove_dir_all(folder());
    std::fs::create_dir_all(folder()).map_err(|e| e.to_string())?;
    let part = path.with_extension("part");
    let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut from = body.into_reader();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let n = from.read(&mut buffer).map_err(|_| "The download was interrupted.".to_owned())?;
        if n == 0 {
            break;
        }
        file.write_all(&buffer[..n]).map_err(|e| format!("Couldn't save the update: {e}"))?;
        done.fetch_add(n as u64, Ordering::Relaxed);
    }
    drop(file);
    if !is_intact(&part, &update.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err("The update arrived damaged. Try again.".into());
    }
    std::fs::rename(&part, &path).map_err(|e| format!("Couldn't save the update: {e}"))?;
    Ok(update.version.clone())
}

/// What the user can do about a new version, or is waiting for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Download,
    /// From 0 to 1.
    Downloading(f32),
    Install,
}

/// Only looks for new versions by itself. Downloading and installing are up to the user,
/// each on its own.
#[derive(Default)]
pub struct Updater {
    pub found: Load<Option<Update>>,
    /// The version whose installer is here.
    fetched: Load<String>,
    done: Arc<AtomicU64>,
    checked: Option<Instant>,
}

impl Updater {
    /// Checks now and then. Returns what to tell the user once a download has ended.
    pub fn tick(&mut self, ctx: &egui::Context, on: bool, token: &str) -> Option<String> {
        if self.found.poll()
            && let Some(Some(update)) = &self.found.value
            && !self.fetched.is_loading()
            && installer(&update.version).exists()
        {
            // Downloaded before the app was closed. Installing checks the file.
            self.fetched.value = Some(update.version.clone());
        }
        if on && self.checked.is_none_or(|at| at.elapsed() > CHECK_EVERY) {
            self.check(ctx, token);
        }
        if !self.fetched.poll() {
            return None;
        }
        self.fetched.error.take().or_else(|| {
            let version = self.fetched.value.as_ref()?;
            Some(format!("{} {version} is downloaded. Install it whenever you like.", crate::APP_NAME))
        })
    }

    pub fn check(&mut self, ctx: &egui::Context, token: &str) {
        self.checked = Some(Instant::now());
        let token = token.to_owned();
        self.found.reload(ctx, move || check(&token));
    }

    /// The new version, and what comes next for it.
    pub fn next(&self) -> Option<(&Update, Step)> {
        let update = self.found.value.as_ref()?.as_ref()?;
        let step = if self.fetched.is_loading() {
            Step::Downloading((self.done.load(Ordering::Relaxed) as f32 / update.size.max(1) as f32).min(1.0))
        } else if self.fetched.value.as_ref() == Some(&update.version) {
            Step::Install
        } else {
            Step::Download
        };
        Some((update, step))
    }

    /// The user wants the next step. Returns whether the installer was started, which waits
    /// for this app to close and opens it again afterwards.
    pub fn go_on(&mut self, ctx: &egui::Context, token: &str) -> Result<bool, String> {
        let Some((update, step)) = self.next().map(|(update, step)| (update.clone(), step)) else { return Ok(false) };
        match step {
            Step::Downloading(_) => Ok(false),
            Step::Download => {
                self.done = Arc::default();
                let (done, token) = (self.done.clone(), token.to_owned());
                self.fetched.reload(ctx, move || download(&update, &token, &done));
                Ok(false)
            }
            Step::Install => {
                let path = installer(&update.version);
                // It may have been here for a while.
                if !is_intact(&path, &update.sha256) {
                    self.fetched = Load::default();
                    return Err("The downloaded update is damaged. Download it again.".into());
                }
                let started = std::process::Command::new(&path).args(["/S", "/UPDATE"]).spawn();
                started.map(|_| true).map_err(|e| format!("Couldn't start the update: {e}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(version("v0.10.0") > version("0.9.12"));
        assert_eq!(version("Early-On"), None);
        assert_eq!(version("1.2"), None);
        assert!(version(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn each_step_waits_for_the_user() {
        let update = Update { version: "9.0.0".into(), size: 200, ..Default::default() };
        let mut updates = Updater::default();
        assert!(updates.next().is_none());
        updates.found.value = Some(Some(update));
        updates.checked = Some(Instant::now());
        // Nothing starts by itself.
        let ctx = egui::Context::default();
        assert_eq!(updates.tick(&ctx, true, ""), None);
        assert_eq!(updates.next().unwrap().1, Step::Download);
        updates.fetched.value = Some("9.0.0".into());
        assert_eq!(updates.tick(&ctx, true, ""), None);
        assert_eq!(updates.next().unwrap().1, Step::Install);
        // An even newer version has to be downloaded first.
        updates.found.value = Some(Some(Update { version: "9.0.1".into(), ..Default::default() }));
        assert_eq!(updates.next().unwrap().1, Step::Download);
    }

    #[test]
    fn only_complete_newer_releases_count() {
        let release = |tag: &str, file: &str| Release {
            tag_name: tag.into(),
            assets: vec![Asset { name: file.into(), digest: Some("sha256:ab".into()), ..Default::default() }],
            ..Default::default()
        };
        let current = [0, 3, 2];
        let list = vec![release("Early-On", "a.exe"), release("v0.3.2", "a.exe"), release("v0.3.10", "a.exe"), release("v0.3.9", "a.exe")];
        assert_eq!(newest(list, current).unwrap().version, "0.3.10");
        let draft = Release { draft: true, ..release("v1.0.0", "a.exe") };
        let mut unchecked = release("v1.0.0", "a.exe");
        unchecked.assets[0].digest = None;
        assert_eq!(newest(vec![draft, unchecked, release("v1.0.0", "source.zip")], current), None);
    }
}
