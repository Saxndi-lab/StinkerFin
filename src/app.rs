//! Ties the pages, the player and the saved state together.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Align2, Color32, CursorIcon, Key, PointerButton, Rect, Response, Sense, Ui, vec2};
use egui_phosphor::regular as icon;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::api::{Client, unreachable, Item, TrackChoice};
use crate::cast::{self, Cast};
use crate::config::{Config, Session, Settings};
use crate::couch::{self, Couch};
use crate::discord::Discord;
use crate::images::Images;
use crate::offline::Offline;
use crate::player::{Outcome, Player, Together};
use crate::rtx::{self, GameHdr};
use crate::seerr::Seerr;
use crate::syncplay::{Do, SyncPlay};
use crate::tasks::{self, Load};
use crate::ui::artwork::Artwork;
use crate::ui::browse::{Home, Library, Search};
use crate::ui::cast::{Ask, Bar, Devices};
use crate::ui::detail::Detail;
use crate::ui::downloads::Downloads;
use crate::ui::login::{Entry, Login};
use crate::ui::offline::OnThisPc;
use crate::ui::person::Person;
use crate::ui::facts::Facts;
use crate::ui::glance::{self, Glance};
use crate::ui::requests::{Requests, ShelfPage, TitlePage};
use crate::ui::syncplay::Groups;
use crate::ui::theme::{self, Weight, font, icon_font};
use crate::ui::widgets::{icon_button, icon_text, logo};
use crate::ui::{Action, Cx, look, settings};
use crate::start;
use crate::notify::{Notice, Watcher};
use crate::trailer::{self, Trailer};
use crate::update::{self, Step, Updater};

const LOOK_AGAIN: Duration = Duration::from_secs(20);
const SAVE_AFTER: Duration = Duration::from_secs(1);

enum Page {
    Home,
    Search(Box<Search>),
    Library(Box<Library>),
    Artwork(Box<Artwork>),
    Detail(Box<Detail>),
    Person(Box<Person>),
    Requests(Box<Requests>),
    Title(Box<TitlePage>),
    Shelf(Box<ShelfPage>),
    Downloads(Box<Downloads>),
    OnThisPc(Box<OnThisPc>),
    Devices(Box<Devices>),
    Groups(Box<Groups>),
    Settings,
}

struct SignedIn {
    client: Arc<Client>,
    offline: Arc<Offline>,
    /// When the server was last asked whether it is back.
    asked: Instant,
    user: String,
    server: String,
    views: Load<Vec<Item>>,
    home: Home,
    /// Each page has a number, so its scroll position is its own.
    stack: Vec<(u64, Page)>,
    next_page: u64,
    /// Results of changes made on the server, such as "watched".
    changes: Vec<Load<()>>,
    /// A trailer the user wants to see, while it is looked for.
    trailer: Load<Trailer>,
}

enum Screen {
    Login(Box<Login>),
    Main(Box<SignedIn>),
}

pub struct App {
    config: Config,
    images: Images,
    screen: Screen,
    player: Option<Player>,
    cast: Option<Cast>,
    cast_bar: Bar,
    sync: Option<SyncPlay>,
    discord: Discord,
    seerr: Load<Arc<Seerr>>,
    updates: Updater,
    watcher: Watcher,
    couch: Couch,
    window: i64,
    /// The colour that the title bar has now, if not the usual one.
    title_bar: Option<u32>,
    toast: Option<(String, f64)>,
    glance: Glance,
    facts: Facts,
    /// What the driver says about its HDR for games.
    game_hdr: Load<GameHdr>,
    first_frame: bool,
    /// When the settings were last changed, until they are in the file.
    unsaved: Option<Instant>,
}

/// The page to sign in on, with the accounts that still are.
fn login(config: &Config) -> Login {
    Login::new(&config.next_device()).with_accounts(accounts(config))
}

/// The user and the server of each account that isn't in use.
fn accounts(config: &Config) -> Vec<(String, String)> {
    config.others.iter().map(|s| (s.user_name.clone(), s.server_name.clone())).collect()
}

fn native_window(cc: &eframe::CreationContext<'_>) -> i64 {
    match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get() as i64,
        Ok(RawWindowHandle::Xlib(h)) => h.window as i64,
        Ok(RawWindowHandle::Xcb(h)) => h.window.get() as i64,
        _ => 0,
    }
}

/// Gives the title bar a colour, or the usual one. Windows 10 doesn't know this and ignores it.
fn colour_title_bar(window: i64, colour: Option<u32>) {
    #[cfg(windows)]
    // SAFETY: the value has the size that is passed along, and a wrong window only fails.
    unsafe {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT, DwmSetWindowAttribute};
        // Windows wants blue first.
        let colour = colour.map_or(DWMWA_COLOR_DEFAULT, |c| (c & 0xFF) << 16 | c & 0xFF00 | c >> 16);
        DwmSetWindowAttribute(window as _, DWMWA_CAPTION_COLOR as u32, (&raw const colour).cast(), 4);
    }
    #[cfg(not(windows))]
    let _ = (window, colour);
}

