//! The panel that customizes the home page and the app's colours.

use egui::ecolor::Hsva;
use egui::{Align2, Color32, CursorIcon, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font, icon_font};
use super::widgets::{icon_button, segments, switch, text_block};
use crate::couch;
use crate::config::{Background, Banner, CardSize, HomeRow, ListStyle, Look, RowStyle, Settings};

const ACCENTS: [([u8; 3], &str); 7] = [
    ([157, 123, 255], "Violet"),
    ([84, 152, 255], "Blue"),
    ([38, 190, 186], "Teal"),
    ([76, 190, 108], "Green"),
    ([242, 164, 48], "Amber"),
    ([244, 96, 92], "Red"),
    ([240, 104, 176], "Pink"),
];

/// Every available row once: first those the user arranged, then new ones.
pub fn arrange(saved: &[HomeRow], available: &[String]) -> Vec<HomeRow> {
    let known = saved.iter().filter(|r| available.contains(&r.id)).cloned();
    let new = available.iter().filter(|id| !saved.iter().any(|r| r.id == **id));
    known.chain(new.map(|id| HomeRow { id: id.clone(), shown: true })).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Home,
    Titles,
    Colors,
}

const WIDTH: f32 = 420.0;
/// Between the panel and what is on both sides of it.
const BESIDE: f32 = 18.0;
/// The panel with its margins, and the space around it.
const ROOM: f32 = WIDTH + 34.0 + 2.0 * BESIDE;
const GAP: f32 = 10.0;

/// Moves the page aside while the panel is open, if the window is wide enough for both, so that
/// one sees all of what changes.
pub fn make_room(ui: &mut Ui) {
    let open = ui.data(|d| d.get_temp::<Id>(Id::unique("customize panel"))).is_some_and(|id| egui::Popup::is_id_open(ui.ctx(), id));
    if open && ui.available_width() > ROOM + 640.0 {
        let space = egui::Panel::left("customize space").exact_size(ROOM).resizable(false).show_separator_line(false);
        space.frame(egui::Frame::new().fill(theme::bg())).show(ui, |_| {});
    }
}

/// Opens the panel beside `button`, which is in the sidebar, over whichever page is open.
/// Returns whether to save the settings.
pub fn menu(button: &Response, settings: &mut Settings, rows: &[(String, String)], is_home: bool) -> bool {
    button.ctx.data_mut(|d| d.insert_temp(Id::unique("customize panel"), egui::Popup::default_response_id(button)));
    let has_seerr = settings.has_seerr();
    let look = &mut settings.look;
    let before = look.clone();
    egui::Popup::menu(button)
        .align(egui::RectAlign::RIGHT_END)
        .gap(BESIDE)
        .frame(egui::Frame::popup(&button.ctx.global_style()).inner_margin(16).corner_radius(16))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            couch::stays_open(ui.ctx());
            panel(ui, look, rows, has_seerr, is_home);
        });
    let unsaved = Id::unique("customize unsaved");
    let ctx = &button.ctx;
    if *look != before {
        ctx.data_mut(|d| d.insert_temp(unsaved, true));
    }
    // Picking a colour changes it many times a second.
    !ctx.input(|i| i.pointer.any_down()) && ctx.data_mut(|d| d.remove_temp::<bool>(unsaved)).is_some()
}

/// `rows` holds the id and title of each row that the home page can show.
fn panel(ui: &mut Ui, look: &mut Look, rows: &[(String, String)], has_seerr: bool, is_home: bool) {
    let before = look.clone();
    ui.set_width(WIDTH);
    ui.spacing_mut().item_spacing = vec2(GAP, GAP);
    // Elsewhere, how the titles look is what one sees change.
    let tab_id = Id::unique(("customize tab", is_home));
    let mut tab: Tab = ui.data(|d| d.get_temp(tab_id)).unwrap_or(if is_home { Tab::Home } else { Tab::Titles });

    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Customize").font(font(20.0, Weight::Bold)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_button(ui, icon::X, "Close", 32.0).clicked() {
                ui.close();
            }
            ui.add_enabled_ui(*look != Look::default(), |ui| {
                if icon_button(ui, icon::ARROW_COUNTER_CLOCKWISE, "Back to how it was at first", 32.0).clicked() {
                    *look = Look::default();
                }
            });
        });
    });
    // Not at "Reset", which comes first.
    if let Some(chosen) = segments(ui, &mut tab, &[(Tab::Home, "Home page"), (Tab::Titles, "Titles"), (Tab::Colors, "Colors")], 30.0) {
        couch::start_here_instead(&chosen);
    }
    ui.data_mut(|d| d.insert_temp(tab_id, tab));

    let height = ui.ctx().content_rect().height() - 220.0;
    let scroll = egui::ScrollArea::vertical().id_salt(tab as u8).max_height(height).min_scrolled_height(height);
    scroll.show(ui, |ui| match tab {
        Tab::Home => home(ui, look, rows),
        Tab::Titles => titles(ui, look, has_seerr),
        Tab::Colors => colors(ui, look),
    });
    if (look.accent, look.background, look.oled) != (before.accent, before.background, before.oled) {
        theme::apply(ui.ctx(), look);
    }
}

