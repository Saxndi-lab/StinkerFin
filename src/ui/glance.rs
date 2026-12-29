//! What a title from Seerr is about, shown next to its poster while the mouse rests on it.

use egui::{Context, Rect, Sense, Vec2, vec2};
use egui_phosphor::regular as icon;

use super::requests::{score_line, title_facts, title_scores};
use super::theme::{self, Weight, font};
use super::widgets::{cover_image, text_block};
use super::Cx;
use crate::seerr::Title;
use crate::tasks::Load;
use crate::web::Scores;

/// How long the mouse rests on a poster until this shows, in seconds.
const REST: f64 = 1.0;
/// Sooner than that, so that everything is there by then, but not for every poster on the way.
const FETCH: f64 = 0.25;
const WIDTH: f32 = 440.0;
const GAP: f32 = 12.0;

#[derive(Default)]
pub struct Glance {
    title: Option<Title>,
    /// Where its poster is, if the mouse was on it while this frame was drawn.
    poster: Option<Rect>,
    since: f64,
    full: Load<Title>,
    scores: Load<Scores>,
}

impl Glance {
    /// The mouse is on this title's poster.
    pub fn rest_on(&mut self, ctx: &Context, title: &Title, poster: Rect) {
        let same = self.title.as_ref().is_some_and(|t| (t.id, t.media_type) == (title.id, title.media_type));
        if !same {
            *self = Self { title: Some(title.clone()), since: ctx.input(|i| i.time), ..Default::default() };
        }
        self.poster = Some(poster);
    }
}

/// Goes after the page, which says what the mouse is on.
pub fn show(ctx: &Context, cx: &mut Cx) {
    let Some(poster) = cx.glance.poster.take() else {
        if cx.glance.title.is_some() {
            *cx.glance = Glance::default();
        }
        return;
    };
    let now = ctx.input(|i| i.time);
    let busy = |i: &egui::InputState| i.pointer.any_down() || i.smooth_scroll_delta() != Vec2::ZERO;
    if ctx.input(busy) || egui::Popup::is_any_open(ctx) {
        cx.glance.since = now;
    }
    let rested = now - cx.glance.since;
    if let Some(left) = [FETCH, REST].into_iter().map(|at| at - rested).find(|left| *left > 0.0) {
        ctx.request_repaint_after_secs(left as f32);
    }
    if rested < FETCH {
        return;
    }
    let glance = &mut *cx.glance;
    let (Some(title), Some(seerr)) = (&mut glance.title, &cx.seerr.value) else { return };
    if glance.full.is_idle() {
        let (s, kind, id) = (seerr.clone(), title.media_type, title.id);
        glance.full.look_up(ctx, move || s.details(kind, id));
    }
    if glance.full.poll()
        && let Some(full) = &glance.full.value
    {
        *title = full.clone();
        let (s, title, key) = (seerr.clone(), full.clone(), cx.settings.omdb_key.clone());
        glance.scores.look_up(ctx, move || Ok(title_scores(&s, &title, &key)));
    }
    glance.scores.poll();
    if let Some(backdrop) = title.backdrop() {
        cx.images.get(ctx, cx.client, &backdrop, WIDTH * ctx.pixels_per_point());
    }
    if rested < REST {
        return;
    }

    let title = title.clone();
    let scores = glance.scores.value.clone();
    let failed = glance.full.error.is_some();
    let window = ctx.content_rect().shrink(GAP);
    let fits_right = poster.max.x + GAP + WIDTH <= window.max.x;
    let x = if fits_right { poster.max.x + GAP } else { poster.min.x - GAP - WIDTH };
    egui::Area::new(egui::Id::unique("glance").with((title.id, title.media_type)))
        .order(egui::Order::Tooltip)
        // The mouse stays on the poster, also where this has to cover it.
        .interactable(false)
        .constrain_to(window)
        .fixed_pos(egui::pos2(x, poster.min.y))
        .show(ctx, |ui| {
            let frame = egui::Frame::popup(ui.style()).inner_margin(0).corner_radius(14);
            frame.show(ui, |ui| {
                ui.set_width(WIDTH);
                ui.spacing_mut().item_spacing.y = 0.0;
                if let Some(backdrop) = title.backdrop() {
                    let (art, _) = ui.allocate_exact_size(vec2(WIDTH, WIDTH * 9.0 / 16.0), Sense::hover());
                    cover_image(ui, cx, art, Some(&backdrop), 14, icon::FILM_SLATE);
                }
                egui::Frame::new().inner_margin(egui::Margin::symmetric(18, 14)).show(ui, |ui| {
                    let width = WIDTH - 36.0;
                    ui.set_width(width);
                    let mut block = |rows, font, color, text: &str| {
                        let size = text_block(ui, ui.cursor().min, width, rows, font, color, text);
                        ui.allocate_space(vec2(width, size.y + 6.0));
                    };
                    block(2, font(19.0, Weight::Bold), theme::TEXT, title.name());
                    block(1, font(13.0, Weight::Medium), theme::MUTED, &title_facts(&title, scores.as_ref()));
                    score_line(ui, &title, scores.as_ref(), failed);
                    ui.add_space(8.0);
                    let overview = title.overview.as_deref().filter(|t| !t.trim().is_empty());
                    let (text, color) = overview.map_or(("No description", theme::MUTED), |t| (t, theme::TEXT));
                    let size = text_block(ui, ui.cursor().min, width, 6, font(13.5, Weight::Regular), color, text);
                    ui.allocate_space(vec2(width, size.y));
                });
            });
        });
}
