//! The drop-downs that narrow a list of titles down.

use egui::Ui;
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font};
use super::widgets::icon_button;
use crate::filter::{Filter, Length, Released, rating_label};

/// For a layout from right to left, though they read from left to right. Not every list
/// knows how long its titles are.
pub fn filters(ui: &mut Ui, filter: &mut Filter, with_length: bool) {
    if with_length {
        let options = Length::ALL.map(|l| (l, l.label()));
        choice(ui, "Run time", &mut filter.length, &options, 140.0);
    }
    choice(ui, "Rating", &mut filter.rating, &Filter::RATINGS.map(|r| (r, rating_label(r))), 112.0);
    let options = Released::ALL.map(|r| (r, r.label()));
    choice(ui, "Release date", &mut filter.released, &options, 124.0);
    if filter.is_on() && icon_button(ui, icon::X, "Clear the filters", 32.0).clicked() {
        *filter = Filter::default();
    }
}

/// The first option is for all. While it is chosen, the name of the filter is there instead.
fn choice<T: PartialEq + Copy>(ui: &mut Ui, name: &str, value: &mut T, options: &[(T, String)], width: f32) {
    let chosen = options.iter().skip(1).find(|o| o.0 == *value);
    let text = egui::RichText::new(chosen.map_or(name, |o| &o.1)).font(font(14.0, Weight::Medium));
    let text = if chosen.is_some() { text.color(theme::accent()) } else { text };
    let combo = egui::ComboBox::from_id_salt(name).selected_text(text).width(width).height(500.0);
    combo.show_ui(ui, |ui| {
        for (option, label) in options {
            ui.selectable_value(value, *option, label);
        }
    });
}
