//! Fetches NVIDIA's libraries from NVIDIA. Their license doesn't let the app bring
//! them along, and they are only useful with an RTX card.
//!
//! NVIDIA offers them in a package for Python, which is a ZIP file. Only the parts
//! that are needed are fetched from it, and each is checked.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use super::card::Card;
use crate::api::make_agent;
use crate::config::data_dir;

pub const LICENSE: &str =
    "https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-software-license-agreement/";
const PACKAGE: &str = "https://pypi.nvidia.com/nvidia-vfx/nvidia_vfx-0.2.1.0-cp312-abi3-win_amd64.whl";
const VERSION: &str = "0.2.1.0";
/// What earlier versions fetched for upscaling.
const UNUSED: [&str; 3] = ["nvngxruntime.dll", "nvVFXVideoSuperRes.dll", "nvngx_vsr.dll"];

/// Name, place in the package, packed size and SHA-256 of the unpacked file. The
/// libraries are in the order in which they need each other.
type Part = (&'static str, u64, u64, &'static str);

#[rustfmt::skip]
const PARTS: [Part; 6] = [
    ("cudart64_12.dll", 88_121, 182_129, "3e9946360ba7b0e7bd730d77e4ca95a5977124a9ddc7cbdf1c57b66a871e91ce"),
    ("NVCVImage.dll", 197_938_235, 466_628, "b3ec1993e8393970ed19f7e34a9851560dea46659376ee9296a57a7e820337d8"),
    ("NVVideoEffects.dll", 435_699_664, 52_546, "c0c6df9719de374df252fa43532f08c7e0d5e29bee30672ee552de0566c1331f"),
    ("nvVFXVideoFrameGeneration.dll", 249_444_490, 186_232_500, "1101955d455314ee7ed268d65c7351d40277b7232afde28518d2d91c256a3a56"),
    ("NVIDIA-Software-License-Agreement-2025.05.05.pdf", 435_831_914, 179_413, "887d7381eed7cd2e6d9fbfa9c9bbda4e32df20bf506cff79dc5c8dae20ccc531"),
    ("product-specific-terms-for-nvidia-ai-products-2025.05.05.pdf", 436_011_453, 64_041, "5c755ab1145deb6ce422c2d376f4c3adb55da9f6f2492f35e6d4759e7e3e5499"),
];

/// The libraries to load, those needed by others first.
pub fn libraries() -> impl Iterator<Item = &'static str> {
    PARTS.iter().map(|p| p.0).filter(|name| name.ends_with(".dll"))
}

pub fn download_size() -> u64 {
    PARTS.iter().map(|p| p.2).sum()
}

/// Where the libraries are. Another folder is for testing.
pub fn folder() -> PathBuf {
    std::env::var_os("STINKERFIN_NVIDIA").map_or_else(|| data_dir().join("nvidia").join(VERSION), PathBuf::from)
}

