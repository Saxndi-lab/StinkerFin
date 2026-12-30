//! Reusable pieces: cards, rows, buttons and image painting.

use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2,
    vec2,
};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font, icon_font};
use super::{Action, Cx, artwork, facts};
use crate::api::{ImageRef, Item};
use crate::couch;
use crate::config::CardSize;
use crate::images;
use crate::web::Scores;

pub const PAGE_MARGIN: f32 = 36.0;
const RADIUS: u8 = 10;

/// The app's icon, `size` points wide.
pub fn logo(ui: &mut Ui, size: f32) {
    let ctx = ui.ctx().clone();
    let width = (size * ctx.pixels_per_point()).round() as usize;
    let id = egui::Id::unique(("logo", width));
    let texture = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)).or_else(|| {
        // In just the size it is shown in, because the graphics card would leave out pixels.
        let picture = images::shrink(images::decode(include_bytes!("../../assets/icon.png"))?, width);
        let texture = ctx.load_texture("logo", picture, egui::TextureOptions::LINEAR);
        ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
        Some(texture)
    });
    if let Some(texture) = texture {
        ui.add(egui::Image::new((texture.id(), Vec2::splat(size))));
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum CardShape {
    Poster,
    Landscape,
    Square,
}

impl CardShape {
    pub fn for_item(item: &Item) -> Self {
        if item.is_square() {
            CardShape::Square
        } else if matches!(item.kind.as_str(), "Video" | "MusicVideo") {
            CardShape::Landscape
        } else {
            CardShape::Poster
        }
    }

    pub fn aspect(self) -> f32 {
        match self {
            CardShape::Poster => 2.0 / 3.0,
            CardShape::Landscape => 16.0 / 9.0,
            CardShape::Square => 1.0,
        }
    }

    pub fn row_width(self, size: CardSize) -> f32 {
        let scale = match size {
            CardSize::Small => 0.78,
            CardSize::Medium => 1.0,
            CardSize::Large => 1.3,
        };
        let width: f32 = match self {
            CardShape::Poster => 158.0,
            CardShape::Landscape => 286.0,
            CardShape::Square => 168.0,
        };
        (width * scale).round()
    }
}

pub const CARD_TEXT: f32 = 48.0;

/// Paints `text` in at most `rows` lines and returns the space it took.
pub fn text_block(
    ui: &Ui,
    at: egui::Pos2,
    width: f32,
    rows: usize,
    font: FontId,
    color: Color32,
    text: &str,
) -> Vec2 {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.wrap = TextWrapping {
        max_width: width,
        max_rows: rows,
        break_anywhere: rows == 1,
        overflow_character: Some('…'),
    };
    let galley = ui.painter().layout_job(job);
    let size = galley.size();
    ui.painter().galley(at, galley, color);
    size
}

/// Fills `rect` with the image, cropping what doesn't fit. Shows a quiet
/// placeholder until it has loaded.
pub fn cover_image(ui: &Ui, cx: &mut Cx, rect: Rect, image: Option<&ImageRef>, radius: u8, glyph: &str) {
    cover_image_at(ui, cx, rect, image, radius, glyph, 0.5);
}

const BACKDROP: f32 = 16.0 / 9.0;

/// Most of the page, with a glimpse of what is below, but no more than the picture has.
pub fn banner_height(ui: &Ui) -> f32 {
    (ui.available_height() * 0.78).min(ui.available_width() / BACKDROP).max(320.0)
}

/// Where the picture is on a banner: all of it, as high as the banner. It is on the
/// right, because the text is on the left.
pub fn banner_art(banner: Rect) -> Rect {
    let size = vec2((banner.height() * BACKDROP).min(banner.width()), banner.height());
    Align2::RIGHT_TOP.align_size_within_rect(size, banner)
}

/// Lets a banner's picture end in the page's colour, darker where the text is.
pub fn banner_shade(ui: &Ui, banner: Rect) {
    let art = banner_art(banner);
    let clear = Color32::TRANSPARENT;
    if art.min.x > banner.min.x + 0.5 {
        gradient(ui, art.with_max_x(art.min.x + art.width() * 0.3), [theme::bg(), clear, theme::bg(), clear]);
    }
    let shade = theme::bg().gamma_multiply(0.92);
    gradient(ui, banner.with_max_x(banner.center().x + banner.width() * 0.25), [shade, clear, shade, clear]);
    let low = banner.with_min_y(banner.max.y - (banner.height() * 0.5).min(300.0));
    gradient(ui, low, [clear, clear, theme::bg(), theme::bg()]);
}

/// The banner at the top of a title's own page. Returns how far down the text starts, so
/// that a poster of this height ends with the banner.
pub fn title_banner(ui: &Ui, cx: &mut Cx, image: Option<&ImageRef>, poster: f32) -> f32 {
    let Some(image) = image else { return 70.0 };
    let banner = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), banner_height(ui)));
    cover_image_from_top(ui, cx, banner_art(banner), Some(image), "");
    banner_shade(ui, banner);
    // There is more text than on the home page, and it is wider.
    let (shade, clear) = (theme::bg().gamma_multiply(0.7), Color32::TRANSPARENT);
    gradient(ui, banner.with_max_x(banner.max.x.min(banner.min.x + 1200.0)), [clear, clear, shade, clear]);
    (banner.height() - poster).max(banner.height() * 0.32)
}

