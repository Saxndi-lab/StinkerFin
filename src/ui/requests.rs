//! Movies and shows to request through Seerr: discovery, search, and one title's page.

use std::collections::HashSet;
use std::sync::Arc;

use egui::{Align2, Color32, CursorIcon, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::browse::SearchBox;
use super::filters::filters;
use super::theme::{self, Weight, font, icon_font};
use super::widgets::{
    CardShape, Form, PAGE_MARGIN, Text, text_below, text_beside, width_beside, cover_image, error_notice, icon_text, notice, person_card, pill, primary_button, row, second_button, score_pills, segments,
    section_title, title_banner,
};
use super::layouts::{self, Entry};
use super::person::long_date;
use super::{Action, Cx, facts};
use crate::api::{ImageRef, Item};
use crate::couch;
use crate::filter::{Filter, Length};
use crate::seerr::{Availability, Kind, Quality, Seerr, Shelf, Shelved, Title};
use crate::tasks::Load;
use crate::web::{self, Scores};
use crate::{release, trailer};

const COLUMN_GAP: f32 = 18.0;

type List = Load<Vec<Title>>;

/// Says how far a download is, where that is known.
fn state_label(title: &Title, is4k: bool) -> Option<String> {
    match title.download_progress(is4k) {
        Some(done) => Some(format!("Downloading {:.0}%", (done * 100.0).floor())),
        None => title.availability_in(is4k).label().map(str::to_owned),
    }
}

fn availability_color(state: Availability) -> Color32 {
    match state {
        Availability::Available => Color32::from_rgb(52, 168, 104),
        Availability::Partial => Color32::from_rgb(44, 134, 160),
        Availability::Pending => Color32::from_rgb(176, 122, 24),
        Availability::Processing => theme::accent_deep(),
        Availability::Blocked | Availability::Missing => Color32::from_rgb(140, 60, 66),
    }
}

/// A clickable poster of something from Seerr, marked with whether it is there already.
pub fn title_card(ui: &mut Ui, cx: &mut Cx, title: &Title, form: Form) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(form.size(), Sense::click());
    couch::start_here_otherwise(&response);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, title.name()));
    let art = form.art(rect);
    if let Text::Beside(_) = form.text {
        let lit = response.hovered() || response.has_focus();
        let (full, extra) = facts::of_title(ui, cx, title);
        let [mut before, after] = facts_and_genres(full.as_ref().unwrap_or(title), None);
        // The picture is too small for it.
        before.splice(0..0, state_label(title, false));
        let facts = facts::line(ui, &before, &extra, &after, width_beside(rect, art));
        text_beside(ui, rect, art, lit, title.name(), facts, title.overview.as_deref());
    }
    let glyph = if title.media_type == Kind::Tv { icon::TELEVISION } else { icon::FILM_SLATE };
    cover_image(ui, cx, art, title_picture(title, form.shape).as_ref(), 10, glyph);
    if response.hovered() || response.has_focus() {
        let stroke = egui::Stroke::new(2.0, theme::accent());
        ui.painter().rect_stroke(art, 10, stroke, egui::StrokeKind::Inside);
    }
    let state = title.availability();
    if let Some(label) = state_label(title, false).filter(|_| !matches!(form.text, Text::Beside(_))) {
        let galley = ui.painter().layout_no_wrap(label, font(11.0, Weight::SemiBold), Color32::WHITE);
        let tag = Rect::from_min_size(art.min + vec2(8.0, 8.0), galley.size() + vec2(14.0, 8.0));
        ui.painter().rect_filled(tag, 6.0, availability_color(state));
        ui.painter().galley(tag.min + vec2(7.0, 4.0), galley, Color32::WHITE);
    }
    if form.text == Text::Below {
        text_below(ui, art, title.name(), &kind_and_year(title));
    }
    let rests = if couch::without_mouse(ui.ctx()) { response.has_focus() } else { response.hovered() && ui.rect_contains_pointer(art) };
    if rests && cx.settings.look.glances {
        cx.glance.rest_on(ui.ctx(), title, art);
    }
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if response.clicked() && form.opens {
        cx.actions.push(Action::OpenTitle(Box::new(title.clone())));
    }
    response
}

pub fn title_picture(title: &Title, shape: CardShape) -> Option<ImageRef> {
    if shape == CardShape::Landscape { title.backdrop().or_else(|| title.poster()) } else { title.poster() }
}