fn home(ui: &mut Ui, look: &mut Look, rows: &[(String, String)]) {
    group(ui, "At the top", |ui| {
        let options =
            [(Banner::Suggestion, "Suggestion"), (Banner::Continue, "Continue watching"), (Banner::Off, "Nothing")];
        tiles(ui, 66.0, &options, look.banner, |ui, rect, option| draw_banner(ui, rect, *option), |b| look.banner = b);
        if look.banner == Banner::Suggestion {
            option(ui, &mut look.banner_turns, "Go on to the next one by itself");
        }
    });
    group(ui, "Rows", |ui| arrange_rows(ui, look, rows));
}

fn titles(ui: &mut Ui, look: &mut Look, has_seerr: bool) {
    group(ui, if has_seerr { "On the home page and Discover" } else { "On the home page" }, |ui| {
        let options =
            [(RowStyle::Line, "Rows"), (RowStyle::WideLine, "Wide rows"), (RowStyle::Grid, "Grid"), (RowStyle::List, "List")];
        for line in options.chunks(3) {
            tiles(ui, 58.0, line, look.rows_as, |ui, rect, option| draw_rows(ui, rect, *option), |s| look.rows_as = s);
        }
        if look.rows_as == RowStyle::List {
            number(ui, &mut look.rows_lines, "Rows", &[(1, "1"), (2, "2"), (3, "3"), (4, "4"), (5, "5"), (6, "6")]);
            number(ui, &mut look.rows_columns, "Side by side", &COLUMNS);
        }
    });
    group(ui, "In libraries and other lists", |ui| {
        let options = [
            (ListStyle::Grid, "Grid"),
            (ListStyle::Wide, "Wide grid"),
            (ListStyle::Wall, "Posters only"),
            (ListStyle::List, "List"),
            (ListStyle::Carousel, "Carousel"),
        ];
        for line in options.chunks(3) {
            tiles(ui, 58.0, line, look.lists_as, |ui, rect, option| draw_list(ui, rect, *option), |s| look.lists_as = s);
        }
        if look.lists_as == ListStyle::List {
            number(ui, &mut look.lists_columns, "Side by side", &COLUMNS);
        }
    });
    group(ui, "Poster size", |ui| {
        let options = [(CardSize::Small, "Small"), (CardSize::Medium, "Medium"), (CardSize::Large, "Large")];
        tiles(ui, 58.0, &options, look.card_size, |ui, rect, option| draw_posters(ui, rect, *option), |s| look.card_size = s);
    });
    // Only titles from Seerr have one.
    if has_seerr {
        group(ui, "Titles to request", |ui| option(ui, &mut look.glances, "Show a preview when the mouse rests on one"));
    }
}

/// 0 goes by the width of the window.
const COLUMNS: [(usize, &str); 5] = [(0, "Auto"), (1, "1"), (2, "2"), (3, "3"), (4, "4")];

fn number(ui: &mut Ui, value: &mut usize, text: &str, options: &[(usize, &str)]) {
    ui.push_id(text, |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(38.0);
            ui.label(egui::RichText::new(text).font(font(13.5, Weight::Regular)));
            // Its own tabs start at the left, so the space before them comes first.
            let name = |name: &str| ui.painter().layout_no_wrap(name.to_owned(), font(14.0, Weight::Medium), theme::TEXT).size().x;
            let width: f32 = options.iter().map(|o| name(o.1) + 36.0).sum();
            ui.add_space((ui.available_width() - width - 14.0).max(0.0));
            segments(ui, value, options, 28.0);
        });
    });
}

