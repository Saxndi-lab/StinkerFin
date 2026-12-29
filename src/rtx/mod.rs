//! New frames in between the ones a video has.
//!
//! `bridge` puts this into mpv's chain of filters, `nvidia` runs NVIDIA's libraries,
//! `rife` makes frames on cards that NVIDIA leaves out, `colour` converts frames for both,
//! `files` fetches NVIDIA's libraries and `card` tells which card there is.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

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

/// What happens to a video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plan {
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
        // Enough frames ahead to have the next one of the video in time.
        let ahead = (self.frames + 2).max(4);
        format!(
            "vapoursynth=file=rtx:buffered-frames=1:concurrent-frames={ahead}:user-data={}.{}.{}",
            self.frames, self.model, self.rife as u8
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|p| p.parse::<u32>().ok());
        let mut next = || parts.next().flatten();
        let plan = Self { frames: next()?, model: next()?, rife: next()? > 0 };
        (2..=8).contains(&plan.frames).then_some(plan)
    }
}

// ------------------------------------------------------------ how it is going

/// Why something doesn't work, in words for the player's menu.
type Fault = String;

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
    /// Why no frames can be made.
    pub fn failed(&self) -> Option<&str> {
        self.faults.first().map(String::as_str)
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
    fn plans_survive_the_way_through_mpv() {
        for rife in [true, false] {
            let plan = Plan { frames: 6, model: 1, rife };
            let filter = plan.filter();
            assert_eq!(Plan::parse(filter.rsplit_once('=').unwrap().1), Some(plan));
        }
        assert_eq!(Plan::parse("99.1.0"), None);
        assert_eq!(Plan::parse(""), None);
    }
}
