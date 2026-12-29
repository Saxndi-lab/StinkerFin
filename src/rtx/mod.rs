//! What NVIDIA RTX cards can do for a video beyond the driver's own filter: named
//! levels of super resolution, and frames in between the ones a video has.
//!
//! `bridge` puts this into mpv's chain of filters, `nvidia` runs NVIDIA's libraries,
//! `rife` makes frames on cards that NVIDIA leaves out, `colour` converts frames for both,
//! `files` fetches NVIDIA's libraries and `card` tells which card there is.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer, Serialize};

mod bridge;
mod card;
mod colour;
mod driver;
mod files;
mod nvidia;
mod rife;

pub use card::{Card, card};
#[cfg(windows)]
pub use driver::forget_app;
pub use driver::{GameHdr, game_hdr, keep_game_hdr_off};
pub use files::{Fetching, LICENSE, download_size, fetch, fetching, ready};
pub use rife::close;

/// Tells mpv that the app itself is VapourSynth. Has to run before mpv is loaded, and
/// before there are other threads.
pub fn init() {
    // An empty name is the app itself on Linux.
    let app = if cfg!(windows) { std::env::current_exe().unwrap_or_default() } else { Default::default() };
    // SAFETY: called first thing in `main`.
    unsafe { std::env::set_var("VSSCRIPT_PATH", app) };
}

/// Gives the graphics card's memory back.
pub fn release() {
    nvidia::release();
    // Waits for a frame that is being made, so not here.
    crate::tasks::spawn(rife::release);
}

/// How strongly the picture is improved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Level {
    #[default]
    Off,
    /// The driver's own filter, at the level chosen in the NVIDIA App.
    Driver,
    Low,
    Medium,
    High,
    Ultra,
}

impl Level {
    /// Earlier versions only knew on and off, which was the driver's filter.
    pub fn read<'de, D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        Ok(match value {
            serde_json::Value::Bool(true) => Self::Driver,
            other => serde_json::from_value(other).unwrap_or_default(),
        })
    }

    fn step(self) -> Option<u8> {
        match self {
            Self::Off | Self::Driver => None,
            Self::Low => Some(0),
            Self::Medium => Some(1),
            Self::High => Some(2),
            Self::Ultra => Some(3),
        }
    }
}

/// What NVIDIA's models were trained on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Tuning {
    #[default]
    Standard,
    /// Leaves clean detail alone.
    HighBitrate,
    /// Also removes noise and sharpens. Only for RTX 30 and later.
    Camera,
}

/// What to do for a video that already has the size of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Cleaning {
    #[default]
    Nothing,
    Denoise,
    Sharpen,
}

/// The number that NVIDIA has for a level.
pub fn quality(level: Level, tuning: Tuning, cleaning: Cleaning, enlarge: bool) -> Option<u8> {
    let step = level.step()?;
    if !enlarge {
        return match cleaning {
            Cleaning::Nothing => None,
            Cleaning::Denoise => Some(8 + step),
            Cleaning::Sharpen => Some(12 + step),
        };
    }
    Some(match tuning {
        Tuning::Standard => 1 + step,
        Tuning::HighBitrate => 16 + step,
        // There are only two of these.
        Tuning::Camera => 21 + step / 2 * 2,
    })
}

/// What happens to a video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
    pub quality: Option<u8>,
    /// How large the picture gets, if there is a quality.
    pub size: (u32, u32),
    /// How many frames there are for each one of the video.
    pub frames: u32,
    /// How good the frames are: 0 is the fastest, 2 the best.
    pub model: u32,
    /// Whether RIFE makes them instead of NVIDIA.
    pub rife: bool,
}

impl Plan {
    /// mpv's filter for it.
    pub fn filter(&self) -> String {
        let quality = self.quality.map_or(-1, i32::from);
        // Enough frames ahead to have the next one of the video in time.
        let ahead = (self.frames + 2).max(4);
        format!(
            "vapoursynth=file=rtx:buffered-frames=1:concurrent-frames={ahead}:user-data={quality}.{}.{}.{}.{}.{}",
            self.size.0, self.size.1, self.frames, self.model, self.rife as u8
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|p| p.parse::<i32>().ok());
        let mut next = || parts.next().flatten();
        let quality = u8::try_from(next()?).ok();
        let mut next = || next().and_then(|n| u32::try_from(n).ok());
        let (size, frames) = ((next()?, next()?), next()?);
        let plan = Self { quality, size, frames, model: next()?, rife: next()? > 0 };
        (1..=8).contains(&plan.frames).then_some(plan)
    }

    /// Whether NVIDIA's libraries have anything to do.
    fn needs_nvidia(&self) -> bool {
        self.quality.is_some() || self.frames > 1 && !self.rife
    }

    fn output(&self, width: usize, height: usize) -> (usize, usize) {
        match self.quality {
            Some(_) => (self.size.0 as usize, self.size.1 as usize),
            None => (width, height),
        }
    }
}

/// The size that fills a window, in whole pairs of pixels. None if that isn't larger.
pub fn enlarged(video: (u32, u32), window: (f32, f32)) -> Option<(u32, u32)> {
    let (w, h) = (video.0 as f32, video.1 as f32);
    // NVIDIA goes up to four times.
    let scale = (window.0 / w).min(window.1 / h).min(4.0);
    let even = |v: f32| (v / 2.0).round() as u32 * 2;
    // Below that, nobody sees a difference.
    (scale > 1.05).then(|| (even(w * scale), even(h * scale)))
}

