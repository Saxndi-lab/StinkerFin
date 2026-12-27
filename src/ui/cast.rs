//! The list of devices to play on, and the bar that controls the chosen one.

use egui::{Align, CursorIcon, Layout, Rect, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font, icon_font};
use super::widgets::{PAGE_MARGIN, cover_image, error_notice, icon_button, icon_text, icon_toggle, notice, text_block};
use super::{Action, Cx};
use crate::api::MediaStream;
use crate::cast::{Cast, Command, Device, Status};
use crate::player::format_time;
use crate::tasks::Load;

#[derive(Default)]
pub struct Devices {
    list: Load<Vec<Device>>,
}

impl Devices {
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, active: Option<&Cast>) {
        self.list.poll();
        if self.list.is_idle() {
            self.search(ui, cx);
        }
        ui.add_space(26.0);
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            ui.label(egui::RichText::new("Cast to device").font(font(26.0, Weight::Bold)));
            ui.add_space(10.0);
            if self.list.is_loading() {
                ui.spinner();
            } else if icon_button(ui, icon::ARROW_CLOCKWISE, "Search again", 34.0).clicked() {
                self.search(ui, cx);
            }
        });
        ui.add_space(12.0);
        let Some(list) = &self.list.value else {
            if let Some(e) = self.list.error.clone()
                && error_notice(ui, &e)
            {
                self.list = Load::default();
            }
            return;
        };
        if list.is_empty() {
            let detail = "Turn on a Chromecast in your network, or open Jellyfin on another device and sign in there.";
            return notice(ui, icon::SCREENCAST, "No devices found", detail);
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for device in list {
                let on = active.is_some_and(|c| c.device.id == device.id);
                if device_row(ui, device, on) {
                    cx.actions.push(Action::Cast((!on).then(|| device.clone())));
                }
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(PAGE_MARGIN);
                let hint = if active.is_some() {
                    "Movies and shows you play now start on that device."
                } else {
                    "Choose a device, then play something. You can also switch to it from the player."
                };
                ui.label(egui::RichText::new(hint).color(theme::MUTED));
            });
        });
    }

    fn search(&mut self, ui: &Ui, cx: &Cx) {
        let client = cx.client.clone();
        self.list.reload(ui.ctx(), move || crate::cast::find(&client));
    }
}

