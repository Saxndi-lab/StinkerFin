//! The page that lists the pictures there are for a title in the library, to pick others.

use egui::{Align2, Color32, CursorIcon, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, vec2};
use egui_phosphor::regular as icon;

use super::theme::{self, Weight, font, icon_font};
use super::widgets::{PAGE_MARGIN, error_notice, menu_button, notice, pill, primary_button, segments, text_below};
use super::{Action, Cx};
use crate::api::{ImageRef, Item, OwnPicture, Picture};
use crate::couch;
use crate::tasks::Load;

/// What Jellyfin calls a kind of picture, what it is called here, its usual shape, and whether
/// this app shows it.
struct Kind {
    api: &'static str,
    name: &'static str,
    aspect: f32,
    shown: bool,
}

const KINDS: [Kind; 12] = [
    Kind { api: "Primary", name: "Title card", aspect: 2.0 / 3.0, shown: true },
    Kind { api: "Backdrop", name: "Banner", aspect: 16.0 / 9.0, shown: true },
    Kind { api: "Thumb", name: "Wide card", aspect: 16.0 / 9.0, shown: true },
    Kind { api: "Logo", name: "Logo", aspect: 2.5, shown: false },
    Kind { api: "Banner", name: "Strip", aspect: 5.4, shown: false },
    Kind { api: "Art", name: "Clear art", aspect: 16.0 / 9.0, shown: false },
    Kind { api: "Disc", name: "Disc", aspect: 1.0, shown: false },
    Kind { api: "Box", name: "Box", aspect: 2.0 / 3.0, shown: false },
    Kind { api: "BoxRear", name: "Back of the box", aspect: 2.0 / 3.0, shown: false },
    Kind { api: "Menu", name: "Disc menu", aspect: 16.0 / 9.0, shown: false },
    Kind { api: "Screenshot", name: "Screenshot", aspect: 16.0 / 9.0, shown: false },
    Kind { api: "Profile", name: "Portrait", aspect: 2.0 / 3.0, shown: false },
];

