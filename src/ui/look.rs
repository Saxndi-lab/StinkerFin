//! The panel that customizes the home page and the app's colours.

use egui::ecolor::Hsva;
use egui::{Color32, CursorIcon, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font};
use super::widgets::{icon_button, icon_text, switch};
use crate::config::{Background, Banner, CardSize, HomeRow, Look};

const ACCENTS: [([u8; 3], &str); 7] = [
    ([157, 123, 255], "Violet"),
    ([84, 152, 255], "Blue"),
    ([38, 190, 186], "Teal"),
    ([76, 190, 108], "Green"),
    ([242, 164, 48], "Amber"),
    ([244, 96, 92], "Red"),
    ([240, 104, 176], "Pink"),
];

/// Every available row once: first those the user arranged, then new ones.
pub fn arrange(saved: &[HomeRow], available: &[String]) -> Vec<HomeRow> {
    let known = saved.iter().filter(|r| available.contains(&r.id)).cloned();
    let new = available.iter().filter(|id| !saved.iter().any(|r| r.id == **id));
    known.chain(new.map(|id| HomeRow { id: id.clone(), shown: true })).collect()
}

/// `rows` holds the id and title of each row that the home page can show.
pub fn panel(ui: &mut Ui, look: &mut Look, rows: &[(String, String)]) {
    let before = look.clone();
    ui.set_width(366.0);
    ui.spacing_mut().item_spacing.y = 8.0;
    ui.spacing_mut().button_padding = vec2(12.0, 6.0);
    let height = ui.ctx().content_rect().height() - 120.0;
    egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).show(ui, |ui| {
        title(ui, "At the top");
        choices(
            ui,
            &mut look.banner,
            &[(Banner::Suggestion, "Suggestion"), (Banner::Continue, "Continue watching"), (Banner::Off, "Nothing")],
        );

        title(ui, "Rows");
        let ids: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
        let mut order = arrange(&look.rows, &ids);
        let mut moved = None;
        let last = order.len().saturating_sub(1);
        for (n, row) in order.iter_mut().enumerate() {
            let name = rows.iter().find(|r| r.0 == row.id).map_or("", |r| r.1.as_str());
            ui.push_id(&row.id, |ui| {
                ui.horizontal(|ui| {
                    switch(ui, &mut row.shown, name);
                    ui.add_space(4.0);
                    ui.label(name);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let down = ui.add_enabled_ui(n < last, |ui| icon_button(ui, icon::ARROW_DOWN, "Move down", 28.0));
                        let up = ui.add_enabled_ui(n > 0, |ui| icon_button(ui, icon::ARROW_UP, "Move up", 28.0));
                        if down.inner.clicked() {
                            moved = Some((n, n + 1));
                        }
                        if up.inner.clicked() {
                            moved = Some((n, n - 1));
                        }
                    });
                });
            });
        }
        if let Some((a, b)) = moved {
            order.swap(a, b);
        }
        // Rows of libraries that are missing right now keep their place in the settings.
        let missing = look.rows.iter().filter(|r| !ids.contains(&r.id)).cloned();
        let order: Vec<HomeRow> = order.into_iter().chain(missing).collect();
        if moved.is_some() || arrange(&look.rows, &ids)[..] != order[..ids.len()] {
            look.rows = order;
        }

        title(ui, "Poster size");
        choices(
            ui,
            &mut look.card_size,
            &[(CardSize::Small, "Small"), (CardSize::Medium, "Medium"), (CardSize::Large, "Large")],
        );

        title(ui, "Color");
        ui.horizontal(|ui| {
            for (rgb, name) in ACCENTS {
                let color = theme::rgb(rgb);
                if swatch(ui, color, name, look.accent == rgb) {
                    look.accent = rgb;
                }
            }
        });
        hue_strip(ui, &mut look.accent);

        title(ui, "Background");
        choices(
            ui,
            &mut look.background,
            &[
                (Background::Midnight, "Midnight"),
                (Background::Black, "Black"),
                (Background::Graphite, "Graphite"),
                (Background::Ocean, "Ocean"),
            ],
        );
        let was_oled = look.oled && look.background == Background::Black;
        let mut oled = was_oled;
        ui.horizontal(|ui| {
            switch(ui, &mut oled, "Deep black for OLED screens");
            ui.add_space(4.0);
            ui.label("Deep black for OLED screens");
        });
        if oled != was_oled {
            look.oled = oled;
            if oled {
                look.background = Background::Black;
            }
        }

        ui.add_space(6.0);
        if ui.button(icon_text(icon::ARROW_COUNTER_CLOCKWISE, "Reset", 14.0, Weight::Medium)).clicked() {
            *look = Look::default();
        }
    });
    if (look.accent, look.background, look.oled) != (before.accent, before.background, before.oled) {
        theme::apply(ui.ctx(), look);
    }
}

fn title(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(text).font(font(13.0, Weight::SemiBold)).color(theme::MUTED));
}

fn choices<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (option, name) in options {
            let on = value == option;
            let fill = if on { theme::accent_deep() } else { theme::surface_hover() };
            let button = egui::Button::new(*name).fill(fill).corner_radius(16).min_size(vec2(0.0, 32.0));
            if ui.add(button).clicked() {
                *value = *option;
            }
        }
    });
}

fn swatch(ui: &mut Ui, color: Color32, name: &str, on: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
    ui.painter().circle_filled(rect.center(), 11.0, color);
    ui.painter().circle_stroke(rect.center(), 11.0, egui::Stroke::new(1.0, theme::line()));
    if on || response.hovered() || response.has_focus() {
        let ring = if on { theme::TEXT } else { theme::MUTED };
        ui.painter().circle_stroke(rect.center(), 13.5, egui::Stroke::new(2.0, ring));
    }
    response.on_hover_text(name).on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Any hue, by dragging along the spectrum. The theme takes care of the brightness.
fn hue_strip(ui: &mut Ui, accent: &mut [u8; 3]) {
    let color = |hue: f32| Hsva::new(hue, 0.88, 0.88, 1.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width().min(340.0), 24.0), Sense::click_and_drag());
    let bar = rect.shrink2(vec2(10.0, 6.0));
    const STEPS: usize = 36;
    let mut mesh = egui::Mesh::default();
    for n in 0..=STEPS {
        let part = n as f32 / STEPS as f32;
        let x = egui::lerp(bar.x_range(), part);
        mesh.colored_vertex(pos2(x, bar.min.y), color(part).into());
        mesh.colored_vertex(pos2(x, bar.max.y), color(part).into());
        if n > 0 {
            let i = 2 * n as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    ui.painter().add(mesh);
    if let Some(at) = response.interact_pointer_pos() {
        // Not quite to the end, which is the same red as the start.
        let hue = ((at.x - bar.min.x) / bar.width()).clamp(0.0, 0.997);
        let [r, g, b, _] = color(hue).to_srgba_unmultiplied();
        *accent = [r, g, b];
    }
    let hue = Hsva::from_srgb(*accent).h;
    let knob = pos2(egui::lerp(bar.x_range(), hue), bar.center().y);
    ui.painter().circle(knob, 9.0, theme::rgb(*accent), egui::Stroke::new(2.0, Color32::WHITE));
    response.on_hover_cursor(CursorIcon::PointingHand);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_rows_come_last_and_missing_ones_are_skipped() {
        let row = |id: &str, shown| HomeRow { id: id.into(), shown };
        let saved = [row("next", false), row("gone", true), row("resume", true)];
        let available = ["resume", "next", "new"].map(String::from);
        assert_eq!(arrange(&saved, &available), [row("next", false), row("resume", true), row("new", true)]);
    }
}