impl SignedIn {
    fn new(ctx: &egui::Context, client: Client, user: String, server: String, folder: &str) -> Self {
        let client = Arc::new(client);
        let c = client.clone();
        let mut home = Home::default();
        home.load(ctx, &client, &[]);
        Self {
            views: Load::start(ctx, move || c.views()),
            offline: Offline::open(ctx, client.clone(), folder),
            asked: Instant::now(),
            client,
            user,
            server,
            home,
            stack: vec![(0, Page::Home)],
            next_page: 1,
            changes: vec![],
            trailer: Load::default(),
        }
    }

    fn push(&mut self, page: Page) {
        self.stack.push((self.next_page, page));
        self.next_page += 1;
        if self.stack.len() > 30 {
            self.stack.remove(1);
        }
    }

    /// Switches to a page from the sidebar, dropping the history.
    fn go(&mut self, page: Page) {
        self.stack.truncate(1);
        if !matches!(page, Page::Home) {
            self.push(page);
        }
    }

    fn back(&mut self) {
        if self.stack.len() > 1 {
            self.stack.pop();
        }
    }

    fn views(&self) -> &[Item] {
        self.views.value.as_deref().unwrap_or(&[])
    }

    /// The server answered: brings what was watched here and there to the same state.
    fn connected(&mut self, ctx: &egui::Context) {
        let news = self.offline.has_unsent() || !self.offline.is_online();
        self.offline.set_online(true);
        let offline = self.offline.clone();
        let sync = Load::start(ctx, move || {
            // The next answer is a new chance.
            let _ = offline.sync();
            Ok(())
        });
        if news {
            // As a change, so the pages reload afterwards.
            self.changes.push(sync);
        }
    }

    /// Asks again for a server that couldn't be reached, and brings it up to date.
    fn look_for_server(&mut self, ctx: &egui::Context) {
        if self.asked.elapsed() < LOOK_AGAIN || self.views.is_loading() {
            return;
        }
        if !self.offline.is_online() || self.offline.has_unsent() {
            self.asked = Instant::now();
            let c = self.client.clone();
            self.views.reload(ctx, move || c.views());
        }
        ctx.request_repaint_after(LOOK_AGAIN);
    }

    /// Reloads everything that shows watch state.
    fn refresh(&mut self, ctx: &egui::Context) {
        let views = self.views().to_vec();
        self.home.load(ctx, &self.client, &views);
        for (_, page) in &mut self.stack {
            match page {
                Page::Library(p) => p.refresh(ctx, &self.client),
                Page::Detail(p) => p.refresh(ctx, &self.offline),
                Page::Person(p) => p.refresh(ctx, &self.client),
                Page::Search(p) => p.refresh(ctx, &self.client),
                Page::Home | Page::Settings | Page::Artwork(_) | Page::Requests(_) | Page::Title(_) | Page::Shelf(_) => {}
                Page::Downloads(_) | Page::OnThisPc(_) | Page::Devices(_) | Page::Groups(_) => {}
            }
        }
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let ctx = &cc.egui_ctx;
        theme::install(ctx);
        ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
        let config = Config::load();
        start::note("Settings loaded");
        update::tidy();
        theme::apply(ctx, &config.settings.look);
        theme::set_scroll_speed(ctx, config.settings.scroll_speed);
        let repaint = ctx.clone();
        let discord = Discord::new(move || repaint.request_repaint());
        discord.configure(config.settings.discord && !start::is_safe());
        let mut app = Self {
            screen: Screen::Login(Box::new(login(&config))),
            config,
            images: Images::new(ctx),
            player: None,
            cast: None,
            cast_bar: Bar::default(),
            sync: None,
            discord,
            seerr: Load::default(),
            updates: Updater::default(),
            watcher: Watcher::default(),
            couch: Couch::new(ctx),
            window: native_window(cc),
            title_bar: None,
            toast: None,
            glance: Glance::default(),
            facts: Facts::default(),
            game_hdr: Load::default(),
            first_frame: true,
            unsaved: None,
        };
        if app.config.settings.no_game_hdr && !start::is_safe() {
            app.game_hdr.reload(ctx, rtx::keep_game_hdr_off);
        }
        if app.config.settings.couch {
            app.couch.switch(ctx);
        }
        app.resume_session(ctx);
        app
    }

    fn resume_session(&mut self, ctx: &egui::Context) {
        if let Some(s) = &self.config.session
            && let Some(token) = s.token()
        {
            let client = Client::new(&s.server, self.config.device(s)).with_session(&s.user_id, &token);
            let folder = &self.config.settings.download_folder;
            let main = SignedIn::new(ctx, client, s.user_name.clone(), s.server_name.clone(), folder);
            self.screen = Screen::Main(Box::new(main));
            self.connect_seerr(ctx);
        }
    }

