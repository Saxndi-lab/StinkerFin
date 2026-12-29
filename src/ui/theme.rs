use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};

use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Visuals, vec2};

use crate::config::{Background, Look};

pub const TEXT: Color32 = Color32::from_rgb(238, 239, 245);
pub const MUTED: Color32 = Color32::from_rgb(154, 158, 176);
pub const DANGER: Color32 = Color32::from_rgb(255, 118, 128);
pub const WARN: Color32 = Color32::from_rgb(255, 200, 110);

/// The shades of one background, from the page to the lines on it.
struct Shades {
    bg: Color32,
    sidebar: Color32,
    surface: Color32,
    surface_hover: Color32,
    line: Color32,
    input: Color32,
}

const fn shades(c: [[u8; 3]; 6]) -> Shades {
    const fn rgb(c: [u8; 3]) -> Color32 {
        Color32::from_rgb(c[0], c[1], c[2])
    }
    Shades {
        bg: rgb(c[0]),
        sidebar: rgb(c[1]),
        surface: rgb(c[2]),
        surface_hover: rgb(c[3]),
        line: rgb(c[4]),
        input: rgb(c[5]),
    }
}

/// In the order of `Background`, and then black for OLED screens, where nothing but what
/// is pointed at is lighter than black. Lines keep things apart there.
static SHADES: [Shades; 5] = [
    shades([[12, 13, 18], [16, 18, 25], [25, 27, 37], [36, 39, 53], [38, 41, 55], [19, 21, 29]]),
    shades([[0, 0, 0], [8, 8, 10], [20, 20, 24], [33, 33, 39], [38, 38, 45], [14, 14, 17]]),
    shades([[22, 22, 24], [27, 27, 30], [36, 36, 40], [49, 49, 54], [54, 54, 60], [30, 30, 33]]),
    shades([[9, 16, 26], [12, 21, 34], [19, 32, 49], [28, 45, 67], [33, 51, 74], [14, 25, 39]]),
    shades([[0, 0, 0], [0, 0, 0], [0, 0, 0], [30, 30, 35], [46, 46, 53], [0, 0, 0]]),
];
const OLED: usize = 4;
static BACKGROUND: AtomicUsize = AtomicUsize::new(0);
static ACCENT: AtomicU32 = AtomicU32::new(0x9D7BFF);
static ACCENT_DEEP: AtomicU32 = AtomicU32::new(0x7652E2);

fn current() -> &'static Shades {
    &SHADES[BACKGROUND.load(Relaxed)]
}

pub fn bg() -> Color32 {
    current().bg
}

pub fn sidebar() -> Color32 {
    current().sidebar
}

pub fn surface() -> Color32 {
    current().surface
}

pub fn surface_hover() -> Color32 {
    current().surface_hover
}

pub fn line() -> Color32 {
    current().line
}

fn is_oled() -> bool {
    BACKGROUND.load(Relaxed) == OLED
}

/// Around whatever has the colour of `surface`, where that is no different from the page.
pub fn outline() -> Stroke {
    if is_oled() { Stroke::new(1.0, line()) } else { Stroke::NONE }
}

/// Fills the area of an entry in a list, lighter while it is pointed at.
pub fn card(ui: &egui::Ui, rect: egui::Rect, radius: f32, lit: bool) {
    let fill = if lit { surface_hover() } else { surface() };
    ui.painter().rect(rect, radius, fill, outline(), egui::StrokeKind::Inside);
}

/// The page, a card on it and a line, in a background that isn't necessarily in use.
pub fn sample(background: Background, oled: bool) -> [Color32; 3] {
    let s = &SHADES[if oled { OLED } else { background as usize }];
    [s.bg, if oled { s.surface_hover } else { s.surface }, s.line]
}

/// For the player's menus, as 0xRRGGBB.
pub fn panel_hex() -> u32 {
    if is_oled() { 0 } else { 0x14161D }
}

/// For the title bar of the window as 0xRRGGBB, if it shouldn't look like in other apps.
pub fn title_bar() -> Option<u32> {
    is_oled().then_some(0)
}