fn device_row(ui: &mut Ui, device: &Device, on: bool) -> bool {
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), 68.0), Sense::hover());
    let rect = outer.shrink2(vec2(PAGE_MARGIN, 3.0));
    let response = ui.interact(rect, ui.scope_id().with(&device.id), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &device.name));
    let lit = response.hovered() || response.has_focus();
    ui.painter().rect_filled(rect, 12.0, if lit { theme::surface_hover() } else { theme::surface() });
    let glyph = if device.is_chromecast() { icon::SCREENCAST } else { icon::DEVICES };
    let color = if on { theme::accent() } else { theme::TEXT };
    let center = pos2(rect.min.x + 32.0, rect.center().y);
    ui.painter().text(center, egui::Align2::CENTER_CENTER, glyph, icon_font(24.0, on), color);
    let right = if on { 130.0 } else { 20.0 };
    let (x, width) = (rect.min.x + 62.0, rect.width() - 62.0 - right);
    text_block(ui, pos2(x, rect.min.y + 11.0), width, 1, font(15.0, Weight::SemiBold), color, &device.name);
    text_block(ui, pos2(x, rect.min.y + 33.0), width, 1, font(12.5, Weight::Regular), theme::MUTED, &device.detail);
    if on {
        let at = pos2(rect.max.x - 18.0, rect.center().y);
        ui.painter().text(at, egui::Align2::RIGHT_CENTER, "Disconnect", font(13.5, Weight::Medium), theme::MUTED);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// What the bar asks for beyond commands to the device.
pub enum Ask {
    Disconnect,
    /// Go on with the item on this computer.
    PlayHere,
}

/// Positions while the user drags a slider.
#[derive(Default)]
pub struct Bar {
    seek: Option<f64>,
    volume: Option<f64>,
}

impl Bar {
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, cast: &Cast) -> Option<Ask> {
        let frame = egui::Frame::new().fill(theme::sidebar()).inner_margin(egui::Margin::symmetric(18, 10));
        let panel = egui::Panel::bottom("cast").exact_size(88.0).resizable(false).show_separator_line(false);
        panel.frame(frame).show(ui, |ui| self.contents(ui, cx, cast)).inner
    }

    fn contents(&mut self, ui: &mut Ui, cx: &mut Cx, cast: &Cast) -> Option<Ask> {
        let s = cast.status();
        let area = ui.max_rect();
        let art = Rect::from_min_size(area.min, vec2(45.0, 68.0));
        let poster = s.item.as_ref().and_then(|i| i.poster());
        cover_image(ui, cx, art, poster.as_ref(), 6, icon::SCREENCAST);
        let (title, about) = match &s.item {
            _ if !s.ready => (format!("Connecting to {}…", cast.device.name), String::new()),
            _ if s.starting => (format!("Starting on {}…", cast.device.name), String::new()),
            Some(i) => (i.card_title().to_owned(), i.card_subtitle()),
            None => (format!("Connected to {}", cast.device.name), "Play something to see it there".into()),
        };
        let text = art.max.x + 14.0;
        let width = (area.width() * 0.28).max(120.0);
        text_block(ui, pos2(text, area.min.y + 4.0), width, 1, font(14.5, Weight::SemiBold), theme::TEXT, &title);
        text_block(ui, pos2(text, area.min.y + 25.0), width, 1, font(12.5, Weight::Regular), theme::MUTED, &about);
        if s.item.is_some() || s.starting {
            let on = format!("On {}", cast.device.name);
            text_block(ui, pos2(text, area.min.y + 45.0), width, 1, font(12.0, Weight::Medium), theme::accent(), &on);
        }

        let mut ask = None;
        let rest = Rect::from_min_max(pos2(text + width + 14.0, area.min.y), area.max);
        ui.scope_builder(egui::UiBuilder::new().max_rect(rest).layout(Layout::top_down(Align::Min)), |ui| {
            if s.item.is_some() {
                self.seek_bar(ui, cast, &s);
            } else {
                ui.add_space(20.0);
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if s.item.is_some() {
                    self.playback_buttons(ui, cast, &s);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if icon_button(ui, icon::X, "Disconnect", 36.0).clicked() {
                        ask = Some(Ask::Disconnect);
                    }
                    if s.item.is_some() {
                        if icon_button(ui, icon::MONITOR_PLAY, "Continue on this computer", 36.0).clicked() {
                            ask = Some(Ask::PlayHere);
                        }
                        tracks(ui, cast, &s);
                    }
                    self.volume(ui, cast, &s);
                });
            });
        });
        if !s.paused && s.item.is_some() {
            ui.ctx().request_repaint_after_secs(0.5);
        }
        ask
    }

    fn seek_bar(&mut self, ui: &mut Ui, cast: &Cast, s: &Status) {
        let shown = self.seek.unwrap_or_else(|| s.position());
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::click_and_drag());
        let clock = font(12.0, Weight::Medium);
        let y = rect.center().y;
        let painter = ui.painter();
        let left = painter.text(
            pos2(rect.min.x, y),
            egui::Align2::LEFT_CENTER,
            format_time(shown),
            clock.clone(),
            theme::MUTED,
        );
        let total = format_time(s.duration());
        let right = painter.text(pos2(rect.max.x, y), egui::Align2::RIGHT_CENTER, total, clock, theme::MUTED);
        let track = Rect::from_min_max(pos2(left.max.x + 12.0, y - 2.0), pos2(right.min.x - 12.0, y + 2.0));
        if s.duration() <= 0.0 {
            return;
        }
        let part = (shown / s.duration()).clamp(0.0, 1.0) as f32;
        slide(ui, track, part, response.hovered() || self.seek.is_some());
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        let at = response.interact_pointer_pos().map(|p| ((p.x - track.min.x) / track.width()).clamp(0.0, 1.0));
        if let Some(at) = at {
            self.seek = Some(at as f64 * s.duration());
        }
        if (response.drag_stopped() || response.clicked())
            && let Some(to) = self.seek.take()
        {
            cast.send(Command::Seek(to));
        }
        if !response.is_pointer_button_down_on() {
            self.seek = None;
        }
    }

    fn playback_buttons(&self, ui: &mut Ui, cast: &Cast, s: &Status) {
        let duration = s.duration();
        let seek = |by: f64| {
            let to = (s.position() + by).max(0.0);
            Command::Seek(if duration > 0.0 { to.min(duration - 1.0) } else { to })
        };
        let (glyph, label) = if s.paused { (icon::PLAY, "Play") } else { (icon::PAUSE, "Pause") };
        if icon_button(ui, glyph, label, 36.0).clicked() {
            cast.send(Command::Pause(!s.paused));
        }
        if icon_button(ui, icon::CLOCK_COUNTER_CLOCKWISE, "Back 10 seconds", 36.0).clicked() {
            cast.send(seek(-10.0));
        }
        if icon_button(ui, icon::CLOCK_CLOCKWISE, "Forward 10 seconds", 36.0).clicked() {
            cast.send(seek(10.0));
        }
        if s.item.as_ref().is_some_and(|i| matches!(i.kind.as_str(), "Episode" | "Audio")) {
            if icon_button(ui, icon::SKIP_BACK, "Previous", 36.0).clicked() {
                cast.send(Command::Previous);
            }
            if icon_button(ui, icon::SKIP_FORWARD, "Next", 36.0).clicked() {
                cast.send(Command::Next);
            }
        }
        if icon_button(ui, icon::STOP, "Stop", 36.0).clicked() {
            cast.send(Command::Stop);
        }
    }

    fn volume(&mut self, ui: &mut Ui, cast: &Cast, s: &Status) {
        let Some(level) = self.volume.or(s.volume) else { return };
        let (rect, response) = ui.allocate_exact_size(vec2(96.0, 28.0), Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::slider(true, level, "Volume"));
        let track = Rect::from_center_size(rect.center(), vec2(80.0, 4.0));
        slide(ui, track, (level / 100.0) as f32, response.hovered());
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if let Some(p) = response.interact_pointer_pos() {
            self.volume = Some(((p.x - track.min.x) / track.width()).clamp(0.0, 1.0) as f64 * 100.0);
        }
        if (response.drag_stopped() || response.clicked())
            && let Some(to) = self.volume.take()
        {
            cast.send(Command::Volume(to));
        }
        if !response.is_pointer_button_down_on() {
            self.volume = None;
        }
        let glyph = if level < 1.0 { icon::SPEAKER_X } else { icon::SPEAKER_HIGH };
        ui.label(egui::RichText::new(glyph).font(icon_font(18.0, false)).color(theme::MUTED));
    }
}

