//! Home, library grid, and search.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{ScrollArea, Ui, vec2};
use egui_phosphor::regular as icon;

use super::filters::filters;
use super::theme::{self, Weight, font};
use super::widgets::{
    CARD_TEXT, CardShape, PAGE_MARGIN, Place, banner_art, banner_height, banner_shade, card, card_in, card_row, cover_image_from_top,
    error_notice, fading_image, icon_button, icon_text, notice, placeholder_icon, primary_button, row, skeleton_row, text_block,
};
use super::{Action, Cx, look, requests};
use crate::api::{Client, Ideas, Item, ItemList, LibraryQuery, SortBy, unreachable};
use crate::couch;
use crate::filter::Filter;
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
    turning: Turning,
    ideas: Load<Ideas>,
    /// From Seerr, for titles the library doesn't have.
    missing: Load<Vec<Title>>,
    missing_current: bool,
    unsaved: bool,
}

/// How long a suggestion stays before the next one comes, and how long they blend.
const STAY: f64 = 10.0;
const BLEND: f64 = 1.4;
/// The same where the user asked for another one.
const QUICK_BLEND: f64 = 0.35;

/// The banner's way from one suggestion to the next.
#[derive(Default)]
struct Turning {
    /// Since when the suggestion on show waits for its turn to end. `None` while it has to stay.
    waiting: Option<f64>,
    /// The one before, when the change began, and how long it takes.
    from: Option<(Item, f64, f64)>,
    /// To notice that the page wasn't drawn for a while.
    pass: u64,
}

impl Turning {
    /// What the picture and text blend from, and how far that is from 0 to 1.
    fn blend(&mut self, ctx: &egui::Context) -> Option<(Item, f32)> {
        let (item, since, takes) = self.from.as_ref()?;
        let done = (ctx.input(|i| i.time) - since) / takes;
        if done >= 1.0 {
            self.from = None;
            return None;
        }
        ctx.request_repaint();
        Some((item.clone(), egui::emath::easing::quadratic_in_out(done as f32)))
    }

