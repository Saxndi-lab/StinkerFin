use egui::{Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Visuals, vec2};

pub const BG: Color32 = Color32::from_rgb(12, 13, 18);
pub const SIDEBAR: Color32 = Color32::from_rgb(16, 18, 25);
pub const SURFACE: Color32 = Color32::from_rgb(25, 27, 37);
pub const SURFACE_HOVER: Color32 = Color32::from_rgb(36, 39, 53);
pub const LINE: Color32 = Color32::from_rgb(38, 41, 55);
pub const TEXT: Color32 = Color32::from_rgb(238, 239, 245);
pub const MUTED: Color32 = Color32::from_rgb(154, 158, 176);
pub const ACCENT: Color32 = Color32::from_rgb(157, 123, 255);
pub const ACCENT_DEEP: Color32 = Color32::from_rgb(118, 82, 226);
pub const DANGER: Color32 = Color32::from_rgb(255, 118, 128);
pub const WARN: Color32 = Color32::from_rgb(255, 200, 110);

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
    ctx.all_styles_mut(|style| {
        let mut v = Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = SURFACE;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(10);
        v.extreme_bg_color = Color32::from_rgb(19, 21, 29);
        v.selection.bg_fill = ACCENT_DEEP;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = ACCENT;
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
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
        v.widgets.inactive.weak_bg_fill = SURFACE;
        v.widgets.inactive.bg_fill = SURFACE_HOVER;
        v.widgets.hovered.weak_bg_fill = SURFACE_HOVER;
        v.widgets.hovered.bg_fill = SURFACE_HOVER;
        v.widgets.active.weak_bg_fill = ACCENT_DEEP;
        v.widgets.active.bg_fill = ACCENT_DEEP;
        v.widgets.open.weak_bg_fill = SURFACE_HOVER;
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
    });
}
