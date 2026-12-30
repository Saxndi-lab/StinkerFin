//! Finding a server and signing in.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use egui::{RichText, Ui, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font};
use super::widgets::{gradient, icon_text, logo, primary_button};
use crate::APP_NAME;
use crate::api::{AuthResult, Client, DiscoveredServer, ServerInfo, discover, is_exposed, unreachable};
use crate::config::Session;
use crate::tasks::Load;

enum QuickEvent {
    Code(String),
    Done(AuthResult),
    Failed(String),
}

struct Quick {
    events: Receiver<QuickEvent>,
    code: Option<String>,
    /// Dropping this stops the polling thread.
    _alive: Sender<()>,
}

pub struct Login {
    device_id: String,
    address: String,
    discovered: Load<Vec<DiscoveredServer>>,
    probe: Load<(String, ServerInfo)>,
    server: Option<(String, ServerInfo)>,
    user: String,
    password: String,
    login: Load<AuthResult>,
    quick: Option<Quick>,
    error: Option<String>,
    focus_next: bool,
    focus_password: bool,
    /// The user and the server of each account that is signed in already.
    accounts: Vec<(String, String)>,
    /// Who is in use while an account is added.
    back_to: Option<String>,
}

/// How the page ends.
pub enum Entry {
    New(Session),
    /// One of the accounts that are signed in already.
    Known(usize),
    Back,
}

impl Login {
    pub fn new(device_id: &str) -> Self {
        Self {
            device_id: device_id.to_owned(),
            address: String::new(),
            discovered: Load::default(),
            probe: Load::default(),
            server: None,
            user: String::new(),
            password: String::new(),
            login: Load::default(),
            quick: None,
            error: None,
            focus_next: true,
            focus_password: false,
            accounts: vec![],
            back_to: None,
        }
    }

    /// Offers these accounts, by their user and server.
    pub fn with_accounts(mut self, accounts: Vec<(String, String)>) -> Self {
        self.accounts = accounts;
        self
    }

    /// Lets the user go back to the account in use.
    pub fn with_way_back(mut self, user: String) -> Self {
        self.back_to = Some(user);
        self
    }

    pub fn with_error(mut self, error: String) -> Self {
        self.error = Some(error);
        self
    }

    /// Which part is shown: 0 for the server, 1 for signing in.
    pub fn step(&self) -> u64 {
        self.server.is_some() as u64
    }

    fn connect(&mut self, ctx: &egui::Context) {
        self.error = None;
        let (address, device) = (self.address.clone(), self.device_id.clone());
        self.probe.reload(ctx, move || Client::probe(&address, &device));
    }

