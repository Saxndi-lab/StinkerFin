//! What was requested and how far its download is, as Radarr and Sonarr tell Seerr.

use egui::{Align2, CursorIcon, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::detail::format_size;
use super::requests::{kind_and_year, no_seerr};
use super::theme::{self, Weight, font};
use super::widgets::{PAGE_MARGIN, cover_image, error_notice, notice, section_title, text_block};
use super::{Action, Cx};
use crate::api::Item;
use crate::seerr::{Download, Kind, Stage, Wanted, fraction};
use crate::tasks::Load;

const EVERY: f64 = 5.0;
const ROW: f32 = 104.0;
/// Room for each file when a title has several.
const FILE: f32 = 34.0;

#[derive(Default)]
pub struct Downloads {
    list: Load<Vec<Wanted>>,
    asked_at: f64,
}

impl Downloads {
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(seerr) = cx.seerr.value.clone() else { return no_seerr(ui, cx) };
        let now = ui.input(|i| i.time);
        self.list.poll();
        if self.list.is_idle() || (!self.list.is_loading() && now - self.asked_at >= EVERY) {
            self.asked_at = now;
            self.list.reload(ui.ctx(), move || seerr.wanted());
        }
        ui.ctx().request_repaint_after_secs(EVERY as f32);

        let Some(list) = &self.list.value else {
            match self.list.error.clone() {
                Some(e) => {
                    if error_notice(ui, &e) {
                        self.list = Load::default();
                    }
                }
                None => {
                    ui.add_space(80.0);
                    ui.vertical_centered(|ui| ui.spinner());
                }
            }
            return;
        };
        if list.is_empty() {
            notice(ui, icon::DOWNLOAD_SIMPLE, "Nothing requested yet", "Movies and shows you request appear here.");
            return;
        }
        ScrollArea::vertical().id_salt("downloads").auto_shrink(false).show(ui, |ui| {
            ui.add_space(18.0);
            for (heading, stages) in [
                ("Downloading", &[Stage::Downloading][..]),
                ("Waiting", &[Stage::Failed, Stage::Waiting, Stage::Pending]),
                ("Ready to watch", &[Stage::Ready]),
            ] {
                let rows: Vec<&Wanted> = list.iter().filter(|w| stages.contains(&w.stage)).collect();
                if rows.is_empty() {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.add_space(PAGE_MARGIN);
                    section_title(ui, heading);
                });
                for w in rows {
                    ui.push_id((w.title.id, w.title.media_type == Kind::Tv, w.is4k), |ui| row(ui, cx, w));
                }
                ui.add_space(16.0);
            }
            if let Some(e) = &self.list.error {
                ui.horizontal(|ui| {
                    ui.add_space(PAGE_MARGIN);
                    ui.colored_label(theme::DANGER, format!("Couldn't update this list. {e}."));
                });
            }
            ui.add_space(24.0);
        });
    }
}

