//! Lets mpv run our own video filter. libmpv can only be extended through
//! VapourSynth, so this speaks the part of VapourSynth's interface that mpv's
//! `vapoursynth` filter uses. mpv finds it in the app itself, see `init`.
//!
//! The names and the order of the functions are those of VapourSynth4.h and
//! VSScript4.h. Frames are asked for by number: `plan.frames` of them for each
//! frame of the video.

use std::alloc::{Layout as Memory, alloc_zeroed, dealloc, handle_alloc_error};
use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;

use super::colour::{self, Layout, Matrix, Planes};
use super::nvidia::{Source, Wanted, with_engine};
use super::rife;
use super::files::folder;
use super::{Fault, Plan, report, started};

const YUV: c_int = 3;
const REPLACE_ERROR: c_int = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Format {
    family: c_int,
    sample: c_int,
    bits: c_int,
    bytes: c_int,
    sub_w: c_int,
    sub_h: c_int,
    planes: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
struct VideoInfo {
    format: Format,
    fps_num: i64,
    fps_den: i64,
    width: c_int,
    height: c_int,
    frames: c_int,
}

// ---------------------------------------------------------------- properties

enum Value {
    Ints(Vec<i64>),
    Floats(Vec<f64>),
    /// In words, because mpv keeps one of its structures here, and with a zero at the end.
    Data(Box<[u64]>, usize),
    Node(Arc<Node>),
}

impl Value {
    fn data(bytes: &[u8]) -> Self {
        let mut words = vec![0u64; bytes.len() / 8 + 1];
        // SAFETY: room for all bytes and at least one more.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), words.as_mut_ptr().cast(), bytes.len()) };
        Self::Data(words.into(), bytes.len())
    }

    fn copy(&self) -> Self {
        match self {
            Self::Ints(v) => Self::Ints(v.clone()),
            Self::Floats(v) => Self::Floats(v.clone()),
            Self::Data(v, n) => Self::Data(v.clone(), *n),
            Self::Node(v) => Self::Node(v.clone()),
        }
    }
}

#[derive(Default)]
struct Map(Vec<(CString, Value)>);

impl Map {
    fn get(&self, key: &CStr) -> Option<&Value> {
        self.0.iter().find(|(k, _)| k.as_c_str() == key).map(|(_, v)| v)
    }

    fn set(&mut self, key: &CStr, value: Value) {
        match self.0.iter_mut().find(|(k, _)| k.as_c_str() == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key.into(), value)),
        }
    }

    fn int(&self, key: &CStr) -> Option<i64> {
        match self.get(key)? {
            Value::Ints(v) => v.first().copied(),
            _ => None,
        }
    }

    fn copy(&self) -> Self {
        Self(self.0.iter().map(|(k, v)| (k.clone(), v.copy())).collect())
    }
}

// -------------------------------------------------------------------- frames

/// Memory for one plane. Large pieces are slow to get from the system, so they are used again.
struct Plane {
    data: *mut u8,
    bytes: usize,
}

// SAFETY: only written to by its maker, before others see it.
unsafe impl Send for Plane {}
unsafe impl Sync for Plane {}

static SPARE: Mutex<Vec<Plane>> = Mutex::new(vec![]);
const SPARES: usize = 48;

impl Plane {
    fn memory(bytes: usize) -> Memory {
        Memory::from_size_align(bytes.max(64), 64).expect("a sane frame size")
    }

    fn new(bytes: usize) -> Self {
        let mut spare = SPARE.lock().unwrap();
        if let Some(at) = spare.iter().position(|p| p.bytes == bytes) {
            return spare.swap_remove(at);
        }
        drop(spare);
        // SAFETY: the size isn't zero.
        let data = unsafe { alloc_zeroed(Self::memory(bytes)) };
        if data.is_null() {
            handle_alloc_error(Self::memory(bytes));
        }
        Self { data, bytes }
    }
}

impl Drop for Plane {
    fn drop(&mut self) {
        let mut spare = SPARE.lock().unwrap();
        if spare.len() < SPARES {
            spare.push(Self { data: self.data, bytes: self.bytes });
            return;
        }
        drop(spare);
        // SAFETY: from `new`.
        unsafe { dealloc(self.data, Self::memory(self.bytes)) };
    }
}

