//! Home, library grid, and search.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{ScrollArea, Ui, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font};
use super::widgets::{
    CARD_TEXT, CardShape, PAGE_MARGIN, card, card_row, cover_image_from_top, error_notice, gradient, icon_button, icon_text, notice,
    placeholder_icon, primary_button, skeleton_row, text_block,
};
use super::{Action, Cx, look, requests};
use crate::api::{Client, Ideas, Item, ItemList, LibraryQuery, SortBy, unreachable};
use crate::couch;
use crate::config::Banner;
use crate::player::format_time;
use crate::seerr::{Availability, Title};
use crate::tasks::Load;

// ---------------------------------------------------------------------- home

#[derive(Default)]
pub struct Home {
    resume: Load<Vec<Item>>,
    next_up: Load<Vec<Item>>,
    latest: Vec<(Item, Load<Vec<Item>>)>,
    suggestions: Load<Vec<Item>>,
    /// The suggestion on show. It stays when the list around it changes.
    suggested: Option<String>,
    ideas: Load<Ideas>,
    /// From Seerr, for titles the library doesn't have.
    missing: Load<Vec<Title>>,
    missing_current: bool,
    unsaved: bool,
}

const RESUME: &str = "resume";
const NEXT_UP: &str = "next-up";
const BECAUSE: &str = "because";
const GENRES: &str = "genres";
const BEST: &str = "best";
const MISSING: &str = "missing";

impl Home {
    pub fn load(&mut self, ctx: &egui::Context, client: &Arc<Client>, views: &[Item]) {
        let c = client.clone();
        self.resume.reload(ctx, move || c.resume());
        let c = client.clone();
        self.next_up.reload(ctx, move || c.next_up(None));
        let (c, old) = (client.clone(), self.suggestions.value.clone().unwrap_or_default());
        // Not a new list each time, because the banner would change after every action.
        self.suggestions.reload(ctx, move || {
            let left = if old.is_empty() { vec![] } else { c.still_unwatched(&old)? };
            if left.is_empty() { c.suggestions() } else { Ok(left) }
        });
        let (c, old) = (client.clone(), self.ideas.value.clone());
        self.ideas.reload(ctx, move || c.ideas(old));
        self.load_latest(ctx, client, views);
        self.missing_current = false;
    }