fn option(ui: &mut Ui, on: &mut bool, text: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(text).font(font(13.5, Weight::Regular)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| switch(ui, on, text));
    });
}

fn colors(ui: &mut Ui, look: &mut Look) {
    group(ui, "Accent", |ui| {
        ui.horizontal(|ui| {
            const SIZE: f32 = 38.0;
            let count = ACCENTS.len() as f32;
            ui.spacing_mut().item_spacing.x = (ui.available_width() - count * SIZE) / (count - 1.0);
            for (rgb, name) in ACCENTS {
                if swatch(ui, theme::rgb(rgb), name, look.accent == rgb, SIZE) {
                    look.accent = rgb;
                }
            }
        });
        ui.label(egui::RichText::new("Or any other").font(font(12.5, Weight::Regular)).color(theme::MUTED));
        hue_strip(ui, &mut look.accent);
    });
    group(ui, "Background", |ui| {
        let black = Background::Black;
        let options = [
            ((Background::Midnight, false), "Midnight"),
            ((Background::Graphite, false), "Graphite"),
            ((Background::Ocean, false), "Ocean"),
            ((black, false), "Black"),
            ((black, true), "OLED black"),
        ];
        let now = (look.background, look.oled && look.background == black);
        for line in options.chunks(3) {
            tiles(ui, 66.0, line, now, |ui, rect, option| draw_page(ui, rect, *option), |new| {
                (look.background, look.oled) = new;
            });
        }
        let text = "OLED black switches the pixels of an OLED screen off completely.";
        ui.label(egui::RichText::new(text).font(font(12.5, Weight::Regular)).color(theme::MUTED));
    });
}

/// A card of the panel with a heading.
fn group(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    let frame = egui::Frame::new().fill(theme::bg()).stroke(theme::outline()).corner_radius(12).inner_margin(14);
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(title).font(font(14.0, Weight::SemiBold)));
        content(ui);
    });
}

/// Up to three choices on a line, each a small drawing with its name below.
fn tiles<T: PartialEq + Copy>(
    ui: &mut Ui,
    height: f32,
    options: &[(T, &str)],
    chosen: T,
    draw: impl Fn(&Ui, Rect, &T),
    mut pick: impl FnMut(T),
) {
    let width = (ui.available_width() - 2.0 * GAP) / 3.0;
    ui.horizontal(|ui| {
        for (option, name) in options {
            let on = chosen == *option;
            let (rect, response) = ui.allocate_exact_size(vec2(width, height + 24.0), Sense::click());
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, *name));
            let lit = response.hovered() || response.has_focus();
            let picture = rect.with_max_y(rect.min.y + height);
            draw(ui, picture, option);
            let stroke = match (on, lit) {
                (true, _) => Stroke::new(2.0, theme::accent()),
                (_, true) => Stroke::new(2.0, theme::MUTED),
                _ => Stroke::new(1.0, theme::line()),
            };
            ui.painter().rect_stroke(picture, 8.0, stroke, StrokeKind::Inside);
            let (weight, color) = if on { (Weight::SemiBold, theme::TEXT) } else { (Weight::Medium, theme::MUTED) };
            let at = pos2(rect.center().x, rect.max.y - 8.0);
            ui.painter().text(at, Align2::CENTER_CENTER, name, font(12.5, weight), color);
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                pick(*option);
            }
        }
    });
}

/// A line of posters, as on the home page, cut off where the drawing ends.
fn posters(ui: &Ui, rect: Rect, top: f32, width: f32, color: Color32) {
    let painter = ui.painter().with_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
    let mut x = rect.min.x + 9.0;
    while x < rect.max.x {
        painter.rect_filled(Rect::from_min_size(pos2(x, top), vec2(width, width * 1.5)), 3.0, color);
        x += width + 5.0;
    }
}