pub fn kind_and_year(title: &Title) -> String {
    let kind = if title.media_type == Kind::Tv { "Show" } else { "Movie" };
    title.year().map_or(kind.into(), |y| format!("{kind}  ·  {y}"))
}

/// Its kind, year, length and genres.
pub fn title_facts(title: &Title, scores: Option<&Scores>) -> String {
    facts_and_genres(title, scores).concat().join("  ·  ")
}

fn facts_and_genres(title: &Title, scores: Option<&Scores>) -> [Vec<String>; 2] {
    let mut facts = vec![kind_and_year(title)];
    facts.extend(title.runtime.filter(|m| *m > 0).map(|m| format!("{m} min")));
    // From The Movie Database, so not next to another score out of 10.
    let imdb = scores.and_then(|s| s.imdb);
    facts.extend(title.vote_average.filter(|v| *v > 0.0 && imdb.is_none()).map(|v| format!("★ {v:.1}")));
    [facts, title.genres.iter().take(3).map(|g| g.name.clone()).collect()]
}

/// Needs the title's details, for its number at IMDb. Runs on a worker.
pub fn title_scores(seerr: &Seerr, title: &Title, omdb_key: &str) -> Scores {
    let mut found = seerr.scores(title.media_type, title.id).unwrap_or_default();
    web::complete_scores(&mut found, title.imdb_id(), omdb_key);
    found
}

/// Always takes up a line, so that what is below doesn't move when the scores arrive.
pub fn score_line(ui: &mut Ui, title: &Title, scores: Option<&Scores>, failed: bool) {
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        let note = match scores {
            Some(s) if *s != Scores::default() => return score_pills(ui, s, title.imdb_id()),
            Some(_) => "No IMDb or Rotten Tomatoes score found",
            None if failed => "",
            None => "Looking up scores…",
        };
        ui.label(egui::RichText::new(note).font(font(13.0, Weight::Regular)).color(theme::MUTED));
    });
}

pub fn title_row(ui: &mut Ui, cx: &mut Cx, heading: &str, titles: &[Title]) {
    layouts::section(ui, cx, heading, false, CardShape::Poster, &entries(titles));
}

fn entries(titles: &[Title]) -> Vec<Entry<'_>> {
    titles.iter().map(Entry::Title).collect()
}

/// The start of a shelf, whose heading opens all of it.
fn shelf_row(ui: &mut Ui, cx: &mut Cx, shelf: Shelf, filter: Filter, titles: &[Title]) {
    if layouts::section(ui, cx, shelf.name(), true, CardShape::Poster, &entries(titles)) {
        cx.actions.push(Action::OpenShelf(shelf, filter));
    }
}

/// Posters on as many lines as they need.
fn title_grid(ui: &mut Ui, cx: &mut Cx, titles: &[Title]) {
    let width = CardShape::Poster.row_width(cx.settings.look.card_size);
    let room = ui.available_width() - 2.0 * PAGE_MARGIN;
    let columns = ((room + COLUMN_GAP) / (width + COLUMN_GAP)).floor().max(1.0) as usize;
    for line in titles.chunks(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(PAGE_MARGIN);
            for t in line {
                ui.push_id((t.id, t.media_type == Kind::Tv), |ui| title_card(ui, cx, t, Form::new(CardShape::Poster, width)));
                ui.add_space(COLUMN_GAP);
            }
        });
    }
}

