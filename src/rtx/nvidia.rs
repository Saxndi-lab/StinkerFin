//! NVIDIA's Video Effects libraries: super resolution and frame generation.
//!
//! They keep state per thread and take a second to get ready, so one thread owns
//! them and everything on the graphics card, also while mpv rebuilds its filters
//! after a seek.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::path::{Path, PathBuf};
use std::ptr::null_mut;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Mutex, OnceLock};

use super::colour::{self, Layout, Planes};
use super::{Fault, Part, Plan};

const RGBA: c_int = 6;
const RGB10A2: c_int = 13;
const BYTE: c_int = 1;
const PACKED: c_int = 11;
const ON_CARD: c_uint = 1;
/// Memory of the computer that the card can reach by itself.
const PINNED: c_uint = 2;

const UNKNOWN_SELECTOR: c_int = -5;

#[repr(C)]
struct Image {
    width: c_uint,
    height: c_uint,
    pitch: c_int,
    format: c_int,
    component: c_int,
    pixel_bytes: u8,
    component_bytes: u8,
    components: u8,
    planar: u8,
    memory: u8,
    colourspace: u8,
    reserved: [u8; 2],
    pixels: *mut c_void,
    delete_ptr: *mut c_void,
    delete_proc: *mut c_void,
    bytes: u64,
}

type Effect = *mut c_void;
type Stream = *mut c_void;

struct Api {
    create: unsafe extern "C" fn(*const c_char, *mut Effect) -> c_int,
    destroy: unsafe extern "C" fn(Effect),
    set_u32: unsafe extern "C" fn(Effect, *const c_char, c_uint) -> c_int,
    set_f32: unsafe extern "C" fn(Effect, *const c_char, f32) -> c_int,
    set_string: unsafe extern "C" fn(Effect, *const c_char, *const c_char) -> c_int,
    set_image: unsafe extern "C" fn(Effect, *const c_char, *mut Image) -> c_int,
    set_stream: unsafe extern "C" fn(Effect, *const c_char, Stream) -> c_int,
    load: unsafe extern "C" fn(Effect) -> c_int,
    run: unsafe extern "C" fn(Effect, c_int) -> c_int,
    stream_create: unsafe extern "C" fn(*mut Stream) -> c_int,
    /// Not in every version. Copies into the computer's memory wait by themselves there.
    stream_wait: Option<unsafe extern "C" fn(Stream) -> c_int>,
    image_alloc: unsafe extern "C" fn(*mut Image, c_uint, c_uint, c_int, c_int, c_uint, c_uint, c_uint) -> c_int,
    image_free: unsafe extern "C" fn(*mut Image),
    transfer: unsafe extern "C" fn(*const Image, *mut Image, f32, Stream, *mut Image) -> c_int,
    error_text: Option<unsafe extern "C" fn(c_int) -> *const c_char>,
    models: CString,
    _libs: Vec<libloading::Library>,
}

/// What goes wrong when, in words for the player's menu.
fn explain(code: c_int) -> &'static str {
    match code {
        -3 | -102 => "The graphics card is out of memory",
        -11 | -13 | -14 => "NVIDIA's files are incomplete",
        -16 => "Can't handle this video size",
        -17 => "Your graphics card can't do this",
        -19 | -135 => "Needs a newer NVIDIA driver",
        -127 => "No NVIDIA card found",
        _ => "",
    }
}

impl Api {
    fn check(&self, what: &str, code: c_int) -> Result<(), Fault> {
        if code == 0 {
            return Ok(());
        }
        // SAFETY: the function returns a string that lives as long as the library.
        let text = self.error_text.map(|f| unsafe { f(code) }).filter(|t| !t.is_null());
        let text = text.map(|t| unsafe { CStr::from_ptr(t) }.to_string_lossy().into_owned()).unwrap_or_default();
        eprintln!("NVIDIA: {what}: {text} ({code})");
        let text: String = match explain(code) {
            "" => format!("NVIDIA error {code} ({what})"),
            known => known.into(),
        };
        Err(text.into())
    }