    fn connect_seerr(&mut self, ctx: &egui::Context) {
        self.seerr = Load::default();
        if let Screen::Main(main) = &self.screen
            && self.config.settings.has_seerr()
        {
            let s = &self.config.settings;
            let (address, key, user) = (s.seerr_address.clone(), s.seerr_key.clone(), main.client.user_id.clone());
            self.seerr = Load::start(ctx, move || Seerr::connect(&address, &key, &user).map(Arc::new));
        }
    }

    /// Ends everything that belongs to the account in use, which stays signed in.
    fn leave_account(&mut self) {
        if let Screen::Main(main) = &self.screen {
            main.offline.close();
        }
        self.cast = None;
        self.leave_group();
        self.seerr = Load::default();
        self.images.clear();
        self.screen = Screen::Login(Box::new(login(&self.config)));
    }

    fn sign_out(&mut self, tell_server: bool) {
        self.leave_account();
        let session = self.config.forget_session();
        self.config.save();
        if let Some(session) = session.filter(|_| tell_server) {
            self.end_sign_in(&session);
        }
        self.screen = Screen::Login(Box::new(login(&self.config)));
    }

    /// Tells the server that a sign-in isn't needed any more.
    fn end_sign_in(&self, session: &Session) {
        let Some(token) = session.token() else { return };
        let device = self.config.device(session);
        let client = Client::new(&session.server, device).with_session(&session.user_id, &token);
        tasks::spawn(move || {
            let _ = client.logout();
        });
    }

    fn use_account(&mut self, ctx: &egui::Context, session: Session) {
        self.leave_account();
        if let Some(old) = self.config.use_session(session) {
            self.end_sign_in(&old);
        }
        self.config.save();
        self.resume_session(ctx);
    }

    fn play(&mut self, ctx: &egui::Context, item: Item, start: Option<f64>, choice: TrackChoice) {
        if let Some(cast) = &self.cast {
            return cast.send(cast::Command::Play(Box::new(item), start, choice));
        }
        if let Some(sync) = &mut self.sync {
            return sync.play(item, start, choice);
        }
        self.open_player(ctx, item, start, choice);
    }

    fn open_player(&mut self, ctx: &egui::Context, item: Item, start: Option<f64>, choice: TrackChoice) {
        let Screen::Main(main) = &self.screen else { return };
        let offline = main.offline.clone();
        match Player::open(ctx, self.window, offline, self.config.settings.clone(), item, start, choice) {
            Ok(p) => {
                ctx.memory_mut(|m| m.stop_text_input());
                // The video has more use for the graphics card's memory.
                self.images.rest();
                self.player = Some(p);
            }
            Err(e) => self.show_toast(ctx, e),
        }
    }

    fn stop_player(&mut self, ctx: &egui::Context, exiting: bool) {
        let Some(player) = self.player.take() else { return };
        player.keep_choices(&mut self.config.settings);
        self.config.save();
        let reported = player.close(ctx);
        if exiting {
            reported.wait(Duration::from_secs(3));
        } else if let Screen::Main(main) = &mut self.screen {
            // Counts as a change, so pages reload once the server has the final position.
            main.changes.push(Load::start(ctx, move || {
                reported.wait(Duration::from_secs(20));
                Ok(())
            }));
        }
    }

    fn show_toast(&mut self, ctx: &egui::Context, text: String) {
        self.toast = Some((text, ctx.input(|i| i.time)));
    }

