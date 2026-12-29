//! Couch mode: everything larger and in full screen, for a gamepad, a remote control or
//! the arrow keys. A gamepad moves around the pages in the same way outside of it.

use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Align2, Context, Event, Id, Key, LayerId, Modifiers, Order, RawInput, Rect, Response, Vec2, pos2, vec2};

use crate::pad::{self, Button};
use crate::ui::theme::{self, Weight, font};

/// How many points fit across the screen, which decides how large everything is.
const ACROSS: f32 = 1280.0;
/// How long a page may take to show what it is about, before anything else is chosen.
const PATIENCE: Duration = Duration::from_millis(1200);
/// Stands for whatever popup is open, in place of a page's number.
const POPUP: u64 = u64::MAX;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Up,
    Down,
    Left,
    Right,
}

/// What widgets say about themselves while they draw.
#[derive(Clone, Default)]
struct Marks {
    /// Where to start on this page. Lower ranks go first.
    start: Option<(u8, Id)>,
    /// The page in the sidebar that is open.
    sidebar: Option<Id>,
    back: Option<Id>,
    /// Is on every page, so no page starts with it.
    everywhere: Option<Id>,
    outlined: Option<Id>,
    sideways: Option<Id>,
    stays_open: bool,
}

/// The widget that is to come into view, while the page draws.
#[derive(Clone, Copy)]
struct Wanted(Id);

fn mark(ctx: &Context, set: impl FnOnce(&mut Marks)) {
    ctx.data_mut(|d| set(d.get_temp_mut_or_default(Id::unique("couch marks"))));
}

/// The button a page is about.
pub fn start_here(r: &Response) {
    mark(&r.ctx, |m| m.start = m.start.filter(|s| s.0 == 0).or(Some((0, r.id))));
}

/// The same for what is drawn over a page, after it.
pub fn start_here_instead(r: &Response) {
    mark(&r.ctx, |m| m.start = Some((0, r.id)));
}

/// One of the things a page lists.
pub fn start_here_otherwise(r: &Response) {
    mark(&r.ctx, |m| m.start = m.start.or(Some((1, r.id))));
}

pub fn is_open_page(r: &Response) {
    mark(&r.ctx, |m| m.sidebar = Some(r.id));
}

pub fn is_back(r: &Response) {
    mark(&r.ctx, |m| m.back = Some(r.id));
}

/// A button that every page has, so what a page is about comes first.
pub fn is_everywhere(r: &Response) {
    mark(&r.ctx, |m| m.everywhere = Some(r.id));
}

/// For widgets that show by themselves that they are chosen.
pub fn has_outline(r: &Response) {
    if r.has_focus() {
        mark(&r.ctx, |m| m.outlined = Some(r.id));
    }
}

/// For popups where one can choose several things.
pub fn stays_open(ctx: &Context) {
    mark(ctx, |m| m.stays_open = true);
}

/// For widgets that need left and right for themselves.
pub fn moves_sideways(r: &Response) {
    if r.has_focus() {
        mark(&r.ctx, |m| m.sideways = Some(r.id));
    }
}

/// After a row that scrolls sideways: brings all of it into view if something in it was
/// chosen. egui only scrolls the row itself then.
pub fn show_row(ui: &egui::Ui, row: Rect) {
    let wanted = ui.data(|d| d.get_temp::<Wanted>(Id::NULL));
    let place = wanted.and_then(|w| ui.ctx().viewport(|v| v.this_pass.widgets.get(w.0).map(|w| w.rect)));
    if place.is_some_and(|r| row.y_range().contains(r.center().y)) {
        ui.scroll_to_rect(row, Some(egui::Align::Center));
    }
}

/// Whether the menu of the chosen widget is wanted, which a mouse has the right button for.
pub fn wants_menu(r: &Response) -> bool {
    r.has_focus() && r.ctx.data(|d| d.get_temp(Id::unique("couch menu")).unwrap_or(false))
}

