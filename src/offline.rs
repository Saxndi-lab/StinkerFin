//! Movies and episodes kept on this PC: the download queue, what is stored with each
//! title, and what was watched while the server was out of reach.
//!
//! Each title has a folder with its description, so nothing depends on a central file:
//!
//! ```text
//! offline/<user>/<item>/title.json      `Title`
//!                       watched.json    `Watched`
//!                       subtitles-3.srt, sheet-320-0.jpg
//! offline/<user>/images/                artwork, which episodes share
//! offline/videos/                       the videos, unless the user chose a folder
//! ```

use std::hash::{Hash, Hasher};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::write_safely;
use crate::api::{self, Client, ImageRef, Item, LOCAL, MediaSource, PlaybackRequest, Segment, UserData};

/// How long to wait before trying a server again that can't be reached.
const TRY_AGAIN: Duration = Duration::from_secs(15);
/// Left free on the drive, because Windows misbehaves on a full one.
const KEEP_FREE: u64 = 1024 * 1024 * 1024;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Title {
    pub item: Item,
    /// Has no id until the server was asked for the file.
    pub source: MediaSource,
    pub segments: Vec<Segment>,
    pub file: PathBuf,
    pub size: u64,
    pub ready: bool,
    pub paused: bool,
    /// Lower numbers are downloaded first.
    pub order: u64,
}

/// How far a title was watched on this PC.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Watched {
    ticks: i64,
    played: bool,
    at: String,
    /// Whether the server knows.
    sent: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stage {
    Waiting,
    Loading,
    Paused,
    Failed(String),
    Ready,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub title: Title,
    pub stage: Stage,
    pub done: u64,
    /// Bytes per second.
    pub speed: f64,
    watched: Option<Watched>,
}

impl Entry {
    fn new(title: Title, stage: Stage) -> Self {
        Self { title, stage, done: 0, speed: 0.0, watched: None }
    }

    pub fn progress(&self) -> f32 {
        if self.title.size == 0 { 0.0 } else { (self.done as f64 / self.title.size as f64).min(1.0) as f32 }
    }

    /// Seen to the end, and not started again.
    pub fn is_watched(&self) -> bool {
        self.stage == Stage::Ready && self.title.item.user_data.played && self.title.item.progress().is_none()
    }

    pub fn seconds_left(&self) -> Option<u64> {
        let left = self.title.size.saturating_sub(self.done) as f64;
        (self.stage == Stage::Loading && self.speed > 1000.0).then(|| (left / self.speed) as u64)
    }

    /// Puts what was watched here into the item, as the server would.
    fn apply_watched(&mut self) {
        if let Some(w) = &self.watched {
            let data = &mut self.title.item.user_data;
            data.playback_position_ticks = w.ticks;
            data.played = w.played;
        }
    }
}

pub struct Offline {
    pub client: Arc<Client>,
    dir: PathBuf,
    /// Where new videos go.
    videos: Mutex<PathBuf>,
    entries: Mutex<Vec<Entry>>,
    /// Something changed that the download thread waits for.
    news: Condvar,
    closed: AtomicBool,
    /// Whether the server answered lately.
    online: AtomicBool,
    ctx: egui::Context,
}

fn root() -> PathBuf {
    crate::config::data_dir().join("offline")
}

/// Where the videos go for what the user typed as their folder.
fn videos_dir(chosen: &str) -> PathBuf {
    match chosen.trim() {
        "" => root().join("videos"),
        dir => dir.into(),
    }
}

/// Ids become names of folders, so nothing else may be in them.
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn image_path(user: &str, image: &ImageRef) -> PathBuf {
    let mut h = std::hash::DefaultHasher::new();
    image.hash(&mut h);
    root().join(user).join("images").join(format!("{:016x}", h.finish()))
}

/// A picture that was saved with a title.
pub fn image(user: &str, image: &ImageRef) -> Option<Vec<u8>> {
    if !safe_id(user) {
        return None;
    }
    std::fs::read(image_path(user, image)).ok()
}