fn forget_spares() {
    for p in std::mem::take(&mut *SPARE.lock().unwrap()) {
        // SAFETY: from `Plane::new`, and not dropped again.
        unsafe { dealloc(p.data, Plane::memory(p.bytes)) };
        std::mem::forget(p);
    }
}

struct Frame {
    /// Different for every frame there ever was.
    id: u64,
    format: Format,
    width: usize,
    height: usize,
    planes: [Arc<Plane>; 3],
    stride: [usize; 3],
    props: Map,
}

impl Frame {
    fn new(format: Format, width: usize, height: usize) -> Self {
        static IDS: AtomicU64 = AtomicU64::new(1);
        let layout = layout(&format, width, height, 1, false);
        let stride = [0, 1, 2].map(|n| (layout.plane(n).0 * format.bytes as usize).next_multiple_of(64));
        Self {
            id: IDS.fetch_add(1, Ordering::Relaxed),
            format,
            width,
            height,
            planes: [0, 1, 2].map(|n| Arc::new(Plane::new(stride[n] * layout.plane(n).1))),
            stride,
            props: Map::default(),
        }
    }

    fn planes(&self) -> Planes {
        Planes { data: [0, 1, 2].map(|n| self.planes[n].data), stride: self.stride }
    }

    fn layout(&self) -> Layout {
        // Limited unless told otherwise, as is usual for video.
        let full = self.props.int(c"_ColorRange") == Some(0);
        layout(&self.format, self.width, self.height, self.props.int(c"_ColorSpace").unwrap_or(1), full)
    }

    /// The properties for one of `parts` frames that this one becomes.
    fn part(&self, parts: u32) -> Map {
        let mut props = self.props.copy();
        let length = props.int(c"_DurationDen").unwrap_or(1) * parts as i64;
        props.set(c"_DurationDen", Value::Ints(vec![length]));
        props
    }

    /// The same picture as one of `parts` frames.
    fn again(&self, parts: u32) -> Self {
        Self { planes: self.planes.clone(), props: self.part(parts), ..*self }
    }
}

fn layout(f: &Format, width: usize, height: usize, matrix: i64, full_range: bool) -> Layout {
    Layout {
        width,
        height,
        bits: f.bits as u32,
        half_width: f.sub_w == 1,
        half_height: f.sub_h == 1,
        matrix: Matrix::from_code(matrix),
        full_range,
    }
}

// --------------------------------------------------------------------- nodes

type GetFrame = unsafe extern "C" fn(
    c_int,
    c_int,
    *mut c_void,
    *mut *mut c_void,
    *mut c_void,
    *mut c_void,
    *const c_void,
) -> *const Frame;
type Free = unsafe extern "C" fn(*mut c_void, *mut c_void, *const c_void);
type Done = unsafe extern "C" fn(*mut c_void, *const Frame, c_int, *const Node, *const c_char);

/// Where mpv hands its frames over.
struct Input {
    get: GetFrame,
    free: Option<Free>,
    instance: *mut c_void,
}

// SAFETY: mpv expects calls from other threads.
unsafe impl Send for Input {}
unsafe impl Sync for Input {}

struct Request {
    n: c_int,
    done: Done,
    user: *mut c_void,
    node: *const Node,
}

// SAFETY: as above. The node lives until all its requests are answered.
unsafe impl Send for Request {}

struct Output {
    requests: Option<Sender<Request>>,
    thread: Option<JoinHandle<()>>,
}

enum Kind {
    Input(Input),
    Output(Mutex<Output>),
}

struct Node {
    info: VideoInfo,
    kind: Kind,
}

impl Drop for Node {
    fn drop(&mut self) {
        match &mut self.kind {
            Kind::Input(input) => {
                if let Some(free) = input.free {
                    // SAFETY: mpv's own function with its own value.
                    unsafe { free(input.instance, core(), vsapi()) };
                }
            }
            Kind::Output(output) => {
                let output = output.get_mut().unwrap();
                output.requests = None;
                if let Some(thread) = output.thread.take() {
                    let _ = thread.join();
                }
            }
        }
    }
}

