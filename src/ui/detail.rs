//! The page of one movie, show, album or collection.

use std::sync::Arc;

use egui::{Align2, Color32, CursorIcon, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font, icon_font};
use super::widgets::{
    CardShape, PAGE_MARGIN, card_row, cover_image, cover_image_from_top, error_notice, gradient, icon_toggle, pill, placeholder_icon,
    primary_button, progress_bar, row, score_pills, text_block,
};
use super::{Action, Cx};
use crate::api::{
    Client, ImageRef, Item, MediaSource, MediaStream, SubtitleChoice, TrackChoice, unreachable,
};
use crate::offline::{Offline, Stage};
use crate::player::{format_bitrate, format_time};
use crate::tasks::Load;
use crate::web::{self, Scores};

pub struct Detail {
    item: Arc<Item>,
    full: Load<Item>,
    seasons: Load<Vec<Item>>,
    season: Option<String>,
    episodes: Load<Vec<Item>>,
    next_up: Load<Vec<Item>>,
    children: Load<Vec<Item>>,
    similar: Load<Vec<Item>>,
    /// The episode the Play button starts, with its tracks. Lists leave those out.
    target: Load<Item>,
    target_id: Option<String>,
    choice: TrackChoice,
    scores: Load<Scores>,
}

impl Detail {
    pub fn new(ctx: &egui::Context, offline: &Arc<Offline>, item: Item) -> Self {
        let (c, id) = (offline.client.clone(), item.id.clone());
        let mut similar = Load::default();
        similar.look_up(ctx, move || c.similar(&id));
        let mut page = Self {
            item: Arc::new(item),
            full: Load::default(),
            seasons: Load::default(),
            season: None,
            episodes: Load::default(),
            next_up: Load::default(),
            children: Load::default(),
            similar,
            target: Load::default(),
            target_id: None,
            choice: TrackChoice::default(),
            scores: Load::default(),
        };
        page.refresh(ctx, offline);
        page
    }

    pub fn refresh(&mut self, ctx: &egui::Context, offline: &Arc<Offline>) {
        let (o, id) = (offline.clone(), self.item.id.clone());
        self.full.look_up(ctx, move || o.client.item(&id).or_else(|e| o.item(&id).filter(|_| unreachable(&e)).ok_or(e)));
        let client = &offline.client;
        match self.item.kind.as_str() {
            "Series" => {
                let (c, id) = (client.clone(), self.item.id.clone());
                self.seasons.look_up(ctx, move || c.seasons(&id));
                let (c, id) = (client.clone(), self.item.id.clone());
                self.next_up.look_up(ctx, move || c.next_up(Some(&id)));
                if self.season.is_some() {
                    self.load_episodes(ctx, client);
                }
            }
            "MusicAlbum" | "BoxSet" | "Playlist" => {
                let (c, id) = (client.clone(), self.item.id.clone());
                self.children.look_up(ctx, move || c.children(&id));
            }
            _ => {}
        }
    }

    fn load_episodes(&mut self, ctx: &egui::Context, client: &Arc<Client>) {
        let (c, series, season) = (client.clone(), self.item.id.clone(), self.season.clone());
        self.episodes.look_up(ctx, move || c.episodes(&series, season.as_deref()));
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        if self.full.poll()
            && let Some(full) = &self.full.value
        {
            self.item = Arc::new(full.clone());
            if let Some(id) = imdb_id(&self.item).filter(|_| self.scores.is_idle()) {
                let (id, key) = (id.to_owned(), cx.settings.omdb_key.clone());
                self.scores.look_up(ui.ctx(), move || Ok(web::scores(&id, &key)));
            }
        }
        self.scores.poll();
        if self.next_up.poll() || self.seasons.poll() {
            self.pick_season(ui.ctx(), cx.client);
        }
        for load in [&mut self.episodes, &mut self.children, &mut self.similar] {
            load.poll();
        }
        if let (None, Some(e)) = (&self.full.value, self.full.error.clone()) {
            if error_notice(ui, &e) {
                self.refresh(ui.ctx(), cx.offline);
            }
            return;
        }
        ScrollArea::vertical().id_salt("detail").auto_shrink(false).show(ui, |ui| {
            self.header(ui, cx);
            match self.item.kind.as_str() {
                "Series" => self.episode_list(ui, cx),
                "MusicAlbum" => self.track_list(ui, cx),
                "BoxSet" | "Playlist" => {
                    if let Some(items) = &self.children.value {
                        card_row(ui, cx, "In this collection", items, None);
                    }
                }
                _ => {}
            }
            self.people(ui, cx);
            if let Some(items) = &self.similar.value {
                card_row(ui, cx, "More like this", items, None);
            }
            ui.add_space(36.0);
        });
    }

