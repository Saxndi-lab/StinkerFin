//! Artwork: downloaded and decoded on worker threads, cached on disk, and kept
//! as GPU textures up to a memory budget.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, SystemTime};

use egui::{ColorImage, TextureHandle, TextureOptions};

use crate::api::{ANYWHERE, Client, ImageRef};

/// Mostly they wait for the server.
const THREADS: usize = 8;
/// How much goes to the graphics card in one frame, so that scrolling stays smooth.
const UPLOAD: usize = 16 * 1024 * 1024;
const TEXTURE_BUDGET: usize = 384 * 1024 * 1024;
const DISK_BUDGET: u64 = 512 * 1024 * 1024;

type Key = (ImageRef, u32);

enum Slot {
    Queued,
    Ready { texture: TextureHandle, since: f64 },
    Failed { at: f64 },
}

struct Entry {
    slot: Slot,
    last_used: u64,
}

#[derive(Default)]
struct Queue {
    /// Newest last. Workers take from the end, so what is on screen now comes first.
    jobs: Vec<(Key, Arc<Client>)>,
    closed: bool,
}

pub struct Images {
    entries: HashMap<Key, Entry>,
    queue: Arc<(Mutex<Queue>, Condvar)>,
    results: Receiver<(Key, Option<ColorImage>)>,
    frame: u64,
}

impl Images {
    pub fn new(ctx: &egui::Context) -> Self {
        let queue = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (tx, results) = channel();
        for _ in 0..THREADS {
            let (queue, tx, ctx) = (queue.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || worker(&queue, &tx, &ctx));
        }
        std::thread::spawn(trim_disk_cache);
        Self { entries: HashMap::new(), queue, results, frame: 0 }
    }

    /// Call once per frame: uploads finished images and drops unused ones.
    pub fn begin_frame(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        let now = ctx.input(|i| i.time);
        let mut uploaded = 0;
        while let Ok((key, image)) = self.results.try_recv() {
            uploaded += image.as_ref().map_or(0, |i| i.pixels().len() * 4);
            let slot = match image {
                Some(image) => Slot::Ready {
                    texture: ctx.load_texture("art", image, TextureOptions::LINEAR),
                    since: now,
                },
                None => Slot::Failed { at: now },
            };
            self.entries.insert(key, Entry { slot, last_used: self.frame });
            if uploaded >= UPLOAD {
                ctx.request_repaint();
                break;
            }
        }

        // Forget queued images that scrolled away before they were fetched.
        {
            let mut q = self.queue.0.lock().unwrap();
            let (entries, frame) = (&mut self.entries, self.frame);
            q.jobs.retain(|(key, _)| {
                let wanted = entries.get(key).is_some_and(|e| e.last_used + 3 >= frame);
                if !wanted {
                    entries.remove(key);
                }
                wanted
            });
        }
        self.evict();
    }

    fn evict(&mut self) {
        let mut used = 0;
        let mut idle: Vec<(u64, usize, Key)> = vec![];
        for (key, e) in &self.entries {
            if let Slot::Ready { texture, .. } = &e.slot {
                let size = texture.byte_size();
                used += size;
                if e.last_used + 2 < self.frame {
                    idle.push((e.last_used, size, key.clone()));
                }
            }
        }
        if used <= TEXTURE_BUDGET {
            return;
        }
        idle.sort_by_key(|(last, _, _)| *last);
        for (_, size, key) in idle {
            if used <= TEXTURE_BUDGET {
                break;
            }
            self.entries.remove(&key);
            used -= size;
        }
    }

    /// Returns the texture and its fade-in opacity, or starts loading it.
    /// `width` is in physical pixels.
    pub fn get(
        &mut self,
        ctx: &egui::Context,
        client: &Arc<Client>,
        image: &ImageRef,
        width: f32,
    ) -> Option<(TextureHandle, f32)> {
        // A few fixed sizes, so resizing the window doesn't refetch everything.
        let width = [160, 240, 320, 480, 640, 960, 1280, 1920, 2560]
            .into_iter()
            .find(|w| *w as f32 >= width)
            .unwrap_or(3840);
        let key = (image.clone(), width);
        let now = ctx.input(|i| i.time);
        let frame = self.frame;
        if let Some(e) = self.entries.get_mut(&key) {
            e.last_used = frame;
            match &e.slot {
                Slot::Ready { texture, since } => {
                    let alpha = ((now - since) / 0.2).clamp(0.0, 1.0) as f32;
                    if alpha < 1.0 {
                        ctx.request_repaint();
                    }
                    return Some((texture.clone(), alpha));
                }
                Slot::Queued => return None,
                Slot::Failed { at } if now - at < 30.0 => return None,
                Slot::Failed { .. } => {}
            }
        }
        self.entries.insert(key.clone(), Entry { slot: Slot::Queued, last_used: frame });
        self.queue.0.lock().unwrap().jobs.push((key, client.clone()));
        self.queue.1.notify_one();
        None
    }