    /// Whether it is time for the next one. `hold` starts the wait all over.
    fn is_due(&mut self, ctx: &egui::Context, hold: bool) -> bool {
        let now = ctx.input(|i| i.time);
        let pass = ctx.cumulative_pass_nr();
        let away = pass > self.pass + 1;
        self.pass = pass;
        if hold || away || self.from.is_some() {
            self.waiting = None;
        }
        if hold {
            return false;
        }
        let left = self.waiting.get_or_insert(now).to_owned() + STAY - now;
        if left > 0.0 {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        left <= 0.0
    }

    fn go(&mut self, ctx: &egui::Context, from: &Item, takes: f64) {
        self.from = Some((from.clone(), ctx.input(|i| i.time), takes));
        ctx.request_repaint();
    }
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
        if id == NEXT_UP {
            let items = shown_next(&self.next_up, cx).unwrap_or_default();
            if !items.is_empty() {
                let shape = CardShape::Landscape;
                let width = shape.row_width(size);
                row(ui, "Next up", |ui| {
                    for item in items {
                        ui.push_id(&item.id, |ui| card_in(ui, cx, item, shape, width, Place::NextUp));
                    }
                });
            }
            return;
        }
        let (title, load, shape) = match id {
            RESUME => ("Continue watching".to_owned(), &self.resume, Some(CardShape::Landscape)),
            _ => match self.latest.iter().find(|(v, _)| v.id == id) {
                Some((view, load)) => (format!("New in {}", view.name), load, None),
                None => return,
            },
        };
        match &load.value {
            Some(items) => card_row(ui, cx, &title, items, shape),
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
                let size = vec2(ui.available_width(), banner_height(ui));
                let width = banner_art(egui::Rect::from_min_size(egui::Pos2::ZERO, size)).width() * ui.ctx().pixels_per_point();
                let [next_ready, _] = around.map(|n| match ideas[n].backdrop() {
                    Some(backdrop) => cx.images.get(ui.ctx(), cx.client, &backdrop, width).is_some_and(|i| i.1 >= 1.0),
                    None => true,
                });
                let blend = self.turning.blend(ui.ctx());
                let from = blend.as_ref().map(|(item, done)| (item, *done));
                let hero = hero(ui, cx, &ideas[shown], Some((shown, ideas.len())), from);
                // Not while the user reads, chooses or does something else.
                let hold = !cx.settings.look.banner_turns
                    || ideas.len() < 2
                    || hero.in_use
                    || egui::Popup::is_any_open(ui.ctx())
                    || ui.input(|i| !i.focused || i.events.iter().any(is_action));
                let due = self.turning.is_due(ui.ctx(), hold) && next_ready;
                let to = hero.go_to.map(|n| (n, QUICK_BLEND)).or(due.then_some((around[0], BLEND)));
                if let Some((next, takes)) = to {
                    self.turning.go(ui.ctx(), &ideas[shown], takes);
                    self.suggested = Some(ideas[next].id.clone());
                }
                return true;
            }
            // Keeps the page from jumping once the suggestions arrive.
            Banner::Suggestion if self.suggestions.is_loading() => {
                ui.allocate_space(vec2(ui.available_width(), banner_height(ui)));
                return true;
            }
            Banner::Suggestion | Banner::Continue => {}
        }
        let next = shown_next(&self.next_up, cx).into_iter().flatten();
        let latest = self.latest.iter().filter_map(|l| l.1.value.as_ref()).flatten();
        let mut items = self.resume.value.iter().flatten().chain(next).chain(latest);
        match items.find(|i| i.backdrop().is_some()) {
            Some(item) => {
                hero(ui, cx, item, None, None);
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
        let has_seerr = cx.settings.has_seerr();
        let look = &mut cx.settings.look;
        let before = look.clone();
        egui::Popup::menu(&button)
            .align(egui::RectAlign::BOTTOM_END)
            .frame(egui::Frame::popup(ui.style()).inner_margin(16).corner_radius(16))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                couch::stays_open(ui.ctx());
                look::panel(ui, look, rows, has_seerr);
            });
        self.unsaved |= *look != before;
        // Picking a colour changes it many times a second.
        if self.unsaved && !ui.input(|i| i.pointer.any_down()) {
            self.unsaved = false;
            cx.actions.push(Action::SaveSettings);
        }
    }
}

/// Whether this is the user doing something, more than moving the mouse.
fn is_action(event: &egui::Event) -> bool {
    use egui::Event;
    matches!(event, Event::Key { .. } | Event::PointerButton { .. } | Event::MouseWheel { .. } | Event::Touch { .. })
}

/// The episodes in "Next up", without the ones the user took out.
fn shown_next<'a>(list: &'a Load<Vec<Item>>, cx: &Cx) -> Option<Vec<&'a Item>> {
    let items = list.value.as_ref()?;
    Some(items.iter().filter(|i| cx.settings.is_next(&cx.client.user_id, &i.id)).take(20).collect())
}

struct Hero {
    /// The number of the suggestion to go to.
    go_to: Option<usize>,
    /// The mouse is on the text or a button, or the banner is out of sight.
    in_use: bool,
}

