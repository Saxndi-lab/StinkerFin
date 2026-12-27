//! Draws the player controls as ASS vector events on top of the video.
//!
//! mpv composes these itself, so controls stay sharp, work over HDR video, and
//! need no transparent window above the player.

use std::fmt::Write;

use egui::{Pos2, Rect, pos2};

pub const WHITE: u32 = 0xFFFFFF;

/// Colours are 0xRRGGBB; positions and sizes are physical pixels.
pub struct Canvas {
    out: String,
    /// Multiplies the opacity of everything drawn.
    pub opacity: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left = 4,
    Center = 5,
    Right = 6,
}

impl Canvas {
    pub fn new(opacity: f32) -> Self {
        Self { out: String::with_capacity(8192), opacity }
    }

    pub fn finish(self) -> String {
        self.out
    }

    fn head(&mut self, align: u8, pos: Pos2, color: u32, alpha: f32, blur: f32) {
        let a = 255 - ((alpha * self.opacity).clamp(0.0, 1.0) * 255.0).round() as u32;
        let (r, g, b) = (color >> 16 & 0xFF, color >> 8 & 0xFF, color & 0xFF);
        if !self.out.is_empty() {
            self.out.push('\n');
        }
        let _ = write!(
            self.out,
            "{{\\an{align}\\pos({:.1},{:.1})\\bord0\\shad0\\1c&H{b:02X}{g:02X}{r:02X}&\\1a&H{a:02X}&",
            pos.x, pos.y
        );
        if blur > 0.0 {
            let _ = write!(self.out, "\\blur{blur:.1}");
        }
    }

    pub fn rect(&mut self, r: Rect, radius: f32, color: u32, alpha: f32) {
        self.shape(r, radius, color, alpha, 0.0);
    }

    pub fn shadow(&mut self, r: Rect, color: u32, alpha: f32, blur: f32) {
        self.shape(r, 0.0, color, alpha, blur);
    }

    fn shape(&mut self, r: Rect, radius: f32, color: u32, alpha: f32, blur: f32) {
        if r.width() <= 0.0 || r.height() <= 0.0 {
            return;
        }
        self.head(7, r.min, color, alpha, blur);
        self.out.push_str("\\p1}");
        rounded_path(&mut self.out, r.width(), r.height(), radius);
    }

    pub fn circle(&mut self, center: Pos2, radius: f32, color: u32, alpha: f32) {
        self.rect(Rect::from_center_size(center, egui::Vec2::splat(radius * 2.0)), radius, color, alpha);
    }

    pub fn icon(&mut self, center: Pos2, size: f32, glyph: &str, fill: bool, color: u32, alpha: f32) {
        self.head(5, center, color, alpha, 0.0);
        let font = if fill { "Phosphor-Fill" } else { "Phosphor" };
        let _ = write!(self.out, "\\fn{font}\\fs{size:.1}\\b0}}{glyph}");
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, pos: Pos2, align: Align, size: f32, bold: bool, color: u32, alpha: f32, text: &str) {
        self.head(align as u8, pos, color, alpha, 0.0);
        // libass sizes fonts by ascent + descent, which is 1.21 em for Inter.
        let _ = write!(
            self.out,
            "\\q2\\fnInter\\fs{:.1}\\b{}}}{}",
            size * 1.21,
            if bold { 700 } else { 400 },
            escape(text)
        );
    }
}

fn rounded_path(out: &mut String, w: f32, h: f32, radius: f32) {
    let r = radius.min(w / 2.0).min(h / 2.0);
    if r <= 0.0 {
        let _ = write!(out, "m 0 0 l {w:.1} 0 {w:.1} {h:.1} 0 {h:.1}");
        return;
    }
    let c = r * 0.4477; // distance of Bézier handles from the corner
    let _ = write!(
        out,
        "m {r:.1} 0 l {:.1} 0 b {:.1} 0 {w:.1} {c:.1} {w:.1} {r:.1} l {w:.1} {:.1} b {w:.1} {:.1} {:.1} {h:.1} {:.1} {h:.1} \
         l {r:.1} {h:.1} b {c:.1} {h:.1} 0 {:.1} 0 {:.1} l 0 {r:.1} b 0 {c:.1} {c:.1} 0 {r:.1} 0",
        w - r,
        w - c,
        h - r,
        h - c,
        w - c,
        w - r,
        h - c,
        h - r,
    );
}

/// Keeps titles from being read as ASS markup.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            // A zero-width joiner after the backslash stops escapes such as \N.
            '\\' => out.push_str("\\\u{2060}"),
            '{' => out.push_str("\\{"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Shortens `s` to roughly `width` pixels at `size`.
pub fn ellipsize(s: &str, size: f32, width: f32) -> String {
    let max = (width / (size * 0.54)).max(4.0) as usize;
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut t: String = s.chars().take(max - 1).collect();
    t.truncate(t.trim_end().len());
    t.push('…');
    t
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_max(pos2(x, y), pos2(x + w, y + h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_cannot_inject_markup() {
        assert_eq!(escape("a{\\b1}\nb"), "a\\{\\\u{2060}b1} b");
    }

    #[test]
    fn colours_are_written_blue_first() {
        let mut c = Canvas::new(0.5);
        c.rect(rect(0.0, 0.0, 10.0, 10.0), 0.0, 0x112233, 1.0);
        let s = c.finish();
        assert!(s.contains("\\1c&H332211&"), "{s}");
        assert!(s.contains("\\1a&H7F&"), "{s}");
    }

    #[test]
    fn ellipsize_counts_characters_not_bytes() {
        assert_eq!(ellipsize("äöüäöüäöü", 10.0, 27.0), "äöüä…");
        assert_eq!(ellipsize("short", 10.0, 500.0), "short");
    }
}