/// A picture that is only partly there, over the one it replaces.
pub fn fading_image(ui: &Ui, cx: &mut Cx, rect: Rect, image: &ImageRef, alpha: f32) {
    let width = rect.width() * ui.ctx().pixels_per_point();
    if let Some((tex, loaded)) = cx.images.get(ui.ctx(), cx.client, image, width) {
        egui::Image::from_texture((tex.id(), rect.size()))
            .uv(cover_uv(tex.resolution_vec2(), rect.size(), 0.0))
            .tint(Color32::WHITE.gamma_multiply(alpha * loaded))
            .paint_at(ui, rect);
    }
}

/// `cover_image` that keeps the top of the image, where the faces are, and crops the bottom.
pub fn cover_image_from_top(ui: &Ui, cx: &mut Cx, rect: Rect, image: Option<&ImageRef>, glyph: &str) {
    cover_image_at(ui, cx, rect, image, 0, glyph, 0.0);
}

fn cover_image_at(ui: &Ui, cx: &mut Cx, rect: Rect, image: Option<&ImageRef>, radius: u8, glyph: &str, down: f32) {
    let ppp = ui.ctx().pixels_per_point();
    let loaded = image.and_then(|i| cx.images.get(ui.ctx(), cx.client, i, rect.width() * ppp));
    let alpha = loaded.as_ref().map_or(0.0, |l| l.1);
    if alpha < 1.0 {
        theme::card(ui, rect, radius as f32, false);
        if image.is_none() {
            let size = (rect.height() * 0.28).min(48.0);
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icon_font(size, false), theme::line());
        }
    }
    if let Some((tex, alpha)) = loaded {
        egui::Image::from_texture((tex.id(), rect.size()))
            .uv(cover_uv(tex.resolution_vec2(), rect.size(), down))
            .corner_radius(CornerRadius::same(radius))
            .tint(Color32::WHITE.gamma_multiply(alpha))
            .paint_at(ui, rect);
    }
}

/// The part of an image that fills `target` without distortion. It is centred sideways, and
/// `down` is where it is between the top at 0 and the bottom at 1.
fn cover_uv(image: Vec2, target: Vec2, down: f32) -> Rect {
    let (ia, ta) = (image.x / image.y.max(1.0), target.x / target.y.max(1.0));
    let size = if ia > ta { vec2(ta / ia, 1.0) } else { vec2(1.0, ia / ta) };
    Rect::from_min_size(pos2(0.5 * (1.0 - size.x), down * (1.0 - size.y)), size)
}

/// A rectangle that blends between four corner colours:
/// left-top, right-top, left-bottom, right-bottom.
pub fn gradient(ui: &Ui, rect: Rect, colors: [Color32; 4]) {
    let mut mesh = Mesh::default();
    let corners = [rect.left_top(), rect.right_top(), rect.left_bottom(), rect.right_bottom()];
    for (pos, color) in corners.into_iter().zip(colors) {
        mesh.vertices.push(Vertex { pos, uv: WHITE_UV, color });
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    ui.painter().add(mesh);
}

pub fn placeholder_icon(item: &Item) -> &'static str {
    match item.kind.as_str() {
        "Series" | "Season" | "Episode" => icon::TELEVISION,
        "MusicAlbum" | "Audio" | "MusicArtist" => icon::MUSIC_NOTES,
        "BoxSet" | "Playlist" => icon::STACK,
        "Person" => icon::USER,
        _ => icon::FILM_SLATE,
    }
}