/// The languages that artwork most often has, by the codes of the metadata services.
const LANGUAGES: [(&str, &str); 36] = [
    ("ar", "Arabic"),
    ("bg", "Bulgarian"),
    ("ca", "Catalan"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("de", "German"),
    ("el", "Greek"),
    ("en", "English"),
    ("es", "Spanish"),
    ("et", "Estonian"),
    ("fa", "Persian"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("he", "Hebrew"),
    ("hi", "Hindi"),
    ("hr", "Croatian"),
    ("hu", "Hungarian"),
    ("id", "Indonesian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("lt", "Lithuanian"),
    ("lv", "Latvian"),
    ("nl", "Dutch"),
    ("no", "Norwegian"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sk", "Slovak"),
    ("sr", "Serbian"),
    ("sv", "Swedish"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("zh", "Chinese"),
];

fn language_name(code: &str) -> String {
    // Some come with a country, such as "pt-BR".
    let known = LANGUAGES.iter().find(|(c, _)| code.split('-').next() == Some(c));
    known.map_or_else(|| code.to_uppercase(), |(_, name)| (*name).to_owned())
}

/// Which pictures to list by their language.
#[derive(Clone, Default, PartialEq)]
enum Language {
    #[default]
    All,
    /// Those without text.
    Without,
    Only(String),
}

impl Language {
    fn of(picture: &Picture) -> Self {
        match picture.language.as_deref() {
            None | Some("" | "xx" | "zxx") => Self::Without,
            Some(code) => Self::Only(language_name(code)),
        }
    }

    fn name(&self) -> &str {
        match self {
            Self::All => "All languages",
            Self::Without => "No language",
            Self::Only(name) => name,
        }
    }
}

/// One picture on the page.
#[derive(Clone, Copy)]
enum Entry<'a> {
    /// Already on the server.
    Own(&'a OwnPicture),
    Found(&'a Picture),
}

/// What the user chose.
enum Choice {
    Own(i64),
    Found(String),
}

pub struct Artwork {
    item: Item,
    found: Load<Vec<Picture>>,
    own: Load<Vec<OwnPicture>>,
    admin: Load<bool>,
    /// Knows which kind it is for, because the user may look at another one by then.
    saving: Load<&'static str>,
    kind: usize,
    language: Language,
}

impl Artwork {
    pub fn new(item: Item) -> Self {
        Self {
            item,
            found: Load::default(),
            own: Load::default(),
            admin: Load::default(),
            saving: Load::default(),
            kind: 0,
            language: Language::All,
        }
    }

    fn load(&mut self, ctx: &egui::Context, cx: &Cx) {
        let (c, id) = (cx.client.clone(), self.item.id.clone());
        self.found.reload(ctx, move || c.pictures(&id));
        let c = cx.client.clone();
        self.admin.reload(ctx, move || c.is_admin());
        self.load_own(ctx, cx);
    }

    fn load_own(&mut self, ctx: &egui::Context, cx: &Cx) {
        let (c, id) = (cx.client.clone(), self.item.id.clone());
        self.own.reload(ctx, move || c.own_pictures(&id));
    }

    pub fn ui(&mut self, ui: &mut Ui, cx: &mut Cx) {
        let ctx = ui.ctx().clone();
        if self.found.is_idle() {
            self.load(&ctx, cx);
        }
        self.found.poll();
        self.own.poll();
        self.admin.poll();
        if self.saving.poll()
            && let Some(kind) = self.saving.value.take()
        {
            self.load_own(&ctx, cx);
            cx.actions.push(Action::NewArtwork(kind));
        }

        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.set_min_height(40.0);
            // Next to the button that goes back.
            ui.add_space(80.0);
            let name = match self.item.episode_code() {
                Some(code) if self.item.kind == "Episode" => format!("Artwork of {code}, {}", self.item.name),
                _ => format!("Artwork of {}", self.item.name),
            };
            let text = egui::RichText::new(name).font(font(24.0, Weight::Bold));
            ui.add(egui::Label::new(text).truncate());
        });
        ui.add_space(10.0);
        if let Some(e) = self.found.error.clone().filter(|_| !self.found.is_loading()) {
            if error_notice(ui, &e) {
                self.load(&ctx, cx);
            }
            return;
        }
        if self.found.value.is_none() || self.own.value.is_none() && self.own.error.is_none() {
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                ui.colored_label(theme::MUTED, "Asking the metadata services…");
            });
            return;
        }
        let chosen = self.pictures(ui, cx);
        if let Some(choice) = chosen
            && !self.saving.is_loading()
        {
            let (c, id, kind) = (cx.client.clone(), self.item.id.clone(), &KINDS[self.kind]);
            self.saving.reload(&ctx, move || {
                match choice {
                    Choice::Own(index) => c.use_own_picture(&id, kind.api, index)?,
                    Choice::Found(address) => c.use_picture(&id, kind.api, &address)?,
                }
                Ok(kind.name)
            });
        }
    }

    fn pictures(&mut self, ui: &mut Ui, cx: &mut Cx) -> Option<Choice> {
        let (found, own) = (self.found.value.as_deref()?, self.own.value.as_deref().unwrap_or_default());
        let count = |kind: &Kind| found.iter().filter(|p| p.kind == kind.api).count();
        let has = |kind: &Kind| count(kind) > 0 || own.iter().any(|p| p.kind == kind.api);
        let there: Vec<usize> = (0..KINDS.len()).filter(|n| has(&KINDS[*n])).collect();
        if there.is_empty() {
            notice(ui, icon::IMAGE, "No pictures", "The metadata services of your server have none for this title.");
            return None;
        }
        if !there.contains(&self.kind) {
            self.kind = there[0];
        }
        let names: Vec<(usize, String)> = there.iter().map(|n| (*n, format!("{}  {}", KINDS[*n].name, count(&KINDS[*n])))).collect();
        let names: Vec<(usize, &str)> = names.iter().map(|(n, name)| (*n, name.as_str())).collect();
        egui::Frame::new().inner_margin(egui::Margin::symmetric(PAGE_MARGIN as i8, 0)).show(ui, |ui| {
            // More kinds than fit scroll sideways.
            ScrollArea::horizontal().id_salt("kinds").show(ui, |ui| segments(ui, &mut self.kind, &names, 34.0));
        });
        let kind = &KINDS[self.kind];
        let of_kind: Vec<&Picture> = found.iter().filter(|p| p.kind == kind.api).collect();
        let mut languages: Vec<Language> = vec![];
        for language in of_kind.iter().map(|p| Language::of(p)) {
            if !languages.contains(&language) {
                languages.push(language);
            }
        }
        languages.sort_by(|a, b| (*a != Language::Without, a.name()).cmp(&(*b != Language::Without, b.name())));
        if !languages.contains(&self.language) {
            self.language = Language::All;
        }

        let admin = self.admin.value.unwrap_or(false);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(PAGE_MARGIN);
            egui::ComboBox::from_id_salt("language").selected_text(self.language.name()).width(150.0).show_ui(ui, |ui| {
                for language in std::iter::once(&Language::All).chain(&languages) {
                    if ui.selectable_label(self.language == *language, language.name()).clicked() {
                        self.language = language.clone();
                    }
                }
            });
            ui.add_space(6.0);
            let (color, text) = if self.saving.is_loading() {
                ui.spinner();
                (theme::TEXT, "Your server is fetching the picture…")
            } else if let Some(e) = &self.saving.error {
                (theme::DANGER, e.as_str())
            } else if !admin && !self.admin.is_loading() {
                (theme::WARN, "Only an administrator of your server can change artwork.")
            } else if !kind.shown {
                (theme::MUTED, "StinkerFin doesn't show this kind. Other Jellyfin apps do.")
            } else {
                (theme::MUTED, "A change goes to your server, so all your devices and everyone who uses it see it.")
            };
            ui.vertical(|ui| {
                ui.set_max_width(ui.available_width() - PAGE_MARGIN);
                ui.colored_label(color, text);
            });
        });
        ui.add_space(6.0);

        let entries: Vec<Entry> = own
            .iter()
            .filter(|p| p.kind == kind.api)
            .map(Entry::Own)
            .chain(of_kind.into_iter().filter(|p| self.language == Language::All || Language::of(p) == self.language).map(Entry::Found))
            .collect();
        let aspect = match (kind.api, self.item.kind.as_str()) {
            ("Primary", "Episode") => 16.0 / 9.0,
            ("Primary", _) if self.item.is_square() => 1.0,
            _ => kind.aspect,
        };
        let (room, gap) = (ui.available_width() - 2.0 * PAGE_MARGIN, 20.0);
        // Smaller in a narrow window, where only one or two would fit.
        let wide = if aspect < 1.2 { 170.0 } else { 290.0_f32 }.min(room / if aspect < 1.2 { 3.4 } else { 2.2 });
        let columns = ((room + gap) / (wide + gap)).floor().max(1.0) as usize;
        let width = (room - gap * (columns - 1) as f32) / columns as f32;
        let size = vec2(width, width / aspect + 48.0);
        ui.spacing_mut().item_spacing.y = 16.0;
        let mut chosen = None;
        let area = ScrollArea::vertical().id_salt(("pictures", self.kind)).auto_shrink(false);
        area.show_rows(ui, size.y, entries.len().div_ceil(columns), |ui, rows| {
            for row in rows {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(PAGE_MARGIN);
                    for (index, entry) in entries.iter().enumerate().skip(row * columns).take(columns) {
                        let choice = ui.push_id((self.kind, index), |ui| {
                            card(ui, cx, &self.item, *entry, size, aspect, kind, admin && !self.saving.is_loading())
                        });
                        chosen = choice.inner.or(chosen.take());
                        ui.add_space(gap);
                    }
                });
            }
        });
        chosen
    }
}

