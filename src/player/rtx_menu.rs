//! The player's side of the NVIDIA RTX features and of what other cards have in their place:
//! the menu, mpv's filters and shaders, and the display of frame rates.

use super::*;
use crate::rtx::{self, Card, Cleaning, Fetching, Level, Part, Plan, Tuning};

const LEVELS: [(Level, &str, &str); 6] = [
    (Level::Off, "Off", ""),
    (Level::Driver, "Driver", "Level from the NVIDIA app"),
    (Level::Low, "Low", "Fastest"),
    (Level::Medium, "Medium", "Balanced"),
    (Level::High, "High", "More detail"),
    (Level::Ultra, "Ultra", "Most detail, slowest"),
];

/// For cards that aren't RTX, where shaders enlarge the picture.
const OPEN_LEVELS: [(Level, &str, &str); 4] = [
    (Level::Off, "Off", ""),
    (Level::Low, "Low", "FSR, fastest"),
    (Level::Medium, "Medium", "AI, balanced"),
    (Level::High, "High", "AI, most detail, slowest"),
];

const TUNINGS: [(Tuning, &str); 3] = [
    (Tuning::Standard, "Any kind"),
    (Tuning::HighBitrate, "Clean, high bitrate"),
    (Tuning::Camera, "Noisy or soft"),
];

const CLEANINGS: [(Cleaning, &str); 3] =
    [(Cleaning::Nothing, "Leave as it is"), (Cleaning::Denoise, "Remove noise"), (Cleaning::Sharpen, "Sharpen")];

const MODELS: [&str; 3] = ["Fast", "Balanced", "Best"];

/// How many frames there can be for each one of the video.
const FRAMES: [u32; 4] = [1, 2, 4, 6];

#[derive(Clone, Copy)]
pub(super) enum Choice {
    Level(Level),
    Tuning,
    Cleaning,
    Frames(u32),
    Model,
    Method,
    /// More frames than AMD's driver makes, so RIFE makes them.
    RifeFrames(u32),
    Hdr,
    Rates,
    License,
    Fetch,
    Retry,
}

fn next<T: Copy + PartialEq>(all: impl Iterator<Item = T> + Clone, now: T) -> T {
    all.clone().skip_while(|v| *v != now).nth(1).or(all.clone().next()).unwrap_or(now)
}

