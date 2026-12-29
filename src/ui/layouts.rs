//! The ways to lay titles out: rows on a page, and whole lists that fill it.

use std::ops::Range;

use egui::emath::lerp;
use egui::{Align, Align2, CursorIcon, Event, Key, Rect, ScrollArea, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::requests::{title_card, title_facts, title_picture};
use super::theme::{self, Weight, font};
use super::widgets::{
    CardShape, Form, PAGE_MARGIN, Place, Text, fading_image, fetch_picture, gradient, icon_button, item_card, item_facts, row,
    row_with_more, section_title, title_link,
};
use super::Cx;
use crate::api::{ImageRef, Item};
use crate::config::{CardSize, ListStyle, RowStyle};
use crate::seerr::{Kind, Title};

/// A title from the library or from Seerr.
#[derive(Clone, Copy)]
pub enum Entry<'a> {
    Item(&'a Item, Place),
    Title(&'a Title),
}

impl Entry<'_> {
    fn id(&self) -> egui::Id {
        match self {
            Entry::Item(i, _) => egui::Id::unique(&i.id),
            Entry::Title(t) => egui::Id::unique((t.id, t.media_type == Kind::Tv)),
        }
    }

    fn card(&self, ui: &mut Ui, cx: &mut Cx, form: Form) -> egui::Response {
        match self {
            Entry::Item(i, place) => item_card(ui, cx, i, *place, form),
            Entry::Title(t) => title_card(ui, cx, t, form),
        }
    }

    /// Loads the picture ahead.
    fn fetch(&self, ui: &Ui, cx: &mut Cx, shape: CardShape, width: f32) {
        match self {
            Entry::Item(i, _) => fetch_picture(ui, cx, i, shape, width),
            Entry::Title(t) => {
                if let Some(image) = title_picture(t, shape) {
                    cx.images.get(ui.ctx(), cx.client, &image, width * ui.ctx().pixels_per_point());
                }
            }
        }
    }

    fn name(&self) -> &str {
        match self {
            Entry::Item(i, _) => i.card_title(),
            Entry::Title(t) => t.name(),
        }
    }

    fn facts(&self) -> String {
        match self {
            Entry::Item(i, _) => item_facts(i, false),
            Entry::Title(t) => title_facts(t, None),
        }
    }

    fn overview(&self) -> Option<&str> {
        match self {
            Entry::Item(i, _) => i.overview.as_deref(),
            Entry::Title(t) => t.overview.as_deref(),
        }
    }

    fn backdrop(&self) -> Option<ImageRef> {
        match self {
            Entry::Item(i, _) => i.backdrop(),
            Entry::Title(t) => t.backdrop(),
        }
    }
}

/// Covers of albums stay square.
fn widened(shape: CardShape) -> CardShape {
    if shape == CardShape::Poster { CardShape::Landscape } else { shape }
}

fn list_picture(shape: CardShape, size: CardSize) -> f32 {
    let share = if shape == CardShape::Landscape { 0.7 } else { 0.62 };
    (shape.row_width(size) * share).round()
}

/// How many cards go next to each other, and how wide they are to fill the line.
fn columns(room: f32, wide: f32, gap: f32, least: usize) -> (usize, f32) {
    let count = ((room + gap) / (wide + gap)).floor().max(least as f32) as usize;
    (count, (room - gap * (count - 1) as f32) / count as f32)
}

const LIST_GAP: f32 = 24.0;

/// The same for a list, which has as many as the user `asked` for while there is room to read.
fn side_by_side(room: f32, wide: f32, asked: usize) -> (usize, f32) {
    if asked == 0 {
        return columns(room, wide, LIST_GAP, 1);
    }
    let count = asked.min(columns(room, 270.0, LIST_GAP, 1).0);
    (count, (room - LIST_GAP * (count - 1) as f32) / count as f32)
}

// ------------------------------------------------------------- rows on a page

/// Titles under a heading, as the user likes the rows. With `has_page`, the heading leads
/// to a page with more, and the result is whether it was clicked.
pub fn section(ui: &mut Ui, cx: &mut Cx, heading: &str, has_page: bool, shape: CardShape, entries: &[Entry]) -> bool {
    if entries.is_empty() {
        return false;
    }
    let (style, size) = (cx.settings.look.rows_as, cx.settings.look.card_size);
    let shape = if style == RowStyle::WideLine { widened(shape) } else { shape };
    let room = ui.available_width() - 2.0 * PAGE_MARGIN;
    let (gap, count, form, lines) = match style {
        RowStyle::Line | RowStyle::WideLine => {
            let form = Form::new(shape, shape.row_width(size));
            let cards = |ui: &mut Ui| {
                for entry in entries {
                    ui.push_id(entry.id(), |ui| entry.card(ui, cx, form));
                }
            };
            if has_page {
                return row_with_more(ui, heading, cards);
            }
            row(ui, heading, cards);
            return false;
        }
        RowStyle::Grid => {
            let (count, width) = columns(room, shape.row_width(size), 18.0, 2);
            (18.0, count, Form::new(shape, width), 2)
        }
        RowStyle::List => {
            let (count, width) = side_by_side(room, 620.0, cx.settings.look.rows_columns);
            let form = Form { text: Text::Beside(width), ..Form::new(shape, list_picture(shape, size)) };
            (LIST_GAP, count, form, cx.settings.look.rows_lines.clamp(1, 20))
        }
    };

    let id = ui.scope_id().with(("all of", heading));
    let mut all = ui.data(|d| d.get_temp(id).unwrap_or(false));
    let few = count * lines;
    let mut more = false;
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.add_space(PAGE_MARGIN);
        if has_page {
            more = title_link(ui, heading);
        } else {
            section_title(ui, heading);
        }
        if entries.len() > few && !has_page {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(PAGE_MARGIN);
                let label = if all { "Show less".to_owned() } else { format!("Show all {}", entries.len()) };
                if ui.add(egui::Button::new(label).corner_radius(15)).clicked() {
                    all = !all;
                    ui.data_mut(|d| d.insert_temp(id, all));
                }
            });
        }
    });
    ui.add_space(4.0);
    let shown = if all { entries.len() } else { few.min(entries.len()) };
    for line in entries[..shown].chunks(count) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(PAGE_MARGIN);
            for entry in line {
                ui.push_id(entry.id(), |ui| entry.card(ui, cx, form));
                ui.add_space(gap);
            }
        });
    }
    more
}