/// Whether menus belong to what is chosen, instead of where the mouse is.
pub fn without_mouse(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp(Id::unique("couch leads")).unwrap_or(false))
}

/// Where to go from `from`: on the next line that has something, to what is the least aside.
fn nearest(from: Rect, way: Way, all: impl Iterator<Item = (Id, Rect)>) -> Option<Id> {
    // Turned so that every way is down.
    let turn = |r: Rect| {
        let (a, b) = match way {
            Way::Down => (pos2(r.min.x, r.min.y), pos2(r.max.x, r.max.y)),
            Way::Up => (pos2(r.min.x, -r.max.y), pos2(r.max.x, -r.min.y)),
            Way::Right => (pos2(r.min.y, r.min.x), pos2(r.max.y, r.max.x)),
            Way::Left => (pos2(r.min.y, -r.max.x), pos2(r.max.y, -r.min.x)),
        };
        Rect::from_min_max(a, b)
    };
    let from = turn(from);
    let mut there: Vec<(Id, Rect, f32)> = vec![];
    for (id, r) in all {
        let r = turn(r);
        let overlap = from.max.y - r.min.y;
        if r.center().y <= from.center().y || overlap > 0.5 * r.height().min(from.height()) {
            continue;
        }
        let aside = (r.min.x - from.max.x).max(from.min.x - r.max.x);
        // Sideways only within a line, or the end of a row would lead somewhere else.
        if matches!(way, Way::Left | Way::Right) && aside > -4.0 {
            continue;
        }
        there.push((id, r, aside.max(0.0) + 0.1 * (r.min.x - from.min.x).abs()));
    }
    let line = there.iter().map(|t| t.1).min_by(|a, b| a.min.y.total_cmp(&b.min.y))?.center().y;
    let on_line = there.iter().filter(|t| t.1.min.y < line);
    on_line.min_by(|a, b| a.2.total_cmp(&b.2)).map(|t| t.0)
}

pub struct Couch {
    pub on: bool,
    pad: Receiver<Button>,
    /// Whether the last thing used was a gamepad or the arrow keys, not the mouse.
    leading: bool,
    by_pad: bool,
    moves: Vec<Way>,
    menu: bool,
    toggled: bool,
    /// Where the mouse was, in pixels, and when a button was last pressed.
    pointer: Option<egui::Pos2>,
    pressed: Instant,

    keyboard: Option<Keyboard>,
    /// Frames in which the keyboard comes back, if the next thing is also a text field.
    typing: u8,
    /// Whether a text field is being edited, and whether left and right belong to the widget.
    text: bool,
    sideways: bool,

    /// Whether something was chosen in a popup, which a click of the mouse would close.
    picked: bool,
    /// What was chosen here, in contrast to what a page chose itself.
    chosen: Option<Id>,
    focus: Option<Id>,
    /// What was chosen last on each page.
    last: HashMap<u64, Id>,
    page: u64,
    since: Instant,
    content: Rect,
    zoom: f32,
}

impl Couch {
    pub fn new(ctx: &Context) -> Self {
        Self {
            on: false,
            pad: pad::listen(ctx),
            leading: false,
            by_pad: false,
            moves: vec![],
            menu: false,
            toggled: false,
            pointer: None,
            pressed: Instant::now(),
            keyboard: None,
            typing: 0,
            text: false,
            sideways: false,
            picked: false,
            chosen: None,
            focus: None,
            last: HashMap::new(),
            page: 0,
            since: Instant::now(),
            content: Rect::EVERYTHING,
            zoom: 1.0,
        }
    }