/// Says why there is no connection to Seerr.
pub fn no_seerr(ui: &mut Ui, cx: &mut Cx) {
    match &cx.seerr.error {
        Some(e) => {
            if error_notice(ui, &format!("{e}. The address is in Settings > Seerr.")) {
                cx.actions.push(Action::ConnectSeerr);
            }
        }
        None if cx.seerr.is_loading() => notice(ui, icon::PLUGS, "Connecting to Seerr…", ""),
        None => notice(ui, icon::PLUGS, "Seerr isn't connected", "Press Connect in Settings > Seerr."),
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Discover,
    Mine,
}

#[derive(Default)]
pub struct Requests {
    tab: Tab,
    search: SearchBox,
    results: List,
    mine: List,
    /// In the order of `Shelf::ALL`.
    shelves: [List; Shelf::ALL.len()],
    filter: Filter,
}

/// Enough of a shelf for a row.
fn first_of(seerr: &Seerr, shelf: Shelf, filter: Filter) -> Result<Vec<Title>, String> {
    if filter.length != Length::Any && !shelf.knows_length() {
        return Ok(vec![]);
    }
    let mut titles: Vec<Title> = vec![];
    // Only few may pass where the filter comes after.
    for page in 1..=5 {
        let found = seerr.shelf(shelf, filter, page)?;
        titles.extend(found.titles.into_iter().filter(|t| !titles.iter().any(|o| (o.id, o.media_type) == (t.id, t.media_type))).collect::<Vec<_>>());
        if titles.len() >= 10 || !found.more {
            break;
        }
    }
    Ok(titles)
}

impl Requests {
    /// Fetches everything again the next time the page is drawn, for new requests.
    pub fn reload(&mut self) {
        let search = std::mem::take(&mut self.search);
        *self = Self { tab: self.tab, filter: self.filter, search, ..Default::default() };
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(seerr) = cx.seerr.value.clone() else { return no_seerr(ui, cx) };
        for load in [&mut self.results, &mut self.mine].into_iter().chain(&mut self.shelves) {
            load.poll();
        }
        let ctx = ui.ctx().clone();
        if self.search.ui(ui, "Find a movie or show to request") {
            self.results = Load::default();
        }
        let term = self.search.term().to_owned();
        if !term.is_empty() {
            if self.results.is_idle() {
                let (s, term) = (seerr.clone(), term.clone());
                self.results.reload(&ctx, move || s.search(&term));
            }
            ScrollArea::vertical().auto_shrink(false).id_salt("found").show(ui, |ui| {
                ui.add_space(14.0);
                self.results(ui, cx);
            });
            return;
        }

        ui.add_space(4.0);
        let before = self.filter;
        // In a narrow window the filters get a line of their own.
        let below = ui.available_width() < 720.0;
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            segments(ui, &mut self.tab, &[(Tab::Discover, "Discover"), (Tab::Mine, "Your requests")], 34.0);
            if self.tab == Tab::Discover && !below {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(PAGE_MARGIN);
                    filters(ui, &mut self.filter, true);
                });
            }
        });
        if self.tab == Tab::Discover && below {
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 36.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(PAGE_MARGIN);
                filters(ui, &mut self.filter, true);
            });
        }
        if self.filter != before {
            self.shelves = Default::default();
        }
        let main = match self.tab {
            Tab::Mine => {
                if self.mine.is_idle() {
                    let s = seerr.clone();
                    self.mine.reload(&ctx, move || s.my_requests());
                }
                &self.mine
            }
            Tab::Discover => {
                for (shelf, load) in Shelf::ALL.into_iter().zip(&mut self.shelves) {
                    if load.is_idle() {
                        let (s, filter) = (seerr.clone(), self.filter);
                        load.reload(&ctx, move || first_of(&s, shelf, filter));
                    }
                }
                // Not the first, which can be left out.
                &self.shelves[1]
            }
        };
        if let (None, Some(e)) = (&main.value, main.error.clone()) {
            if error_notice(ui, &e) {
                self.reload();
            }
            return;
        }
        if let (Tab::Mine, Some(titles)) = (self.tab, self.mine.value.as_ref().filter(|t| !t.is_empty())) {
            ui.add_space(14.0);
            let style = cx.settings.look.lists_as;
            layouts::show(ui, cx, style, "mine", CardShape::Poster, titles.len(), &|n| titles.get(n).map(Entry::Title));
            return;
        }
        ScrollArea::vertical().auto_shrink(false).id_salt(("tab", self.tab as u8)).show(ui, |ui| {
            if main.is_loading() && main.value.is_none() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| ui.spinner());
            }
            match self.tab {
                // The requests have a layout of their own, above.
                Tab::Mine => {
                    if self.mine.value.is_some() {
                        let hint = "Search above, or look under Discover for something to request.";
                        notice(ui, icon::PLUS_CIRCLE, "No requests yet", hint);
                    }
                }
                Tab::Discover => {
                    for (shelf, load) in Shelf::ALL.into_iter().zip(&self.shelves) {
                        shelf_row(ui, cx, shelf, self.filter, load.value.as_deref().unwrap_or(&[]));
                    }
                    if self.shelves.iter().all(|l| l.value.as_ref().is_some_and(|t| t.is_empty())) {
                        notice(ui, icon::FUNNEL, "Nothing here", "No titles match these filters.");
                    }
                }
            }
            ui.add_space(32.0);
        });
    }

    fn results(&mut self, ui: &mut Ui, cx: &mut Cx) {
        if let (None, Some(e)) = (&self.results.value, self.results.error.clone()) {
            if error_notice(ui, &e) {
                self.results = Load::default();
            }
            return;
        }
        let Some(found) = &self.results.value else {
            ui.vertical_centered(|ui| ui.spinner());
            return;
        };
        if found.is_empty() {
            notice(ui, icon::MAGNIFYING_GLASS, "No matches", "Try a different spelling or a shorter word.");
        }
        title_grid(ui, cx, found);
        ui.add_space(32.0);
    }
}