/// A picture with what is known of it. A click shows it larger, with the button to use it.
#[allow(clippy::too_many_arguments)]
fn card(ui: &mut Ui, cx: &mut Cx, item: &Item, entry: Entry, size: egui::Vec2, aspect: f32, kind: &Kind, can_use: bool) -> Option<Choice> {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    couch::start_here_otherwise(&response);
    couch::has_outline(&response);
    let (image, resolution, note, badge) = match entry {
        Entry::Own(p) => {
            let badge = if p.index() == 0 { "In use" } else { "On your server" };
            (Some(cx.client.own_picture(&item.id, p)), resolution(p.width, p.height), String::new(), Some(badge))
        }
        Entry::Found(p) => (p.preview(), resolution(p.width, p.height), facts(p), None),
    };
    let label = [badge.unwrap_or_default(), &resolution, &note].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join(", ");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    let art = rect.with_max_y(rect.min.y + size.x / aspect);
    theme::card(ui, art, 10.0, false);
    whole_image(ui, cx, art, image.as_ref());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_stroke(art, 10, Stroke::new(2.0, theme::accent()), StrokeKind::Inside);
    }
    if let Some(badge) = badge {
        let at = Rect::from_min_size(art.min + vec2(8.0, 8.0), vec2(art.width() - 16.0, 24.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(at), |ui| pill(ui, badge));
    }
    text_below(ui, art, &resolution, &note);

    let mut chosen = None;
    egui::Popup::menu(&response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        let screen = ui.ctx().content_rect().size();
        let width = (if aspect < 1.2 { 360.0 } else { 620.0 } as f32).min(screen.x - 60.0).min((screen.y - 170.0) * aspect);
        ui.set_width(width);
        let (large, _) = ui.allocate_exact_size(vec2(width, width / aspect), Sense::hover());
        whole_image(ui, cx, large, image.as_ref());
        let in_use = matches!(entry, Entry::Own(p) if p.index() == 0);
        let about = [resolution.as_str(), note.as_str()].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("  ·  ");
        ui.colored_label(theme::MUTED, about);
        if in_use {
            ui.label("This one is in use.");
            return;
        }
        ui.add_enabled_ui(can_use, |ui| {
            if primary_button(ui, icon::CHECK, &format!("Use as {}", kind.name.to_lowercase())).clicked() {
                chosen = match entry {
                    Entry::Own(p) => Some(Choice::Own(p.index())),
                    Entry::Found(p) => p.url.clone().map(Choice::Found),
                };
                ui.close();
            }
        });
    });
    response.on_hover_cursor(CursorIcon::PointingHand);
    chosen
}