pub fn ready() -> bool {
    static READY: AtomicBool = AtomicBool::new(false);
    if !READY.load(Ordering::Relaxed) {
        let dir = folder();
        let all = dir.join("complete").exists() && PARTS.iter().all(|p| dir.join(p.0).exists());
        READY.store(all || std::env::var_os("STINKERFIN_NVIDIA").is_some(), Ordering::Relaxed);
    }
    READY.load(Ordering::Relaxed)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fetching {
    No,
    /// From 0 to 1.
    Yes(f32),
    Failed(String),
}

static FAILED: Mutex<Option<String>> = Mutex::new(None);
/// How much has arrived, and whether anything is on its way.
static ARRIVED: AtomicU64 = AtomicU64::new(NOTHING);
const NOTHING: u64 = u64::MAX;

pub fn fetching() -> Fetching {
    match ARRIVED.load(Ordering::Relaxed) {
        NOTHING => FAILED.lock().unwrap().clone().map_or(Fetching::No, Fetching::Failed),
        n => Fetching::Yes((n as f32 / download_size() as f32).min(1.0)),
    }
}

/// Starts the download, for a user who has accepted NVIDIA's license.
pub fn fetch(done: impl FnOnce() + Send + 'static) {
    if ready() || ARRIVED.compare_exchange(NOTHING, 0, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    *FAILED.lock().unwrap() = None;
    crate::tasks::spawn(move || {
        let result = fetch_all(&folder());
        if result.is_ok() {
            remove_others();
        }
        *FAILED.lock().unwrap() = result.err();
        ARRIVED.store(NOTHING, Ordering::Relaxed);
        done();
    });
}

/// Clears away the files of earlier versions, unless another copy of the app uses them.
fn remove_others() {
    let all = std::fs::read_dir(crate::config::data_dir().join("nvidia"));
    for old in all.into_iter().flatten().flatten().filter(|old| old.file_name() != VERSION) {
        let _ = std::fs::remove_dir_all(old.path());
    }
}

/// Clears away what earlier versions fetched and this card has no use for.
pub fn tidy(card: Card) {
    if std::env::var_os("STINKERFIN_NVIDIA").is_some() {
        return;
    }
    // Any other card had no reason to fetch something, or its driver has a bad day.
    if matches!(card, Card::Nvidia(..)) && card.needs_rife() {
        let _ = std::fs::remove_dir_all(data_dir().join("nvidia"));
        return;
    }
    for name in UNUSED {
        let _ = std::fs::remove_file(folder().join(name));
    }
}

fn fetch_all(dir: &Path) -> Result<(), String> {
    let full = |e: std::io::Error| format!("Couldn't save NVIDIA's files: {e}");
    std::fs::create_dir_all(dir).map_err(full)?;
    for part in &PARTS {
        let path = dir.join(part.0);
        // Complete, because only complete files get their name.
        if path.exists() {
            ARRIVED.fetch_add(part.2, Ordering::Relaxed);
            continue;
        }
        let partial = path.with_extension("part");
        let sum = fetch_part(part, &partial)?;
        if sum != part.3 {
            let _ = std::fs::remove_file(&partial);
            return Err("NVIDIA's files arrived damaged".into());
        }
        std::fs::rename(&partial, &path).map_err(full)?;
    }
    std::fs::write(dir.join("complete"), VERSION).map_err(full)
}

/// Counts what goes through.
struct Counted<R>(R);

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.0.read(buffer)?;
        ARRIVED.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// Unpacks one file of the package into `path` and returns its checksum.
fn fetch_part(&(name, start, size, _): &Part, path: &Path) -> Result<String, String> {
    let cut = |_| "The download was interrupted".to_owned();
    // The file's own heading comes first, with 30 bytes and its name.
    let heading = 30 + 200;
    let mut answer = make_agent(Duration::from_secs(3 * 3600))
        .get(PACKAGE)
        .header("User-Agent", crate::APP_NAME)
        .header("Range", format!("bytes={start}-{}", start + heading + size))
        .call()
        .map_err(|_| "Couldn't reach NVIDIA".to_owned())?;
    if answer.status() != 206 {
        return Err("NVIDIA's server answered unexpectedly".into());
    }
    let mut body = answer.body_mut().as_reader();
    let mut head = [0; 30];
    body.read_exact(&mut head).map_err(cut)?;
    let length = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]) as u64;
    let (name_length, extra) = (length(26), length(28));
    let mut full_name = vec![0; name_length as usize];
    body.read_exact(&mut full_name).map_err(cut)?;
    if head[..4] != *b"PK\x03\x04" || !full_name.ends_with(name.as_bytes()) {
        return Err("NVIDIA's package isn't what was expected".into());
    }
    std::io::copy(&mut body.by_ref().take(extra), &mut std::io::sink()).map_err(cut)?;

    let mut from = flate2::read::DeflateDecoder::new(Counted(body.take(size)));
    let full = |e: std::io::Error| format!("Couldn't save NVIDIA's files: {e}");
    let mut file = std::fs::File::create(path).map_err(full)?;
    let mut sum = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let n = from.read(&mut buffer).map_err(cut)?;
        if n == 0 {
            break;
        }
        sum.update(&buffer[..n]);
        file.write_all(&buffer[..n]).map_err(full)?;
    }
    Ok(sum.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libraries_come_after_those_they_need() {
        let order: Vec<_> = libraries().collect();
        let at = |name| order.iter().position(|n| *n == name).unwrap();
        assert!(at("cudart64_12.dll") < at("NVVideoEffects.dll"));
        assert!(at("NVCVImage.dll") < at("NVVideoEffects.dll"));
        assert!(at("NVCVImage.dll") < at("nvVFXVideoFrameGeneration.dll"));
        assert_eq!(download_size(), 187_177_257);
    }

    /// Run with `cargo test -- --ignored nvidia`. Needs the internet and 210 MB.
    #[test]
    #[ignore]
    fn nvidia_still_offers_the_files() {
        let dir = std::env::temp_dir().join(format!("stinkerfin-nvidia-{}", std::process::id()));
        let result = fetch_all(&dir);
        let complete = dir.join("complete").exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(result, Ok(()));
        assert!(complete);
    }
}
