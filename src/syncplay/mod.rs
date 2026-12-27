//! SyncPlay: watching together. The server tells every member what to play and when,
//! and waits until all are ready. `Engine` decides what this app has to do for that.

mod link;

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

use crate::api::{Client, Item, Result, TrackChoice, secs_to_ticks};
use link::{Action, Call, Event, Link, Order, Queue, format_time, unix_now};

pub use link::Group;

/// Groups that this user can join.
pub fn groups(client: &Client) -> Result<Vec<Group>> {
    client.get("/SyncPlay/List", &[])
}

/// What the player is doing.
#[derive(Clone, Copy, Debug, Default)]
pub struct Playback {
    /// The picture is there.
    pub ready: bool,
    /// No jump is under way.
    pub settled: bool,
    pub position: f64,
    pub paused: bool,
    pub buffering: bool,
}

/// What the user did in the player, which the group has to do too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Wish {
    Pause,
    Play,
    Seek(f64),
    Next,
    /// The item is over.
    Ended,
}

/// What the app has to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    /// Load an item, paused.
    Open(String, f64),
    Play,
    Pause,
    Jump(f64),
    Speed(f64),
    Close,
    Say(String),
    /// The group is history.
    Left,
    Request(&'static str, Value),
    Rejoin(String),
}

// ------------------------------------------------------------------- engine

/// Beyond this, playback jumps. Up to it, a slightly different speed is enough.
const JUMP_FROM: f64 = 1.5;
const TOLERANCE: f64 = 0.07;
const STALLED_AFTER: f64 = 1.0;

#[derive(Default)]
struct Engine {
    group: Option<Group>,
    queue: Option<Queue>,
    /// The user left the player but stays in the group.
    away: bool,
    order: Option<Order>,
    /// `order` still has to be carried out.
    due: bool,
    /// The jump that prepares a start was made.
    prepared: bool,
    /// The place in the queue that the player has open.
    open: Option<String>,
    /// The group waits for word that this player is ready.
    owes_ready: bool,
    stalled_since: Option<f64>,
    next_check: f64,
    jumps: u32,
    speed: f64,
}

impl Engine {
    fn place(&self) -> Option<&str> {
        Some(self.queue.as_ref()?.current()?.1.as_str())
    }

    fn has_next(&self) -> bool {
        self.queue.as_ref().is_some_and(|q| q.index.saturating_add(1) < q.items.len())
    }

    /// Where the group is now.
    fn position(&self, now: f64) -> f64 {
        let Some(queue) = &self.queue else { return 0.0 };
        match &self.order {
            Some(o) if o.emitted >= queue.updated && Some(o.place.as_str()) == self.place() => match o.action {
                Action::Play => o.position + (now - o.when).max(0.0),
                _ => o.position,
            },
            _ if queue.playing => queue.start + (now - queue.updated).max(0.0),
            _ => queue.start,
        }
    }

    fn state_request(&self, what: &'static str, now: f64, p: &Playback) -> Do {
        let body = json!({
            "When": format_time(now),
            "PositionTicks": secs_to_ticks(p.position),
            "IsPlaying": !p.paused,
            "PlaylistItemId": self.open,
        });
        Do::Request(what, body)
    }

    fn handle(&mut self, event: Event, now: f64, playing: bool, out: &mut Vec<Do>) {
        match event {
            Event::Connected => {
                // Without this the server forgets about members that lost their connection.
                if let Some(group) = &self.group {
                    out.push(Do::Rejoin(group.group_id.clone()));
                }
            }
            Event::Joined(group) => {
                self.group = Some(group);
                self.queue = None;
                self.order = None;
                self.due = false;
            }
            Event::Left(why) => {
                *self = Self::default();
                out.extend(why.map(|w| Do::Say(w.into())));
                out.push(Do::Left);
            }
            Event::Failed(e) => {
                out.push(Do::Say(e));
                if self.group.is_none() {
                    out.push(Do::Left);
                }
            }
            Event::UserJoined(name) => {
                if let Some(group) = &mut self.group {
                    out.push(Do::Say(format!("{name} joined the group")));
                    group.participants.push(name);
                }
            }
            Event::UserLeft(name) => {
                if let Some(group) = &mut self.group {
                    if let Some(at) = group.participants.iter().position(|p| *p == name) {
                        group.participants.remove(at);
                    }
                    out.push(Do::Say(format!("{name} left the group")));
                }
            }
            Event::State(state) => {
                if let Some(group) = &mut self.group {
                    group.state = state;
                }
            }
            Event::Queue(queue) => self.take_queue(queue, now, playing, out),
            Event::Order(order) => self.take_order(order),
        }
    }