    fn apply(&mut self, ctx: &egui::Context, action: Action) {
        let Screen::Main(main) = &mut self.screen else { return };
        match action {
            Action::Open(item) => {
                let page = if item.kind == "Person" {
                    Page::Person(Box::new(Person::new(ctx, &main.client, item)))
                } else {
                    Page::Detail(Box::new(Detail::new(ctx, &main.offline, item)))
                };
                main.push(page);
            }
            Action::Play(item, start, choice) => self.play(ctx, item, start, choice),
            Action::Artwork(item) => main.push(Page::Artwork(Box::new(Artwork::new(*item)))),
            Action::NewArtwork(kind) => {
                main.refresh(ctx);
                self.show_toast(ctx, format!("{kind} changed"));
            }
            Action::Trailer(item) => {
                let (client, seerr) = (main.client.clone(), self.seerr.value.clone());
                main.trailer = Load::start(ctx, move || trailer::find(&client, seerr.as_ref(), &item));
            }
            Action::Favorite(id, on) => {
                let c = main.client.clone();
                main.changes.push(Load::start(ctx, move || c.set_favorite(&id, on)));
            }
            Action::Played(id, on) => {
                let c = main.client.clone();
                main.changes.push(Load::start(ctx, move || c.set_played(&id, on)));
            }
            Action::NotNext(item) => {
                self.config.settings.remove_from_next(&main.client.user_id, &item.id);
                self.config.save();
                let name = item.series_name.as_deref().unwrap_or(&item.name);
                self.show_toast(ctx, format!("{name} is no longer in Next up"));
            }
            Action::DownloadShow(id, unwatched) => {
                let offline = main.offline.clone();
                main.changes.push(Load::start(ctx, move || offline.add_show(&id, unwatched)));
            }
            Action::ShowOffline => main.go(Page::OnThisPc(Box::default())),
            Action::Cast(Some(_)) if self.sync.is_some() => {
                self.show_toast(ctx, "Leave the SyncPlay group first to cast to a device".into());
            }
            Action::StartGroup(_) | Action::JoinGroup(_) if self.cast.is_some() => {
                self.show_toast(ctx, "Disconnect the device first to use SyncPlay".into());
            }
            Action::StartGroup(name) => self.sync = Some(SyncPlay::create(ctx, main.client.clone(), &name)),
            Action::JoinGroup(id) => self.sync = Some(SyncPlay::join(ctx, main.client.clone(), &id)),
            Action::LeaveGroup => self.leave_group(),
            Action::RejoinPlayback => {
                if let Some(sync) = &mut self.sync {
                    sync.come_back();
                }
            }
            Action::Cast(device) => {
                self.cast = device.map(|d| Cast::connect(ctx, main.client.clone(), d));
            }
            Action::SaveSettings => {
                let s = &self.config.settings;
                main.offline.set_folder(&s.download_folder);
                self.discord.configure(s.discord);
                // A slider changes them with every frame, so once they stay as they are.
                self.unsaved = Some(Instant::now());
                ctx.request_repaint();
            }
            Action::CheckForUpdate => self.updates.check(ctx, &self.config.settings.update_token),
            Action::Update => match self.updates.go_on(ctx, &self.config.settings.update_token) {
                Ok(true) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Ok(false) => {}
                Err(e) => self.show_toast(ctx, e),
            },
            Action::OpenTitle(title) => main.push(Page::Title(Box::new(TitlePage::new(*title)))),
            Action::OpenShelf(shelf, filter) => main.push(Page::Shelf(Box::new(ShelfPage::new(shelf, filter)))),
            Action::Requested => {
                self.watcher.look_soon();
                main.home.reload_missing();
                for (_, page) in &mut main.stack {
                    match page {
                        Page::Requests(p) => p.reload(),
                        Page::Shelf(p) => p.reload(),
                        Page::Search(p) => p.forget_missing(),
                        _ => {}
                    }
                }
            }
            Action::ConnectSeerr => self.connect_seerr(ctx),
            Action::ForgetSeerr => self.seerr = Load::default(),
            Action::TryNotice => self.watcher.show(ctx, Notice::example(), None),
            Action::SignOut => self.sign_out(true),
            Action::AddAccount => {
                let user = main.user.clone();
                self.leave_account();
                let login = Login::new(&self.config.next_device()).with_way_back(user);
                self.screen = Screen::Login(Box::new(login));
            }
            Action::UseAccount(n) => {
                if let Some(session) = self.config.others.get(n).cloned() {
                    self.use_account(ctx, session);
                }
            }
            Action::ForgetAccount(n) => {
                if n < self.config.others.len() {
                    let session = self.config.others.remove(n);
                    self.config.save();
                    self.end_sign_in(&session);
                }
            }
        }
    }

    fn main_ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let Screen::Main(main) = &mut self.screen else { return };

        if main.views.poll() {
            main.asked = Instant::now();
            if main.views.error.as_deref().is_some_and(unreachable) {
                main.offline.set_online(false);
            }
            if main.views.error.is_none() {
                main.connected(&ctx);
                let views = main.views().to_vec();
                main.home.load_latest(&ctx, &main.client, &views);
            } else if main.views.error.as_deref().is_some_and(|e| e.contains("rejected the sign-in")) {
                self.sign_out(false);
                let login = login(&self.config);
                self.screen = Screen::Login(Box::new(login.with_error("Your sign-in expired. Sign in again.".into())));
                return;
            }
        }
        main.look_for_server(&ctx);
        self.seerr.poll();
        let trailer = if main.trailer.poll() { std::mem::take(&mut main.trailer) } else { Load::default() };
        let mut finished = false;
        let mut failed = None;
        main.changes.retain_mut(|c| {
            if !c.poll() {
                return true;
            }
            finished = true;
            failed = c.error.take().or(failed.take());
            false
        });
        if finished {
            main.refresh(&ctx);
        }