    /// Opens the season the user is watching, once both lists are in.
    fn pick_season(&mut self, ctx: &egui::Context, client: &Arc<Client>) {
        if self.season.is_some() || self.next_up.is_loading() {
            return;
        }
        let Some(seasons) = &self.seasons.value else { return };
        let watching = self.next_up.value.as_ref().and_then(|n| n.first()).and_then(|e| e.season_id.clone());
        self.season = watching
            .filter(|id| seasons.iter().any(|s| s.id == *id))
            .or_else(|| seasons.iter().find(|s| s.index_number != Some(0)).map(|s| s.id.clone()))
            .or_else(|| seasons.first().map(|s| s.id.clone()));
        if self.season.is_some() {
            self.load_episodes(ctx, client);
        }
    }

    fn header(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let item = self.item.clone();
        let top = ui.cursor().min;
        let full_w = ui.available_width();
        let art = Rect::from_min_size(top, vec2(full_w, (full_w * 0.42).clamp(300.0, 560.0)));
        if let Some(backdrop) = item.backdrop() {
            cover_image_from_top(ui, cx, art, Some(&backdrop), "");
            let clear = Color32::TRANSPARENT;
            let shade = theme::bg().gamma_multiply(0.85);
            gradient(ui, art, [shade, clear, shade, clear]);
            gradient(ui, art.with_min_y(art.max.y - art.height() * 0.75), [clear, clear, theme::bg(), theme::bg()]);
        }

        let shape = match CardShape::for_item(&item) {
            CardShape::Landscape => CardShape::Landscape,
            _ if item.kind == "Episode" => CardShape::Landscape,
            s => s,
        };
        ui.add_space(if item.backdrop().is_some() { art.height() * 0.32 } else { 70.0 });
        ui.horizontal_top(|ui| {
            ui.add_space(PAGE_MARGIN);
            if full_w > 760.0 {
                let w = if shape == CardShape::Landscape { 320.0 } else { 220.0 };
                let (r, _) = ui.allocate_exact_size(vec2(w, w / shape.aspect()), Sense::hover());
                let image = if shape == CardShape::Landscape { item.landscape() } else { item.poster() };
                cover_image(ui, cx, r, image.as_ref(), 12, placeholder_icon(&item));
                ui.add_space(18.0);
            }
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - PAGE_MARGIN).min(820.0));
                if let (Some(series), "Episode") = (&item.series_name, item.kind.as_str()) {
                    let link = egui::RichText::new(series).font(font(16.0, Weight::SemiBold)).color(theme::accent());
                    if ui.link(link).clicked()
                        && let Some(id) = &item.series_id
                    {
                        cx.actions.push(Action::Open(Item {
                            id: id.clone(),
                            name: series.clone(),
                            kind: "Series".into(),
                            ..Default::default()
                        }));
                    }
                }
                ui.label(egui::RichText::new(&item.name).font(font(34.0, Weight::Bold)));
                ui.label(egui::RichText::new(facts(&item, self.scores.value.as_ref().is_some_and(|s| s.imdb.is_some()))).font(font(14.0, Weight::Medium)).color(theme::MUTED));
                self.score_pills(ui);
                if let Some(source) = item.media_sources.first() {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for tag in format_tags(source) {
                            pill(ui, &tag);
                        }
                    });
                }
                ui.add_space(4.0);
                self.track_pickers(ui, cx);
                self.file_facts(ui);
                self.buttons(ui, cx, &item);
                ui.add_space(4.0);
                if let Some(t) = item.taglines.first() {
                    ui.label(egui::RichText::new(t).font(font(15.0, Weight::Medium)));
                }
                if let Some(text) = &item.overview {
                    ui.label(egui::RichText::new(text).font(font(14.5, Weight::Regular)).line_height(Some(22.0)));
                }
            });
        });
        ui.add_space(10.0);
    }

    fn next_episode(&self) -> Option<&Item> {
        let next = self.next_up.value.as_ref().and_then(|n| n.first());
        next.or_else(|| self.episodes.value.as_ref().and_then(|e| e.first()))
    }

    /// The file the Play button starts.
    fn source(&self) -> Option<&MediaSource> {
        let item = if self.item.kind == "Series" { self.target.value.as_ref()? } else { &self.item };
        Some(item).filter(|i| i.is_playable() && i.kind != "Audio")?.media_sources.first()
    }

    fn score_pills(&self, ui: &mut Ui) {
        let mut found = self.scores.value.clone().unwrap_or_default();
        let from_server = self.item.critic_rating.map(|r| r.round().clamp(0.0, 100.0) as u8);
        found.rotten_tomatoes = found.rotten_tomatoes.or(from_server);
        score_pills(ui, &found, imdb_id(&self.item).unwrap_or_default());
    }

    fn file_facts(&self, ui: &mut Ui) {
        let Some(source) = self.source() else { return };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (name, value) in file_facts(source) {
                ui.label(egui::RichText::new(name).font(font(13.0, Weight::Regular)).color(theme::MUTED));
                ui.label(egui::RichText::new(value).font(font(13.0, Weight::SemiBold)));
                ui.add_space(12.0);
            }
        });
    }

    /// Drop-downs for the sound and subtitles to start with.
    fn track_pickers(&mut self, ui: &mut Ui, cx: &Cx) {
        if self.item.kind == "Series" {
            let next = self.next_episode().map(|e| e.id.clone());
            if next.is_some() && next != self.target_id {
                self.target_id = next.clone();
                let (c, id) = (cx.client.clone(), next.unwrap_or_default());
                self.target.look_up(ui.ctx(), move || c.item(&id));
            }
            self.target.poll();
        }
        let item = if self.item.kind == "Series" { self.target.value.as_ref() } else { Some(&*self.item) };
        let Some(source) = item.filter(|i| i.is_playable() && i.kind != "Audio").and_then(|i| i.media_sources.first())
        else {
            return;
        };
        let streams = &source.media_streams;
        let of = |kind: &'static str| streams.iter().filter(move |m| m.kind == kind);
        let named = |index: Option<i64>| streams.iter().find(|m| Some(m.index) == index).map(track_name);

        ui.horizontal_wrapped(|ui| {
            if of("Audio").next().is_some() {
                let current = self.choice.audio_index(streams).or(source.default_audio_stream_index);
                picker(ui, "audio", icon::WAVEFORM, named(current).unwrap_or_else(|| "Default audio".into()), |ui| {
                    for m in of("Audio") {
                        if ui.selectable_label(current == Some(m.index), track_name(m)).clicked() {
                            self.choice.audio = Some(m.clone());
                        }
                    }
                });
            }
            if of("Subtitle").next().is_some() {
                let current = self.choice.subtitle_index(streams).or(source.default_subtitle_stream_index);
                let selected = named(current);
                let off = selected.is_none();
                picker(ui, "subtitles", icon::SUBTITLES, selected.unwrap_or_else(|| "Subtitles off".into()), |ui| {
                    if ui.selectable_label(off, "Off").clicked() {
                        self.choice.subtitle = Some(SubtitleChoice::Off);
                    }
                    for m in of("Subtitle") {
                        if ui.selectable_label(current == Some(m.index), track_name(m)).clicked() {
                            self.choice.subtitle = Some(SubtitleChoice::Track(Box::new(m.clone())));
                        }
                    }
                });
            }
        });
    }

    fn buttons(&self, ui: &mut Ui, cx: &mut Cx, item: &Item) {
        // A show or album plays its next episode or first track.
        let target = match item.kind.as_str() {
            "Series" => self.next_episode(),
            "MusicAlbum" => self.children.value.as_ref().and_then(|c| c.first()),
            _ if item.is_playable() => Some(item),
            _ => None,
        };
        ui.horizontal(|ui| {
            if let Some(target) = target {
                let resuming = target.progress().is_some();
                let label = match (item.kind.as_str(), target.episode_code()) {
                    ("Series", Some(code)) if resuming => format!("Resume {code}"),
                    ("Series", Some(code)) => format!("Play {code}"),
                    _ if resuming => format!("Resume from {}", format_time(target.resume_secs())),
                    _ => "Play".into(),
                };
                if primary_button(ui, icon::PLAY, &label).clicked() {
                    cx.actions.push(Action::Play(target.clone(), None, self.choice.clone()));
                }
                if resuming
                    && ui
                        .add(egui::Button::new("Start over").corner_radius(10).min_size(vec2(0.0, 44.0)))
                        .clicked()
                {
                    cx.actions.push(Action::Play(target.clone(), Some(0.0), self.choice.clone()));
                }
            }
            let data = &item.user_data;
            let label = if data.played { "Mark as unwatched" } else { "Mark as watched" };
            if icon_toggle(ui, icon::CHECK_CIRCLE, label, 44.0, data.played).clicked() {
                cx.actions.push(Action::Played(item.id.clone(), !data.played));
            }
            let label = if data.is_favorite { "Remove from favorites" } else { "Add to favorites" };
            if icon_toggle(ui, icon::HEART, label, 44.0, data.is_favorite).clicked() {
                cx.actions.push(Action::Favorite(item.id.clone(), !data.is_favorite));
            }
            if item.kind == "Series" {
                self.show_downloads(ui, cx);
            } else if item.is_playable() {
                let (label, on) = match cx.offline.state(&item.id) {
                    None => ("Download to this PC", false),
                    Some((Stage::Ready, _)) => ("On this PC", true),
                    Some(_) => ("Downloading", true),
                };
                if icon_toggle(ui, icon::DOWNLOAD_SIMPLE, label, 44.0, on).clicked() {
                    match on {
                        true => cx.actions.push(Action::ShowOffline),
                        false => cx.offline.add(std::slice::from_ref(item)),
                    }
                }
            }
        });
    }

    /// Which episodes to keep on this PC.
    fn show_downloads(&self, ui: &mut Ui, cx: &mut Cx) {
        let button = icon_toggle(ui, icon::DOWNLOAD_SIMPLE, "Download to this PC", 44.0, false);
        egui::Popup::menu(&button).show(|ui| {
            ui.set_min_width(220.0);
            let season = self.seasons.value.iter().flatten().find(|s| Some(&s.id) == self.season.as_ref());
            if let (Some(season), Some(episodes)) = (season, &self.episodes.value)
                && ui.button(&season.name).clicked()
            {
                cx.offline.add(episodes);
            }
            if ui.button("Unwatched episodes").clicked() {
                cx.actions.push(Action::DownloadShow(self.item.id.clone(), true));
            }
            if ui.button("All episodes").clicked() {
                cx.actions.push(Action::DownloadShow(self.item.id.clone(), false));
            }
        });
    }

    fn episode_list(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let mut chosen = None;
        if let Some(seasons) = &self.seasons.value {
            ui.add_space(12.0);
            ui.horizontal_wrapped(|ui| {
                ui.add_space(PAGE_MARGIN);
                for s in seasons {
                    let on = self.season.as_deref() == Some(&s.id);
                    let text = egui::RichText::new(&s.name).font(font(14.0, Weight::SemiBold));
                    let fill = if on { theme::accent_deep() } else { theme::surface() };
                    if ui.add(egui::Button::new(text).fill(fill).corner_radius(18)).clicked() && !on {
                        chosen = Some(s.id.clone());
                    }
                }
            });
        }
        if chosen.is_some() {
            self.season = chosen;
            self.episodes = Load::default();
            self.load_episodes(ui.ctx(), cx.client);
        }
        let Some(episodes) = &self.episodes.value else {
            ui.horizontal(|ui| {
                ui.add_space(PAGE_MARGIN);
                match &self.episodes.error {
                    Some(e) => ui.colored_label(theme::DANGER, e),
                    None => ui.spinner(),
                }
            });
            return;
        };
        ui.add_space(6.0);
        for e in episodes {
            episode_row(ui, cx, e, &self.choice);
        }
    }

    fn track_list(&self, ui: &mut Ui, cx: &mut Cx) {
        let Some(tracks) = &self.children.value else { return };
        ui.add_space(12.0);
        for t in tracks {
            let (_, rect, response) = list_row(ui, &t.id, 44.0);
            if ui.is_rect_visible(rect) {
                let y = rect.center().y;
                let number = t.index_number.map(|n| n.to_string()).unwrap_or_default();
                let p = ui.painter();
                p.text(pos2(rect.min.x + 18.0, y), Align2::LEFT_CENTER, number, font(13.0, Weight::Medium), theme::MUTED);
                let time = format_time(t.runtime_secs());
                p.text(pos2(rect.max.x - 16.0, y), Align2::RIGHT_CENTER, time, font(13.0, Weight::Regular), theme::MUTED);
                let width = rect.width() - 150.0;
                text_block(ui, pos2(rect.min.x + 56.0, y - 9.0), width, 1, font(14.0, Weight::Medium), theme::TEXT, &t.name);
            }
            if response.clicked() {
                cx.actions.push(Action::Play(t.clone(), Some(0.0), Default::default()));
            }
        }
    }

    fn people(&self, ui: &mut Ui, cx: &mut Cx) {
        let cast: Vec<_> = self.item.people.iter().take(24).collect();
        if cast.is_empty() {
            return;
        }
        row(ui, "Cast and crew", |ui| {
            for (n, p) in cast.into_iter().enumerate() {
                ui.push_id(n, |ui| {
                    let (rect, response) = ui.allocate_exact_size(vec2(112.0, 160.0), Sense::click());
                    if !ui.is_rect_visible(rect) {
                        return;
                    }
                    let face = Rect::from_min_size(rect.min + vec2(6.0, 0.0), vec2(100.0, 100.0));
                    let image = p.primary_image_tag.as_ref().map(|tag| ImageRef {
                        item: p.id.clone(),
                        kind: "Primary",
                        tag: tag.clone(),
                    });
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &p.name));
                    cover_image(ui, cx, face, image.as_ref(), 50, icon::USER);
                    crate::couch::has_outline(&response);
                    let active = response.hovered() || response.has_focus();
                    if active {
                        ui.painter().circle_stroke(face.center(), 50.0, egui::Stroke::new(2.0, theme::accent()));
                    }
                    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        cx.actions.push(Action::Open(Item {
                            id: p.id.clone(),
                            name: p.name.clone(),
                            kind: "Person".into(),
                            image_tags: p.primary_image_tag.iter().map(|t| ("Primary".into(), t.clone())).collect(),
                            ..Default::default()
                        }));
                    }
                    let center = |y: f32, font, color, text: &str| {
                        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
                        let galley = ui.painter().layout_job(job);
                        let x = rect.center().x - galley.size().x / 2.0;
                        ui.painter().galley(pos2(x, y), galley, color);
                    };
                    center(rect.min.y + 110.0, font(13.0, Weight::Medium), theme::TEXT, &p.name);
                    let role = p.role.as_deref().filter(|r| !r.is_empty()).unwrap_or(&p.kind);
                    center(rect.min.y + 130.0, font(12.0, Weight::Regular), theme::MUTED, role);
                });
            }
        });
    }
}