    /// Fetches the titles to request again, because one of them was.
    pub fn reload_missing(&mut self) {
        self.missing_current = false;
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
        self.suggestions.poll();
        self.ideas.poll();
        self.missing.poll();
        if let Some(seerr) = cx.seerr.value.clone().filter(|_| !self.missing_current) {
            self.missing_current = true;
            let c = cx.client.clone();
            self.missing.reload(ui.ctx(), move || seerr.suggestions(&c.watched_numbers()?));
        }
        for (_, l) in &mut self.latest {
            l.poll();
        }
        let failed = self.resume.error.clone().filter(|_| self.resume.value.is_none());
        if let Some(e) = failed {
            if unreachable(&e) && cx.offline.has_ready() {
                let hint = "You can still watch what is on this PC. This page comes back once your server does.";
                notice(ui, icon::WIFI_SLASH, "Can't reach your server", hint);
                ui.vertical_centered(|ui| {
                    if primary_button(ui, icon::HARD_DRIVES, "Show what's on this PC").clicked() {
                        cx.actions.push(Action::ShowOffline);
                    }
                });
                return;
            }
            if error_notice(ui, &e) {
                let views: Vec<Item> = self.latest.iter().map(|l| l.0.clone()).collect();
                self.load(ui.ctx(), cx.client, &views);
            }
            return;
        }
        let corner = ui.max_rect().right_top();
        let mut rows = [
            (RESUME, "Continue watching"),
            (NEXT_UP, "Next up"),
            (BECAUSE, "Because you watched…"),
            (GENRES, "Your favorite genres"),
            (BEST, "Top rated, not seen yet"),
        ]
        .map(|(id, name)| (id.to_owned(), name.to_owned()))
        .to_vec();
        if cx.settings.has_seerr() {
            rows.push((MISSING.to_owned(), "Not in your library yet".to_owned()));
        }
        rows.extend(self.latest.iter().map(|(v, _)| (v.id.clone(), format!("New in {}", v.name))));

        let page = ScrollArea::vertical().id_salt("home").auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            if !self.banner(ui, cx) {
                // Room for the button in the corner.
                ui.add_space(44.0);
            }
            let ids: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
            for row in look::arrange(&cx.settings.look.rows, &ids).iter().filter(|r| r.shown) {
                self.row(ui, cx, &row.id);
            }
            ui.add_space(32.0);
        });
        self.customize(ui, cx, corner - vec2(0.0, page.state.clamped_offset().y), &rows);
    }

    fn row(&self, ui: &mut Ui, cx: &mut Cx, id: &str) {
        let size = cx.settings.look.card_size;
        if id == MISSING {
            let titles = self.missing.value.as_deref().unwrap_or(&[]);
            return requests::title_row(ui, cx, "Not in your library yet", titles);
        }
        if let Some(ideas) = &self.ideas.value {
            match id {
                BECAUSE => {
                    for (name, items) in &ideas.because {
                        card_row(ui, cx, &format!("Because you watched {name}"), items, None);
                    }
                }
                GENRES => {
                    for (genre, items) in &ideas.genres {
                        card_row(ui, cx, &format!("More {genre}"), items, None);
                    }
                }
                BEST => card_row(ui, cx, "Top rated, not seen yet", &ideas.best, None),
                _ => {}
            }
        }
        let (title, load, shape) = match id {
            RESUME => ("Continue watching".to_owned(), &self.resume, Some(CardShape::Landscape)),
            NEXT_UP => ("Next up".to_owned(), &self.next_up, Some(CardShape::Landscape)),
            _ => match self.latest.iter().find(|(v, _)| v.id == id) {
                Some((view, load)) => (format!("New in {}", view.name), load, None),
                None => return,
            },
        };
        match &load.value {
            Some(items) => card_row(ui, cx, &title, items, shape),
            // Often empty, so a placeholder would only flash.
            None if id == NEXT_UP => {}
            None if load.is_loading() => skeleton_row(ui, &title, shape.unwrap_or(CardShape::Poster), size),
            None => {}
        }
    }

    /// Returns false when there is nothing to show at the top.
    fn banner(&mut self, ui: &mut Ui, cx: &mut Cx) -> bool {
        let ideas = self.suggestions.value.as_deref().unwrap_or(&[]);
        match cx.settings.look.banner {
            Banner::Off => return false,
            Banner::Suggestion if !ideas.is_empty() => {
                let shown = self.suggested.as_ref().and_then(|id| ideas.iter().position(|i| i.id == *id)).unwrap_or(0);
                // The neighbours load ahead, so clicking through is instant.
                let around = [(shown + 1) % ideas.len(), (shown + ideas.len() - 1) % ideas.len()];
                let width = hero_art(vec2(ui.available_width(), hero_height(ui))).x * ui.ctx().pixels_per_point();
                for backdrop in around.iter().filter_map(|n| ideas[*n].backdrop()) {
                    cx.images.get(ui.ctx(), cx.client, &backdrop, width);
                }
                if let Some(next) = hero(ui, cx, &ideas[shown], Some((shown, ideas.len()))) {
                    self.suggested = Some(ideas[next].id.clone());
                }
                return true;
            }
            // Keeps the page from jumping once the suggestions arrive.
            Banner::Suggestion if self.suggestions.is_loading() => {
                ui.allocate_space(vec2(ui.available_width(), hero_height(ui)));
                return true;
            }
            Banner::Suggestion | Banner::Continue => {}
        }
        let lists = [&self.resume, &self.next_up].into_iter().chain(self.latest.iter().map(|l| &l.1));
        let mut items = lists.filter_map(|l| l.value.as_ref()).flatten();
        match items.find(|i| i.backdrop().is_some()) {
            Some(item) => {
                hero(ui, cx, item, None);
                true
            }
            None => false,
        }
    }

    fn customize(&mut self, ui: &mut Ui, cx: &mut Cx, corner: egui::Pos2, rows: &[(String, String)]) {
        let size = vec2(126.0, 38.0);
        let at = egui::Rect::from_min_size(corner + vec2(-size.x - 24.0, 18.0), size);
        let text = icon_text(icon::PALETTE, "Customize", 14.0, Weight::Medium);
        let button = ui.put(at, egui::Button::new(text).fill(theme::surface()).corner_radius(19));
        let look = &mut cx.settings.look;
        let before = look.clone();
        egui::Popup::menu(&button)
            .align(egui::RectAlign::BOTTOM_END)
            .frame(egui::Frame::popup(ui.style()).inner_margin(16).corner_radius(16))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                couch::stays_open(ui.ctx());
                look::panel(ui, look, rows);
            });
        self.unsaved |= *look != before;
        // Picking a colour changes it many times a second.
        if self.unsaved && !ui.input(|i| i.pointer.any_down()) {
            self.unsaved = false;
            cx.actions.push(Action::SaveSettings);
        }
    }
}