// ----------------------------------------------------------------- whole lists

/// Fills the rest of the page with a list of `count` titles, of which `entry` returns the
/// ones that are there already. Only what is on screen is laid out, so size doesn't matter:
/// a library of 50,000 titles scrolls like one of 50. Returns which ones should be there,
/// with some more than can be seen.
pub fn show<'a>(
    ui: &mut Ui,
    cx: &mut Cx,
    style: ListStyle,
    salt: impl egui::AsIdSalt,
    shape: CardShape,
    count: usize,
    entry: &dyn Fn(usize) -> Option<Entry<'a>>,
) -> Range<usize> {
    let size = cx.settings.look.card_size;
    let room = ui.available_width() - 2.0 * PAGE_MARGIN;
    let (gap, columns, form) = match style {
        ListStyle::Carousel => return carousel(ui, cx, salt, shape, count, entry),
        ListStyle::Grid | ListStyle::Wide => {
            let shape = if style == ListStyle::Wide { widened(shape) } else { shape };
            let (columns, width) = columns(room, shape.row_width(size), 20.0, 2);
            (20.0, columns, Form::new(shape, width))
        }
        ListStyle::Wall => {
            let (columns, width) = columns(room, shape.row_width(size), 8.0, 2);
            (8.0, columns, Form { text: Text::Nowhere, ..Form::new(shape, width) })
        }
        ListStyle::List => {
            let (columns, width) = side_by_side(room, 900.0, cx.settings.look.lists_columns);
            let form = Form { text: Text::Beside(width), ..Form::new(shape, list_picture(shape, size)) };
            (LIST_GAP, columns, form)
        }
    };
    let card = form.size();
    let mut wanted = 0..0;
    ui.spacing_mut().item_spacing.y = if style == ListStyle::Wall { gap } else { 16.0 };
    let area = ScrollArea::vertical().id_salt(("titles", salt, style as u8)).auto_shrink(false);
    area.show_rows(ui, card.y, count.div_ceil(columns), |ui, rows| {
        let screen = rows.len();
        wanted = rows.start.saturating_sub(screen) * columns..((rows.end + screen) * columns).min(count);
        // The rows that come next already get their pictures. Those on screen are asked
        // for last, which puts them first.
        for row in [rows.start.saturating_sub(1), rows.end] {
            for entry in (row * columns..((row + 1) * columns).min(count)).filter_map(entry) {
                entry.fetch(ui, cx, form.shape, form.width);
            }
        }
        for row in rows {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(PAGE_MARGIN);
                for index in (row * columns..(row + 1) * columns).take_while(|i| *i < count) {
                    match entry(index) {
                        Some(entry) => {
                            ui.push_id(index, |ui| entry.card(ui, cx, form));
                        }
                        None => {
                            let (rect, _) = ui.allocate_exact_size(card, Sense::hover());
                            ui.painter().rect_filled(form.art(rect), 10.0, theme::surface());
                        }
                    }
                    ui.add_space(gap);
                }
            });
        }
    });
    wanted
}

