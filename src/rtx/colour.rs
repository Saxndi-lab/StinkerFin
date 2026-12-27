//! Conversion between mpv's planar YUV frames and the packed RGB that NVIDIA's
//! libraries work with. Runs on all processor cores, with AVX2 where there is one.

use rayon::prelude::*;

/// Rows a core works on at a time. Even, so that rows sharing their colour stay together.
const BAND: usize = 32;

/// How a video turns YUV into RGB: the weights of red and blue in the brightness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Matrix {
    Weights(f32, f32),
    /// The planes hold something else, as in some Dolby Vision, and are passed on as they are.
    Raw,
}

impl Matrix {
    /// From the numbers FFmpeg and VapourSynth use.
    pub fn from_code(code: i64) -> Self {
        match code {
            1 => Self::Weights(0.2126, 0.0722),
            4 => Self::Weights(0.30, 0.11),
            5 | 6 => Self::Weights(0.299, 0.114),
            7 => Self::Weights(0.212, 0.087),
            9 | 10 => Self::Weights(0.2627, 0.0593),
            _ => Self::Raw,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub width: usize,
    pub height: usize,
    /// Bits per value: one byte for 8, two for more.
    pub bits: u32,
    /// Whether colour has half the width and half the height.
    pub half_width: bool,
    pub half_height: bool,
    pub matrix: Matrix,
    pub full_range: bool,
}

impl Layout {
    pub fn plane(&self, n: usize) -> (usize, usize) {
        match n {
            0 => (self.width, self.height),
            _ => (
                self.width.div_ceil(1 + self.half_width as usize),
                self.height.div_ceil(1 + self.half_height as usize),
            ),
        }
    }

    /// Whether RGB has ten bits per colour instead of eight.
    pub fn deep(&self) -> bool {
        self.bits > 8
    }
}

/// Three planes, or one of packed RGB in the first place.
#[derive(Clone, Copy)]
pub struct Planes {
    pub data: [*mut u8; 3],
    pub stride: [usize; 3],
}

// SAFETY: every row is only handed to one core at a time.
unsafe impl Send for Planes {}
unsafe impl Sync for Planes {}

impl Planes {
    unsafe fn row<'a, T>(&self, plane: usize, y: usize, len: usize) -> &'a mut [T] {
        // SAFETY: the callers pass rows and lengths inside the frame.
        unsafe { std::slice::from_raw_parts_mut(self.data[plane].add(y * self.stride[plane]).cast(), len) }
    }
}

trait Sample: Copy + Send + Sync + 'static {
    fn read(self) -> f32;
    fn write(v: f32) -> Self;
}

impl Sample for u8 {
    #[inline(always)]
    fn read(self) -> f32 {
        self as f32
    }
    #[inline(always)]
    fn write(v: f32) -> Self {
        // SAFETY: the callers clamp to the range of the format.
        unsafe { v.to_int_unchecked::<i32>() as u8 }
    }
}

impl Sample for u16 {
    #[inline(always)]
    fn read(self) -> f32 {
        self as f32
    }
    #[inline(always)]
    fn write(v: f32) -> Self {
        // SAFETY: as above.
        unsafe { v.to_int_unchecked::<i32>() as u16 }
    }
}

/// The factors of one conversion, for values as they are stored.
#[derive(Clone, Copy)]
struct Factors {
    y_offset: f32,
    y_scale: f32,
    c_offset: f32,
    /// What a colour difference is worth, relative to white being 1.
    c_scale: f32,
    /// Red and blue weights.
    kr: f32,
    kb: f32,
    raw: bool,
    /// The largest value of a plane and of a packed colour.
    peak: f32,
    top: f32,
}

impl Factors {
    fn new(l: &Layout) -> Self {
        let unit = (1u32 << (l.bits - 8)) as f32;
        let peak = ((1u32 << l.bits) - 1) as f32;
        let (y_offset, y_range, c_range) =
            if l.full_range { (0.0, peak, peak) } else { (16.0 * unit, 219.0 * unit, 224.0 * unit) };
        let top = if l.deep() { 1023.0 } else { 255.0 };
        let (kr, kb, raw) = match l.matrix {
            Matrix::Weights(kr, kb) => (kr, kb, false),
            Matrix::Raw => (0.0, 0.0, true),
        };
        Self {
            y_offset: if raw { 0.0 } else { y_offset },
            y_scale: if raw { 1.0 / peak } else { 1.0 / y_range },
            c_offset: if raw { 0.0 } else { 128.0 * unit },
            c_scale: if raw { 1.0 / peak } else { 1.0 / c_range },
            kr,
            kb,
            raw,
            peak,
            top,
        }
    }
}

/// `smooth` blends between the coarser colour values, which suits enlarging. Without
/// it, a picture survives the way there and back unchanged.
pub fn to_rgb(l: &Layout, yuv: Planes, rgb: *mut u8, rgb_stride: usize, smooth: bool) {
    let rgb = Planes { data: [rgb; 3], stride: [rgb_stride; 3] };
    if l.bits > 8 {
        to_rgb_with::<u16>(l, yuv, rgb, smooth);
    } else {
        to_rgb_with::<u8>(l, yuv, rgb, smooth);
    }
}

pub fn from_rgb(l: &Layout, rgb: *const u8, rgb_stride: usize, yuv: Planes, smooth: bool) {
    let rgb = Planes { data: [rgb.cast_mut(); 3], stride: [rgb_stride; 3] };
    if l.bits > 8 {
        from_rgb_with::<u16>(l, rgb, yuv, smooth);
    } else {
        from_rgb_with::<u8>(l, rgb, yuv, smooth);
    }
}

/// Runs the same code compiled for AVX2 if the processor has it.
macro_rules! fastest {
    ($plain:ident => $avx2:ident <$t:ident> ($($arg:ident: $ty:ty),*)) => {
        #[cfg(target_arch = "x86_64")]
        #[target_feature(enable = "avx2,fma")]
        #[allow(clippy::too_many_arguments)]
        unsafe fn $avx2<$t: Sample>($($arg: $ty),*) {
            $plain::<$t>($($arg),*)
        }
    };
}

fastest!(row_to_rgb => row_to_rgb_avx2<T>(f: &Factors, y: &[T], u: &[f32], v: &[f32], out: &mut [u32]));
fastest!(rgb_to_y => rgb_to_y_avx2<T>(f: &Factors, rgb: &[u32], out: &mut [T]));
fastest!(widen => widen_avx2<T>(near: &[T], far: &[T], half: bool, smooth: bool, out: &mut [f32]));
fastest!(rgb_to_uv => rgb_to_uv_avx2<T>(f: &Factors, a: &[u32], b: &[u32], half: bool, smooth: bool, u: &mut [T], v: &mut [T], line: &mut [[f32; 3]]));

fn avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma");
    #[cfg(not(target_arch = "x86_64"))]
    false
}