fn picture(item: &Item, shape: CardShape) -> Option<ImageRef> {
    if shape == CardShape::Landscape { item.landscape() } else { item.poster() }
}

/// Gets the picture of a card that isn't on screen yet.
pub fn fetch_picture(ui: &Ui, cx: &mut Cx, item: &Item, shape: CardShape, width: f32) {
    if let Some(image) = picture(item, shape) {
        cx.images.get(ui.ctx(), cx.client, &image, width * ui.ctx().pixels_per_point());
    }
}

/// A clickable poster or still with its title. `width` excludes nothing: the
/// card is exactly that wide.
pub fn card(ui: &mut Ui, cx: &mut Cx, item: &Item, shape: CardShape, width: f32) {
    card_in(ui, cx, item, shape, width, Place::Elsewhere);
}

/// Where a card is, for what its menu offers.
#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    NextUp,
    Elsewhere,
}

pub fn card_in(ui: &mut Ui, cx: &mut Cx, item: &Item, shape: CardShape, width: f32, place: Place) {
    item_card(ui, cx, item, place, Form::new(shape, width));
}

/// Where a card has its text.
#[derive(Clone, Copy, PartialEq)]
pub enum Text {
    Below,
    Nowhere,
    /// Next to the picture, with more of it. The card is this wide with it.
    Beside(f32),
}

#[derive(Clone, Copy)]
pub struct Form {
    pub shape: CardShape,
    /// Of the picture.
    pub width: f32,
    pub text: Text,
    /// Whether a click opens the title. If not, it is up to the caller.
    pub opens: bool,
}

impl Form {
    pub fn new(shape: CardShape, width: f32) -> Self {
        Self { shape, width, text: Text::Below, opens: true }
    }

    fn picture(&self) -> Vec2 {
        vec2(self.width, self.width / self.shape.aspect())
    }

    pub fn size(&self) -> Vec2 {
        let picture = self.picture();
        match self.text {
            Text::Below => picture + vec2(0.0, CARD_TEXT),
            Text::Nowhere => picture,
            Text::Beside(width) => vec2(width, picture.y),
        }
    }

    /// Where the picture is on a card.
    pub fn art(&self, card: Rect) -> Rect {
        Rect::from_min_size(card.min, self.picture())
    }
}

pub fn width_beside(card: Rect, art: Rect) -> f32 {
    card.max.x - art.max.x - 40.0
}

/// The text of a card that has it next to the picture.
pub fn text_beside(ui: &Ui, card: Rect, art: Rect, lit: bool, title: &str, facts: LayoutJob, overview: Option<&str>) {
    let (x, width) = (art.max.x + 20.0, width_beside(card, art));
    if lit {
        ui.painter().rect_filled(card, RADIUS, theme::surface());
    }
    let line = 20.0;
    let rows = ((card.height() - 64.0) / line).floor().clamp(0.0, 5.0) as usize;
    let mut y = card.min.y + 8.0;
    y += text_block(ui, pos2(x, y), width, 1, font(17.0, Weight::SemiBold), theme::TEXT, title).y + 3.0;
    let facts = ui.painter().layout_job(facts);
    let below = facts.size().y + 7.0;
    ui.painter().galley(pos2(x, y), facts, theme::MUTED);
    y += below;
    if let Some(text) = overview.filter(|_| rows > 0) {
        text_block(ui, pos2(x, y), width.min(900.0), rows, font(13.5, Weight::Regular), theme::TEXT.gamma_multiply(0.85), text);
    }
}