/// A large picture with the title and buttons. For a suggestion, `place` is its number
/// and how many there are, and `from` is the one it replaces with how far that is.
fn hero(ui: &mut Ui, cx: &mut Cx, item: &Item, place: Option<(usize, usize)>, from: Option<(&Item, f32)>) -> Hero {
    let height = banner_height(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), egui::Sense::hover());
    let art = banner_art(rect);
    let picture = item.backdrop();
    match (from, &picture) {
        (Some((old, done)), Some(new)) if old.backdrop().is_some() => {
            cover_image_from_top(ui, cx, art, old.backdrop().as_ref(), "");
            fading_image(ui, cx, art, new, done);
        }
        _ => cover_image_from_top(ui, cx, art, picture.as_ref(), placeholder_icon(item)),
    }
    banner_shade(ui, rect);

    let width = (rect.width() * 0.5).clamp(300.0, 620.0).min(rect.width() - 2.0 * PAGE_MARGIN);
    let x = rect.min.x + PAGE_MARGIN;
    // The old text goes before the new one comes, because both at once can't be read.
    let (item, seen) = match from {
        Some((old, done)) if done < 0.5 => (old, 1.0 - 2.0 * done),
        Some((_, done)) => (item, 2.0 * done - 1.0),
        None => (item, 1.0),
    };
    ui.scope(|ui| {
        ui.multiply_opacity(seen);
        hero_text(ui, rect, width, item, place.is_some());
    });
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
    let go_to = place.filter(|p| p.1 > 1).and_then(|(shown, count)| {
        let room = rect.width() - 2.0 * PAGE_MARGIN - 230.0;
        pager(ui, rect.right_bottom() - vec2(PAGE_MARGIN, 34.0), room, shown, count)
    });
    // All of the picture, not only the button.
    couch::show_row(ui, rect);
    let text = egui::Rect::from_min_max(egui::pos2(x, rect.max.y - 270.0), buttons.max);
    let controls = rect.with_min_y(buttons.min.y);
    let in_use = !ui.is_rect_visible(rect) || ui.rect_contains_pointer(text) || ui.rect_contains_pointer(controls);
    Hero { go_to, in_use }
}

fn hero_text(ui: &Ui, rect: egui::Rect, width: f32, item: &Item, suggested: bool) {
    let x = rect.min.x + PAGE_MARGIN;
    let at = egui::pos2(x, rect.max.y - 238.0);
    if suggested {
        let above = egui::pos2(x, at.y - 22.0);
        text_block(ui, above, width, 1, font(13.5, Weight::SemiBold), theme::accent(), "Suggested for you");
    }
    let mut y = at.y + text_block(ui, at, width, 1, font(36.0, Weight::Bold), theme::TEXT, item.card_title()).y + 6.0;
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
                filter: Filter::default(),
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
                filter: Filter::default(),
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

    fn page_size(&self) -> usize {
        // Low enough to count with.
        if self.query.is_whole() { usize::MAX / 1000 } else { PAGE_SIZE }
    }

    fn fetch(&mut self, ctx: &egui::Context, client: &Arc<Client>, page: usize) {
        let (c, q, size) = (client.clone(), self.query.clone(), self.page_size());
        self.pages
            .entry(page)
            .or_default()
            .look_up(ctx, move || c.library_page(&q, page * size, size));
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
        // In a narrow window, they get a line of their own.
        let below = ui.available_width() < 1240.0;
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            ui.heading(&self.title);
            if let Some(n) = self.total {
                ui.label(egui::RichText::new(n.to_string()).font(font(16.0, Weight::Medium)).color(theme::MUTED));
            }
            // With an id of their own, they are still the same without the number before them.
            let right = egui::UiBuilder::new().id_salt("filters");
            let right = right.layout(egui::Layout::right_to_left(egui::Align::Center));
            ui.scope_builder(right, |ui| {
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
                if self.query.can_filter() && !below {
                    filters(ui, &mut self.query.filter, true);
                }
                if self.query.parent.is_some() {
                    ui.toggle_value(&mut self.query.favorites, icon_text(icon::HEART, "Favorites", 14.0, Weight::Medium));
                    ui.toggle_value(&mut self.query.unplayed, icon_text(icon::EYE_SLASH, "Unwatched", 14.0, Weight::Medium));
                }
            });
        });
        if self.query.can_filter() && below {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                ui.set_max_height(40.0);
                ui.add_space(PAGE_MARGIN);
                filters(ui, &mut self.query.filter, true);
            });
        }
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
        let size = self.page_size();

        ui.spacing_mut().item_spacing.y = 16.0;
        ScrollArea::vertical().id_salt(("grid", self.generation)).auto_shrink(false).show_rows(
            ui,
            row_h,
            count.div_ceil(columns),
            |ui, rows| {
                let screen = rows.len();
                let ahead = rows.start.saturating_sub(screen)..rows.end + screen;
                wanted = (ahead.start * columns).min(count) / size..(ahead.end * columns).min(count).div_ceil(size);
                let item = |index: usize| self.pages.get(&(index / size))?.value.as_ref()?.items.get(index % size);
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
