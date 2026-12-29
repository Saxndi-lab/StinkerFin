use egui::{ScrollArea, Ui};

use super::theme::{self, Weight, font};
use super::widgets::{PAGE_MARGIN, section_title, segments, switch};
use super::{Action, Cx, news};
use crate::couch;
use crate::discord::Status;
use crate::rtx::{self, GameHdr};
use crate::update::Step;

#[derive(Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Settings,
    PatchNotes,
}

/// `others` has the user and the server of each account that isn't in use.
pub fn ui(ui: &mut Ui, cx: &mut Cx, user: &str, server: &str, others: &[(String, String)]) {
    let before = cx.settings.clone();
    let tab_id = ui.scope_id().with("settings tab");
    let mut tab: Tab = ui.data(|d| d.get_temp(tab_id)).unwrap_or_default();
    let notes = tab == Tab::PatchNotes;
    ScrollArea::vertical().id_salt(("settings", notes)).auto_shrink(false).show(ui, |ui| {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(PAGE_MARGIN as i8, 24)).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(720.0));
            ui.heading("Settings");
            ui.add_space(8.0);
            segments(ui, &mut tab, &[(Tab::Settings, "Settings"), (Tab::PatchNotes, "Patch notes")], 34.0);
            ui.add_space(14.0);
            if notes {
                news::ui(ui);
                return;
            }

            section(ui, "Browsing", |ui| {
                let detail = "How far the mouse wheel and touchpad move a page. Higher helps in a large library.";
                setting(ui, "Scroll speed", detail, |ui| {
                    let slider = egui::Slider::new(&mut cx.settings.scroll_speed, 1.0..=8.0)
                        .step_by(0.5)
                        .custom_formatter(|v, _| format!("{v}×"))
                        .custom_parser(|t| t.trim().trim_end_matches(['×', 'x']).parse().ok());
                    let slider = ui.add(slider);
                    couch::moves_sideways(&slider);
                    if slider.changed() {
                        theme::set_scroll_speed(ui.ctx(), cx.settings.scroll_speed);
                    }
                });
                let removed = cx.settings.count_not_next(&cx.client.user_id);
                let detail = match removed {
                    0 => "Right-click a title in Next up to remove it. It comes back once you watch on.".to_owned(),
                    1 => "1 title is removed. It comes back once you watch on, or all at once here.".to_owned(),
                    n => format!("{n} titles are removed. They come back once you watch on, or all at once here."),
                };
                setting(ui, "Next up", &detail, |ui| {
                    if ui.add_enabled(removed > 0, egui::Button::new("Show all again")).clicked() {
                        cx.settings.restore_next(&cx.client.user_id);
                    }
                });
            });
            section(ui, "Video", |ui| {
                toggle(
                    ui,
                    &mut cx.settings.hardware_decoding,
                    "Hardware decoding",
                    "Uses the graphics card. Falls back to the processor for formats it can't decode.",
                );
                toggle(
                    ui,
                    &mut cx.settings.hdr_output,
                    "HDR output",
                    "Sends HDR to the screen when HDR is on in Windows. Otherwise HDR is converted to SDR.",
                );
                game_hdr(ui, cx);
            });
            section(ui, "Audio", |ui| {
                toggle(
                    ui,
                    &mut cx.settings.audio_passthrough,
                    "Pass sound through to a receiver",
                    "Sends Dolby and DTS unchanged over HDMI. Leave off for speakers and headphones.",
                );
                toggle(
                    ui,
                    &mut cx.settings.audio_exclusive,
                    "Exclusive audio",
                    "Bypasses the Windows mixer. Other apps are silent while something plays.",
                );
            });
            section(ui, "Playback", |ui| {
                toggle(
                    ui,
                    &mut cx.settings.autoplay_next,
                    "Play the next episode automatically",
                    "Continues with the next episode or track when one ends.",
                );
                setting(ui, "Subtitle size", "Applies to text subtitles.", |ui| {
                    let slider = egui::Slider::new(&mut cx.settings.subtitle_scale, 0.5..=2.0)
                        .step_by(0.1)
                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0));
                    couch::moves_sideways(&ui.add(slider));
                });
            });
            section(ui, "Couch mode", |ui| {
                toggle(
                    ui,
                    &mut cx.settings.couch,
                    "Start in couch mode",
                    "Full screen and larger, for a TV with a gamepad. F10 or the gamepad's Start button switch it.",
                );
            });
            section(ui, "Downloads to this PC", |ui| {
                let detail = "For new downloads. Leave empty for the app's own folder.";
                setting(ui, "Folder for videos", detail, |ui| {
                    let edit = egui::TextEdit::singleline(&mut cx.settings.download_folder);
                    ui.add(edit.hint_text(r"Such as D:\Videos").desired_width(300.0).margin(egui::Margin::symmetric(12, 9)));
                });
            });
            section(ui, "Discord", |ui| discord(ui, cx));
            section(ui, "Seerr", |ui| seerr(ui, cx));
            section(ui, "Scores", |ui| {
                let detail = "Adds Rotten Tomatoes scores your server doesn't have. Free, optional.";
                setting(ui, "OMDb key", detail, |ui| {
                    let key = &mut cx.settings.omdb_key;
                    let edit = egui::TextEdit::singleline(key).hint_text("8 characters").desired_width(190.0);
                    if ui.add(edit.margin(egui::Margin::symmetric(12, 9))).changed() {
                        key.retain(|c| c.is_ascii_alphanumeric());
                    }
                });
                ui.hyperlink("https://www.omdbapi.com/apikey.aspx");
                ui.add_space(4.0);
            });
            section(ui, "Updates", |ui| updates(ui, cx));
            section(ui, "Accounts", |ui| {
                setting(ui, user, &format!("{server}  ·  In use"), |ui| {
                    if ui.button("Sign out").clicked() {
                        cx.actions.push(Action::SignOut);
                    }
                });
                for (n, (user, server)) in others.iter().enumerate() {
                    ui.push_id(n, |ui| {
                        setting(ui, user, server, |ui| {
                            if ui.button("Remove").clicked() {
                                cx.actions.push(Action::ForgetAccount(n));
                            }
                            if ui.button("Switch").clicked() {
                                cx.actions.push(Action::UseAccount(n));
                            }
                        });
                    });
                }
                ui.add_space(4.0);
                if ui.button("Add account or server").clicked() {
                    cx.actions.push(Action::AddAccount);
                }
                ui.add_space(6.0);
            });
            let about = format!("{} {}  ·  Video by mpv and FFmpeg", crate::APP_NAME, env!("CARGO_PKG_VERSION"));
            ui.label(egui::RichText::new(about).small().color(theme::MUTED));
        });
    });
    ui.data_mut(|d| d.insert_temp(tab_id, tab));
    if *cx.settings != before {
        cx.actions.push(Action::SaveSettings);
    }
}