macro_rules! run {
    ($fast:expr, $plain:ident, $avx2:ident, $t:ident, $($arg:expr),*) => {{
        #[cfg(target_arch = "x86_64")]
        if $fast {
            // SAFETY: `$fast` is only set on processors with these instructions.
            unsafe { $avx2::<$t>($($arg),*) }
        } else {
            $plain::<$t>($($arg),*)
        }
        #[cfg(not(target_arch = "x86_64"))]
        $plain::<$t>($($arg),*)
    }};
}

fn to_rgb_with<T: Sample>(l: &Layout, yuv: Planes, rgb: Planes, smooth: bool) {
    let (f, fast, l) = (Factors::new(l), avx2(), *l);
    let (cw, ch) = l.plane(1);
    (0..l.height.div_ceil(BAND)).into_par_iter().for_each_init(
        || (vec![0f32; l.width + 2], vec![0f32; l.width + 2]),
        |(u, v), band| {
            for y in band * BAND..((band + 1) * BAND).min(l.height) {
                // The rows of colour above and below this one.
                let near = if l.half_height { y / 2 } else { y };
                let far = match () {
                    () if !l.half_height || !smooth => near,
                    () if y % 2 == 0 => near.saturating_sub(1),
                    () => (near + 1).min(ch - 1),
                };
                // SAFETY: the rows are inside the frame, and only this core writes to row `y`.
                let (luma, out, planes) = unsafe {
                    let c = |p, row| &*yuv.row::<T>(p, row, cw);
                    let planes = [(c(1, near), c(1, far)), (c(2, near), c(2, far))];
                    (&*yuv.row::<T>(0, y, l.width), rgb.row::<u32>(0, y, l.width), planes)
                };
                for (line, (near, far)) in [&mut *u, &mut *v].into_iter().zip(planes) {
                    run!(fast, widen, widen_avx2, T, near, far, l.half_width, smooth, line);
                }
                run!(fast, row_to_rgb, row_to_rgb_avx2, T, &f, luma, u, v, out);
            }
        },
    );
}