pub fn item_card(ui: &mut Ui, cx: &mut Cx, item: &Item, place: Place, form: Form) -> Response {
    let (rect, response) = ui.allocate_exact_size(form.size(), Sense::click());
    couch::start_here_otherwise(&response);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    couch::has_outline(&response);
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{} {}", item.card_title(), item.card_subtitle()))
    });
    let art = form.art(rect);
    let active = response.hovered() || response.has_focus();
    if let Text::Beside(_) = form.text {
        let extra = facts::of_item(ui, cx, item);
        let [mut before, after] = facts_and_genres(item, false);
        // The score stays last, next to the others.
        let score = before.iter().position(|f| f.starts_with('★')).unwrap_or(before.len());
        before.splice(score..score, extra.quality.clone());
        let facts = facts::line(ui, &before, &extra, &after, width_beside(rect, art));
        text_beside(ui, rect, art, active, item.card_title(), facts, item.overview.as_deref());
    }
    let hover = ui.ctx().animate_bool_with_time(response.id, active, 0.12);
    cover_image(ui, cx, art, picture(item, form.shape).as_ref(), RADIUS, placeholder_icon(item));

    let mut played_from_button = false;
    if hover > 0.0 {
        ui.painter().rect_filled(art, RADIUS, Color32::from_black_alpha((90.0 * hover) as u8));
        ui.painter().rect_stroke(
            art,
            RADIUS,
            Stroke::new(2.0, theme::accent().gamma_multiply(hover)),
            StrokeKind::Inside,
        );
        if item.is_playable() && form.opens {
            let hit = Rect::from_center_size(art.center(), Vec2::splat(52.0));
            let over = ui.rect_contains_pointer(hit);
            let color = if over { theme::accent() } else { Color32::from_black_alpha(170) };
            ui.painter().circle_filled(hit.center(), 26.0, color.gamma_multiply(hover));
            ui.painter().text(
                hit.center(),
                Align2::CENTER_CENTER,
                icon::PLAY,
                icon_font(24.0, true),
                Color32::WHITE.gamma_multiply(hover),
            );
            played_from_button = over && response.clicked();
        }
    }
    badges(ui, item, art);
    if let Some(p) = item.progress() {
        progress_bar(ui, art, p);
    }

    if form.text == Text::Below {
        text_below(ui, art, item.card_title(), &item.card_subtitle());
    }

    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if played_from_button {
        cx.actions.push(Action::Play(item.clone(), None, Default::default()));
    } else if response.clicked() && form.opens {
        cx.actions.push(Action::Open(item.clone()));
    }
    if item.kind == "Person" {
        return response;
    }
    let mut menu = egui::Popup::context_menu(&response);
    if couch::wants_menu(&response) {
        menu = menu.open_memory(Some(egui::SetOpenCommand::Bool(true)));
    }
    if couch::without_mouse(ui.ctx()) {
        menu = menu.anchor(pos2(art.min.x + 12.0, art.center().y));
    }
    menu.show(|ui| {
        item_menu(ui, cx, item);
        if place == Place::NextUp && menu_button(ui, icon::X_CIRCLE, "Remove from Next up").clicked() {
            cx.actions.push(Action::NotNext(item.clone()));
        }
    });
    response
}

pub fn text_below(ui: &Ui, art: Rect, title: &str, subtitle: &str) {
    let mut y = art.max.y + 9.0;
    y += text_block(ui, pos2(art.min.x, y), art.width(), 1, font(13.5, Weight::Medium), theme::TEXT, title).y;
    text_block(ui, pos2(art.min.x, y + 2.0), art.width(), 1, font(12.0, Weight::Regular), theme::MUTED, subtitle);
}

/// Episode, year, length, age rating, score and genres.
pub fn item_facts(item: &Item, has_imdb: bool) -> String {
    let mut out = facts_and_genres(item, has_imdb).concat();
    out.retain(|s| !s.is_empty());
    out.join("  ·  ")
}

fn facts_and_genres(item: &Item, has_imdb: bool) -> [Vec<String>; 2] {
    let mut out: Vec<String> = vec![];
    if item.kind == "Episode" {
        out.extend(item.episode_code());
    }
    out.extend(item.production_year.map(|y| y.to_string()));
    out.push(super::detail::minutes(item.runtime_secs()));
    out.extend(item.official_rating.clone());
    // From TMDB or IMDb, depending on the server.
    out.extend(item.community_rating.filter(|_| !has_imdb).map(|r| format!("★ {r:.1}")));
    [out, item.genres.iter().take(3).cloned().collect()]
}

pub fn menu_button(ui: &mut Ui, glyph: &str, label: &str) -> Response {
    ui.add(egui::Button::new(icon_text(glyph, label, 14.0, Weight::Medium)).frame_when_inactive(false))
}

