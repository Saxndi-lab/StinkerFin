//! What is kept on this PC, and what is still being downloaded.

use egui::{Align2, CursorIcon, Rect, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2};
use egui_phosphor::regular as icon;

use super::detail::format_size;
use super::downloads::{bar, duration};
use super::theme::{self, Weight, font, icon_font};
use super::widgets::{PAGE_MARGIN, cover_image, icon_button, notice, placeholder_icon, progress_bar, section_title, text_block};
use super::{Action, Cx};
use crate::offline::{Entry, Stage};
use crate::player::format_time;

const ROW: f32 = 92.0;

/// What a click asks for. The list is locked while it is drawn.
enum Wish {
    Pause(String),
    Resume(String),
    Remove(String),
    RemoveWatched,
}

#[derive(Default)]
pub struct OnThisPc {
    /// The title that may be removed with the next click.
    asked: Option<String>,
}

impl OnThisPc {
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let offline = cx.offline.clone();
        let entries = offline.entries();
        if entries.is_empty() {
            let hint = "Pick the download button on the page of a movie or show to watch it without a connection.";
            notice(ui, icon::HARD_DRIVES, "Nothing on this PC yet", hint);
            return;
        }
        let mut wish = None;
        let free = offline.free_space();
        let page = ScrollArea::vertical().id_salt("offline").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.add_space(18.0);
            self.top(ui, &entries, offline.is_online(), free, &mut wish);

            let mut coming: Vec<&Entry> = entries.iter().filter(|e| e.stage != Stage::Ready).collect();
            coming.sort_by_key(|e| (e.stage != Stage::Loading, e.title.order));
            self.group(ui, cx, "Downloading", &coming, &mut wish);

            let ready = || entries.iter().filter(|e| e.stage == Stage::Ready);
            let show = |e: &Entry| e.title.item.series_name.clone().filter(|_| e.title.item.kind == "Episode");
            let mut films: Vec<&Entry> = ready().filter(|e| show(e).is_none()).collect();
            films.sort_by_key(|e| e.title.item.name.to_lowercase());
            self.group(ui, cx, "Movies", &films, &mut wish);

