//! Updates from the releases of the project's GitHub repository.
//!
//! Like the Jellyfin client, `check` and `download` block and belong on a worker thread.

use std::io::{Read, Write};
use std::path::PathBuf;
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

/// Fetches the installer and makes sure that it is complete and unchanged.
fn download(update: &Update, token: &str, done: &AtomicU64) -> Result<PathBuf, String> {
    let body = request(&update.url, token, "application/octet-stream", Duration::from_secs(3600))?;
    let dir = data_dir().join("update");
    // Also clears away the installers of earlier updates.
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}-Setup-{}.exe", crate::APP_NAME, update.version));
    let mut file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut sum = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut from = body.into_reader();
    let mut buffer = vec![0; 128 * 1024];
    loop {
        let n = from.read(&mut buffer).map_err(|_| "The download was interrupted.".to_owned())?;
        if n == 0 {
            break;
        }
        sum.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(|e| format!("Couldn't save the update: {e}"))?;
        done.fetch_add(n as u64, Ordering::Relaxed);
    }
    let sum: String = sum.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
    if sum != update.sha256 {
        let _ = std::fs::remove_file(&path);
        return Err("The update arrived damaged. Try again.".into());
    }
    Ok(path)
}

#[derive(Default)]
pub struct Updater {
    pub found: Load<Option<Update>>,
    installer: Load<PathBuf>,
    done: Arc<AtomicU64>,
    checked: Option<Instant>,
}

impl Updater {
    /// Checks now and then, and returns the installer once it has to be started, or why
    /// there is none.
    pub fn tick(&mut self, ctx: &egui::Context, on: bool, token: &str) -> Option<Result<PathBuf, String>> {
        self.found.poll();
        if on && self.checked.is_none_or(|at| at.elapsed() > CHECK_EVERY) {
            self.check(ctx, token);
        }
        if !self.installer.poll() {
            return None;
        }
        self.installer.value.take().map(Ok).or(self.installer.error.take().map(Err))
    }

    pub fn check(&mut self, ctx: &egui::Context, token: &str) {
        self.checked = Some(Instant::now());
        let token = token.to_owned();
        self.found.reload(ctx, move || check(&token));
    }

    pub fn available(&self) -> Option<&Update> {
        self.found.value.as_ref()?.as_ref()
    }

    pub fn install(&mut self, ctx: &egui::Context, token: &str) {
        let Some(update) = self.available().cloned().filter(|_| !self.installer.is_loading()) else { return };
        self.done = Arc::default();
        let (done, token) = (self.done.clone(), token.to_owned());
        self.installer.reload(ctx, move || download(&update, &token, &done));
    }

    /// From 0 to 1 while the installer is downloading.
    pub fn progress(&self) -> Option<f32> {
        let size = self.available()?.size.max(1);
        self.installer.is_loading().then(|| (self.done.load(Ordering::Relaxed) as f32 / size as f32).min(1.0))
    }
}

/// Starts the installer, which waits for this app to close and opens it again afterwards.
pub fn start(installer: &std::path::Path) -> Result<(), String> {
    std::process::Command::new(installer)
        .args(["/S", "/UPDATE"])
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Couldn't start the update: {e}"))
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