// ------------------------------------------------------------ how it is going

/// What can work or not on its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Upscaling,
    Frames,
}

/// Why something doesn't work, and only what, unless it is everything.
#[derive(Clone, Debug, PartialEq)]
struct Fault {
    part: Option<Part>,
    text: String,
}

impl Fault {
    fn of(self, part: Part) -> Self {
        Self { part: Some(part), ..self }
    }
}

impl From<String> for Fault {
    fn from(text: String) -> Self {
        Self { part: None, text }
    }
}

impl From<&str> for Fault {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

struct Progress {
    plan: Option<Plan>,
    faults: Vec<Fault>,
    /// When the last frames were handed to mpv.
    times: VecDeque<Instant>,
    /// Seconds that a frame takes, on average.
    work: f32,
}

static PROGRESS: Mutex<Progress> =
    Mutex::new(Progress { plan: None, faults: vec![], times: VecDeque::new(), work: 0.0 });

const MEASURED: Duration = Duration::from_secs(4);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    faults: Vec<Fault>,
    /// Frames per second that come out, measured.
    pub rate: Option<f32>,
    /// Milliseconds the graphics card needs for one.
    pub work: f32,
}

impl Status {
    /// Why `part` doesn't work.
    pub fn failed(&self, part: Part) -> Option<&str> {
        self.faults.iter().find(|f| f.part.is_none_or(|p| p == part)).map(|f| f.text.as_str())
    }
}

pub fn status() -> Status {
    let p = PROGRESS.lock().unwrap();
    let recent: Vec<_> = p.times.iter().filter(|t| t.elapsed() < MEASURED).collect();
    let rate = match recent[..] {
        // A few frames say nothing yet.
        [first, .., last] if last.duration_since(*first) > MEASURED / 8 => {
            Some((recent.len() - 1) as f32 / last.duration_since(*first).as_secs_f32())
        }
        _ => None,
    };
    Status { faults: p.faults.clone(), rate, work: p.work * 1000.0 }
}

/// Forgets earlier failures, to try again.
pub fn retry() {
    PROGRESS.lock().unwrap().faults.clear();
}

fn started(plan: Plan, fault: Option<Fault>) {
    let mut p = PROGRESS.lock().unwrap();
    if p.plan != Some(plan) {
        p.work = 0.0;
    }
    p.plan = Some(plan);
    p.faults.extend(fault);
    p.times.clear();
}

/// The time one frame took on the graphics card, or why there is none.
fn report(result: Result<Duration, Fault>) {
    let mut p = PROGRESS.lock().unwrap();
    match result {
        Ok(time) if p.work == 0.0 => p.work = time.as_secs_f32(),
        Ok(time) => p.work += (time.as_secs_f32() - p.work) * 0.05,
        Err(e) => p.faults.push(e),
    }
}

fn delivered(ok: bool) {
    if !ok {
        return;
    }
    let mut p = PROGRESS.lock().unwrap();
    p.times.push_back(Instant::now());
    while p.times.front().is_some_and(|t| t.elapsed() > MEASURED) {
        p.times.pop_front();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_have_nvidias_numbers() {
        let q = |level, tuning| quality(level, tuning, Cleaning::Nothing, true);
        assert_eq!(q(Level::Off, Tuning::Standard), None);
        assert_eq!(q(Level::Driver, Tuning::Standard), None);
        assert_eq!(q(Level::Low, Tuning::Standard), Some(1));
        assert_eq!(q(Level::Ultra, Tuning::Standard), Some(4));
        assert_eq!(q(Level::Ultra, Tuning::HighBitrate), Some(19));
        assert_eq!([Level::Low, Level::Medium, Level::High, Level::Ultra].map(|l| q(l, Tuning::Camera).unwrap()), [21, 21, 23, 23]);
        assert_eq!(quality(Level::High, Tuning::Standard, Cleaning::Nothing, false), None);
        assert_eq!(quality(Level::Low, Tuning::Standard, Cleaning::Denoise, false), Some(8));
        assert_eq!(quality(Level::Ultra, Tuning::Camera, Cleaning::Sharpen, false), Some(15));
    }

    #[test]
    fn plans_survive_the_way_through_mpv() {
        for (quality, rife) in [(None, true), (Some(3), false)] {
            let plan = Plan { quality, size: (3840, 2160), frames: 6, model: 1, rife };
            let filter = plan.filter();
            assert_eq!(Plan::parse(filter.rsplit_once('=').unwrap().1), Some(plan));
        }
        assert_eq!(Plan::parse("3.1.1.99.1.0"), None);
        assert_eq!(Plan::parse(""), None);
    }

    #[test]
    fn pictures_grow_to_the_window() {
        assert_eq!(enlarged((1920, 1080), (3840.0, 2160.0)), Some((3840, 2160)));
        assert_eq!(enlarged((1920, 800), (3840.0, 2160.0)), Some((3840, 1600)));
        assert_eq!(enlarged((1920, 1080), (1920.0, 1200.0)), None);
        assert_eq!(enlarged((640, 360), (3840.0, 2160.0)), Some((2560, 1440)));
    }

    #[test]
    fn the_old_switch_means_the_driver() {
        let read = |json| Level::read(&mut serde_json::Deserializer::from_str(json)).unwrap();
        assert_eq!(read("true"), Level::Driver);
        assert_eq!(read("false"), Level::Off);
        assert_eq!(read("\"High\""), Level::High);
        assert_eq!(read("\"Later\""), Level::Off);
    }
}
