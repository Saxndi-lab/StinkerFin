//! A playback session: picks the stream, drives mpv, draws the controls, and
//! keeps the server's watch progress up to date.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use egui::{Color32, CursorIcon, Key, PointerButton, Pos2, Rect, Vec2, ViewportCommand, pos2, vec2};
use egui_phosphor::regular as icon;
use serde_json::{Value, json};

use crate::api::{
    Client, Item, MediaSource, MediaStream, PlaybackRequest, Segment, SubtitleChoice, TrackChoice, Trickplay, secs_to_ticks,
    ticks_to_secs,
};
use crate::ass::{Align, Canvas, WHITE, ellipsize, rect};
use crate::cast::{self, Device};
use crate::config::Settings;
use crate::discord::Presence;
use crate::mpv::{Ended, Mpv, State, Track, exe_dir};
use crate::syncplay::{Playback, Wish};
use crate::tasks::Load;
use crate::ui::theme;

const PANEL: u32 = 0x14161D;
const HIDE_AFTER: f64 = 2.8;
const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];
const QUALITIES: [(i64, &str); 7] = [
    (0, "Original"),
    (80_000_000, "80 Mbit/s"),
    (40_000_000, "40 Mbit/s"),
    (20_000_000, "20 Mbit/s"),
    (10_000_000, "10 Mbit/s"),
    (4_000_000, "4 Mbit/s"),
    (2_000_000, "2 Mbit/s"),
];
/// Generous, because a server may need a while to start converting a file.
const START_LIMIT: Duration = Duration::from_secs(45);
const UNLIMITED: i64 = 1_000_000_000;

/// Everything needed to start one item.
struct Prepared {
    queue: Vec<Item>,
    item: Item,
    source: MediaSource,
    session: String,
    url: String,
    transcoding: bool,
    start: f64,
    segments: Vec<Segment>,
}

struct Current {
    item: Item,
    source: MediaSource,
    session: String,
    transcoding: bool,
    start: f64,
    segments: Vec<Segment>,
    /// `State::loaded` that external subtitles were added for.
    subs_added_for: u64,
    trickplay: Option<(u32, Trickplay)>,
    reported_start: bool,
    opened: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum Menu {
    Audio,
    Subtitles,
    Speed,
    Quality,
    Devices,
}

pub enum Outcome {
    Continue,
    Close,
    /// Go on playing on this device instead.
    Cast(Device),
    Failed(String),
}

/// What the player shows of a SyncPlay group.
#[derive(Clone, Copy)]
pub struct Together {
    pub has_next: bool,
    pub note: Option<&'static str>,
}

pub struct Player {
    mpv: Mpv,
    client: Arc<Client>,
    reporter: Reporter,
    settings: Settings,
    pub volume: f64,
    muted: bool,
    queue: Vec<Item>,
    choice: TrackChoice,
    preparing: Load<Prepared>,
    current: Option<Current>,
    tried_transcoding: bool,
    last_report: Instant,
    last_paused: bool,
    wants_close: bool,
    devices: Load<Vec<Device>>,
    cast_to: Option<Device>,
    /// In a group, playing, pausing and jumping are up to the group.
    group: Option<Together>,
    wishes: Vec<Wish>,
    message: Option<(String, Instant)>,

