//! A playback session: picks the stream, drives mpv, draws the controls, and
//! keeps the server's watch progress up to date.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

use egui::{Color32, CursorIcon, Key, PointerButton, Pos2, Rect, Vec2, ViewportCommand, pos2, vec2};
use egui_phosphor::regular as icon;
use serde_json::{Value, json};

use crate::api::{
    Client, Item, MediaSource, MediaStream, PlaybackRequest, RemoteSubtitle, Segment, SubtitleChoice, TrackChoice, Trickplay, secs_to_ticks,
    ticks_to_secs, unreachable,
};
use crate::ass::{Align, Canvas, WHITE, ellipsize, rect};
use crate::couch::Couch;
use crate::cast::{self, Device};
use crate::config::Settings;
use crate::discord::Presence;
use crate::mpv::{Ended, Mpv, State, Track, VideoParams, exe_dir, hdr_is_on};
use crate::offline::{Offline, Title};
use crate::start;
use crate::syncplay::{Playback, Wish};
use crate::tasks::Load;
use crate::ui::theme;

mod rtx_menu;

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
/// What the server calls each language, and its name.
const LANGUAGES: [(&str, &str); 36] = [
    ("eng", "English"),
    ("ara", "Arabic"),
    ("bul", "Bulgarian"),
    ("cat", "Catalan"),
    ("chi", "Chinese"),
    ("hrv", "Croatian"),
    ("cze", "Czech"),
    ("dan", "Danish"),
    ("dut", "Dutch"),
    ("est", "Estonian"),
    ("fin", "Finnish"),
    ("fre", "French"),
    ("ger", "German"),
    ("gre", "Greek"),
    ("heb", "Hebrew"),
    ("hin", "Hindi"),
    ("hun", "Hungarian"),
    ("ind", "Indonesian"),
    ("ita", "Italian"),
    ("jpn", "Japanese"),
    ("kor", "Korean"),
    ("lav", "Latvian"),
    ("lit", "Lithuanian"),
    ("nor", "Norwegian"),
    ("per", "Persian"),
    ("pol", "Polish"),
    ("por", "Portuguese"),
    ("rum", "Romanian"),
    ("rus", "Russian"),
    ("srp", "Serbian"),
    ("slo", "Slovak"),
    ("slv", "Slovenian"),
    ("spa", "Spanish"),
    ("swe", "Swedish"),
    ("tur", "Turkish"),
    ("ukr", "Ukrainian"),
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
    /// Played from the copy on this PC.
    local: bool,
    start: f64,
    segments: Vec<Segment>,
}

struct Current {
    item: Item,
    source: MediaSource,
    session: String,
    transcoding: bool,
    /// Played from the copy on this PC.
    local: bool,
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
    /// Subtitles on the internet.
    FindSubtitles,
    Languages,
    /// Everything there is, for those without a keyboard or a mouse.
    All,
    Rtx,
    RtxFrames,
    /// Getting what NVIDIA doesn't let the app bring along.
    RtxFiles,
}

impl Menu {
    fn is_rtx(self) -> bool {
        matches!(self, Menu::Rtx | Menu::RtxFrames | Menu::RtxFiles)
    }
}

/// Where the window is, its size without the frame, and whether it is maximized.
#[derive(Clone, Copy)]
struct Placement {
    rect: Rect,
    maximized: bool,
}

impl Placement {
    fn now(ctx: &egui::Context) -> Self {
        ctx.input(|i| {
            let v = i.viewport();
            let size = v.inner_rect.map_or(i.viewport_rect().size(), |r| r.size());
            let corner = v.outer_rect.map_or(Pos2::ZERO, |r| r.min);
            Self { rect: Rect::from_min_size(corner, size), maximized: v.maximized.unwrap_or(false) }
        })
    }
}

struct Mini {
    /// The window as it was before.
    before: Placement,
    /// Where the picture was pressed, until the window is dragged.
    pressed: Option<Pos2>,
}

const MINI_WIDTH: f32 = 480.0;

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
    offline: Arc<Offline>,
    reporter: Reporter,
    settings: Settings,
    volume: f64,
    muted: bool,
    queue: Vec<Item>,
    choice: TrackChoice,
    preparing: Load<Prepared>,
    current: Option<Current>,
    tried_transcoding: bool,
    /// Where the video ended without being over.
    cut_at: Option<f64>,
    reconnect: Option<Reconnect>,
    /// When tracks were chosen in the player, until they are in `choice` for the next episode.
    chose_tracks: Option<Instant>,
    last_report: Instant,
    last_paused: bool,
    wants_close: bool,
    devices: Load<Vec<Device>>,
    cast_to: Option<Device>,
    /// In a group, playing, pausing and jumping are up to the group.
    group: Option<Together>,
    wishes: Vec<Wish>,
    message: Option<(String, Instant)>,
    /// How much later than intended subtitles are shown, in seconds.
    subtitle_delay: f64,
    found: Load<Vec<RemoteSubtitle>>,
    adding: Load<(MediaSource, i64)>,

    // Controls
    /// Full screen is where the app stays, and whether there is a mouse.
    couch: bool,
    without_mouse: bool,
    by_gamepad: bool,
    /// The menu just opened, for the one row that is chosen without a mouse.
    pick_row: bool,
    /// The filters that are in use, and since when.
    rtx: String,
    rtx_since: Instant,
    /// Whether NVIDIA's libraries hold memory of the graphics card for this video.
    rtx_holds: bool,
    /// Whether mpv makes HDR, on cards that aren't RTX.
    makes_hdr: bool,
    window: i64,
    hdr_seen: Cell<(bool, Option<Instant>)>,

    menu: Option<Menu>,
    menu_scroll: usize,
    /// The row picked with the arrow keys.
    menu_row: Option<usize>,
    /// Enter, or how far a value was changed, on that row.
    menu_enter: bool,
    menu_step: f64,
    show_stats: bool,
    last_activity: f64,
    last_pointer: Option<Pos2>,
    dragging_seek: Option<f64>,
    dragging_volume: bool,
    mini: Option<Mini>,
    /// The window before it filled the screen.
    windowed: Option<Placement>,
    fullscreen: bool,
    entered_fullscreen: bool,
    pending_seek: Option<(f64, Instant)>,
    drawn: String,
    drawn_size: Vec2,
    sheets: HashMap<u32, Load<image::RgbaImage>>,
    shown_thumb: Option<(u32, i32, i32)>,
    /// The last preview by its number and width, for when only the pointer moved.
    thumb: Option<(u32, u32, Arc<Vec<u8>>)>,
    subtitles_raised: bool,
    /// Last, so that a crash while mpv closes counts as well.
    _frames: start::NoFrames,
}

// ------------------------------------------------------------------ reporting