fn draw_banner(ui: &Ui, rect: Rect, banner: Banner) {
    let painter = ui.painter();
    let grey = theme::surface_hover();
    painter.rect_filled(rect, 8.0, theme::surface());
    if banner == Banner::Off {
        posters(ui, rect, rect.min.y + 9.0, 13.0, grey);
        return posters(ui, rect, rect.min.y + 37.0, 13.0, grey);
    }
    let top = rect.with_max_y(rect.min.y + 42.0);
    let round = egui::CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 };
    painter.rect_filled(top, round, theme::accent_deep().gamma_multiply(0.55));
    let line = |y: f32, width: f32, color| {
        painter.rect_filled(Rect::from_min_size(top.min + vec2(9.0, y), vec2(width, 4.0)), 2.0, color);
    };
    if banner == Banner::Suggestion {
        painter.text(top.center() + vec2(28.0, 0.0), Align2::CENTER_CENTER, icon::SPARKLE, icon_font(20.0, true), theme::TEXT);
        line(20.0, 38.0, theme::TEXT);
        line(28.0, 26.0, theme::MUTED);
    } else {
        painter.text(top.center() - vec2(0.0, 4.0), Align2::CENTER_CENTER, icon::PLAY, icon_font(18.0, true), theme::TEXT);
        line(32.0, top.width() - 18.0, theme::bg());
        line(32.0, (top.width() - 18.0) * 0.6, theme::accent());
    }
    posters(ui, rect, rect.min.y + 48.0, 13.0, grey);
}

fn draw_posters(ui: &Ui, rect: Rect, size: CardSize) {
    ui.painter().rect_filled(rect, 8.0, theme::surface());
    let width = match size {
        CardSize::Small => 15.0,
        CardSize::Medium => 21.0,
        CardSize::Large => 28.0,
    };
    posters(ui, rect, rect.center().y - width * 0.75, width, theme::surface_hover());
}

/// Small pictures with these sizes, on as many lines as there is room for. `lines` is for
/// the text next to them.
fn pictures(ui: &Ui, rect: Rect, size: egui::Vec2, gap: f32, lines: bool) {
    let painter = ui.painter().with_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
    painter.rect_filled(rect, 8.0, theme::surface());
    let mut y = rect.min.y + 8.0;
    while y < rect.max.y - 2.0 {
        let mut x = rect.min.x + 9.0;
        while x < rect.max.x {
            painter.rect_filled(Rect::from_min_size(pos2(x, y), size), 3.0, theme::surface_hover());
            if lines {
                let line = |down: f32, width: f32, color| {
                    let at = pos2(x + size.x + 7.0, y + down);
                    painter.rect_filled(Rect::from_min_size(at, vec2(width, 3.0)), 1.5, color);
                };
                line(2.0, 30.0, theme::MUTED);
                line(8.0, rect.max.x - x - size.x - 18.0, theme::surface_hover());
                break;
            }
            x += size.x + gap;
        }
        y += size.y + gap;
    }
}

fn draw_rows(ui: &Ui, rect: Rect, style: RowStyle) {
    match style {
        RowStyle::Line => {
            ui.painter().rect_filled(rect, 8.0, theme::surface());
            posters(ui, rect, rect.center().y - 16.0, 21.0, theme::surface_hover());
        }
        RowStyle::WideLine => {
            ui.painter().rect_filled(rect, 8.0, theme::surface());
            let clip = ui.painter().with_clip_rect(rect.shrink(1.0).intersect(ui.clip_rect()));
            for n in 0..3 {
                let at = pos2(rect.min.x + 9.0 + n as f32 * 47.0, rect.center().y - 12.0);
                clip.rect_filled(Rect::from_min_size(at, vec2(42.0, 24.0)), 3.0, theme::surface_hover());
            }
        }
        RowStyle::Grid => pictures(ui, rect, vec2(12.0, 18.0), 5.0, false),
        RowStyle::List => pictures(ui, rect, vec2(10.0, 13.0), 4.0, true),
    }
}

fn draw_list(ui: &Ui, rect: Rect, style: ListStyle) {
    match style {
        ListStyle::Grid => pictures(ui, rect, vec2(12.0, 18.0), 5.0, false),
        ListStyle::Wide => pictures(ui, rect, vec2(32.0, 18.0), 5.0, false),
        ListStyle::Wall => pictures(ui, rect, vec2(14.0, 21.0), 1.5, false),
        ListStyle::List => pictures(ui, rect, vec2(10.0, 13.0), 4.0, true),
        ListStyle::Carousel => {
            ui.painter().rect_filled(rect, 8.0, theme::surface());
            for (x, width, color) in [
                (-39.0, 16.0, theme::surface_hover()),
                (-20.0, 16.0, theme::surface_hover()),
                (20.0, 16.0, theme::surface_hover()),
                (39.0, 16.0, theme::surface_hover()),
                (0.0, 26.0, theme::accent()),
            ] {
                let picture = Rect::from_center_size(rect.center() + vec2(x, 0.0), vec2(width, width * 1.5));
                ui.painter().rect_filled(picture, 3.0, color);
            }
        }
    }
}