/// The pictures that the pages show of an item, and how wide each is saved.
fn pictures(item: &Item) -> Vec<(ImageRef, u32)> {
    let mut out: Vec<(ImageRef, u32)> = vec![];
    for (image, width) in [(item.poster(), 480), (item.landscape(), 640), (item.backdrop(), 1920)] {
        let Some(image) = image else { continue };
        match out.iter_mut().find(|(i, _)| *i == image) {
            Some(known) => known.1 = known.1.max(width),
            None => out.push((image, width)),
        }
    }
    out
}

/// Writes then renames, so a crash can't leave a half-written file.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

fn save_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    save_json_by(write, path, value)
}

fn save_json_by(write: fn(&Path, &[u8]) -> std::io::Result<()>, path: &Path, value: &impl Serialize) -> Result<(), String> {
    let json = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(storage_problem)?;
    }
    write(path, &json).map_err(storage_problem)
}

fn load_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn storage_problem(e: std::io::Error) -> String {
    match e.kind() {
        ErrorKind::StorageFull => "The drive is full".into(),
        ErrorKind::NotFound => "The folder for downloads is missing".into(),
        ErrorKind::PermissionDenied => "Windows doesn't allow writing to the folder for downloads".into(),
        ErrorKind::FileTooLarge => "The file is too large for this drive".into(),
        _ => format!("Couldn't save the file: {e}"),
    }
}

/// Such as "The Show S1 E2 Pilot [1a2b3c4d].mkv".
fn file_name(item: &Item, source: &MediaSource) -> String {
    let mut name = match (&item.series_name, item.episode_code()) {
        (Some(series), Some(code)) => format!("{series} {code} {}", item.name),
        _ => item.name.clone(),
    };
    if let Some(year) = item.production_year.filter(|_| item.kind == "Movie") {
        name.push_str(&format!(" ({year})"));
    }
    let allowed = |c: char| !c.is_control() && !r#"<>:"/\|?*"#.contains(c);
    let name: String = name.chars().filter(|c| allowed(*c)).take(100).collect();
    // Containers can be a list, such as "mov,mp4,m4a".
    let kinds = source.container.as_deref().unwrap_or("").split(',');
    let kind = kinds.clone().find(|k| *k == "mp4").or(kinds.clone().next()).unwrap_or("");
    let kind: String = kind.chars().filter(char::is_ascii_alphanumeric).take(8).collect();
    let kind = if kind.is_empty() { "video" } else { &kind };
    format!("{} [{}].{kind}", name.trim(), &item.id[..item.id.len().min(8)])
}

fn part(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

fn length(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |m| m.len())
}

/// What the server makes of a position when playback stops: the first and last part of a
/// film don't count.
fn settle(ticks: i64, runtime: i64) -> (i64, bool) {
    match ticks as f64 / runtime.max(1) as f64 {
        _ if runtime <= 0 => (ticks, false),
        share if share >= 0.9 => (0, true),
        share if share < 0.05 => (0, false),
        _ => (ticks, false),
    }
}

/// Such as "2026-12-27T18:30:05.0000000Z", which sorts by time.
pub fn timestamp(at: SystemTime) -> String {
    let secs = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rest) = (secs / 86400, secs % 86400);
    // Counts in years from March, which end with the leap day.
    let z = days + 719_468;
    let era = z / 146_097;
    let of_era = z % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let m = (5 * of_year + 2) / 153;
    let day = of_year - (153 * m + 2) / 5 + 1;
    let month = if m < 10 { m + 3 } else { m - 9 };
    let year = year + era * 400 + (month <= 2) as i64;
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.0000000Z", rest / 3600, rest / 60 % 60, rest % 60)
}