/// Where the carousel is.
#[derive(Clone, Copy, Default)]
struct Spot {
    target: usize,
    /// On the way to `target`.
    at: f32,
    /// Parts of a step, from a touchpad.
    rest: f32,
}

/// How large the posters next to the one in the middle are, compared to it.
const ASIDE: f32 = 0.72;
const TEXT_HEIGHT: f32 = 170.0;

fn carousel<'a>(
    ui: &mut Ui,
    cx: &mut Cx,
    salt: impl egui::AsIdSalt,
    shape: CardShape,
    count: usize,
    entry: &dyn Fn(usize) -> Option<Entry<'a>>,
) -> Range<usize> {
    let id = ui.scope_id().with(("carousel", salt));
    let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    if count == 0 || area.height() < 1.0 {
        return 0..0;
    }
    let last = count - 1;
    let mut spot: Spot = ui.data(|d| d.get_temp(id).unwrap_or_default());
    let steps = steps(ui, area, cx.settings.scroll_speed, &mut spot.rest);
    spot.target = spot.target.saturating_add_signed(steps).min(last);
    let mut go_to = None;

    // Behind everything, only a hint of the picture.
    let settled = (spot.at - spot.target as f32).abs() < 0.02;
    let middle = entry(spot.target);
    if let Some(backdrop) = middle.and_then(|e| e.backdrop()).filter(|_| settled) {
        let (bg, clear) = (theme::bg(), egui::Color32::TRANSPARENT);
        let art = area.with_max_y(area.max.y.min(area.min.y + area.width() * 9.0 / 16.0));
        fading_image(ui, cx, art, &backdrop, 0.22);
        gradient(ui, art.with_min_y(art.center().y), [clear, clear, bg, bg]);
        gradient(ui, art.with_max_y(art.min.y + 60.0), [bg, bg, clear, clear]);
    }

    let most = shape.row_width(cx.settings.look.card_size) * if shape == CardShape::Landscape { 1.6 } else { 2.1 };
    let width = most.min((area.height() - TEXT_HEIGHT - 84.0).max(120.0) * shape.aspect());
    let height = width / shape.aspect();
    let line = area.min.y + ((area.height() - TEXT_HEIGHT - 56.0 - height) / 2.0).max(8.0) + height / 2.0;
    let gap = 22.0;
    let place = |index: usize| {
        let away = index as f32 - spot.at;
        let near = away.abs().min(1.0);
        let scale = lerp(1.0..=ASIDE, near);
        let first = width * (1.0 + ASIDE) / 2.0 + gap;
        let x = near * first + (away.abs() - near) * (width * ASIDE + gap);
        let size = vec2(width, height) * scale;
        (Rect::from_center_size(pos2(area.center().x + x * away.signum(), line), size), scale, away.abs())
    };
    let around = (area.width() / 2.0 / (width * ASIDE + gap)).ceil() as usize + 1;
    let now = (spot.at.round().max(0.0) as usize).min(last);
    let shown = now.saturating_sub(around)..(now + around + 1).min(count);
    // The one in the middle comes first, to be where couch mode starts.
    let mut order: Vec<usize> = shown.clone().collect();
    order.sort_by_key(|i| i.abs_diff(spot.target));
    for index in order {
        let (rect, scale, away) = place(index);
        let centered = index == spot.target;
        let form = Form { text: Text::Nowhere, opens: centered, ..Form::new(shape, width * scale) };
        ui.scope_builder(egui::UiBuilder::new().max_rect(rect).id_salt(("title", index)), |ui| {
            ui.multiply_opacity(lerp(1.0..=0.35, (away / 4.0).min(1.0)));
            match entry(index) {
                Some(entry) => {
                    let response = entry.card(ui, cx, form);
                    if !centered && (response.clicked() || response.gained_focus()) {
                        go_to = Some(index);
                    }
                }
                None => {
                    ui.painter().rect_filled(rect, 10.0, theme::surface());
                }
            }
        });
    }

    if let Some(entry) = middle {
        let shift = (spot.at - spot.target as f32).abs().min(1.0);
        ui.scope(|ui| {
            ui.multiply_opacity(1.0 - shift);
            about(ui, area, line + height / 2.0 + 18.0, &entry);
        });
    }
    if let Some(to) = scrubber(ui, area, id, spot.target, count) {
        go_to = Some(to);
    }

    if let Some(to) = go_to {
        spot.target = to.min(last);
    }
    let goal = spot.target as f32;
    // Far away, only the last part of the way is worth seeing.
    spot.at = spot.at.clamp(goal - 12.0, goal + 12.0);
    let time = ui.input(|i| i.stable_dt).min(0.05);
    spot.at += (goal - spot.at) * (1.0 - (-11.0 * time).exp());
    if (goal - spot.at).abs() < 0.002 {
        spot.at = goal;
    } else {
        ui.ctx().request_repaint();
    }
    ui.data_mut(|d| d.insert_temp(id, spot));
    let ahead = spot.target.saturating_sub(around + 12)..(spot.target + around + 13).min(count);
    for entry in [ahead.start..shown.start.max(ahead.start), shown.end.min(ahead.end)..ahead.end].into_iter().flatten().filter_map(entry) {
        entry.fetch(ui, cx, shape, width * ASIDE);
    }
    ahead
}

