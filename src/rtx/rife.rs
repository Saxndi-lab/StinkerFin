//! Frame generation for cards that NVIDIA's own doesn't run on. The work is done by
//! `rife.dll`, which comes with the app, see the `rife` folder.

use std::ffi::{CString, c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::colour::{self, Layout};
use super::nvidia::Source;
use super::{Fault, Part};

/// Where the library and its model are. Another folder is for testing.
fn folder() -> PathBuf {
    std::env::var_os("STINKERFIN_RIFE")
        .map_or_else(|| crate::mpv::exe_dir().unwrap_or_default().join("rife"), PathBuf::from)
}

struct Rife {
    put: unsafe extern "C" fn(*mut c_void, u64, u64, c_int, c_int, c_int, c_int, *const u32) -> c_int,
    has: unsafe extern "C" fn(*mut c_void, u64) -> c_int,
    between: unsafe extern "C" fn(*mut c_void, u64, u64, f32, *mut u32) -> c_int,
    forget: unsafe extern "C" fn(*mut c_void),
    close: unsafe extern "C" fn(*mut c_void),
    handle: *mut c_void,
    /// What the pictures on the card look like: width, height, bits and how much smaller they are for the model.
    shape: (usize, usize, u32, u32),
    /// A picture on its way to the card.
    packed: Vec<u32>,
    _lib: libloading::Library,
}

// SAFETY: only used by one thread at a time, which is all it needs.
unsafe impl Send for Rife {}

impl Drop for Rife {
    fn drop(&mut self) {
        // SAFETY: from `rife_open`, and not used again.
        unsafe { (self.close)(self.handle) };
    }
}

static RIFE: Mutex<Option<Rife>> = Mutex::new(None);
static ENDING: AtomicBool = AtomicBool::new(false);

impl Rife {
    fn open() -> Result<Self, Fault> {
        let dir = folder();
        let missing = |e: libloading::Error| {
            eprintln!("RIFE: {e}");
            Fault::from("The part for frame generation is missing. Install StinkerFin again.")
        };
        let text = |path: PathBuf| CString::new(path.to_string_lossy().as_bytes()).unwrap_or_default();
        // SAFETY: our own library, with the types that rife.cpp has.
        unsafe {
            type Open = unsafe extern "C" fn(*const c_char, *const c_char, c_int, *mut c_char, c_int) -> *mut c_void;
            let name = if cfg!(windows) { "rife.dll" } else { "rife.so" };
            let lib = libloading::Library::new(dir.join(name)).map_err(missing)?;
            let open = *lib.get::<Open>(b"rife_open\0").map_err(missing)?;
            let (put, has) = (*lib.get(b"rife_put\0").map_err(missing)?, *lib.get(b"rife_has\0").map_err(missing)?);
            let (between, forget) =
                (*lib.get(b"rife_between\0").map_err(missing)?, *lib.get(b"rife_forget\0").map_err(missing)?);
            let close = *lib.get(b"rife_close\0").map_err(missing)?;
            // The processor is far too slow, so that is only for testing as well.
            let processor = std::env::var_os("STINKERFIN_RIFE_CPU").is_some() as c_int;
            let (param, bin) = (text(dir.join("flownet.param")), text(dir.join("flownet.bin")));
            let mut said = [0u8; 200];
            let handle = open(param.as_ptr(), bin.as_ptr(), processor, said.as_mut_ptr().cast(), said.len() as c_int);
            let said = String::from_utf8_lossy(&said).trim_end_matches('\0').to_owned();
            eprintln!("RIFE: {said}");
            if handle.is_null() {
                return Err(said.into());
            }
            Ok(Self { put, has, between, forget, close, handle, shape: (0, 0, 0, 0), packed: vec![], _lib: lib })
        }
    }

    /// Puts a picture on the card, which holds two, in place of the one that isn't `keep`.
    fn put(&mut self, l: &Layout, source: Source, keep: u64, shrink: u32, smooth: bool) -> Result<(), Fault> {
        // SAFETY: here and below, the handle is valid and the buffers have the size of the video.
        if unsafe { (self.has)(self.handle, source.id) } != 0 {
            return Ok(());
        }
        self.packed.resize(l.width * l.height, 0);
        colour::to_rgb(l, source.planes, self.packed.as_mut_ptr().cast(), l.width * 4, smooth);
        let (w, h, deep) = (l.width as c_int, l.height as c_int, l.deep() as c_int);
        check(unsafe { (self.put)(self.handle, source.id, keep, w, h, deep, shrink as c_int, self.packed.as_ptr()) })
    }
}

fn check(code: c_int) -> Result<(), Fault> {
    match code {
        0 => Ok(()),
        -100 => Err("The graphics card is out of memory".into()),
        code => Err(format!("Frame generation stopped working ({code})").into()),
    }
}

fn with_rife<R>(work: impl FnOnce(&mut Rife) -> Result<R, Fault>) -> Result<R, Fault> {
    let mut rife = RIFE.lock().unwrap();
    if ENDING.load(Ordering::Relaxed) {
        return Err("StinkerFin is closing".into());
    }
    if rife.is_none() {
        *rife = Some(Rife::open().map_err(|e| e.of(Part::Frames))?);
    }
    work(rife.as_mut().unwrap()).map_err(|e| e.of(Part::Frames))
}

/// How much smaller the pictures are that the model looks at. `model` is 0 for the
/// fastest and 2 for the best.
pub fn shrink(width: usize, height: usize, model: u32) -> u32 {
    let most = [250_000, 950_000, 2_100_000][model.min(2) as usize];
    (1..).find(|n| width * height / (n * n) <= most).unwrap_or(1) as u32
}

/// Takes a second or so, unless it is ready already.
pub fn prepare() -> Result<(), Fault> {
    with_rife(|_| Ok(()))
}

/// Makes the picture `time` of the way from one to the next, in packed RGB.
pub fn between(
    l: &Layout,
    (first, second): (Source, Source),
    time: f32,
    model: u32,
    smooth: bool,
    out: &mut Vec<u32>,
) -> Result<(), Fault> {
    out.resize(l.width * l.height, 0);
    with_rife(|r| {
        let shrink = shrink(l.width, l.height, model);
        let shape = (l.width, l.height, l.bits, shrink);
        if r.shape != shape {
            // SAFETY: a valid handle.
            unsafe { (r.forget)(r.handle) };
            r.shape = shape;
        }
        r.put(l, first, second.id, shrink, smooth)?;
        r.put(l, second, first.id, shrink, smooth)?;
        // SAFETY: as in `put`.
        check(unsafe { (r.between)(r.handle, first.id, second.id, time, out.as_mut_ptr()) })
    })
}

/// Gives the graphics card's memory back.
pub fn release() {
    if let Some(r) = &*RIFE.lock().unwrap() {
        // SAFETY: a valid handle.
        unsafe { (r.forget)(r.handle) };
    }
}

/// Before the app ends, because drivers don't like to be left behind.
pub fn close() {
    ENDING.store(true, Ordering::Relaxed);
    drop(RIFE.lock().unwrap().take());
}

/// Whether two pictures belong to different scenes, between which nothing moves.
pub fn cut(l: &Layout, first: Source, second: Source) -> bool {
    const BINS: usize = 16;
    let (mut a, mut b) = ([0i32; BINS], [0i32; BINS]);
    let (across, down) = ((l.width / 160).max(1), (l.height / 90).max(1));
    let (mut apart, mut count) = (0i64, 0i32);
    let read = |s: &Source, x: usize, y: usize| {
        // SAFETY: inside the first plane, whose values have one or two bytes.
        unsafe {
            let row = s.planes.data[0].add(y * s.planes.stride[0]);
            if l.bits > 8 { *row.cast::<u16>().add(x) as i32 >> (l.bits - 8) } else { *row.add(x) as i32 }
        }
    };
    for y in (down / 2..l.height).step_by(down) {
        for x in (across / 2..l.width).step_by(across) {
            let (p, q) = (read(&first, x, y).min(255), read(&second, x, y).min(255));
            a[p as usize * BINS / 256] += 1;
            b[q as usize * BINS / 256] += 1;
            apart += (p - q).abs() as i64;
            count += 1;
        }
    }
    let apart = apart as f32 / count.max(1) as f32;
    // How much of the picture has another brightness. Moving things around doesn't change that much.
    let other = a.iter().zip(&b).map(|(a, b)| (a - b).abs()).sum::<i32>() as f32 / (2 * count.max(1)) as f32;
    apart > 14.0 && other > 0.25 || apart > 30.0 && other > 0.12
}

#[cfg(test)]
mod tests {
    use super::super::colour::{Matrix, Planes};
    use super::*;

    fn layout(width: usize, height: usize, bits: u32) -> Layout {
        let matrix = Matrix::from_code(1);
        Layout { width, height, bits, half_width: true, half_height: true, matrix, full_range: false }
    }

    #[test]
    fn large_videos_are_made_smaller_for_the_model() {
        let of = |w, h| [0, 1, 2].map(|model| shrink(w, h, model));
        assert_eq!(of(1920, 1080), [3, 2, 1]);
        assert_eq!(of(3840, 2160), [6, 3, 2]);
        assert_eq!(of(1280, 720), [2, 1, 1]);
        assert_eq!(of(640, 360), [1, 1, 1]);
    }

    #[test]
    fn cuts_are_not_movement() {
        let l = layout(640, 360, 8);
        let picture = |value: &dyn Fn(usize, usize) -> usize| -> Vec<u8> {
            (0..360 * 640).map(|i| value(i % 640, i / 640) as u8).collect()
        };
        let source = |v: &Vec<u8>| Source {
            id: 1,
            planes: Planes { data: [v.as_ptr().cast_mut(); 3], stride: [640; 3] },
        };
        let is_cut = |a: &Vec<u8>, b: &Vec<u8>| cut(&l, source(a), source(b));
        // A pattern that moves by a lot, a dark scene after it, and one that gets a bit brighter.
        let still = picture(&|x, y| 40 + (x / 40 + y / 30) % 5 * 40);
        let moved = picture(&|x, y| 40 + ((x + 33) / 40 + (y + 9) / 30) % 5 * 40);
        let dark = picture(&|x, y| 16 + (x + y) % 20);
        let brighter = picture(&|x, y| 50 + (x / 40 + y / 30) % 5 * 40);
        assert!(!is_cut(&still, &still));
        assert!(!is_cut(&still, &moved));
        assert!(!is_cut(&still, &brighter));
        assert!(is_cut(&still, &dark));
    }

    /// Needs the library for this computer: `STINKERFIN_RIFE=<folder> STINKERFIN_RIFE_CPU=1`.
    #[test]
    #[ignore = "needs rife.so and its model"]
    fn frames_in_between_show_the_middle_of_a_movement() {
        // Soft blobs that drift by twelve pixels, in the layout of usual and of HDR video.
        let (w, h) = (640usize, 352usize);
        for bits in [8, 10] {
            let l = layout(w, h, bits);
            let unit = (1 << (bits - 8)) as f32;
            let picture = |shift: f32| -> [Vec<u16>; 3] {
                let blobs = |x: f32, y: f32| {
                    let v = ((x - shift) / 23.0).sin() * (y / 17.0).cos() + ((x - shift) / 9.0 + y / 31.0).sin() * 0.4;
                    (126.0 + v * 60.0) * unit
                };
                let plane = |w: usize, h: usize, value: &dyn Fn(f32, f32) -> f32| {
                    (0..w * h).map(|i| value((i % w) as f32, (i / w) as f32) as u16).collect()
                };
                let colour = |x: f32, y: f32| (128.0 + ((2.0 * x - shift) / 40.0).sin() * (y / 20.0).cos() * 30.0) * unit;
                [plane(w, h, &blobs), plane(w / 2, h / 2, &colour), plane(w / 2, h / 2, &|_, _| 128.0 * unit)]
            };
            // One or two bytes for each value.
            let packed = |p: [Vec<u16>; 3]| p.map(|v| match bits {
                8 => v.iter().map(|v| *v as u8).collect::<Vec<u8>>(),
                _ => v.iter().flat_map(|v| v.to_le_bytes()).collect(),
            });
            let row = w * bits.div_ceil(8) as usize;
            let planes = |p: &[Vec<u8>; 3]| Planes {
                data: [0, 1, 2].map(|n| p[n].as_ptr().cast_mut()),
                stride: [row, row / 2, row / 2],
            };
            let [first, middle, second] = [0.0, 6.0, 12.0].map(|shift| packed(picture(shift)));
            let source = |id, p| Source { id, planes: planes(p) };
            let (mut rgb, made) = (vec![], packed(picture(0.0)));
            let ids = bits as u64 * 10;
            between(&l, (source(ids, &first), source(ids + 1, &second)), 0.5, 1, false, &mut rgb).unwrap();
            // Going back in the video, and another quality, with a picture that is on the card already.
            let mut other = vec![];
            for (a, b, model) in [(ids + 1, ids + 2, 1), (ids, ids + 1, 1), (ids + 1, ids + 2, 0), (ids + 2, ids + 3, 2)] {
                between(&l, (source(a, &first), source(b, &second)), 0.5, model, false, &mut other).unwrap();
            }
            colour::from_rgb(&l, rgb.as_ptr().cast(), w * 4, planes(&made), false);
            let apart = |a: &[Vec<u8>; 3], plane: usize| {
                let read = |v: &Vec<u8>, i: usize| match bits {
                    8 => v[i] as f32,
                    _ => u16::from_le_bytes([v[i * 2], v[i * 2 + 1]]) as f32 / unit,
                };
                let n = a[plane].len() / bits.div_ceil(8) as usize;
                (0..n).map(|i| (read(&a[plane], i) - read(&middle[plane], i)).abs()).sum::<f32>() / n as f32
            };
            let results = [0, 1, 2].map(|n| (apart(&made, n), apart(&first, n)));
            println!("{bits} bits, off by (made, repeated): {results:.2?}");
            assert!(results[0].0 < 2.0 && results[0].1 > 8.0, "{results:?}");
            assert!(results[1].0 < 1.5 && results[2].0 < 1.0, "{results:?}");
        }
        close();
    }
}