/// A row of colour at the full width. Values sit on the left pixel of each pair.
#[inline(always)]
fn widen<T: Sample>(near: &[T], far: &[T], half: bool, smooth: bool, out: &mut [f32]) {
    let n = near.len();
    let far = &far[..n];
    let mix = |a: T, b: T| a.read() * 0.75 + b.read() * 0.25;
    if !half {
        for ((o, a), b) in out.iter_mut().zip(near).zip(far) {
            *o = mix(*a, *b);
        }
        return;
    }
    let (pairs, _) = out.as_chunks_mut::<2>();
    let pairs = &mut pairs[..n];
    for i in 0..n {
        let c = mix(near[i], far[i]);
        pairs[i] = [c, c];
    }
    if smooth {
        for i in 0..n - 1 {
            pairs[i][1] = (pairs[i][0] + mix(near[i + 1], far[i + 1])) * 0.5;
        }
    }
}

#[inline(always)]
fn row_to_rgb<T: Sample>(f: &Factors, y: &[T], u: &[f32], v: &[f32], out: &mut [u32]) {
    let n = y.len();
    let (u, v, out) = (&u[..n], &v[..n], &mut out[..n]);
    let kg = 1.0 - f.kr - f.kb;
    let c = f.c_scale * f.top;
    let (rv, bu) = (2.0 * (1.0 - f.kr) * c, 2.0 * (1.0 - f.kb) * c);
    let (gu, gv) = (-bu * f.kb / kg, -rv * f.kr / kg);
    let (ys, yo, co, top, raw, deep) = (f.y_scale * f.top, f.y_offset, f.c_offset, f.top, f.raw, f.top > 255.0);
    let fit = |x: f32| {
        let x = (x + 0.5).max(0.0).min(top);
        // SAFETY: clamped to at most 1023 right before.
        unsafe { x.to_int_unchecked::<i32>() as u32 }
    };
    for i in 0..n {
        let luma = (y[i].read() - yo) * ys;
        let (cb, cr) = (u[i] - co, v[i] - co);
        let (r, g, b) = if raw {
            (fit(luma), fit(cb * c), fit(cr * c))
        } else {
            (fit(luma + rv * cr), fit(luma + gu * cb + gv * cr), fit(luma + bu * cb))
        };
        out[i] = if deep { r | g << 10 | b << 20 | 3 << 30 } else { r | g << 8 | b << 16 | 255 << 24 };
    }
}

#[inline(always)]
fn unpack(v: u32, deep: bool) -> [f32; 3] {
    let (bits, mask) = if deep { (10, 1023) } else { (8, 255) };
    [(v & mask) as i32 as f32, (v >> bits & mask) as i32 as f32, (v >> (2 * bits) & mask) as i32 as f32]
}

fn from_rgb_with<T: Sample>(l: &Layout, rgb: Planes, yuv: Planes, smooth: bool) {
    let (f, fast, l) = (Factors::new(l), avx2(), *l);
    let (cw, _) = l.plane(1);
    (0..l.height.div_ceil(BAND)).into_par_iter().for_each_init(
        || vec![[0f32; 3]; l.width + 2],
        |line, band| {
            for y in band * BAND..((band + 1) * BAND).min(l.height) {
                // SAFETY: as in `to_rgb_with`. Rows that share their colour are in the same band.
                let (this, luma) = unsafe { (&*rgb.row::<u32>(0, y, l.width), yuv.row::<T>(0, y, l.width)) };
                run!(fast, rgb_to_y, rgb_to_y_avx2, T, &f, this, luma);
                if l.half_height && y % 2 == 1 {
                    continue;
                }
                let below = if l.half_height { (y + 1).min(l.height - 1) } else { y };
                let row = if l.half_height { y / 2 } else { y };
                // SAFETY: as above.
                let (below, u, v) =
                    unsafe { (&*rgb.row::<u32>(0, below, l.width), yuv.row::<T>(1, row, cw), yuv.row::<T>(2, row, cw)) };
                run!(fast, rgb_to_uv, rgb_to_uv_avx2, T, &f, this, below, l.half_width, smooth, u, v, line);
            }
        },
    );
}