/// Sends playback reports in order from its own thread.
struct Reporter {
    offline: Arc<Offline>,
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
    fn new(offline: Arc<Offline>) -> Self {
        let (tx, rx) = channel::<(&'static str, Value)>();
        let known = offline.clone();
        let thread = std::thread::spawn(move || {
            while let Ok((event, body)) = rx.recv() {
                match offline.client.report(event, &body) {
                    Ok(()) => offline.sent(&body),
                    Err(e) => eprintln!("playback report{event}: {e}"),
                }
            }
        });
        Self { offline: known, tx, thread }
    }

    fn send(&self, event: &'static str, body: Value) {
        // Before the server, which may not be there.
        self.offline.note(event, &body);
        let _ = self.tx.send((event, body));
    }

    /// Lets the thread end once everything queued is sent.
    fn finish(self) -> Reported {
        Reported(self.thread)
    }
}

// ------------------------------------------------------------------- choosing

#[derive(Clone)]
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

fn prepare(offline: &Offline, mut req: OpenRequest) -> Result<Prepared, String> {
    let client = &offline.client;
    if !req.force_transcode
        && let Some(title) = offline.ready(&req.item.id)
    {
        return Ok(prepare_local(offline, title, req));
    }
    // What can be asked at the same time is, because the video waits for all of it.
    std::thread::scope(|s| {
        let id = req.item.id.clone();
        let segments = s.spawn(move || client.segments(&id));
        // Lists carry partial items. Playback needs trickplay data and fresh progress.
        let item = client.item(&req.item.id)?;
        let queue = req.queue.take();
        let (queue, stream) = std::thread::scope(|s| {
            let queue = s.spawn(|| queue.unwrap_or_else(|| client.queue_from(&item)));
            let stream = choose(client, &item, req);
            (queue.join().unwrap_or_default(), stream)
        });
        let Stream { source, session, url, transcoding, start } = stream?;
        let segments = segments.join().unwrap_or_default();
        Ok(Prepared { queue, item, source, session, url, transcoding, local: false, start, segments })
    })
}

/// Opens a video again whose connection broke, for as long as a server may need to restart.
struct Reconnect {
    request: OpenRequest,
    since: Instant,
    /// When the last try failed.
    failed: Option<Instant>,
}

const RECONNECT_FOR: Duration = Duration::from_secs(90);
const RECONNECT_EVERY: Duration = Duration::from_secs(3);

/// Which file of an item to play, and how.
struct Stream {
    source: MediaSource,
    session: String,
    url: String,
    transcoding: bool,
    start: f64,
}

fn choose(client: &Client, item: &Item, mut req: OpenRequest) -> Result<Stream, String> {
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
        (_, true) => (client.direct_url(item, &source, &session), false),
        (Some(url), false) => (client.absolute(url), true),
        (None, false) => return Err("The server can't stream this item".into()),
    };
    Ok(Stream { source, session, url, transcoding, start })
}