fn item_menu(ui: &mut Ui, cx: &mut Cx, item: &Item) {
    ui.set_min_width(180.0);
    if item.is_playable() && menu_button(ui, icon::PLAY, "Play").clicked() {
        cx.actions.push(Action::Play(item.clone(), None, Default::default()));
    }
    let data = &item.user_data;
    let (label, glyph) = if data.played { ("Mark as unwatched", icon::EYE_SLASH) } else { ("Mark as watched", icon::CHECK) };
    if menu_button(ui, glyph, label).clicked() {
        cx.actions.push(Action::Played(item.id.clone(), !data.played));
    }
    let label = if data.is_favorite { "Remove from favorites" } else { "Add to favorites" };
    if menu_button(ui, icon::HEART, label).clicked() {
        cx.actions.push(Action::Favorite(item.id.clone(), !data.is_favorite));
    }
    if cx.offline.state(&item.id).is_some() {
        if menu_button(ui, icon::HARD_DRIVES, "Show on this PC").clicked() {
            cx.actions.push(Action::ShowOffline);
        }
    } else if item.is_playable() && menu_button(ui, icon::DOWNLOAD_SIMPLE, "Download to this PC").clicked() {
        cx.offline.add(std::slice::from_ref(item));
    }
    artwork::menu(ui, cx, item);
}

/// What a right-click on a title's banner or on the poster of its page offers.
pub fn picture_menu(response: &Response, cx: &mut Cx, item: &Item) {
    if cx.offline.is_online() {
        egui::Popup::context_menu(response).show(|ui| {
            ui.set_min_width(180.0);
            artwork::menu(ui, cx, item);
        });
    }
}

fn badges(ui: &Ui, item: &Item, art: Rect) {
    let corner = art.right_top() + vec2(-8.0, 8.0);
    if item.user_data.played {
        let c = corner + vec2(-11.0, 11.0);
        ui.painter().circle_filled(c, 11.0, theme::accent_deep());
        ui.painter().text(c, Align2::CENTER_CENTER, icon::CHECK, icon_font(13.0, false), Color32::WHITE);
    } else if let Some(n) = item.user_data.unplayed_item_count.filter(|n| *n > 0) {
        let galley =
            ui.painter().layout_no_wrap(n.to_string(), font(11.5, Weight::SemiBold), Color32::WHITE);
        let size = vec2((galley.size().x + 14.0).max(22.0), 22.0);
        let r = Rect::from_min_size(corner - vec2(size.x, 0.0), size);
        ui.painter().rect_filled(r, 11.0, theme::accent_deep());
        ui.painter().galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
    }
}

pub fn progress_bar(ui: &Ui, art: Rect, progress: f32) {
    let track = Rect::from_min_max(
        pos2(art.min.x + 8.0, art.max.y - 12.0),
        pos2(art.max.x - 8.0, art.max.y - 8.0),
    );
    ui.painter().rect_filled(track, 2.0, Color32::from_black_alpha(170));
    let done = Rect::from_min_size(track.min, vec2(track.width() * progress, track.height()));
    ui.painter().rect_filled(done, 2.0, theme::accent());
}

/// An icon followed by text, for buttons and labels. The icon gets its own font,
/// because Inter has different glyphs at some of the icon codepoints.
pub fn icon_text(glyph: &str, text: &str, size: f32, weight: Weight) -> LayoutJob {
    let mut job = LayoutJob::default();
    // PLACEHOLDER takes on the colour of the widget it is placed in.
    let color = Color32::PLACEHOLDER;
    let format = |font| TextFormat { valign: egui::Align::Center, ..TextFormat::simple(font, color) };
    if !glyph.is_empty() {
        job.append(glyph, 0.0, format(icon_font(size * 1.2, false)));
    }
    job.append(text, if glyph.is_empty() { 0.0 } else { size * 0.55 }, format(font(size, weight)));
    job
}

pub fn section_title(ui: &mut Ui, text: &str) {
    ui.label(egui::RichText::new(text).font(font(18.0, Weight::SemiBold)).color(theme::TEXT));
}

/// A titled, horizontally scrolling row that reaches the window's edge.
pub fn row(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    any_row(ui, title, false, content);
}

/// A row whose title can be clicked for more. Returns whether it was.
pub fn row_with_more(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) -> bool {
    any_row(ui, title, true, content)
}

