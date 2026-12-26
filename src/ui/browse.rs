//! Home, library grid, and search.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{ScrollArea, Ui, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font};
use super::widgets::{
    CARD_TEXT, CardShape, PAGE_MARGIN, card, card_row, cover_image, error_notice, gradient, icon_text, notice,
    placeholder_icon, primary_button, skeleton_row, text_block,
};
use super::{Action, Cx};
use crate::api::{Client, Item, ItemList, LibraryQuery, SortBy};
use crate::player::format_time;
use crate::tasks::Load;

// ---------------------------------------------------------------------- home

#[derive(Default)]
pub struct Home {
    resume: Load<Vec<Item>>,
    next_up: Load<Vec<Item>>,
    latest: Vec<(Item, Load<Vec<Item>>)>,
}

impl Home {
    pub fn load(&mut self, ctx: &egui::Context, client: &Arc<Client>, views: &[Item]) {
        let c = client.clone();
        self.resume.reload(ctx, move || c.resume());
        let c = client.clone();
        self.next_up.reload(ctx, move || c.next_up(None));
        self.load_latest(ctx, client, views);
    }

    pub fn load_latest(&mut self, ctx: &egui::Context, client: &Arc<Client>, views: &[Item]) {
        let mut old = std::mem::take(&mut self.latest);
        for view in views {
            let known = old.iter().position(|(v, _)| v.id == view.id);
            let mut load = known.map(|i| old.swap_remove(i).1).unwrap_or_default();
            let (c, id) = (client.clone(), view.id.clone());
            load.reload(ctx, move || c.latest(&id));
            self.latest.push((view.clone(), load));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        self.resume.poll();
        self.next_up.poll();
        for (_, l) in &mut self.latest {
            l.poll();
        }
        let failed = self.resume.error.clone().filter(|_| self.resume.value.is_none());
        if let Some(e) = failed {
            if error_notice(ui, &e) {
                let views: Vec<Item> = self.latest.iter().map(|l| l.0.clone()).collect();
                self.load(ui.ctx(), cx.client, &views);
            }
            return;
        }
        ScrollArea::vertical().id_salt("home").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            let empty = vec![];
            let resume = self.resume.value.as_ref().unwrap_or(&empty);
            let next = self.next_up.value.as_ref().unwrap_or(&empty);
            let newest = self.latest.iter().filter_map(|(_, l)| l.value.as_ref()).flatten();
            if let Some(item) = resume.iter().chain(next).chain(newest).find(|i| i.backdrop().is_some()) {
                hero(ui, cx, item);
            } else {
                ui.add_space(20.0);
            }
            if self.resume.value.is_none() {
                skeleton_row(ui, "Continue watching", CardShape::Landscape);
            }
            card_row(ui, cx, "Continue watching", resume, Some(CardShape::Landscape));
            card_row(ui, cx, "Next up", next, Some(CardShape::Landscape));
            for (view, items) in &self.latest {
                let title = format!("New in {}", view.name);
                match &items.value {
                    Some(items) => card_row(ui, cx, &title, items, None),
                    None if items.is_loading() => skeleton_row(ui, &title, CardShape::Poster),
                    None => {}
                }
            }
            ui.add_space(32.0);
        });
    }
}