    fn load(dir: &Path) -> Result<Self, Fault> {
        needs_system_library("nvcuda.dll", "No NVIDIA card or driver found")?;
        needs_system_library("MSVCP140.dll", "Needs the Visual C++ Redistributable")?;
        add_folder(dir);
        let mut libs = vec![];
        // Also those that the others would load themselves, so they come from this folder.
        for path in super::files::libraries().map(|name| dir.join(name)).filter(|path| path.exists()) {
            // SAFETY: NVIDIA's libraries, checked when they were downloaded.
            match unsafe { open(&path) } {
                Ok(lib) => libs.push(lib),
                Err(e) => {
                    eprintln!("NVIDIA: {}: {e}", path.display());
                    return Err("NVIDIA's files couldn't be loaded".into());
                }
            }
        }
        fn find<T: Copy>(libs: &[libloading::Library], name: &str) -> Option<T> {
            let name = CString::new(name).ok()?;
            // SAFETY: the types in `Api` match NVIDIA's headers.
            libs.iter().rev().find_map(|l| unsafe { l.get::<T>(name.as_bytes_with_nul()) }.ok().map(|s| *s))
        }
        macro_rules! need {
            ($name:literal) => {
                find(&libs, $name).ok_or("NVIDIA's files are too old")?
            };
        }
        Ok(Self {
            create: need!("NvVFX_CreateEffect"),
            destroy: need!("NvVFX_DestroyEffect"),
            set_u32: need!("NvVFX_SetU32"),
            set_f32: need!("NvVFX_SetF32"),
            set_string: need!("NvVFX_SetString"),
            set_image: need!("NvVFX_SetImage"),
            set_stream: need!("NvVFX_SetCudaStream"),
            load: need!("NvVFX_Load"),
            run: need!("NvVFX_Run"),
            stream_create: need!("NvVFX_CudaStreamCreate"),
            stream_wait: find(&libs, "NvVFX_CudaStreamSynchronize"),
            image_alloc: need!("NvCVImage_Alloc"),
            image_free: need!("NvCVImage_Dealloc"),
            transfer: need!("NvCVImage_Transfer"),
            error_text: find(&libs, "NvCV_GetErrorStringFromCode"),
            models: CString::new(dir.to_string_lossy().as_bytes()).unwrap_or_default(),
            _libs: libs,
        })
    }
}

/// Tells what is missing on this computer, instead of only that something is.
fn needs_system_library(name: &str, otherwise: &str) -> Result<(), Fault> {
    if !cfg!(windows) || std::env::var_os("STINKERFIN_NVIDIA").is_some() {
        return Ok(());
    }
    // SAFETY: parts of Windows and of the driver.
    unsafe { libloading::Library::new(name) }.map(|_| ()).map_err(|_| otherwise.into())
}

/// Lets the libraries find each other.
#[cfg(windows)]
fn add_folder(dir: &Path) {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: a null-terminated path. The folder joins the ones searched for DLLs.
    unsafe { windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW(wide.as_ptr()) };
}

#[cfg(not(windows))]
fn add_folder(_: &Path) {}

#[cfg(windows)]
unsafe fn open(path: &Path) -> Result<libloading::Library, libloading::Error> {
    use libloading::os::windows::{LOAD_WITH_ALTERED_SEARCH_PATH, Library};
    // SAFETY: up to the caller.
    unsafe { Library::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) }.map(Into::into)
}

#[cfg(not(windows))]
unsafe fn open(path: &Path) -> Result<libloading::Library, libloading::Error> {
    // SAFETY: up to the caller.
    unsafe { libloading::Library::new(path) }
}

/// An image that is freed with its `Engine`.
struct Buffer {
    /// Boxed, because effects remember where the description is.
    image: Box<Image>,
    free: unsafe extern "C" fn(*mut Image),
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: made by `image_alloc`.
        unsafe { (self.free)(&mut *self.image) };
    }
}

impl Buffer {
    fn new(api: &Api, size: (u32, u32), deep: bool, memory: c_uint) -> Result<Self, Fault> {
        let mut image = Box::new(empty());
        let (format, component) = if deep { (RGB10A2, PACKED) } else { (RGBA, BYTE) };
        // SAFETY: an empty image is what this expects.
        let code = unsafe { (api.image_alloc)(&mut *image, size.0, size.1, format, component, 0, memory, 32) };
        api.check("get memory", code)?;
        Ok(Self { image, free: api.image_free })
    }
}

fn empty() -> Image {
    // SAFETY: all zeros is an empty image.
    unsafe { std::mem::zeroed() }
}

struct Generator {
    effect: Effect,
    model: u32,
    out: Buffer,
}

struct Scaler {
    effect: Effect,
    quality: u32,
    to: (u32, u32),
    out: Buffer,
}