    // Controls
    menu: Option<Menu>,
    menu_scroll: usize,
    show_stats: bool,
    last_activity: f64,
    last_pointer: Option<Pos2>,
    dragging_seek: Option<f64>,
    dragging_volume: bool,
    fullscreen: bool,
    entered_fullscreen: bool,
    pending_seek: Option<(f64, Instant)>,
    drawn: String,
    drawn_size: Vec2,
    sheets: HashMap<u32, Load<image::RgbaImage>>,
    /// Pixel buffers mpv may still be reading.
    thumbs: VecDeque<Arc<Vec<u8>>>,
    shown_thumb: Option<(u32, i32, i32)>,
    subtitles_raised: bool,
}

// ------------------------------------------------------------------ reporting

/// Sends playback reports in order from its own thread.
struct Reporter {
    tx: Sender<(&'static str, Value)>,
    thread: std::thread::JoinHandle<()>,
}

/// The reports still on their way when a session ends.
pub struct Reported(std::thread::JoinHandle<()>);

impl Reported {
    pub fn wait(self, limit: Duration) {
        let deadline = Instant::now() + limit;
        while !self.0.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Reporter {
    fn new(client: Arc<Client>) -> Self {
        let (tx, rx) = channel::<(&'static str, Value)>();
        let thread = std::thread::spawn(move || {
            while let Ok((event, body)) = rx.recv() {
                if let Err(e) = client.report(event, &body) {
                    eprintln!("playback report{event}: {e}");
                }
            }
        });
        Self { tx, thread }
    }

    fn send(&self, event: &'static str, body: Value) {
        let _ = self.tx.send((event, body));
    }

    /// Lets the thread end once everything queued is sent.
    fn finish(self) -> Reported {
        Reported(self.thread)
    }
}

// ------------------------------------------------------------------- choosing

struct OpenRequest {
    item: Item,
    queue: Option<Vec<Item>>,
    start: Option<f64>,
    max_bitrate: i64,
    force_transcode: bool,
    source: Option<String>,
    audio: Option<i64>,
    subtitle: Option<i64>,
    /// Used for whichever of `audio` and `subtitle` is not set.
    choice: TrackChoice,
}

fn prepare(client: &Client, mut req: OpenRequest) -> Result<Prepared, String> {
    // Lists carry partial items. Playback needs trickplay data and fresh progress.
    let item = client.item(&req.item.id)?;
    let start = req.start.unwrap_or_else(|| item.resume_secs());
    if !req.choice.is_empty() {
        let wanted = req.source.as_ref();
        if let Some(s) = item.media_sources.iter().find(|s| wanted.is_none() || s.id.as_ref() == wanted) {
            req.audio = req.audio.or_else(|| req.choice.audio_index(&s.media_streams));
            req.subtitle = req.subtitle.or_else(|| req.choice.subtitle_index(&s.media_streams));
            // The numbers belong to this version of the film.
            req.source = s.id.clone();
        }
    }
    let info = client.playback_info(
        &item.id,
        &PlaybackRequest {
            start_ticks: secs_to_ticks(start),
            max_bitrate: if req.max_bitrate > 0 { req.max_bitrate } else { UNLIMITED },
            force_transcode: req.force_transcode,
            media_source: req.source,
            audio_index: req.audio,
            subtitle_index: req.subtitle,
        },
    )?;
    if let Some(code) = info.error_code {
        return Err(match code.as_str() {
            "NotAllowed" => "You're not allowed to play this".into(),
            "RateLimitExceeded" => "Too many streams are playing right now".into(),
            _ => "The server has no version of this that can be played".into(),
        });
    }
    let mut source = info.media_sources.into_iter().next().ok_or("The server has no file for this item")?;
    // Servers don't always echo an explicit choice.
    source.default_audio_stream_index = req.audio.or(source.default_audio_stream_index);
    source.default_subtitle_stream_index = req.subtitle.or(source.default_subtitle_stream_index);
    let session = info.play_session_id.unwrap_or_default();
    let direct = !req.force_transcode && (source.supports_direct_play || source.supports_direct_stream);
    let (url, transcoding) = match (&source.transcoding_url, direct) {
        (_, true) => (client.direct_url(&item, &source, &session), false),
        (Some(url), false) => (client.absolute(url), true),
        (None, false) => return Err("The server can't stream this item".into()),
    };
    let queue = req.queue.unwrap_or_else(|| client.queue_from(&item));
    let segments = client.segments(&item.id);
    Ok(Prepared { queue, item, source, session, url, transcoding, start, segments })
}

fn mpv_options(settings: &Settings) -> Vec<(&'static str, String)> {
    let on = |b: bool| if b { "yes" } else { "no" }.to_owned();
    let mut o: Vec<(&'static str, String)> = vec![
        ("config", "no".into()),
        ("terminal", "no".into()),
        ("idle", "yes".into()),
        ("force-window", "yes".into()),
        ("osc", "no".into()),
        ("load-scripts", "no".into()),
        ("ytdl", "no".into()),
        ("input-default-bindings", "no".into()),
        ("input-builtin-bindings", "no".into()),
        ("input-vo-keyboard", "no".into()),
        ("input-cursor", "no".into()),
        ("cursor-autohide", "no".into()),
        ("osd-level", "0".into()),
        ("osd-bar", "no".into()),
        ("background-color", "#000000".into()),
        ("vo", "gpu-next,gpu".into()),
        ("hwdec", if settings.hardware_decoding { "auto-safe" } else { "no" }.into()),
        // Passes HDR10 and Dolby Vision metadata on when Windows HDR is enabled;
        // otherwise mpv tone-maps to SDR.
        ("target-colorspace-hint", if settings.hdr_output { "auto" } else { "no" }.into()),
        ("audio-client-name", crate::APP_NAME.into()),
        ("audio-exclusive", on(settings.audio_exclusive)),
        ("volume-max", "100".into()),
        ("sub-auto", "no".into()),
        ("audio-file-auto", "no".into()),
        ("sub-font", "Inter".into()),
        ("sub-scale", settings.subtitle_scale.to_string()),
        ("cache", "yes".into()),
        ("demuxer-max-bytes", "300MiB".into()),
        ("demuxer-max-back-bytes", "100MiB".into()),
        ("demuxer-readahead-secs", "60".into()),
        ("network-timeout", "30".into()),
        ("tls-verify", "yes".into()),
        ("stream-lavf-o", "reconnect=1,reconnect_streamed=1,reconnect_delay_max=5".into()),
    ];
    if settings.audio_passthrough {
        o.push(("audio-spdif", "ac3,eac3,dts-hd,truehd".into()));
    }
    if let Some(dir) = exe_dir().map(|d| d.join("fonts")).filter(|d| d.is_dir()) {
        let dir = dir.to_string_lossy().into_owned();
        o.push(("osd-fonts-dir", dir.clone()));
        o.push(("sub-fonts-dir", dir));
    }
    if let Some(path) = std::env::var_os("TIDEFIN_MPV_LOG") {
        o.push(("log-file", path.to_string_lossy().into_owned()));
    }
    // For troubleshooting, such as TIDEFIN_MPV_OPTIONS="vo=gpu;hwdec=no".
    if let Ok(extra) = std::env::var("TIDEFIN_MPV_OPTIONS") {
        for (name, value) in extra.split(';').filter_map(|kv| kv.split_once('=')) {
            o.push((String::leak(name.trim().to_owned()), value.trim().to_owned()));
        }
    }
    o
}

// ------------------------------------------------------------------- lifetime

impl Player {
    pub fn open(
        ctx: &egui::Context,
        window: i64,
        client: Arc<Client>,
        settings: Settings,
        item: Item,
        start: Option<f64>,
        choice: TrackChoice,
    ) -> Result<Self, String> {
        let mpv = Mpv::new(window, &mpv_options(&settings), ctx)?;
        // Added as one list entry, because the header itself contains commas.
        let auth = format!("Authorization: {}", client.auth_header());
        mpv.command(&["change-list", "http-header-fields", "append", &auth]);
        let volume = settings.volume.clamp(0.0, 100.0);
        mpv.set("volume", &volume.to_string());

        let mut player = Self {
            mpv,
            reporter: Reporter::new(client.clone()),
            client,
            settings,
            volume,
            muted: false,
            queue: vec![],
            choice,
            preparing: Load::default(),
            current: None,
            tried_transcoding: false,
            last_report: Instant::now(),
            last_paused: false,
            wants_close: false,
            devices: Load::default(),
            cast_to: None,
            group: None,
            wishes: vec![],
            message: None,
            menu: None,
            menu_scroll: 0,
            show_stats: false,
            last_activity: ctx.input(|i| i.time),
            last_pointer: None,
            dragging_seek: None,
            dragging_volume: false,
            fullscreen: ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)),
            entered_fullscreen: false,
            pending_seek: None,
            drawn: String::new(),
            drawn_size: Vec2::ZERO,
            sheets: HashMap::new(),
            thumbs: VecDeque::new(),
            shown_thumb: None,
            subtitles_raised: false,
        };
        player.request(ctx, OpenRequest {
            item,
            queue: None,
            start,
            max_bitrate: player.settings.max_bitrate,
            force_transcode: false,
            source: None,
            audio: None,
            subtitle: None,
            choice: player.choice.clone(),
        });
        Ok(player)
    }

    fn request(&mut self, ctx: &egui::Context, req: OpenRequest) {
        let client = self.client.clone();
        self.preparing = Load::start(ctx, move || prepare(&client, req));
    }

    fn begin(&mut self, p: Prepared) {
        let source_id = p.source.id.clone().unwrap_or_else(|| p.item.id.clone());
        // The smallest thumbnails that still look sharp.
        let trickplay = p.item.trickplay.get(&source_id).and_then(|by_width| {
            let mut sizes: Vec<_> =
                by_width.values().filter(|t| t.interval > 0 && t.tile_width > 0 && t.tile_height > 0).collect();
            sizes.sort_by_key(|t| t.width);
            sizes.iter().find(|t| t.width >= 300).or(sizes.last()).map(|t| (t.width, (*t).clone()))
        });

        let (aid, sid) = if p.transcoding { ("auto".into(), "no".into()) } else { default_tracks(&p.source) };
        self.set_paused(self.group.is_some());
        let loaded_before = self.mpv.state().loaded;
        self.mpv.load(&p.url, &[("start", &format!("{:.3}", p.start)), ("aid", &aid), ("sid", &sid)]);

        self.queue = p.queue;
        self.sheets.clear();
        self.pending_seek = None;
        self.menu = None;
        self.current = Some(Current {
            subs_added_for: loaded_before,
            item: p.item,
            source: p.source,
            session: p.session,
            transcoding: p.transcoding,
            start: p.start,
            segments: p.segments,
            trickplay,
            reported_start: false,
            opened: Instant::now(),
        });
    }

    /// What to show on Discord, or `None` before the first frame.
    pub fn presence(&self) -> Option<Presence> {
        let cur = self.current.as_ref().filter(|c| c.reported_start)?;
        let s = self.mpv.state();
        let span = if s.paused {
            None
        } else {
            Presence::span_at(self.position(s.time), s.duration, s.speed)
        };
        Some(Presence {
            title: cur.item.card_title().to_owned(),
            subtitle: cur.item.card_subtitle(),
            music: cur.item.kind == "Audio",
            span,
        })
    }

    /// The streaming limit in use, which the quality menu may have changed.
    pub fn max_bitrate(&self) -> i64 {
        self.settings.max_bitrate
    }

    /// What another device needs to go on from here: the item, position and tracks.
    pub fn hand_over(&self) -> Option<(Item, f64, TrackChoice)> {
        let cur = self.current.as_ref()?;
        let s = self.mpv.state();
        let (audio, subtitle) = selected_streams(&cur.source, cur.transcoding, &s.tracks);
        let stream = |index: Option<i64>| cur.source.media_streams.iter().find(|m| Some(m.index) == index).cloned();
        let choice = TrackChoice {
            audio: stream(audio),
            subtitle: match subtitle {
                Some(-1) => Some(SubtitleChoice::Off),
                _ => stream(subtitle).map(|m| SubtitleChoice::Track(Box::new(m))),
            },
        };
        let position = if s.started { self.position(s.time) } else { cur.start };
        Some((cur.item.clone(), position, choice))
    }

    /// Whether another item is on its way, so the old status can stay until then.
    pub fn is_switching(&self) -> bool {
        self.current.as_ref().is_none_or(|c| !c.reported_start)
    }

    /// Reports the end of the current item, if one is playing.
    fn finish_current(&mut self) {
        if let Some(cur) = self.current.take()
            && cur.reported_start
        {
            let s = self.mpv.state().clone();
            let position = if s.ended == Some(Ended::Finished) { s.duration.max(s.time) } else { s.time };
            self.reporter.send("/Stopped", report_body(&cur, position, &s, self.volume, self.muted));
        }
    }

    fn has_next(&self) -> bool {
        self.group.map_or(self.queue.len() > 1, |g| g.has_next)
    }

    fn play_next(&mut self, ctx: &egui::Context) -> bool {
        if self.group.is_some() {
            self.wishes.push(Wish::Next);
            return true;
        }
        if self.queue.len() < 2 {
            return false;
        }
        self.finish_current();
        self.queue.remove(0);
        self.tried_transcoding = false;
        let req = OpenRequest {
            item: self.queue[0].clone(),
            queue: Some(self.queue.clone()),
            start: Some(0.0),
            max_bitrate: self.settings.max_bitrate,
            force_transcode: false,
            source: None,
            audio: None,
            subtitle: None,
            choice: self.choice.clone(),
        };
        self.request(ctx, req);
        true
    }

    /// Plays something else instead, as the group does.
    pub fn open_other(&mut self, ctx: &egui::Context, id: String, start: f64, choice: TrackChoice) {
        self.finish_current();
        self.tried_transcoding = false;
        self.choice = choice.clone();
        let item = Item { id, ..Default::default() };
        let req = OpenRequest {
            queue: Some(vec![item.clone()]),
            item,
            start: Some(start),
            max_bitrate: self.settings.max_bitrate,
            force_transcode: false,
            source: None,
            audio: None,
            subtitle: None,
            choice,
        };
        self.request(ctx, req);
    }

    pub fn set_group(&mut self, group: Option<Together>) {
        if self.group.is_some() && group.is_none() {
            self.set_speed(1.0);
        }
        self.group = group;
    }

    pub fn take_wishes(&mut self) -> Vec<Wish> {
        std::mem::take(&mut self.wishes)
    }

    pub fn playback(&self) -> Playback {
        let s = self.mpv.state();
        Playback {
            ready: s.started && s.ended.is_none() && self.current.is_some() && !self.preparing.is_loading(),
            settled: !s.seeking && self.pending_seek.is_none_or(|(_, at)| at.elapsed() > Duration::from_millis(150)),
            position: s.time,
            paused: s.paused,
            buffering: s.buffering,
        }
    }

    pub fn set_paused(&self, on: bool) {
        self.mpv.set("pause", if on { "yes" } else { "no" });
    }

    pub fn set_speed(&self, speed: f64) {
        self.mpv.set("speed", &speed.to_string());
    }

    /// Shows a line over the video for a few seconds.
    pub fn say(&mut self, text: String) {
        self.message = Some((text, Instant::now()));
    }

    /// Opens the current item again, for example with another audio track while
    /// the server is transcoding.
    fn restart(&mut self, ctx: &egui::Context, transcode: bool, audio: Option<i64>, subtitle: Option<i64>) {
        let Some(cur) = &self.current else { return };
        let position = self.mpv.state().time;
        let (audio_now, subtitle_now) = selected_streams(&cur.source, cur.transcoding, &self.mpv.state().tracks);
        let req = OpenRequest {
            item: cur.item.clone(),
            queue: Some(self.queue.clone()),
            start: Some(if position > 0.0 { position } else { cur.item.resume_secs() }),
            max_bitrate: self.settings.max_bitrate,
            force_transcode: transcode,
            source: cur.source.id.clone(),
            audio: audio.or(audio_now),
            subtitle: subtitle.or(subtitle_now),
            choice: TrackChoice::default(),
        };
        self.finish_current();
        self.request(ctx, req);
    }

    /// Runs even while the window is minimised, so playback continues and progress
    /// keeps being saved.
    pub fn tick(&mut self, ctx: &egui::Context) -> Outcome {
        self.mpv.pass_input_through();
        if self.preparing.poll() {
            if let Some(p) = self.preparing.value.take() {
                self.begin(p);
            } else if let Some(e) = self.preparing.error.take() {
                return Outcome::Failed(e);
            }
        }
        if let Some(device) = self.cast_to.take() {
            return Outcome::Cast(device);
        }
        if self.wants_close {
            return Outcome::Close;
        }

        let s = self.mpv.state().clone();
        if let Some(cur) = &mut self.current {
            if s.loaded != cur.subs_added_for && s.ended.is_none() {
                cur.subs_added_for = s.loaded;
                if !cur.transcoding {
                    // mpv ignores the tracks given with a file if one was switched by hand
                    // in the file before and the two files differ in their tracks.
                    let (aid, sid) = default_tracks(&cur.source);
                    self.mpv.set("aid", &aid);
                    self.mpv.set("sid", &sid);
                }
                add_external_subtitles(&self.mpv, &self.client, cur);
            }
            if s.started && !cur.reported_start {
                cur.reported_start = true;
                self.last_paused = s.paused;
                self.last_report = Instant::now();
                self.reporter.send("", report_body(cur, s.time, &s, self.volume, self.muted));
            }
            if cur.reported_start
                && s.ended.is_none()
                && (self.last_report.elapsed() >= Duration::from_secs(10) || self.last_paused != s.paused)
            {
                self.last_paused = s.paused;
                self.last_report = Instant::now();
                self.reporter.send("/Progress", report_body(cur, s.time, &s, self.volume, self.muted));
            }
        }

        // A server that never sends a playable stream produces no error by itself.
        let stalled = !s.started && self.current.as_ref().is_some_and(|c| c.opened.elapsed() > START_LIMIT);
        let ended = match s.ended {
            None if stalled => Some(Ended::Failed("the server didn't send any video".into())),
            ended => ended,
        };
        match ended {
            Some(Ended::Finished) if self.current.is_some() && self.group.is_some() => {
                self.finish_current();
                self.wishes.push(Wish::Ended);
            }
            Some(Ended::Finished) if self.current.is_some() => {
                if !(self.settings.autoplay_next && self.play_next(ctx)) {
                    return Outcome::Close;
                }
            }
            Some(Ended::Failed(reason)) if self.current.is_some() => {
                // Ask the server to convert the file once before giving up.
                if self.tried_transcoding || self.current.as_ref().is_some_and(|c| c.transcoding) {
                    return Outcome::Failed(format!("Couldn't play this: {reason}"));
                }
                self.tried_transcoding = true;
                self.restart(ctx, true, None, None);
            }
            _ => {}
        }
        ctx.request_repaint_after(Duration::from_millis(500));
        Outcome::Continue
    }

    /// Ends the session and returns the final progress report, which is still being sent.
    pub fn close(mut self, ctx: &egui::Context) -> Reported {
        self.finish_current();
        if self.entered_fullscreen && self.fullscreen {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        self.reporter.finish()
    }
}

fn report_body(cur: &Current, position: f64, s: &State, volume: f64, muted: bool) -> Value {
    json!({
        "ItemId": cur.item.id,
        "MediaSourceId": cur.source.id,
        "PlaySessionId": cur.session,
        "LiveStreamId": cur.source.live_stream_id,
        "PositionTicks": secs_to_ticks(position),
        "IsPaused": s.paused,
        "IsMuted": muted,
        "VolumeLevel": volume.round() as i64,
        "CanSeek": true,
        "PlayMethod": if cur.transcoding { "Transcode" } else { "DirectPlay" },
    })
}

/// mpv's `aid` and `sid` for the tracks the server picked from the user's
/// language settings. mpv numbers tracks of each type from 1 in file order.
fn default_tracks(source: &MediaSource) -> (String, String) {
    let nth = |kind: &str, index: Option<i64>| {
        let index = index?;
        source
            .media_streams
            .iter()
            .filter(|m| m.kind == kind && !m.is_external)
            .position(|m| m.index == index)
            .map(|n| (n + 1).to_string())
    };
    (
        nth("Audio", source.default_audio_stream_index).unwrap_or_else(|| "auto".into()),
        nth("Subtitle", source.default_subtitle_stream_index).unwrap_or_else(|| "no".into()),
    )
}

/// The server's numbers for the tracks that are on now, which the user may have
/// changed since the start. The reverse of `default_tracks`.
fn selected_streams(source: &MediaSource, transcoding: bool, tracks: &[Track]) -> (Option<i64>, Option<i64>) {
    let (audio, subtitle) = (source.default_audio_stream_index, source.default_subtitle_stream_index);
    if tracks.is_empty() {
        return (audio, subtitle);
    }
    let embedded = |mpv_kind: &str, kind: &str| {
        let n = tracks.iter().filter(|t| t.kind == mpv_kind && !t.external).position(|t| t.selected)?;
        source.media_streams.iter().filter(|m| m.kind == kind && !m.is_external).nth(n).map(|m| m.index)
    };
    // A converted stream only carries the audio track that was asked for.
    let audio = if transcoding { audio } else { embedded("audio", "Audio").or(audio) };
    let subtitle = match tracks.iter().find(|t| t.kind == "sub" && t.selected) {
        Some(t) if t.external => external_subtitles(source, transcoding)
            .find(|(m, _)| Some(external_title(m)) == t.title.as_deref())
            .map(|(m, _)| m.index),
        Some(_) => embedded("sub", "Subtitle"),
        None if burned_in(source, transcoding) => subtitle,
        None => Some(-1),
    };
    (audio, subtitle)
}

/// Whether the server is drawing the chosen subtitles into the picture.
fn burned_in(source: &MediaSource, transcoding: bool) -> bool {
    transcoding
        && source.media_streams.iter().any(|m| {
            m.kind == "Subtitle"
                && Some(m.index) == source.default_subtitle_stream_index
                && m.delivery_method.as_deref() == Some("Encode")
        })
}

/// Subtitles that arrive as files of their own, with their addresses.
fn external_subtitles(source: &MediaSource, transcoding: bool) -> impl Iterator<Item = (&MediaStream, &str)> {
    source.media_streams.iter().filter(|m| m.kind == "Subtitle").filter_map(move |m| {
        // While transcoding, embedded text subtitles are delivered separately too.
        let wanted = m.is_external || (transcoding && m.delivery_method.as_deref() == Some("External"));
        Some((m, m.delivery_url.as_deref().filter(|_| wanted)?))
    })
}

fn external_title(m: &MediaStream) -> &str {
    m.display_title.as_deref().or(m.title.as_deref()).unwrap_or("External")
}

fn add_external_subtitles(mpv: &Mpv, client: &Client, cur: &Current) {
    for (m, url) in external_subtitles(&cur.source, cur.transcoding) {
        let flag = if Some(m.index) == cur.source.default_subtitle_stream_index { "select" } else { "auto" };
        let language = m.language.as_deref().unwrap_or("");
        mpv.command(&["sub-add", &client.absolute(url), flag, external_title(m), language]);
    }
}

// ------------------------------------------------------------------- controls

struct Pointer {
    pos: Option<Pos2>,
    pressed: bool,
    clicked: bool,
    double_clicked: bool,
    down: bool,
}

impl Pointer {
    fn over(&self, r: Rect) -> bool {
        self.pos.is_some_and(|p| r.contains(p))
    }
}

struct MenuRow {
    label: String,
    detail: String,
    selected: bool,
    action: MenuAction,
}

#[derive(Clone)]
enum MenuAction {
    Set(&'static str, String),
    ServerAudio(i64),
    ServerSubtitle(i64),
    Quality(i64),
    Device(Box<Device>),
}

pub fn format_time(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

pub fn format_bitrate(bits: i64) -> String {
    let mbit = bits as f64 / 1e6;
    if mbit < 9.95 { format!("{mbit:.1} Mbit/s") } else { format!("{mbit:.0} Mbit/s") }
}

impl Player {
    fn seek_to(&mut self, t: f64) {
        if self.group.is_some() {
            self.wishes.push(Wish::Seek(t.max(0.0)));
        } else {
            self.jump(t);
        }
    }

    pub fn jump(&mut self, t: f64) {
        let duration = self.mpv.state().duration;
        let t = t.clamp(0.0, (duration - 0.5).max(0.0));
        self.pending_seek = Some((t, Instant::now()));
        self.mpv.command(&["seek", &format!("{t:.3}"), "absolute"]);
    }

    fn skip(&mut self, delta: f64) {
        // Repeated presses add up even before mpv has caught up.
        let from = self.position(self.mpv.state().time);
        self.seek_to(from + delta);
    }

    /// The position to show: the seek target until mpv has reached it.
    fn position(&self, actual: f64) -> f64 {
        match self.pending_seek {
            Some((t, at)) if at.elapsed() < Duration::from_secs(8) => t,
            _ => actual,
        }
    }

    fn toggle_pause(&mut self) {
        if self.group.is_some() {
            self.wishes.push(if self.mpv.state().paused { Wish::Play } else { Wish::Pause });
        } else {
            self.mpv.command(&["cycle", "pause"]);
        }
    }

    fn set_volume(&mut self, v: f64) {
        self.volume = v.clamp(0.0, 100.0);
        self.muted = false;
        self.mpv.set("volume", &format!("{:.0}", self.volume));
        self.mpv.set("mute", "no");
    }

    fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        self.mpv.set("mute", if self.muted { "yes" } else { "no" });
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        self.entered_fullscreen = self.fullscreen;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(self.fullscreen));
    }

    fn active_segment(&self, t: f64) -> Option<(&'static str, f64)> {
        let cur = self.current.as_ref()?;
        cur.segments.iter().find_map(|s| {
            let label = match s.kind.as_str() {
                "Intro" => "Skip intro",
                "Recap" => "Skip recap",
                "Commercial" => "Skip ads",
                "Preview" => "Skip preview",
                "Outro" => "Skip credits",
                _ => return None,
            };
            let (start, end) = (ticks_to_secs(s.start_ticks), ticks_to_secs(s.end_ticks));
            (t >= start && t < end - 1.0).then_some((label, end))
        })
    }

    fn keyboard(&mut self, ctx: &egui::Context) {
        let pressed: Vec<Key> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Key { key, pressed: true, modifiers, .. }
                        if !modifiers.ctrl && !modifiers.alt =>
                    {
                        Some(*key)
                    }
                    _ => None,
                })
                .collect()
        });
        for key in pressed {
            let mut show = true;
            match key {
                Key::Space | Key::K => self.toggle_pause(),
                Key::ArrowLeft => self.skip(-10.0),
                Key::ArrowRight => self.skip(10.0),
                Key::J => self.skip(-30.0),
                Key::L => self.skip(30.0),
                Key::ArrowUp => self.set_volume(self.volume + 5.0),
                Key::ArrowDown => self.set_volume(self.volume - 5.0),
                Key::Home => self.seek_to(0.0),
                Key::M => self.toggle_mute(),
                Key::F | Key::F11 => self.toggle_fullscreen(ctx),
                Key::I => self.show_stats = !self.show_stats,
                Key::A => self.toggle_menu(Menu::Audio),
                Key::C => self.toggle_menu(Menu::Subtitles),
                Key::Q => self.toggle_menu(Menu::Quality),
                Key::N => {
                    self.play_next(ctx);
                }
                Key::S => {
                    let time = self.mpv.state().time;
                    if let Some((_, end)) = self.active_segment(time) {
                        self.seek_to(end);
                    }
                }
                Key::Escape if self.menu.is_some() => self.menu = None,
                Key::Escape if self.fullscreen => self.toggle_fullscreen(ctx),
                Key::Escape | Key::Backspace | Key::BrowserBack => self.wants_close = true,
                _ => show = false,
            }
            if show {
                self.last_activity = ctx.input(|i| i.time);
            }
        }
    }