fn name<T: Copy + PartialEq>(all: &[(T, &'static str)], now: T) -> &'static str {
    all.iter().find(|v| v.0 == now).map_or("", |v| v.1)
}

/// A frame rate, without decimals that say nothing.
fn rate_text(rate: f64) -> String {
    let text = format!("{rate:.2}");
    format!("{} fps", text.trim_end_matches('0').trim_end_matches('.'))
}

fn is_hdr(video: &VideoParams) -> bool {
    matches!(video.gamma.as_deref(), Some("pq" | "hlg"))
}

/// What is possible right now.
#[derive(Clone, Copy)]
struct Able {
    /// NVIDIA's own levels, instead of the driver's.
    levels: bool,
    frames: bool,
    hdr: bool,
    /// Models for noisy video.
    cleans: bool,
    /// RIFE makes the frames.
    rife: bool,
    /// AMD's driver does.
    amd: bool,
    /// NVIDIA's libraries and driver can do something.
    rtx: bool,
}

/// The menu's name.
pub(super) fn title() -> &'static str {
    if rtx::card().is_rtx() { "NVIDIA RTX" } else { "Enhance video" }
}

/// The level that a card without NVIDIA's has for a choice.
fn open_level(level: Level) -> Level {
    match level {
        // The driver's filter is NVIDIA's.
        Level::Driver => Level::Medium,
        Level::Ultra => Level::High,
        level => level,
    }
}

/// The shader for a level on such cards, if there is anything to enlarge.
fn shader(chosen: &Settings, video: &VideoParams, size: Vec2) -> &'static str {
    let Some(target) = target(video, size) else { return "" };
    // The models double the picture, and mpv makes the rest of the way. They do nothing
    // below 1.3 times.
    let little = target.0 as f32 <= video.w as f32 * 1.3 || target.1 as f32 <= video.h as f32 * 1.3;
    match (open_level(chosen.rtx_upscaling), chosen.rtx_tuning == Tuning::Camera) {
        (Level::Off, _) => "",
        (level, _) if little || level == Level::Low => "FSR.glsl",
        (Level::Medium, false) => "ArtCNN_C4F16.glsl",
        (Level::Medium, true) => "ArtCNN_C4F16_DS.glsl",
        (Level::High, false) => "ArtCNN_C4F32.glsl",
        (Level::High, true) => "ArtCNN_C4F32_DS.glsl",
        _ => "",
    }
}

/// What older cards use for noisy video instead.
fn without_camera(tuning: Tuning) -> Tuning {
    if tuning == Tuning::Camera { Tuning::Standard } else { tuning }
}

/// The size a level of upscaling makes, if it makes the picture larger.
fn target(video: &VideoParams, size: Vec2) -> Option<(u32, u32)> {
    if video.w <= 0 || video.h <= 0 || is_hdr(video) {
        return None;
    }
    rtx::enlarged((video.w as u32, video.h as u32), (size.x, size.y))
}

/// mpv's filters for what was chosen.
fn filters(chosen: &Settings, video: &VideoParams, size: Vec2, able: Able) -> String {
    if video.w <= 0 || video.h <= 0 {
        return String::new();
    }
    if able.amd && chosen.rtx_frames > 1 {
        // Only takes pictures that are on the card.
        return "format=d3d11,amf_frc".into();
    }
    let level = if able.rtx { chosen.rtx_upscaling } else { Level::Off };
    // Video with an odd size can't have half as much colour.
    let whole = video.w % 2 == 0 && video.h % 2 == 0;
    let target = target(video, size);
    let tuning = if able.cleans { chosen.rtx_tuning } else { without_camera(chosen.rtx_tuning) };
    let quality = rtx::quality(level, tuning, chosen.rtx_cleaning, target.is_some())
        .filter(|_| able.levels && whole && !is_hdr(video));
    let frames = if able.frames && whole { chosen.rtx_frames } else { 1 };
    let plan = Plan {
        quality,
        size: target.unwrap_or((video.w as u32, video.h as u32)),
        frames,
        model: chosen.rtx_model.min(2),
        rife: able.rife && frames > 1,
    };
    let mut all = vec![];
    if plan.quality.is_some() || plan.frames > 1 {
        all.push(plan.filter());
    }
    // The driver steps in while NVIDIA's own levels aren't there.
    let driver = level == Level::Driver || level != Level::Off && !able.levels;
    let driver = rtx_filter(video, size, driver, able.rtx && chosen.rtx_hdr && able.hdr);
    if !driver.is_empty() {
        all.push(driver);
    }
    all.join(",")
}

impl Player {
    fn able(&self, status: &rtx::Status) -> Able {
        let works = |part| status.failed(part).is_none();
        Able {
            levels: rtx::ready() && works(Part::Upscaling),
            frames: self.frames_ready() && works(Part::Frames),
            hdr: self.hdr_screen(),
            cleans: rtx::card().cleans(),
            rife: self.uses_rife(),
            amd: self.uses_amd(),
            rtx: rtx::card().is_rtx(),
        }
    }

    fn uses_amd(&self) -> bool {
        self.settings.amd_frames && !self.amd_failed && rtx::card() == Card::Amd
    }

    /// Whether something changes the picture right now.
    pub(super) fn enhances(&self) -> bool {
        !self.rtx.is_empty() || !self.shader.is_empty() || self.makes_hdr
    }

    /// Whether frames are being made.
    fn makes_frames(&self) -> bool {
        self.rtx.contains("vapoursynth") || self.rtx.contains("amf_frc")
    }

    /// Whether RIFE makes the frames, because it was chosen or because NVIDIA can't.
    fn uses_rife(&self) -> bool {
        self.settings.rtx_rife || rtx::card().needs_rife()
    }

    /// RIFE comes with the app.
    fn frames_ready(&self) -> bool {
        self.uses_rife() || rtx::ready()
    }

    /// mpv takes AMD's filter out if the card or the driver can't do it, and plays on.
    fn watch_amd(&mut self, s: &State) {
        let playing = s.started && !s.paused && !s.buffering && !s.seeking;
        if !playing || !self.rtx.contains("amf_frc") {
            self.amd_since = None;
            return;
        }
        let since = *self.amd_since.get_or_insert_with(Instant::now);
        let rate = |text: &str| text.parse::<f64>().unwrap_or(0.0);
        let (before, after) = (rate(&s.fps), rate(&s.filtered_fps));
        if since.elapsed() > Duration::from_secs(4) && before > 0.0 && after < before * 1.5 {
            self.amd_failed = true;
        }
    }

    /// Enlarging and HDR on cards that aren't RTX.
    fn enhance_open(&mut self, s: &State, size: Vec2) {
        let shader = shader(&self.settings, &s.video, size);
        if shader != self.shader {
            self.mpv.command(&["change-list", "glsl-shaders", "clr", ""]);
            if !shader.is_empty() {
                let path = exe_dir().unwrap_or_default().join("shaders").join(shader);
                self.mpv.command(&["change-list", "glsl-shaders", "append", &path.to_string_lossy()]);
            }
            self.shader = shader;
        }
        let hdr = self.settings.rtx_hdr && self.hdr_screen() && !is_hdr(&s.video);
        if hdr != self.makes_hdr {
            // The method by the ITU that is meant for this direction, too.
            self.mpv.set("tone-mapping", if hdr { "bt.2446a" } else { "auto" });
            self.mpv.set("inverse-tone-mapping", if hdr { "yes" } else { "no" });
            self.makes_hdr = hdr;
        }
    }

    /// Keeps the filters in line with the video and the window.
    pub(super) fn enhance(&mut self, s: &State, size: Vec2) {
        // Once mpv had the time to let go of them.
        if self.rtx_holds && !self.rtx.contains("vapoursynth") && self.rtx_since.elapsed() > Duration::from_secs(2) {
            self.rtx_holds = false;
            rtx::release();
        }
        let c = &self.settings;
        let wanted = c.rtx_upscaling != Level::Off || c.rtx_frames > 1 || c.rtx_hdr;
        if !(wanted || self.enhances()) || !cfg!(windows) || !s.started || rtx::card() == Card::Looking {
            return;
        }
        if self.rtx_size.0 != size {
            self.rtx_size = (size, Instant::now());
        }
        // Not while the window is being resized, because each change interrupts the video.
        if self.rtx_size.1.elapsed() < Duration::from_millis(400) {
            return;
        }
        if !rtx::card().is_rtx() {
            self.watch_amd(s);
            self.enhance_open(s, size);
        }
        let filter = filters(&self.settings, &s.video, size, self.able(&rtx::status()));
        if filter != self.rtx {
            if filter.contains("amf_frc") {
                // mpv keeps the filters it had if this one can't start, and RIFE's frames
                // would then pass for AMD's.
                self.mpv.command(&["vf", "set", ""]);
            }
            self.mpv.command(&["vf", "set", &filter]);
            self.rtx_holds |= filter.contains("vapoursynth");
            self.rtx = filter;
            self.rtx_since = Instant::now();
        }
    }

    /// Whether the driver's part of the filters had its time and changed nothing.
    fn driver_failed(&self, s: &State, part: &str) -> bool {
        let same = match part {
            "scale=" => s.picture.w == s.video.w,
            _ => s.picture.gamma == s.video.gamma,
        };
        self.rtx_since.elapsed() > Duration::from_secs(1) && self.rtx.contains(part) && same
    }

    /// What upscaling does right now, in a few words.
    fn upscaling_text(&self, s: &State, status: &rtx::Status) -> String {
        let c = &self.settings;
        if !rtx::card().is_rtx() {
            let level = open_level(c.rtx_upscaling);
            let level = OPEN_LEVELS.iter().find(|l| l.0 == level).map_or("", |l| l.1);
            return match target(&s.video, self.rtx_size.0) {
                _ if c.rtx_upscaling == Level::Off || !s.started => level.into(),
                _ if is_hdr(&s.video) => "Not for HDR".into(),
                // Too little to do for the model.
                Some((w, h)) if self.shader.starts_with("FSR") => format!("FSR, {w}×{h}"),
                Some((w, h)) => format!("{level}, {w}×{h}"),
                None => "Sharp already".into(),
            };
        }
        let level = LEVELS.iter().find(|l| l.0 == c.rtx_upscaling).map_or("", |l| l.1);
        let own = !matches!(c.rtx_upscaling, Level::Off | Level::Driver);
        let level = if own && !self.able(status).levels { "Driver" } else { level };
        if c.rtx_upscaling == Level::Off || !s.started {
            return level.into();
        }
        if is_hdr(&s.video) {
            return "Not for HDR".into();
        }
        if self.driver_failed(s, "scale=") {
            return "Not available".into();
        }
        match target(&s.video, self.rtx_size.0) {
            Some((w, h)) => format!("{level}, {w}×{h}"),
            None if own && level != "Driver" && c.rtx_cleaning != Cleaning::Nothing => {
                format!("{level}, {}", name(&CLEANINGS, c.rtx_cleaning).to_lowercase())
            }
            None => "Sharp already".into(),
        }
    }

    pub(super) fn rtx_rows(&self, menu: Menu, s: &State) -> Vec<MenuRow> {
        let c = &self.settings;
        let status = rtx::status();
        let row = |label: &str, detail: String, selected: bool, action: MenuAction| MenuRow {
            label: label.into(),
            detail,
            selected,
            action,
        };
        let rtx = MenuAction::Rtx;
        let is_rtx = rtx::card().is_rtx();
        let back = || MenuRow::plain(format!("‹  {}", title()), MenuAction::Open(Menu::Rtx));
        let fps: f64 = s.fps.parse().unwrap_or(0.0);
        let mut rows = vec![];
        match menu {
            Menu::RtxUpscaling => {
                let mut back = back();
                if let Some((w, h)) = target(&s.video, self.rtx_size.0) {
                    back.detail = format!("{}×{} to {w}×{h}", s.video.w, s.video.h);
                }
                rows.push(back);
                if !is_rtx {
                    let now = open_level(c.rtx_upscaling);
                    rows.extend(OPEN_LEVELS.iter().map(|(level, label, detail)| {
                        row(label, (*detail).into(), now == *level, rtx(Choice::Level(*level)))
                    }));
                    // FSR has nothing for it.
                    let ai = matches!(now, Level::Medium | Level::High);
                    let noisy = if c.rtx_tuning == Tuning::Camera { Tuning::Camera } else { Tuning::Standard };
                    let action = if ai { rtx(Choice::Tuning) } else { MenuAction::Nothing };
                    rows.push(row("Video is", name(&TUNINGS, noisy).into(), false, action));
                    return rows;
                }
                rows.extend(LEVELS.iter().map(|(level, label, detail)| {
                    row(label, (*detail).into(), c.rtx_upscaling == *level, rtx(Choice::Level(*level)))
                }));
                // Always there, so the rows stay in place, but the driver can't be told.
                let own = !matches!(c.rtx_upscaling, Level::Off | Level::Driver);
                let choice = |choice| if own { rtx(choice) } else { MenuAction::Nothing };
                let tuning = if rtx::card().cleans() { c.rtx_tuning } else { without_camera(c.rtx_tuning) };
                rows.push(row("Video is", name(&TUNINGS, tuning).into(), false, choice(Choice::Tuning)));
                let cleaning = name(&CLEANINGS, c.rtx_cleaning).into();
                rows.push(row("If it fills the window", cleaning, false, choice(Choice::Cleaning)));
            }
            Menu::RtxFrames => {
                rows.push(back());
                let amd = self.uses_amd();
                rows.extend(FRAMES.iter().map(|n| {
                    let (label, new) = (format!("{n}×"), fps * *n as f64);
                    let detail = match s.display_fps.parse::<f64>() {
                        _ if *n == 1 || fps <= 0.0 => String::new(),
                        Ok(screen) if screen > 0.0 && new > screen * 1.02 => {
                            format!("{}, screen shows {screen:.0}", rate_text(new))
                        }
                        _ => rate_text(new),
                    };
                    let label = if *n == 1 { "Off" } else { &label };
                    if amd && *n > 2 {
                        return row(label, format!("{detail}, with RIFE"), false, rtx(Choice::RifeFrames(*n)));
                    }
                    let on = c.rtx_frames == *n || amd && *n == 2 && c.rtx_frames > 1;
                    row(label, detail, on, rtx(Choice::Frames(*n)))
                }));
                let model = MODELS[c.rtx_model.min(2) as usize].into();
                // AMD's driver decides by the size of the video.
                let (model, action) =
                    if amd { ("Automatic".into(), MenuAction::Nothing) } else { (model, rtx(Choice::Model)) };
                rows.push(row("Quality", model, false, action));
                let (method, action) = match rtx::card().needs_rife() {
                    _ if amd => ("AMD", rtx(Choice::Method)),
                    _ if self.amd_failed => ("RIFE, AMD's didn't start", rtx(Choice::Method)),
                    _ if rtx::card() == Card::Amd => ("RIFE", rtx(Choice::Method)),
                    _ if !is_rtx => ("RIFE", MenuAction::Nothing),
                    true => ("RIFE, for RTX 20 and 30", MenuAction::Nothing),
                    false => (if c.rtx_rife { "RIFE" } else { "NVIDIA" }, rtx(Choice::Method)),
                };
                rows.push(row("Method", method.into(), false, action));
            }
            Menu::RtxFiles => {
                rows.push(back());
                rows.push(MenuRow::plain("This part comes from NVIDIA, under its license", MenuAction::Nothing));
                rows.push(MenuRow::plain("Read the license", rtx(Choice::License)));
                let size = rtx::download_size() / 1_000_000;
                match rtx::fetching() {
                    _ if rtx::ready() => rows.push(row("Ready to use", String::new(), true, MenuAction::Nothing)),
                    Fetching::Yes(part) => {
                        let text = format!("Downloading…  {:.0}%", part * 100.0);
                        rows.push(MenuRow::plain(text, MenuAction::Nothing));
                    }
                    other => {
                        if let Fetching::Failed(e) = other {
                            rows.push(MenuRow::plain(e, MenuAction::Nothing));
                        }
                        rows.push(MenuRow::plain(format!("Accept and download ({size} MB)"), rtx(Choice::Fetch)));
                    }
                }
            }
            _ => {
                let on = c.rtx_upscaling != Level::Off;
                let text = self.upscaling_text(s, &status);
                rows.push(row("Upscaling", text, on, MenuAction::Open(Menu::RtxUpscaling)));
                let on = c.rtx_frames > 1;
                let text = match () {
                    () if !on => "Off".into(),
                    () if !self.frames_ready() => "Needs a download".into(),
                    () if status.failed(Part::Frames).is_some() => "Not available".into(),
                    () if fps > 0.0 => format!("{}×, {}", c.rtx_frames, rate_text(fps * c.rtx_frames as f64)),
                    () => format!("{}×", c.rtx_frames),
                };
                rows.push(row("Frame generation", text, on, MenuAction::Open(Menu::RtxFrames)));
                let text = match () {
                    () if !c.rtx_hdr => "Off",
                    () if is_hdr(&s.video) => "HDR already",
                    () if !self.hdr_screen() => "HDR is off in Windows",
                    () if is_rtx && self.driver_failed(s, "true-hdr") => "Not available",
                    () => "On",
                };
                let label = if is_rtx { "RTX HDR" } else { "Normal video to HDR" };
                rows.push(row(label, text.into(), c.rtx_hdr, rtx(Choice::Hdr)));
                let text = if c.rtx_rates { "On" } else { "Off" };
                rows.push(row("Show frame rates", text.into(), c.rtx_rates, rtx(Choice::Rates)));
                if let Some(e) = status.failed(Part::Upscaling).or(status.failed(Part::Frames)) {
                    rows.push(row(e, "Try again".into(), false, rtx(Choice::Retry)));
                }
                match rtx::fetching() {
                    _ if rtx::ready() || !is_rtx => {}
                    Fetching::Yes(part) => {
                        let text = format!("{:.0}%", part * 100.0);
                        rows.push(row("Downloading from NVIDIA…", text, false, MenuAction::Open(Menu::RtxFiles)));
                    }
                    _ => {
                        let size = format!("{} MB", rtx::download_size() / 1_000_000);
                        let label = if rtx::card().needs_rife() {
                            "Get upscaling levels"
                        } else {
                            "Get levels and frame generation"
                        };
                        rows.push(row(label, size, false, MenuAction::Open(Menu::RtxFiles)));
                    }
                }
            }
        }
        rows
    }

    pub(super) fn choose_rtx(&mut self, ctx: &egui::Context, choice: Choice) {
        let (rife, card) = (self.uses_rife(), rtx::card());
        let c = &mut self.settings;
        let mut needs_files = false;
        match choice {
            Choice::Level(level) => {
                c.rtx_upscaling = level;
                needs_files = card.is_rtx() && !matches!(level, Level::Off | Level::Driver);
            }
            Choice::Tuning if !card.is_rtx() => {
                c.rtx_tuning = if c.rtx_tuning == Tuning::Camera { Tuning::Standard } else { Tuning::Camera };
            }
            Choice::Tuning => {
                let all = TUNINGS.iter().map(|t| t.0).filter(|t| card.cleans() || *t != Tuning::Camera);
                let now = if card.cleans() { c.rtx_tuning } else { without_camera(c.rtx_tuning) };
                c.rtx_tuning = next(all, now);
            }
            Choice::Cleaning => c.rtx_cleaning = next(CLEANINGS.iter().map(|t| t.0), c.rtx_cleaning),
            Choice::Frames(n) => {
                c.rtx_frames = n;
                needs_files = n > 1 && !rife;
            }
            Choice::Model => c.rtx_model = next(0..3, c.rtx_model),
            Choice::RifeFrames(n) => (c.amd_frames, c.rtx_frames) = (false, n),
            Choice::Method if !card.is_rtx() => {
                // Another try if it didn't start before.
                c.amd_frames = std::mem::take(&mut self.amd_failed) || !c.amd_frames;
                self.amd_since = None;
            }
            Choice::Method => {
                c.rtx_rife ^= true;
                needs_files = c.rtx_frames > 1 && !c.rtx_rife;
            }
            Choice::Hdr => c.rtx_hdr ^= true,
            Choice::Rates => c.rtx_rates ^= true,
            Choice::License => ctx.open_url(egui::OpenUrl::new_tab(rtx::LICENSE)),
            Choice::Fetch => {
                let ctx = ctx.clone();
                rtx::fetch(move || ctx.request_repaint());
            }
            Choice::Retry => {
                rtx::retry();
                // Else mpv keeps the filter that it has given up on.
                self.rtx.clear();
            }
        }
        if matches!(choice, Choice::Level(_) | Choice::Frames(_) | Choice::Method) {
            rtx::retry();
        }
        if needs_files && !rtx::ready() {
            self.open_menu(Menu::RtxFiles);
        }
    }

    /// The original and the new frame rate, in the corner of the picture.
    pub(super) fn draw_rates(&self, c: &mut Canvas, s: &State, size: Vec2, k: f32) {
        if !s.started {
            return;
        }
        let status = rtx::status();
        let fps: f64 = s.fps.parse().unwrap_or(0.0);
        let amd = self.uses_amd();
        let steps = if amd { self.settings.rtx_frames.min(2) } else { self.settings.rtx_frames };
        let failed = steps > 1 && !amd && (status.failed(Part::Frames).is_some() || !self.frames_ready());
        let on = steps > 1 && self.makes_frames() && !failed;
        let wanted = fps * steps as f64 * s.speed;
        let rate = match amd {
            true => s.filtered_fps.parse::<f64>().ok().map(|rate| rate * s.speed),
            false => status.rate.map(f64::from),
        };
        let measured = rate.filter(|_| !s.paused);
        let new = match measured {
            _ if steps > 1 && !self.frames_ready() => "Needs a download".into(),
            _ if failed => "Not available".into(),
            _ if !on => "Off".into(),
            Some(rate) => format!("{rate:.1} fps"),
            None => "…".into(),
        };
        let original = if fps > 0.0 { rate_text(fps) } else { "Unknown".into() };
        let mut note = vec![];
        if on {
            note.push(match () {
                () if amd => format!("{steps}× AMD"),
                () if self.uses_rife() => format!("{steps}× RIFE"),
                () => format!("{steps}×"),
            });
            if status.work > 0.0 && !amd {
                note.push(format!("{:.1} ms per frame", status.work));
            }
        }
        if let Some(screen) = s.display_fps.parse::<f64>().ok().filter(|v| *v > 0.0) {
            note.push(format!("{screen:.0} Hz screen"));
        }
        // A tenth less is more than what measuring gets wrong.
        let slow = on && measured.is_some_and(|rate| rate < wanted * 0.9);
        let note = if slow { "Too much for the graphics card".into() } else { note.join("  ·  ") };

        let area = rect(size.x - 28.0 * k - 270.0 * k, 28.0 * k, 270.0 * k, if note.is_empty() { 64.0 } else { 92.0 } * k);
        c.rect(area, 12.0 * k, theme::panel_hex(), 0.82);
        let line = |c: &mut Canvas, y: f32, label: &str, value: &str, colour: u32| {
            let y = area.min.y + y * k;
            c.text(pos2(area.min.x + 16.0 * k, y), Align::Left, 14.0 * k, false, WHITE, 0.65, label);
            c.text(pos2(area.max.x - 16.0 * k, y), Align::Right, 16.0 * k, true, colour, 1.0, value);
        };
        line(c, 20.0, "Original", &original, WHITE);
        line(c, 44.0, "Generated", &new, if on { theme::accent_hex() } else { WHITE });
        let at = pos2(area.min.x + 16.0 * k, area.min.y + 72.0 * k);
        c.text(at, Align::Left, 12.0 * k, false, WHITE, if slow { 0.95 } else { 0.55 }, &note);
    }

    /// For the technical details.
    pub(super) fn rtx_text(&self, s: &State) -> String {
        let (p, v) = (&s.picture, &s.video);
        if !self.enhances() {
            return "Off".into();
        }
        let mut parts = vec![];
        if !self.shader.is_empty() {
            parts.push(self.shader.trim_end_matches(".glsl").replace('_', " "));
        }
        if self.makes_hdr {
            parts.push("HDR".into());
        }
        if self.rtx.contains("amf_frc") {
            parts.push("2× frames by AMD".into());
        }
        if p.w != v.w {
            parts.push(format!("{}×{}", p.w, p.h));
        }
        if self.settings.rtx_frames > 1 && self.rtx.contains("vapoursynth") {
            parts.push(format!("{}× frames", self.settings.rtx_frames));
        }
        if p.gamma != v.gamma {
            parts.push("HDR".into());
        }
        if parts.is_empty() && !self.rtx.contains("vapoursynth") {
            return "Not available".into();
        }
        if parts.is_empty() { "On".into() } else { parts.join("  ") }
    }
}

/// mpv's filter that has the driver scale the video up to `size` and turn it into HDR.
fn rtx_filter(video: &VideoParams, size: Vec2, upscale: bool, hdr: bool) -> String {
    // HDR and Dolby Vision keep their own colours, which the driver would change.
    if video.w <= 0 || video.h <= 0 || is_hdr(video) {
        return String::new();
    }
    let fit = (size.x / video.w as f32).min(size.y / video.h as f32);
    // In steps, so small changes of the window don't matter.
    let scale = (fit * 10.0 - 0.1).ceil().min(40.0) / 10.0;
    let mut options = vec![];
    if upscale && scale > 1.0 {
        options.push(format!("scale={scale}:scaling-mode=nvidia"));
    }
    if hdr {
        options.push("nvidia-true-hdr=yes".into());
    }
    if options.is_empty() { String::new() } else { format!("d3d11vpp={}", options.join(":")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(w: i64, h: i64, gamma: &str) -> VideoParams {
        VideoParams { w, h, gamma: Some(gamma.into()), ..Default::default() }
    }

    #[test]
    fn rtx_only_touches_video_it_can_improve() {
        let (full_hd, screen) = (video(1920, 1080, "bt.1886"), vec2(3840.0, 2160.0));
        assert_eq!(rtx_filter(&full_hd, screen, true, false), "d3d11vpp=scale=2:scaling-mode=nvidia");
        assert_eq!(
            rtx_filter(&full_hd, vec2(2560.0, 1440.0), true, true),
            "d3d11vpp=scale=1.4:scaling-mode=nvidia:nvidia-true-hdr=yes"
        );
        assert_eq!(rtx_filter(&full_hd, vec2(1920.0, 1080.0), true, false), "");
        assert_eq!(rtx_filter(&full_hd, vec2(1280.0, 720.0), true, true), "d3d11vpp=nvidia-true-hdr=yes");
        assert_eq!(rtx_filter(&video(1920, 1080, "pq"), screen, true, true), "");
    }

    #[test]
    fn filters_follow_the_choice_and_what_is_possible() {
        let screen = vec2(3840.0, 2160.0);
        let all = Able { levels: true, frames: true, hdr: true, cleans: true, rife: false, amd: false, rtx: true };
        let none = Able { levels: false, frames: false, hdr: false, ..all };
        let full_hd = video(1920, 1080, "bt.1886");
        let mut c = Settings { rtx_upscaling: Level::High, rtx_frames: 4, rtx_hdr: true, ..Default::default() };
        let of = |c: &Settings, v: &VideoParams, able| filters(c, v, screen, able);
        assert_eq!(
            of(&c, &full_hd, all),
            "vapoursynth=file=rtx:buffered-frames=1:concurrent-frames=6:user-data=3.3840.2160.4.1.0,\
             d3d11vpp=nvidia-true-hdr=yes"
        );
        // Without NVIDIA's files, the driver does what it can.
        assert_eq!(of(&c, &full_hd, none), "d3d11vpp=scale=2:scaling-mode=nvidia");
        // HDR is only given more frames.
        assert!(of(&c, &video(1920, 1080, "pq"), all).ends_with("user-data=-1.1920.1080.4.1.0"));
        assert_eq!(of(&c, &video(1919, 1080, "pq"), all), "");
        // Nothing to enlarge.
        let uhd = video(3840, 2160, "bt.1886");
        (c.rtx_frames, c.rtx_hdr) = (1, false);
        assert_eq!(of(&c, &uhd, all), "");
        c.rtx_cleaning = Cleaning::Denoise;
        assert!(of(&c, &uhd, all).ends_with("user-data=10.3840.2160.1.1.0"));
        // Older cards: no model for noisy video, and other frames.
        let old = Able { cleans: false, rife: true, ..all };
        (c.rtx_frames, c.rtx_tuning) = (2, Tuning::Camera);
        assert!(of(&c, &full_hd, all).ends_with("user-data=23.3840.2160.2.1.0"));
        assert!(of(&c, &full_hd, old).ends_with("user-data=3.3840.2160.2.1.1"));
    }

    #[test]
    fn other_cards_have_shaders_and_frames_but_nothing_from_nvidia() {
        let (full_hd, screen) = (video(1920, 1080, "bt.1886"), vec2(3840.0, 2160.0));
        let open = Able { levels: false, frames: true, hdr: true, cleans: true, rife: true, amd: false, rtx: false };
        let mut c = Settings { rtx_upscaling: Level::High, rtx_hdr: true, ..Default::default() };
        assert_eq!(filters(&c, &full_hd, screen, open), "");
        assert_eq!(shader(&c, &full_hd, screen), "ArtCNN_C4F32.glsl");
        assert_eq!(shader(&c, &full_hd, vec2(1920.0, 1080.0)), "");
        assert_eq!(shader(&c, &video(1920, 1080, "pq"), screen), "");
        assert_eq!(shader(&c, &full_hd, vec2(2400.0, 1350.0)), "FSR.glsl");
        c.rtx_tuning = Tuning::Camera;
        assert_eq!(shader(&c, &full_hd, screen), "ArtCNN_C4F32_DS.glsl");
        // Chosen on an NVIDIA card before.
        for (level, file) in [(Level::Driver, "ArtCNN_C4F16_DS.glsl"), (Level::Low, "FSR.glsl"), (Level::Off, "")] {
            c.rtx_upscaling = level;
            assert_eq!(shader(&c, &full_hd, screen), file);
        }
        c.rtx_frames = 4;
        assert!(filters(&c, &full_hd, screen, open).ends_with("user-data=-1.3840.2160.4.1.1"));
        assert_eq!(filters(&c, &full_hd, screen, Able { amd: true, ..open }), "format=d3d11,amf_frc");
        for file in ["FSR", "ArtCNN_C4F16", "ArtCNN_C4F16_DS", "ArtCNN_C4F32", "ArtCNN_C4F32_DS"] {
            assert!(std::path::Path::new("assets/shaders").join(file).with_extension("glsl").exists());
        }
    }

    #[test]
    fn choices_go_round() {
        assert_eq!(next(0..3, 0), 1);
        assert_eq!(next(0..3, 2), 0);
        assert_eq!(rate_text(23.976024), "23.98 fps");
        assert_eq!(rate_text(60.0), "60 fps");
    }
}