        let typing = ctx.text_edit_focused();
        let (back, search, reload) = ctx.input(|i| {
            (
                i.pointer.button_pressed(PointerButton::Extra1)
                    || i.key_pressed(Key::BrowserBack)
                    || i.key_pressed(Key::Escape)
                    || (!typing && i.key_pressed(Key::Backspace)),
                i.modifiers.command && i.key_pressed(Key::F) || i.key_pressed(Key::F3),
                i.key_pressed(Key::F5),
            )
        });
        if back && !egui::Popup::is_any_open(&ctx) {
            main.back();
        }
        if search && !matches!(main.stack.last(), Some((_, Page::Search(_)))) {
            main.go(Page::Search(Box::default()));
        }
        if reload {
            let c = main.client.clone();
            main.views.reload(&ctx, move || c.views());
            main.refresh(&ctx);
            for (_, page) in &mut main.stack {
                match page {
                    Page::Requests(p) => p.reload(),
                    Page::Shelf(p) => p.reload(),
                    _ => {}
                }
            }
            self.facts = Facts::default();
        }

        let (update, restyled, leave) = sidebar(ui, main, &mut self.config.settings, &self.updates, self.couch.on);

        let others = accounts(&self.config);
        let mut cx = Cx {
            client: &main.client,
            offline: &main.offline,
            images: &mut self.images,
            settings: &mut self.config.settings,
            discord: self.discord.status(),
            seerr: &self.seerr,
            updates: &self.updates,
            glance: &mut self.glance,
            facts: &mut self.facts,
            actions: vec![],
        };
        if update {
            cx.actions.push(Action::Update);
        }
        if reload && cx.seerr.value.is_none() && !cx.seerr.is_loading() && cx.settings.has_seerr() {
            cx.actions.push(Action::ConnectSeerr);
        }
        if restyled {
            cx.actions.push(Action::SaveSettings);
        }
        look::make_room(ui);
        let ask = self.cast.as_ref().and_then(|cast| self.cast_bar.ui(ui, &mut cx, cast));
        let deep = main.stack.len() > 2;
        let mut go_back = false;
        egui::CentralPanel::no_frame().frame(egui::Frame::new().fill(theme::bg())).show(ui, |ui| {
            let area = ui.max_rect();
            self.couch.set_content(area);
            let Some((id, page)) = main.stack.last_mut() else { return };
            let has_back = matches!(page, Page::Detail(_) | Page::Person(_) | Page::Artwork(_) | Page::Title(_) | Page::Shelf(_)) || deep;
            ui.push_id(*id, |ui| match page {
                Page::Home => main.home.ui(ui, &mut cx),
                Page::Search(p) => p.ui(ui, &mut cx),
                Page::Library(p) => p.ui(ui, &mut cx),
                Page::Detail(p) => p.ui(ui, &mut cx),
                Page::Person(p) => p.ui(ui, &mut cx),
                Page::Artwork(p) => p.ui(ui, &mut cx),
                Page::Requests(p) => p.ui(ui, &mut cx),
                Page::Title(p) => p.ui(ui, &mut cx),
                Page::Shelf(p) => p.ui(ui, &mut cx),
                Page::Downloads(p) => p.ui(ui, &mut cx),
                Page::OnThisPc(p) => p.ui(ui, &mut cx),
                Page::Devices(p) => p.ui(ui, &mut cx, self.cast.as_ref()),
                Page::Groups(p) => p.ui(ui, &mut cx, &main.user, self.sync.as_ref()),
                Page::Settings => settings::ui(ui, &mut cx, &main.user, &main.server, &others),
            });
            if has_back {
                let at = Rect::from_min_size(area.min + vec2(24.0, 18.0), vec2(40.0, 40.0));
                ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| {
                    let back = icon_button(ui, icon::ARROW_LEFT, "Back", 40.0);
                    couch::is_back(&back);
                    go_back = back.clicked();
                });
            }
        });
        glance::show(&ctx, &mut cx);
        let actions = cx.actions;
        if go_back {
            main.back();
        }
        for action in actions {
            self.apply(&ctx, action);
        }
        match ask {
            Some(Ask::Disconnect) => self.cast = None,
            Some(Ask::PlayHere) => self.take_back(&ctx),
            None => {}
        }
        match trailer.value {
            Some(Trailer::File(file)) => self.play(&ctx, *file, Some(0.0), TrackChoice::default()),
            Some(Trailer::Page(page)) => ctx.open_url(egui::OpenUrl::new_tab(page)),
            None => {}
        }
        if let Some(e) = trailer.error {
            self.show_toast(&ctx, e);
        }
        if let Some(e) = failed {
            self.show_toast(&ctx, e);
        }
        match leave {
            Some(Leave::Couch) => self.switch_couch(&ctx),
            Some(Leave::App) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            None => {}
        }
    }

    /// Says when something that was requested can be watched.
    fn watch_requests(&mut self, ctx: &egui::Context) {
        if let Some(item) = self.watcher.clicked() {
            self.apply(ctx, Action::Open(item));
        }
        let Screen::Main(main) = &self.screen else { return };
        let settings = &mut self.config.settings;
        if !settings.tell_ready {
            // Otherwise all that came in the meantime would be told once it is on again.
            settings.awaited = Default::default();
            return;
        }
        let Some(seerr) = &self.seerr.value else { return };
        let of = format!("{} {}", settings.seerr_address, main.client.user_id);
        let (changed, unseen) = self.watcher.tick(ctx, seerr, &of, &mut settings.awaited);
        if changed {
            self.config.save();
        }
        if let Some(text) = unseen {
            self.show_toast(ctx, format!("{text}."));
        }
    }

    fn switch_couch(&mut self, ctx: &egui::Context) {
        self.couch.switch(ctx);
        if self.couch.on {
            self.show_toast(ctx, "Couch mode. Press F10 or Start on the gamepad to leave.".into());
        }
    }

    /// Goes on here with what the device was playing.
    fn take_back(&mut self, ctx: &egui::Context) {
        let Some(cast) = self.cast.take() else { return };
        let s = cast.status();
        cast.send(cast::Command::Stop);
        if let Some(item) = s.item.as_deref() {
            self.play(ctx, item.clone(), Some(s.position()), TrackChoice::default());
        }
    }

    fn leave_group(&mut self) {
        if let Some(sync) = self.sync.take() {
            sync.leave();
        }
        if let Some(player) = &mut self.player {
            player.set_group(None);
        }
    }

    /// Lets the player do what the group does, and the other way round.
    fn follow_group(&mut self, ctx: &egui::Context) {
        let Some(sync) = &mut self.sync else { return };
        let wishes = self.player.as_mut().map(Player::take_wishes).unwrap_or_default();
        let todo = sync.tick(ctx, self.player.as_ref().map(Player::playback), wishes);
        let group = Some(Together { has_next: sync.has_next(), note: sync.note() });
        let choice = sync.choice.clone();
        for action in todo {
            match (action, &mut self.player) {
                (Do::Open(id, start), Some(p)) => p.open_other(ctx, id, start, choice.clone()),
                (Do::Open(id, start), None) => {
                    let item = Item { id, ..Default::default() };
                    self.open_player(ctx, item, Some(start), choice.clone());
                }
                (Do::Play, Some(p)) => p.set_paused(false),
                (Do::Pause, Some(p)) => p.set_paused(true),
                (Do::Jump(to), Some(p)) => p.jump(to),
                (Do::Speed(speed), Some(p)) => p.set_speed(speed),
                (Do::Close, _) => self.stop_player(ctx, false),
                (Do::Say(text), Some(p)) => p.say(text),
                (Do::Say(text), None) => self.show_toast(ctx, text),
                (Do::Left, _) => {
                    self.leave_group();
                    return;
                }
                _ => {}
            }
        }
        if let Some(player) = &mut self.player {
            player.set_group(group);
        }
    }

    /// Passes on what went wrong on the device.
    fn watch_cast(&mut self, ctx: &egui::Context) {
        let Some(cast) = &self.cast else { return };
        let closed = cast.closed();
        let news = closed.clone().or_else(|| cast.problem());
        if closed.is_some() {
            self.cast = None;
        }
        if let Some(news) = news {
            self.show_toast(ctx, news);
        }
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some((text, since)) = &self.toast else { return };
        let left = 6.0 - (ctx.input(|i| i.time) - since);
        if left <= 0.0 {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after_secs(left as f32);
        egui::Area::new(egui::Id::unique("toast"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -28.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme::surface_hover())
                    .corner_radius(12)
                    .inner_margin(egui::Margin::symmetric(20, 14))
                    .show(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.label(icon_text(icon::WARNING_CIRCLE, text, 14.0, Weight::Medium));
                    });
            });
    }
}