impl Offline {
    /// Reads what is there and goes on with unfinished downloads.
    pub fn open(ctx: &egui::Context, client: Arc<Client>, folder: &str) -> Arc<Self> {
        let user = if safe_id(&client.user_id) { client.user_id.as_str() } else { "user" };
        let dir = root().join(user);
        let folders: Vec<_> = std::fs::read_dir(&dir).into_iter().flatten().flatten().collect();
        // Side by side, because the app doesn't show anything before.
        let mut entries: Vec<Entry> = folders
            .into_par_iter()
            .filter_map(|f| {
                let title: Title = load_json(&f.path().join("title.json"))?;
                let named = safe_id(&title.item.id) && f.file_name().to_str() == Some(&title.item.id);
                named.then(|| read_entry(title, &f.path()))
            })
            .collect();
        entries.sort_by_key(|e| e.title.order);
        let offline = Arc::new(Self {
            client,
            dir,
            videos: Mutex::new(videos_dir(folder)),
            entries: Mutex::new(entries),
            news: Condvar::new(),
            closed: AtomicBool::new(false),
            online: AtomicBool::new(true),
            ctx: ctx.clone(),
        });
        let me = offline.clone();
        std::thread::Builder::new().name("downloads".into()).spawn(move || me.work()).expect("spawn worker");
        offline
    }