    pub fn switch(&mut self, ctx: &Context) {
        self.on = !self.on;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.on));
        if self.on {
            self.zoom = ctx.zoom_factor();
            self.leading = true;
        } else {
            ctx.set_zoom_factor(self.zoom);
        }
    }

    /// Whether to leave the mouse out of it.
    pub fn is_leading(&self) -> bool {
        self.leading
    }

    pub fn by_gamepad(&self) -> bool {
        self.leading && self.by_pad
    }

    /// Whether the gamepad asked for couch mode, or to leave it.
    pub fn take_toggle(&mut self) -> bool {
        std::mem::take(&mut self.toggled)
    }

    /// Where the page is, next to the sidebar.
    pub fn set_content(&mut self, area: Rect) {
        self.content = area;
    }

    /// Turns the gamepad into input that the rest of the app understands. `player` is there
    /// while something plays, with whether there is something to skip.
    pub fn input(&mut self, ctx: &Context, raw: &mut RawInput, player: Option<bool>) {
        let was_leading = self.leading;
        for event in &raw.events {
            let moved = match event {
                Event::PointerMoved(p) => {
                    let p = *p * ctx.pixels_per_point();
                    let far = self.pointer.replace(p).is_some_and(|old| old.distance(p) > 3.0);
                    // Windows that open or close under the mouse seem to move it.
                    far && self.pressed.elapsed() > Duration::from_millis(700)
                }
                Event::PointerButton { .. } | Event::MouseWheel { .. } => true,
                _ => false,
            };
            if moved {
                self.leading = false;
            }
        }
        if self.page == POPUP && raw.events.iter().any(|e| matches!(e, Event::Key { key: Key::Enter, pressed: true, .. })) {
            self.picked = true;
        }
        if self.on && player.is_none() {
            // egui would move the focus by itself, but not to what is out of sight.
            let (text, sideways) = (self.text, self.text || self.sideways);
            let moves = &mut self.moves;
            let before = moves.len();
            raw.events.retain(|e| {
                let Event::Key { key, pressed, modifiers, .. } = e else { return true };
                let way = match key {
                    Key::ArrowUp => Way::Up,
                    Key::ArrowDown => Way::Down,
                    Key::ArrowLeft if !sideways => Way::Left,
                    Key::ArrowRight if !sideways => Way::Right,
                    _ => return true,
                };
                if text && modifiers.any() {
                    return true;
                }
                if *pressed {
                    moves.push(way);
                }
                false
            });
            if moves.len() > before {
                (self.leading, self.by_pad, self.pressed) = (true, false, Instant::now());
            }
        }
        let pressed: Vec<Button> = self.pad.try_iter().collect();
        // Another window's game shouldn't move this one.
        if !raw.focused {
            return;
        }
        for button in pressed {
            (self.leading, self.by_pad, self.pressed) = (true, true, Instant::now());
            match (player, &mut self.keyboard) {
                (Some(skippable), _) => raw.events.extend(press(player_key(button, skippable))),
                (_, Some(keyboard)) => {
                    let (events, done) = keyboard.press(button);
                    raw.events.extend(events);
                    if done {
                        self.keyboard = None;
                    }
                    if done && button != Button::B {
                        // On to what the text was for.
                        self.moves.push(Way::Down);
                        self.typing = 3;
                        self.last.remove(&self.page);
                    }
                }
                _ => self.page_button(button, raw),
            }
        }
        if self.leading && !was_leading && player.is_none() {
            // What the mouse was over isn't of interest any more.
            raw.events.push(Event::PointerGone);
        }
    }

    fn page_button(&mut self, button: Button, raw: &mut RawInput) {
        match button {
            Button::Left if self.sideways => raw.events.extend(press(Key::ArrowLeft)),
            Button::Right if self.sideways => raw.events.extend(press(Key::ArrowRight)),
            Button::Up => self.moves.push(Way::Up),
            Button::Down => self.moves.push(Way::Down),
            Button::Left => self.moves.push(Way::Left),
            Button::Right => self.moves.push(Way::Right),
            Button::Lb => self.moves.extend([Way::Up; 3]),
            Button::Rb => self.moves.extend([Way::Down; 3]),
            Button::A if self.text => self.keyboard = Some(Keyboard::default()),
            Button::A => {
                self.picked = self.page == POPUP;
                raw.events.extend(press(Key::Enter));
            }
            Button::B => raw.events.extend(press(Key::Escape)),
            Button::X => self.menu = true,
            // Search.
            Button::Y => raw.events.extend(press(Key::F3)),
            Button::Start => self.toggled = true,
            Button::Select => {}
        }
    }

    /// Keeps everything as large as the screen allows.
    pub fn scale(&self, ctx: &Context) {
        if !self.on {
            return;
        }
        let pixels = ctx.content_rect().width() * ctx.pixels_per_point();
        let zoom = (pixels / ctx.native_pixels_per_point().unwrap_or(1.0) / ACROSS).max(1.0);
        if (zoom - ctx.zoom_factor()).abs() > 0.01 {
            ctx.set_zoom_factor(zoom);
        }
    }

    /// Before a page draws: moves to what the user pointed at.
    pub fn begin(&mut self, ctx: &Context, page: u64) {
        ctx.data_mut(|d| {
            d.insert_temp(Id::unique("couch menu"), std::mem::take(&mut self.menu));
            d.insert_temp(Id::unique("couch leads"), self.leading);
        });
        let marks: Marks = ctx.data_mut(|d| d.remove_temp(Id::unique("couch marks"))).unwrap_or_default();
        ctx.data_mut(|d| d.remove::<Wanted>(Id::NULL));
        self.text = ctx.text_edit_focused();
        self.sideways = marks.sideways.is_some();
        let focus = ctx.memory(|m| m.focused());
        let page = if egui::Popup::is_any_open(ctx) { POPUP } else { page };
        let moves = std::mem::take(&mut self.moves);

        let asked = focus != self.focus && focus != self.chosen;
        let going_on = self.typing > 0 && self.keyboard.is_none();
        self.typing = self.typing.saturating_sub(1);
        if self.text && self.by_gamepad() && (asked || going_on) {
            // The page wants something typed.
            self.keyboard = Some(Keyboard::default());
        }
        if !self.text {
            self.keyboard = None;
        }
        if self.focus.is_some() && focus.is_none() {
            // It may be back in a moment.
            self.since = Instant::now();
        }
        self.focus = focus;

        if page != self.page {
            // Nothing of the new page is there yet.
            self.page = page;
            self.since = Instant::now();
            self.last.remove(&POPUP);
            if let Some(id) = focus.filter(|_| self.leading && !self.text) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            ctx.request_repaint();
            return;
        }
        if !self.leading {
            return;
        }

        let widgets = widgets(ctx, page == POPUP);
        let rect = |id: Id| widgets.iter().find(|w| w.0 == id).map(|w| w.1);
        let content = if page == POPUP { Rect::EVERYTHING } else { self.content };
        let inside = |r: &Rect| r.center().x >= content.min.x;
        let mut at = focus.filter(|id| rect(*id).is_some());
        let before = at;
        for way in moves {
            let Some(from) = at.and_then(rect) else { break };
            let here = inside(&from);
            // Up and down stay on the page or in the sidebar, and don't go to what is out of sight.
            let near = widgets.iter().copied().filter(|(id, r)| {
                let level = matches!(way, Way::Left | Way::Right);
                Some(*id) != at && inside(r) == here && (level || content.x_range().contains(r.center().x) || !here)
            });
            let to = nearest(from, way, near);
            at = match way {
                Way::Right if !here => self.start(&widgets, &marks, content),
                Way::Left if here && to.is_none() => {
                    marks.sidebar.or(widgets.iter().find(|w| !inside(&w.1)).map(|w| w.0)).or(at)
                }
                _ => to.or(at),
            };
        }
        if at.is_none() && !self.text {
            at = self.start(&widgets, &marks, content);
            if at.is_none() {
                ctx.request_repaint_after(PATIENCE / 8);
            }
        }
        if at != before
            && let Some(id) = at
        {
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.input_mut(|i| i.events.push(show(id)));
            ctx.data_mut(|d| d.insert_temp(Id::NULL, Wanted(id)));
            self.chosen = at;
            self.focus = at;
        }
        // After typing, what was found is of more interest than the field.
        let typed = self.typing > 0 && self.text;
        if let Some(id) = at.filter(|id| !typed && rect(*id).is_some_and(|r| inside(&r))) {
            self.last.insert(page, id);
        }
    }

    /// What to choose on a page where nothing is.
    fn start(&self, widgets: &[(Id, Rect)], marks: &Marks, content: Rect) -> Option<Id> {
        let known = |id: &Id| widgets.iter().any(|w| w.0 == *id);
        let last = self.last.get(&self.page).copied();
        let wanted = last.filter(known).or(marks.start.map(|s| s.1).filter(known));
        if wanted.is_some() || self.page != POPUP && self.since.elapsed() < PATIENCE {
            return wanted;
        }
        let first = widgets
            .iter()
            .filter(|w| Some(w.0) != marks.back && Some(w.0) != marks.everywhere && w.1.center().x >= content.min.x)
            .min_by_key(|w| ((w.1.min.y / 24.0) as i32, w.1.min.x as i32));
        first.map(|w| w.0).or(marks.back.filter(known)).or(marks.everywhere.filter(known)).or(widgets.first().map(|w| w.0))
    }

    /// After a page has drawn: shows what is chosen, and the keyboard.
    pub fn end(&mut self, ctx: &Context) {
        let marks: Marks = ctx.data(|d| d.get_temp(Id::unique("couch marks"))).unwrap_or_default();
        if std::mem::take(&mut self.picked) && !marks.stays_open {
            egui::Popup::close_all(ctx);
            ctx.request_repaint();
        }
        if !self.leading {
            return;
        }
        if self.on || self.by_pad {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
        let focus = ctx.memory(|m| m.focused()).filter(|id| marks.outlined != Some(*id));
        if let Some(w) = focus.and_then(|id| ctx.viewport(|v| v.this_pass.widgets.get(id).copied())) {
            let painter = ctx
                .layer_painter(LayerId::new(Order::Tooltip, Id::unique("couch outline")))
                .with_clip_rect(w.interact_rect.expand(5.0));
            let stroke = egui::Stroke::new(2.5, theme::accent());
            let round = (w.rect.height() / 2.0).min(12.0) + 3.0;
            painter.rect_stroke(w.rect.expand(2.0), round, stroke, egui::StrokeKind::Outside);
        }
        if let Some(keyboard) = &self.keyboard {
            keyboard.draw(ctx);
        }
    }
}