fn any_row(ui: &mut Ui, title: &str, has_more: bool, content: impl FnOnce(&mut Ui)) -> bool {
    let mut more = false;
    ui.add_space(14.0);
    let id = ui.scope_id().with(("row", title));
    let mut scroll = 0.0;
    ui.horizontal(|ui| {
        ui.add_space(PAGE_MARGIN);
        if has_more {
            more = title_link(ui, title);
        } else {
            section_title(ui, title);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_space(PAGE_MARGIN);
            let step = (ui.ctx().content_rect().width() * 0.6).max(300.0);
            if round_button(ui, icon::CARET_RIGHT, "Scroll right", 30.0, false, Sense::CLICK).clicked() {
                scroll = -step;
            }
            if round_button(ui, icon::CARET_LEFT, "Scroll left", 30.0, false, Sense::CLICK).clicked() {
                scroll = step;
            }
        });
    });
    let top = ui.min_rect().bottom() - 40.0;
    let area = egui::ScrollArea::horizontal()
        .id_salt(id)
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(ui, |ui| {
            if scroll != 0.0 {
                ui.scroll_with_delta(vec2(scroll, 0.0));
            }
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                ui.add_space(PAGE_MARGIN);
                content(ui);
                ui.add_space(PAGE_MARGIN);
            });
        });
    let bottom = area.inner_rect.min.y + area.content_size.y;
    couch::show_row(ui, area.inner_rect.with_min_y(top).with_max_y(bottom));
    more
}

/// A row's title with "See all" next to it, both one button.
pub fn title_link(ui: &mut Ui, title: &str) -> bool {
    let name = ui.painter().layout_no_wrap(title.to_owned(), font(18.0, Weight::SemiBold), theme::TEXT);
    let all = icon_text("", "See all", 13.0, Weight::Medium);
    let all = ui.painter().layout_job(all);
    let size = vec2(name.size().x + all.size().x + 32.0, name.size().y.max(28.0));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("See all of {title}")));
    let lit = response.hovered() || response.has_focus();
    let color = if lit { theme::accent() } else { theme::MUTED };
    let (name_w, middle) = (name.size().x, rect.center().y);
    ui.painter().galley(pos2(rect.min.x, middle - name.size().y / 2.0), name, theme::TEXT);
    let at = pos2(rect.min.x + name_w + 14.0, middle - all.size().y / 2.0 + 1.0);
    let end = at.x + all.size().x + 4.0;
    ui.painter().galley(at, all, color);
    ui.painter().text(pos2(end, middle + 1.0), Align2::LEFT_CENTER, icon::CARET_RIGHT, icon_font(13.0, false), color);
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

pub fn card_row(ui: &mut Ui, cx: &mut Cx, title: &str, items: &[Item], shape: Option<CardShape>) {
    if items.is_empty() {
        return;
    }
    let shape = shape.unwrap_or_else(|| CardShape::for_item(&items[0]));
    let width = shape.row_width(cx.settings.look.card_size);
    row(ui, title, |ui| {
        for item in items {
            ui.push_id(&item.id, |ui| card(ui, cx, item, shape, width));
        }
    });
}

/// A titled block of cards that wraps onto as many lines as it needs.
pub fn card_grid(ui: &mut Ui, cx: &mut Cx, title: &str, items: &[Item], shape: CardShape) {
    if items.is_empty() {
        return;
    }
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.add_space(PAGE_MARGIN);
        section_title(ui, title);
    });
    ui.add_space(4.0);
    let gap = 18.0;
    let card_w = shape.row_width(cx.settings.look.card_size);
    let width = ui.available_width() - 2.0 * PAGE_MARGIN;
    let columns = ((width + gap) / (card_w + gap)).floor().max(1.0) as usize;
    for line in items.chunks(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(PAGE_MARGIN);
            for item in line {
                ui.push_id(&item.id, |ui| card(ui, cx, item, shape, card_w));
                ui.add_space(gap);
            }
        });
    }
}

/// Grey shapes in place of a row that is still loading.
pub fn skeleton_row(ui: &mut Ui, title: &str, shape: CardShape, size: CardSize) {
    row(ui, title, |ui| {
        for _ in 0..8 {
            let w = shape.row_width(size);
            let (r, _) = ui.allocate_exact_size(vec2(w, w / shape.aspect() + CARD_TEXT), Sense::hover());
            let art = Rect::from_min_size(r.min, vec2(w, w / shape.aspect()));
            theme::card(ui, art, RADIUS as f32, false);
        }
    });
}

pub fn icon_button(ui: &mut Ui, glyph: &str, label: &str, size: f32) -> Response {
    icon_toggle(ui, glyph, label, size, false)
}

pub fn icon_toggle(ui: &mut Ui, glyph: &str, label: &str, size: f32, on: bool) -> Response {
    round_button(ui, glyph, label, size, on, Sense::click())
}

