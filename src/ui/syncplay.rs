//! Groups for watching together.

use egui::{CursorIcon, Sense, Ui, pos2, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font, icon_font};
use super::widgets::{PAGE_MARGIN, error_notice, icon_text, primary_button, section_title, text_block};
use super::{Action, Cx};
use crate::syncplay::{self, Group, SyncPlay};
use crate::tasks::Load;

const EVERY: f64 = 4.0;

#[derive(Default)]
pub struct Groups {
    list: Load<Vec<Group>>,
    asked_at: f64,
    name: Option<String>,
}

impl Groups {
    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx, user: &str, active: Option<&SyncPlay>) {
        ui.add_space(26.0);
        let line = |ui: &mut Ui, text: egui::RichText| {
            ui.horizontal(|ui| {
                ui.add_space(PAGE_MARGIN);
                ui.label(text);
            });
        };
        line(ui, egui::RichText::new("SyncPlay").font(font(26.0, Weight::Bold)));
        let what = "Watch the same thing at the same time as others on your server.";
        line(ui, egui::RichText::new(what).color(theme::MUTED));
        ui.add_space(16.0);
        match active.map(|s| (s, s.group())) {
            Some((sync, Some(group))) => in_group(ui, cx, sync, group),
            Some((_, None)) => {
                ui.horizontal(|ui| {
                    ui.add_space(PAGE_MARGIN);
                    ui.spinner();
                    ui.label("Joining…");
                });
            }
            None => self.choose(ui, cx, user),
        }
    }

    fn choose(&mut self, ui: &mut Ui, cx: &mut Cx, user: &str) {
        let now = ui.input(|i| i.time);
        self.list.poll();
        if self.list.is_idle() || (!self.list.is_loading() && now - self.asked_at >= EVERY) {
            self.asked_at = now;
            let client = cx.client.clone();
            self.list.reload(ui.ctx(), move || syncplay::groups(&client));
        }
        ui.ctx().request_repaint_after_secs(EVERY as f32);

        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            let name = self.name.get_or_insert_with(|| format!("{user}'s group"));
            let field = egui::TextEdit::singleline(name).hint_text("Name of the group").desired_width(280.0);
            ui.add(field.margin(egui::Margin::symmetric(12, 12)));
            let wanted = name.trim().to_owned();
            let button = ui.add_enabled_ui(!wanted.is_empty(), |ui| primary_button(ui, icon::PLUS, "Start a group"));
            if button.inner.clicked() {
                cx.actions.push(Action::StartGroup(wanted));
            }
        });
        ui.add_space(22.0);
        let list = match (&self.list.value, &self.list.error) {
            (_, Some(e)) if e.contains("permission") => {
                let why = "Your account isn't allowed to use SyncPlay. The server's administrator can change that.";
                return line(ui, why);
            }
            (Some(list), _) => list,
            (None, Some(e)) => {
                if error_notice(ui, &e.clone()) {
                    self.list = Load::default();
                }
                return;
            }
            (None, None) => return,
        };
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            section_title(ui, "Open groups");
        });
        if list.is_empty() {
            return line(ui, "Nobody has started a group yet.");
        }
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for group in list {
                if group_row(ui, group) {
                    cx.actions.push(Action::JoinGroup(group.group_id.clone()));
                }
            }
        });
    }
}

fn line(ui: &mut Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(PAGE_MARGIN);
        ui.label(egui::RichText::new(text).color(theme::MUTED));
    });
}

fn group_row(ui: &mut Ui, group: &Group) -> bool {
    let (outer, _) = ui.allocate_exact_size(vec2(ui.available_width(), 68.0), Sense::hover());
    let rect = outer.shrink2(vec2(PAGE_MARGIN, 3.0));
    let response = ui.interact(rect, ui.scope_id().with(&group.group_id), Sense::click());
    let label = format!("Join {}", group.group_name);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let lit = response.hovered() || response.has_focus();
    ui.painter().rect_filled(rect, 12.0, if lit { theme::surface_hover() } else { theme::surface() });
    let center = pos2(rect.min.x + 32.0, rect.center().y);
    ui.painter().text(center, egui::Align2::CENTER_CENTER, icon::USERS_THREE, icon_font(24.0, false), theme::TEXT);
    let (x, width) = (rect.min.x + 62.0, rect.width() - 140.0);
    text_block(ui, pos2(x, rect.min.y + 11.0), width, 1, font(15.0, Weight::SemiBold), theme::TEXT, &group.group_name);
    let mut about = group.participants.join(", ");
    match group.state.as_str() {
        "Playing" => about.push_str("  ·  Playing"),
        "Paused" | "Waiting" => about.push_str("  ·  Paused"),
        _ => {}
    }
    text_block(ui, pos2(x, rect.min.y + 33.0), width, 1, font(12.5, Weight::Regular), theme::MUTED, &about);
    let at = pos2(rect.max.x - 18.0, rect.center().y);
    ui.painter().text(at, egui::Align2::RIGHT_CENTER, "Join", font(14.0, Weight::SemiBold), theme::accent());
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn in_group(ui: &mut Ui, cx: &mut Cx, sync: &SyncPlay, group: &Group) {
    egui::Frame::new()
        .outer_margin(egui::Margin::symmetric(PAGE_MARGIN as i8, 0))
        .inner_margin(egui::Margin::same(22))
        .corner_radius(14)
        .fill(theme::surface())
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(&group.group_name).font(font(20.0, Weight::Bold)));
            ui.add_space(6.0);
            for name in &group.participants {
                ui.label(icon_text(icon::USER, name, 14.0, Weight::Medium));
            }
            ui.add_space(10.0);
            let hint = if sync.can_come_back() {
                "The group is watching without you."
            } else {
                "Play a movie or show, and it starts for everyone in the group."
            };
            ui.label(egui::RichText::new(hint).color(theme::MUTED));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if sync.can_come_back() && primary_button(ui, icon::PLAY, "Watch with the group").clicked() {
                    cx.actions.push(Action::RejoinPlayback);
                }
                let leave = egui::Button::new(icon_text(icon::SIGN_OUT, "Leave the group", 15.0, Weight::Medium));
                if ui.add(leave.corner_radius(10).min_size(vec2(0.0, 44.0))).clicked() {
                    cx.actions.push(Action::LeaveGroup);
                }
            });
        });
}