impl Node {
    fn frame(&self, n: c_int) -> Result<Arc<Frame>, CString> {
        let Kind::Input(input) = &self.kind else { return Err(c"not an input".into()) };
        let error = RefCell::new(CString::default());
        let mut data = null_mut();
        // SAFETY: mpv's function. It only uses the context to report errors.
        let frame = unsafe {
            (input.get)(n, 0, input.instance, &mut data, (&raw const error).cast_mut().cast(), core(), vsapi())
        };
        if frame.is_null() {
            return Err(error.into_inner());
        }
        // SAFETY: made by `new_video_frame`, and handed over to us.
        Ok(unsafe { Arc::from_raw(frame) })
    }
}

/// Makes the output frames, in the order they are asked for.
struct Worker {
    input: Arc<Node>,
    plan: Plan,
    /// The last frames of the video, with their numbers.
    recent: Vec<(c_int, Arc<Frame>)>,
    /// The last two frames that were compared, and whether the scene changes between them.
    cut: (u64, u64, bool),
    /// A frame from RIFE.
    made: Vec<u32>,
}

impl Worker {
    fn source(&mut self, n: c_int) -> Result<Arc<Frame>, CString> {
        if let Some((_, frame)) = self.recent.iter().find(|r| r.0 == n) {
            return Ok(frame.clone());
        }
        let frame = self.input.frame(n)?;
        if self.recent.len() > 1 {
            self.recent.remove(0);
        }
        self.recent.push((n, frame.clone()));
        Ok(frame)
    }

    fn make(&mut self, n: c_int) -> Result<Frame, CString> {
        let steps = self.plan.frames as c_int;
        let (at, step) = (n / steps, n % steps);
        let mut frame = self.source(at)?;
        // At the end of the video there is no next frame, so the last one stays.
        let next = if step > 0 { self.source(at + 1).ok() } else { None };
        let same = |a: &Frame, b: &Frame| (a.format, a.width, a.height) == (b.format, b.width, b.height);
        let mut next = next.filter(|next| same(next, &frame));
        let source = |f: &Frame| Source { id: f.id, planes: f.planes() };

        // NVIDIA looks for this itself.
        if self.plan.rife && let Some(after) = next.take() {
            if self.cut.0 != frame.id || self.cut.1 != after.id {
                self.cut = (frame.id, after.id, rife::cut(&frame.layout(), source(&frame), source(&after)));
            }
            if !self.cut.2 {
                next = Some(after);
            } else if step * 2 >= steps {
                frame = after;
            }
        }
        if next.is_none() && self.plan.quality.is_none() {
            return Ok(frame.again(self.plan.frames));
        }
        let (width, height) = self.plan.output(frame.width, frame.height);
        let mut out = Frame::new(frame.format, width, height);
        out.props = frame.part(self.plan.frames);

        let (layout, plan, planes) = (frame.layout(), self.plan, out.planes());
        let start = std::time::Instant::now();
        let failed = |e: Fault| {
            report(Err(e.clone()));
            CString::new(e.text).unwrap_or_default()
        };
        let wanted = match &next {
            Some(next) if plan.rife => {
                let (time, smooth) = (step as f32 / steps as f32, plan.quality.is_some());
                rife::between(&layout, (source(&frame), source(next)), time, plan.model, smooth, &mut self.made)
                    .map_err(failed)?;
                if plan.quality.is_none() {
                    colour::from_rgb(&layout, self.made.as_ptr().cast(), layout.width * 4, planes, false);
                    report(Ok(start.elapsed()));
                    return Ok(out);
                }
                Wanted::Made(self.made.as_ptr())
            }
            Some(next) => Wanted::Between(source(&frame), source(next), step as u32, steps as u32),
            None => Wanted::Frame(source(&frame)),
        };
        // The frames stay alive here while the other thread works on them.
        with_engine(folder(), move |engine| {
            engine.make(&layout, &plan, wanted, planes)?;
            report(Ok(start.elapsed()));
            Ok(())
        })
        .map_err(failed)?;
        Ok(out)
    }

