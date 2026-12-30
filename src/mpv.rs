//! Minimal bindings to libmpv, loaded at run time from the DLL next to the app.
//!
//! mpv renders into its own child window of the app window, which gives it the
//! native D3D11 path: zero-copy hardware decoding, HDR and Dolby Vision output.
//!
//! After start-up the UI thread only ever sends *asynchronous* commands and reads
//! `State`. A synchronous call could wait for mpv's window thread while that waits
//! for the UI thread, which would freeze the app.

use std::collections::VecDeque;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock};

use serde::Deserialize;

type Handle = *mut c_void;

const FORMAT_STRING: c_int = 1;
const FORMAT_FLAG: c_int = 3;
const FORMAT_DOUBLE: c_int = 5;

#[repr(C)]
struct Event {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

#[repr(C)]
struct EventProperty {
    name: *const c_char,
    format: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct EventEndFile {
    reason: c_int,
    error: c_int,
}

struct Api {
    client_api_version: unsafe extern "C" fn() -> std::ffi::c_ulong,
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    terminate_destroy: unsafe extern "C" fn(Handle),
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    command_async: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    observe_property: unsafe extern "C" fn(Handle, u64, *const c_char, c_int) -> c_int,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *mut Event,
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    _lib: libloading::Library,
}

/// Loads libmpv once. The first call takes a moment, so it is made from a
/// background thread at start-up.
fn api() -> Result<&'static Api, String> {
    static API: OnceLock<Result<Api, String>> = OnceLock::new();
    API.get_or_init(load_api).as_ref().map_err(Clone::clone)
}

pub fn preload() {
    std::thread::spawn(|| {
        let _ = api();
    });
}

fn load_api() -> Result<Api, String> {
    let names: &[&str] = if cfg!(windows) { &["libmpv-2.dll"] } else { &["libmpv.so.2", "libmpv.so"] };
    // Only the app's own folder is tried on Windows, so a stray DLL on PATH
    // can't be picked up.
    let mut paths: Vec<PathBuf> = vec![];
    if let Some(dir) = exe_dir() {
        paths.extend(names.iter().map(|n| dir.join(n)));
    }
    if !cfg!(windows) {
        paths.extend(names.iter().map(PathBuf::from));
    }
    let mut last = String::new();
    for path in paths {
        // SAFETY: libmpv's initialisers have no preconditions, and the symbol
        // types below match client.h of client API 2.x.
        unsafe {
            match libloading::Library::new(&path) {
                Ok(lib) => return bind(lib).map_err(|e| format!("The video player is damaged: {e}")),
                Err(e) => last = e.to_string(),
            }
        }
    }
    Err(format!("The video player (libmpv) is missing. Reinstall the app. ({last})"))
}

unsafe fn bind(lib: libloading::Library) -> Result<Api, libloading::Error> {
    unsafe {
        Ok(Api {
            client_api_version: *lib.get(b"mpv_client_api_version\0")?,
            create: *lib.get(b"mpv_create\0")?,
            initialize: *lib.get(b"mpv_initialize\0")?,
            terminate_destroy: *lib.get(b"mpv_terminate_destroy\0")?,
            set_option_string: *lib.get(b"mpv_set_option_string\0")?,
            command_async: *lib.get(b"mpv_command_async\0")?,
            observe_property: *lib.get(b"mpv_observe_property\0")?,
            wait_event: *lib.get(b"mpv_wait_event\0")?,
            error_string: *lib.get(b"mpv_error_string\0")?,
            _lib: lib,
        })
    }
}

pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(PathBuf::from)
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Track {
    pub id: i64,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub selected: bool,
    pub external: bool,
    pub albumart: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct VideoParams {
    pub w: i64,
    pub h: i64,
    pub pixelformat: Option<String>,
    pub hw_pixelformat: Option<String>,
    pub gamma: Option<String>,
    pub primaries: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ended {
    Finished,
    Failed(String),
}

/// What mpv last reported. Updated by the event thread.
#[derive(Clone, Debug, Default)]
pub struct State {
    pub time: f64,
    pub duration: f64,
    pub cache_time: f64,
    pub paused: bool,
    pub buffering: bool,
    pub seeking: bool,
    /// The first frame of the current file is on screen.
    pub started: bool,
    /// Counts loaded files; external subtitles are added on each change.
    pub loaded: u64,
    pub speed: f64,
    pub tracks: Vec<Track>,
    pub ended: Option<Ended>,
    pub video: VideoParams,
    /// After filters.
    pub picture: VideoParams,
    pub hwdec: String,
    pub video_codec: String,
    pub audio_codec: String,
    pub audio_out: String,
    pub dropped: String,
    pub fps: String,
    /// Frames per second after filters, by their times.
    pub filtered_fps: String,
    /// Of the screen.
    pub display_fps: String,
}

struct Ctx {
    handle: Handle,
    /// Set, under the lock, just before the handle is destroyed.
    closed: RwLock<bool>,
    /// Pixels that mpv may still be reading. They stay until it is gone, or others came after them.
    lent: Mutex<VecDeque<Arc<Vec<u8>>>>,
}
// SAFETY: libmpv documents its client API as thread-safe, and `closed` guards the
// end of the handle's life.
unsafe impl Send for Ctx {}
unsafe impl Sync for Ctx {}

pub struct Mpv {
    api: &'static Api,
    ctx: Arc<Ctx>,
    state: Arc<Mutex<State>>,
    #[cfg_attr(not(windows), allow(dead_code))]
    window: i64,
}

/// Observed properties whose changes need a redraw.
const FLAGS: [&str; 3] = ["pause", "paused-for-cache", "seeking"];
const NUMBERS: [&str; 4] = ["time-pos", "duration", "demuxer-cache-time", "speed"];
const STRINGS: [&str; 11] = [
    "track-list",
    "video-params",
    "video-out-params",
    "hwdec-current",
    "video-codec",
    "audio-codec",
    "audio-out-params",
    "frame-drop-count",
    "container-fps",
    "estimated-vf-fps",
    "display-fps",
];

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

impl Mpv {
    /// Starts mpv inside the native window `window`. `options` that this mpv build
    /// doesn't know are skipped.
    pub fn new(window: i64, options: &[(&str, String)], egui: &egui::Context) -> Result<Self, String> {
        let api = api()?;
        // SAFETY: `ctx` is checked for null, and stays valid until `Drop` passes it
        // to terminate_destroy, after which nothing uses it.
        unsafe {
            let ctx = (api.create)();
            if ctx.is_null() {
                return Err("The video player couldn't start".into());
            }
            (api.set_option_string)(ctx, c"wid".as_ptr(), cstr(&window.to_string()).as_ptr());
            for (name, value) in options {
                let code = (api.set_option_string)(ctx, cstr(name).as_ptr(), cstr(value).as_ptr());
                if code < 0 {
                    eprintln!("mpv option {name}={value}: {}", error_text(api, code));
                }
            }
            let code = (api.initialize)(ctx);
            if code < 0 {
                (api.terminate_destroy)(ctx);
                return Err(format!("The video player couldn't start: {}", error_text(api, code)));
            }
            for name in FLAGS {
                (api.observe_property)(ctx, 0, cstr(name).as_ptr(), FORMAT_FLAG);
            }
            for name in NUMBERS {
                (api.observe_property)(ctx, 0, cstr(name).as_ptr(), FORMAT_DOUBLE);
            }
            for name in STRINGS {
                (api.observe_property)(ctx, 0, cstr(name).as_ptr(), FORMAT_STRING);
            }
            let ctx = Arc::new(Ctx { handle: ctx, closed: RwLock::new(false), lent: Mutex::default() });
            let state = Arc::new(Mutex::new(State { speed: 1.0, ..Default::default() }));
            let (thread_ctx, thread_state, egui) = (ctx.clone(), state.clone(), egui.clone());
            std::thread::Builder::new()
                .name("mpv-events".into())
                .spawn(move || event_loop(api, thread_ctx, &thread_state, &egui))
                .map_err(|e| e.to_string())?;
            Ok(Self { api, ctx, state, window })
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Queues a command. Never blocks on playback.
    pub fn command(&self, args: &[&str]) {
        let closed = self.ctx.closed.read().unwrap();
        if *closed {
            return;
        }
        let owned: Vec<CString> = args.iter().map(|a| cstr(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        // SAFETY: `ptrs` is a null-terminated array of valid strings, which mpv
        // copies before returning. The read lock keeps the handle alive.
        unsafe { (self.api.command_async)(self.ctx.handle, 0, ptrs.as_ptr()) };
    }

    pub fn set(&self, name: &str, value: &str) {
        self.command(&["set", name, value]);
    }

    /// Shows pixels of `size` over the video at `at`, as overlay number 2.
    pub fn show_pixels(&self, pixels: Arc<Vec<u8>>, at: [i32; 2], size: [u32; 2]) {
        assert!(pixels.len() >= (size[0] * size[1] * 4) as usize);
        let [left, top] = at.map(|n| n.to_string());
        let [width, height] = size.map(|n| n.to_string());
        let (address, stride) = (format!("&{}", pixels.as_ptr() as usize), (size[0] * 4).to_string());
        // mpv copies them when it runs the command, a moment after it was queued.
        let mut lent = self.ctx.lent.lock().unwrap();
        lent.push_back(pixels);
        if lent.len() > 32 {
            lent.pop_front();
        }
        self.command(&["overlay-add", "2", &left, &top, &address, "0", "bgra", &width, &height, &stride]);
    }

    pub fn hide_pixels(&self) {
        self.command(&["overlay-remove", "2"]);
    }

    /// Forgets the previous file's state and opens `url` with options for this file
    /// only. Setting them beforehand would change the file still playing, and mpv
    /// drops such changes when the next one starts. Values must not contain commas.
    pub fn load(&self, url: &str, paused: bool, options: &[(&str, &str)]) {
        self.set("pause", if paused { "yes" } else { "no" });
        {
            let mut s = self.state();
            let (loaded, speed, display_fps) = (s.loaded, s.speed, std::mem::take(&mut s.display_fps));
            // mpv only tells what changes, which being paused may not.
            *s = State { loaded, paused, speed, display_fps, ..Default::default() };
        }
        let options: Vec<String> = options.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let options = options.join(",");
        // mpv 0.38 (client API 2.3) put a playlist index before the options.
        // SAFETY: takes no arguments and has no preconditions.
        if unsafe { (self.api.client_api_version)() } >= (2 << 16 | 3) {
            self.command(&["loadfile", url, "replace", "-1", &options]);
        } else {
            self.command(&["loadfile", url, "replace", &options]);
        }
    }

    /// Lets mouse and keyboard input fall through mpv's window to the app.
    pub fn pass_input_through(&self) {
        #[cfg(windows)]
        // SAFETY: plain window calls; a window that is gone just makes them fail.
        unsafe {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
            use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowExW;
            let class: Vec<u16> = "mpv\0".encode_utf16().collect();
            let child =
                FindWindowExW(self.window as _, std::ptr::null_mut(), class.as_ptr(), std::ptr::null());
            if !child.is_null() && IsWindowEnabled(child) != 0 {
                EnableWindow(child, 0);
            }
        }
    }
}

/// Whether HDR is on in Windows for the screen that shows `window`.
#[cfg(windows)]
pub fn hdr_is_on(window: i64) -> bool {
    use windows_sys::Win32::Devices::Display::*;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromWindow};
    if cfg!(debug_assertions) && std::env::var_os("STINKERFIN_HDR").is_some() {
        return true;
    }
    // SAFETY: plain calls with buffers of the sizes that are passed along.
    unsafe {
        let mut monitor: MONITORINFOEXW = std::mem::zeroed();
        monitor.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        let screen = MonitorFromWindow(window as _, MONITOR_DEFAULTTONEAREST);
        if GetMonitorInfoW(screen, &raw mut monitor as _) == 0 {
            return false;
        }
        let (mut paths, mut modes) = (0, 0);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != 0 {
            return false;
        }
        let mut path: Vec<DISPLAYCONFIG_PATH_INFO> = vec![std::mem::zeroed(); paths as usize];
        let mut mode: Vec<DISPLAYCONFIG_MODE_INFO> = vec![std::mem::zeroed(); modes as usize];
        let (p, m) = (path.as_mut_ptr(), mode.as_mut_ptr());
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut paths, p, &mut modes, m, std::ptr::null_mut()) != 0 {
            return false;
        }
        path.iter().take(paths as usize).any(|path| {
            let mut source: DISPLAYCONFIG_SOURCE_DEVICE_NAME = std::mem::zeroed();
            source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            };
            let mut color: DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO = std::mem::zeroed();
            color.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO,
                size: size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>() as u32,
                adapterId: path.targetInfo.adapterId,
                id: path.targetInfo.id,
            };
            // Bit 1: on. Bit 2: only used for wide colours, not for HDR.
            DisplayConfigGetDeviceInfo(&mut source.header) == 0
                && source.viewGdiDeviceName == monitor.szDevice
                && DisplayConfigGetDeviceInfo(&mut color.header) == 0
                && color.Anonymous.value & 0b110 == 0b010
        })
    }
}

#[cfg(not(windows))]
pub fn hdr_is_on(_window: i64) -> bool {
    false
}

impl Drop for Mpv {
    fn drop(&mut self) {
        // The event thread sees the shutdown event and destroys the handle there:
        // closing mpv's window needs the UI thread to keep handling messages.
        self.command(&["quit"]);
    }
}

fn error_text(api: &Api, code: c_int) -> String {
    // SAFETY: mpv_error_string always returns a static string.
    unsafe { CStr::from_ptr((api.error_string)(code)).to_string_lossy().into_owned() }
}

fn event_loop(api: &Api, ctx: Arc<Ctx>, state: &Mutex<State>, egui: &egui::Context) {
    loop {
        // SAFETY: only this thread calls wait_event, and each event is read before
        // the next call invalidates it. `data` has the type its event id documents.
        unsafe {
            let ev = &*(api.wait_event)(ctx.handle, -1.0);
            let mut redraw = true;
            match ev.event_id {
                1 => {
                    *ctx.closed.write().unwrap() = true;
                    state.lock().unwrap().ended = Some(Ended::Failed("The player closed".into()));
                    (api.terminate_destroy)(ctx.handle);
                    crate::rtx::release();
                    egui.request_repaint();
                    return;
                }
                7 => {
                    let end = &*(ev.data as *const EventEndFile);
                    let ended = match end.reason {
                        0 => Some(Ended::Finished),
                        4 => Some(Ended::Failed(error_text(api, end.error))),
                        _ => None,
                    };
                    if ended.is_some() {
                        state.lock().unwrap().ended = ended;
                    }
                }
                8 => state.lock().unwrap().loaded += 1,
                21 => state.lock().unwrap().started = true,
                22 => {
                    let prop = &*(ev.data as *const EventProperty);
                    redraw = apply_property(prop, &mut state.lock().unwrap());
                }
                _ => redraw = false,
            }
            if redraw {
                egui.request_repaint();
            }
        }
    }
}

/// Stores a changed property. Returns whether the UI should redraw now.
unsafe fn apply_property(prop: &EventProperty, s: &mut State) -> bool {
    // SAFETY: the caller passes a live property event; `format` says what `data`
    // points to, and format 0 (unavailable) has no data.
    unsafe {
        let name = CStr::from_ptr(prop.name).to_str().unwrap_or("");
        match prop.format {
            FORMAT_FLAG => {
                let v = *(prop.data as *const c_int) != 0;
                match name {
                    "pause" => s.paused = v,
                    "paused-for-cache" => s.buffering = v,
                    "seeking" => s.seeking = v,
                    _ => {}
                }
                true
            }
            FORMAT_DOUBLE => {
                let v = *(prop.data as *const f64);
                match name {
                    // Changes with every frame. The controls redraw on their own clock.
                    "time-pos" => s.time = v,
                    "demuxer-cache-time" => s.cache_time = v,
                    "duration" => s.duration = v,
                    "speed" => s.speed = v,
                    _ => {}
                }
                matches!(name, "duration" | "speed")
            }
            FORMAT_STRING => {
                let v = CStr::from_ptr(*(prop.data as *const *const c_char)).to_string_lossy().into_owned();
                match name {
                    "track-list" => s.tracks = serde_json::from_str(&v).unwrap_or_default(),
                    "video-params" => s.video = serde_json::from_str(&v).unwrap_or_default(),
                    "video-out-params" => s.picture = serde_json::from_str(&v).unwrap_or_default(),
                    "hwdec-current" => s.hwdec = v,
                    "video-codec" => s.video_codec = v,
                    "audio-codec" => s.audio_codec = v,
                    "audio-out-params" => s.audio_out = v,
                    "frame-drop-count" => s.dropped = v,
                    "container-fps" => s.fps = v,
                    "estimated-vf-fps" => s.filtered_fps = v,
                    "display-fps" => s.display_fps = v,
                    _ => {}
                }
                name == "track-list"
            }
            _ => false,
        }
    }
}
