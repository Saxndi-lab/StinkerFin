//! The page of an actor, director or other person: who they are, and everything they
//! are in from the library.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{ScrollArea, Sense, Ui, vec2};
use egui_phosphor::regular as icon;

use super::Cx;
use super::theme::{self, Weight, font};
use super::widgets::{CardShape, PAGE_MARGIN, card_grid, cover_image, error_notice};
use crate::api::{Client, Item};
use crate::tasks::Load;
use crate::web::{self, Bio};

const BIO_LINES: usize = 7;

pub struct Person {
    item: Item,
    full: Load<Item>,
    /// Only asked for when the server has no biography.
    wikipedia: Load<Option<Bio>>,
    titles: Load<Vec<Item>>,
    show_all: bool,
}

impl Person {
    pub fn new(ctx: &egui::Context, client: &Arc<Client>, item: Item) -> Self {
        let mut page = Self {
            item,
            full: Load::default(),
            wikipedia: Load::default(),
            titles: Load::default(),
            show_all: false,
        };
        page.refresh(ctx, client);
        page
    }

    pub fn refresh(&mut self, ctx: &egui::Context, client: &Arc<Client>) {
        let (c, id) = (client.clone(), self.item.id.clone());
        self.full.look_up(ctx, move || c.item(&id));
        let (c, id) = (client.clone(), self.item.id.clone());
        self.titles.look_up(ctx, move || c.titles_with(&id));
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        if self.full.poll() {
            if let Some(full) = &self.full.value {
                self.item = full.clone();
            }
            if self.server_bio().is_none() && self.wikipedia.is_idle() {
                let name = self.item.name.clone();
                self.wikipedia.reload(ui.ctx(), move || web::wikipedia_bio(&name));
            }
        }
        self.wikipedia.poll();
        self.titles.poll();
        if let (None, Some(e)) = (&self.titles.value, self.titles.error.clone()) {
            if error_notice(ui, &e) {
                self.refresh(ui.ctx(), cx.client);
            }
            return;
        }
        let page = ScrollArea::vertical().id_salt("person").auto_shrink(false).show(ui, |ui| {
            ui.add_space(74.0);
            self.header(ui, cx);
            self.library(ui, cx);
            ui.add_space(36.0);
        });
        cx.scrolled = page.state.clamped_offset().y;
    }

    fn server_bio(&self) -> Option<&str> {
        self.item.overview.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }

    fn header(&mut self, ui: &mut Ui, cx: &mut Cx) {
        ui.horizontal_top(|ui| {
            ui.add_space(PAGE_MARGIN);
            let (photo, _) = ui.allocate_exact_size(vec2(180.0, 270.0), Sense::hover());
            cover_image(ui, cx, photo, self.item.poster().as_ref(), 12, icon::USER);
            ui.add_space(18.0);
            ui.vertical(|ui| {
                ui.set_max_width((ui.available_width() - PAGE_MARGIN).min(820.0));
                ui.label(egui::RichText::new(&self.item.name).font(font(34.0, Weight::Bold)));
                let life = life(&self.item);
                if !life.is_empty() {
                    ui.label(egui::RichText::new(life).font(font(14.0, Weight::Medium)).color(theme::MUTED));
                }
                ui.add_space(6.0);
                self.bio(ui);
            });
        });
        ui.add_space(16.0);
    }

    fn bio(&mut self, ui: &mut Ui) {
        let article = self.wikipedia.value.as_ref().and_then(|b| b.as_ref());
        let Some(text) = self.server_bio().or(article.map(|b| b.text.as_str())) else {
            if self.full.is_loading() || self.wikipedia.is_loading() {
                ui.spinner();
            } else {
                let failed = self.wikipedia.error.is_some();
                let text = if failed { "Couldn't reach Wikipedia for a biography." } else { "No biography was found." };
                ui.label(egui::RichText::new(text).color(theme::MUTED));
            }
            return;
        };
        let format = TextFormat { line_height: Some(22.0), ..TextFormat::simple(font(14.5, Weight::Regular), theme::TEXT) };
        let mut job = LayoutJob::single_section(text.to_owned(), format);
        job.wrap = TextWrapping {
            max_width: ui.available_width(),
            max_rows: if self.show_all { usize::MAX } else { BIO_LINES },
            ..Default::default()
        };
        let galley = ui.painter().layout_job(job);
        let cut = galley.elided;
        let source = article.filter(|_| self.server_bio().is_none()).map(|a| a.url.clone());
        ui.label(galley);
        ui.horizontal(|ui| {
            let more = if self.show_all { "Show less" } else { "Read more" };
            if (cut || self.show_all) && ui.link(more).clicked() {
                self.show_all = !self.show_all;
            }
            if let Some(url) = source {
                ui.hyperlink_to("From Wikipedia", url);
            }
        });
    }

    fn library(&self, ui: &mut Ui, cx: &mut Cx) {
        let Some(titles) = &self.titles.value else {
            ui.horizontal(|ui| {
                ui.add_space(PAGE_MARGIN);
                ui.spinner();
            });
            return;
        };
        let of = |kinds: &[&str]| -> Vec<Item> {
            titles.iter().filter(|i| kinds.contains(&i.kind.as_str())).cloned().collect()
        };
        let shows = of(&["Series"]);
        let mut episodes = of(&["Episode"]);
        // Guest roles only: the regulars' episodes are behind the show itself.
        episodes.retain(|e| !shows.iter().any(|s| Some(&s.id) == e.series_id.as_ref()));
        card_grid(ui, cx, "Movies in your library", &of(&["Movie"]), CardShape::Poster);
        card_grid(ui, cx, "Shows in your library", &shows, CardShape::Poster);
        card_grid(ui, cx, "Episodes in your library", &episodes, CardShape::Landscape);
        card_grid(ui, cx, "Videos in your library", &of(&["Video", "MusicVideo"]), CardShape::Landscape);
        if titles.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(PAGE_MARGIN);
                ui.label(egui::RichText::new("Nothing else in your library.").color(theme::MUTED));
            });
        }
    }
}

/// Such as "Born July 9, 1956 in Concord, California".
fn life(person: &Item) -> String {
    let mut out = vec![];
    let place = person.production_locations.first().filter(|p| !p.is_empty());
    let born = person.premiere_date.as_deref().and_then(long_date);
    match (born, place) {
        (Some(d), Some(p)) => out.push(format!("Born {d} in {p}")),
        (Some(d), None) => out.push(format!("Born {d}")),
        (None, Some(p)) => out.push(format!("Born in {p}")),
        (None, None) => {}
    }
    out.extend(person.end_date.as_deref().and_then(long_date).map(|d| format!("Died {d}")));
    out.join("  ·  ")
}

/// "1956-07-09T00:00:00Z" as "July 9, 1956".
fn long_date(iso: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
        "December",
    ];
    let mut parts = iso.get(..10)?.split('-').map(|p| p.parse::<usize>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    Some(format!("{} {day}, {year}", MONTHS.get(month.checked_sub(1)?)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_places_read_naturally() {
        let mut p = Item { premiere_date: Some("1956-07-09T00:00:00.0000000Z".into()), ..Default::default() };
        assert_eq!(life(&p), "Born July 9, 1956");
        p.production_locations = vec!["Concord, California".into()];
        p.end_date = Some("2050-12-01T00:00:00Z".into());
        assert_eq!(life(&p), "Born July 9, 1956 in Concord, California  ·  Died December 1, 2050");
        assert_eq!(life(&Item::default()), "");
        assert_eq!(long_date("1956-13-09"), None);
    }
}