    /// Draws the page and returns what to go on with.
    pub fn ui(&mut self, ui: &mut Ui) -> Option<Entry> {
        if self.discovered.is_idle() {
            self.discovered.reload(ui.ctx(), || Ok(discover()));
        }
        self.discovered.poll();
        if self.probe.poll() {
            self.error = self.probe.error.take();
            if let Some(found) = self.probe.value.take() {
                self.server = Some(found);
                self.focus_next = true;
            }
        }
        let mut auth = None;
        if self.login.poll() {
            self.error = self.login.error.take();
            auth = self.login.value.take();
        }
        if let Some(q) = &mut self.quick {
            let mut failed = None;
            while let Ok(event) = q.events.try_recv() {
                match event {
                    QuickEvent::Code(c) => q.code = Some(c),
                    QuickEvent::Done(a) => auth = Some(a),
                    QuickEvent::Failed(e) => failed = Some(e),
                }
            }
            if failed.is_some() {
                self.error = failed;
                self.quick = None;
            }
        }
        if let (Some(a), Some((base, info))) = (auth, &self.server) {
            let (server, user) = (&info.server_name, &a.user);
            return Some(Entry::New(Session::new(&self.device_id, base, server, &user.id, &user.name, &a.access_token)));
        }

        let area = ui.max_rect();
        let glow = egui::Color32::from_rgb(38, 26, 78);
        gradient(ui, area, [glow, theme::bg(), theme::bg(), theme::bg()]);
        let more = self.accounts.len() as f32 * 50.0;
        let height = if self.server.is_some() { 590.0 } else { 450.0 + more };
        let mut entry = None;
        ui.add_space(((area.height() - height) / 2.0).max(16.0));
        ui.vertical_centered(|ui| {
            logo(ui, 72.0);
            ui.add_space(4.0);
            ui.label(RichText::new(APP_NAME).font(font(30.0, Weight::Bold)));
            ui.add_space(10.0);
            egui::Frame::new().fill(theme::sidebar()).stroke(theme::outline()).corner_radius(16).inner_margin(28).show(ui, |ui| {
                ui.set_width(360.0);
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    if self.server.is_some() {
                        self.sign_in(ui);
                    } else {
                        entry = self.known_accounts(ui);
                        self.pick_server(ui);
                    }
                    if let Some(e) = &self.error {
                        ui.add_space(4.0);
                        ui.colored_label(theme::DANGER, e);
                    }
                    if let Some(user) = &self.back_to {
                        ui.add_space(4.0);
                        if ui.link(format!("Back to {user}")).clicked() {
                            entry = Some(Entry::Back);
                        }
                    }
                });
            });
        });
        entry
    }

    fn known_accounts(&self, ui: &mut Ui) -> Option<Entry> {
        if self.accounts.is_empty() {
            return None;
        }
        let mut entry = None;
        ui.label(RichText::new("Continue as").font(font(17.0, Weight::SemiBold)));
        for (n, (user, server)) in self.accounts.iter().enumerate() {
            let text = icon_text(icon::USER, &format!("{user}  ·  {server}"), 14.0, Weight::Medium);
            if ui.add(egui::Button::new(text).min_size(vec2(ui.available_width(), 40.0))).clicked() {
                entry = Some(Entry::Known(n));
            }
        }
        ui.add_space(10.0);
        entry
    }

    fn field(&mut self, ui: &mut Ui, which: usize, hint: &str) -> bool {
        let text = match which {
            0 => &mut self.address,
            1 => &mut self.user,
            _ => &mut self.password,
        };
        let r = ui.add(
            egui::TextEdit::singleline(text)
                .id_salt(which)
                .hint_text(hint)
                .password(which == 2)
                .margin(egui::Margin::symmetric(14, 11))
                .desired_width(f32::INFINITY),
        );
        if self.focus_next && which < 2 {
            self.focus_next = false;
            r.request_focus();
        }
        if which == 2 && std::mem::take(&mut self.focus_password) {
            r.request_focus();
        }
        r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
    }

    fn pick_server(&mut self, ui: &mut Ui) {
        ui.label(RichText::new("Connect to your server").font(font(17.0, Weight::SemiBold)));
        let mut go = self.field(ui, 0, "Address, such as 192.168.1.10 or media.example.com");
        let busy = self.probe.is_loading();
        ui.add_enabled_ui(!busy, |ui| {
            let label = if busy { "Connecting…" } else { "Connect" };
            go |= primary_button(ui, "", label).clicked();
        });
        let found = self.discovered.value.clone().unwrap_or_default();
        if !found.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("On your network").color(theme::MUTED));
            for s in found {
                let text = icon_text(icon::HARD_DRIVES, &format!("{}  ·  {}", s.name, s.address), 14.0, Weight::Medium);
                if ui.add(egui::Button::new(text).min_size(vec2(ui.available_width(), 40.0))).clicked() {
                    self.address = s.address;
                    go = true;
                }
            }
        } else if self.discovered.is_loading() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new("Looking for servers on your network").color(theme::MUTED));
            });
        }
        if go && !busy {
            self.connect(ui.ctx());
        }
    }

    fn sign_in(&mut self, ui: &mut Ui) {
        let Some((base, info)) = self.server.clone() else { return };
        ui.label(RichText::new(format!("Sign in to {}", info.server_name)).font(font(17.0, Weight::SemiBold)));
        ui.label(RichText::new(format!("{base}  ·  Jellyfin {}", info.version)).small().color(theme::MUTED));
        if is_exposed(&base) {
            let text = "This connection isn't encrypted. Others on the way could read your password.";
            ui.colored_label(theme::WARN, text);
        }
        let named = self.field(ui, 1, "User name");
        if named && self.password.is_empty() {
            self.focus_password = true;
        }
        let mut go = named && !self.password.is_empty();
        go |= self.field(ui, 2, "Password");
        let busy = self.login.is_loading();
        ui.add_enabled_ui(!busy && !self.user.is_empty(), |ui| {
            go |= primary_button(ui, "", if busy { "Signing in…" } else { "Sign in" }).clicked();
        });
        if go && !busy && !self.user.is_empty() {
            self.error = None;
            let client = Client::new(&base, &self.device_id);
            let (user, password) = (self.user.clone(), self.password.clone());
            self.login.reload(ui.ctx(), move || client.login(&user, &password));
        }

        ui.add_space(4.0);
        ui.separator();
        match &self.quick {
            None => {
                let text = icon_text(icon::LIGHTNING, "Use Quick Connect", 14.0, Weight::Medium);
                if ui.add(egui::Button::new(text).min_size(vec2(ui.available_width(), 40.0))).clicked() {
                    self.error = None;
                    self.quick = Some(start_quick(ui.ctx(), Client::new(&base, &self.device_id)));
                }
            }
            Some(q) => {
                let code = q.code.clone().unwrap_or_else(|| "······".into());
                ui.label(RichText::new(code).font(font(32.0, Weight::Bold)).color(theme::accent()));
                let text = "Enter this code in Jellyfin on a device where you're signed in, under your profile > Quick Connect.";
                ui.label(RichText::new(text).color(theme::MUTED));
            }
        }
        if ui.link("Use a different server").clicked() {
            self.server = None;
            self.quick = None;
            // An answer that is still on its way isn't for the next server.
            self.login = Load::default();
            self.error = None;
            self.focus_next = true;
        }
    }
}

fn start_quick(ctx: &egui::Context, client: Client) -> Quick {
    let (tx, events) = channel();
    let (alive, stop) = channel::<()>();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let send = |event| {
            let _ = tx.send(event);
            ctx.request_repaint();
        };
        let started = match client.quick_connect_start() {
            Ok(q) => q,
            Err(e) => return send(QuickEvent::Failed(e)),
        };
        send(QuickEvent::Code(started.code));
        let mut failures = 0;
        loop {
            // Ends when the page drops its half of the channel.
            if let Err(std::sync::mpsc::RecvTimeoutError::Disconnected) = stop.recv_timeout(Duration::from_secs(3)) {
                return;
            }
            match client.quick_connect_poll(&started.secret) {
                Ok(q) if q.authenticated => {
                    return send(match client.quick_connect_finish(&started.secret) {
                        Ok(a) => QuickEvent::Done(a),
                        Err(e) => QuickEvent::Failed(e),
                    });
                }
                Ok(_) => failures = 0,
                // The connection may come back while the code is still good.
                Err(e) if unreachable(&e) && failures < 10 => failures += 1,
                Err(_) => return send(QuickEvent::Failed("The code expired. Try again.".into())),
            }
        }
    });
    Quick { events, code: None, _alive: alive }
}