const BACKDROP: f32 = 16.0 / 9.0;

/// Most of the page, with a glimpse of the first row below, but no more than the picture has.
fn hero_height(ui: &Ui) -> f32 {
    (ui.available_height() * 0.78).min(ui.available_width() / BACKDROP).max(320.0)
}

/// How large the picture is on a banner of this size: all of it, as high as the banner.
fn hero_art(banner: egui::Vec2) -> egui::Vec2 {
    vec2((banner.y * BACKDROP).min(banner.x), banner.y)
}

/// A large picture with the title and buttons. For a suggestion, `place` is its number
/// and how many there are, and the result is the number of the one to go to.
fn hero(ui: &mut Ui, cx: &mut Cx, item: &Item, place: Option<(usize, usize)>) -> Option<usize> {
    let height = hero_height(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    // On the right, because the text is on the left. The page's colour fills what is left over.
    let art = egui::Align2::RIGHT_TOP.align_size_within_rect(hero_art(rect.size()), rect);
    cover_image_from_top(ui, cx, art, item.backdrop().as_ref(), placeholder_icon(item));
    let clear = egui::Color32::TRANSPARENT;
    if art.min.x > rect.min.x + 0.5 {
        gradient(ui, art.with_max_x(art.min.x + art.width() * 0.3), [theme::bg(), clear, theme::bg(), clear]);
    }
    let shade = theme::bg().gamma_multiply(0.92);
    gradient(ui, rect.with_max_x(rect.center().x + rect.width() * 0.25), [shade, clear, shade, clear]);
    gradient(ui, rect.with_min_y(rect.max.y - (height * 0.5).min(300.0)), [clear, clear, theme::bg(), theme::bg()]);

    let width = (rect.width() * 0.5).clamp(300.0, 620.0).min(rect.width() - 2.0 * PAGE_MARGIN);
    let x = rect.min.x + PAGE_MARGIN;
    let mut y = rect.max.y - 190.0;
    let title = item.card_title();
    let at = egui::pos2(x, y - 48.0);
    if place.is_some() {
        let above = egui::pos2(x, at.y - 22.0);
        text_block(ui, above, width, 1, font(13.5, Weight::SemiBold), theme::accent(), "Suggested for you");
    }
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
    let pages = place.filter(|p| p.1 > 1).and_then(|(shown, count)| {
        let room = rect.width() - 2.0 * PAGE_MARGIN - 230.0;
        pager(ui, rect.right_bottom() - vec2(PAGE_MARGIN, 34.0), room, shown, count)
    });
    // All of the picture, not only the button.
    couch::show_row(ui, rect);
    pages
}

/// Arrows with a dot for each suggestion between them, ending at `right`. Where the
/// buttons leave no `room` for the dots, there are only the arrows.
fn pager(ui: &mut Ui, right: egui::Pos2, room: f32, shown: usize, count: usize) -> Option<usize> {
    const ARROW: f32 = 40.0;
    const DOT: f32 = 14.0;
    let arrows = 2.0 * ARROW + 16.0;
    let dots = if arrows + count as f32 * DOT <= room { count } else { 0 };
    let width = arrows + dots as f32 * DOT;
    let area = egui::Rect::from_min_size(right - vec2(width, ARROW / 2.0), vec2(width, ARROW));
    let mut step = 0;
    let mut to = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if icon_button(ui, icon::CARET_LEFT, "Previous suggestion", ARROW).clicked() {
                step = count - 1;
            }
            ui.add_space(8.0);
            for n in 0..dots {
                let (dot, response) = ui.allocate_exact_size(vec2(DOT, 24.0), egui::Sense::CLICK);
                let label = format!("Suggestion {} of {count}", n + 1);
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, n == shown, &label));
                let lit = response.hovered();
                let color = if n == shown { theme::accent() } else { theme::TEXT.gamma_multiply(if lit { 0.9 } else { 0.4 }) };
                ui.painter().circle_filled(dot.center(), if n == shown || lit { 4.5 } else { 3.5 }, color);
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    to = Some(n);
                }
            }
            ui.add_space(8.0);
            if icon_button(ui, icon::CARET_RIGHT, "Next suggestion", ARROW).clicked() {
                step = 1;
            }
        });
    });
    let free = ui.memory(|m| m.focused().is_none()) && !egui::Popup::is_any_open(ui.ctx());
    if free && ui.input(|i| i.key_pressed(egui::Key::ArrowRight)) {
        step = 1;
    } else if free && ui.input(|i| i.key_pressed(egui::Key::ArrowLeft)) {
        step = count - 1;
    }
    to.or((step > 0).then(|| (shown + step) % count))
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
            .look_up(ctx, move || c.library_page(&q, page * PAGE_SIZE, PAGE_SIZE));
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
            // With an id of their own, they are still the same without the number before them.
            let filters = egui::UiBuilder::new().id_salt("filters");
            let filters = filters.layout(egui::Layout::right_to_left(egui::Align::Center));
            ui.scope_builder(filters, |ui| {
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
        let target = shape.row_width(cx.settings.look.card_size);
        let width = ui.available_width() - 2.0 * PAGE_MARGIN;
        let columns = ((width + gap) / (target + gap)).floor().max(2.0) as usize;
        let card_w = (width - gap * (columns - 1) as f32) / columns as f32;
        let row_h = card_w / shape.aspect() + CARD_TEXT;
        let count = self.total.unwrap_or(columns * 4);
        let mut wanted = 0..0;

        ui.spacing_mut().item_spacing.y = 16.0;
        ScrollArea::vertical().id_salt(("grid", self.generation)).auto_shrink(false).show_rows(
            ui,
            row_h,
            count.div_ceil(columns),
            |ui, rows| {
                let screen = rows.len();
                let ahead = rows.start.saturating_sub(screen)..rows.end + screen;
                wanted = (ahead.start * columns).min(count) / PAGE_SIZE..(ahead.end * columns).min(count).div_ceil(PAGE_SIZE);
                let item = |index: usize| self.pages.get(&(index / PAGE_SIZE))?.value.as_ref()?.items.get(index % PAGE_SIZE);
                // The rows that come next already get their pictures. Those on screen are asked
                // for last, which puts them first.
                for row in [rows.start.saturating_sub(1), rows.end] {
                    for item in (row * columns..((row + 1) * columns).min(count)).filter_map(item) {
                        super::widgets::fetch_picture(ui, cx, item, shape, card_w);
                    }
                }
                for row in rows {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(PAGE_MARGIN);
                        for index in (row * columns..(row + 1) * columns).take_while(|i| *i < count) {
                            match item(index) {
                                Some(item) => {
                                    ui.push_id(index, |ui| card(ui, cx, item, shape, card_w));
                                }
                                None => {
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(card_w, row_h), egui::Sense::hover());
                                    let art = r.with_max_y(r.max.y - CARD_TEXT);
                                    ui.painter().rect_filled(art, 10.0, theme::surface());
                                }
                            }
                            ui.add_space(gap);
                        }
                    });
                }
            },
        );
        // What was only passed on the way isn't worth waiting for.
        self.pages.retain(|n, p| *n == 0 || p.value.is_some() || !p.is_loading() || wanted.contains(n));
        for page in wanted {
            if self.pages.get(&page).is_none_or(|p| p.is_idle()) {
                self.fetch(ui.ctx(), cx.client, page);
            }
        }
    }
}