    fn take_queue(&mut self, queue: Queue, now: f64, playing: bool, out: &mut Vec<Do>) {
        if self.group.is_none() || self.queue.as_ref().is_some_and(|q| queue.updated <= q.updated) {
            return;
        }
        let before = self.place().map(str::to_owned);
        self.queue = Some(queue);
        let reason = self.queue.as_ref().map_or("", |q| q.reason.as_str());
        let changed = self.place() != before.as_deref();
        let restarts = matches!(reason, "NewPlaylist" | "SetCurrentItem" | "NextItem" | "PreviousItem");
        if self.away {
            // Something new is an invitation to come back.
            if reason != "NewPlaylist" {
                return;
            }
            self.away = false;
            out.push(Do::Request("SetIgnoreWait", json!({ "IgnoreWait": false })));
        }
        if restarts || changed {
            self.open_current(now, playing, out);
        }
    }

    fn open_current(&mut self, now: f64, playing: bool, out: &mut Vec<Do>) {
        let Some((item, place)) = self.queue.as_ref().and_then(|q| q.current()).cloned() else { return };
        self.owes_ready = true;
        self.stalled_since = None;
        if playing && self.open.as_ref() == Some(&place) {
            out.push(Do::Pause);
            return;
        }
        let position = self.position(now);
        if self.order.as_ref().is_some_and(|o| o.place != place) {
            self.order = None;
            self.due = false;
        }
        self.open = Some(place);
        out.push(Do::Open(item, position));
    }

    fn take_order(&mut self, order: Order) {
        if self.group.is_none() || self.order.as_ref() == Some(&order) {
            return;
        }
        let about_now = match order.action {
            // A stop may be older than what the group has started since.
            Action::Stop => self.queue.as_ref().is_none_or(|q| order.emitted >= q.updated),
            _ => self.place() == Some(&order.place),
        };
        if about_now {
            self.order = Some(order);
            self.due = true;
            self.prepared = false;
        }
    }

    fn set_speed(&mut self, speed: f64, out: &mut Vec<Do>) {
        if self.speed != speed {
            self.speed = speed;
            out.push(Do::Speed(speed));
        }
    }

    /// Runs often while something is open.
    fn step(&mut self, now: f64, p: &Playback, out: &mut Vec<Do>) {
        if self.group.is_none() || self.away || self.open.is_none() {
            return;
        }
        if !p.ready {
            // Opening something, or opening it again with other tracks or quality.
            if !self.owes_ready {
                self.owes_ready = true;
                out.push(self.state_request("Buffering", now, p));
            }
            return;
        }
        if self.due {
            self.carry_out(now, p, out);
            return;
        }
        if self.owes_ready {
            if p.settled && !p.buffering {
                self.owes_ready = false;
                self.stalled_since = None;
                out.push(self.state_request("Ready", now, &Playback { paused: true, ..*p }));
            }
            return;
        }
        let Some(order) = self.order.as_ref().filter(|o| o.action == Action::Play) else { return };
        if p.buffering {
            let since = *self.stalled_since.get_or_insert(now);
            if now - since > STALLED_AFTER {
                self.owes_ready = true;
                out.push(self.state_request("Buffering", now, p));
                out.push(Do::Pause);
            }
            return;
        }
        self.stalled_since = None;
        if p.paused || !p.settled || now < self.next_check {
            return;
        }
        self.next_check = now + 0.5;
        let behind = order.position + (now - order.when) - p.position;
        if behind.abs() > JUMP_FROM {
            // A slow connection may never catch up, so this has an end.
            if self.jumps < 5 {
                self.jumps += 1;
                self.next_check = now + 3.0;
                out.push(Do::Jump(p.position + behind + 0.2));
            }
            self.set_speed(1.0, out);
        } else if behind.abs() > TOLERANCE {
            // Two decimals are inaudible steps and avoid setting it all the time.
            let speed = 1.0 + (behind * 0.5).clamp(-0.1, 0.1);
            self.set_speed((speed * 100.0).round() / 100.0, out);
        } else if behind.abs() < TOLERANCE / 3.0 {
            self.jumps = 0;
            self.set_speed(1.0, out);
        }
    }