/// The same for a title on this PC, for which the server doesn't have to be there.
fn prepare_local(offline: &Offline, title: Title, req: OpenRequest) -> Prepared {
    // The server knows what was watched on other devices.
    let now = if offline.is_online() && !offline.has_unsent() { offline.client.item(&title.item.id).ok() } else { None };
    let known = now.is_some();
    let item = now.unwrap_or(title.item);
    let mut source = title.source;
    let streams = &source.media_streams;
    let audio = req.audio.or_else(|| req.choice.audio_index(streams));
    let subtitle = req.subtitle.or_else(|| req.choice.subtitle_index(streams));
    source.default_audio_stream_index = audio.or(source.default_audio_stream_index);
    source.default_subtitle_stream_index = subtitle.or(source.default_subtitle_stream_index);
    let queue = req.queue.unwrap_or_else(|| match known {
        true => offline.client.queue_from(&item),
        false => offline.queue_from(&item),
    });
    Prepared {
        start: req.start.unwrap_or_else(|| item.resume_secs()),
        url: title.file.to_string_lossy().into_owned(),
        segments: title.segments,
        session: String::new(),
        transcoding: false,
        local: true,
        queue,
        item,
        source,
    }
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
        // Windows takes a while to prepare shaders, so only once.
        ("gpu-shader-cache-dir", crate::config::data_dir().join("shader-cache").to_string_lossy().into_owned()),
    ];
    if settings.audio_passthrough {
        o.push(("audio-spdif", "ac3,eac3,dts-hd,truehd".into()));
    }
    if let Some(dir) = exe_dir().map(|d| d.join("fonts")).filter(|d| d.is_dir()) {
        let dir = dir.to_string_lossy().into_owned();
        o.push(("osd-fonts-dir", dir.clone()));
        o.push(("sub-fonts-dir", dir));
    }
    if let Some(path) = std::env::var_os("STINKERFIN_MPV_LOG") {
        o.push(("log-file", path.to_string_lossy().into_owned()));
    }
    // For troubleshooting, such as STINKERFIN_MPV_OPTIONS="vo=gpu;hwdec=no".
    if let Ok(extra) = std::env::var("STINKERFIN_MPV_OPTIONS") {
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
        offline: Arc<Offline>,
        settings: Settings,
        item: Item,
        start: Option<f64>,
        choice: TrackChoice,
    ) -> Result<Self, String> {
        let client = offline.client.clone();
        let mpv = Mpv::new(window, &mpv_options(&settings), ctx)?;
        // Added as one list entry, because the header itself contains commas.
        let auth = format!("Authorization: {}", client.auth_header());
        mpv.command(&["change-list", "http-header-fields", "append", &auth]);
        let volume = settings.volume.clamp(0.0, 100.0);
        mpv.set("volume", &volume.to_string());

        let mut player = Self {
            mpv,
            reporter: Reporter::new(offline.clone()),
            client,
            offline,
            settings,
            volume,
            muted: false,
            queue: vec![],
            choice,
            preparing: Load::default(),
            current: None,
            tried_transcoding: false,
            cut_at: None,
            reconnect: None,
            chose_tracks: None,
            last_report: Instant::now(),
            last_paused: false,
            wants_close: false,
            devices: Load::default(),
            cast_to: None,
            group: None,
            wishes: vec![],
            message: None,
            subtitle_delay: 0.0,
            found: Load::default(),
            adding: Load::default(),
            rtx: String::new(),
            rtx_since: Instant::now(),
            rtx_holds: false,
            makes_hdr: false,
            window,
            hdr_seen: Cell::default(),
            _frames: start::NoFrames,
            menu: None,
            menu_scroll: 0,
            menu_row: None,
            menu_enter: false,
            menu_step: 0.0,
            couch: false,
            without_mouse: false,
            by_gamepad: false,
            pick_row: false,
            show_stats: false,
            last_activity: ctx.input(|i| i.time),
            last_pointer: None,
            dragging_seek: None,
            dragging_volume: false,
            mini: None,
            windowed: None,
            fullscreen: ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)),
            entered_fullscreen: false,
            pending_seek: None,
            drawn: String::new(),
            drawn_size: Vec2::ZERO,
            sheets: HashMap::new(),
            shown_thumb: None,
            thumb: None,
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
        let offline = self.offline.clone();
        self.preparing = Load::start(ctx, move || prepare(&offline, req));
    }

    fn begin(&mut self, p: Prepared) {
        let source_id = p.source.id.clone().unwrap_or_else(|| p.item.id.clone());
        let trickplay = p.item.preview(&source_id).map(|(width, t)| (width, t.clone()));

        let (aid, sid) = if p.transcoding { ("auto".into(), "no".into()) } else { default_tracks(&p.source) };
        let loaded_before = self.mpv.state().loaded;
        // A file on this PC needs no cache, except if its folder is on a network, which mpv sees.
        let (cache, ahead) = if p.local { ("auto", "10") } else { ("yes", "60") };
        self.mpv.load(&p.url, self.group.is_some(), &[
            ("start", &format!("{:.3}", p.start)),
            ("aid", &aid),
            ("sid", &sid),
            ("cache", cache),
            ("demuxer-readahead-secs", ahead),
        ]);

        // What was found belongs to the item before.
        self.found = Load::default();
        self.adding = Load::default();
        self.queue = p.queue;
        self.sheets.clear();
        self.thumb = None;
        self.pending_seek = None;
        self.menu = None;
        self.current = Some(Current {
            subs_added_for: loaded_before,
            item: p.item,
            source: p.source,
            session: p.session,
            transcoding: p.transcoding,
            local: p.local,
            start: p.start,
            segments: p.segments,
            trickplay,
            reported_start: false,
            opened: Instant::now(),
        });
    }

    /// Shifts the subtitles, by a tenth of a second at the least.
    fn delay_subtitles(&mut self, by: f64) {
        self.subtitle_delay = ((self.subtitle_delay + by) * 10.0).round() / 10.0;
        self.mpv.set("sub-delay", &format!("{:.1}", self.subtitle_delay));
    }

    fn find_subtitles(&mut self, ctx: &egui::Context) {
        let Some(cur) = &self.current else { return };
        let (client, item, language) =
            (self.client.clone(), cur.item.id.clone(), self.settings.subtitle_language.clone());
        self.found = Load::start(ctx, move || client.find_subtitles(&item, &language));
        self.open_menu(Menu::FindSubtitles);
    }

    fn add_subtitles(&mut self, ctx: &egui::Context, id: String) {
        let Some(cur) = &self.current else { return };
        let (client, item, source) = (self.client.clone(), cur.item.id.clone(), cur.source.clone());
        self.adding = Load::start(ctx, move || client.add_subtitles(&item, &source, &id));
    }

    /// Shows subtitles that were just added to the file.
    fn subtitles_arrived(&mut self, ctx: &egui::Context) {
        if let Some(e) = self.adding.error.take() {
            return self.say(e);
        }
        let Some((source, new)) = self.adding.value.take() else { return };
        self.delay_subtitles(-self.subtitle_delay);
        self.chose_tracks = Some(Instant::now());
        let Some(cur) = &mut self.current else { return };
        if cur.transcoding {
            // The server may be drawing others into the picture.
            return self.restart(ctx, true, None, Some(new));
        }
        // The new file changes the numbers of the tracks after it.
        let old = std::mem::replace(&mut cur.source, source);
        cur.source.default_audio_stream_index = same_track(&old, &cur.source, old.default_audio_stream_index);
        cur.source.default_subtitle_stream_index = Some(new);
        if let Some((m, url)) = external_subtitles(&cur.source, false).find(|(m, _)| m.index == new) {
            let language = m.language.as_deref().unwrap_or("");
            self.mpv.command(&["sub-add", &self.client.absolute(url), "select", external_title(m), language]);
        }
        self.say("Subtitles added".into());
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

    /// Puts what was changed in the menus into the app's settings.
    pub fn keep_choices(&self, settings: &mut Settings) {
        settings.volume = self.volume;
        settings.max_bitrate = self.settings.max_bitrate;
        settings.subtitle_language.clone_from(&self.settings.subtitle_language);
        settings.rtx_frames = self.settings.rtx_frames;
        settings.rtx_model = self.settings.rtx_model;
        settings.rtx_rife = self.settings.rtx_rife;
        settings.rtx_hdr = self.settings.rtx_hdr;
        settings.rtx_rates = self.settings.rtx_rates;
    }

    /// What another device needs to go on from here: the item, position and tracks.
    pub fn hand_over(&self) -> Option<(Item, f64, TrackChoice)> {
        let cur = self.current.as_ref()?;
        let s = self.mpv.state();
        let position = if s.started { self.position(s.time) } else { cur.start };
        Some((cur.item.clone(), position, chosen_tracks(cur, &s.tracks)))
    }

    /// Whether another item is on its way, so the old status can stay until then.
    pub fn is_switching(&self) -> bool {
        self.current.as_ref().is_none_or(|c| !c.reported_start)
    }

    /// Reports the end of the current item, if one is playing.
    fn finish_current(&mut self) {
        let cut_off = self.cut_off(&self.mpv.state()).is_some();
        if let Some(cur) = self.current.take()
            && cur.reported_start
        {
            let s = self.mpv.state().clone();
            let position = if s.ended == Some(Ended::Finished) && !cut_off { s.duration.max(s.time) } else { self.position(s.time) };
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
        self.delay_subtitles(-self.subtitle_delay);
        self.queue.remove(0);
        self.tried_transcoding = false;
        self.cut_at = None;
        self.reconnect = None;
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
        self.delay_subtitles(-self.subtitle_delay);
        self.tried_transcoding = false;
        self.cut_at = None;
        self.reconnect = None;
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
        let s = self.mpv.state().clone();
        let position = if s.started { self.position(s.time) } else { cur.start };
        let (audio_now, subtitle_now) = selected_streams(&cur.source, cur.transcoding, &s.tracks);
        let req = OpenRequest {
            item: cur.item.clone(),
            queue: Some(self.queue.clone()),
            start: Some(position),
            max_bitrate: self.settings.max_bitrate,
            force_transcode: transcode,
            source: cur.source.id.clone(),
            audio: audio.or(audio_now),
            subtitle: subtitle.or(subtitle_now),
            choice: TrackChoice::default(),
        };
        // After what the user chose, an error is better than waiting.
        let broke = s.started && s.ended.is_some() && !cur.local;
        self.reconnect = broke.then(|| Reconnect { request: req.clone(), since: Instant::now(), failed: None });
        self.finish_current();
        self.request(ctx, req);
    }

    /// Runs even while the window is minimised, so playback continues and progress
    /// keeps being saved.
    pub fn tick(&mut self, ctx: &egui::Context) -> Outcome {
        self.mpv.pass_input_through();
        if self.preparing.poll() {
            if let Some(p) = self.preparing.value.take() {
                self.reconnect = None;
                self.begin(p);
            } else if let Some(e) = self.preparing.error.take() {
                match &mut self.reconnect {
                    Some(r) if unreachable(&e) && r.since.elapsed() < RECONNECT_FOR => r.failed = Some(Instant::now()),
                    _ => return Outcome::Failed(e),
                }
                self.say("The connection to your server broke. Trying again…".into());
            }
        }
        if let Some(r) = &mut self.reconnect
            && r.failed.take_if(|at| at.elapsed() >= RECONNECT_EVERY).is_some()
        {
            let request = r.request.clone();
            self.request(ctx, request);
        }
        if self.adding.poll() {
            self.subtitles_arrived(ctx);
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

        // mpv takes a moment to switch, and at the end it has no tracks any more.
        let switched = self.chose_tracks.is_some_and(|at| at.elapsed() > Duration::from_millis(700));
        if switched
            && s.started
            && s.ended.is_none()
            && !s.tracks.is_empty()
            && let Some(cur) = &self.current
        {
            self.choice = chosen_tracks(cur, &s.tracks);
            self.chose_tracks = None;
        }

        let cut_off = self.cut_off(&s);
        // A server that never sends a playable stream produces no error by itself.
        let stalled = !s.started && self.current.as_ref().is_some_and(|c| c.opened.elapsed() > START_LIMIT);
        let ended = match s.ended {
            None if stalled => Some(Ended::Failed("the server didn't send any video".into())),
            ended => ended,
        };
        match ended {
            Some(Ended::Finished) if cut_off.is_some() => {
                // Not over, so it must neither count as watched nor be followed by the next one.
                let transcoding = self.current.as_ref().is_some_and(|c| c.transcoding);
                self.restart(ctx, transcoding, None, None);
                self.cut_at = cut_off;
            }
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

    /// Where a video would have stopped long before its end, which means that the connection to
    /// the server broke. Twice at the same place, it is the file that ends there.
    fn cut_off(&self, s: &State) -> Option<f64> {
        let cur = self.current.as_ref().filter(|c| !c.local)?;
        let at = if s.started { s.time } else { cur.start };
        ends_too_soon(at, s.duration, self.cut_at).then_some(at)
    }

    /// Ends the session and returns the final progress report, which is still being sent.
    pub fn close(mut self, ctx: &egui::Context) -> Reported {
        self.finish_current();
        self.leave_mini(ctx);
        if self.entered_fullscreen && self.fullscreen {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
        self.reporter.finish()
    }
}

fn ends_too_soon(time: f64, duration: f64, before: Option<f64>) -> bool {
    let left = duration - time;
    left > 60.0 && left > duration * 0.05 && before.is_none_or(|at| (time - at).abs() > 10.0)
}

fn report_body(cur: &Current, position: f64, s: &State, volume: f64, muted: bool) -> Value {
    // The server remembers them for the next time.
    let (audio, subtitle) = selected_streams(&cur.source, cur.transcoding, &s.tracks);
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
        "AudioStreamIndex": audio,
        "SubtitleStreamIndex": subtitle,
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

/// The tracks that are on now, to find the same in another file.
fn chosen_tracks(cur: &Current, tracks: &[Track]) -> TrackChoice {
    let (audio, subtitle) = selected_streams(&cur.source, cur.transcoding, tracks);
    let stream = |index: Option<i64>| cur.source.media_streams.iter().find(|m| Some(m.index) == index).cloned();
    TrackChoice {
        audio: stream(audio),
        subtitle: match subtitle {
            Some(-1) => Some(SubtitleChoice::Off),
            _ => stream(subtitle).map(|m| SubtitleChoice::Track(Box::new(m))),
        },
    }
}

/// The number in `now` of an audio track of the file that had number `index` in `old`.
fn same_track(old: &MediaSource, now: &MediaSource, index: Option<i64>) -> Option<i64> {
    let audio = |s: &MediaSource| {
        s.media_streams.iter().filter(|m| m.kind == "Audio" && !m.is_external).map(|m| m.index).collect::<Vec<_>>()
    };
    let n = audio(old).iter().position(|i| Some(*i) == index)?;
    audio(now).get(n).copied()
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

impl MenuRow {
    /// A row that opens something or only says something.
    fn plain(label: impl Into<String>, action: MenuAction) -> Self {
        Self { label: label.into(), detail: String::new(), selected: false, action }
    }
}

#[derive(Clone)]
enum MenuAction {
    Set(&'static str, String),
    ServerAudio(i64),
    ServerSubtitle(i64),
    Quality(i64),
    Rtx(rtx_menu::Choice),
    Device(Box<Device>),
    Open(Menu),
    Next,
    Stats,
    FindSubtitles,
    AddSubtitles(String),
    Language(&'static str),
    /// Has buttons to change the value.
    Delay,
    Nothing,
}

/// The buttons that shift subtitles, in seconds.
const DELAYS: [(f64, &str); 4] =
    [(-1.0, icon::CARET_DOUBLE_LEFT), (-0.1, icon::CARET_LEFT), (0.1, icon::CARET_RIGHT), (1.0, icon::CARET_DOUBLE_RIGHT)];

pub fn format_time(secs: f64) -> String {
    let t = secs.max(0.0) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Whether holding a key does it again and again. What switches something would only flicker.
fn repeats(key: Key) -> bool {
    use Key::*;
    matches!(key, ArrowUp | ArrowDown | ArrowLeft | ArrowRight | J | L | Z | X)
}

fn delay_text(delay: f64) -> String {
    match delay {
        d if d > 0.0 => format!("{d:.1} s later"),
        d if d < 0.0 => format!("{:.1} s earlier", -d),
        _ => "On time".into(),
    }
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
        let known = self.mpv.state().duration;
        // Without a length from the file, the server knows it. A few videos have none at all.
        let duration = if known > 0.0 { known } else { self.current.as_ref().map_or(0.0, |c| c.item.runtime_secs()) };
        let t = if duration > 0.0 { t.clamp(0.0, (duration - 0.5).max(0.0)) } else { t.max(0.0) };
        self.pending_seek = Some((t, Instant::now()));
        self.mpv.command(&["seek", &format!("{t:.3}"), "absolute"]);
    }

    fn skip(&mut self, delta: f64) {
        let s = self.mpv.state().clone();
        if !s.started {
            // It isn't where it starts yet, and would go to the beginning.
            return;
        }
        // Repeated presses add up even before mpv has caught up.
        let from = self.position(s.time);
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

    /// Shrinks the window to the picture and keeps it above other apps.
    fn enter_mini(&mut self, ctx: &egui::Context) {
        let mut before = Placement::now(ctx);
        if self.fullscreen {
            before = self.windowed.unwrap_or(before);
            self.toggle_fullscreen(ctx);
        }
        self.close_menu();
        self.show_stats = false;
        self.mini = Some(Mini { before, pressed: None });
        let v = &self.mpv.state().video;
        let shape = if v.w > 0 && v.h > 0 { (v.h as f32 / v.w as f32).clamp(0.4, 1.2) } else { 9.0 / 16.0 };
        let size = vec2(MINI_WIDTH, (MINI_WIDTH * shape).round());
        if before.maximized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(false));
        }
        for command in [
            ViewportCommand::Decorations(false),
            ViewportCommand::WindowLevel(egui::WindowLevel::AlwaysOnTop),
            ViewportCommand::MinInnerSize(vec2(240.0, 120.0)),
            ViewportCommand::InnerSize(size),
        ] {
            ctx.send_viewport_cmd(command);
        }
        // In the corner of the old window, which is on the right screen for sure.
        ctx.send_viewport_cmd(ViewportCommand::OuterPosition(before.rect.max - size - vec2(24.0, 24.0)));
    }

    fn leave_mini(&mut self, ctx: &egui::Context) {
        let Some(mini) = self.mini.take() else { return };
        for command in [
            ViewportCommand::WindowLevel(egui::WindowLevel::Normal),
            ViewportCommand::Decorations(true),
            ViewportCommand::InnerSize(mini.before.rect.size()),
            ViewportCommand::OuterPosition(mini.before.rect.min),
            ViewportCommand::MinInnerSize(crate::MIN_SIZE.into()),
        ] {
            ctx.send_viewport_cmd(command);
        }
        if mini.before.maximized {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
        }
    }

    fn toggle_mini(&mut self, ctx: &egui::Context) {
        if self.mini.is_some() { self.leave_mini(ctx) } else { self.enter_mini(ctx) }
    }

    /// Whether the app is in couch mode, and what is used instead of the mouse.
    pub fn set_couch(&mut self, couch: &Couch) {
        (self.couch, self.without_mouse, self.by_gamepad) = (couch.on, couch.is_leading(), couch.by_gamepad());
    }

    /// Whether this is an intro or something else that can be skipped.
    pub fn can_skip(&self) -> bool {
        self.skip_button(&self.mpv.state(), Vec2::ZERO, 1.0).is_some()
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.leave_mini(ctx);
        if !self.fullscreen {
            self.windowed = Some(Placement::now(ctx));
        }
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
                    egui::Event::Key { key, pressed: true, repeat, modifiers, .. }
                        if !modifiers.ctrl && !modifiers.alt && (!repeat || repeats(*key)) =>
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
                Key::ArrowUp | Key::ArrowDown if self.menu.is_some() => {
                    let down = key == Key::ArrowDown;
                    // Drawing keeps this within the menu.
                    self.menu_row = Some(match self.menu_row {
                        Some(n) if down => n + 1,
                        Some(n) => n.saturating_sub(1),
                        None => self.menu_scroll,
                    });
                }
                Key::ArrowLeft if self.menu_row.is_some() => self.menu_step = -0.1,
                Key::ArrowRight if self.menu_row.is_some() => self.menu_step = 0.1,
                Key::Enter if self.menu_row.is_some() => self.menu_enter = true,
                Key::Enter => self.toggle_pause(),
                Key::Z => self.nudge_subtitles(-0.1),
                Key::X => self.nudge_subtitles(0.1),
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
                Key::P => self.toggle_mini(ctx),
                // The mini player has no room for these.
                Key::I | Key::A | Key::C | Key::Q | Key::R if self.mini.is_some() => {}
                Key::I => self.show_stats = !self.show_stats,
                Key::A => self.toggle_menu(Menu::Audio),
                Key::C => self.toggle_menu(Menu::Subtitles),
                Key::Q => self.toggle_menu(Menu::Quality),
                Key::R if cfg!(windows) => self.toggle_menu(Menu::Rtx),
                Key::O if self.mini.is_none() => self.toggle_menu(Menu::All),
                Key::N => {
                    self.play_next(ctx);
                }
                Key::S => {
                    let s = self.mpv.state().clone();
                    match self.skip_button(&s, Vec2::ZERO, 1.0) {
                        Some((_, _, Some(end))) => self.seek_to(end),
                        Some(_) => drop(self.play_next(ctx)),
                        None => {}
                    }
                }
                Key::Escape | Key::Backspace if self.menu.is_some() => self.close_menu(),
                Key::Escape if self.mini.is_some() => self.leave_mini(ctx),
                Key::Escape if self.fullscreen && !self.couch => self.toggle_fullscreen(ctx),
                Key::Escape | Key::Backspace | Key::BrowserBack => self.wants_close = true,
                _ => show = false,
            }
            if show {
                self.last_activity = ctx.input(|i| i.time);
            }
        }
    }

    fn nudge_subtitles(&mut self, by: f64) {
        self.delay_subtitles(by);
        self.say(format!("Subtitles {}", delay_text(self.subtitle_delay)));
    }

    fn toggle_menu(&mut self, menu: Menu) {
        if self.menu == Some(menu) {
            self.close_menu();
        } else {
            self.open_menu(menu);
        }
    }

    fn open_menu(&mut self, menu: Menu) {
        self.menu = Some(menu);
        self.menu_scroll = 0;
        self.pick_row = self.without_mouse || self.menu_row.is_some();
        self.menu_row = None;
    }

    fn close_menu(&mut self) {
        self.menu = None;
        self.menu_row = None;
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
            self.menu_row = None;
        }

        let s = self.mpv.state().clone();
        if let Some((target, at)) = self.pending_seek
            && at.elapsed() > Duration::from_millis(150)
            && !s.seeking
            && (s.time - target).abs() < 15.0
        {
            self.pending_seek = None;
        }

        self.enhance(&s);

        let loading = !s.started || self.preparing.is_loading() || self.reconnect.is_some();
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
        if self.mini.is_some() {
            self.draw_mini(&ctx, &mut canvas, &s, &pointer, size, ppp, wheel, visible);
        } else if opacity > 0.0 {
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
        if self.settings.rtx_rates && self.mini.is_none() {
            self.draw_rates(&mut canvas, &s, size, k);
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        if self.show_stats {
            self.draw_stats(&mut canvas, &s, k);
        }
        self.message.take_if(|(_, since)| since.elapsed() > Duration::from_secs(4));
        let note = self.group.and_then(|g| g.note);
        if let Some(text) = self.message.as_ref().map(|m| m.0.as_str()).or(note) {
            let width = text.chars().count() as f32 * 8.4 * k + 44.0 * k;
            let area = rect((size.x - width) / 2.0, 84.0 * k, width, 40.0 * k);
            canvas.rect(area, 20.0 * k, theme::panel_hex(), 0.9);
            canvas.text(area.center(), Align::Center, 15.0 * k, true, WHITE, 1.0, text);
        }
        self.present(canvas.finish(), size);
    }

    fn hdr_screen(&self) -> bool {
        // Asking Windows takes a moment, so not for every frame.
        let (mut on, at) = self.hdr_seen.get();
        if at.is_none_or(|at| at.elapsed() > Duration::from_secs(2)) {
            on = self.settings.hdr_output && hdr_is_on(self.window);
            self.hdr_seen.set((on, Some(Instant::now())));
        }
        on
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

    /// The mini player: a few controls over a picture that moves the window.
    #[allow(clippy::too_many_arguments)]
    fn draw_mini(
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
        if wheel != 0.0 {
            self.set_volume(self.volume + 5.0 * wheel.signum() as f64);
        }
        // Without a frame, the edges have to be made to resize the window.
        let edge = ptr.pos.filter(|_| self.dragging_seek.is_none()).and_then(|p| resize_edge(p, size, 7.0 * k));
        if let Some((direction, cursor)) = edge {
            ctx.set_cursor_icon(cursor);
            if ptr.pressed {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
            }
        }
        c.shadow(rect(-60.0 * k, -50.0 * k, size.x + 120.0 * k, 80.0 * k), 0, 0.7, 26.0 * k);
        c.shadow(rect(-60.0 * k, size.y - 34.0 * k, size.x + 120.0 * k, 90.0 * k), 0, 0.8, 26.0 * k);
        let middle = (size / 2.0).to_pos2();
        let buttons = [
            (pos2(24.0 * k, 24.0 * k), 34.0, icon::ARROWS_OUT_SIMPLE),
            (pos2(size.x - 24.0 * k, 24.0 * k), 34.0, icon::X),
            (middle - vec2(64.0 * k, 0.0), 42.0, icon::CLOCK_COUNTER_CLOCKWISE),
            (middle, 58.0, if s.paused { icon::PLAY } else { icon::PAUSE }),
            (middle + vec2(64.0 * k, 0.0), 42.0, icon::CLOCK_CLOCKWISE),
        ];
        let mut hit = None;
        let mut handled = edge.is_some() || self.skip_button_hit(s, ptr, size, k * 0.7);
        for (n, (at, d, glyph)) in buttons.into_iter().enumerate() {
            let over = interactive && edge.is_none() && ptr.over(Rect::from_center_size(at, Vec2::splat(d * k)));
            c.circle(at, d * k / 2.0, 0, if over { 0.75 } else { 0.45 });
            c.icon(at, d * 0.52 * k, glyph, n == 3, WHITE, 0.95);
            handled |= over;
            if over && ptr.clicked {
                hit = Some(n);
            }
        }

        let bar = rect(14.0 * k, size.y - 16.0 * k, size.x - 28.0 * k, 4.0 * k);
        let over_bar = interactive && s.duration > 0.0 && edge.is_none() && ptr.over(bar.expand2(vec2(4.0, 8.0) * k));
        let at = ptr.pos.map(|p| ((p.x - bar.min.x) / bar.width()).clamp(0.0, 1.0) as f64 * s.duration);
        if over_bar && ptr.pressed {
            self.dragging_seek = at;
        }
        if let (Some(_), Some(t)) = (self.dragging_seek, at) {
            handled = true;
            self.dragging_seek = ptr.down.then_some(t);
            if !ptr.down {
                self.seek_to(t);
            }
        }
        handled |= over_bar;
        let shown = self.dragging_seek.unwrap_or_else(|| self.position(s.time));
        let part = if s.duration > 0.0 { (shown / s.duration).clamp(0.0, 1.0) as f32 } else { 0.0 };
        c.rect(bar, 2.0 * k, WHITE, 0.3);
        c.rect(rect(bar.min.x, bar.min.y, bar.width() * part, bar.height()), 2.0 * k, theme::accent_hex(), 1.0);

        match hit {
            Some(0) => self.leave_mini(ctx),
            Some(1) => self.wants_close = true,
            Some(2) => self.skip(-10.0),
            Some(3) => self.toggle_pause(),
            Some(4) => self.skip(10.0),
            _ => {}
        }
        let Some(mini) = &mut self.mini else { return };
        if ptr.pressed {
            mini.pressed = ptr.pos.filter(|_| !handled);
        }
        if let (Some(from), Some(now)) = (mini.pressed, ptr.pos) {
            if ptr.double_clicked {
                self.leave_mini(ctx);
            } else if ptr.clicked {
                mini.pressed = None;
                self.toggle_pause();
            } else if from.distance(now) > 4.0 * k {
                mini.pressed = None;
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        }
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
            (8, "", self.menu.is_some_and(Menu::is_rtx) || self.enhances()),
            (3, icon::SUBTITLES, matches!(self.menu, Some(Menu::Subtitles | Menu::FindSubtitles | Menu::Languages))),
            (4, icon::WAVEFORM, self.menu == Some(Menu::Audio)),
            (7, icon::PICTURE_IN_PICTURE, false),
            (6, icon::SCREENCAST, self.menu == Some(Menu::Devices)),
        ] {
            // The group sets the speed, and can't follow to another device.
            if self.group.is_some() && matches!(n, 2 | 6) || n == 8 && !cfg!(windows) {
                continue;
            }
            if n == 8 {
                right -= 4.0 * k;
                let colour = if active { theme::accent_hex() } else { WHITE };
                let label = if crate::rtx::card().is_rtx() { "RTX" } else { "AI" };
                c.text(pos2(right, y), Align::Center, 14.0 * k, true, colour, 0.95, label);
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
            Some(7) => self.enter_mini(ctx),
            Some(8) => self.toggle_menu(Menu::Rtx),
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
                    self.close_menu();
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
        c.rect(pill, 13.0 * k, theme::panel_hex(), 0.92);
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
        // Each takes about 20 MB, and a long film has dozens.
        self.sheets.retain(|n, _| n.abs_diff(sheet) <= 1);
        let load = self.sheets.entry(sheet).or_default();
        if load.is_idle() {
            let (client, saved) = (self.client.clone(), self.offline.sheet(&cur.item.id, *width, sheet));
            load.look_up(ctx, move || {
                let bytes = saved.map_or_else(|| client.get_bytes(&url), Ok)?;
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
        let pixels = match &self.thumb {
            Some((n, width, pixels)) if (*n, *width) == (index, out_w) => pixels.clone(),
            _ => {
                let crop = image::imageops::crop_imm(img, cx, cy, tp.width, tp.height).to_image();
                let mut pixels =
                    image::imageops::resize(&crop, out_w, out_h, image::imageops::FilterType::Triangle).into_raw();
                for px in pixels.as_chunks_mut::<4>().0 {
                    px.swap(0, 2); // mpv wants BGRA
                }
                Arc::new(pixels)
            }
        };
        self.thumb = Some((index, out_w, pixels.clone()));
        self.mpv.show_pixels(pixels, [left, top], [out_w, out_h]);
        self.shown_thumb = Some((index, left, top));
    }

    fn hide_thumb(&mut self) {
        if self.shown_thumb.take().is_some() {
            self.mpv.hide_pixels();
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
            // The best there is, so there is nothing to choose.
            Menu::Quality if cur.local => {
                let label = match cur.source.bitrate {
                    Some(file) if file > 0 => format!("Copy on this PC ({})", format_bitrate(file)),
                    _ => "Copy on this PC".into(),
                };
                let copy = MenuRow { label, detail: String::new(), selected: true, action: MenuAction::Nothing };
                vec![copy]
            }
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
            Menu::All => {
                let open = |label: &str, menu| MenuRow::plain(label, MenuAction::Open(menu));
                let mut rows = vec![open("Subtitles", Menu::Subtitles), open("Sound", Menu::Audio)];
                rows.push(open("Quality", Menu::Quality));
                if cfg!(windows) {
                    rows.push(open(rtx_menu::title(), Menu::Rtx));
                }
                if self.group.is_none() {
                    rows.push(open("Speed", Menu::Speed));
                }
                if self.has_next() {
                    rows.push(MenuRow::plain("Next", MenuAction::Next));
                }
                rows.push(MenuRow::plain("Technical details", MenuAction::Stats));
                rows
            }
            Menu::Rtx | Menu::RtxFrames | Menu::RtxFiles => self.rtx_rows(menu, s),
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
                // Those in the picture can't move on their own.
                if any && !burned {
                    rows.push(MenuRow { detail: delay_text(self.subtitle_delay), ..MenuRow::plain("Timing", MenuAction::Delay) });
                }
                let adding = self.adding.is_loading();
                rows.push(if adding {
                    MenuRow::plain("Getting subtitles…", MenuAction::Nothing)
                } else {
                    MenuRow::plain("Search for more…", MenuAction::FindSubtitles)
                });
                rows
            }
            Menu::Languages => LANGUAGES
                .iter()
                .map(|(code, name)| MenuRow {
                    selected: *code == self.settings.subtitle_language,
                    ..MenuRow::plain(*name, MenuAction::Language(code))
                })
                .collect(),
            Menu::FindSubtitles => {
                let language = LANGUAGES.iter().find(|l| l.0 == self.settings.subtitle_language);
                let language = language.map_or(self.settings.subtitle_language.as_str(), |l| l.1);
                let mut rows = vec![MenuRow::plain(format!("Language: {language}"), MenuAction::Open(Menu::Languages))];
                match (&self.found.value, &self.found.error) {
                    (Some(found), _) if !found.is_empty() => rows.extend(found.iter().map(|f| MenuRow {
                        detail: match (f.is_hash_match, f.download_count) {
                            (Some(true), _) => "Best fit".into(),
                            (_, Some(n)) if n >= 1000 => format!("{}k", n / 1000),
                            (_, Some(n)) if n > 0 => n.to_string(),
                            _ => String::new(),
                        },
                        ..MenuRow::plain(f.name.clone().unwrap_or_default(), MenuAction::AddSubtitles(f.id.clone()))
                    })),
                    (Some(_), _) => {
                        rows.push(MenuRow::plain("Nothing found", MenuAction::Nothing));
                        let hint = "Your server needs a subtitle plugin, such as Open Subtitles";
                        rows.push(MenuRow::plain(hint, MenuAction::Nothing));
                    }
                    (_, Some(e)) => rows.push(MenuRow::plain(e, MenuAction::Nothing)),
                    _ => rows.push(MenuRow::plain("Searching…", MenuAction::Nothing)),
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
            Menu::Quality => 250.0,
            Menu::Rtx | Menu::RtxFrames | Menu::RtxFiles => 420.0,
            Menu::Devices => 280.0,
            Menu::Audio | Menu::Subtitles => 400.0,
            Menu::FindSubtitles => 560.0,
            Menu::Languages => 230.0,
            Menu::All => 300.0,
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
        self.found.poll();
        let rows = self.menu_rows(menu, s);
        let visible = ((area.height() - 16.0 * k) / (Self::MENU_ROW * k)).round() as usize;
        let max_scroll = rows.len().saturating_sub(visible);
        if wheel > 0.0 {
            self.menu_scroll = self.menu_scroll.saturating_sub(1);
        } else if wheel < 0.0 {
            self.menu_scroll += 1;
        }
        let (enter, step) = (std::mem::take(&mut self.menu_enter), std::mem::take(&mut self.menu_step));
        if std::mem::take(&mut self.pick_row) {
            self.menu_row = Some(rows.iter().position(|r| r.selected).unwrap_or(0));
        }
        if let Some(row) = &mut self.menu_row {
            *row = (*row).min(rows.len().saturating_sub(1));
            self.menu_scroll = self.menu_scroll.clamp((*row + 1).saturating_sub(visible), *row);
        }
        self.menu_scroll = self.menu_scroll.min(max_scroll);

        c.rect(area, 14.0 * k, theme::panel_hex(), 0.95);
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
        let mut delay = 0.0;
        for (n, row) in rows.iter().skip(self.menu_scroll).take(visible).enumerate() {
            let y = area.min.y + 8.0 * k + n as f32 * Self::MENU_ROW * k;
            let r = rect(area.min.x + 8.0 * k, y, area.width() - 16.0 * k, Self::MENU_ROW * k);
            let picked = self.menu_row == Some(n + self.menu_scroll);
            let inert = matches!(row.action, MenuAction::Nothing);
            if !inert && (picked || self.menu_row.is_none() && ptr.over(r)) {
                c.rect(r, 8.0 * k, WHITE, 0.1);
                if picked && enter || ptr.over(r) && ptr.clicked {
                    chosen = Some(row.action.clone());
                }
            }
            if matches!(row.action, MenuAction::Delay) {
                delay = if picked { step } else { delay };
                c.text(pos2(r.min.x + 34.0 * k, r.center().y), Align::Left, 14.0 * k, false, WHITE, 0.85, &row.label);
                let value = pos2(r.max.x - 120.0 * k, r.center().y);
                c.text(value, Align::Center, 13.0 * k, true, WHITE, 0.95, &row.detail);
                for ((by, glyph), x) in DELAYS.iter().zip([-226.0, -196.0, -44.0, -14.0]) {
                    let at = pos2(r.max.x + x * k, r.center().y);
                    let over = ptr.over(Rect::from_center_size(at, Vec2::splat(30.0 * k)));
                    if over {
                        c.circle(at, 14.0 * k, WHITE, 0.16);
                        delay = if ptr.clicked { *by } else { delay };
                    }
                    c.icon(at, 15.0 * k, glyph, false, WHITE, 0.9);
                }
                continue;
            }
            if row.selected {
                c.icon(pos2(r.min.x + 16.0 * k, r.center().y), 16.0 * k, icon::CHECK, false, theme::accent_hex(), 1.0);
            }
            let detail_w = if row.detail.is_empty() { 0.0 } else { (row.detail.chars().count() as f32 * 7.0).max(66.0) * k };
            let label = ellipsize(&row.label, 14.0 * k, r.width() - 48.0 * k - detail_w);
            let alpha = if row.selected { 1.0 } else if inert { 0.55 } else { 0.85 };
            c.text(pos2(r.min.x + 34.0 * k, r.center().y), Align::Left, 14.0 * k, row.selected, WHITE, alpha, &label);
            if !row.detail.is_empty() {
                let at = pos2(r.max.x - 10.0 * k, r.center().y);
                c.text(at, Align::Right, 12.0 * k, false, WHITE, 0.6, &ellipsize(&row.detail, 12.0 * k, detail_w));
            }
        }
        if max_scroll > 0 {
            let track_h = area.height() - 24.0 * k;
            let bar_h = track_h * visible as f32 / rows.len() as f32;
            let at = (track_h - bar_h) * self.menu_scroll as f32 / max_scroll as f32;
            c.rect(rect(area.max.x - 6.0 * k, area.min.y + 12.0 * k + at, 3.0 * k, bar_h), 1.5 * k, WHITE, 0.35);
        }
        if delay != 0.0 {
            self.delay_subtitles(delay);
        }
        if let Some(action) = chosen.filter(|a| !matches!(a, MenuAction::Delay)) {
            // Switches leave the menu open.
            if !matches!(action, MenuAction::Rtx(_)) {
                self.close_menu();
            }
            if matches!(action, MenuAction::Set("aid" | "sid", _) | MenuAction::ServerAudio(_) | MenuAction::ServerSubtitle(_)) {
                self.chose_tracks = Some(Instant::now());
            }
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
                MenuAction::Rtx(choice) => self.choose_rtx(ctx, choice),
                MenuAction::Device(device) => self.cast_to = Some(*device),
                MenuAction::Open(menu) => self.open_menu(menu),
                MenuAction::Next => {
                    self.play_next(ctx);
                }
                MenuAction::Stats => self.show_stats ^= true,
                MenuAction::FindSubtitles => self.find_subtitles(ctx),
                MenuAction::Language(code) => {
                    self.settings.subtitle_language = code.into();
                    self.find_subtitles(ctx);
                }
                MenuAction::AddSubtitles(id) => {
                    self.add_subtitles(ctx, id);
                    self.say("Getting subtitles…".into());
                }
                MenuAction::Delay | MenuAction::Nothing => {}
            }
        }
    }

    // ------------------------------------------------------- skip and stats

    fn skip_button(&self, s: &State, size: Vec2, k: f32) -> Option<(Rect, &'static str, Option<f64>)> {
        if !s.started || self.menu.is_some() || self.dragging_seek.is_some() || self.preparing.is_loading() || self.reconnect.is_some() {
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
        let text = if self.by_gamepad { format!("{label}  (Y)") } else { label.into() };
        c.rect(r, 10.0 * k, WHITE, if hover { 1.0 } else { 0.9 });
        c.text(r.center(), Align::Center, 15.0 * k, true, 0x111319, 1.0, &text);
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
            ("Playback", match (cur.local, cur.transcoding) {
                (true, _) => "Copy on this PC",
                (_, true) => "Converted by the server",
                _ => "Original file",
            }
            .to_owned()),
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
            (if crate::rtx::card().is_rtx() { "RTX" } else { "Enhanced" }, self.rtx_text(s)),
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
        c.rect(area, 14.0 * k, theme::panel_hex(), 0.9);
        for (n, (name, value)) in lines.iter().enumerate() {
            let y = area.min.y + (24.0 + n as f32 * 23.0) * k;
            c.text(pos2(area.min.x + 18.0 * k, y), Align::Left, 13.0 * k, false, WHITE, 0.55, name);
            let value = ellipsize(value, 13.0 * k, 350.0 * k);
            c.text(pos2(area.min.x + 110.0 * k, y), Align::Left, 13.0 * k, false, WHITE, 0.95, &value);
        }
    }
}

/// Which edge or corner of a window of `size` is within `reach` of `p`.
fn resize_edge(p: Pos2, size: Vec2, reach: f32) -> Option<(egui::ResizeDirection, CursorIcon)> {
    use egui::ResizeDirection as D;
    let (left, right) = (p.x < reach, p.x > size.x - reach);
    let (top, bottom) = (p.y < reach, p.y > size.y - reach);
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => (D::NorthWest, CursorIcon::ResizeNwSe),
        (_, true, _, true) => (D::SouthEast, CursorIcon::ResizeNwSe),
        (_, true, true, _) => (D::NorthEast, CursorIcon::ResizeNeSw),
        (true, _, _, true) => (D::SouthWest, CursorIcon::ResizeNeSw),
        (true, ..) => (D::West, CursorIcon::ResizeHorizontal),
        (_, true, ..) => (D::East, CursorIcon::ResizeHorizontal),
        (_, _, true, _) => (D::North, CursorIcon::ResizeVertical),
        (.., true) => (D::South, CursorIcon::ResizeVertical),
        _ => return None,
    })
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
    fn a_broken_connection_is_not_the_end_of_a_film() {
        let film = 7200.0;
        assert!(ends_too_soon(1800.0, film, None));
        assert!(!ends_too_soon(7199.0, film, None));
        // Credits that the file is a little short of, and a file that really ends there.
        assert!(!ends_too_soon(6900.0, film, None));
        assert!(!ends_too_soon(1800.0, film, Some(1801.0)));
        assert!(ends_too_soon(4000.0, film, Some(1800.0)));
        // A short clip, and a stream without a length.
        assert!(!ends_too_soon(20.0, 70.0, None));
        assert!(!ends_too_soon(500.0, 0.0, None));
    }

    #[test]
    fn holding_a_key_only_repeats_steps() {
        assert!([Key::ArrowLeft, Key::L, Key::Z].into_iter().all(repeats));
        assert!(![Key::Space, Key::F, Key::M, Key::N, Key::Enter, Key::Escape].into_iter().any(repeats));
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