/// With `Sense::CLICK`, it is only for the mouse.
fn round_button(ui: &mut Ui, glyph: &str, label: &str, size: f32, on: bool, sense: Sense) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), sense);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let hover = ui.ctx().animate_bool_with_time(response.id, response.hovered() || response.has_focus(), 0.1);
    let bg = theme::surface().lerp_to_gamma(theme::surface_hover(), hover);
    ui.painter().circle(rect.center(), size / 2.0, bg, theme::outline());
    let color = if on { theme::accent() } else { theme::TEXT };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, glyph, icon_font(size * 0.48, on), color);
    response.on_hover_text(label).on_hover_cursor(CursorIcon::PointingHand)
}

/// Tabs, or a choice between a few words, side by side in one bar. Returns the chosen one.
pub fn segments<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)], height: f32) -> Option<Response> {
    let mut chosen = None;
    egui::Frame::new().fill(theme::surface()).stroke(theme::outline()).corner_radius(height / 2.0 + 4.0).inner_margin(4).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (option, name) in options {
                let on = value == option;
                let color = if on { Color32::WHITE } else { theme::MUTED };
                let galley = ui.painter().layout_no_wrap((*name).to_owned(), font(14.0, Weight::Medium), color);
                let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 32.0, height), Sense::click());
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, *name));
                if on || response.hovered() || response.has_focus() {
                    let fill = if on { theme::accent_deep() } else { theme::surface_hover() };
                    ui.painter().rect_filled(rect, height / 2.0, fill);
                }
                ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
                let response = response.on_hover_cursor(CursorIcon::PointingHand);
                if response.clicked() {
                    *value = *option;
                }
                if on {
                    chosen = Some(response);
                }
            }
        });
    });
    chosen
}

pub fn switch(ui: &mut Ui, on: &mut bool, title: &str) {
    let (rect, mut response) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, *on, title));
    let t = ui.ctx().animate_bool_responsive(response.id, *on);
    let fill = theme::surface_hover().lerp_to_gamma(theme::accent_deep(), t);
    ui.painter().rect_filled(rect, 12.0, fill);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            14.0,
            egui::Stroke::new(1.5, theme::accent()),
            egui::StrokeKind::Outside,
        );
    }
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
    ui.painter().circle_filled(pos2(x, rect.center().y), 9.0, Color32::WHITE);
    response.on_hover_cursor(CursorIcon::PointingHand);
}

pub fn primary_button(ui: &mut Ui, glyph: &str, text: &str) -> Response {
    let mut text = icon_text(glyph, text, 15.0, Weight::SemiBold);
    for section in &mut text.sections {
        section.format.color = Color32::WHITE;
    }
    let button = egui::Button::new(text).fill(theme::accent_deep()).corner_radius(10).min_size(vec2(0.0, 44.0));
    let response = ui.add(button).on_hover_cursor(CursorIcon::PointingHand);
    couch::start_here(&response);
    response
}

/// Someone in a row of cast and crew, with a round picture.
pub fn person_card(ui: &mut Ui, cx: &mut Cx, image: Option<&ImageRef>, name: &str, role: &str, sense: Sense) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(112.0, 160.0), sense);
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let face = Rect::from_min_size(rect.min + vec2(6.0, 0.0), vec2(100.0, 100.0));
    cover_image(ui, cx, face, image, 50, icon::USER);
    let center = |y: f32, font, color, text: &str| {
        let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width());
        let galley = ui.painter().layout_job(job);
        let x = rect.center().x - galley.size().x / 2.0;
        ui.painter().galley(pos2(x, y), galley, color);
    };
    center(rect.min.y + 110.0, font(13.0, Weight::Medium), theme::TEXT, name);
    center(rect.min.y + 130.0, font(12.0, Weight::Regular), theme::MUTED, role);
    if !sense.interactive() {
        return response;
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    couch::has_outline(&response);
    if response.hovered() || response.has_focus() {
        ui.painter().circle_stroke(face.center(), 50.0, egui::Stroke::new(2.0, theme::accent()));
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// As high as `primary_button`, for what is next to it.
pub fn second_button(ui: &mut Ui, glyph: &str, text: &str) -> Response {
    let text = icon_text(glyph, text, 15.0, Weight::Medium);
    let button = egui::Button::new(text).corner_radius(10).min_size(vec2(0.0, 44.0));
    ui.add(button).on_hover_cursor(CursorIcon::PointingHand)
}

pub fn pill(ui: &mut Ui, text: &str) {
    egui::Frame::new()
        .fill(theme::surface())
        .stroke(theme::outline())
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).font(font(12.0, Weight::Medium)).color(theme::MUTED));
        });
}