fn track_name(m: &MediaStream) -> String {
    let named = m.display_title.clone().or_else(|| m.title.clone()).or_else(|| m.language.clone());
    named.unwrap_or_else(|| format!("Track {}", m.index))
}

fn picker(ui: &mut Ui, id: &str, glyph: &str, selected: String, list: impl FnOnce(&mut Ui)) {
    ui.label(egui::RichText::new(glyph).font(icon_font(18.0, false)).color(theme::MUTED));
    egui::ComboBox::from_id_salt(id).selected_text(selected).width(250.0).truncate().show_ui(ui, |ui| {
        // Names can be longer than the closed box.
        ui.set_min_width(300.0);
        list(ui);
    });
}

/// A full-width clickable row inside the page margins.
fn list_row(ui: &mut Ui, id: &str, height: f32) -> (egui::Id, Rect, egui::Response) {
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let rect = outer.shrink2(vec2(PAGE_MARGIN - 10.0, 0.0));
    let id = ui.scope_id().with(id);
    let response = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    if response.hovered() || response.has_focus() {
        theme::card(ui, rect, 12.0, false);
    }
    (id, rect, response)
}

fn episode_row(ui: &mut Ui, cx: &mut Cx, e: &Item, choice: &TrackChoice) {
    let (id, rect, response) = list_row(ui, &e.id, 118.0);
    let visible = ui.is_rect_visible(rect);
    if visible {
        let still = Rect::from_min_size(rect.min + vec2(10.0, 10.0), vec2(174.0, 98.0));
        cover_image(ui, cx, still, e.landscape().as_ref(), 8, icon::TELEVISION);
        if response.hovered() {
            ui.painter().rect_filled(still, 8.0, Color32::from_black_alpha(110));
            ui.painter().text(still.center(), Align2::CENTER_CENTER, icon::PLAY, icon_font(28.0, true), Color32::WHITE);
        }
        if let Some(p) = e.progress() {
            progress_bar(ui, still, p);
        }
        let x = still.max.x + 18.0;
        let width = rect.max.x - x - 108.0;
        let title = match e.index_number {
            Some(n) => format!("{n}. {}", e.name),
            None => e.name.clone(),
        };
        let mut y = rect.min.y + 14.0;
        y += text_block(ui, pos2(x, y), width, 1, font(15.0, Weight::SemiBold), theme::TEXT, &title).y + 3.0;
        let runtime = minutes(e.runtime_secs());
        y += text_block(ui, pos2(x, y), width, 1, font(12.5, Weight::Regular), theme::MUTED, &runtime).y + 5.0;
        let overview = e.overview.as_deref().unwrap_or("");
        text_block(ui, pos2(x, y), width, 2, font(13.5, Weight::Regular), theme::MUTED, overview);
    }
    // The tick sits on top of the row, so it takes the click first.
    let tick = Rect::from_center_size(pos2(rect.max.x - 34.0, rect.center().y), vec2(40.0, 40.0));
    let played = e.user_data.played;
    let toggle = ui
        .interact(tick, id.with("tick"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(if played { "Mark as unwatched" } else { "Mark as watched" });
    let color = if played { theme::accent() } else { theme::line().lerp_to_gamma(theme::TEXT, toggle.hovered() as u8 as f32) };
    if visible {
        ui.painter().text(tick.center(), Align2::CENTER_CENTER, icon::CHECK_CIRCLE, icon_font(22.0, played), color);
    }
    let state = if visible { cx.offline.state(&e.id) } else { None };
    let place = tick.translate(vec2(-44.0, 0.0));
    let label = match &state {
        None => "Download to this PC",
        Some((Stage::Ready, _)) => "On this PC",
        Some(_) => "Downloading",
    };
    let keep = ui
        .interact(place, id.with("keep"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label);
    let color = match state {
        Some(_) => theme::accent(),
        None if keep.hovered() => theme::TEXT,
        None => theme::MUTED,
    };
    match &state {
        _ if !visible => {}
        Some((stage, done)) if *stage != Stage::Ready => {
            let text = format!("{:.0}%", (done * 100.0).floor());
            ui.painter().text(place.center(), Align2::CENTER_CENTER, text, font(12.5, Weight::SemiBold), color);
        }
        _ => {
            let glyph = icon_font(22.0, state.is_some());
            ui.painter().text(place.center(), Align2::CENTER_CENTER, icon::DOWNLOAD_SIMPLE, glyph, color);
        }
    }
    if keep.clicked() {
        match state {
            Some(_) => cx.actions.push(Action::ShowOffline),
            None => cx.offline.add(std::slice::from_ref(e)),
        }
    } else if toggle.clicked() {
        cx.actions.push(Action::Played(e.id.clone(), !played));
    } else if response.clicked() {
        cx.actions.push(Action::Play(e.clone(), None, choice.clone()));
    }
}

fn minutes(secs: f64) -> String {
    let m = (secs / 60.0).round() as u64;
    match (m / 60, m % 60) {
        (0, 0) => String::new(),
        (0, m) => format!("{m} min"),
        (h, m) => format!("{h} h {m} min"),
    }
}

fn imdb_id(item: &Item) -> Option<&str> {
    item.provider_ids.get("Imdb")?.as_deref()
}

/// Languages, size and bitrate, each with its name.
fn file_facts(source: &MediaSource) -> Vec<(&'static str, String)> {
    let languages = |kind: &str| {
        let mut out: Vec<String> = vec![];
        for m in source.media_streams.iter().filter(|m| m.kind == kind) {
            // "und" stands for undetermined.
            let code = m.language.as_deref().filter(|l| !l.is_empty() && *l != "und");
            let name = m.localized_language.clone().filter(|_| code.is_some()).or(code.map(str::to_uppercase));
            out.extend(name.filter(|n| !out.contains(n)));
        }
        out
    };
    let list = |mut names: Vec<String>| {
        let hidden = names.len().saturating_sub(5);
        names.truncate(5);
        if hidden > 0 { format!("{} +{hidden}", names.join(", ")) } else { names.join(", ") }
    };
    let audio = languages("Audio");
    let mut out = vec![("Language", if audio.is_empty() { "Unknown".into() } else { list(audio) })];
    let subtitles = languages("Subtitle");
    if !subtitles.is_empty() {
        out.push(("Subtitles", list(subtitles)));
    }
    out.extend(source.size.filter(|s| *s > 0).map(|s| ("Size", format_size(s))));
    out.extend(source.bitrate.filter(|b| *b > 0).map(|b| ("Bitrate", format_bitrate(b))));
    out
}

/// Counted like Windows Explorer, where 1 GB is 1024 MB.
pub fn format_size(bytes: i64) -> String {
    let mb = bytes as f64 / 1024.0 / 1024.0;
    if mb < 1000.0 { format!("{mb:.0} MB") } else { format!("{:.1} GB", mb / 1024.0) }
}

fn facts(item: &Item, has_imdb: bool) -> String {
    let mut out: Vec<String> = vec![];
    if item.kind == "Episode" {
        out.extend(item.episode_code());
    }
    out.extend(item.production_year.map(|y| y.to_string()));
    out.push(minutes(item.runtime_secs()));
    out.extend(item.official_rating.clone());
    // From TMDB or IMDb, depending on the server.
    out.extend(item.community_rating.filter(|_| !has_imdb).map(|r| format!("★ {r:.1}")));
    out.extend(item.genres.iter().take(3).cloned());
    out.retain(|s| !s.is_empty());
    out.join("  ·  ")
}

/// Short labels such as "4K", "Dolby Vision" or "TrueHD 7.1".
fn format_tags(source: &MediaSource) -> Vec<String> {
    let mut tags = vec![];
    if let Some(v) = source.media_streams.iter().find(|m| m.kind == "Video") {
        let (w, h) = (v.width.unwrap_or(0), v.height.unwrap_or(0));
        // Width too, because widescreen films are cropped in height.
        tags.push(
            match () {
                _ if w >= 7000 => "8K".into(),
                _ if w >= 3200 || h >= 2000 => "4K".into(),
                _ if w >= 1800 || h >= 1000 => "1080p".into(),
                _ if w >= 1200 || h >= 700 => "720p".into(),
                _ => format!("{h}p"),
            },
        );
        match v.video_range_type.as_deref() {
            Some(r) if r.starts_with("DOVI") => tags.push("Dolby Vision".into()),
            Some("HDR10Plus") => tags.push("HDR10+".into()),
            Some(r @ ("HDR10" | "HLG")) => tags.push(r.into()),
            _ => {}
        }
        tags.extend(v.codec.as_ref().map(|c| c.to_uppercase()));
    }
    if let Some(a) = source.media_streams.iter().find(|m| m.kind == "Audio") {
        let codec = match a.codec.as_deref().unwrap_or("") {
            "truehd" => "TrueHD".into(),
            "eac3" => "Dolby Digital+".into(),
            "ac3" => "Dolby Digital".into(),
            "dts" | "dca" => a.profile.clone().filter(|p| p.starts_with("DTS")).unwrap_or_else(|| "DTS".into()),
            c => c.to_uppercase(),
        };
        let atmos = if a.profile.as_deref().is_some_and(|p| p.contains("Atmos")) { " Atmos" } else { "" };
        tags.push(format!("{codec}{atmos} {}", a.channel_layout.as_deref().unwrap_or("")).trim().to_owned());
    }
    if source.media_streams.iter().any(|m| m.kind == "Subtitle") {
        tags.push("Subtitles".into());
    }
    tags
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::MediaStream;

    #[test]
    fn tags_name_the_formats_people_know() {
        let source = MediaSource {
            media_streams: vec![
                MediaStream {
                    kind: "Video".into(),
                    codec: Some("hevc".into()),
                    width: Some(3840),
                    height: Some(1600),
                    video_range_type: Some("DOVIWithHDR10".into()),
                    ..Default::default()
                },
                MediaStream {
                    kind: "Audio".into(),
                    codec: Some("truehd".into()),
                    profile: Some("Dolby TrueHD + Dolby Atmos".into()),
                    channel_layout: Some("7.1".into()),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(format_tags(&source), ["4K", "Dolby Vision", "HEVC", "TrueHD Atmos 7.1"]);
    }

    #[test]
    fn file_facts_name_languages_size_and_bitrate() {
        let stream = |kind: &str, code: &str, name: Option<&str>| MediaStream {
            kind: kind.into(),
            language: Some(code.into()),
            localized_language: name.map(Into::into),
            ..Default::default()
        };
        let mut source = MediaSource {
            size: Some(13_314_398_618),
            bitrate: Some(16_200_000),
            media_streams: vec![
                stream("Audio", "eng", Some("English")),
                stream("Audio", "eng", Some("English")),
                stream("Audio", "ger", None),
                stream("Subtitle", "und", Some("Undetermined")),
            ],
            ..Default::default()
        };
        let expected = [("Language", "English, GER"), ("Size", "12.4 GB"), ("Bitrate", "16 Mbit/s")];
        assert_eq!(file_facts(&source), expected.map(|(n, v)| (n, v.to_owned())));
        source.media_streams.clear();
        source.size = Some(734_003_200);
        assert_eq!(file_facts(&source)[0].1, "Unknown");
        assert_eq!(file_facts(&source)[1].1, "700 MB");
    }

    #[test]
    fn runtimes_round_to_minutes() {
        assert_eq!(minutes(20.0), "");
        assert_eq!(minutes(2700.0), "45 min");
        assert_eq!(minutes(7260.0), "2 h 1 min");
    }
}