// -------------------------------------------------------------------- search

/// A text field that reports what to look for after a short pause in typing.
#[derive(Default)]
pub struct SearchBox {
    text: String,
    sent: String,
    edited_at: f64,
    focused: bool,
}

impl SearchBox {
    pub fn term(&self) -> &str {
        &self.sent
    }

    /// Returns true when the term just changed.
    pub fn ui(&mut self, ui: &mut Ui, hint: &str) -> bool {
        ui.add_space(24.0);
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            let edit = egui::TextEdit::singleline(&mut self.text)
                .hint_text(hint)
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
        let term = self.text.trim();
        if term == self.sent {
            return false;
        }
        let wait = 0.25 - (ui.input(|i| i.time) - self.edited_at);
        if !term.is_empty() && wait > 0.0 {
            ui.ctx().request_repaint_after_secs(wait as f32);
            return false;
        }
        self.sent = term.to_owned();
        true
    }
}

#[derive(Default)]
pub struct Search {
    input: SearchBox,
    results: Load<Vec<Item>>,
    /// Matches from Seerr that aren't in the library.
    missing: Load<Vec<Title>>,
}

impl Search {
    pub fn refresh(&mut self, ctx: &egui::Context, client: &Arc<Client>) {
        if !self.input.term().is_empty() {
            let (c, term) = (client.clone(), self.input.term().to_owned());
            self.results.look_up(ctx, move || c.search_all(&term));
        }
    }