/// The effects for one size of video.
struct Session {
    size: (u32, u32),
    deep: bool,
    /// Two frames on the card, with their numbers.
    frames: [(u64, Buffer); 2],
    staging: Buffer,
    result: Option<Buffer>,
    generator: Option<Generator>,
    scaler: Option<Scaler>,
}

pub struct Engine {
    api: Api,
    stream: Stream,
    scratch: Box<Image>,
    session: Option<Session>,
}

/// One frame of the video, waiting in the computer's memory.
#[derive(Clone, Copy)]
pub struct Source {
    pub id: u64,
    pub planes: Planes,
}

// SAFETY: whoever asks for a frame keeps it all alive until it is made.
unsafe impl Send for Wanted {}

/// What an output frame shows.
#[derive(Clone, Copy)]
pub enum Wanted {
    Frame(Source),
    /// A new frame between two, `step` out of `steps` of the way.
    Between(Source, Source, u32, u32),
    /// Packed RGB that was made elsewhere, without gaps between its rows.
    Made(*const u32),
}

impl Engine {
    fn new(dir: &Path) -> Result<Self, Fault> {
        let api = Api::load(dir)?;
        let mut stream = null_mut();
        // SAFETY: a place for the result.
        api.check("start CUDA", unsafe { (api.stream_create)(&mut stream) })?;
        Ok(Self { api, stream, scratch: Box::new(empty()), session: None })
    }

    fn close(&mut self) {
        let Some(s) = self.session.take() else { return };
        self.wait();
        let effects = [s.generator.as_ref().map(|g| g.effect), s.scaler.as_ref().map(|s| s.effect)];
        for effect in effects.into_iter().flatten() {
            // SAFETY: made by `create`, and nothing runs any more.
            unsafe { (self.api.destroy)(effect) };
        }
    }

    fn wait(&self) {
        if let Some(wait) = self.api.stream_wait {
            // SAFETY: the stream lives as long as the engine.
            unsafe { wait(self.stream) };
        }
    }

    fn effect(&self, name: &CStr) -> Result<Effect, Fault> {
        let mut effect = null_mut();
        // SAFETY: valid pointers.
        unsafe {
            self.api.check("start the effect", (self.api.create)(name.as_ptr(), &mut effect))?;
            // Only some versions have models apart from the libraries.
            (self.api.set_string)(effect, c"ModelDir".as_ptr(), self.api.models.as_ptr());
            self.api.check("choose the stream", (self.api.set_stream)(effect, c"CudaStream".as_ptr(), self.stream))?;
        }
        Ok(effect)
    }

    fn set(&self, effect: Effect, name: &CStr, value: u32) -> Result<(), Fault> {
        // SAFETY: a valid effect and name.
        let code = unsafe { (self.api.set_u32)(effect, name.as_ptr(), value) };
        self.api.check(&name.to_string_lossy(), code)
    }

    fn image(&self, effect: Effect, name: &CStr, image: &Buffer) -> Result<(), Fault> {
        let image: *const Image = &*image.image;
        // SAFETY: the image is boxed, and lives at least as long as the effect uses it.
        let code = unsafe { (self.api.set_image)(effect, name.as_ptr(), image.cast_mut()) };
        self.api.check(&name.to_string_lossy(), code)
    }

    /// Gets everything ready for a video, unless it already is.
    pub fn prepare(&mut self, l: &Layout, plan: &Plan) -> Result<(), Fault> {
        let (size, deep) = ((l.width as u32, l.height as u32), l.deep());
        if self.session.as_ref().is_none_or(|s| s.size != size || s.deep != deep) {
            self.close();
            let make = |memory| Buffer::new(&self.api, size, deep, memory);
            let frames = [(0, make(ON_CARD)?), (0, make(ON_CARD)?)];
            let staging = make(PINNED)?;
            self.session =
                Some(Session { size, deep, frames, staging, result: None, generator: None, scaler: None });
        }
        let mut s = self.session.take().unwrap();
        let done = self.prepare_generator(&mut s, plan).map_err(|e| e.of(Part::Frames));
        let done = done.and_then(|()| self.prepare_scaler(&mut s, plan).map_err(|e| e.of(Part::Upscaling)));
        self.session = Some(s);
        if done.is_err() {
            self.close();
        }
        done
    }