fn row(ui: &mut Ui, cx: &mut Cx, w: &Wanted) {
    let files = if w.downloads.len() > 1 { w.downloads.len() as f32 * FILE + 8.0 } else { 0.0 };
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW + files), Sense::hover());
    if !ui.is_rect_visible(outer) {
        return;
    }
    let rect = outer.shrink2(vec2(PAGE_MARGIN, 0.0));
    let response = ui.interact(rect, ui.scope_id().with("row"), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, w.title.name()));
    let lit = response.hovered() || response.has_focus();
    ui.painter().rect_filled(rect, 12.0, if lit { theme::surface_hover() } else { theme::surface() });
    let poster = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(56.0, 84.0));
    let glyph = if w.title.media_type == Kind::Tv { icon::TELEVISION } else { icon::FILM_SLATE };
    cover_image(ui, cx, poster, w.title.poster().as_ref(), 6, glyph);

    let left = poster.max.x + 16.0;
    let right = rect.max.x - 18.0;
    let mut y = rect.min.y + 14.0;
    let downloading = w.stage == Stage::Downloading;
    let name_width = right - left - if downloading { 70.0 } else { 0.0 };
    text_block(ui, pos2(left, y), name_width, 1, font(15.5, Weight::SemiBold), theme::TEXT, w.title.name());
    y += 23.0;
    let mut about = kind_and_year(&w.title);
    let more = [
        w.is4k.then(|| "4K".to_owned()),
        w.quality.clone(),
        w.asked_by.as_ref().map(|name| format!("Requested by {name}")),
    ];
    for part in more.into_iter().flatten() {
        about.push_str(&format!("  ·  {part}"));
    }
    text_block(ui, pos2(left, y), name_width, 1, font(12.5, Weight::Regular), theme::MUTED, &about);
    y += 24.0;
    if downloading {
        let done = fraction(&w.downloads);
        let at = pos2(right, rect.min.y + 34.0);
        let percent = format!("{:.0}%", (done * 100.0).floor());
        ui.painter().text(at, Align2::RIGHT_CENTER, percent, font(22.0, Weight::Bold), theme::accent());
        bar(ui, pos2(left, y + 2.0), right - left, 6.0, done);
        text_block(ui, pos2(left, y + 14.0), right - left, 1, font(12.5, Weight::Regular), theme::MUTED, &amount(&w.downloads));
        if w.downloads.len() > 1 {
            for (n, d) in w.downloads.iter().enumerate() {
                let y = rect.min.y + ROW + n as f32 * FILE;
                let share = fraction(std::slice::from_ref(d));
                let detail = d.note.map_or_else(|| format!("{:.0}%", (share * 100.0).floor()), str::to_owned);
                let size = font(12.5, Weight::Regular);
                let end = ui.painter().text(pos2(right, y + 8.0), Align2::RIGHT_CENTER, detail, size.clone(), theme::MUTED);
                text_block(ui, pos2(left, y), end.min.x - left - 12.0, 1, size, theme::TEXT, &d.name);
                bar(ui, pos2(left, y + 21.0), right - left, 3.0, share);
            }
        }
    } else {
        let (text, color) = match w.stage {
            Stage::Failed => ("Seerr couldn't hand this to Radarr or Sonarr. Try again there.", theme::DANGER),
            Stage::Pending => ("Waiting for approval in Seerr", theme::WARN),
            Stage::Ready => ("In your library", theme::accent()),
            _ if w.partly_there => ("Partly in your library. The rest hasn't been found yet or isn't out.", theme::MUTED),
            _ => ("Nothing is downloading yet. It may not be out, or no release was found.", theme::MUTED),
        };
        text_block(ui, pos2(left, y), right - left, 1, font(13.0, Weight::Medium), color, text);
    }
    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        cx.actions.push(match &w.library_id {
            Some(id) => {
                let kind = if w.title.media_type == Kind::Tv { "Series" } else { "Movie" };
                let (id, name) = (id.clone(), w.title.name().to_owned());
                Action::Open(Item { id, name, kind: kind.into(), ..Default::default() })
            }
            None => Action::OpenTitle(Box::new(w.title.clone())),
        });
    }
    ui.add_space(2.0);
}

pub fn bar(ui: &Ui, at: egui::Pos2, width: f32, height: f32, done: f32) {
    let track = Rect::from_min_size(at, vec2(width, height));
    ui.painter().rect_filled(track, height / 2.0, theme::line());
    if done > 0.0 {
        let filled = vec2((width * done).max(height), height);
        ui.painter().rect_filled(Rect::from_min_size(at, filled), height / 2.0, theme::accent());
    }
}

/// Such as "2.1 GB of 4.8 GB  ·  12 min left".
fn amount(downloads: &[Download]) -> String {
    let sum = |part: fn(&Download) -> f64| downloads.iter().map(part).sum::<f64>() as i64;
    let mut text = format!("{} of {}", format_size(sum(|d| d.done)), format_size(sum(|d| d.size)));
    let note = downloads[0].note.filter(|n| downloads.iter().all(|d| d.note == Some(n)));
    if let Some(note) = note {
        text.push_str(&format!("  ·  {note}"));
    } else if let Some(left) = downloads.iter().filter_map(|d| d.seconds_left).max().filter(|s| *s > 0) {
        text.push_str(&format!("  ·  {} left", duration(left)));
    }
    text
}

pub fn duration(secs: u64) -> String {
    match secs {
        0..60 => "less than a minute".into(),
        60..3600 => format!("{} min", secs / 60),
        3600..86400 => format!("{} h {} min", secs / 3600, secs / 60 % 60),
        _ => format!("{} d {} h", secs / 86400, secs / 3600 % 24),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_name_what_is_left() {
        const MB: f64 = 1024.0 * 1024.0;
        let mut one = Download { size: 700.0 * MB, done: 350.0 * MB, seconds_left: Some(754), ..Default::default() };
        assert_eq!(amount(&[one.clone()]), "350 MB of 700 MB  ·  12 min left");
        let other = Download { size: 300.0 * MB, seconds_left: Some(7300), ..Default::default() };
        assert_eq!(amount(&[one.clone(), other]), "350 MB of 1.0 GB  ·  2 h 1 min left");
        one.note = Some("Paused");
        assert_eq!(amount(&[one]), "350 MB of 700 MB  ·  Paused");
    }
}
