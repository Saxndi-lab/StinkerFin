use egui::{ScrollArea, Ui};

use super::theme::{self, Weight, font};
use super::widgets::{PAGE_MARGIN, section_title};
use super::{Action, Cx};
use crate::discord::{Status, is_app_id};

const BITRATES: [(i64, &str); 7] = [
    (0, "Original quality"),
    (80_000_000, "80 Mbit/s"),
    (40_000_000, "40 Mbit/s"),
    (20_000_000, "20 Mbit/s"),
    (10_000_000, "10 Mbit/s"),
    (4_000_000, "4 Mbit/s"),
    (2_000_000, "2 Mbit/s"),
];

pub fn ui(ui: &mut Ui, cx: &mut Cx, user: &str, server: &str) {
    let before = cx.settings.clone();
    ScrollArea::vertical().id_salt("settings").auto_shrink(false).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(PAGE_MARGIN as i8, 24)).show(ui, |ui| {
            ui.set_max_width(720.0);
            ui.heading("Settings");
            ui.add_space(12.0);

            section(ui, "Video", |ui| {
                toggle(
                    ui,
                    &mut cx.settings.hardware_decoding,
                    "Hardware decoding",
                    "Uses the graphics card. Falls back to the processor for formats it can't decode.",
                );
                toggle(
                    ui,
                    &mut cx.settings.hdr_output,
                    "HDR output",
                    "Sends HDR to the screen when HDR is on in Windows. Otherwise HDR is converted to SDR.",
                );
                setting(ui, "Streaming quality", "Below original quality, the server converts the video.", |ui| {
                    let current = BITRATES.iter().find(|b| b.0 == cx.settings.max_bitrate).unwrap_or(&BITRATES[0]);
                    egui::ComboBox::from_id_salt("bitrate").selected_text(current.1).width(170.0).show_ui(ui, |ui| {
                        for (rate, label) in BITRATES {
                            ui.selectable_value(&mut cx.settings.max_bitrate, rate, label);
                        }
                    });
                });
            });
            section(ui, "Audio", |ui| {
                toggle(
                    ui,
                    &mut cx.settings.audio_passthrough,
                    "Pass sound through to a receiver",
                    "Sends Dolby and DTS unchanged over HDMI. Leave off for speakers and headphones.",
                );
                toggle(
                    ui,
                    &mut cx.settings.audio_exclusive,
                    "Exclusive audio",
                    "Bypasses the Windows mixer. Other apps are silent while something plays.",
                );
            });
            section(ui, "Playback", |ui| {
                toggle(
                    ui,
                    &mut cx.settings.autoplay_next,
                    "Play the next episode automatically",
                    "Continues with the next episode or track when one ends.",
                );
                setting(ui, "Subtitle size", "Applies to text subtitles.", |ui| {
                    ui.add(
                        egui::Slider::new(&mut cx.settings.subtitle_scale, 0.5..=2.0)
                            .step_by(0.1)
                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0)),
                    );
                });
            });
            section(ui, "Discord", |ui| discord(ui, cx));
            section(ui, "Account", |ui| {
                setting(ui, user, server, |ui| {
                    if ui.button("Sign out").clicked() {
                        cx.actions.push(Action::SignOut);
                    }
                });
            });
            let about = format!("{} {}  ·  Video by mpv and FFmpeg", crate::APP_NAME, env!("CARGO_PKG_VERSION"));
            ui.label(egui::RichText::new(about).small().color(theme::MUTED));
        });
    });
    if *cx.settings != before {
        cx.actions.push(Action::SaveSettings);
    }
}

fn discord(ui: &mut Ui, cx: &mut Cx) {
    toggle(
        ui,
        &mut cx.settings.discord,
        "Show what I'm watching",
        "Friends see the title and how far in you are. Needs the Discord desktop app.",
    );
    if !cx.settings.discord {
        return;
    }
    setting(ui, "Application ID", "Discord requires one for any app that sets a status. It's free.", |ui| {
        let id = &mut cx.settings.discord_app_id;
        let edit = egui::TextEdit::singleline(id).hint_text("17 to 20 digits").desired_width(190.0);
        if ui.add(edit.margin(egui::Margin::symmetric(12, 9))).changed() {
            id.retain(|c| c.is_ascii_digit());
        }
    });
    let id = &cx.settings.discord_app_id;
    let (color, text) = match &cx.discord {
        _ if id.is_empty() => (
            theme::MUTED,
            "Create an application named Tidefin on the page below, then paste its Application ID here.".to_owned(),
        ),
        _ if !is_app_id(id) => (theme::WARN, "That ID isn't complete.".to_owned()),
        Status::Connected => (theme::ACCENT, "Connected to Discord".to_owned()),
        Status::Rejected(why) => (theme::DANGER, format!("Discord didn't accept this ID: {why}")),
        Status::Off | Status::Searching => (theme::MUTED, "Looking for the Discord app…".to_owned()),
    };
    ui.colored_label(color, text);
    ui.hyperlink("https://discord.com/developers/applications");
    ui.add_space(4.0);
}

fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    section_title(ui, title);
    egui::Frame::new().fill(theme::SURFACE).corner_radius(12).inner_margin(egui::Margin::symmetric(20, 12)).show(
        ui,
        |ui| {
            ui.set_width(ui.available_width());
            // Buttons need to stand out from the panel, which has their usual colour.
            ui.visuals_mut().widgets.inactive.weak_bg_fill = theme::SURFACE_HOVER;
            ui.visuals_mut().widgets.hovered.weak_bg_fill = theme::LINE;
            content(ui);
        },
    );
    ui.add_space(14.0);
}

fn setting(ui: &mut Ui, title: &str, detail: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(52.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            control(ui);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add_space(5.0);
                ui.label(egui::RichText::new(title).font(font(14.5, Weight::Medium)));
                ui.label(egui::RichText::new(detail).font(font(12.5, Weight::Regular)).color(theme::MUTED));
            });
        });
    });
}

fn toggle(ui: &mut Ui, on: &mut bool, title: &str, detail: &str) {
    setting(ui, title, detail, |ui| {
        let (rect, mut response) = ui.allocate_exact_size(egui::vec2(44.0, 24.0), egui::Sense::click());
        if response.clicked() {
            *on = !*on;
            response.mark_changed();
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *on, title));
        let t = ui.ctx().animate_bool_responsive(response.id, *on);
        let fill = theme::SURFACE_HOVER.lerp_to_gamma(theme::ACCENT_DEEP, t);
        ui.painter().rect_filled(rect, 12.0, fill);
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect.expand(2.0),
                14.0,
                egui::Stroke::new(1.5, theme::ACCENT),
                egui::StrokeKind::Outside,
            );
        }
        let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
        ui.painter().circle_filled(egui::pos2(x, rect.center().y), 9.0, egui::Color32::WHITE);
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    });
}