    fn answer(&mut self, r: Request) {
        let (frame, error) = match self.make(r.n) {
            Ok(frame) => (Arc::into_raw(Arc::new(frame)), CString::default()),
            Err(e) => (null(), e),
        };
        super::delivered(!frame.is_null());
        // SAFETY: mpv's own function with its own value. The frame is handed over.
        unsafe { (r.done)(r.user, frame, r.n, r.node, error.as_ptr()) };
    }
}

// ------------------------------------------------- the functions mpv calls

unsafe extern "C" fn query_format(
    out: *mut Format,
    family: c_int,
    sample: c_int,
    bits: c_int,
    sub_w: c_int,
    sub_h: c_int,
    _: *mut c_void,
) -> c_int {
    // Whole numbers with whole or half as much colour: all videos there are.
    if family != YUV || sample != 0 || !(8..=16).contains(&bits) || !(0..=1).contains(&sub_w) || !(0..=1).contains(&sub_h)
    {
        return 0;
    }
    let bytes = if bits > 8 { 2 } else { 1 };
    // SAFETY: mpv passes a place for the result.
    unsafe { *out = Format { family, sample, bits, bytes, sub_w, sub_h, planes: 3 } };
    1
}

unsafe extern "C" fn new_video_frame(
    f: *const Format,
    w: c_int,
    h: c_int,
    _: *const Frame,
    _: *mut c_void,
) -> *const Frame {
    // SAFETY: a format from `query_format`.
    Arc::into_raw(Arc::new(Frame::new(unsafe { *f }, w as usize, h as usize)))
}

unsafe extern "C" fn free_frame(f: *const Frame) {
    if !f.is_null() {
        // SAFETY: from `Arc::into_raw`.
        drop(unsafe { Arc::from_raw(f) });
    }
}

unsafe extern "C" fn frame_format(f: *const Frame) -> *const Format {
    // SAFETY: here and below, mpv passes frames, maps and nodes that it has from us.
    unsafe { &raw const (*f).format }
}

unsafe extern "C" fn frame_width(f: *const Frame, plane: c_int) -> c_int {
    unsafe { (*f).layout().plane(plane as usize).0 as c_int }
}

unsafe extern "C" fn frame_height(f: *const Frame, plane: c_int) -> c_int {
    unsafe { (*f).layout().plane(plane as usize).1 as c_int }
}

unsafe extern "C" fn stride(f: *const Frame, plane: c_int) -> isize {
    unsafe { (&(*f).stride)[plane as usize] as isize }
}

unsafe extern "C" fn plane_data(f: *const Frame, plane: c_int) -> *mut u8 {
    unsafe { (&(*f).planes)[plane as usize].data }
}

unsafe extern "C" fn props(f: *mut Frame) -> *mut Map {
    // Written only by mpv while it fills a new frame, before anyone else has it.
    unsafe { &raw mut (*f).props }
}

unsafe extern "C" fn create_map() -> *mut Map {
    Box::into_raw(Box::default())
}

unsafe extern "C" fn free_map(m: *mut Map) {
    if !m.is_null() {
        drop(unsafe { Box::from_raw(m) });
    }
}

unsafe extern "C" fn set_int(m: *mut Map, key: *const c_char, v: i64, _: c_int) -> c_int {
    unsafe { (*m).set(CStr::from_ptr(key), Value::Ints(vec![v])) };
    0
}

unsafe extern "C" fn set_ints(m: *mut Map, key: *const c_char, v: *const i64, n: c_int) -> c_int {
    unsafe { (*m).set(CStr::from_ptr(key), Value::Ints(std::slice::from_raw_parts(v, n as usize).to_vec())) };
    0
}

unsafe extern "C" fn set_float(m: *mut Map, key: *const c_char, v: f64, _: c_int) -> c_int {
    unsafe { (*m).set(CStr::from_ptr(key), Value::Floats(vec![v])) };
    0
}

unsafe extern "C" fn set_data(
    m: *mut Map,
    key: *const c_char,
    data: *const c_char,
    size: c_int,
    _: c_int,
    _: c_int,
) -> c_int {
    unsafe {
        let size = if size < 0 { CStr::from_ptr(data).count_bytes() } else { size as usize };
        (*m).set(CStr::from_ptr(key), Value::data(std::slice::from_raw_parts(data.cast(), size)));
    }
    0
}