    fn toggle_menu(&mut self, menu: Menu) {
        self.menu = (self.menu != Some(menu)).then_some(menu);
        self.menu_scroll = 0;
    }

    /// Handles input and redraws the controls.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let area = ui.max_rect();
        ui.painter().rect_filled(area, 0.0, Color32::BLACK);
        self.keyboard(&ctx);

        let ppp = ctx.pixels_per_point();
        let size = area.size() * ppp;
        if let Some(fs) = ctx.input(|i| i.viewport().fullscreen) {
            self.fullscreen = fs;
        }

        let response = ui.interact(area, ui.scope_id().with("player"), egui::Sense::click_and_drag());
        // Read first: it locks the context, which `ctx.input` below holds.
        let double_clicked = response.double_clicked();
        let (now, pointer, wheel) = ctx.input(|i| {
            (
                i.time,
                Pointer {
                    // A click can come with word that the pointer went to the video's own window,
                    // after which egui doesn't know its position any more.
                    pos: i
                        .events
                        .iter()
                        .find_map(|e| match e {
                            egui::Event::PointerButton { pos, .. } => Some(*pos),
                            _ => None,
                        })
                        .or(i.pointer.latest_pos())
                        .map(|p| ((p - area.min) * ppp).to_pos2()),
                    pressed: i.pointer.button_pressed(PointerButton::Primary),
                    clicked: i.pointer.button_released(PointerButton::Primary),
                    double_clicked,
                    down: i.pointer.button_down(PointerButton::Primary),
                },
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::MouseWheel { delta, .. } => Some(delta.y),
                        _ => None,
                    })
                    .sum::<f32>(),
            )
        });
        if ctx.input(|i| i.pointer.button_pressed(PointerButton::Extra1)) {
            self.wants_close = true;
        }
        if pointer.pos != self.last_pointer || pointer.pressed || wheel != 0.0 {
            self.last_pointer = pointer.pos;
            self.last_activity = now;
        }

        let s = self.mpv.state().clone();
        if let Some((target, at)) = self.pending_seek
            && at.elapsed() > Duration::from_millis(150)
            && !s.seeking
            && (s.time - target).abs() < 15.0
        {
            self.pending_seek = None;
        }

        let loading = !s.started || self.preparing.is_loading();
        let held = s.paused || loading || self.menu.is_some() || self.dragging_seek.is_some() || self.dragging_volume;
        let visible = held || now - self.last_activity < HIDE_AFTER;
        let opacity = ctx.animate_bool_with_time(ui.scope_id().with("controls"), visible, 0.16);
        if !visible {
            ctx.set_cursor_icon(CursorIcon::None);
        } else {
            let animating = loading || s.buffering;
            ctx.request_repaint_after(Duration::from_millis(if animating { 33 } else { 200 }));
        }

        if visible != self.subtitles_raised {
            // Keep subtitles clear of the controls.
            self.subtitles_raised = visible;
            self.mpv.set("sub-pos", if visible { "86" } else { "100" });
        }

        // Scale the controls with the display, and shrink them in small windows.
        let k = ppp * (area.width() / 900.0).clamp(0.7, 1.0);
        let mut canvas = Canvas::new(opacity);
        if opacity > 0.0 {
            self.draw_controls(&ctx, &mut canvas, &s, &pointer, size, k, wheel, visible);
        } else {
            self.hide_thumb();
            if wheel != 0.0 {
                self.set_volume(self.volume + 5.0 * wheel.signum() as f64);
            }
            if pointer.double_clicked {
                self.toggle_fullscreen(&ctx);
            }
        }
        canvas.opacity = 1.0;
        self.draw_skip_button(&ctx, &mut canvas, &s, &pointer, size, k);
        if loading || s.buffering || (s.seeking && self.pending_seek.is_some_and(|p| p.1.elapsed().as_millis() > 400))
        {
            draw_spinner(&mut canvas, (size / 2.0).to_pos2(), 26.0 * k, now);
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        if self.show_stats {
            self.draw_stats(&mut canvas, &s, k);
        }
        self.message.take_if(|(_, since)| since.elapsed() > Duration::from_secs(4));
        let note = self.group.and_then(|g| g.note);
        if let Some(text) = self.message.as_ref().map(|m| m.0.as_str()).or(note) {
            let width = text.chars().count() as f32 * 8.4 * k + 44.0 * k;
            let area = rect((size.x - width) / 2.0, 84.0 * k, width, 40.0 * k);
            canvas.rect(area, 20.0 * k, PANEL, 0.9);
            canvas.text(area.center(), Align::Center, 15.0 * k, true, WHITE, 1.0, text);
        }
        self.present(canvas.finish(), size);
    }

    fn present(&mut self, ass: String, size: Vec2) {
        if ass == self.drawn && size == self.drawn_size {
            return;
        }
        let format = if ass.is_empty() { "none" } else { "ass-events" };
        let (w, h) = (format!("{:.0}", size.x), format!("{:.0}", size.y));
        self.mpv.command(&["osd-overlay", "1", format, &ass, &w, &h, "0", "no", "no"]);
        self.drawn = ass;
        self.drawn_size = size;
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_controls(
        &mut self,
        ctx: &egui::Context,
        c: &mut Canvas,
        s: &State,
        ptr: &Pointer,
        size: Vec2,
        k: f32,
        wheel: f32,
        interactive: bool,
    ) {
        let (w, h) = (size.x, size.y);
        let margin = 28.0 * k;
        // Shades that keep the text readable over bright video.
        c.shadow(rect(-80.0 * k, -70.0 * k, w + 160.0 * k, 130.0 * k), 0, 0.75, 34.0 * k);
        c.shadow(rect(-80.0 * k, h - 100.0 * k, w + 160.0 * k, 180.0 * k), 0, 0.85, 40.0 * k);

        // Whether the pointer is on a control, as opposed to the picture.
        let handled = Cell::new(false);
        let button = |c: &mut Canvas, center: Pos2, d: f32, glyph: &str, fill: bool, active: bool| -> bool {
            let r = Rect::from_center_size(center, Vec2::splat(d));
            let hover = interactive && ptr.over(r);
            if hover {
                c.circle(center, d / 2.0, WHITE, if ptr.down { 0.26 } else { 0.16 });
            }
            c.icon(center, d * 0.56, glyph, fill, if active { theme::accent_hex() } else { WHITE }, 0.95);
            let clicked = hover && ptr.clicked;
            handled.set(handled.get() | hover);
            clicked
        };

        // Top: back and title
        let top = margin + 14.0 * k;
        if button(c, pos2(margin + 14.0 * k, top), 44.0 * k, icon::ARROW_LEFT, false, false) {
            self.wants_close = true;
        }
        if let Some(cur) = &self.current {
            let x = margin + 48.0 * k;
            let width = w - x - margin;
            let title = ellipsize(cur.item.card_title(), 19.0 * k, width);
            let subtitle = cur.item.card_subtitle();
            if subtitle.is_empty() {
                c.text(pos2(x, top), Align::Left, 19.0 * k, true, WHITE, 1.0, &title);
            } else {
                c.text(pos2(x, top - 10.0 * k), Align::Left, 19.0 * k, true, WHITE, 1.0, &title);
                let subtitle = ellipsize(&subtitle, 14.0 * k, width);
                c.text(pos2(x, top + 13.0 * k), Align::Left, 14.0 * k, false, WHITE, 0.75, &subtitle);
            }
        }

        // Bottom row
        let y = h - margin - 14.0 * k;
        let d = 44.0 * k;
        let mut x = margin + 14.0 * k;
        if button(c, pos2(x, y), 52.0 * k, if s.paused { icon::PLAY } else { icon::PAUSE }, true, false) {
            self.toggle_pause();
        }
        x += 50.0 * k;
        if button(c, pos2(x, y), d, icon::CLOCK_COUNTER_CLOCKWISE, false, false) {
            self.skip(-10.0);
        }
        x += 44.0 * k;
        if button(c, pos2(x, y), d, icon::CLOCK_CLOCKWISE, false, false) {
            self.skip(10.0);
        }
        x += 44.0 * k;
        if self.has_next() {
            if button(c, pos2(x, y), d, icon::SKIP_FORWARD, true, false) {
                self.play_next(ctx);
            }
            x += 44.0 * k;
        }
        let speaker = match self.volume {
            _ if self.muted => icon::SPEAKER_X,
            v if v <= 0.0 => icon::SPEAKER_X,
            v if v < 50.0 => icon::SPEAKER_LOW,
            _ => icon::SPEAKER_HIGH,
        };
        if button(c, pos2(x, y), d, speaker, false, false) {
            self.toggle_mute();
        }
        x += 28.0 * k;
        let vol = rect(x, y - 2.0 * k, 84.0 * k, 4.0 * k);
        let level = if self.muted { 0.0 } else { self.volume as f32 / 100.0 };
        c.rect(vol, 2.0 * k, WHITE, 0.28);
        c.rect(rect(vol.min.x, vol.min.y, vol.width() * level, vol.height()), 2.0 * k, WHITE, 0.95);
        c.circle(pos2(vol.min.x + vol.width() * level, y), 6.0 * k, WHITE, 1.0);
        let vol_hit = vol.expand2(vec2(8.0 * k, 14.0 * k));
        if interactive && ptr.over(vol_hit) {
            handled.set(true);
            self.dragging_volume |= ptr.pressed;
        }
        if self.dragging_volume {
            handled.set(true);
            if let Some(p) = ptr.pos {
                let v = ((p.x - vol.min.x) / vol.width()).clamp(0.0, 1.0) as f64 * 100.0;
                if (v - self.volume).abs() >= 0.5 || self.muted {
                    self.set_volume(v);
                }
            }
            self.dragging_volume = ptr.down;
        }
        x += 104.0 * k;

        let shown = self.dragging_seek.unwrap_or_else(|| self.position(s.time));
        let clock = format!("{}  /  {}", format_time(shown), format_time(s.duration));
        c.text(pos2(x, y), Align::Left, 14.0 * k, false, WHITE, 0.9, &clock);

        // Right-hand buttons. Handled after drawing, because `button` borrows.
        let mut right = w - margin - 14.0 * k;
        let mut hit = None;
        let fs = if self.fullscreen { icon::CORNERS_IN } else { icon::CORNERS_OUT };
        for (n, glyph, active) in [
            (0, fs, false),
            (1, icon::INFO, self.show_stats),
            (2, icon::GAUGE, self.menu == Some(Menu::Speed) || s.speed != 1.0),
            (5, icon::SLIDERS_HORIZONTAL, self.menu == Some(Menu::Quality) || self.settings.max_bitrate > 0),
            (3, icon::SUBTITLES, self.menu == Some(Menu::Subtitles)),
            (4, icon::WAVEFORM, self.menu == Some(Menu::Audio)),
            (6, icon::SCREENCAST, self.menu == Some(Menu::Devices)),
        ] {
            // The group sets the speed, and can't follow to another device.
            if self.group.is_some() && matches!(n, 2 | 6) {
                continue;
            }
            if button(c, pos2(right, y), d, glyph, false, active) {
                hit = Some(n);
            }
            right -= 46.0 * k;
        }
        match hit {
            Some(0) => self.toggle_fullscreen(ctx),
            Some(1) => self.show_stats = !self.show_stats,
            Some(2) => self.toggle_menu(Menu::Speed),
            Some(3) => self.toggle_menu(Menu::Subtitles),
            Some(4) => self.toggle_menu(Menu::Audio),
            Some(5) => self.toggle_menu(Menu::Quality),
            Some(6) => {
                self.toggle_menu(Menu::Devices);
                let client = self.client.clone();
                self.devices.reload(ctx, move || cast::find(&client));
            }
            _ => {}
        }

        // Seek bar
        let bar = rect(margin, y - 46.0 * k, w - 2.0 * margin, 4.0 * k);
        let bar_hit = bar.expand2(vec2(6.0 * k, 12.0 * k));
        let menu_rect = self.menu.map(|m| self.menu_rect(m, s, size, k));
        let over_menu = menu_rect.is_some_and(|r| ptr.over(r));
        let hover_bar = interactive && s.duration > 0.0 && !over_menu && ptr.over(bar_hit);
        if hover_bar && ptr.pressed {
            self.dragging_seek = Some(shown);
        }
        let hover_time = ptr
            .pos
            .filter(|_| hover_bar || self.dragging_seek.is_some())
            .map(|p| ((p.x - bar.min.x) / bar.width()).clamp(0.0, 1.0) as f64 * s.duration);
        if self.dragging_seek.is_some() {
            handled.set(true);
            if let Some(t) = hover_time {
                if ptr.down {
                    self.dragging_seek = Some(t);
                } else {
                    self.dragging_seek = None;
                    self.seek_to(t);
                }
            }
        }
        handled.set(handled.get() | hover_bar);
        let grow = if hover_time.is_some() { 1.5 * k } else { 0.0 };
        let track = bar.expand2(vec2(0.0, grow));
        let part = |t: f64| if s.duration > 0.0 { (t / s.duration).clamp(0.0, 1.0) as f32 * bar.width() } else { 0.0 };
        let filled = |t: f64| rect(track.min.x, track.min.y, part(t), track.height());
        let radius = track.height() / 2.0;
        c.rect(track, radius, WHITE, 0.24);
        c.rect(filled(s.cache_time), radius, WHITE, 0.28);
        c.rect(filled(shown), radius, theme::accent_hex(), 1.0);
        if let Some(cur) = &self.current {
            for ch in cur.item.chapters.iter().filter(|ch| ch.start_position_ticks > 0) {
                let cx = bar.min.x + part(ticks_to_secs(ch.start_position_ticks));
                c.rect(rect(cx - k, track.min.y, 2.0 * k, track.height()), 0.0, 0x000000, 0.7);
            }
        }
        c.circle(pos2(bar.min.x + part(shown), bar.center().y), if grow > 0.0 { 8.0 } else { 6.0 } * k, WHITE, 1.0);

        match hover_time {
            Some(t) => self.draw_hover(ctx, c, t, bar.min.x + part(t), bar.min.y, w, k),
            None => self.hide_thumb(),
        }

        // Menu
        if let (Some(menu), Some(area)) = (self.menu, menu_rect) {
            handled.set(handled.get() | over_menu);
            self.draw_menu(ctx, c, menu, s, ptr, area, k, if over_menu { wheel } else { 0.0 });
        }
        if wheel != 0.0 && !over_menu {
            self.set_volume(self.volume + 5.0 * wheel.signum() as f64);
        }

        // Clicks on the picture itself
        if !handled.get() && !self.skip_button_hit(s, ptr, size, k) {
            if ptr.double_clicked {
                self.toggle_fullscreen(ctx);
            }
            if ptr.clicked {
                if self.menu.is_some() {
                    self.menu = None;
                } else {
                    // A double click pauses and resumes, which cancels out.
                    self.toggle_pause();
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_hover(&mut self, ctx: &egui::Context, c: &mut Canvas, t: f64, x: f32, bar_y: f32, w: f32, k: f32) {
        let chapter = self.current.as_ref().and_then(|cur| {
            cur.item
                .chapters
                .iter()
                .rfind(|ch| ticks_to_secs(ch.start_position_ticks) <= t)
                .and_then(|ch| ch.name.clone())
        });
        let label = match chapter {
            Some(name) => format!("{}  ·  {}", format_time(t), ellipsize(&name, 13.0 * k, 200.0 * k)),
            None => format_time(t),
        };
        let half = label.chars().count() as f32 * 4.0 * k + 14.0 * k;
        let cx = x.clamp(half + 8.0 * k, (w - half - 8.0 * k).max(half + 8.0 * k));
        let pill = Rect::from_center_size(pos2(cx, bar_y - 26.0 * k), vec2(half * 2.0, 26.0 * k));
        c.rect(pill, 13.0 * k, PANEL, 0.92);
        c.text(pill.center(), Align::Center, 13.0 * k, true, WHITE, 1.0, &label);
        self.draw_thumb(ctx, t, x, pill.min.y - 8.0 * k, w, k);
    }

    fn draw_thumb(&mut self, ctx: &egui::Context, t: f64, x: f32, bottom: f32, w: f32, k: f32) {
        let Some(cur) = &self.current else { return };
        let Some((width, tp)) = &cur.trickplay else { return };
        let index = ((t * 1000.0) as u32 / tp.interval).min(tp.thumbnail_count.saturating_sub(1));
        let per_sheet = tp.tile_width * tp.tile_height;
        let sheet = index / per_sheet;
        let url = self.client.trickplay_url(&cur.item.id, *width, sheet, cur.source.id.as_deref().unwrap_or(""));
        let load = self.sheets.entry(sheet).or_default();
        if load.is_idle() {
            let client = self.client.clone();
            load.reload(ctx, move || {
                let bytes = client.get_bytes(&url)?;
                Ok(image::load_from_memory(&bytes).map_err(|e| e.to_string())?.into_rgba8())
            });
        }
        load.poll();
        let Some(img) = &load.value else { return };

        let out_w = (230.0 * k) as u32;
        let out_h = out_w * tp.height / tp.width.max(1);
        let left = (x as i32 - out_w as i32 / 2).clamp(8, (w as i32 - out_w as i32 - 8).max(8));
        let top = (bottom as i32 - out_h as i32).max(0);
        if self.shown_thumb == Some((index, left, top)) {
            return;
        }
        let cell = index % per_sheet;
        let (cx, cy) = (cell % tp.tile_width * tp.width, cell / tp.tile_width * tp.height);
        if cx + tp.width > img.width() || cy + tp.height > img.height() {
            return;
        }
        let crop = image::imageops::crop_imm(img, cx, cy, tp.width, tp.height).to_image();
        let mut pixels =
            image::imageops::resize(&crop, out_w, out_h, image::imageops::FilterType::Triangle).into_raw();
        for px in pixels.as_chunks_mut::<4>().0 {
            px.swap(0, 2); // mpv wants BGRA
        }
        let pixels = Arc::new(pixels);
        self.mpv.command(&[
            "overlay-add",
            "2",
            &left.to_string(),
            &top.to_string(),
            &format!("&{}", pixels.as_ptr() as usize),
            "0",
            "bgra",
            &out_w.to_string(),
            &out_h.to_string(),
            &(out_w * 4).to_string(),
        ]);
        self.shown_thumb = Some((index, left, top));
        self.thumbs.push_back(pixels);
        self.trim_thumbs();
    }

    fn trim_thumbs(&mut self) {
        // mpv copies the pixels when it runs the command, a moment after it was
        // queued, so recent buffers have to stay alive.
        while self.thumbs.len() > 32 {
            self.thumbs.pop_front();
        }
    }

    fn hide_thumb(&mut self) {
        if self.shown_thumb.take().is_some() {
            self.mpv.command(&["overlay-remove", "2"]);
        }
    }

    // ------------------------------------------------------------- menus

    fn menu_rows(&self, menu: Menu, s: &State) -> Vec<MenuRow> {
        let Some(cur) = &self.current else { return vec![] };
        match menu {
            Menu::Speed => SPEEDS
                .iter()
                .map(|v| MenuRow {
                    label: if *v == 1.0 { "Normal".into() } else { format!("{v}×") },
                    detail: String::new(),
                    selected: (s.speed - v).abs() < 0.01,
                    action: MenuAction::Set("speed", v.to_string()),
                })
                .collect(),
            Menu::Quality => QUALITIES
                .iter()
                .map(|&(rate, name)| MenuRow {
                    label: match cur.source.bitrate {
                        Some(file) if rate == 0 && file > 0 => {
                            format!("{name} ({})", format_bitrate(file))
                        }
                        _ => name.into(),
                    },
                    detail: String::new(),
                    selected: rate == self.settings.max_bitrate,
                    action: MenuAction::Quality(rate),
                })
                .collect(),
            Menu::Devices => self
                .devices
                .value
                .iter()
                .flatten()
                .map(|d| MenuRow {
                    label: d.name.clone(),
                    detail: String::new(),
                    selected: false,
                    action: MenuAction::Device(Box::new(d.clone())),
                })
                .collect(),
            // A transcoded stream carries one audio track, so the server's list is used.
            Menu::Audio if cur.transcoding => cur
                .source
                .media_streams
                .iter()
                .filter(|m| m.kind == "Audio")
                .map(|m| MenuRow {
                    label: m.display_title.clone().unwrap_or_else(|| format!("Track {}", m.index)),
                    detail: String::new(),
                    selected: Some(m.index) == cur.source.default_audio_stream_index,
                    action: MenuAction::ServerAudio(m.index),
                })
                .collect(),
            Menu::Audio => self.track_rows(cur, s, "audio", "Audio", "aid"),
            Menu::Subtitles => {
                let burned = burned_in(&cur.source, cur.transcoding);
                let any = burned || s.tracks.iter().any(|t| t.kind == "sub" && t.selected);
                let mut rows = vec![MenuRow {
                    label: "Off".into(),
                    detail: String::new(),
                    selected: !any,
                    action: if burned { MenuAction::ServerSubtitle(-1) } else { MenuAction::Set("sid", "no".into()) },
                }];
                rows.extend(self.track_rows(cur, s, "sub", "Subtitle", "sid"));
                if cur.transcoding {
                    // Picture subtitles have to be drawn into the video by the server.
                    rows.extend(
                        cur.source
                            .media_streams
                            .iter()
                            .filter(|m| m.kind == "Subtitle" && m.delivery_method.as_deref() == Some("Encode"))
                            .map(|m| MenuRow {
                                label: m.display_title.clone().unwrap_or_default(),
                                detail: String::new(),
                                selected: burned && Some(m.index) == cur.source.default_subtitle_stream_index,
                                action: MenuAction::ServerSubtitle(m.index),
                            }),
                    );
                }
                rows
            }
        }
    }

    fn track_rows(
        &self,
        cur: &Current,
        s: &State,
        mpv_kind: &str,
        server_kind: &str,
        prop: &'static str,
    ) -> Vec<MenuRow> {
        // Prefer the server's names, which include language, codec and channels.
        let embedded: Vec<_> =
            cur.source.media_streams.iter().filter(|m| m.kind == server_kind && !m.is_external).collect();
        s.tracks
            .iter()
            .filter(|t| t.kind == mpv_kind)
            .enumerate()
            .map(|(n, t): (usize, &Track)| {
                let server = embedded.get(n).filter(|_| !t.external && !cur.transcoding);
                let label = server
                    .and_then(|m| m.display_title.clone())
                    .or_else(|| t.title.clone())
                    .or_else(|| t.lang.clone())
                    .unwrap_or_else(|| format!("Track {}", t.id));
                MenuRow {
                    label,
                    detail: t.codec.clone().unwrap_or_default().to_uppercase(),
                    selected: t.selected,
                    action: MenuAction::Set(prop, t.id.to_string()),
                }
            })
            .collect()
    }

    const MENU_ROW: f32 = 36.0;

    fn menu_rect(&self, menu: Menu, s: &State, size: Vec2, k: f32) -> Rect {
        let bottom = size.y - 28.0 * k - 14.0 * k - 66.0 * k;
        let room = ((bottom - 70.0 * k) / (Self::MENU_ROW * k)) as usize;
        let rows = self.menu_rows(menu, s).len().clamp(1, room.clamp(2, 10));
        let width = match menu {
            Menu::Speed => 170.0,
            Menu::Quality => 230.0,
            Menu::Devices => 280.0,
            Menu::Audio | Menu::Subtitles => 380.0,
        } * k;
        let height = (rows as f32 * Self::MENU_ROW + 16.0) * k;
        rect(size.x - 28.0 * k - width, bottom - height, width, height)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_menu(
        &mut self,
        ctx: &egui::Context,
        c: &mut Canvas,
        menu: Menu,
        s: &State,
        ptr: &Pointer,
        area: Rect,
        k: f32,
        wheel: f32,
    ) {
        self.devices.poll();
        let rows = self.menu_rows(menu, s);
        let visible = ((area.height() - 16.0 * k) / (Self::MENU_ROW * k)).round() as usize;
        let max_scroll = rows.len().saturating_sub(visible);
        if wheel > 0.0 {
            self.menu_scroll = self.menu_scroll.saturating_sub(1);
        } else if wheel < 0.0 {
            self.menu_scroll += 1;
        }
        self.menu_scroll = self.menu_scroll.min(max_scroll);

        c.rect(area, 14.0 * k, PANEL, 0.95);
        if rows.is_empty() {
            let text = match menu {
                Menu::Devices if self.devices.is_loading() => "Looking for devices…",
                Menu::Devices => "No devices to cast to",
                _ => "Nothing to choose from",
            };
            c.text(area.center(), Align::Center, 14.0 * k, false, WHITE, 0.6, text);
            return;
        }
        let mut chosen = None;
        for (n, row) in rows.iter().skip(self.menu_scroll).take(visible).enumerate() {
            let y = area.min.y + 8.0 * k + n as f32 * Self::MENU_ROW * k;
            let r = rect(area.min.x + 8.0 * k, y, area.width() - 16.0 * k, Self::MENU_ROW * k);
            if ptr.over(r) {
                c.rect(r, 8.0 * k, WHITE, 0.1);
                if ptr.clicked {
                    chosen = Some(row.action.clone());
                }
            }
            if row.selected {
                c.icon(pos2(r.min.x + 16.0 * k, r.center().y), 16.0 * k, icon::CHECK, false, theme::accent_hex(), 1.0);
            }
            let detail_w = if row.detail.is_empty() { 0.0 } else { 62.0 * k };
            let label = ellipsize(&row.label, 14.0 * k, r.width() - 48.0 * k - detail_w);
            let alpha = if row.selected { 1.0 } else { 0.85 };
            c.text(pos2(r.min.x + 34.0 * k, r.center().y), Align::Left, 14.0 * k, row.selected, WHITE, alpha, &label);
            if !row.detail.is_empty() {
                let at = pos2(r.max.x - 10.0 * k, r.center().y);
                c.text(at, Align::Right, 11.0 * k, false, WHITE, 0.5, &ellipsize(&row.detail, 11.0 * k, detail_w));
            }
        }
        if max_scroll > 0 {
            let track_h = area.height() - 24.0 * k;
            let bar_h = track_h * visible as f32 / rows.len() as f32;
            let at = (track_h - bar_h) * self.menu_scroll as f32 / max_scroll as f32;
            c.rect(rect(area.max.x - 6.0 * k, area.min.y + 12.0 * k + at, 3.0 * k, bar_h), 1.5 * k, WHITE, 0.35);
        }
        if let Some(action) = chosen {
            self.menu = None;
            match action {
                MenuAction::Set(name, value) => self.mpv.set(name, &value),
                MenuAction::ServerAudio(i) => self.restart(ctx, true, Some(i), None),
                MenuAction::ServerSubtitle(i) => self.restart(ctx, true, None, Some(i)),
                MenuAction::Quality(rate) if rate != self.settings.max_bitrate => {
                    self.settings.max_bitrate = rate;
                    // A file that didn't open as it is needs converting at any quality.
                    self.restart(ctx, self.tried_transcoding, None, None);
                }
                MenuAction::Quality(_) => {}
                MenuAction::Device(device) => self.cast_to = Some(*device),
            }
        }
    }

    // ------------------------------------------------------- skip and stats

    fn skip_button(&self, s: &State, size: Vec2, k: f32) -> Option<(Rect, &'static str, Option<f64>)> {
        if !s.started || self.menu.is_some() || self.dragging_seek.is_some() || self.preparing.is_loading() {
            return None;
        }
        let r = rect(size.x - 28.0 * k - 168.0 * k, size.y - 176.0 * k, 168.0 * k, 44.0 * k);
        let t = self.position(s.time);
        let has_next = self.has_next();
        match self.active_segment(t) {
            Some(("Skip credits", end)) if has_next && s.duration - end < 30.0 => Some((r, "Next episode", None)),
            Some((label, end)) => Some((r, label, Some(end))),
            None if has_next && s.duration > 600.0 && s.duration - t < 30.0 => Some((r, "Next episode", None)),
            None => None,
        }
    }

    fn skip_button_hit(&self, s: &State, ptr: &Pointer, size: Vec2, k: f32) -> bool {
        self.skip_button(s, size, k).is_some_and(|(r, _, _)| ptr.over(r))
    }

    fn draw_skip_button(
        &mut self,
        ctx: &egui::Context,
        c: &mut Canvas,
        s: &State,
        ptr: &Pointer,
        size: Vec2,
        k: f32,
    ) {
        let Some((r, label, target)) = self.skip_button(s, size, k) else { return };
        let hover = ptr.over(r);
        c.rect(r, 10.0 * k, WHITE, if hover { 1.0 } else { 0.9 });
        c.text(r.center(), Align::Center, 15.0 * k, true, 0x111319, 1.0, label);
        if hover && ptr.clicked {
            match target {
                Some(end) => self.seek_to(end),
                None => {
                    self.play_next(ctx);
                }
            }
        }
    }

    fn draw_stats(&self, c: &mut Canvas, s: &State, k: f32) {
        let Some(cur) = &self.current else { return };
        let v = &s.video;
        let decoder = match s.hwdec.as_str() {
            "" | "no" => "Software".to_owned(),
            hw => format!("Hardware ({hw})"),
        };
        let audio: Value = serde_json::from_str(&s.audio_out).unwrap_or_default();
        let lines = [
            ("Playback", if cur.transcoding { "Converted by the server" } else { "Original file" }.to_owned()),
            ("Container", cur.source.container.clone().unwrap_or_default()),
            ("Video", s.video_codec.clone()),
            ("Decoder", decoder),
            ("Picture", format!("{}×{}  {} fps", v.w, v.h, s.fps.trim_end_matches('0').trim_end_matches('.'))),
            (
                "Colour",
                format!(
                    "{} / {} / {}",
                    v.primaries.as_deref().unwrap_or("?"),
                    v.gamma.as_deref().unwrap_or("?"),
                    v.hw_pixelformat.as_deref().or(v.pixelformat.as_deref()).unwrap_or("?")
                ),
            ),
            ("Audio", s.audio_codec.clone()),
            (
                "Output",
                format!(
                    "{} Hz  {}  {}",
                    audio["samplerate"].as_i64().unwrap_or(0),
                    audio["hr-channels"].as_str().unwrap_or("?"),
                    audio["format"].as_str().unwrap_or("?")
                ),
            ),
            ("Dropped", format!("{} frames", if s.dropped.is_empty() { "0" } else { &s.dropped })),
        ];
        let area = rect(28.0 * k, 92.0 * k, 470.0 * k, (lines.len() as f32 * 23.0 + 24.0) * k);
        c.rect(area, 14.0 * k, PANEL, 0.9);
        for (n, (name, value)) in lines.iter().enumerate() {
            let y = area.min.y + (24.0 + n as f32 * 23.0) * k;
            c.text(pos2(area.min.x + 18.0 * k, y), Align::Left, 13.0 * k, false, WHITE, 0.55, name);
            let value = ellipsize(value, 13.0 * k, 350.0 * k);
            c.text(pos2(area.min.x + 110.0 * k, y), Align::Left, 13.0 * k, false, WHITE, 0.95, &value);
        }
    }
}

fn draw_spinner(c: &mut Canvas, center: Pos2, radius: f32, now: f64) {
    for i in 0..10 {
        let turn = (i as f64 / 10.0 - now * 0.9).rem_euclid(1.0);
        let angle = i as f32 / 10.0 * std::f32::consts::TAU;
        let at = center + radius * vec2(angle.sin(), -angle.cos());
        c.circle(at, radius * 0.13, WHITE, 0.15 + 0.8 * (1.0 - turn as f32));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(kind: &str, index: i64, is_external: bool) -> MediaStream {
        MediaStream { kind: kind.into(), index, is_external, ..Default::default() }
    }

    #[test]
    fn server_track_choice_maps_to_mpv_numbers() {
        // Jellyfin lists external subtitles first and shifts the other indexes.
        let mut source = MediaSource {
            media_streams: vec![
                stream("Subtitle", 0, true),
                stream("Video", 1, false),
                stream("Audio", 2, false),
                stream("Audio", 3, false),
                stream("Subtitle", 4, false),
            ],
            default_audio_stream_index: Some(3),
            default_subtitle_stream_index: Some(4),
            ..Default::default()
        };
        assert_eq!(default_tracks(&source), ("2".into(), "1".into()));
        // An external default is selected when it is added, not by number.
        source.default_subtitle_stream_index = Some(0);
        assert_eq!(default_tracks(&source).1, "no");
        source.default_subtitle_stream_index = Some(-1);
        assert_eq!(default_tracks(&source).1, "no");
    }

    #[test]
    fn tracks_changed_while_playing_map_back_to_the_server() {
        let named = |index, is_external: bool, name: &str| MediaStream {
            display_title: Some(name.into()),
            delivery_method: Some("External".into()),
            delivery_url: Some("/x".into()),
            ..stream("Subtitle", index, is_external)
        };
        let source = MediaSource {
            media_streams: vec![
                named(0, true, "Signs"),
                stream("Video", 1, false),
                stream("Audio", 2, false),
                stream("Audio", 3, false),
                named(4, false, "English"),
            ],
            default_audio_stream_index: Some(2),
            default_subtitle_stream_index: Some(4),
            ..Default::default()
        };
        let track = |kind: &str, title: &str, external, selected| Track {
            kind: kind.into(),
            title: Some(title.into()),
            external,
            selected,
            ..Default::default()
        };
        // Before the file is open, what was asked for still counts.
        assert_eq!(selected_streams(&source, false, &[]), (Some(2), Some(4)));

        let mut tracks = vec![
            track("video", "", false, true),
            track("audio", "", false, false),
            track("audio", "", false, true),
            track("sub", "", false, true),
            track("sub", "Signs", true, false),
        ];
        assert_eq!(selected_streams(&source, false, &tracks), (Some(3), Some(4)));
        tracks[3].selected = false;
        assert_eq!(selected_streams(&source, false, &tracks), (Some(3), Some(-1)));
        tracks[4].selected = true;
        assert_eq!(selected_streams(&source, false, &tracks), (Some(3), Some(0)));

        // Converted: one audio track, and every subtitle as a separate file.
        let tracks = [track("audio", "", false, true), track("sub", "English", true, true)];
        assert_eq!(selected_streams(&source, true, &tracks), (Some(2), Some(4)));
    }

    #[test]
    fn times_read_like_a_clock() {
        assert_eq!(format_time(59.9), "0:59");
        assert_eq!(format_time(3725.0), "1:02:05");
        assert_eq!(format_time(-3.0), "0:00");
    }
}