fn hero(ui: &mut Ui, cx: &mut Cx, item: &Item) {
    let height = (ui.available_height() * 0.52).clamp(280.0, 520.0);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    cover_image(ui, cx, rect, item.backdrop().as_ref(), 0, placeholder_icon(item));
    let clear = egui::Color32::TRANSPARENT;
    let shade = theme::BG.gamma_multiply(0.92);
    gradient(ui, rect.with_max_x(rect.center().x + rect.width() * 0.25), [shade, clear, shade, clear]);
    gradient(ui, rect.with_min_y(rect.max.y - height * 0.5), [clear, clear, theme::BG, theme::BG]);

    let width = (rect.width() * 0.5).clamp(300.0, 620.0).min(rect.width() - 2.0 * PAGE_MARGIN);
    let x = rect.min.x + PAGE_MARGIN;
    let mut y = rect.max.y - 190.0;
    let title = item.card_title();
    let at = egui::pos2(x, y - 48.0);
    y = at.y + text_block(ui, at, width, 1, font(36.0, Weight::Bold), theme::TEXT, title).y + 6.0;
    let mut facts: Vec<String> = vec![];
    let subtitle = item.card_subtitle();
    if !subtitle.is_empty() {
        facts.push(subtitle);
    }
    if let Some(r) = item.community_rating {
        facts.push(format!("★ {r:.1}"));
    }
    facts.extend(item.genres.iter().take(2).cloned());
    y += text_block(ui, egui::pos2(x, y), width, 1, font(14.0, Weight::Medium), theme::MUTED, &facts.join("  ·  ")).y + 8.0;
    if let Some(text) = &item.overview {
        text_block(ui, egui::pos2(x, y), width, 3, font(14.0, Weight::Regular), theme::TEXT, text);
    }
    let buttons = egui::Rect::from_min_size(egui::pos2(x, rect.max.y - 56.0), vec2(width, 46.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(buttons), |ui| {
        ui.horizontal(|ui| {
            if item.is_playable() {
                let label = match item.progress() {
                    Some(_) => format!("Resume from {}", format_time(item.resume_secs())),
                    None => "Play".into(),
                };
                if primary_button(ui, icon::PLAY, &label).clicked() {
                    cx.actions.push(Action::Play(item.clone(), None, Default::default()));
                }
            }
            let more = egui::Button::new("Details").corner_radius(10).min_size(vec2(0.0, 44.0));
            if ui.add(more).clicked() {
                cx.actions.push(Action::Open(item.clone()));
            }
        });
    });
}

// ------------------------------------------------------------------- library

const PAGE_SIZE: usize = 100;

pub struct Library {
    title: String,
    query: LibraryQuery,
    pages: HashMap<usize, Load<ItemList>>,
    total: Option<usize>,
    genres: Load<Vec<String>>,
    /// Bumped on every new query, so the grid scrolls back to the top.
    generation: u32,
}

impl Library {
    pub fn new(ctx: &egui::Context, client: &Arc<Client>, view: &Item) -> Self {
        let (c, id) = (client.clone(), view.id.clone());
        Self {
            title: view.name.clone(),
            query: LibraryQuery {
                parent: Some(view.id.clone()),
                collection_type: view.collection_type.clone(),
                sort: SortBy::Name,
                unplayed: false,
                favorites: false,
                genre: None,
            },
            pages: HashMap::new(),
            total: None,
            genres: Load::start(ctx, move || c.genres(&id)),
            generation: 0,
        }
    }

    pub fn favorites() -> Self {
        Self {
            title: "Favorites".into(),
            query: LibraryQuery {
                parent: None,
                collection_type: None,
                sort: SortBy::Name,
                unplayed: false,
                favorites: true,
                genre: None,
            },
            pages: HashMap::new(),
            total: None,
            genres: Load::default(),
            generation: 0,
        }
    }

    pub fn view_id(&self) -> Option<&str> {
        self.query.parent.as_deref()
    }

    /// Refetches what is loaded, keeping the grid in place.
    pub fn refresh(&mut self, ctx: &egui::Context, client: &Arc<Client>) {
        if self.query.sort == SortBy::Random {
            return; // It would shuffle under the user's eyes.
        }
        let pages: Vec<usize> = self.pages.keys().copied().collect();
        for page in pages {
            self.fetch(ctx, client, page);
        }
    }

    fn fetch(&mut self, ctx: &egui::Context, client: &Arc<Client>, page: usize) {
        let (c, q) = (client.clone(), self.query.clone());
        self.pages
            .entry(page)
            .or_default()
            .reload(ctx, move || c.library_page(&q, page * PAGE_SIZE, PAGE_SIZE));
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        for load in self.pages.values_mut() {
            if load.poll()
                && let Some(list) = &load.value
            {
                self.total = Some(list.total_record_count);
            }
        }
        self.genres.poll();
        if self.pages.is_empty() {
            self.fetch(ui.ctx(), cx.client, 0);
        }

        ui.add_space(24.0);
        let before = self.query.clone();
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            ui.heading(&self.title);
            if let Some(n) = self.total {
                ui.label(egui::RichText::new(n.to_string()).font(font(16.0, Weight::Medium)).color(theme::MUTED));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(PAGE_MARGIN);
                egui::ComboBox::from_id_salt("sort")
                    .selected_text(self.query.sort.label())
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for s in SortBy::ALL {
                            ui.selectable_value(&mut self.query.sort, s, s.label());
                        }
                    });
                if let Some(genres) = self.genres.value.as_ref().filter(|g| !g.is_empty()) {
                    egui::ComboBox::from_id_salt("genre")
                        .selected_text(self.query.genre.as_deref().unwrap_or("All genres"))
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.query.genre, None, "All genres");
                            for g in genres {
                                ui.selectable_value(&mut self.query.genre, Some(g.clone()), g);
                            }
                        });
                }
                if self.query.parent.is_some() {
                    ui.toggle_value(&mut self.query.favorites, icon_text(icon::HEART, "Favorites", 14.0, Weight::Medium));
                    ui.toggle_value(&mut self.query.unplayed, icon_text(icon::EYE_SLASH, "Unwatched", 14.0, Weight::Medium));
                }
            });
        });
        if self.query != before {
            self.pages.clear();
            self.total = None;
            self.generation += 1;
            self.fetch(ui.ctx(), cx.client, 0);
        }
        ui.add_space(8.0);

        let first = &self.pages[&0];
        if let (None, Some(e)) = (&first.value, &first.error) {
            if error_notice(ui, &e.clone()) {
                self.fetch(ui.ctx(), cx.client, 0);
            }
            return;
        }
        if self.total == Some(0) {
            notice(ui, icon::FILM_SLATE, "Nothing here", "No titles match these filters.");
            return;
        }
        self.grid(ui, cx);
    }

    /// Lays out only the rows on screen, so size doesn't matter: a library of
    /// 50,000 titles scrolls like one of 50.
    fn grid(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let shape = self
            .pages
            .get(&0)
            .and_then(|p| p.value.as_ref())
            .and_then(|l| l.items.first())
            .map_or(CardShape::Poster, CardShape::for_item);
        let gap = 20.0;
        let target = if shape == CardShape::Landscape { 270.0 } else { 164.0 };
        let width = ui.available_width() - 2.0 * PAGE_MARGIN;
        let columns = ((width + gap) / (target + gap)).floor().max(2.0) as usize;
        let card_w = (width - gap * (columns - 1) as f32) / columns as f32;
        let row_h = card_w / shape.aspect() + CARD_TEXT;
        let count = self.total.unwrap_or(columns * 4);
        let mut wanted: Vec<usize> = vec![];

        ui.spacing_mut().item_spacing.y = 16.0;
        ScrollArea::vertical().id_salt(("grid", self.generation)).auto_shrink(false).show_rows(
            ui,
            row_h,
            count.div_ceil(columns),
            |ui, rows| {
                for row in rows {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(PAGE_MARGIN);
                        for index in (row * columns..(row + 1) * columns).take_while(|i| *i < count) {
                            let page = index / PAGE_SIZE;
                            if !wanted.contains(&page) {
                                wanted.push(page);
                            }
                            let item = self
                                .pages
                                .get(&page)
                                .and_then(|p| p.value.as_ref())
                                .and_then(|l| l.items.get(index % PAGE_SIZE));
                            match item {
                                Some(item) => {
                                    ui.push_id(index, |ui| card(ui, cx, item, shape, card_w));
                                }
                                None => {
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(card_w, row_h), egui::Sense::hover());
                                    let art = r.with_max_y(r.max.y - CARD_TEXT);
                                    ui.painter().rect_filled(art, 10.0, theme::SURFACE);
                                }
                            }
                            ui.add_space(gap);
                        }
                    });
                }
            },
        );
        for page in wanted {
            if self.pages.get(&page).is_none_or(|p| p.is_idle()) {
                self.fetch(ui.ctx(), cx.client, page);
            }
        }
    }
}