fn draw_page(ui: &Ui, rect: Rect, (background, oled): (Background, bool)) {
    let [bg, card, line] = theme::sample(background, oled);
    ui.painter().rect_filled(rect, 8.0, bg);
    let title = Rect::from_min_size(rect.min + vec2(9.0, 10.0), vec2(34.0, 4.0));
    ui.painter().rect_filled(title, 2.0, theme::accent());
    ui.painter().rect_filled(title.translate(vec2(0.0, 8.0)).with_max_x(rect.max.x - 9.0), 2.0, line);
    posters(ui, rect, rect.min.y + 28.0, 18.0, card);
}

/// The rows of the home page, to switch on and off and to put in order, by dragging them or
/// with the arrows.
fn arrange_rows(ui: &mut Ui, look: &mut Look, rows: &[(String, String)]) {
    const LINE: f32 = 44.0;
    let ids: Vec<String> = rows.iter().map(|r| r.0.clone()).collect();
    let mut order = arrange(&look.rows, &ids);
    let count = order.len();
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), count as f32 * LINE), Sense::hover());
    let mut moved = None;
    let mut held = None;
    let id_of = |row: &HomeRow| Id::unique(("home row", &row.id));
    // The one that is being dragged comes last, to be above the others.
    let mut turns: Vec<usize> = (0..count).collect();
    turns.sort_by_key(|n| ui.ctx().is_being_dragged(id_of(&order[*n])));
    for n in turns {
        let row = &mut order[n];
        let id = id_of(row);
        let name = rows.iter().find(|r| r.0 == row.id).map_or("", |r| r.1.as_str());
        let place = area.min.y + n as f32 * LINE;
        // Relative to the list, so that scrolling doesn't make the rows lag behind.
        let mut y = area.min.y + ui.ctx().animate_value_with_time(id.with("y"), n as f32 * LINE, 0.12);
        let grip = Rect::from_min_size(pos2(area.min.x, place), vec2(area.width() - 126.0, LINE));
        let dragged = ui.interact(grip, id, Sense::DRAG);
        if let Some(at) = dragged.interact_pointer_pos().filter(|_| dragged.dragged()) {
            y = (at.y - LINE / 2.0).clamp(area.min.y, area.max.y - LINE);
            let to = (((at.y - area.min.y) / LINE).max(0.0) as usize).min(count - 1);
            if to != n {
                moved = Some((n, to));
            }
            held = Some(id);
        }
        let hovered = dragged.hovered();
        dragged.on_hover_and_drag_cursor(if held == Some(id) { CursorIcon::Grabbing } else { CursorIcon::Grab });
        let rect = Rect::from_min_size(pos2(area.min.x, y), vec2(area.width(), LINE));

        if held == Some(id) || hovered {
            let fill = if held == Some(id) { theme::surface_hover() } else { theme::surface() };
            ui.painter().rect_filled(rect.shrink2(vec2(0.0, 2.0)), 8.0, fill);
        }
        let middle = rect.center().y;
        let grey = if hovered { theme::TEXT } else { theme::MUTED };
        let at = pos2(rect.min.x + 14.0, middle);
        ui.painter().text(at, Align2::CENTER_CENTER, icon::DOTS_SIX_VERTICAL, icon_font(18.0, false), grey);
        let color = if row.shown { theme::TEXT } else { theme::MUTED };
        let room = area.width() - 126.0 - 34.0;
        let text = pos2(rect.min.x + 32.0, middle - 9.0);
        text_block(ui, text, room, 1, font(14.0, Weight::Medium), color, name);
        let builder = egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect.with_min_x(rect.max.x - 122.0).with_max_x(rect.max.x - 6.0))
            .layout(egui::Layout::right_to_left(egui::Align::Center));
        ui.scope_builder(builder, |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            switch(ui, &mut row.shown, name);
            ui.add_space(4.0);
            if arrow(ui, icon::CARET_DOWN, "Move down", id.with("down"), n + 1 < count) {
                moved = Some((n, n + 1));
            }
            if arrow(ui, icon::CARET_UP, "Move up", id.with("up"), n > 0) {
                moved = Some((n, n - 1));
            }
        });
    }
    if let Some((from, to)) = moved {
        let row = order.remove(from);
        order.insert(to, row);
    }
    // Rows of libraries that are missing right now keep their place in the settings.
    if moved.is_some() || arrange(&look.rows, &ids) != order {
        let missing = look.rows.iter().filter(|r| !ids.contains(&r.id)).cloned();
        look.rows = order.into_iter().chain(missing).collect();
    }
}