/// All of a shelf in a grid, which gets longer as the user scrolls.
pub struct ShelfPage {
    shelf: Shelf,
    filter: Filter,
    titles: Vec<Title>,
    /// How many pages of it are in `titles`.
    pages: u32,
    more: bool,
    /// What is on its way, and whether it replaces what is there.
    load: Load<Shelved>,
    replace: bool,
    stale: bool,
}

impl ShelfPage {
    pub fn new(shelf: Shelf, filter: Filter) -> Self {
        Self { shelf, filter, titles: vec![], pages: 0, more: true, load: Load::default(), replace: false, stale: false }
    }

    /// Fetches everything again the next time the page is drawn, for new requests. The old
    /// titles stay until then, to keep the user's place.
    pub fn reload(&mut self) {
        self.stale = true;
    }

    fn take_in(&mut self) {
        let Some(found) = self.load.value.take() else { return };
        self.more = found.more;
        if std::mem::take(&mut self.replace) {
            self.titles.clear();
        } else {
            self.pages += 1;
        }
        // A title can move on to the next page while the user reads this one.
        let mut known: HashSet<_> = self.titles.iter().map(|t| (t.id, t.media_type)).collect();
        self.titles.extend(found.titles.into_iter().filter(|t| known.insert((t.id, t.media_type))));
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.set_min_height(40.0);
            // Next to the button that goes back.
            ui.add_space(80.0);
            ui.label(egui::RichText::new(self.shelf.name()).font(font(24.0, Weight::Bold)));
            let mut filter = self.filter;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(PAGE_MARGIN);
                filters(ui, &mut filter, self.shelf.knows_length());
            });
            if filter != self.filter {
                *self = Self::new(self.shelf, filter);
            }
        });
        let Some(seerr) = cx.seerr.value.clone() else { return no_seerr(ui, cx) };
        if self.load.poll() {
            self.take_in();
        }
        let (shelf, filter) = (self.shelf, self.filter);
        if self.stale && !self.load.is_loading() {
            self.stale = false;
            self.replace = true;
            let (s, pages) = (seerr.clone(), self.pages.max(1));
            self.pages = pages;
            self.load.reload(ui.ctx(), move || {
                let mut all = s.shelf(shelf, filter, 1)?;
                for page in 2..=pages {
                    let next = s.shelf(shelf, filter, page)?;
                    all.titles.extend(next.titles);
                    all.more = next.more;
                }
                Ok(all)
            });
        }
        ui.add_space(14.0);
        let failed = self.load.error.clone().filter(|_| !self.load.is_loading());
        let mut again = false;
        if self.titles.is_empty() {
            match failed {
                Some(e) => again = error_notice(ui, &e),
                None if self.more => {
                    ui.vertical_centered(|ui| ui.spinner());
                    // Where little passes the filter, the first pages can be empty.
                    self.fetch_next(ui.ctx(), &seerr);
                }
                None => notice(ui, icon::FUNNEL, "Nothing here", "No titles match these filters."),
            }
        } else {
            if failed.is_some() {
                ui.horizontal(|ui| {
                    ui.add_space(PAGE_MARGIN);
                    ui.label(egui::RichText::new("Couldn't load more titles.").color(theme::WARN));
                    again = ui.button("Try again").clicked();
                });
            }
            let (titles, style) = (&self.titles, cx.settings.look.lists_as);
            let wanted = layouts::show(ui, cx, style, ("shelf", self.filter), CardShape::Poster, titles.len(), &|n| titles.get(n).map(Entry::Title));
            if wanted.end >= self.titles.len() && failed.is_none() {
                self.fetch_next(ui.ctx(), &seerr);
            }
        }
        if again {
            self.load = Load::default();
            self.stale = std::mem::take(&mut self.replace);
        }
    }

    fn fetch_next(&mut self, ctx: &egui::Context, seerr: &Arc<Seerr>) {
        if self.more && !self.load.is_loading() {
            let (s, shelf, filter, page) = (seerr.clone(), self.shelf, self.filter, self.pages + 1);
            self.load.reload(ctx, move || s.shelf(shelf, filter, page));
        }
    }
}