fn view_icon(view: &Item) -> &'static str {
    match view.collection_type.as_deref() {
        Some("movies") => icon::FILM_SLATE,
        Some("tvshows") => icon::TELEVISION,
        Some("music") => icon::MUSIC_NOTES,
        Some("boxsets") => icon::STACK,
        Some("playlists") => icon::PLAYLIST,
        _ => icon::FOLDER,
    }
}

/// What the sidebar offers besides pages.
enum Leave {
    /// Or enter it.
    Couch,
    App,
}

/// Returns whether the update was chosen, whether the look has changed, and whether to leave.
fn sidebar(
    ui: &mut Ui,
    main: &mut SignedIn,
    settings: &mut Settings,
    updates: &Updater,
    couch: bool,
) -> (bool, bool, Option<Leave>) {
    let has_seerr = settings.has_seerr();
    let mut update = false;
    let mut restyled = false;
    let mut leave = None;
    let compact = ui.available_width() < 980.0;
    let width = if compact { 68.0 } else { 212.0 };
    let frame = egui::Frame::new().fill(theme::sidebar()).inner_margin(egui::Margin::symmetric(10, 16));
    let panel = egui::Panel::left("sidebar").exact_size(width).resizable(false).show_separator_line(false).frame(frame);
    panel.show(ui, |ui| {
        let height = ui.available_height();
        // Only moves in a window that is too low for all of it.
        let list = egui::ScrollArea::vertical().id_salt("sidebar").auto_shrink(false);
        list.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let mut go = None;
            // The page opened from the sidebar decides what is highlighted.
            let current = main.stack.get(1).map_or(&main.stack[0].1, |p| &p.1);
            if !compact {
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    logo(ui, 26.0);
                    ui.label(egui::RichText::new(crate::APP_NAME).font(font(18.0, Weight::Bold)));
                });
                ui.add_space(12.0);
            }
            if nav(ui, icon::HOUSE, "Home", matches!(current, Page::Home), compact) {
                go = Some(Page::Home);
            }
            if nav(ui, icon::MAGNIFYING_GLASS, "Search", matches!(current, Page::Search(_)), compact) {
                go = Some(Page::Search(Box::default()));
            }
            let library = match current {
                Page::Library(l) => Some(l.view_id()),
                _ => None,
            };
            if nav(ui, icon::HEART, "Favorites", library == Some(None), compact) {
                go = Some(Page::Library(Box::new(Library::favorites())));
            }
            if has_seerr && nav(ui, icon::PLUS_CIRCLE, "Requests", matches!(current, Page::Requests(_) | Page::Shelf(_)), compact) {
                go = Some(Page::Requests(Box::default()));
            }
            let on = matches!(current, Page::Downloads(_));
            if has_seerr && nav(ui, icon::DOWNLOAD_SIMPLE, "Downloads", on, compact) {
                go = Some(Page::Downloads(Box::default()));
            }
            let label = match main.offline.overall() {
                Some(done) => format!("On this PC  ·  {:.0}%", (done * 100.0).floor()),
                None => "On this PC".into(),
            };
            if nav(ui, icon::HARD_DRIVES, &label, matches!(current, Page::OnThisPc(_)), compact) {
                go = Some(Page::OnThisPc(Box::default()));
            }
            ui.add_space(14.0);
            let settings_on = matches!(current, Page::Settings);
            let below = 236.0 + 46.0 * (updates.next().is_some() as u8 + couch as u8) as f32;
            let room = (height - ui.min_rect().height() - below).max(60.0);
            egui::ScrollArea::vertical().max_height(room).auto_shrink([false, false]).show(ui, |ui| {
                for view in main.views() {
                    let on = library == Some(Some(&view.id));
                    if nav(ui, view_icon(view), &view.name, on, compact) {
                        go = Some(Page::Library(Box::new(Library::new(ui.ctx(), &main.client, view))));
                    }
                }
            });
            if let Some((found, step)) = updates.next() {
                let label = match step {
                    Step::Download => format!("Download {}", found.version),
                    Step::Downloading(done) => format!("Downloading {:.0}%", done * 100.0),
                    Step::Install => format!("Install {}", found.version),
                };
                update = nav(ui, icon::ARROW_CIRCLE_UP, &label, true, compact);
            }
            let on = matches!(current, Page::Groups(_));
            if nav(ui, icon::USERS_THREE, "SyncPlay", on, compact) {
                go = Some(Page::Groups(Box::default()));
            }
            let on = matches!(current, Page::Devices(_));
            if nav(ui, icon::SCREENCAST, "Cast to device", on, compact) {
                go = Some(Page::Devices(Box::default()));
            }
            if nav(ui, icon::GAME_CONTROLLER, if couch { "Leave couch mode" } else { "Couch mode" }, false, compact) {
                leave = Some(Leave::Couch);
            }
            let button = nav_button(ui, icon::PALETTE, "Customize", false, compact);
            let rows = main.home.rows(has_seerr);
            restyled = look::menu(&button, settings, &rows, matches!(main.stack.last(), Some((_, Page::Home))));
            if nav(ui, icon::GEAR, "Settings", settings_on, compact) {
                go = Some(Page::Settings);
            }
            // There is no window frame with a button for it.
            if couch && nav(ui, icon::POWER, "Quit", false, compact) {
                leave = Some(Leave::App);
            }
            if let Some(page) = go {
                main.go(page);
            }
        });
    });
    (update, restyled, leave)
}