            let mut shows: Vec<String> = ready().filter_map(show).collect();
            shows.sort_by_key(|s| s.to_lowercase());
            shows.dedup();
            for name in shows {
                let mut episodes: Vec<&Entry> = ready().filter(|e| show(e).as_ref() == Some(&name)).collect();
                episodes.sort_by_key(|e| (e.title.item.parent_index_number, e.title.item.index_number));
                self.group(ui, cx, &name, &episodes, &mut wish);
            }
            ui.add_space(24.0);
        });
        cx.scrolled = page.state.clamped_offset().y;
        drop(entries);
        match wish {
            Some(Wish::Pause(id)) => offline.pause(&id),
            Some(Wish::Resume(id)) => offline.resume(&id),
            Some(Wish::Remove(id)) => offline.remove(&id),
            Some(Wish::RemoveWatched) => {
                let ids: Vec<String> =
                    offline.entries().iter().filter(|e| e.is_watched()).map(|e| e.title.item.id.clone()).collect();
                ids.iter().for_each(|id| offline.remove(id));
            }
            None => {}
        }
    }

    fn top(&mut self, ui: &mut Ui, entries: &[Entry], online: bool, free: Option<u64>, wish: &mut Option<Wish>) {
        let used: u64 = entries.iter().map(|e| e.done).sum();
        let mut about = format!("{} used", format_size(used as i64));
        if let Some(free) = free {
            about.push_str(&format!("  ·  {} free", format_size(free as i64)));
        }
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            ui.label(egui::RichText::new("On this PC").font(font(26.0, Weight::Bold)));
            ui.add_space(8.0);
            ui.label(egui::RichText::new(about).font(font(13.5, Weight::Medium)).color(theme::MUTED));
            if entries.iter().any(Entry::is_watched) {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(super::look::CORNER);
                    if self.confirm(ui, "watched", "Remove watched") {
                        *wish = Some(Wish::RemoveWatched);
                    }
                });
            }
        });
        if !online {
            ui.horizontal(|ui| {
                ui.add_space(PAGE_MARGIN);
                ui.label(egui::RichText::new(icon::WIFI_SLASH).font(icon_font(17.0, false)).color(theme::WARN));
                let text = "Your server can't be reached. It learns what you watched here once it's back.";
                ui.label(egui::RichText::new(text).font(font(13.5, Weight::Medium)).color(theme::WARN));
            });
        }
        ui.add_space(8.0);
    }

    /// A button that wants to be clicked twice.
    fn confirm(&mut self, ui: &mut Ui, id: &str, label: &str) -> bool {
        let asked = self.asked.as_deref() == Some(id);
        let text = if asked { egui::RichText::new("Really remove?").color(theme::DANGER) } else { label.into() };
        let clicked = ui.button(text).clicked();
        if clicked {
            self.asked = (!asked).then(|| id.to_owned());
        }
        clicked && asked
    }

    fn group(&mut self, ui: &mut Ui, cx: &mut Cx, title: &str, list: &[&Entry], wish: &mut Option<Wish>) {
        if list.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            section_title(ui, title);
        });
        for e in list {
            ui.push_id(&e.title.item.id, |ui| self.row(ui, cx, e, wish));
        }
        ui.add_space(14.0);
    }

    fn row(&mut self, ui: &mut Ui, cx: &mut Cx, e: &Entry, wish: &mut Option<Wish>) {
        let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
        if !ui.is_rect_visible(outer) {
            return;
        }
        let item = &e.title.item;
        let ready = e.stage == Stage::Ready;
        let rect = outer.shrink2(vec2(PAGE_MARGIN, 0.0));
        let response = ui.interact(rect, ui.scope_id().with("row"), Sense::click());
        let episode = item.kind == "Episode";
        let name = match item.episode_code() {
            Some(code) if episode && ready => format!("{code}  {}", item.name),
            Some(code) if episode => format!("{} {code}", item.card_title()),
            _ => item.name.clone(),
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let lit = response.hovered() || response.has_focus();
        theme::card(ui, rect, 12.0, lit);
        let art = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(128.0, 72.0));
        cover_image(ui, cx, art, item.landscape().as_ref(), 8, placeholder_icon(item));
        if ready && lit {
            ui.painter().rect_filled(art, 8.0, egui::Color32::from_black_alpha(110));
            let white = egui::Color32::WHITE;
            ui.painter().text(art.center(), Align2::CENTER_CENTER, icon::PLAY, icon_font(26.0, true), white);
        }
        if let Some(p) = item.progress().filter(|_| ready) {
            progress_bar(ui, art, p);
        }

        let left = art.max.x + 16.0;
        let right = rect.max.x - 200.0;
        let line = |y: f32, size: f32, weight, color, text: &str| {
            text_block(ui, pos2(left, rect.min.y + y), right - left, 1, font(size, weight), color, text);
        };
        line(16.0, 15.5, Weight::SemiBold, theme::TEXT, &name);
        let muted = theme::MUTED;
        match &e.stage {
            Stage::Ready => {
                let mut facts = vec![format_size(e.title.size as i64)];
                if e.is_watched() {
                    facts.push("Watched".into());
                } else if item.progress().is_some() {
                    facts.push(format!("{} left", format_time(item.runtime_secs() - item.resume_secs())));
                }
                line(42.0, 13.0, Weight::Regular, muted, &facts.join("  ·  "));
            }
            stage => {
                bar(ui, pos2(left, rect.min.y + 44.0), right - left, 5.0, e.progress());
                let (color, text) = describe(e, stage, cx.offline.is_online());
                line(57.0, 12.5, Weight::Regular, color, &text);
            }
        }

        let id = &item.id;
        let buttons = Rect::from_min_max(pos2(right + 10.0, rect.min.y), rect.max - vec2(12.0, 0.0));
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.scope_builder(UiBuilder::new().max_rect(buttons).layout(layout), |ui| {
            if self.asked.as_ref() == Some(id) {
                if self.confirm(ui, id, "") {
                    *wish = Some(Wish::Remove(id.clone()));
                }
                if ui.button("Keep").clicked() {
                    self.asked = None;
                }
                return;
            }
            if icon_button(ui, icon::TRASH, "Remove from this PC", 40.0).clicked() {
                self.asked = Some(id.clone());
            }
            match e.stage {
                Stage::Ready => {
                    if icon_button(ui, icon::INFO, "Details", 40.0).clicked() {
                        cx.actions.push(Action::Open(item.clone()));
                    }
                }
                Stage::Waiting | Stage::Loading => {
                    if icon_button(ui, icon::PAUSE, "Pause", 40.0).clicked() {
                        *wish = Some(Wish::Pause(id.clone()));
                    }
                }
                Stage::Paused => {
                    if icon_button(ui, icon::PLAY, "Continue", 40.0).clicked() {
                        *wish = Some(Wish::Resume(id.clone()));
                    }
                }
                Stage::Failed(_) => {
                    if icon_button(ui, icon::ARROW_CLOCKWISE, "Try again", 40.0).clicked() {
                        *wish = Some(Wish::Resume(id.clone()));
                    }
                }
            }
        });
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            cx.actions.push(match ready {
                true => Action::Play(item.clone(), None, Default::default()),
                false => Action::Open(item.clone()),
            });
        }
    }
}

/// Such as "2.1 GB of 4.8 GB  ·  40 MB/s  ·  2 min left".
fn describe(e: &Entry, stage: &Stage, online: bool) -> (egui::Color32, String) {
    let size = |bytes: u64| format_size(bytes as i64);
    let amount = if e.title.size > 0 { format!("{} of {}", size(e.done), size(e.title.size)) } else { String::new() };
    let note = match stage {
        Stage::Failed(why) => return (theme::DANGER, why.clone()),
        Stage::Paused => "Paused".into(),
        Stage::Waiting if !online => "Waiting for your server".into(),
        Stage::Waiting => "Waiting".into(),
        _ if e.speed > 0.0 => {
            let left = e.seconds_left().map(|s| format!("  ·  {} left", duration(s))).unwrap_or_default();
            format!("{:.1} MB/s{left}", e.speed / 1024.0 / 1024.0)
        }
        _ => "Starting".into(),
    };
    let parts: Vec<String> = [amount, note].into_iter().filter(|p| !p.is_empty()).collect();
    (theme::MUTED, parts.join("  ·  "))
}