    fn prepare_generator(&self, s: &mut Session, plan: &Plan) -> Result<(), Fault> {
        let api = &self.api;
        let wanted = (plan.frames > 1 && !plan.rife).then_some(plan.model);
        if s.generator.as_ref().map(|g| g.model) != wanted {
            if let Some(old) = s.generator.take() {
                self.wait();
                // SAFETY: made by `create`, and nothing runs any more.
                unsafe { (api.destroy)(old.effect) };
            }
            if let Some(model) = wanted {
                let out = Buffer::new(api, s.size, s.deep, ON_CARD)?;
                let effect = self.effect(c"VideoFrameGeneration")?;
                s.generator = Some(Generator { effect, model, out });
                self.set(effect, c"InputWidth", s.size.0)?;
                self.set(effect, c"InputHeight", s.size.1)?;
                self.set(effect, c"Mode", model)?;
                self.set(effect, c"AutomaticShotChangeDetectionEnabled", 1)?;
                // SAFETY: a valid effect.
                api.check("load frame generation", unsafe { (api.load)(effect) })?;
                self.image(effect, c"DstImage0", &s.generator.as_ref().unwrap().out)?;
            }
        }
        Ok(())
    }

    fn prepare_scaler(&self, s: &mut Session, plan: &Plan) -> Result<(), Fault> {
        let api = &self.api;
        let wanted = plan.quality.map(|q| (q as u32, plan.size));
        if s.scaler.as_ref().map(|s| (s.quality, s.to)) != wanted {
            if let Some(old) = s.scaler.take() {
                self.wait();
                // SAFETY: as above.
                unsafe { (api.destroy)(old.effect) };
            }
            if let Some((quality, to)) = wanted {
                let out = Buffer::new(api, to, s.deep, ON_CARD)?;
                let effect = self.effect(c"VideoSuperRes")?;
                s.scaler = Some(Scaler { effect, quality, to, out });
                self.set(effect, c"QualityLevel", quality)?;
                // SAFETY: valid pointers.
                unsafe {
                    // Eight bits need no choice, so only ten may not be missing.
                    let mode = (api.set_u32)(effect, c"ImageEncodingMode".as_ptr(), s.deep as c_uint);
                    if s.deep || mode != UNKNOWN_SELECTOR {
                        api.check("choose the colours", mode)?;
                    }
                    (api.set_f32)(effect, c"Strength".as_ptr(), 1.0);
                }
                self.image(effect, c"SrcImage0", &s.frames[0].1)?;
                self.image(effect, c"DstImage0", &s.scaler.as_ref().unwrap().out)?;
                // SAFETY: a valid effect.
                api.check("load super resolution", unsafe { (api.load)(effect) })?;
            }
        }
        let size = s.scaler.as_ref().map_or(s.size, |s| s.to);
        if s.result.as_ref().is_none_or(|r| (r.image.width, r.image.height) != size) {
            s.result = Some(Buffer::new(api, size, s.deep, PINNED)?);
        }
        Ok(())
    }

    fn copy(&mut self, from: &Buffer, to: &mut Buffer) -> Result<(), Fault> {
        // SAFETY: two images of the same size and format.
        let code =
            unsafe { (self.api.transfer)(&*from.image, &mut *to.image, 1.0, self.stream, &mut *self.scratch) };
        self.api.check("copy a frame", code)
    }

    /// Makes one frame and writes it into `out`, which has the layout `l` at the plan's size.
    pub fn make(&mut self, l: &Layout, plan: &Plan, wanted: Wanted, out: Planes) -> Result<(), Fault> {
        self.prepare(l, plan)?;
        let mut s = self.session.take().unwrap();
        let done = self.make_with(&mut s, l, wanted, out);
        self.session = Some(s);
        done
    }