    fn carry_out(&mut self, now: f64, p: &Playback, out: &mut Vec<Do>) {
        let Some(order) = self.order.clone() else { return };
        if order.action == Action::Play && !self.prepared {
            self.prepared = true;
            let target = order.position + (now - order.when).max(0.0);
            if (target - p.position).abs() > 0.1 {
                // Being late, it has to land a little further on.
                let lead = if now > order.when { 0.2 } else { 0.0 };
                out.push(Do::Jump(target + lead));
            }
        }
        if now < order.when {
            return;
        }
        self.due = false;
        self.set_speed(1.0, out);
        match order.action {
            Action::Play => {
                self.owes_ready = false;
                self.jumps = 0;
                self.next_check = now + 1.0;
                self.stalled_since = None;
                out.push(Do::Play);
            }
            Action::Pause => {
                out.push(Do::Pause);
                if (order.position - p.position).abs() > 0.05 {
                    out.push(Do::Jump(order.position));
                }
            }
            Action::Seek => {
                out.push(Do::Pause);
                out.push(Do::Jump(order.position));
                self.owes_ready = true;
            }
            Action::Stop => {
                self.open = None;
                self.owes_ready = false;
                out.push(Do::Close);
            }
        }
    }

    fn wish(&mut self, wish: Wish, out: &mut Vec<Do>) {
        let next = json!({ "PlaylistItemId": self.place() });
        match wish {
            Wish::Pause => out.extend([Do::Pause, Do::Request("Pause", json!({}))]),
            Wish::Play => out.push(Do::Request("Unpause", json!({}))),
            Wish::Seek(to) => out.push(Do::Request("Seek", json!({ "PositionTicks": secs_to_ticks(to) }))),
            Wish::Next if self.has_next() => out.push(Do::Request("NextItem", next)),
            Wish::Next => {}
            Wish::Ended => {
                self.open = None;
                self.owes_ready = false;
                self.due = false;
                out.push(if self.has_next() { Do::Request("NextItem", next) } else { Do::Close });
            }
        }
    }

    /// The user closed the player. The others go on without waiting.
    fn step_away(&mut self, out: &mut Vec<Do>) {
        if self.group.is_some() && self.open.take().is_some() {
            self.away = true;
            self.owes_ready = false;
            self.due = false;
            out.push(Do::Request("SetIgnoreWait", json!({ "IgnoreWait": true })));
        }
    }

    fn come_back(&mut self, now: f64, out: &mut Vec<Do>) {
        self.away = false;
        out.push(Do::Request("SetIgnoreWait", json!({ "IgnoreWait": false })));
        self.open_current(now, false, out);
    }

    fn waits_for_others(&self) -> bool {
        !self.owes_ready && self.group.as_ref().is_some_and(|g| g.state == "Waiting")
    }
}

// ------------------------------------------------------------------ session

/// Membership in a group, from the moment the user asks for it.
pub struct SyncPlay {
    link: Link,
    engine: Engine,
    /// Tracks this user picked for what they started.
    pub choice: TrackChoice,
    pending: Vec<Do>,
}

impl SyncPlay {
    fn start(ctx: &egui::Context, client: Arc<Client>, call: Call) -> Self {
        let link = Link::open(ctx, client);
        link.send(call);
        let engine = Engine { speed: 1.0, ..Default::default() };
        Self { link, engine, choice: TrackChoice::default(), pending: vec![] }
    }

    pub fn create(ctx: &egui::Context, client: Arc<Client>, name: &str) -> Self {
        Self::start(ctx, client, Call::New(name.to_owned()))
    }

    pub fn join(ctx: &egui::Context, client: Arc<Client>, id: &str) -> Self {
        Self::start(ctx, client, Call::Join(id.to_owned()))
    }

    /// `None` until the server has confirmed it.
    pub fn group(&self) -> Option<&Group> {
        self.engine.group.as_ref()
    }

    pub fn leave(self) {
        self.link.send(Call::Leave);
    }

    pub fn play(&mut self, item: Item, start: Option<f64>, choice: TrackChoice) {
        self.choice = choice;
        self.link.send(Call::Play(Box::new(item), start));
    }

    /// The group watches something that this user has closed.
    pub fn can_come_back(&self) -> bool {
        self.engine.away && self.engine.place().is_some()
    }