/// Everything that can be chosen, with its place.
fn widgets(ctx: &Context, popup: bool) -> Vec<(Id, Rect)> {
    ctx.viewport(|v| {
        let all = v.prev_pass.widgets.layers().flat_map(|(layer, all)| all.iter().map(move |w| (layer.order, w)));
        all.filter(|(order, w)| {
            let front = matches!(order, Order::Foreground | Order::Tooltip);
            front == popup && w.enabled && w.sense.is_focusable() && w.rect.is_positive() && w.rect.is_finite()
        })
        .map(|(_, w)| (w.id, w.rect))
        .collect()
    })
}

/// Has egui bring a widget into view, wherever it is.
fn show(id: Id) -> Event {
    use egui::accesskit::{Action, ActionRequest, TreeId};
    let target_node = id.accesskit_id();
    Event::AccessKitActionRequest(ActionRequest {
        action: Action::ScrollIntoView,
        target_tree: TreeId::ROOT,
        target_node,
        data: None,
    })
}

fn press(key: Key) -> [Event; 2] {
    [true, false].map(|pressed| Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    })
}

fn player_key(button: Button, skippable: bool) -> Key {
    match button {
        Button::Up => Key::ArrowUp,
        Button::Down => Key::ArrowDown,
        Button::Left => Key::ArrowLeft,
        Button::Right => Key::ArrowRight,
        Button::A => Key::Enter,
        Button::B => Key::Escape,
        Button::X => Key::C,
        Button::Y if skippable => Key::S,
        Button::Y => Key::A,
        Button::Lb => Key::J,
        Button::Rb => Key::L,
        Button::Start => Key::O,
        Button::Select => Key::R,
    }
}