fn nav(ui: &mut Ui, glyph: &str, label: &str, on: bool, compact: bool) -> bool {
    nav_button(ui, glyph, label, on, compact).clicked()
}

fn nav_button(ui: &mut Ui, glyph: &str, label: &str, on: bool, compact: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, label));
    if on {
        couch::is_open_page(&response);
    }
    let hover = ui.ctx().animate_bool_with_time(response.id, response.hovered() || response.has_focus(), 0.1);
    let fill = if on { theme::surface_hover() } else { theme::surface().gamma_multiply(hover) };
    ui.painter().rect_filled(rect, 10.0, fill);
    let color = if on { theme::TEXT } else { theme::MUTED.lerp_to_gamma(theme::TEXT, hover) };
    let glyph_color: Color32 = if on { theme::accent() } else { color };
    let x = if compact { rect.center().x } else { rect.min.x + 23.0 };
    ui.painter().text(egui::pos2(x, rect.center().y), Align2::CENTER_CENTER, glyph, icon_font(20.0, on), glyph_color);
    let response = if compact {
        response.on_hover_text(label)
    } else {
        let at = egui::pos2(rect.min.x + 44.0, rect.center().y - 9.0);
        crate::ui::widgets::text_block(ui, at, rect.width() - 52.0, 1, font(14.0, Weight::Medium), color, label);
        response
    };
    response.on_hover_cursor(CursorIcon::PointingHand)
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.couch.input(ctx, raw, self.player.as_ref().map(Player::can_skip));
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let outcome = match &mut self.player {
            Some(p) => p.tick(ctx),
            None => Outcome::Continue,
        };
        match outcome {
            Outcome::Continue => {}
            Outcome::Close => {
                self.stop_player(ctx, false);
                if let Some(sync) = &mut self.sync {
                    sync.step_away();
                }
            }
            Outcome::Cast(device) => {
                let going_on = self.player.as_ref().and_then(Player::hand_over);
                self.stop_player(ctx, false);
                self.apply(ctx, Action::Cast(Some(device)));
                if let Some((item, start, choice)) = going_on {
                    self.play(ctx, item, Some(start), choice);
                }
            }
            Outcome::Failed(e) => {
                self.stop_player(ctx, false);
                if let Some(sync) = &mut self.sync {
                    sync.step_away();
                }
                self.show_toast(ctx, e);
            }
        }
        self.watch_cast(ctx);
        self.follow_group(ctx);
        let s = &self.config.settings;
        if let Some(news) = self.updates.tick(ctx, s.check_updates, &s.update_token) {
            self.show_toast(ctx, news);
        }
        self.watch_requests(ctx);
        if self.unsaved.take_if(|since| since.elapsed() >= SAVE_AFTER).is_some() {
            self.config.save();
        } else if let Some(since) = self.unsaved {
            // Again, because egui wakes up a little early.
            ctx.request_repaint_after(SAVE_AFTER.saturating_sub(since.elapsed()) + Duration::from_millis(50));
        }
        if matches!(self.updates.next(), Some((_, Step::Downloading(_)))) {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        match &self.player {
            Some(p) if p.is_switching() => {}
            Some(p) => self.discord.show(p.presence()),
            None => self.discord.show(None),
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.couch.scale(&ctx);
        if let Some(p) = &mut self.player {
            p.set_couch(&self.couch);
            p.ui(ui);
            return;
        }
        if self.couch.take_toggle() || ctx.input(|i| i.key_pressed(Key::F10)) {
            self.switch_couch(&ctx);
        }
        let page = match &self.screen {
            Screen::Main(main) => main.stack.last().map_or(0, |p| p.0),
            // One for the server, and one for signing in.
            Screen::Login(login) => u64::MAX / 2 + login.step(),
        };
        self.couch.begin(&ctx, page);
        self.images.begin_frame(&ctx);
        if ctx.input(|i| i.key_pressed(Key::F11)) {
            let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
        }
        match &mut self.screen {
            Screen::Login(login) => {
                match login.ui(ui) {
                    Some(Entry::New(session)) => self.use_account(&ctx, session),
                    Some(Entry::Known(n)) => {
                        if let Some(session) = self.config.others.get(n).cloned() {
                            self.use_account(&ctx, session);
                        }
                    }
                    Some(Entry::Back) => self.resume_session(&ctx),
                    None => {}
                }
            }
            Screen::Main(_) => self.main_ui(ui),
        }
        if self.game_hdr.poll() {
            let news = match (&self.game_hdr.value, &self.game_hdr.error) {
                (Some(GameHdr::SwitchedOff), _) => Some(settings::GAME_HDR_WAS_ON.to_owned()),
                (_, error) => error.clone(),
            };
            if let Some(news) = news {
                self.show_toast(&ctx, news);
            }
        }
        if self.title_bar != theme::title_bar() && !start::is_safe() {
            self.title_bar = theme::title_bar();
            colour_title_bar(self.window, self.title_bar);
        }
        self.draw_toast(&ctx);
        self.couch.end(&ctx);
        if self.first_frame {
            self.first_frame = false;
            start::note("First frame");
            if start::frames_failed() {
                self.config.settings.rtx_frames = 1;
                self.config.save();
                let text = "The app stopped while it was making extra frames, so frame generation is off now. You can switch it on again in the player.";
                self.show_toast(&ctx, text.into());
            } else if start::is_safe() {
                let text = "The last start failed, so Discord, the graphics driver's extras and a few other things are off until you open the app again.";
                self.show_toast(&ctx, text.into());
            }
            ctx.request_repaint_after(Duration::from_secs(7));
        }
        start::check();
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        theme::bg().to_normalized_gamma_f32()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.leave_group();
        let ctx = egui::Context::default();
        self.stop_player(&ctx, true);
        if self.unsaved.is_some() {
            self.config.save();
        }
        rtx::close();
    }
}