    /// Stops downloading, because the user signs out.
    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        let _guard = self.entries();
        self.news.notify_all();
    }

    pub fn set_folder(&self, folder: &str) {
        *self.videos.lock().unwrap() = videos_dir(folder);
    }

    pub fn set_online(&self, on: bool) {
        if on != self.online.swap(on, Ordering::Relaxed) && on {
            let _guard = self.entries();
            self.news.notify_all();
        }
    }

    pub fn is_online(&self) -> bool {
        self.online.load(Ordering::Relaxed)
    }

    pub fn has_ready(&self) -> bool {
        self.entries().iter().any(|e| e.stage == Stage::Ready)
    }

    pub fn entries(&self) -> MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap()
    }

    /// Runs `f` on an entry and saves its title.
    fn change<T>(&self, id: &str, f: impl FnOnce(&mut Entry) -> T) -> Option<T> {
        let mut entries = self.entries();
        let entry = entries.iter_mut().find(|e| e.title.item.id == id)?;
        let out = f(entry);
        // An empty file after a power cut would lose the whole download.
        if let Err(e) = save_json_by(write_safely, &self.dir.join(id).join("title.json"), &entry.title) {
            entry.stage = Stage::Failed(e);
        }
        Some(out)
    }

    /// `None` if the title isn't on this PC and not on its way either.
    pub fn state(&self, id: &str) -> Option<(Stage, f32)> {
        self.entries().iter().find(|e| e.title.item.id == id).map(|e| (e.stage.clone(), e.progress()))
    }

    /// What the server last said about an item that is kept here.
    pub fn item(&self, id: &str) -> Option<Item> {
        self.entries().iter().find(|e| e.title.item.id == id).map(|e| e.title.item.clone())
    }

    /// From 0 to 1, over everything that is still to come.
    pub fn overall(&self) -> Option<f32> {
        let entries = self.entries();
        let open: Vec<_> = entries.iter().filter(|e| matches!(e.stage, Stage::Waiting | Stage::Loading)).collect();
        // The sizes of what is waiting may not be known yet, so each title counts the same.
        (!open.is_empty()).then(|| open.iter().map(|e| e.progress()).sum::<f32>() / open.len() as f32)
    }

    // --------------------------------------------------------------- the queue

    pub fn add(&self, items: &[Item]) {
        let mut entries = self.entries();
        let first = entries.iter().map(|e| e.title.order).max().unwrap_or(0) + 1;
        for (order, item) in (first..).zip(items.iter().filter(|i| i.is_playable() && safe_id(&i.id))) {
            if let Some(known) = entries.iter_mut().find(|e| e.title.item.id == item.id) {
                if matches!(known.stage, Stage::Paused | Stage::Failed(_)) {
                    known.title.paused = false;
                    known.title.ready = false;
                    known.stage = Stage::Waiting;
                }
                continue;
            }
            let title = Title { item: item.clone(), order, ..Default::default() };
            let stage = match save_json(&self.dir.join(&item.id).join("title.json"), &title) {
                Ok(()) => Stage::Waiting,
                Err(e) => Stage::Failed(e),
            };
            entries.push(Entry::new(title, stage));
        }
        self.news.notify_all();
    }

    /// Adds every episode of a show, or those that weren't watched yet.
    pub fn add_show(&self, series: &str, unwatched: bool) -> Result<(), String> {
        let mut episodes = self.client.episodes(series, None)?;
        episodes.retain(|e| !(unwatched && e.user_data.played));
        if episodes.is_empty() {
            return Err("There are no episodes left to download".into());
        }
        self.add(&episodes);
        Ok(())
    }

    pub fn pause(&self, id: &str) {
        self.change(id, |e| {
            if matches!(e.stage, Stage::Waiting | Stage::Loading) {
                e.title.paused = true;
                e.stage = Stage::Paused;
            }
        });
    }

    /// Goes on with a download that was paused or failed.
    pub fn resume(&self, id: &str) {
        self.change(id, |e| {
            if matches!(e.stage, Stage::Paused | Stage::Failed(_)) {
                e.title.paused = false;
                e.title.ready = false;
                e.stage = Stage::Waiting;
            }
        });
        self.news.notify_all();
    }

    pub fn remove(&self, id: &str) {
        let mut entries = self.entries();
        let Some(n) = entries.iter().position(|e| e.title.item.id == id) else { return };
        let gone = entries.remove(n);
        self.delete_files(&gone.title, &entries);
    }

    fn delete_files(&self, title: &Title, others: &[Entry]) {
        if !title.file.as_os_str().is_empty() {
            let _ = std::fs::remove_file(&title.file);
            let _ = std::fs::remove_file(part(&title.file));
        }
        let _ = std::fs::remove_dir_all(self.dir.join(&title.item.id));
        for (image, _) in pictures(&title.item) {
            if !others.iter().any(|o| pictures(&o.title.item).iter().any(|(i, _)| *i == image)) {
                let _ = std::fs::remove_file(image_path(&self.client.user_id, &image));
            }
        }
    }

    // ----------------------------------------------------------- downloading

    fn work(&self) {
        while let Some(id) = self.next() {
            let result = self.fetch(&id);
            let mut wait = false;
            let mut entries = self.entries();
            if let Some(entry) = entries.iter_mut().find(|e| e.title.item.id == id) {
                entry.speed = 0.0;
                // Anything else was the user's choice in the meantime.
                if entry.stage == Stage::Loading {
                    entry.stage = match result {
                        Ok(true) => Stage::Ready,
                        Ok(false) => Stage::Waiting,
                        Err(e) if api::unreachable(&e) => {
                            wait = true;
                            // The app looks for the server from now on.
                            self.online.store(false, Ordering::Relaxed);
                            Stage::Waiting
                        }
                        Err(e) => Stage::Failed(e),
                    };
                }
            }
            self.ctx.request_repaint();
            if wait {
                drop(self.news.wait_timeout(entries, TRY_AGAIN));
            }
        }
    }

    /// Waits for the next title to download.
    fn next(&self) -> Option<String> {
        let mut entries = self.entries();
        loop {
            if self.closed.load(Ordering::Relaxed) {
                return None;
            }
            let next = entries.iter_mut().filter(|e| e.stage == Stage::Waiting).min_by_key(|e| e.title.order);
            if let Some(entry) = next {
                entry.stage = Stage::Loading;
                return Some(entry.title.item.id.clone());
            }
            entries = self.news.wait(entries).unwrap();
        }
    }

    /// Whether the download of this title should go on.
    fn is_wanted(&self, id: &str) -> bool {
        !self.closed.load(Ordering::Relaxed) && self.state(id).is_some_and(|s| s.0 == Stage::Loading)
    }

    /// Downloads a title, or what is missing of it. Returns false if it was stopped.
    fn fetch(&self, id: &str) -> Result<bool, String> {
        let Some(mut title) = self.entries().iter().find(|e| e.title.item.id == id).map(|e| e.title.clone()) else {
            return Ok(false);
        };
        let finished = self.fetch_files(&mut title);
        // Removed while files were still being written.
        let entries = self.entries();
        if !entries.iter().any(|e| e.title.item.id == id) {
            self.delete_files(&title, &entries);
            return Ok(false);
        }
        finished
    }

    fn fetch_files(&self, title: &mut Title) -> Result<bool, String> {
        if title.source.id.is_none() {
            *title = self.describe(title.clone())?;
        }
        self.fetch_video(title)
    }

    /// Gets everything about a title but the video itself.
    fn describe(&self, old: Title) -> Result<Title, String> {
        let client = &self.client;
        let id = old.item.id.clone();
        let item = client.item(&id)?;
        let request = PlaybackRequest { max_bitrate: 1_000_000_000, ..Default::default() };
        let source = client.playback_info(&id, &request)?.media_sources.into_iter().next();
        let mut source = source.filter(|s| s.id.is_some()).ok_or("The server has no file for this")?;
        // Addresses that were made for this one request.
        source.transcoding_url = None;
        let dir = self.dir.join(&id);
        std::fs::create_dir_all(&dir).map_err(storage_problem)?;
        for m in source.media_streams.iter_mut().filter(|m| m.kind == "Subtitle" && m.is_external) {
            let Some(url) = m.delivery_url.take() else { continue };
            let kind = m.codec.as_deref().filter(|c| *c != "subrip").unwrap_or("srt");
            let kind = if kind.bytes().all(|b| b.is_ascii_alphanumeric()) { kind } else { "srt" };
            let path = dir.join(format!("subtitles-{}.{kind}", m.index));
            // Playing without one of the subtitles beats not having the film.
            match client.get_bytes(&client.absolute(&url)) {
                Ok(bytes) => write(&path, &bytes).map_err(storage_problem)?,
                Err(e) if api::unreachable(&e) => return Err(e),
                Err(_) => continue,
            }
            m.delivery_url = Some(format!("{LOCAL}{}", path.display()));
        }
        let images = self.dir.join("images");
        std::fs::create_dir_all(&images).map_err(storage_problem)?;
        for (image, width) in pictures(&item) {
            let path = image_path(&client.user_id, &image);
            if path.exists() {
                continue;
            }
            if let Ok(bytes) = client.get_bytes(&client.image_url(&image, width)) {
                write(&path, &bytes).map_err(storage_problem)?;
            }
        }
        if let Some((width, t)) = item.preview(source.id.as_deref().unwrap_or(&id)) {
            let sheets = t.thumbnail_count.div_ceil(t.tile_width * t.tile_height);
            for sheet in 0..sheets.min(200) {
                let url = client.trickplay_url(&id, width, sheet, source.id.as_deref().unwrap_or(""));
                let Ok(bytes) = client.get_bytes(&url) else { break };
                write(&dir.join(format!("sheet-{width}-{sheet}.jpg")), &bytes).map_err(storage_problem)?;
            }
        }
        let videos = self.videos.lock().unwrap().clone();
        std::fs::create_dir_all(&videos).map_err(storage_problem)?;
        let title = Title {
            file: videos.join(file_name(&item, &source)),
            size: source.size.unwrap_or(0).max(0) as u64,
            segments: client.segments(&id),
            item,
            source,
            ..old
        };
        let fresh = title.clone();
        self.change(&id, move |e| {
            let (order, paused) = (e.title.order, e.title.paused);
            e.title = Title { order, paused, ..fresh };
            e.apply_watched();
        });
        Ok(title)
    }

    fn fetch_video(&self, title: &mut Title) -> Result<bool, String> {
        let id = title.item.id.clone();
        let path = part(&title.file);
        if title.size > 0 && length(&title.file) == title.size {
            return Ok(self.finish(&id));
        }
        let mut lost = 0;
        while self.is_wanted(&id) {
            let had = length(&path);
            match self.fetch_part(title, &path, had) {
                Ok(false) => return Ok(false),
                Ok(true) => {
                    std::fs::rename(&path, &title.file).map_err(storage_problem)?;
                    return Ok(self.finish(&id));
                }
                // As long as something arrives, a broken connection is no reason to wait.
                Err(e) if api::unreachable(&e) && length(&path) > had && lost < 20 => lost += 1,
                Err(e) => return Err(e),
            }
        }
        Ok(false)
    }

    fn finish(&self, id: &str) -> bool {
        self.change(id, |e| {
            e.title.ready = true;
            e.done = e.title.size;
        })
        .is_some()
    }

    /// One request for the rest of the file. Returns true once the file is complete.
    fn fetch_part(&self, title: &mut Title, path: &Path, had: u64) -> Result<bool, String> {
        let id = title.item.id.clone();
        if title.size > 0 && had == title.size {
            return Ok(true);
        }
        let mut rest = self.client.download(&title.item, &title.source, had)?;
        let size = rest.size.unwrap_or(title.size);
        if rest.from > 0 && size != title.size {
            // The file on the server is another one now, so the two parts don't fit together.
            rest = self.client.download(&title.item, &title.source, 0)?;
        }
        title.size = size;
        let mut done = rest.from;
        self.change(&id, |e| (e.title.size, e.done) = (size, done));
        if let Some(free) = path.parent().and_then(free_space)
            // Starting over makes room first.
            && size.saturating_sub(done) + KEEP_FREE > free + had.saturating_sub(done)
        {
            return Err(format!("Not enough space. This needs {}.", crate::ui::detail::format_size(size as i64)));
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(done > 0)
            .write(true)
            .truncate(done == 0)
            .open(path)
            .map_err(storage_problem)?;
        let mut from = rest.body.into_reader();
        let mut buffer = vec![0; 256 * 1024];
        let (mut since, mut then) = (Instant::now(), done);
        loop {
            let n = from.read(&mut buffer).map_err(|e| format!("Connection problem: {e}"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buffer[..n]).map_err(storage_problem)?;
            done += n as u64;
            let secs = since.elapsed().as_secs_f64();
            if secs < 0.5 {
                continue;
            }
            let speed = (done - then) as f64 / secs;
            (since, then) = (Instant::now(), done);
            stay_awake();
            let mut entries = self.entries();
            let entry = entries.iter_mut().find(|e| e.title.item.id == id);
            let Some(entry) = entry.filter(|e| e.stage == Stage::Loading && !self.closed.load(Ordering::Relaxed))
            else {
                return Ok(false);
            };
            entry.done = done;
            // Smoothed, or the time left would jump about.
            entry.speed = if entry.speed == 0.0 { speed } else { entry.speed * 0.8 + speed * 0.2 };
            self.ctx.request_repaint();
        }
        file.sync_all().map_err(storage_problem)?;
        match size {
            0 => {
                title.size = done;
                self.change(&id, |e| e.title.size = done);
                Ok(done > 0)
            }
            _ if done == size => Ok(true),
            _ => Err("Connection problem: the file is incomplete".into()),
        }
    }

    // --------------------------------------------------------------- watching

    /// A title whose video is complete, with what was watched of it.
    pub fn ready(&self, id: &str) -> Option<Title> {
        let title = self
            .entries()
            .iter()
            .find(|e| e.title.item.id == id && e.stage == Stage::Ready)
            .map(|e| e.title.clone())?;
        title.file.exists().then_some(title)
    }

    /// The episodes on this PC from this one on, for when the server can't say.
    pub fn queue_from(&self, item: &Item) -> Vec<Item> {
        let mut list: Vec<Item> = self
            .entries()
            .iter()
            .filter(|e| e.stage == Stage::Ready)
            .map(|e| e.title.item.clone())
            .filter(|i| i.series_id.is_some() && i.series_id == item.series_id && place(i) > place(item))
            .collect();
        list.sort_by_key(place);
        list.insert(0, item.clone());
        list
    }

    pub fn sheet(&self, id: &str, width: u32, sheet: u32) -> Option<Vec<u8>> {
        if !safe_id(id) {
            return None;
        }
        std::fs::read(self.dir.join(id).join(format!("sheet-{width}-{sheet}.jpg"))).ok()
    }

    /// Remembers a playback report for a title that is kept here, until the server has it.
    pub fn note(&self, event: &str, report: &Value) {
        let (Some(id), Some(ticks)) = (report["ItemId"].as_str(), report["PositionTicks"].as_i64()) else { return };
        let mut entries = self.entries();
        let Some(entry) = entries.iter_mut().find(|e| e.title.item.id == id) else { return };
        let (ticks, played) = match event {
            "/Stopped" => settle(ticks, entry.title.item.run_time_ticks.unwrap_or(0)),
            _ => (ticks, false),
        };
        let at = timestamp(SystemTime::now());
        let watched = Watched { ticks, played, at, sent: false };
        // At the worst, the position is lost.
        let _ = save_json(&self.dir.join(id).join("watched.json"), &watched);
        entry.watched = Some(watched);
        entry.apply_watched();
    }

    /// The server took this report.
    pub fn sent(&self, report: &Value) {
        let (Some(id), Some(ticks)) = (report["ItemId"].as_str(), report["PositionTicks"].as_i64()) else { return };
        let mut entries = self.entries();
        let Some(entry) = entries.iter_mut().find(|e| e.title.item.id == id) else { return };
        let settled = settle(ticks, entry.title.item.run_time_ticks.unwrap_or(0)).0;
        // A later one may still be on its way.
        if let Some(w) = entry.watched.as_mut().filter(|w| w.ticks == ticks || w.ticks == settled) {
            w.sent = true;
            let _ = save_json(&self.dir.join(id).join("watched.json"), w);
        }
    }

    pub fn has_unsent(&self) -> bool {
        self.entries().iter().any(|e| e.watched.as_ref().is_some_and(|w| !w.sent))
    }

    /// Brings the server and this PC to the same state. What was watched last wins.
    pub fn sync(&self) -> Result<(), String> {
        let ids: Vec<String> = self.entries().iter().map(|e| e.title.item.id.clone()).collect();
        if ids.is_empty() {
            return Ok(());
        }
        let states = self.client.watch_states(&ids)?;
        for gone in ids.iter().filter(|id| !states.iter().any(|s| s.0 == **id)) {
            // The server doesn't have it anymore, so there is nobody to tell.
            self.change(gone, |e| {
                if let Some(w) = &mut e.watched {
                    w.sent = true;
                }
            });
        }
        for (id, theirs) in states {
            let mine = self.entries().iter().find(|e| e.title.item.id == id).map(|e| {
                (e.watched.clone().filter(|w| !w.sent), e.title.item.run_time_ticks.unwrap_or(0))
            });
            let Some((mine, runtime)) = mine else { continue };
            match mine {
                Some(w) if is_newer(&w, &theirs) => {
                    let (ticks, played) = settle(w.ticks, runtime);
                    // A finished title is already back at the start.
                    let played = played || w.played;
                    self.client.set_watch_state(&id, ticks, played, &w.at)?;
                    self.keep(&id, &w, ticks, played);
                }
                Some(w) => self.keep(&id, &w, theirs.playback_position_ticks, theirs.played),
                None => {
                    self.change(&id, |e| {
                        e.watched = None;
                        e.title.item.user_data = theirs;
                    });
                    let _ = std::fs::remove_file(self.dir.join(&id).join("watched.json"));
                }
            }
        }
        Ok(())
    }

    /// Notes that both sides agree, unless the title was watched further in the meantime.
    fn keep(&self, id: &str, was: &Watched, ticks: i64, played: bool) {
        let path = self.dir.join(id).join("watched.json");
        self.change(id, |e| {
            if e.watched.as_ref() == Some(was) {
                let now = Watched { ticks, played, sent: true, at: was.at.clone() };
                let _ = save_json(&path, &now);
                e.watched = Some(now);
                e.apply_watched();
            }
        });
    }

    /// Free space where new videos go.
    pub fn free_space(&self) -> Option<u64> {
        let videos = self.videos.lock().unwrap().clone();
        // The folder is only made for the first download.
        videos.ancestors().find(|d| d.is_dir()).and_then(free_space)
    }
}

fn is_newer(mine: &Watched, theirs: &UserData) -> bool {
    // Both sort by time, down to the second.
    let second = |at: &str| at.get(..19).map(str::to_owned);
    theirs.last_played_date.as_deref().is_none_or(|t| second(&mine.at) >= second(t))
}

/// Where an episode comes in its show.
fn place(item: &Item) -> (i64, i64) {
    (item.parent_index_number.unwrap_or(i64::MAX), item.index_number.unwrap_or(i64::MAX))
}

fn read_entry(title: Title, dir: &Path) -> Entry {
    let mut entry = Entry::new(title, Stage::Waiting);
    let t = &entry.title;
    let complete = length(&t.file);
    (entry.stage, entry.done) = match () {
        _ if t.ready && complete == t.size => (Stage::Ready, t.size),
        // Such as a drive that isn't plugged in, so the title stays as it is.
        _ if t.ready => (Stage::Failed("The video isn't in its folder anymore".into()), 0),
        _ if t.paused => (Stage::Paused, length(&part(&t.file))),
        _ => (Stage::Waiting, length(&part(&t.file))),
    };
    entry.watched = load_json(&dir.join("watched.json"));
    entry.apply_watched();
    entry
}

/// Keeps Windows from going to sleep in the middle of a download.
fn stay_awake() {
    #[cfg(windows)]
    // SAFETY: a plain call that only resets the idle timer.
    unsafe {
        use windows_sys::Win32::System::Power::{ES_SYSTEM_REQUIRED, SetThreadExecutionState};
        SetThreadExecutionState(ES_SYSTEM_REQUIRED);
    }
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: `path` ends with a zero, and `free` lives through the call.
    let ok = unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_space(_: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_settle_like_on_the_server() {
        assert_eq!(settle(95, 100), (0, true));
        assert_eq!(settle(3, 100), (0, false));
        assert_eq!(settle(50, 100), (50, false));
        assert_eq!(settle(50, 0), (50, false));
    }

    #[test]
    fn timestamps_are_calendar_dates() {
        let at = |secs| timestamp(SystemTime::UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0), "1970-01-01T00:00:00.0000000Z");
        assert_eq!(at(951_782_400), "2000-02-29T00:00:00.0000000Z");
        assert_eq!(at(1_798_761_599), "2026-12-31T23:59:59.0000000Z");
    }

    #[test]
    fn what_was_watched_last_wins() {
        let mine = Watched { at: "2026-12-27T18:30:05.0000000Z".into(), ..Default::default() };
        let theirs = |at: &str| UserData { last_played_date: Some(at.into()), ..Default::default() };
        assert!(is_newer(&mine, &UserData::default()));
        assert!(is_newer(&mine, &theirs("2026-12-27T18:30:05.123Z")));
        assert!(!is_newer(&mine, &theirs("2026-12-27T19:00:00Z")));
    }

    #[test]
    fn file_names_suit_windows() {
        let source = MediaSource { container: Some("mov,mp4".into()), ..Default::default() };
        let film = Item {
            id: "0123456789abcdef".into(),
            name: "What? A: Film/Story".into(),
            kind: "Movie".into(),
            production_year: Some(2023),
            ..Default::default()
        };
        assert_eq!(file_name(&film, &source), "What A FilmStory (2023) [01234567].mp4");
        let episode = Item {
            series_name: Some("The Show".into()),
            parent_index_number: Some(1),
            index_number: Some(2),
            name: "Pilot".into(),
            kind: "Episode".into(),
            ..film
        };
        let source = MediaSource { container: Some("mkv".into()), ..Default::default() };
        assert_eq!(file_name(&episode, &source), "The Show S1 E2 Pilot [01234567].mkv");
    }

    #[test]
    fn only_plain_ids_become_folders() {
        assert!(safe_id("0a1b-22"));
        assert!(!safe_id(".."));
        assert!(!safe_id("a/b"));
        assert!(!safe_id(""));
    }

    #[test]
    fn titles_survive_saving() {
        let mut item = Item { id: "a1".into(), name: "Film".into(), ..Default::default() };
        item.user_data.playback_position_ticks = 7;
        let title = Title { item, size: 5, ready: true, ..Default::default() };
        let back: Title = serde_json::from_str(&serde_json::to_string(&title).unwrap()).unwrap();
        assert_eq!((back.item.name.as_str(), back.item.user_data.playback_position_ticks), ("Film", 7));
        assert!(back.ready);
    }
}