pub const IMDB_YELLOW: Color32 = Color32::from_rgb(245, 197, 24);

/// Rotten Tomatoes calls 60% and up fresh.
pub fn tomato_color(percent: u8) -> Color32 {
    if percent >= 60 { Color32::from_rgb(250, 92, 66) } else { Color32::from_rgb(120, 190, 70) }
}

/// The scores that are known, each a link where there is a page to open.
pub fn score_pills(ui: &mut Ui, found: &Scores, imdb_id: &str) {
    if found.imdb.is_none() && found.rotten_tomatoes.is_none() && found.audience.is_none() && found.problem.is_none() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(score) = found.imdb {
            let url = format!("https://www.imdb.com/title/{imdb_id}/");
            let pill = score_pill(ui, "IMDb", &format!("{score:.1}"), IMDB_YELLOW);
            linked(ui, pill, "Open on IMDb", (!imdb_id.is_empty()).then_some(url.as_str()));
        }
        let page = found.tomatoes_url.as_deref();
        if let Some(score) = found.rotten_tomatoes {
            let (color, word) = (tomato_color(score), if score >= 60 { "Fresh" } else { "Rotten" });
            let pill = score_pill(ui, "Rotten Tomatoes", &format!("{score}%"), color);
            linked(ui, pill, &format!("{word}, from critics"), page);
        }
        if let Some(score) = found.audience {
            let pill = score_pill(ui, "Audience", &format!("{score}%"), tomato_color(score));
            linked(ui, pill, "Viewers on Rotten Tomatoes", page);
        }
        if let Some(problem) = found.problem {
            ui.label(egui::RichText::new(problem).color(theme::WARN));
        }
    });
}

fn linked(ui: &Ui, pill: Response, hint: &str, url: Option<&str>) {
    let pill = pill.on_hover_text(hint);
    if let Some(url) = url
        && pill.on_hover_cursor(CursorIcon::PointingHand).clicked()
    {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

/// A score with the name of the site it comes from.
fn score_pill(ui: &mut Ui, site: &str, score: &str, color: Color32) -> egui::Response {
    let frame = egui::Frame::new().fill(theme::surface()).stroke(theme::outline()).corner_radius(8).inner_margin(egui::Margin::symmetric(10, 5));
    let inner = frame.show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 7.0;
        let label = |text: &str, color| {
            egui::Label::new(egui::RichText::new(text).font(font(13.5, Weight::Bold)).color(color)).selectable(false)
        };
        ui.add(label(site, color));
        ui.add(label(score, theme::TEXT));
    });
    inner.response.interact(Sense::click())
}

/// A centred message for empty lists and failures.
pub fn notice(ui: &mut Ui, glyph: &str, title: &str, detail: &str) {
    ui.add_space((ui.available_height() * 0.3).clamp(40.0, 240.0));
    ui.vertical_centered(|ui| {
        ui.label(egui::RichText::new(glyph).font(icon_font(44.0, false)).color(theme::MUTED));
        ui.label(egui::RichText::new(title).font(font(18.0, Weight::SemiBold)));
        ui.label(egui::RichText::new(detail).color(theme::MUTED));
    });
}

pub fn error_notice(ui: &mut Ui, error: &str) -> bool {
    notice(ui, icon::WARNING_CIRCLE, "Couldn't load this", error);
    ui.vertical_centered(|ui| ui.button("Try again").clicked()).inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_crops_the_longer_side() {
        let uv = cover_uv(vec2(200.0, 100.0), vec2(100.0, 100.0), 0.5);
        assert_eq!((uv.min.x, uv.max.x, uv.min.y, uv.max.y), (0.25, 0.75, 0.0, 1.0));
        let uv = cover_uv(vec2(100.0, 200.0), vec2(100.0, 100.0), 0.5);
        assert_eq!((uv.min.x, uv.max.x, uv.min.y, uv.max.y), (0.0, 1.0, 0.25, 0.75));
        let uv = cover_uv(vec2(100.0, 200.0), vec2(100.0, 100.0), 0.0);
        assert_eq!((uv.min.x, uv.max.x, uv.min.y, uv.max.y), (0.0, 1.0, 0.0, 0.5));
    }
}