unsafe extern "C" fn set_node(m: *mut Map, key: *const c_char, node: *const Node, _: c_int) -> c_int {
    unsafe {
        Arc::increment_strong_count(node);
        (*m).set(CStr::from_ptr(key), Value::Node(Arc::from_raw(node)));
    }
    0
}

fn tell(error: *mut c_int, found: bool) {
    if !error.is_null() {
        // SAFETY: mpv passes a place for the result, or nothing.
        unsafe { *error = if found { 0 } else { REPLACE_ERROR } };
    }
}

unsafe extern "C" fn get_int(m: *const Map, key: *const c_char, _: c_int, error: *mut c_int) -> i64 {
    let v = unsafe { (*m).int(CStr::from_ptr(key)) };
    tell(error, v.is_some());
    v.unwrap_or(0)
}

unsafe extern "C" fn get_float(m: *const Map, key: *const c_char, _: c_int, error: *mut c_int) -> f64 {
    let v = match unsafe { (*m).get(CStr::from_ptr(key)) } {
        Some(Value::Floats(v)) => v.first().copied(),
        _ => None,
    };
    tell(error, v.is_some());
    v.unwrap_or(0.0)
}

unsafe extern "C" fn get_data(m: *const Map, key: *const c_char, _: c_int, error: *mut c_int) -> *const c_char {
    let v = match unsafe { (*m).get(CStr::from_ptr(key)) } {
        Some(Value::Data(v, _)) => Some(v.as_ptr().cast()),
        _ => None,
    };
    tell(error, v.is_some());
    v.unwrap_or(null())
}

unsafe extern "C" fn create_filter(
    _: *const c_char,
    info: *const VideoInfo,
    get: GetFrame,
    free: Option<Free>,
    _: c_int,
    _: *const c_void,
    _: c_int,
    instance: *mut c_void,
    _: *mut c_void,
) -> *const Node {
    let kind = Kind::Input(Input { get, free, instance });
    Arc::into_raw(Arc::new(Node { info: unsafe { *info }, kind }))
}

unsafe extern "C" fn free_node(node: *const Node) {
    if !node.is_null() {
        // SAFETY: from `Arc::into_raw`.
        drop(unsafe { Arc::from_raw(node) });
    }
}

unsafe extern "C" fn video_info(node: *const Node) -> *const VideoInfo {
    unsafe { &raw const (*node).info }
}

unsafe extern "C" fn get_frame_async(n: c_int, node: *const Node, done: Done, user: *mut c_void) {
    // mpv holds a lock that the answer needs, so it always comes from the other thread.
    if let Kind::Output(output) = unsafe { &(*node).kind }
        && let Some(requests) = &output.lock().unwrap().requests
    {
        let _ = requests.send(Request { n, done, user, node });
    }
}

unsafe extern "C" fn set_filter_error(text: *const c_char, context: *mut c_void) {
    // SAFETY: the context is the one from `Node::frame`.
    unsafe { *(*context.cast::<RefCell<CString>>()).borrow_mut() = CStr::from_ptr(text).into() };
}

/// In the place of everything mpv has no use for.
unsafe extern "C" fn unused() -> *const c_void {
    null()
}

// -------------------------------------------------------------------- script

/// What stands in for VapourSynth's script. There is only one, made of the plan.
#[derive(Default)]
struct Script {
    input: Option<Arc<Node>>,
    plan: Option<Plan>,
    output: Option<Arc<Node>>,
    error: CString,
}