// -------------------------------------------------------------------- search

#[derive(Default)]
pub struct Search {
    text: String,
    sent: String,
    edited_at: f64,
    results: Load<Vec<Item>>,
    focused: bool,
}

impl Search {
    pub fn refresh(&mut self, ctx: &egui::Context, client: &Arc<Client>) {
        if !self.sent.is_empty() {
            let (c, term) = (client.clone(), self.sent.clone());
            self.results.reload(ctx, move || {
                let mut found = c.search(&term)?;
                found.extend(c.search_people(&term).unwrap_or_default());
                Ok(found)
            });
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        self.results.poll();
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            let edit = egui::TextEdit::singleline(&mut self.text)
                .hint_text("Search movies, shows, people and music")
                .font(font(17.0, Weight::Regular))
                .margin(egui::Margin::symmetric(16, 12))
                .desired_width((ui.available_width() - PAGE_MARGIN - 32.0).min(620.0));
            let response = ui.add(edit);
            if !self.focused {
                self.focused = true;
                response.request_focus();
            }
            if response.changed() {
                self.edited_at = ui.input(|i| i.time);
            }
        });

        // Wait for a short pause in typing before asking the server.
        let term = self.text.trim().to_owned();
        if term != self.sent {
            let wait = 0.25 - (ui.input(|i| i.time) - self.edited_at);
            if term.is_empty() {
                self.sent.clear();
                self.results = Load::default();
            } else if wait <= 0.0 {
                self.sent = term;
                self.refresh(ui.ctx(), cx.client);
            } else {
                ui.ctx().request_repaint_after_secs(wait as f32);
            }
        }
        if self.sent.is_empty() {
            return;
        }
        if let Some(e) = self.results.error.clone().filter(|_| !self.results.is_loading()) {
            if error_notice(ui, &e) {
                self.refresh(ui.ctx(), cx.client);
            }
            return;
        }
        let Some(items) = &self.results.value else { return };
        if items.is_empty() {
            notice(ui, icon::MAGNIFYING_GLASS, "No matches", "Try a different spelling or a shorter word.");
            return;
        }
        ScrollArea::vertical().id_salt("results").auto_shrink(false).show(ui, |ui| {
            for (title, kinds, shape) in [
                ("Movies", &["Movie", "BoxSet"][..], CardShape::Poster),
                ("Shows", &["Series"], CardShape::Poster),
                ("People", &["Person"], CardShape::Poster),
                ("Episodes", &["Episode"], CardShape::Landscape),
                ("Videos", &["Video", "MusicVideo"], CardShape::Landscape),
                ("Albums", &["MusicAlbum"], CardShape::Square),
                ("Songs", &["Audio"], CardShape::Square),
            ] {
                let group: Vec<Item> =
                    items.iter().filter(|i| kinds.contains(&i.kind.as_str())).cloned().collect();
                card_row(ui, cx, title, &group, Some(shape));
            }
            ui.add_space(32.0);
        });
    }
}