/// How many titles the mouse wheel and the keys go on by.
fn steps(ui: &Ui, area: Rect, speed: f32, rest: &mut f32) -> isize {
    if egui::Popup::is_any_open(ui.ctx()) {
        return 0;
    }
    let free = ui.memory(|m| m.focused().is_none());
    let over = ui.rect_contains_pointer(area);
    let mut whole = 0.0;
    ui.input(|i| {
        for event in &i.events {
            match event {
                Event::MouseWheel { unit, delta, modifiers, .. } if over && !modifiers.command => {
                    let by = -(delta.x + delta.y);
                    *rest += match unit {
                        egui::MouseWheelUnit::Line => by * speed.max(1.0),
                        egui::MouseWheelUnit::Point => by / 60.0 * speed.max(1.0),
                        egui::MouseWheelUnit::Page => by * 10.0,
                    };
                }
                Event::Key { key, pressed: true, .. } if free => {
                    whole += match key {
                        Key::ArrowRight => 1.0,
                        Key::ArrowLeft => -1.0,
                        Key::PageDown => 10.0,
                        Key::PageUp => -10.0,
                        Key::End => 1e9,
                        Key::Home => -1e9,
                        _ => 0.0,
                    };
                }
                _ => {}
            }
        }
    });
    let steps = rest.trunc();
    *rest -= steps;
    (whole + steps) as isize
}

