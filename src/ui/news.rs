//! The patch notes in the settings: what CHANGELOG.md says about each version.

use std::sync::OnceLock;

use egui::{Align2, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::settings::panel;
use super::theme::{self, Weight, font, icon_font};
use crate::couch;

struct Version {
    number: &'static str,
    date: &'static str,
    lines: Vec<Line>,
}

#[derive(Debug, PartialEq)]
enum Line {
    /// Such as "Added" or "Fixed".
    Heading(&'static str),
    Point(&'static str),
    Text(&'static str),
}

/// Newest first.
fn versions() -> &'static [Version] {
    static VERSIONS: OnceLock<Vec<Version>> = OnceLock::new();
    VERSIONS.get_or_init(|| read(include_str!("../../CHANGELOG.md")))
}

fn read(changelog: &'static str) -> Vec<Version> {
    let mut versions: Vec<Version> = vec![];
    for line in changelog.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(title) = line.strip_prefix("## ") {
            let (number, date) = title.split_once(' ').unwrap_or((title, ""));
            versions.push(Version { number, date: date.trim_matches(['(', ')']), lines: vec![] });
        } else if let Some(version) = versions.last_mut() {
            version.lines.push(if let Some(heading) = line.strip_prefix("### ") {
                Line::Heading(heading)
            } else if let Some(point) = line.strip_prefix("- ") {
                Line::Point(point)
            } else {
                Line::Text(line)
            });
        }
    }
    versions
}

pub fn ui(ui: &mut Ui) {
    for (n, version) in versions().iter().enumerate() {
        let id = ui.scope_id().with(("patch notes", version.number));
        let mut open = ui.data(|d| d.get_temp(id)).unwrap_or(n == 0);
        panel(ui, |ui| {
            if title(ui, version, n == 0, open) {
                open = !open;
                ui.data_mut(|d| d.insert_temp(id, open));
            }
            if open {
                notes(ui, &version.lines);
            }
        });
        ui.add_space(10.0);
    }
}

/// The line with the number, which opens and closes the notes. Returns whether it was clicked.
fn title(ui: &mut Ui, version: &Version, installed: bool, open: bool) -> bool {
    let (id, rect) = ui.allocate_space(vec2(ui.available_width(), 34.0));
    // Nearly as wide as the panel, so that the outline of couch mode leaves room for the text.
    let response = ui.interact(rect.expand2(vec2(12.0, 4.0)), id, Sense::click());
    let name = format!("Version {}", version.number);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, &name));
    if installed {
        couch::start_here_otherwise(&response);
    }
    let lit = response.hovered() || response.has_focus();
    let middle = rect.center().y;
    let painter = ui.painter();
    let name = painter.text(pos2(rect.min.x, middle), Align2::LEFT_CENTER, name, font(16.0, Weight::SemiBold), theme::TEXT);
    let note = if installed { format!("{}  ·  Installed", version.date) } else { version.date.to_owned() };
    painter.text(pos2(name.max.x + 12.0, middle + 1.0), Align2::LEFT_CENTER, note, font(12.5, Weight::Regular), theme::MUTED);
    let caret = if open { icon::CARET_UP } else { icon::CARET_DOWN };
    let color = if lit { theme::accent() } else { theme::MUTED };
    painter.text(pos2(rect.max.x, middle), Align2::RIGHT_CENTER, caret, icon_font(16.0, false), color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

fn notes(ui: &mut Ui, lines: &[Line]) {
    let text = |text: &str| egui::RichText::new(text).font(font(13.5, Weight::Regular)).line_height(Some(20.0));
    ui.spacing_mut().item_spacing.y = 6.0;
    for line in lines {
        match line {
            Line::Heading(heading) => {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(*heading).font(font(13.5, Weight::SemiBold)).color(theme::accent()));
            }
            Line::Point(point) => {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(text("•").color(theme::MUTED));
                    ui.add(egui::Label::new(text(point)).wrap());
                });
            }
            Line::Text(line) => {
                ui.add(egui::Label::new(text(line).color(theme::MUTED)).wrap());
            }
        }
    }
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_notes_are_about_this_version() {
        let versions = versions();
        assert_eq!(versions[0].number, env!("CARGO_PKG_VERSION"));
        assert!(versions.iter().all(|v| !v.lines.is_empty() && v.date.len() == 10));
        assert_eq!(versions.last().unwrap().number, "0.1.0");
    }

    #[test]
    fn reads_all_kinds_of_lines() {
        let versions = read("# Changelog\nIntro\n\n## 1.2.0 (2026-01-02)\n\nHello.\n\n### Added\n- One\n\n## 1.1.0\n- Two\n");
        assert_eq!((versions[0].number, versions[0].date), ("1.2.0", "2026-01-02"));
        assert_eq!(versions[0].lines, [Line::Text("Hello."), Line::Heading("Added"), Line::Point("One")]);
        assert_eq!((versions[1].number, versions[1].date, versions[1].lines.len()), ("1.1.0", "", 1));
    }
}
