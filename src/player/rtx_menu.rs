//! The player's side of the NVIDIA RTX features and of what other cards have in their place:
//! the menu, mpv's filters, and the display of frame rates.

use super::*;
use crate::start;
use crate::rtx::{self, Card, Fetching, Plan};

const MODELS: [&str; 3] = ["Fast", "Balanced", "Best"];

/// How many frames there can be for each one of the video.
const FRAMES: [u32; 4] = [1, 2, 4, 6];

#[derive(Clone, Copy)]
pub(super) enum Choice {
    Frames(u32),
    Model,
    Method,
    Hdr,
    Rates,
    License,
    Fetch,
    Retry,
}

fn next<T: Copy + PartialEq>(all: impl Iterator<Item = T> + Clone, now: T) -> T {
    all.clone().skip_while(|v| *v != now).nth(1).or(all.clone().next()).unwrap_or(now)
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
    frames: bool,
    hdr: bool,
    /// RIFE makes the frames.
    rife: bool,
    /// NVIDIA's libraries and driver can do something.
    rtx: bool,
}

/// The menu's name.
pub(super) fn title() -> &'static str {
    if rtx::card().is_rtx() { "NVIDIA RTX" } else { "Enhance video" }
}

/// mpv's filters for what was chosen.
fn filters(chosen: &Settings, video: &VideoParams, able: Able) -> String {
    if video.w <= 0 || video.h <= 0 {
        return String::new();
    }
    let mut all = vec![];
    // Video with an odd size can't have half as much colour.
    let whole = video.w % 2 == 0 && video.h % 2 == 0;
    if able.frames && whole && chosen.rtx_frames > 1 {
        all.push(Plan { frames: chosen.rtx_frames, model: chosen.rtx_model.min(2), rife: able.rife }.filter());
    }
    // HDR and Dolby Vision keep their own colours, which the driver would change.
    if able.rtx && able.hdr && chosen.rtx_hdr && !is_hdr(video) {
        all.push("d3d11vpp=nvidia-true-hdr=yes".into());
    }
    all.join(",")
}

impl Player {
    fn able(&self, status: &rtx::Status) -> Able {
        Able {
            frames: self.frames_ready() && status.failed().is_none(),
            hdr: self.hdr_screen(),
            rife: self.uses_rife(),
            rtx: rtx::card().is_rtx(),
        }
    }

    /// Whether something changes the picture right now.
    pub(super) fn enhances(&self) -> bool {
        !self.rtx.is_empty() || self.makes_hdr
    }

    /// Whether frames are being made.
    fn makes_frames(&self) -> bool {
        self.rtx.contains("vapoursynth")
    }

    /// Whether RIFE makes the frames, because it was chosen or because NVIDIA can't.
    fn uses_rife(&self) -> bool {
        self.settings.rtx_rife || rtx::card().needs_rife()
    }

    /// RIFE comes with the app.
    fn frames_ready(&self) -> bool {
        self.uses_rife() || rtx::ready()
    }

    /// HDR on cards that aren't RTX.
    fn open_hdr(&mut self, s: &State) {
        let hdr = self.settings.rtx_hdr && self.hdr_screen() && !is_hdr(&s.video);
        if hdr != self.makes_hdr {
            // The method by the ITU that is meant for this direction, too.
            self.mpv.set("tone-mapping", if hdr { "bt.2446a" } else { "auto" });
            self.mpv.set("inverse-tone-mapping", if hdr { "yes" } else { "no" });
            self.makes_hdr = hdr;
        }
    }

    /// Keeps the filters in line with the video and what was chosen.
    pub(super) fn enhance(&mut self, s: &State) {
        // Once mpv had the time to let go of them.
        if self.rtx_holds && !self.rtx.contains("vapoursynth") && self.rtx_since.elapsed() > Duration::from_secs(2) {
            self.rtx_holds = false;
            rtx::release();
        }
        let c = &self.settings;
        let wanted = c.rtx_frames > 1 || c.rtx_hdr;
        if !(wanted || self.enhances()) || !cfg!(windows) || !s.started || rtx::card() == Card::Looking {
            return;
        }
        if !rtx::card().is_rtx() {
            self.open_hdr(s);
        }
        let filter = filters(&self.settings, &s.video, self.able(&rtx::status()));
        if filter != self.rtx {
            let (v, p) = (&s.video, &s.picture);
            start::note(&format!(
                "{:?}, video {}×{} decoded by {}, shown {}×{}, filter: {filter}",
                rtx::card(),
                v.w,
                v.h,
                if s.hwdec.is_empty() { "the processor" } else { &s.hwdec },
                p.w,
                p.h
            ));
            start::frames(self.settings.rtx_frames > 1 && filter.contains("vapoursynth"));
            self.mpv.command(&["vf", "set", &filter]);
            self.rtx_holds |= filter.contains("vapoursynth");
            self.rtx = filter;
            self.rtx_since = Instant::now();
        }
    }