    fn make_with(&mut self, s: &mut Session, l: &Layout, wanted: Wanted, out: Planes) -> Result<(), Fault> {
        let smooth = s.scaler.is_some();
        let picture = match wanted {
            Wanted::Frame(a) => &s.frames[self.upload(&mut s.staging, &mut s.frames, l, a, None, smooth)?].1,
            Wanted::Between(a, b, step, steps) => {
                let first = self.upload(&mut s.staging, &mut s.frames, l, a, Some(b.id), smooth)?;
                self.upload(&mut s.staging, &mut s.frames, l, b, Some(a.id), smooth)?;
                let g = s.generator.as_ref().ok_or("Frame generation isn't ready")?;
                // Both have to be set again for each frame, says NVIDIA.
                self.image(g.effect, c"SrcImage0", &s.frames[first].1)
                    .and_then(|()| self.image(g.effect, c"SrcImage1", &s.frames[1 - first].1))
                    .and_then(|()| self.set(g.effect, c"FrameMultiplier", steps))
                    .and_then(|()| self.set(g.effect, c"FrameIndex", step))
                    // SAFETY: a loaded effect with all its images.
                    .and_then(|()| self.api.check("make a frame", unsafe { (self.api.run)(g.effect, 0) }))
                    .map_err(|e| e.of(Part::Frames))?;
                &g.out
            }
            Wanted::Made(rgb) => {
                let (row, pitch) = (l.width * 4, s.staging.image.pitch as usize);
                for y in 0..l.height {
                    // SAFETY: both have the size of the video.
                    unsafe {
                        let to = s.staging.image.pixels.cast::<u8>().add(y * pitch);
                        std::ptr::copy_nonoverlapping(rgb.cast::<u8>().add(y * row), to, row);
                    }
                }
                let slot = &mut s.frames[0];
                slot.0 = 0;
                self.copy(&s.staging, &mut slot.1)?;
                &s.frames[0].1
            }
        };
        let picture = match &s.scaler {
            Some(scaler) => {
                self.image(scaler.effect, c"SrcImage0", picture)
                    .and_then(|()| self.image(scaler.effect, c"DstImage0", &scaler.out))
                    // SAFETY: as above.
                    .and_then(|()| self.api.check("enlarge a frame", unsafe { (self.api.run)(scaler.effect, 0) }))
                    .map_err(|e| e.of(Part::Upscaling))?;
                &scaler.out
            }
            None => picture,
        };
        let result = s.result.as_mut().unwrap();
        self.copy(picture, result)?;
        self.wait();
        let big = Layout { width: result.image.width as usize, height: result.image.height as usize, ..*l };
        colour::from_rgb(&big, result.image.pixels.cast(), result.image.pitch as usize, out, smooth);
        Ok(())
    }

    /// Puts a frame on the card, unless it is there. Returns where. `keep` must stay.
    fn upload(
        &mut self,
        staging: &mut Buffer,
        frames: &mut [(u64, Buffer); 2],
        l: &Layout,
        source: Source,
        keep: Option<u64>,
        smooth: bool,
    ) -> Result<usize, Fault> {
        if let Some(at) = frames.iter().position(|f| f.0 == source.id) {
            return Ok(at);
        }
        // The older one goes, unless it is still needed.
        let at = match keep.and_then(|id| frames.iter().position(|f| f.0 == id)) {
            Some(kept) => 1 - kept,
            None => (frames[1].0 < frames[0].0) as usize,
        };
        frames[at].0 = 0;
        colour::to_rgb(l, source.planes, staging.image.pixels.cast(), staging.image.pitch as usize, smooth);
        self.copy(staging, &mut frames[at].1)?;
        // The next frame uses the same memory.
        self.wait();
        frames[at].0 = source.id;
        Ok(at)
    }
}

type Job = Box<dyn FnOnce(&mut Option<Engine>) + Send>;

fn jobs() -> &'static Mutex<Sender<Job>> {
    static JOBS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    JOBS.get_or_init(|| {
        let (send, jobs) = channel::<Job>();
        let _ = std::thread::Builder::new().name("nvidia".into()).spawn(move || {
            let mut engine = None;
            jobs.into_iter().for_each(|job| job(&mut engine));
        });
        Mutex::new(send)
    })
}

/// Runs `work` where the libraries live, and waits for it.
pub fn with_engine<R: Send + 'static>(
    dir: PathBuf,
    work: impl FnOnce(&mut Engine) -> Result<R, Fault> + Send + 'static,
) -> Result<R, Fault> {
    let (send, result) = channel();
    let job: Job = Box::new(move |engine| {
        let _ = send.send((|| {
            if engine.is_none() {
                *engine = Some(Engine::new(&dir)?);
            }
            work(engine.as_mut().unwrap())
        })());
    });
    let _ = jobs().lock().unwrap().send(job);
    result.recv().unwrap_or_else(|_| Err("NVIDIA's files stopped working".into()))
}

/// Gives the graphics card's memory back.
pub fn release() {
    let job: Job = Box::new(|engine| {
        if let Some(engine) = engine {
            engine.close();
        }
    });
    let _ = jobs().lock().unwrap().send(job);
}