impl Script {
    fn start(&mut self) -> Result<(), String> {
        let input = self.input.take().ok_or("no video")?;
        let plan = self.plan.ok_or("no plan")?;
        let info = input.info;
        let (width, height) = (info.width as usize, info.height as usize);
        let layout = layout(&info.format, width, height, 1, false);
        let mut ready = if plan.rife && plan.frames > 1 { rife::prepare() } else { Ok(()) };
        if ready.is_ok() && plan.needs_nvidia() {
            ready = with_engine(folder(), move |engine| engine.prepare(&layout, &plan));
        }
        started(plan, ready.clone().err());
        ready.map_err(|e| e.text)?;
        let (w, h) = plan.output(width, height);
        let info = VideoInfo { width: w as c_int, height: h as c_int, ..info };
        let (send, requests) = channel::<Request>();
        let mut worker = Worker { input, plan, recent: vec![], cut: (0, 0, false), made: vec![] };
        let thread = std::thread::Builder::new()
            .name("rtx frames".into())
            .spawn(move || requests.into_iter().for_each(|r| worker.answer(r)))
            .map_err(|e| e.to_string())?;
        let output = Output { requests: Some(send), thread: Some(thread) };
        self.output = Some(Arc::new(Node { info, kind: Kind::Output(Mutex::new(output)) }));
        Ok(())
    }
}

unsafe extern "C" fn script_version() -> c_int {
    4 << 16 | 1
}

unsafe extern "C" fn script_vsapi(_: c_int) -> *const c_void {
    vsapi()
}

unsafe extern "C" fn create_script(_: *mut c_void) -> *mut Script {
    Box::into_raw(Box::default())
}

unsafe extern "C" fn script_core(_: *mut Script) -> *mut c_void {
    core()
}

unsafe extern "C" fn set_variables(s: *mut Script, vars: *const Map) -> c_int {
    // SAFETY: here and below, the script is from `create_script`.
    let (s, vars) = unsafe { (&mut *s, &*vars) };
    if let Some(Value::Node(node)) = vars.get(c"video_in") {
        s.input = Some(node.clone());
    }
    if let Some(Value::Data(words, size)) = vars.get(c"user_data") {
        // SAFETY: as long as `Value::data` made it.
        let text = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), *size) };
        s.plan = std::str::from_utf8(text).ok().and_then(Plan::parse);
    }
    0
}

unsafe extern "C" fn evaluate_file(s: *mut Script, _: *const c_char) -> c_int {
    let s = unsafe { &mut *s };
    match s.start() {
        Ok(()) => 0,
        Err(e) => {
            s.error = CString::new(e).unwrap_or_default();
            1
        }
    }
}

unsafe extern "C" fn script_error(s: *mut Script) -> *const c_char {
    unsafe { (*s).error.as_ptr() }
}

unsafe extern "C" fn output_node(s: *mut Script, _: c_int) -> *const Node {
    unsafe { (*s).output.clone() }.map_or(null(), Arc::into_raw)
}

unsafe extern "C" fn free_script(s: *mut Script) {
    if !s.is_null() {
        drop(unsafe { Box::from_raw(s) });
        forget_spares();
    }
}

// -------------------------------------------------------------------- tables

struct Table(Vec<*const c_void>);

// SAFETY: pointers to functions.
unsafe impl Send for Table {}
unsafe impl Sync for Table {}

/// All functions of `VSAPI` up to the last one mpv uses.
#[rustfmt::skip]
const VSAPI: &[&str] = &[
    "createVideoFilter", "createVideoFilter2", "createAudioFilter", "createAudioFilter2", "setLinearFilter",
    "setCacheMode", "setCacheOptions",
    "freeNode", "addNodeRef", "getNodeType", "getVideoInfo", "getAudioInfo",
    "newVideoFrame", "newVideoFrame2", "newAudioFrame", "newAudioFrame2", "freeFrame", "addFrameRef", "copyFrame",
    "getFramePropertiesRO", "getFramePropertiesRW",
    "getStride", "getReadPtr", "getWritePtr",
    "getVideoFrameFormat", "getAudioFrameFormat", "getFrameType", "getFrameWidth", "getFrameHeight", "getFrameLength",
    "getVideoFormatName", "getAudioFormatName", "queryVideoFormat", "queryAudioFormat", "queryVideoFormatID",
    "getVideoFormatByID",
    "getFrame", "getFrameAsync", "getFrameFilter", "requestFrameFilter", "releaseFrameEarly", "cacheFrame",
    "setFilterError",
    "createFunction", "freeFunction", "addFunctionRef", "callFunction",
    "createMap", "freeMap", "clearMap", "copyMap", "mapSetError", "mapGetError",
    "mapNumKeys", "mapGetKey", "mapDeleteKey", "mapNumElements", "mapGetType", "mapSetEmpty",
    "mapGetInt", "mapGetIntSaturated", "mapGetIntArray", "mapSetInt", "mapSetIntArray",
    "mapGetFloat", "mapGetFloatSaturated", "mapGetFloatArray", "mapSetFloat", "mapSetFloatArray",
    "mapGetData", "mapGetDataSize", "mapGetDataTypeHint", "mapSetData",
    "mapGetNode", "mapSetNode",
];