/// The page of a title that may not be in the library.
pub struct TitlePage {
    title: Title,
    full: Load<Title>,
    sending: Load<()>,
    scores: Load<Scores>,
    qualities: Load<Vec<Quality>>,
    /// Until the user picks one, the first in the list, which is what Seerr would choose.
    quality: Option<Quality>,
    /// The ticked seasons. All that can be requested, until the user changes it.
    seasons: Option<Vec<i64>>,
}

impl TitlePage {
    pub fn new(title: Title) -> Self {
        Self {
            title,
            full: Load::default(),
            sending: Load::default(),
            scores: Load::default(),
            qualities: Load::default(),
            quality: None,
            seasons: None,
        }
    }

    fn load(&mut self, ctx: &egui::Context, seerr: &Arc<Seerr>) {
        let (s, kind, id) = (seerr.clone(), self.title.media_type, self.title.id);
        self.full.reload(ctx, move || s.details(kind, id));
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let Some(seerr) = cx.seerr.value.clone() else { return };
        if self.full.is_idle() {
            self.load(ui.ctx(), &seerr);
            let (s, kind) = (seerr.clone(), self.title.media_type);
            self.qualities.reload(ui.ctx(), move || s.qualities(kind));
        }
        self.qualities.poll();
        if self.full.poll()
            && let Some(full) = &self.full.value
        {
            self.title = full.clone();
            if self.scores.is_idle() {
                let (s, title, key) = (seerr.clone(), full.clone(), cx.settings.omdb_key.clone());
                self.scores.reload(ui.ctx(), move || Ok(title_scores(&s, &title, &key)));
            }
        }
        self.scores.poll();
        if self.sending.poll() && self.sending.value.is_some() {
            // Nothing is ticked now, so that a second click doesn't request the rest.
            self.seasons = Some(vec![]);
            self.load(ui.ctx(), &seerr);
            cx.actions.push(Action::Requested);
        }
        ScrollArea::vertical().id_salt("title").auto_shrink(false).show(ui, |ui| {
            let width = ui.available_width();
            let down = title_banner(ui, cx, self.title.backdrop().as_ref(), 330.0);
            ui.add_space(down);
            ui.horizontal_top(|ui| {
                ui.add_space(PAGE_MARGIN);
                if width > 760.0 {
                    let (poster, _) = ui.allocate_exact_size(vec2(220.0, 330.0), Sense::hover());
                    cover_image(ui, cx, poster, self.title.poster().as_ref(), 12, icon::FILM_SLATE);
                    ui.add_space(18.0);
                }
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - PAGE_MARGIN).min(820.0));
                    self.facts(ui, cx, &seerr);
                });
            });
            self.people(ui, cx);
            self.release(ui);
            ui.add_space(36.0);
        });
    }

    fn people(&self, ui: &mut Ui, cx: &mut Cx) {
        let people = self.title.more.people();
        if people.is_empty() {
            return;
        }
        ui.add_space(24.0);
        row(ui, "Cast and crew", |ui| {
            for person in people {
                person_card(ui, cx, person.face().as_ref(), &person.name, person.role(), Sense::hover());
            }
        });
    }

    /// Where it came out, once the details are here.
    fn release(&self, ui: &mut Ui) {
        if self.full.value.is_none() {
            return;
        }
        let more = &self.title.more;
        let unknown = || "Not known".to_owned();
        let country = more.release_country().map(|(country, day)| match day.and_then(long_date) {
            Some(day) => format!("{country}  ·  {day}"),
            None => country,
        });
        let mut facts = vec![
            ("Platform", more.platform().unwrap_or_else(unknown)),
            ("Release country", country.unwrap_or_else(unknown)),
        ];
        facts.extend(more.made_in().map(|c| ("Made in", c)));
        let region = release::region();
        let streams = more.streams_on(&region);
        let from_just_watch = streams.is_some();
        facts.extend(streams.map(|s| ("Streaming now", format!("{s}  ·  {}", release::country_name(&region)))));
        ui.add_space(24.0);
        egui::Frame::new().inner_margin(egui::Margin::symmetric(PAGE_MARGIN as i8, 0)).show(ui, |ui| {
            section_title(ui, "Release");
            ui.add_space(4.0);
            egui::Grid::new("release").num_columns(2).spacing(vec2(28.0, 10.0)).show(ui, |ui| {
                for (name, value) in facts {
                    ui.label(egui::RichText::new(name).font(font(14.0, Weight::Regular)).color(theme::MUTED));
                    ui.add(egui::Label::new(egui::RichText::new(value).font(font(14.0, Weight::Medium))).wrap());
                    ui.end_row();
                }
            });
            if from_just_watch {
                ui.add_space(4.0);
                ui.label(egui::RichText::new("Streaming services by JustWatch.").small().color(theme::MUTED));
            }
        });
    }

    fn facts(&mut self, ui: &mut Ui, cx: &mut Cx, seerr: &Arc<Seerr>) {
        let title = self.title.clone();
        ui.label(egui::RichText::new(title.name()).font(font(34.0, Weight::Bold)));
        let facts = title_facts(&title, self.scores.value.as_ref());
        ui.label(egui::RichText::new(facts).font(font(14.0, Weight::Medium)).color(theme::MUTED));
        score_line(ui, &title, self.scores.value.as_ref(), self.full.error.is_some());
        ui.add_space(4.0);

        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            self.request_button(ui, seerr);
            self.quality_picker(ui);
            if let Some(id) = title.library_id()
                && ui.add(egui::Button::new("Open in library").corner_radius(10).min_size(vec2(0.0, 44.0))).clicked()
            {
                let kind = if title.media_type == Kind::Tv { "Series" } else { "Movie" };
                let (id, name) = (id.to_owned(), title.name().to_owned());
                cx.actions.push(Action::Open(Item { id, name, kind: kind.into(), ..Default::default() }));
            }
            if self.full.value.is_some() && second_button(ui, icon::FILM_STRIP, "Trailer").clicked() {
                let page = title.more.trailer().unwrap_or_else(|| trailer::search(title.name(), title.year()));
                ui.ctx().open_url(egui::OpenUrl::new_tab(page));
            }
        });
        for error in [&self.full.error, &self.sending.error].into_iter().flatten() {
            ui.colored_label(theme::DANGER, error);
        }
        if let Some(error) = &self.qualities.error {
            ui.colored_label(theme::MUTED, format!("Couldn't load the qualities to choose from. {error}."));
        }
        if let Some(text) = title.overview.as_ref().filter(|t| !t.is_empty()) {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(text).font(font(14.5, Weight::Regular)).line_height(Some(22.0)));
        }
        if title.media_type == Kind::Tv && !title.seasons.is_empty() {
            ui.add_space(12.0);
            section_title(ui, "Seasons");
            self.season_list(ui);
        }
    }

    /// What to request in. An empty one, without a profile, when the choices aren't known.
    fn quality(&self) -> Quality {
        let first = || self.qualities.value.as_ref().and_then(|q| q.first()).cloned();
        self.quality.clone().or_else(first).unwrap_or_default()
    }

    fn is4k(&self) -> bool {
        self.quality.as_ref().is_some_and(|q| q.is4k)
    }

    /// To the right of the button, so that the button stays put when this appears.
    fn quality_picker(&mut self, ui: &mut Ui) {
        let choices = self.qualities.value.as_deref().unwrap_or(&[]);
        let open: Vec<&Quality> = choices.iter().filter(|q| self.title.is_open(q.is4k)).collect();
        if open.is_empty() || choices.len() < 2 || self.full.value.is_none() {
            return;
        }
        let current = self.quality();
        // When this quality is there already, but 4K isn't, or the other way around.
        let shown = if self.title.is_open(current.is4k) { &current.label } else { "Other qualities" };
        let mut picked = None;
        let text = icon_text(icon::SLIDERS_HORIZONTAL, shown, 14.0, Weight::Medium);
        let list = egui::ComboBox::from_id_salt("quality").selected_text(text).width(230.0).height(440.0).truncate();
        let response = list.show_ui(ui, |ui| {
            ui.set_min_width(260.0);
            for q in open {
                if ui.selectable_label(*q == current, &q.label).clicked() {
                    picked = Some(q.clone());
                }
            }
        });
        response.response.on_hover_text("Quality");
        if let Some(q) = picked {
            if q.is4k != current.is4k {
                self.seasons = None;
            }
            self.quality = Some(q);
        }
    }

    /// The seasons that will be requested. Specials only if ticked, as on Seerr itself.
    fn chosen(&self) -> Vec<i64> {
        let open = self.title.open_seasons(self.is4k());
        match &self.seasons {
            Some(picked) => open.into_iter().filter(|n| picked.contains(n)).collect(),
            None => open.into_iter().filter(|n| *n != 0).collect(),
        }
    }

    fn request_button(&mut self, ui: &mut Ui, seerr: &Arc<Seerr>) {
        // Lists don't say which seasons are missing.
        if self.full.is_loading() || self.sending.is_loading() {
            ui.add(egui::Spinner::new().size(28.0));
            return;
        }
        let show = self.title.media_type == Kind::Tv;
        let quality = self.quality();
        let chosen = if show { self.chosen() } else { vec![] };
        if !self.title.is_open(quality.is4k) {
            let label = match self.title.availability() {
                Availability::Blocked => Availability::Blocked.label().map(str::to_owned),
                _ => state_label(&self.title, quality.is4k),
            };
            pill(ui, label.as_deref().unwrap_or("Not released yet"));
            return;
        }
        let label = match chosen.len() {
            _ if !show && quality.is4k => "Request in 4K".to_owned(),
            _ if !show => "Request".to_owned(),
            0 => "Choose a season".to_owned(),
            1 => "Request 1 season".to_owned(),
            n => format!("Request {n} seasons"),
        };
        let ready = !show || !chosen.is_empty();
        let clicked = ui.add_enabled_ui(ready, |ui| primary_button(ui, icon::PLUS, &label).clicked()).inner;
        if clicked {
            let (s, kind, id) = (seerr.clone(), self.title.media_type, self.title.id);
            self.sending = Load::start(ui.ctx(), move || s.request(kind, id, &chosen, &quality));
        }
    }

    fn season_list(&mut self, ui: &mut Ui) {
        let mut chosen = self.chosen();
        let before = chosen.clone();
        for s in self.title.seasons.iter().filter(|s| s.episode_count > 0) {
            let state = self.title.season_availability(s.season_number, self.is4k());
            let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width().min(560.0), 44.0), Sense::click());
            let open = state == Availability::Missing;
            let on = chosen.contains(&s.season_number);
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, open, on, &s.name));
            let lit = open && (response.hovered() || response.has_focus());
            theme::card(ui, rect, 10.0, lit);
            let y = rect.center().y;
            let (glyph, color) = match (open, on) {
                (true, true) => (icon::CHECK_SQUARE, theme::accent()),
                (true, false) => (icon::SQUARE, theme::MUTED),
                (false, _) => (icon::CHECK, theme::MUTED),
            };
            let at = pos2(rect.min.x + 24.0, y);
            ui.painter().text(at, Align2::CENTER_CENTER, glyph, icon_font(20.0, open && on), color);
            let at = pos2(rect.min.x + 46.0, y);
            ui.painter().text(at, Align2::LEFT_CENTER, &s.name, font(14.0, Weight::Medium), theme::TEXT);
            let episodes = if s.episode_count == 1 { "1 episode".into() } else { format!("{} episodes", s.episode_count) };
            let detail = state.label().map_or(episodes, str::to_owned);
            let at = pos2(rect.max.x - 16.0, y);
            ui.painter().text(at, Align2::RIGHT_CENTER, detail, font(13.0, Weight::Regular), theme::MUTED);
            if open && response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                if on {
                    chosen.retain(|n| *n != s.season_number);
                } else {
                    chosen.push(s.season_number);
                }
            }
        }
        if chosen != before {
            self.seasons = Some(chosen);
        }
    }
}