    /// Whether the driver had its time to make HDR and changed nothing.
    fn driver_failed(&self, s: &State) -> bool {
        let same = s.picture.gamma == s.video.gamma;
        self.rtx_since.elapsed() > Duration::from_secs(1) && self.rtx.contains("true-hdr") && same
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
            Menu::RtxFrames => {
                rows.push(back());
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
                    row(label, detail, c.rtx_frames == *n, rtx(Choice::Frames(*n)))
                }));
                let model = MODELS[c.rtx_model.min(2) as usize].into();
                rows.push(row("Quality", model, false, rtx(Choice::Model)));
                let (method, action) = match rtx::card().needs_rife() {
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
                let on = c.rtx_frames > 1;
                let text = match () {
                    () if !on => "Off".into(),
                    () if !self.frames_ready() => "Needs a download".into(),
                    () if status.failed().is_some() => "Not available".into(),
                    () if fps > 0.0 => format!("{}×, {}", c.rtx_frames, rate_text(fps * c.rtx_frames as f64)),
                    () => format!("{}×", c.rtx_frames),
                };
                rows.push(row("Frame generation", text, on, MenuAction::Open(Menu::RtxFrames)));
                let text = match () {
                    () if !c.rtx_hdr => "Off",
                    () if is_hdr(&s.video) => "HDR already",
                    () if !self.hdr_screen() => "HDR is off in Windows",
                    () if is_rtx && self.driver_failed(s) => "Not available",
                    () => "On",
                };
                let label = if is_rtx { "RTX HDR" } else { "Normal video to HDR" };
                rows.push(row(label, text.into(), c.rtx_hdr, rtx(Choice::Hdr)));
                let text = if c.rtx_rates { "On" } else { "Off" };
                rows.push(row("Show frame rates", text.into(), c.rtx_rates, rtx(Choice::Rates)));
                if let Some(e) = status.failed() {
                    rows.push(row(e, "Try again".into(), false, rtx(Choice::Retry)));
                }
                match rtx::fetching() {
                    _ if rtx::ready() || rtx::card().needs_rife() => {}
                    Fetching::Yes(part) => {
                        let text = format!("{:.0}%", part * 100.0);
                        rows.push(row("Downloading from NVIDIA…", text, false, MenuAction::Open(Menu::RtxFiles)));
                    }
                    _ => {
                        let size = format!("{} MB", rtx::download_size() / 1_000_000);
                        rows.push(row("Get NVIDIA's frame generation", size, false, MenuAction::Open(Menu::RtxFiles)));
                    }
                }
            }
        }
        rows
    }

    pub(super) fn choose_rtx(&mut self, ctx: &egui::Context, choice: Choice) {
        let rife = self.uses_rife();
        let c = &mut self.settings;
        let mut needs_files = false;
        match choice {
            Choice::Frames(n) => {
                c.rtx_frames = n;
                needs_files = n > 1 && !rife;
            }
            Choice::Model => c.rtx_model = next(0..3, c.rtx_model),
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
        if matches!(choice, Choice::Frames(_) | Choice::Method) {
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
        let steps = self.settings.rtx_frames;
        let failed = steps > 1 && (status.failed().is_some() || !self.frames_ready());
        let on = steps > 1 && self.makes_frames() && !failed;
        let wanted = fps * steps as f64 * s.speed;
        let measured = status.rate.map(f64::from).filter(|_| !s.paused);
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
                () if self.uses_rife() => format!("{steps}× RIFE"),
                () => format!("{steps}×"),
            });
            if status.work > 0.0 {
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
        if self.makes_hdr {
            parts.push("HDR".into());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn video(w: i64, h: i64, gamma: &str) -> VideoParams {
        VideoParams { w, h, gamma: Some(gamma.into()), ..Default::default() }
    }

    #[test]
    fn filters_follow_the_choice_and_what_is_possible() {
        let all = Able { frames: true, hdr: true, rife: false, rtx: true };
        let full_hd = video(1920, 1080, "bt.1886");
        let mut c = Settings { rtx_frames: 4, rtx_hdr: true, ..Default::default() };
        assert_eq!(
            filters(&c, &full_hd, all),
            "vapoursynth=file=rtx:buffered-frames=1:concurrent-frames=6:user-data=4.1.0,d3d11vpp=nvidia-true-hdr=yes"
        );
        // Without NVIDIA's files, and without HDR in Windows.
        assert_eq!(filters(&c, &full_hd, Able { frames: false, ..all }), "d3d11vpp=nvidia-true-hdr=yes");
        assert_eq!(filters(&c, &full_hd, Able { frames: false, hdr: false, ..all }), "");
        // HDR is only given more frames.
        assert!(filters(&c, &video(1920, 1080, "pq"), all).ends_with("user-data=4.1.0"));
        assert_eq!(filters(&c, &video(1919, 1080, "pq"), all), "");
        // Older cards, and those of other makers, for which mpv makes HDR.
        assert!(filters(&c, &full_hd, Able { rife: true, ..all }).contains("user-data=4.1.1,"));
        assert!(filters(&c, &full_hd, Able { rife: true, rtx: false, ..all }).ends_with("user-data=4.1.1"));
        (c.rtx_frames, c.rtx_hdr) = (1, false);
        assert_eq!(filters(&c, &full_hd, all), "");
    }

    #[test]
    fn choices_go_round() {
        assert_eq!(next(0..3, 0), 1);
        assert_eq!(next(0..3, 2), 0);
        assert_eq!(rate_text(23.976024), "23.98 fps");
        assert_eq!(rate_text(60.0), "60 fps");
    }
}