/// All functions of `VSSCRIPTAPI` 4.1.
#[rustfmt::skip]
const SCRIPT_API: &[&str] = &[
    "getAPIVersion", "getVSAPI", "createScript", "getCore", "evaluateBuffer", "evaluateFile", "getError",
    "getExitCode", "getVariable", "setVariables", "getOutputNode", "getOutputAlphaNode", "getAltOutputMode",
    "freeScript", "evalSetWorkingDir",
];

fn table(names: &[&str], ours: &[(&str, *const c_void)]) -> Table {
    // A few more, in case a newer mpv calls something later in the list.
    let mut all = vec![unused as *const c_void; names.len() + 64];
    for (name, function) in ours {
        let at = names.iter().position(|n| n == name).expect("a function of VapourSynth");
        all[at] = *function;
    }
    Table(all)
}

fn vsapi() -> *const c_void {
    static TABLE: OnceLock<Table> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        table(
            VSAPI,
            &[
                ("createVideoFilter2", create_filter as *const c_void),
                ("freeNode", free_node as *const c_void),
                ("getVideoInfo", video_info as *const c_void),
                ("newVideoFrame", new_video_frame as *const c_void),
                ("freeFrame", free_frame as *const c_void),
                ("getFramePropertiesRO", props as *const c_void),
                ("getFramePropertiesRW", props as *const c_void),
                ("getStride", stride as *const c_void),
                ("getReadPtr", plane_data as *const c_void),
                ("getWritePtr", plane_data as *const c_void),
                ("getVideoFrameFormat", frame_format as *const c_void),
                ("getFrameWidth", frame_width as *const c_void),
                ("getFrameHeight", frame_height as *const c_void),
                ("queryVideoFormat", query_format as *const c_void),
                ("getFrameAsync", get_frame_async as *const c_void),
                ("setFilterError", set_filter_error as *const c_void),
                ("createMap", create_map as *const c_void),
                ("freeMap", free_map as *const c_void),
                ("mapGetInt", get_int as *const c_void),
                ("mapSetInt", set_int as *const c_void),
                ("mapSetIntArray", set_ints as *const c_void),
                ("mapGetFloat", get_float as *const c_void),
                ("mapSetFloat", set_float as *const c_void),
                ("mapGetData", get_data as *const c_void),
                ("mapSetData", set_data as *const c_void),
                ("mapSetNode", set_node as *const c_void),
            ],
        )
    });
    table.0.as_ptr().cast()
}

/// mpv only checks that there is one.
fn core() -> *mut c_void {
    vsapi().cast_mut()
}

/// The one function mpv looks for by name.
#[unsafe(no_mangle)]
pub extern "C" fn getVSScriptAPI(_version: c_int) -> *const c_void {
    static TABLE: OnceLock<Table> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        table(
            SCRIPT_API,
            &[
                ("getAPIVersion", script_version as *const c_void),
                ("getVSAPI", script_vsapi as *const c_void),
                ("createScript", create_script as *const c_void),
                ("getCore", script_core as *const c_void),
                ("evaluateFile", evaluate_file as *const c_void),
                ("getError", script_error as *const c_void),
                ("setVariables", set_variables as *const c_void),
                ("getOutputNode", output_node as *const c_void),
                ("freeScript", free_script as *const c_void),
            ],
        )
    });
    table.0.as_ptr().cast()
}

/// Keeps the function in the app although nothing here calls it.
#[used]
static KEEP: extern "C" fn(c_int) -> *const c_void = getVSScriptAPI;