    /// Gives back the memory of everything that isn't on screen. It comes back from the disk.
    pub fn rest(&mut self) {
        let frame = self.frame;
        self.entries.retain(|_, e| e.last_used + 2 >= frame);
    }

    pub fn clear(&mut self) {
        self.queue.0.lock().unwrap().jobs.clear();
        self.entries.clear();
    }
}

impl Drop for Images {
    fn drop(&mut self) {
        self.queue.0.lock().unwrap().closed = true;
        self.queue.1.notify_all();
    }
}

fn worker(queue: &(Mutex<Queue>, Condvar), tx: &Sender<(Key, Option<ColorImage>)>, ctx: &egui::Context) {
    loop {
        let (key, client) = {
            let mut q = queue.0.lock().unwrap();
            loop {
                if q.closed {
                    return;
                }
                if let Some(job) = q.jobs.pop() {
                    break job;
                }
                q = queue.1.wait(q).unwrap();
            }
        };
        // A damaged file must not take the worker with it.
        let image = catch_unwind(AssertUnwindSafe(|| fetch(&client, &key))).unwrap_or_default();
        if tx.send((key, image)).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn cache_dir() -> PathBuf {
    crate::config::data_dir().join("images")
}

fn fetch(client: &Client, key: &Key) -> Option<ColorImage> {
    let url = client.image_url(&key.0, key.1);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    let path = cache_dir().join(format!("{:016x}", h.finish()));
    // Those from other sites come in one size, which can be far more than a preview needs.
    let fit = |img| if key.0.kind == ANYWHERE { shrink(img, key.1 as usize) } else { img };

    if let Some(img) = std::fs::read(&path).ok().and_then(|b| decode(&b)) {
        // Marks the file as recently used for `trim_disk_cache`. Once a day is enough.
        let old = |at: SystemTime| at.elapsed().is_ok_and(|age| age > Duration::from_secs(24 * 3600));
        if std::fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(old)
            && let Ok(f) = std::fs::File::options().append(true).open(&path)
        {
            let _ = f.set_modified(SystemTime::now());
        }
        return Some(fit(img));
    }
    // Pictures of titles on this PC are there without a connection too.
    let saved = crate::offline::image(&client.user_id, &key.0).and_then(|b| decode(&b));
    if let Some(img) = &saved
        && img.width() as f32 >= key.1 as f32 * 0.9
    {
        return saved.map(|img| shrink(img, key.1 as usize));
    }
    let Some(bytes) = client.get_bytes(&url).ok() else { return saved };
    let img = decode(&bytes)?;
    let _ = std::fs::create_dir_all(cache_dir());
    let _ = std::fs::write(&path, &bytes);
    Some(fit(img))
}

/// Saved pictures can be a lot larger than they are shown.
pub fn shrink(img: ColorImage, width: usize) -> ColorImage {
    let [w, h] = img.resolution();
    if w < width * 3 / 2 {
        return img;
    }
    let pixels: Vec<u8> = img.pixels().iter().flat_map(|p| p.to_array()).collect();
    let Some(full) = image::RgbaImage::from_raw(w as u32, h as u32, pixels) else { return img };
    let height = (h * width / w).max(1);
    let small = image::imageops::thumbnail(&full, width as u32, height as u32);
    ColorImage::from_rgba_premultiplied([width, height], small.as_raw())
}

pub fn decode(bytes: &[u8]) -> Option<ColorImage> {
    let img = image::load_from_memory(bytes).ok()?;
    let size = [img.width() as usize, img.height() as usize];
    Some(match img {
        // Photos and most artwork, without a detour through transparency.
        image::DynamicImage::ImageRgb8(img) => ColorImage::from_rgb(size, img.as_raw()),
        img => ColorImage::from_rgba_unmultiplied(size, img.into_rgba8().as_raw()),
    })
}

fn trim_disk_cache() {
    // Leave the first seconds of startup to the UI.
    std::thread::sleep(Duration::from_secs(10));
    let Ok(dir) = std::fs::read_dir(cache_dir()) else { return };
    let mut files: Vec<_> = dir
        .flatten()
        .filter_map(|f| {
            let m = f.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), f.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= DISK_BUDGET {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}