fn updates(ui: &mut Ui, cx: &mut Cx) {
    let detail = "Asks GitHub when the app starts, and twice a day. Nothing is downloaded or installed until you say so.";
    toggle(ui, &mut cx.settings.check_updates, "Tell me about updates", detail);
    let detail = "Only needed while the repository is private.";
    setting(ui, "GitHub token", detail, |ui| {
        let edit = egui::TextEdit::singleline(&mut cx.settings.update_token).password(true).desired_width(300.0);
        ui.add(edit.margin(egui::Margin::symmetric(12, 9)));
    });
    ui.horizontal(|ui| {
        let found = &cx.updates.found;
        if let Some((update, step)) = cx.updates.next() {
            let (button, note) = match step {
                Step::Downloading(done) => {
                    ui.colored_label(theme::accent(), format!("Downloading {:.0}%", done * 100.0));
                    return;
                }
                Step::Download => ("Download", "Only downloads it. You install it afterwards."),
                Step::Install => ("Install", "The app closes and opens again."),
            };
            if ui.button(format!("{button} {}", update.version)).clicked() {
                cx.actions.push(Action::Update);
            }
            ui.colored_label(theme::MUTED, note);
            return;
        }
        if ui.add_enabled(!found.is_loading(), egui::Button::new("Check now")).clicked() {
            cx.actions.push(Action::CheckForUpdate);
        }
        match (&found.value, &found.error) {
            _ if found.is_loading() => {
                ui.spinner();
            }
            (_, Some(e)) => {
                ui.colored_label(theme::WARN, e);
            }
            (Some(_), _) => {
                ui.colored_label(theme::MUTED, "You have the newest version.");
            }
            _ => {}
        }
    });
    ui.add_space(4.0);
}

pub const GAME_HDR_WAS_ON: &str = "NVIDIA's RTX HDR for games was on for StinkerFin and is now switched off. \
     Restart StinkerFin to see its real colors.";