    /// Looks for titles to request again, for new requests.
    pub fn forget_missing(&mut self) {
        self.missing = Load::default();
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        self.results.poll();
        self.missing.poll();
        if self.input.ui(ui, "Search movies, shows, people and music") {
            self.missing = Load::default();
            if self.input.term().is_empty() {
                self.results = Load::default();
            }
            self.refresh(ui.ctx(), cx.client);
        }
        if let Some(seerr) = &cx.seerr.value
            && self.missing.is_idle()
            && !self.input.term().is_empty()
        {
            let (s, term) = (seerr.clone(), self.input.term().to_owned());
            self.missing.reload(ui.ctx(), move || {
                let mut found = s.search(&term)?;
                found.retain(|t| t.availability() != Availability::Available);
                Ok(found)
            });
        }
        if self.input.term().is_empty() {
            return;
        }
        if let Some(e) = self.results.error.clone().filter(|_| !self.results.is_loading()) {
            if error_notice(ui, &e) {
                self.refresh(ui.ctx(), cx.client);
            }
            return;
        }
        let Some(items) = &self.results.value else { return };
        let missing = self.missing.value.as_deref().unwrap_or(&[]);
        if items.is_empty() && missing.is_empty() && !self.missing.is_loading() {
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
            requests::title_row(ui, cx, "Not in your library yet", missing);
            ui.add_space(32.0);
        });
    }
}