fn resolution(width: Option<i64>, height: Option<i64>) -> String {
    match (width, height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => format!("{w} × {h}"),
        _ => "Size not known".into(),
    }
}

/// Its language, score and source.
fn facts(picture: &Picture) -> String {
    let language = Some(Language::of(picture)).filter(|l| *l != Language::Without).map(|l| l.name().to_owned());
    let score = picture.community_rating.filter(|r| *r > 0.0).map(|r| format!("★ {r:.1}"));
    language.into_iter().chain(score).chain(picture.provider_name.clone()).collect::<Vec<_>>().join("  ·  ")
}

/// All of a picture, in the middle of `rect`.
fn whole_image(ui: &Ui, cx: &mut Cx, rect: Rect, image: Option<&ImageRef>) {
    let width = rect.width() * ui.ctx().pixels_per_point();
    let Some((texture, alpha)) = image.and_then(|i| cx.images.get(ui.ctx(), cx.client, i, width)) else {
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icon::IMAGE, icon_font(28.0, false), theme::line());
        return;
    };
    let size = texture.resolution_vec2();
    let scale = (rect.width() / size.x.max(1.0)).min(rect.height() / size.y.max(1.0));
    let place = Rect::from_center_size(rect.center(), size * scale);
    let picture = egui::Image::from_texture((texture.id(), place.size())).corner_radius(10);
    picture.tint(Color32::WHITE.gamma_multiply(alpha)).paint_at(ui, place);
}

/// The entries for this page in the menu of a title.
pub fn menu(ui: &mut Ui, cx: &mut Cx, item: &Item) {
    if !cx.offline.is_online() {
        return;
    }
    if item.kind == "Episode" {
        if let Some(id) = &item.series_id
            && menu_button(ui, icon::IMAGES, "Change artwork of the show").clicked()
        {
            let name = item.series_name.clone().unwrap_or_default();
            cx.actions.push(Action::Artwork(Box::new(Item { id: id.clone(), name, kind: "Series".into(), ..Default::default() })));
        }
        if menu_button(ui, icon::IMAGE, "Change picture of the episode").clicked() {
            cx.actions.push(Action::Artwork(Box::new(item.clone())));
        }
    } else if menu_button(ui, icon::IMAGES, "Change artwork").clicked() {
        cx.actions.push(Action::Artwork(Box::new(item.clone())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_have_names() {
        let of = |code: Option<&str>| Language::of(&Picture { language: code.map(str::to_owned), ..Default::default() }).name().to_owned();
        assert_eq!([of(Some("en")), of(Some("pt-BR")), of(Some("tlh"))], ["English", "Portuguese", "TLH"]);
        assert_eq!([of(None), of(Some("")), of(Some("xx"))], ["No language", "No language", "No language"]);
    }

    #[test]
    fn pictures_only_come_from_the_web() {
        let picture = |json: &str| serde_json::from_str::<Picture>(json).unwrap().preview().map(|i| i.tag);
        assert_eq!(picture(r#"{"Url":"https://x/a.jpg","ThumbnailUrl":"https://x/s.jpg","Type":"Primary"}"#).as_deref(), Some("https://x/s.jpg"));
        assert_eq!(picture(r#"{"Url":"https://x/a.jpg","ThumbnailUrl":null}"#).as_deref(), Some("https://x/a.jpg"));
        let tmdb = picture(r#"{"Url":"https://image.tmdb.org/t/p/original/a.jpg","Type":"Backdrop"}"#);
        assert_eq!(tmdb.as_deref(), Some("https://image.tmdb.org/t/p/w780/a.jpg"));
        assert_eq!(picture(r#"{"Url":"file:///c:/x"}"#), None);
    }
}