pub fn rgb([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

/// For text and icons on the background.
pub fn accent() -> Color32 {
    from_hex(accent_hex())
}

/// As 0xRRGGBB, for the player's controls.
pub fn accent_hex() -> u32 {
    ACCENT.load(Relaxed)
}

/// For buttons with white text on them.
pub fn accent_deep() -> Color32 {
    from_hex(ACCENT_DEEP.load(Relaxed))
}

fn from_hex(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

fn to_hex(c: [f32; 3]) -> u32 {
    c.iter().fold(0, |hex, v| hex << 8 | v.round().clamp(0.0, 255.0) as u32)
}

/// Perceived brightness from 0 to 1, as in the web's contrast rules.
fn luminance(c: [f32; 3]) -> f32 {
    let linear = |v: f32| {
        let v = v / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * linear(c[0]) + 0.7152 * linear(c[1]) + 0.0722 * linear(c[2])
}

/// Any colour can be picked, so it is lightened until it stands out on the background,
/// and darkened until white text is readable on it.
fn accents(picked: [u8; 3]) -> (u32, u32) {
    let (mut light, mut deep) = (picked.map(f32::from), picked.map(f32::from));
    while luminance(light) < 0.2 {
        light = light.map(|v| v + (255.0 - v) * 0.06);
    }
    // White on this brightness has a contrast of 4.5.
    while luminance(deep) > 0.183 {
        deep = deep.map(|v| v * 0.97);
    }
    (to_hex(light), to_hex(deep))
}

/// Switches to the user's colours.
pub fn apply(ctx: &egui::Context, look: &Look) {
    let (light, deep) = accents(look.accent);
    ACCENT.store(light, Relaxed);
    ACCENT_DEEP.store(deep, Relaxed);
    let oled = look.oled && look.background == Background::Black;
    BACKGROUND.store(if oled { OLED } else { look.background as usize }, Relaxed);
    ctx.all_styles_mut(style);
}

#[derive(Clone, Copy)]
pub enum Weight {
    Regular,
    Medium,
    SemiBold,
    Bold,
}

pub fn font(size: f32, weight: Weight) -> FontId {
    let family = match weight {
        Weight::Regular => FontFamily::Proportional,
        Weight::Medium => FontFamily::Name("medium".into()),
        Weight::SemiBold => FontFamily::Name("semibold".into()),
        Weight::Bold => FontFamily::Name("bold".into()),
    };
    FontId::new(size, family)
}

pub fn icon_font(size: f32, fill: bool) -> FontId {
    FontId::new(size, FontFamily::Name(if fill { "icons-fill" } else { "icons" }.into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::empty();
    let files: [(&str, &'static [u8]); 6] = [
        ("inter", include_bytes!("../../assets/fonts/Inter-Regular.otf")),
        ("inter-medium", include_bytes!("../../assets/fonts/Inter-Medium.otf")),
        ("inter-semibold", include_bytes!("../../assets/fonts/Inter-SemiBold.otf")),
        ("inter-bold", include_bytes!("../../assets/fonts/Inter-Bold.otf")),
        ("phosphor", include_bytes!("../../assets/fonts/Phosphor.ttf")),
        ("phosphor-fill", include_bytes!("../../assets/fonts/Phosphor-Fill.ttf")),
    ];
    for (name, bytes) in files {
        fonts.font_data.insert(name.into(), FontData::from_static(bytes).into());
    }
    for (family, font) in [
        (FontFamily::Proportional, "inter"),
        (FontFamily::Monospace, "inter"),
        (FontFamily::Name("medium".into()), "inter-medium"),
        (FontFamily::Name("semibold".into()), "inter-semibold"),
        (FontFamily::Name("bold".into()), "inter-bold"),
    ] {
        fonts.families.insert(family, vec![font.into()]);
    }
    fonts.families.insert(FontFamily::Name("icons".into()), vec!["phosphor".into()]);
    fonts.families.insert(FontFamily::Name("icons-fill".into()), vec!["phosphor-fill".into()]);
    ctx.set_fonts(fonts);

    ctx.options_mut(|o| {
        o.theme_preference = egui::ThemePreference::Dark;
        o.zoom_with_keyboard = true;
    });
}

/// How far a turn of the mouse wheel goes. 1 is what egui does by itself.
pub fn set_scroll_speed(ctx: &egui::Context, speed: f32) {
    // The settings file can say anything.
    let speed = if speed.is_finite() { speed.clamp(0.5, 10.0) } else { 1.0 };
    let usual = egui::InputOptions::default().line_scroll_speed;
    ctx.options_mut(|o| o.input_options.line_scroll_speed = usual * speed);
}

fn style(style: &mut egui::Style) {
    let mut v = Visuals::dark();
    v.panel_fill = bg();
    v.window_fill = surface();
    v.window_stroke = Stroke::new(1.0, line());
    v.window_corner_radius = CornerRadius::same(12);
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = current().input;
    v.selection.bg_fill = accent_deep();
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = accent();
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = CornerRadius::same(8);
        w.expansion = 0.0;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke.color = TEXT;
    }
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.open] {
        w.bg_stroke = outline();
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, line());
    v.widgets.inactive.weak_bg_fill = surface();
    v.widgets.inactive.bg_fill = surface_hover();
    v.widgets.hovered.weak_bg_fill = surface_hover();
    v.widgets.hovered.bg_fill = surface_hover();
    v.widgets.active.weak_bg_fill = accent_deep();
    v.widgets.active.bg_fill = accent_deep();
    v.widgets.open.weak_bg_fill = surface_hover();
    style.visuals = v;
    style.spacing.item_spacing = vec2(10.0, 10.0);
    style.spacing.button_padding = vec2(14.0, 8.0);
    style.spacing.interact_size.y = 36.0;
    style.spacing.scroll = egui::style::ScrollStyle::floating();
    style.interaction.selectable_labels = false;
    style.text_styles = [
        (egui::TextStyle::Small, font(12.0, Weight::Regular)),
        (egui::TextStyle::Body, font(14.0, Weight::Regular)),
        (egui::TextStyle::Button, font(14.0, Weight::Medium)),
        (egui::TextStyle::Heading, font(26.0, Weight::Bold)),
        (egui::TextStyle::Monospace, font(13.0, Weight::Regular)),
    ]
    .into();
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_accent_stays_readable() {
        for picked in [[0, 0, 0], [255, 255, 255], [0, 0, 255], [255, 230, 0], [157, 123, 255]] {
            let (light, deep) = accents(picked);
            let parts = |c: u32| [16, 8, 0].map(|s| (c >> s & 255) as f32);
            assert!(luminance(parts(light)) > 0.19, "{picked:?}");
            assert!(luminance(parts(deep)) < 0.19, "{picked:?}");
        }
        assert_eq!(accents([157, 123, 255]).0, 0x9D7BFF);
    }
}