    pub fn come_back(&mut self) {
        let now = self.now();
        self.engine.come_back(now, &mut self.pending);
    }

    pub fn step_away(&mut self) {
        self.engine.step_away(&mut self.pending);
    }

    pub fn has_next(&self) -> bool {
        self.engine.has_next()
    }

    pub fn note(&self) -> Option<&'static str> {
        self.engine.waits_for_others().then_some("Waiting for the others")
    }

    fn now(&self) -> f64 {
        self.link.now().unwrap_or_else(unix_now)
    }

    /// Returns what the app has to do now, and schedules the next look.
    pub fn tick(&mut self, ctx: &egui::Context, playback: Option<Playback>, wishes: Vec<Wish>) -> Vec<Do> {
        let mut out = std::mem::take(&mut self.pending);
        let now = self.now();
        while let Ok(event) = self.link.events.try_recv() {
            self.engine.handle(event, now, playback.is_some(), &mut out);
        }
        for wish in wishes {
            self.engine.wish(wish, &mut out);
        }
        // What was just asked of the player shows in `playback` only next time.
        if let (Some(p), Some(_), true) = (&playback, self.link.now(), out.is_empty()) {
            self.engine.step(now, p, &mut out);
        }
        if playback.is_some() {
            let until = self.engine.order.as_ref().filter(|_| self.engine.due).map_or(0.25, |o| o.when - now);
            ctx.request_repaint_after(Duration::from_secs_f64(until.clamp(0.0, 0.25)));
        }
        let mut rest = vec![];
        for action in out {
            match action {
                Do::Request(path, body) => self.link.send(Call::Simple(path, body)),
                Do::Rejoin(id) => self.link.send(Call::Join(id)),
                other => rest.push(other),
            }
        }
        rest
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queue(reason: &str, updated: f64, index: usize) -> Event {
        let items = vec![("film".to_owned(), "p0".to_owned()), ("next".to_owned(), "p1".to_owned())];
        Event::Queue(Queue { reason: reason.into(), updated, items, index, start: 5.0, playing: false })
    }

    fn order(action: Action, place: &str, when: f64, position: f64) -> Event {
        Event::Order(Order { action, place: place.into(), when, position, emitted: when - 0.5 })
    }

    fn joined() -> Engine {
        let mut e = Engine { speed: 1.0, ..Default::default() };
        e.handle(Event::Joined(Group { group_id: "g".into(), ..Default::default() }), 0.0, false, &mut vec![]);
        e
    }

    fn names(out: &[Do]) -> Vec<String> {
        out.iter()
            .map(|d| match d {
                Do::Request(path, _) => (*path).to_owned(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    fn handle(e: &mut Engine, event: Event, now: f64, playing: bool) -> Vec<String> {
        let mut out = vec![];
        e.handle(event, now, playing, &mut out);
        names(&out)
    }

    fn step(e: &mut Engine, now: f64, p: Playback) -> Vec<String> {
        let mut out = vec![];
        e.step(now, &p, &mut out);
        names(&out)
    }

    fn at(position: f64, paused: bool) -> Playback {
        Playback { ready: true, settled: true, position, paused, buffering: false }
    }

    #[test]
    fn everyone_starts_at_the_same_moment() {
        let mut e = joined();
        assert_eq!(handle(&mut e, queue("NewPlaylist", 10.0, 0), 11.0, false), [r#"Open("film", 5.0)"#]);
        assert!(step(&mut e, 12.0, Playback::default()).is_empty());
        assert_eq!(step(&mut e, 13.0, at(5.0, true)), ["Ready"]);
        assert!(step(&mut e, 13.1, at(5.0, true)).is_empty());
        handle(&mut e, order(Action::Play, "p0", 15.0, 5.0), 14.0, true);
        assert!(step(&mut e, 14.5, at(5.0, true)).is_empty());
        assert_eq!(step(&mut e, 15.0, at(5.0, true)), ["Play"]);
        // In step, a little behind, far behind.
        assert!(step(&mut e, 17.0, at(7.0, false)).is_empty());
        assert_eq!(step(&mut e, 18.0, at(7.84, false)), ["Speed(1.08)"]);
        assert_eq!(step(&mut e, 19.0, at(9.0, false)), ["Speed(1.0)"]);
        assert_eq!(step(&mut e, 20.0, at(6.0, false)), ["Jump(10.2)"]);
    }

    #[test]
    fn joining_late_lands_where_the_others_are() {
        let mut e = joined();
        let Event::Queue(mut q) = queue("NewPlaylist", 10.0, 0) else { unreachable!() };
        q.playing = true;
        assert_eq!(handle(&mut e, Event::Queue(q), 40.0, false), [r#"Open("film", 35.0)"#]);
        assert_eq!(step(&mut e, 42.0, at(35.0, true)), ["Ready"]);
        handle(&mut e, order(Action::Play, "p0", 10.0, 5.0), 42.0, true);
        assert_eq!(step(&mut e, 42.5, at(35.0, true)), ["Jump(37.7)", "Play"]);
    }

    #[test]
    fn a_jump_is_confirmed_once_it_is_done() {
        let mut e = joined();
        handle(&mut e, queue("NewPlaylist", 10.0, 0), 11.0, false);
        step(&mut e, 13.0, at(5.0, true));
        handle(&mut e, order(Action::Seek, "p0", 14.0, 60.0), 14.0, true);
        assert_eq!(step(&mut e, 14.0, at(9.0, false)), ["Pause", "Jump(60.0)"]);
        assert!(step(&mut e, 14.1, Playback { settled: false, ..at(9.0, true) }).is_empty());
        assert_eq!(step(&mut e, 14.4, at(60.0, true)), ["Ready"]);
    }

    #[test]
    fn a_stall_makes_the_group_wait() {
        let mut e = joined();
        handle(&mut e, queue("NewPlaylist", 10.0, 0), 11.0, false);
        step(&mut e, 13.0, at(5.0, true));
        handle(&mut e, order(Action::Play, "p0", 14.0, 5.0), 14.0, true);
        assert_eq!(step(&mut e, 14.0, at(5.0, true)), ["Play"]);
        let stalled = Playback { buffering: true, ..at(6.0, false) };
        assert!(step(&mut e, 15.0, stalled).is_empty());
        assert_eq!(step(&mut e, 16.1, stalled), ["Buffering", "Pause"]);
        assert!(step(&mut e, 17.0, Playback { paused: true, ..stalled }).is_empty());
        assert_eq!(step(&mut e, 18.0, at(6.0, true)), ["Ready"]);
    }

    #[test]
    fn old_news_and_other_items_are_ignored() {
        let mut e = joined();
        handle(&mut e, queue("NewPlaylist", 10.0, 0), 11.0, false);
        assert!(handle(&mut e, queue("NewPlaylist", 10.0, 0), 11.0, true).is_empty());
        handle(&mut e, order(Action::Play, "p1", 12.0, 0.0), 12.0, true);
        handle(&mut e, order(Action::Stop, "", 9.0, 0.0), 12.0, true);
        assert!(e.order.is_none());
        assert_eq!(handle(&mut e, queue("NextItem", 20.0, 1), 20.0, true), [r#"Open("next", 5.0)"#]);
        // Only more entries in the queue.
        assert!(handle(&mut e, queue("Queue", 21.0, 1), 21.0, true).is_empty());
    }

    #[test]
    fn leaving_the_player_lets_the_others_go_on() {
        let mut e = joined();
        handle(&mut e, queue("NewPlaylist", 10.0, 0), 11.0, false);
        let mut out = vec![];
        e.step_away(&mut out);
        assert_eq!(names(&out), ["SetIgnoreWait"]);
        handle(&mut e, order(Action::Play, "p0", 14.0, 5.0), 14.0, false);
        out.clear();
        e.come_back(24.0, &mut out);
        assert_eq!(names(&out), ["SetIgnoreWait", r#"Open("film", 15.0)"#]);
        assert_eq!(step(&mut e, 25.0, at(15.0, true)), ["Jump(16.2)", "Play"]);
    }

    #[test]
    fn at_the_end_the_next_item_follows() {
        let mut e = joined();
        handle(&mut e, queue("NewPlaylist", 10.0, 0), 11.0, false);
        let mut out = vec![];
        e.wish(Wish::Ended, &mut out);
        assert_eq!(names(&out), ["NextItem"]);
        handle(&mut e, queue("NextItem", 20.0, 1), 20.0, true);
        out.clear();
        e.wish(Wish::Ended, &mut out);
        assert_eq!(names(&out), ["Close"]);
    }
}