// ----------------------------------------------------------- on-screen keyboard

const LETTERS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl-", "zxcvbnm.:/"];
const SIGNS: [&str; 4] = ["!@#$%^&*()", "_+=[]{}\\|~", "'\";,?<>`€§", "äöüßéèñçåø"];
const COLUMNS: usize = 10;
const ACTIONS: [&str; 5] = ["Shift", "#+=", "Space", "Delete", "Done"];

/// Types into whatever text field has the focus.
#[derive(Default)]
struct Keyboard {
    row: usize,
    column: usize,
    upper: bool,
    signs: bool,
}

impl Keyboard {
    fn letters(&self, row: usize) -> impl Iterator<Item = String> + '_ {
        let row = if self.signs { SIGNS[row] } else { LETTERS[row] };
        row.chars().map(|c| if self.upper { c.to_uppercase().collect() } else { c.to_string() })
    }

    /// Returns what it types, and whether that was all.
    fn press(&mut self, button: Button) -> (Vec<Event>, bool) {
        let type_text = |text: &str| (vec![Event::Text(text.into())], false);
        let action = self.row == LETTERS.len();
        let step = if action { COLUMNS / ACTIONS.len() } else { 1 };
        match button {
            Button::Up => self.row = (self.row + LETTERS.len()) % (LETTERS.len() + 1),
            Button::Down => self.row = (self.row + 1) % (LETTERS.len() + 1),
            Button::Left => self.column = (self.column / step * step + COLUMNS - step) % COLUMNS,
            Button::Right => self.column = (self.column / step * step + step) % COLUMNS,
            Button::A if !action => {
                let text = self.letters(self.row).nth(self.column).unwrap_or_default();
                // For one capital, as at the start of a name.
                self.upper = false;
                return type_text(&text);
            }
            Button::A => match self.column / step {
                0 => self.upper ^= true,
                1 => self.signs ^= true,
                2 => return type_text(" "),
                3 => return (press(Key::Backspace).to_vec(), false),
                _ => return (press(Key::Enter).to_vec(), true),
            },
            Button::X => return (press(Key::Backspace).to_vec(), false),
            Button::Y => return type_text(" "),
            Button::Lb => self.upper ^= true,
            Button::Rb => self.signs ^= true,
            Button::Start => return (press(Key::Enter).to_vec(), true),
            Button::B | Button::Select => return (vec![], true),
        }
        (vec![], false)
    }

    fn draw(&self, ctx: &Context) {
        let key = vec2(58.0, 42.0);
        let gap = 6.0;
        let size = vec2(COLUMNS as f32 * (key.x + gap) - gap, 5.0 * (key.y + gap) - gap) + Vec2::splat(32.0);
        let hint = 26.0;
        let screen = ctx.content_rect();
        let area = Rect::from_min_size(
            pos2(screen.center().x - size.x / 2.0, screen.max.y - size.y - hint - 20.0),
            size + vec2(0.0, hint),
        );
        let painter = ctx.layer_painter(LayerId::new(Order::Tooltip, Id::unique("couch keyboard")));
        painter.rect_filled(area.expand(1.0), 17.0, theme::line());
        painter.rect_filled(area, 16.0, theme::sidebar());
        let draw = |row: usize, column: usize, span: usize, text: &str, lit: bool| {
            let at = area.min + vec2(16.0, 16.0) + vec2(column as f32 * (key.x + gap), row as f32 * (key.y + gap));
            let r = Rect::from_min_size(at, vec2(span as f32 * (key.x + gap) - gap, key.y));
            let here = self.row == row && (column..column + span).contains(&self.column);
            let fill = if here { theme::accent_deep() } else if lit { theme::line() } else { theme::surface() };
            painter.rect_filled(r, 8.0, fill);
            let size = if span == 1 { 18.0 } else { 14.0 };
            painter.text(r.center(), Align2::CENTER_CENTER, text, font(size, Weight::Medium), theme::TEXT);
        };
        for row in 0..LETTERS.len() {
            self.letters(row).enumerate().for_each(|(column, text)| draw(row, column, 1, &text, false));
        }
        for (n, text) in ACTIONS.iter().enumerate() {
            let lit = n == 0 && self.upper || n == 1 && self.signs;
            draw(LETTERS.len(), 2 * n, 2, text, lit);
        }
        let at = pos2(area.center().x, area.max.y - 18.0);
        let text = "X  Delete     Y  Space     LB  Shift     Start  Done     B  Close";
        painter.text(at, Align2::CENTER_CENTER, text, font(12.5, Weight::Medium), theme::MUTED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid() -> Vec<(Id, Rect)> {
        // Three rows of four, as posters are.
        let place = |n: usize| pos2(200.0 + 180.0 * (n % 4) as f32, 100.0 + 300.0 * (n / 4) as f32);
        (0..12).map(|n| (Id::unique(n), Rect::from_min_size(place(n), vec2(160.0, 270.0)))).collect()
    }

    fn go(from: usize, way: Way) -> Option<usize> {
        let all = grid();
        let others = all.iter().copied().filter(|w| w.0 != all[from].0);
        let to = nearest(all[from].1, way, others)?;
        all.iter().position(|w| w.0 == to)
    }

    #[test]
    fn a_grid_is_walked_along_its_lines() {
        assert_eq!(go(5, Way::Up), Some(1));
        assert_eq!(go(5, Way::Down), Some(9));
        assert_eq!(go(5, Way::Left), Some(4));
        assert_eq!(go(5, Way::Right), Some(6));
        // Ends are ends.
        assert_eq!(go(7, Way::Right), None);
        assert_eq!(go(4, Way::Left), None);
        assert_eq!(go(1, Way::Up), None);
    }

    #[test]
    fn a_line_out_of_step_leads_to_its_nearest() {
        let below = [(1, 0.0, 90.0), (2, 100.0, 90.0), (3, 200.0, 90.0)];
        let all = below.map(|(n, x, w)| (Id::unique(n), Rect::from_min_size(pos2(x, 100.0), vec2(w, 40.0))));
        let to = |x: f32| nearest(Rect::from_min_size(pos2(x, 0.0), vec2(80.0, 40.0)), Way::Down, all.into_iter());
        assert_eq!(to(10.0), Some(Id::unique(1)));
        assert_eq!(to(120.0), Some(Id::unique(2)));
        assert_eq!(to(500.0), Some(Id::unique(3)));
    }

    #[test]
    fn the_keyboard_types_what_is_chosen() {
        let mut k = Keyboard::default();
        let mut typed = String::new();
        let mut hit = |buttons: &[Button]| {
            for b in buttons {
                for e in k.press(*b).0 {
                    match e {
                        Event::Text(t) => typed.push_str(&t),
                        Event::Key { key: Key::Backspace, pressed: true, .. } => drop(typed.pop()),
                        _ => {}
                    }
                }
            }
        };
        use Button::*;
        hit(&[A, Down, Lb, A, A, Right, A, X, Y, Rb, A]);
        assert_eq!(typed, "1Qq +");
        // From the last letters to "Done", and around.
        let mut k = Keyboard { row: 3, column: 9, ..Default::default() };
        k.press(Down);
        assert!(k.press(A).1);
        k.press(Right);
        k.press(A);
        assert!(k.upper);
    }
}