/// Only for computers whose NVIDIA driver has it.
fn game_hdr(ui: &mut Ui, cx: &mut Cx) {
    let detail = match rtx::game_hdr() {
        None if cx.settings.no_game_hdr => return,
        Some(Ok(GameHdr::Missing)) => return,
        Some(Err(e)) => e,
        Some(Ok(GameHdr::SwitchedOff)) => GAME_HDR_WAS_ON,
        Some(Ok(GameHdr::Off)) if cx.settings.no_game_hdr => {
            "Keeps the driver from changing the colors of the library. It is off. Checked at every start."
        }
        _ => "Keeps the driver from changing the colors of the library. Checked at every start.",
    };
    toggle(ui, &mut cx.settings.no_game_hdr, "Keep NVIDIA's RTX HDR for games off", detail);
}

fn seerr(ui: &mut Ui, cx: &mut Cx) {
    let margin = egui::Margin::symmetric(12, 9);
    let mut changed = false;
    let mut enter = false;
    let mut field = |ui: &mut Ui, edit: egui::TextEdit| {
        let response = ui.add(edit.margin(margin).desired_width(300.0));
        changed |= response.changed();
        enter |= response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    };
    setting(ui, "Server address", "For requesting movies and shows.", |ui| {
        field(ui, egui::TextEdit::singleline(&mut cx.settings.seerr_address).hint_text("Such as 192.168.1.10:5055"));
    });
    setting(ui, "API key", "In Seerr, under Settings > General.", |ui| {
        field(ui, egui::TextEdit::singleline(&mut cx.settings.seerr_key).password(true));
    });
    let filled = cx.settings.has_seerr();
    ui.horizontal(|ui| {
        let connect = ui.add_enabled(filled && !cx.seerr.is_loading(), egui::Button::new("Connect")).clicked();
        if changed {
            cx.actions.push(Action::ForgetSeerr);
        } else if filled && (connect || enter) {
            cx.actions.push(Action::ConnectSeerr);
        }
        match (&cx.seerr.value, &cx.seerr.error) {
            _ if cx.seerr.is_loading() => {
                ui.spinner();
            }
            (Some(s), _) => {
                ui.colored_label(theme::accent(), format!("Connected to Seerr {}", s.version));
            }
            (None, Some(e)) => {
                ui.colored_label(theme::DANGER, e);
            }
            (None, None) => {}
        }
    });
    if filled {
        let detail = "Windows shows a notification while the app is open, or the next time it opens.";
        setting(ui, "Tell me when a request is ready", detail, |ui| {
            switch(ui, &mut cx.settings.tell_ready, "Tell me when a request is ready");
            if cfg!(windows) && cx.settings.tell_ready && ui.button("Show an example").clicked() {
                cx.actions.push(Action::TryNotice);
            }
        });
    }
    ui.add_space(4.0);
}

fn discord(ui: &mut Ui, cx: &mut Cx) {
    toggle(
        ui,
        &mut cx.settings.discord,
        "Show what I'm watching",
        "Friends see the title and how far in you are. Needs the Discord desktop app.",
    );
    if !cx.settings.discord {
        return;
    }
    let (color, text) = match &cx.discord {
        Status::Connected => (theme::accent(), "Connected to Discord".to_owned()),
        Status::Rejected(why) => (theme::DANGER, format!("Discord didn't accept the connection: {why}")),
        Status::Off | Status::Searching => (theme::MUTED, "Looking for the Discord app…".to_owned()),
    };
    ui.colored_label(color, text);
    ui.add_space(4.0);
}

fn section(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    section_title(ui, title);
    panel(ui, content);
    ui.add_space(14.0);
}

pub fn panel(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    egui::Frame::new().fill(theme::surface()).stroke(theme::outline()).corner_radius(12).inner_margin(egui::Margin::symmetric(20, 12)).show(
        ui,
        |ui| {
            ui.set_width(ui.available_width());
            // Buttons need to stand out from the panel, which has their usual colour.
            ui.visuals_mut().widgets.inactive.weak_bg_fill = theme::surface_hover();
            ui.visuals_mut().widgets.hovered.weak_bg_fill = theme::line();
            content(ui);
        },
    );
}

fn setting(ui: &mut Ui, title: &str, detail: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_height(52.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            control(ui);
            ui.add_space(12.0);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add_space(5.0);
                ui.label(egui::RichText::new(title).font(font(14.5, Weight::Medium)));
                ui.label(egui::RichText::new(detail).font(font(12.5, Weight::Regular)).color(theme::MUTED));
            });
        });
    });
}

fn toggle(ui: &mut Ui, on: &mut bool, title: &str, detail: &str) {
    setting(ui, title, detail, |ui| {
        switch(ui, on, title);
    });
}