/// `id` is the same wherever the row goes, so a gamepad can move it several places. For that
/// reason the arrow can also be chosen where there is nothing further.
fn arrow(ui: &mut Ui, glyph: &str, label: &str, id: Id, enabled: bool) -> bool {
    let (_, rect) = ui.allocate_space(vec2(26.0, 28.0));
    let response = ui.interact(rect, id, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let lit = enabled && (response.hovered() || response.has_focus());
    if lit {
        ui.painter().rect_filled(rect, 6.0, theme::surface_hover());
    }
    let color = match (enabled, lit) {
        (false, _) => theme::line(),
        (_, true) => theme::TEXT,
        _ => theme::MUTED,
    };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icon_font(15.0, false), color);
    if !enabled {
        return false;
    }
    response.on_hover_text(label).on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn swatch(ui: &mut Ui, color: Color32, name: &str, on: bool, size: f32) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name));
    let radius = size / 2.0;
    ui.painter().circle_filled(rect.center(), radius - 4.0, color);
    if on || response.hovered() || response.has_focus() {
        let ring = if on { color } else { theme::MUTED };
        ui.painter().circle_stroke(rect.center(), radius - 1.0, Stroke::new(2.0, ring));
    }
    if on {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::CHECK, icon_font(16.0, false), Color32::WHITE);
    }
    response.on_hover_text(name).on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Any hue, by dragging along the spectrum. The theme takes care of the brightness.
fn hue_strip(ui: &mut Ui, accent: &mut [u8; 3]) {
    let color = |hue: f32| Hsva::new(hue, 0.88, 0.88, 1.0);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
    let bar = rect.shrink2(vec2(10.0, 7.0));
    for (end, hue) in [(bar.left_center(), 0.0), (bar.right_center(), 1.0)] {
        ui.painter().circle_filled(end, bar.height() / 2.0, color(hue));
    }
    const STEPS: usize = 36;
    let mut mesh = egui::Mesh::default();
    for n in 0..=STEPS {
        let part = n as f32 / STEPS as f32;
        let x = egui::lerp(bar.x_range(), part);
        mesh.colored_vertex(pos2(x, bar.min.y), color(part).into());
        mesh.colored_vertex(pos2(x, bar.max.y), color(part).into());
        if n > 0 {
            let i = 2 * n as u32;
            mesh.add_triangle(i - 2, i - 1, i);
            mesh.add_triangle(i - 1, i, i + 1);
        }
    }
    ui.painter().add(mesh);
    if let Some(at) = response.interact_pointer_pos() {
        // Not quite to the end, which is the same red as the start.
        let hue = ((at.x - bar.min.x) / bar.width()).clamp(0.0, 0.997);
        let [r, g, b, _] = color(hue).to_srgba_unmultiplied();
        *accent = [r, g, b];
    }
    let hue = Hsva::from_srgb(*accent).h;
    let knob = pos2(egui::lerp(bar.x_range(), hue), bar.center().y);
    ui.painter().circle(knob, 9.0, theme::rgb(*accent), egui::Stroke::new(2.0, Color32::WHITE));
    response.on_hover_cursor(CursorIcon::PointingHand);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_rows_come_last_and_missing_ones_are_skipped() {
        let row = |id: &str, shown| HomeRow { id: id.into(), shown };
        let saved = [row("next", false), row("gone", true), row("resume", true)];
        let available = ["resume", "next", "new"].map(String::from);
        assert_eq!(arrange(&saved, &available), [row("next", false), row("resume", true), row("new", true)]);
    }
}