/// What the title in the middle is about, below it.
fn about(ui: &Ui, area: Rect, top: f32, entry: &Entry) {
    let width = (area.width() - 2.0 * PAGE_MARGIN).min(760.0);
    let mut y = top;
    let mut centered = |rows: usize, font: egui::FontId, color, text: &str, below: f32| {
        let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(font, color));
        job.wrap = egui::text::TextWrapping { max_width: width, max_rows: rows, overflow_character: Some('…'), ..Default::default() };
        job.halign = Align::Center;
        let galley = ui.painter().layout_job(job);
        let height = galley.size().y;
        ui.painter().galley(pos2(area.center().x, y), galley, color);
        y += height + below;
    };
    centered(1, font(26.0, Weight::Bold), theme::TEXT, entry.name(), 4.0);
    centered(1, font(14.0, Weight::Medium), theme::MUTED, &entry.facts(), 8.0);
    if let Some(text) = entry.overview() {
        centered(3, font(14.0, Weight::Regular), theme::TEXT, text, 0.0);
    }
}

/// Arrows and a bar to get far quickly, with the number of the title.
fn scrubber(ui: &mut Ui, area: Rect, id: egui::Id, at: usize, count: usize) -> Option<usize> {
    const ARROW: f32 = 36.0;
    let last = count - 1;
    let width = (area.width() - 2.0 * PAGE_MARGIN).min(620.0);
    let line = Rect::from_center_size(pos2(area.center().x, area.max.y - 30.0), vec2(width, ARROW));
    let mut to = None;
    let sides = [
        (line.min.x, icon::CARET_LEFT, "Previous title", at.saturating_sub(1)),
        (line.max.x - ARROW, icon::CARET_RIGHT, "Next title", (at + 1).min(last)),
    ];
    for (x, glyph, label, next) in sides {
        let button = Rect::from_min_size(pos2(x, line.min.y), vec2(ARROW, ARROW));
        ui.scope_builder(egui::UiBuilder::new().max_rect(button).id_salt(label), |ui| {
            if icon_button(ui, glyph, label, ARROW).clicked() {
                to = Some(next);
            }
        });
    }
    let track = line.shrink2(vec2(ARROW + 18.0, 0.0)).with_max_x(line.max.x - ARROW - 104.0);
    let response = ui.interact(track, id.with("bar"), Sense::CLICK | Sense::DRAG);
    if let Some(pointer) = response.interact_pointer_pos().filter(|_| response.dragged() || response.clicked()) {
        let share = ((pointer.x - track.min.x) / track.width()).clamp(0.0, 1.0);
        to = Some((share * last as f32).round() as usize);
    }
    let share = at as f32 / last.max(1) as f32;
    let bar = Rect::from_center_size(track.center(), vec2(track.width(), 4.0));
    let knob = pos2(track.min.x + track.width() * share, bar.center().y);
    ui.painter().rect_filled(bar, 2.0, theme::line());
    ui.painter().rect_filled(bar.with_max_x(knob.x), 2.0, theme::accent());
    let lit = response.hovered() || response.dragged();
    ui.painter().circle_filled(knob, if lit { 8.0 } else { 6.0 }, theme::accent());
    let number = format!("{} of {count}", at + 1);
    let end = pos2(line.max.x - ARROW - 14.0, line.center().y);
    ui.painter().text(end, Align2::RIGHT_CENTER, number, font(13.0, Weight::Medium), theme::MUTED);
    response.on_hover_cursor(CursorIcon::PointingHand);
    to
}