#[inline(always)]
fn rgb_to_y<T: Sample>(f: &Factors, rgb: &[u32], out: &mut [T]) {
    let n = rgb.len();
    let out = &mut out[..n];
    let deep = f.top > 255.0;
    let scale = 1.0 / (f.y_scale * f.top);
    let (r, g, b) = if f.raw { (1.0, 0.0, 0.0) } else { (f.kr, 1.0 - f.kr - f.kb, f.kb) };
    let (r, g, b, offset, peak) = (r * scale, g * scale, b * scale, f.y_offset + 0.5, f.peak);
    for i in 0..n {
        let c = unpack(rgb[i], deep);
        out[i] = T::write((c[0] * r + c[1] * g + c[2] * b + offset).max(0.0).min(peak));
    }
}

/// One row of colour from the two rows of the picture it stands for.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn rgb_to_uv<T: Sample>(
    f: &Factors,
    a: &[u32],
    b: &[u32],
    half: bool,
    smooth: bool,
    u: &mut [T],
    v: &mut [T],
    line: &mut [[f32; 3]],
) {
    let n = a.len();
    let deep = f.top > 255.0;
    let (b, line) = (&b[..n], &mut line[..n + 2]);
    // The first and last values are repeated, so there is always a neighbour.
    for i in 0..n {
        let (p, q) = (unpack(a[i], deep), unpack(b[i], deep));
        line[i + 1] = [p[0] + q[0], p[1] + q[1], p[2] + q[2]];
    }
    line[0] = line[1];
    line[n + 1] = line[n];

    let c = 1.0 / (f.c_scale * f.top);
    let kg = 1.0 - f.kr - f.kb;
    let (us, vs) = (0.5 / (1.0 - f.kb) * c, 0.5 / (1.0 - f.kr) * c);
    let (to_u, to_v) = if f.raw {
        ([0.0, c, 0.0], [0.0, 0.0, c])
    } else {
        ([-f.kr * us, -kg * us, (1.0 - f.kb) * us], [(1.0 - f.kr) * vs, -kg * vs, -f.kb * vs])
    };
    let (offset, peak) = (f.c_offset + 0.5, f.peak);
    let mut put = |i: usize, rgb: [f32; 3]| {
        let dot = |w: [f32; 3]| (rgb[0] * w[0] + rgb[1] * w[1] + rgb[2] * w[2] + offset).max(0.0).min(peak);
        u[i] = T::write(dot(to_u));
        v[i] = T::write(dot(to_v));
    };
    if !half {
        for i in 0..n {
            let p = line[i + 1];
            put(i, [p[0] * 0.5, p[1] * 0.5, p[2] * 0.5]);
        }
        return;
    }
    let (before, here, after) = if smooth { (0.125, 0.25, 0.125) } else { (0.0, 0.25, 0.25) };
    for i in 0..n.div_ceil(2) {
        let (p, q, r) = (line[2 * i], line[2 * i + 1], line[2 * i + 2]);
        let mix = |k: usize| p[k] * before + q[k] * here + r[k] * after;
        put(i, [mix(0), mix(1), mix(2)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planes(data: &mut [Vec<u8>; 3], stride: [usize; 3]) -> Planes {
        Planes { data: data.each_mut().map(|p| p.as_mut_ptr()), stride }
    }

    fn there_and_back(l: Layout, smooth: bool) -> i32 {
        let size = if l.bits > 8 { 2 } else { 1 };
        let stride = [0, 1, 2].map(|n| l.plane(n).0 * size);
        let make = || [0, 1, 2].map(|n| vec![0u8; stride[n] * l.plane(n).1]);
        let (mut from, mut to) = (make(), make());
        // Soft waves in colours every screen can show.
        for n in 0..3 {
            let (w, h) = l.plane(n);
            for (y, x) in (0..h).flat_map(|y| (0..w).map(move |x| (y, x))) {
                let wave = ((x as f32 / w as f32 * 9.0 + n as f32).sin() + (y as f32 / h as f32 * 7.0).cos()) / 2.0;
                let v = if n == 0 { 126.0 + wave * 50.0 } else { 128.0 + wave * 30.0 };
                let v = (v * (1u32 << (l.bits - 8)) as f32) as u16;
                let at = y * stride[n] + x * size;
                from[n][at..at + size].copy_from_slice(&v.to_le_bytes()[..size]);
            }
        }
        let mut rgb = vec![0u32; l.width * l.height];
        let rgb = rgb.as_mut_ptr().cast::<u8>();
        to_rgb(&l, planes(&mut from, stride), rgb, l.width * 4, smooth);
        from_rgb(&l, rgb, l.width * 4, planes(&mut to, stride), smooth);
        let value = |data: &[u8], i: usize| match size {
            1 => data[i] as i32,
            _ => u16::from_le_bytes([data[2 * i], data[2 * i + 1]]) as i32,
        };
        (0..3)
            .flat_map(|n| (0..from[n].len() / size).map(move |i| (n, i)))
            .map(|(n, i)| (value(&from[n], i) - value(&to[n], i)).abs())
            .max()
            .unwrap()
    }

    #[test]
    fn a_picture_survives_the_way_there_and_back() {
        let hd = Layout {
            width: 322,
            height: 182,
            bits: 8,
            half_width: true,
            half_height: true,
            matrix: Matrix::from_code(1),
            full_range: false,
        };
        assert!(there_and_back(hd, false) <= 1);
        assert!(there_and_back(hd, true) <= 2);
        for matrix in [Matrix::from_code(9), Matrix::from_code(6), Matrix::Raw] {
            for full_range in [false, true] {
                // One step of ten bits, as RGB has.
                assert!(there_and_back(Layout { bits: 10, matrix, full_range, ..hd }, false) <= 2);
                assert!(there_and_back(Layout { bits: 16, matrix, full_range, ..hd }, false) <= 96);
            }
        }
        assert!(there_and_back(Layout { half_height: false, ..hd }, false) <= 1);
        assert!(there_and_back(Layout { half_height: false, half_width: false, ..hd }, false) <= 1);
    }

    #[test]
    fn known_colours_come_out_right() {
        let l = Layout {
            width: 2,
            height: 2,
            bits: 8,
            half_width: true,
            half_height: true,
            matrix: Matrix::from_code(1),
            full_range: false,
        };
        // White, black, and the red and blue of HD video.
        for (y, u, v, rgb) in
            [(235, 128, 128, 0xffffffffu32), (16, 128, 128, 0xff000000), (63, 102, 240, 0xff0000ff), (32, 240, 118, 0xffff0000)]
        {
            let mut from = [vec![y; 4], vec![u], vec![v]];
            let mut out = [0u32; 4];
            to_rgb(&l, planes(&mut from, [2, 1, 1]), out.as_mut_ptr().cast(), 8, true);
            for shift in [0, 8, 16, 24] {
                let (got, want) = ((out[0] >> shift & 255) as i32, (rgb >> shift & 255) as i32);
                assert!((got - want).abs() <= 1, "{:08x} instead of {rgb:08x}", out[0]);
            }
        }
    }

    /// How long frames take: `cargo test --release -- --ignored --nocapture speed_at_4k`.
    #[test]
    #[ignore]
    fn speed_at_4k() {
        for bits in [8, 10] {
            let l = Layout {
                width: 3840,
                height: 2160,
                bits,
                half_width: true,
                half_height: true,
                matrix: Matrix::from_code(1),
                full_range: false,
            };
            let size = if bits > 8 { 2 } else { 1 };
            let stride = [0, 1, 2].map(|n| l.plane(n).0 * size);
            let mut data = [0, 1, 2].map(|n| vec![8u8; stride[n] * l.plane(n).1]);
            let mut rgb = vec![0u32; l.width * l.height];
            let rgb = rgb.as_mut_ptr().cast::<u8>();
            let time = |work: &mut dyn FnMut()| {
                work();
                let start = std::time::Instant::now();
                (0..30).for_each(|_| work());
                start.elapsed().as_secs_f32() * 1000.0 / 30.0
            };
            let there = time(&mut || to_rgb(&l, planes(&mut data, stride), rgb, l.width * 4, true));
            let back = time(&mut || from_rgb(&l, rgb, l.width * 4, planes(&mut data, stride), true));
            println!("{bits} bits: {there:.1} ms to RGB, {back:.1} ms back");
        }
    }
}