fn slide(ui: &Ui, track: Rect, part: f32, lit: bool) {
    let x = track.min.x + track.width() * part;
    ui.painter().rect_filled(track, 2.0, theme::line());
    ui.painter().rect_filled(Rect::from_min_max(track.min, pos2(x, track.max.y)), 2.0, theme::accent());
    ui.painter().circle_filled(pos2(x, track.center().y), if lit { 7.0 } else { 5.0 }, theme::TEXT);
}

/// Audio and subtitles of what is playing.
fn tracks(ui: &mut Ui, cast: &Cast, s: &Status) {
    let streams = s.item.iter().flat_map(|i| i.media_sources.first()).flat_map(|m| &m.media_streams);
    let of = |kind: &str| streams.clone().filter(|m| m.kind == kind).collect::<Vec<&MediaStream>>();
    let (audio, subtitles) = (of("Audio"), of("Subtitle"));
    if audio.len() < 2 && subtitles.is_empty() {
        return;
    }
    let button = icon_toggle(ui, icon::SUBTITLES, "Audio and subtitles", 36.0, false);
    egui::Popup::menu(&button).show(|ui| {
        ui.set_min_width(240.0);
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            let pick = |ui: &mut Ui, on: bool, label: &str| {
                let text = icon_text(if on { icon::CHECK } else { icon::DOT_OUTLINE }, label, 14.0, Weight::Medium);
                ui.add(egui::Button::new(text).frame_when_inactive(false)).clicked()
            };
            let name = |m: &MediaStream| m.display_title.clone().unwrap_or_else(|| format!("Track {}", m.index));
            if audio.len() > 1 {
                ui.label(egui::RichText::new("Audio").color(theme::MUTED));
                for m in &audio {
                    if pick(ui, s.audio == Some(m.index), &name(m)) {
                        cast.send(Command::Audio(m.index));
                    }
                }
            }
            if !subtitles.is_empty() {
                ui.label(egui::RichText::new("Subtitles").color(theme::MUTED));
                if pick(ui, s.subtitle.is_none_or(|i| i < 0), "Off") {
                    cast.send(Command::Subtitle(-1));
                }
                for m in &subtitles {
                    if pick(ui, s.subtitle == Some(m.index), &name(m)) {
                        cast.send(Command::Subtitle(m.index));
                    }
                }
            }
        });
    });
}
