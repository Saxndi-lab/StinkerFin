//! Plays on another device: a Jellyfin app elsewhere, which is controlled through
//! the server, or a Chromecast. The device fetches the video from the server
//! itself, so this computer only sends commands and shows what the device reports.

mod chromecast;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{Client, Item, Result, TrackChoice, secs_to_ticks, ticks_to_secs};

/// How long a device may take to start something.
const START_LIMIT: Duration = Duration::from_secs(30);
/// What was changed here counts for this long, until the device reports it too.
const HOLD: Duration = Duration::from_millis(1500);

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// The app or the model.
    pub detail: String,
    target: Target,
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// A session on the server.
    App,
    Chromecast(SocketAddr),
}

impl Device {
    pub fn is_chromecast(&self) -> bool {
        matches!(self.target, Target::Chromecast(_))
    }
}

/// Looks for devices, which takes about two seconds.
pub fn find(client: &Client) -> Result<Vec<Device>> {
    let nearby = std::thread::spawn(chromecast::find);
    let apps = sessions(client);
    let mut found = nearby.join().unwrap_or_default();
    match apps {
        Ok(apps) => found.extend(apps.into_iter().filter(|s| s.can_play(client)).map(Session::into_device)),
        Err(e) if found.is_empty() => return Err(e),
        Err(_) => {}
    }
    found.sort_by_key(|d| d.name.to_lowercase());
    Ok(found)
}

// ------------------------------------------------------------- a connection

#[allow(clippy::large_enum_variant)] // One per click.
pub enum Command {
    /// The rest of the show follows an episode.
    Play(Box<Item>, Option<f64>, TrackChoice),
    Pause(bool),
    Seek(f64),
    Next,
    Previous,
    Stop,
    /// From 0 to 100.
    Volume(f64),
    Audio(i64),
    /// -1 for none.
    Subtitle(i64),
}

/// What is known about the device, for the controls.
#[derive(Clone, Default)]
pub struct Status {
    pub ready: bool,
    /// Something was sent and hasn't started yet.
    pub starting: bool,
    pub item: Option<Arc<Item>>,
    pub paused: bool,
    pub volume: Option<f64>,
    pub audio: Option<i64>,
    pub subtitle: Option<i64>,
    position: f64,
    /// When `position` was right.
    at: Option<Instant>,
    /// Until when changes made here win over what the device says.
    hold: Option<Instant>,
    /// To be shown once.
    problem: Option<String>,
    /// Why the connection ended.
    closed: Option<String>,
}

impl Status {
    pub fn duration(&self) -> f64 {
        self.item.as_ref().map_or(0.0, |i| i.runtime_secs())
    }

    pub fn position(&self) -> f64 {
        let since = self.at.filter(|_| !self.paused && !self.starting).map_or(0.0, |at| at.elapsed().as_secs_f64());
        let position = self.position + since;
        if self.duration() > 0.0 { position.min(self.duration()) } else { position }
    }

    fn set_position(&mut self, position: f64) {
        self.position = position;
        self.at = Some(Instant::now());
    }
}

/// A full report from a device.
#[derive(Clone, Debug, Default, PartialEq)]
struct Heard {
    item: Option<String>,
    position: f64,
    paused: bool,
    volume: Option<f64>,
    audio: Option<i64>,
    subtitle: Option<i64>,
}

/// Something to play, with everything the device needs to know.
struct Order {
    items: Vec<Item>,
    start: f64,
    source: Option<String>,
    audio: Option<i64>,
    subtitle: Option<i64>,
}

impl Order {
    fn new(client: &Client, item: &Item, start: Option<f64>, choice: &TrackChoice) -> Result<Self> {
        let item = client.item(&item.id)?;
        let mut order = Self {
            start: start.unwrap_or_else(|| item.resume_secs()),
            source: None,
            audio: None,
            subtitle: None,
            items: vec![],
        };
        if let Some(source) = item.media_sources.first().filter(|_| !choice.is_empty()) {
            order.source = source.id.clone();
            order.audio = choice.audio_index(&source.media_streams);
            order.subtitle = choice.subtitle_index(&source.media_streams);
        }
        order.items = client.queue_from(&item);
        Ok(order)
    }
}

trait Remote {
    fn play(&mut self, order: &Order) -> Result<()>;
    fn command(&mut self, command: &Command) -> Result<()>;
    /// Waits a moment for news. An error means that the connection is gone.
    fn listen(&mut self) -> Result<Option<Heard>>;
    /// Something went wrong on the device, but the connection is fine.
    fn problem(&mut self) -> Option<String> {
        None
    }
    fn leave(&mut self) {}
}

/// A connection to a device. Dropping it leaves the device playing.
pub struct Cast {
    pub device: Device,
    status: Arc<Mutex<Status>>,
    tx: Sender<Command>,
}

impl Cast {
    pub fn connect(ctx: &egui::Context, client: Arc<Client>, device: Device) -> Self {
        let status = Arc::new(Mutex::new(Status::default()));
        let (tx, rx) = channel();
        let worker = Worker {
            client,
            device: device.clone(),
            status: status.clone(),
            ctx: ctx.clone(),
            items: HashMap::new(),
            starting: None,
        };
        std::thread::spawn(move || {
            let status = worker.status.clone();
            let ctx = worker.ctx.clone();
            if let Err(e) = worker.run(&rx) {
                status.lock().unwrap().closed = Some(e);
                ctx.request_repaint();
            }
        });
        Self { device, status, tx }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Something to tell the user, once.
    pub fn problem(&self) -> Option<String> {
        self.status.lock().unwrap().problem.take()
    }

    pub fn closed(&self) -> Option<String> {
        self.status.lock().unwrap().closed.clone()
    }

    pub fn send(&self, command: Command) {
        // Shown right away, because the device's own report takes a moment.
        let mut s = self.status.lock().unwrap();
        match &command {
            Command::Play(..) => s.starting = true,
            Command::Pause(on) => {
                let position = s.position();
                s.set_position(position);
                s.paused = *on;
            }
            Command::Seek(to) => s.set_position(*to),
            Command::Volume(v) => s.volume = Some(*v),
            Command::Audio(i) => s.audio = Some(*i),
            Command::Subtitle(i) => s.subtitle = Some(*i),
            Command::Next | Command::Previous | Command::Stop => {}
        }
        s.hold = Some(Instant::now() + HOLD);
        drop(s);
        let _ = self.tx.send(command);
    }
}

struct Worker {
    client: Arc<Client>,
    device: Device,
    status: Arc<Mutex<Status>>,
    ctx: egui::Context,
    /// Details of what was played, by id.
    items: HashMap<String, Arc<Item>>,
    /// The items of the last order, until one of them plays.
    starting: Option<(Vec<String>, Instant)>,
}

impl Worker {
    fn run(mut self, rx: &Receiver<Command>) -> Result<()> {
        let mut remote: Box<dyn Remote> = match self.device.target {
            Target::App => Box::new(App::new(self.client.clone(), &self.device)),
            Target::Chromecast(at) => Box::new(chromecast::Chromecast::connect(&self.client, &self.device.name, at)?),
        };
        self.change(|s| s.ready = true);
        loop {
            loop {
                match rx.try_recv() {
                    Ok(Command::Play(item, start, choice)) => {
                        let sent = Order::new(&self.client, &item, start, &choice).and_then(|order| {
                            self.starting = Some((order.items.iter().map(|i| i.id.clone()).collect(), Instant::now()));
                            remote.play(&order)
                        });
                        if let Err(e) = sent {
                            self.failed(e);
                        }
                    }
                    Ok(command) => {
                        if let Err(e) = remote.command(&command) {
                            self.change(|s| s.problem = Some(e));
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        remote.leave();
                        return Ok(());
                    }
                }
            }
            if let Some(heard) = remote.listen()? {
                self.take(heard);
            }
            if let Some(problem) = remote.problem() {
                self.failed(problem);
            }
            if self.starting.as_ref().is_some_and(|(_, since)| since.elapsed() > START_LIMIT) {
                let name = self.device.name.clone();
                self.failed(format!("{name} didn't start playing"));
            }
        }
    }

    fn change(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap());
        self.ctx.request_repaint();
    }

    fn failed(&mut self, why: String) {
        self.starting = None;
        self.change(|s| {
            s.starting = false;
            s.problem = Some(why);
        });
    }

    fn take(&mut self, heard: Heard) {
        if let Some((ids, _)) = &self.starting {
            if heard.item.as_ref().is_none_or(|id| !ids.contains(id)) {
                // Still about what was there before.
                return self.change(|s| s.volume = heard.volume.or(s.volume));
            }
            self.starting = None;
        }
        let item = heard.item.as_ref().and_then(|id| {
            if !self.items.contains_key(id) {
                self.items.insert(id.clone(), Arc::new(self.client.item(id).ok()?));
            }
            self.items.get(id).cloned()
        });
        self.change(|s| {
            let fresh = s.item.as_ref().map(|i| &i.id) != item.as_ref().map(|i| &i.id) || s.starting;
            s.starting = false;
            s.item = item;
            if fresh || s.hold.is_none_or(|until| Instant::now() > until) {
                s.set_position(heard.position);
                s.paused = heard.paused;
                s.volume = heard.volume.or(s.volume);
                s.audio = heard.audio;
                s.subtitle = heard.subtitle;
            }
        });
    }
}

// ----------------------------------------------------- other Jellyfin apps

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Session {
    id: String,
    device_id: String,
    device_name: String,
    client: String,
    user_name: Option<String>,
    supports_remote_control: bool,
    playable_media_types: Vec<String>,
    now_playing_item: Option<Playing>,
    play_state: Option<PlayState>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct Playing {
    id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct PlayState {
    position_ticks: Option<i64>,
    is_paused: bool,
    volume_level: Option<f64>,
    audio_stream_index: Option<i64>,
    subtitle_stream_index: Option<i64>,
}

impl Session {
    fn can_play(&self, client: &Client) -> bool {
        self.supports_remote_control
            && self.device_id != client.device_id()
            && self.playable_media_types.iter().any(|t| t == "Video")
    }

    fn into_device(self) -> Device {
        let mut detail = self.client;
        if let Some(user) = self.user_name {
            detail.push_str(&format!("  ·  {user}"));
        }
        Device { id: self.id, name: self.device_name, detail, target: Target::App }
    }

    fn heard(&self) -> Heard {
        let state = self.play_state.clone().unwrap_or_default();
        Heard {
            item: self.now_playing_item.as_ref().map(|i| i.id.clone()),
            position: ticks_to_secs(state.position_ticks.unwrap_or(0)),
            paused: state.is_paused,
            volume: state.volume_level,
            audio: state.audio_stream_index,
            subtitle: state.subtitle_stream_index,
        }
    }
}

fn sessions(client: &Client) -> Result<Vec<Session>> {
    client.get("/Sessions", &[("controllableByUserId", &client.user_id)])
}

struct App {
    client: Arc<Client>,
    id: String,
    name: String,
    asked: Option<Instant>,
    failures: u32,
    last: Heard,
}

impl App {
    fn new(client: Arc<Client>, device: &Device) -> Self {
        Self {
            client,
            id: device.id.clone(),
            name: device.name.clone(),
            asked: None,
            failures: 0,
            last: Heard::default(),
        }
    }

    fn post(&self, path: &str, query: &[(&str, &str)], body: &Value) -> Result<()> {
        self.client.post(&format!("/Sessions/{}{path}", self.id), query, body).map(|_| ())
    }

    fn set(&self, name: &str, argument: &str, value: i64) -> Result<()> {
        self.post("/Command", &[], &json!({ "Name": name, "Arguments": { argument: value.to_string() } }))
    }
}

impl Remote for App {
    fn play(&mut self, order: &Order) -> Result<()> {
        let ids: Vec<&str> = order.items.iter().map(|i| i.id.as_str()).collect();
        let (ids, start) = (ids.join(","), secs_to_ticks(order.start).to_string());
        let (audio, subtitle) = (order.audio.map(|i| i.to_string()), order.subtitle.map(|i| i.to_string()));
        let mut query = vec![("playCommand", "PlayNow"), ("itemIds", &ids), ("startPositionTicks", &start)];
        query.push(("startIndex", "0"));
        query.extend(order.source.as_deref().map(|v| ("mediaSourceId", v)));
        query.extend(audio.as_deref().map(|v| ("audioStreamIndex", v)));
        query.extend(subtitle.as_deref().map(|v| ("subtitleStreamIndex", v)));
        self.post("/Playing", &query, &json!({}))
    }

    fn command(&mut self, command: &Command) -> Result<()> {
        self.asked = Some(Instant::now());
        let simple = |path: &str| self.post(&format!("/Playing/{path}"), &[], &json!({}));
        match command {
            Command::Play(..) => Ok(()),
            Command::Pause(true) => simple("Pause"),
            Command::Pause(false) => simple("Unpause"),
            Command::Next => simple("NextTrack"),
            Command::Previous => simple("PreviousTrack"),
            Command::Stop => simple("Stop"),
            Command::Seek(to) => {
                let ticks = secs_to_ticks(*to).to_string();
                self.post("/Playing/Seek", &[("seekPositionTicks", &ticks)], &json!({}))
            }
            Command::Volume(v) => self.set("SetVolume", "Volume", v.round() as i64),
            Command::Audio(i) => self.set("SetAudioStreamIndex", "Index", *i),
            Command::Subtitle(i) => self.set("SetSubtitleStreamIndex", "Index", *i),
        }
    }

    fn listen(&mut self) -> Result<Option<Heard>> {
        std::thread::sleep(Duration::from_millis(120));
        if self.asked.is_some_and(|at| at.elapsed() < Duration::from_secs(1)) {
            return Ok(None);
        }
        let answer = sessions(&self.client);
        self.asked = Some(Instant::now());
        let session = match answer {
            Ok(list) => list.into_iter().find(|s| s.id == self.id),
            // The server may be busy for a moment.
            Err(e) => {
                self.failures += 1;
                return if self.failures < 8 { Ok(None) } else { Err(e) };
            }
        };
        self.failures = 0;
        let Some(session) = session else {
            return Err(format!("{} is no longer connected to your server", self.name));
        };
        // Most apps report only every few seconds. In between, the server repeats the old
        // position, which must not turn the clock back.
        let heard = session.heard();
        let news = heard != self.last;
        self.last = heard.clone();
        Ok(news.then_some(heard))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_become_devices() {
        let client = Client::new("http://x", "me");
        let list: Vec<Session> = serde_json::from_str(
            r#"[{"Id":"a","DeviceId":"tv","DeviceName":"Living room","Client":"Android TV","UserName":"Sam",
                 "SupportsRemoteControl":true,"PlayableMediaTypes":["Audio","Video"],
                 "NowPlayingItem":{"Id":"m1","Name":"Film"},
                 "PlayState":{"PositionTicks":50000000,"IsPaused":true,"VolumeLevel":40,"SubtitleStreamIndex":-1}},
                {"Id":"b","DeviceId":"me","DeviceName":"PC","SupportsRemoteControl":true,"PlayableMediaTypes":["Video"]},
                {"Id":"c","DeviceId":"x","DeviceName":"Speaker","SupportsRemoteControl":true,"PlayableMediaTypes":["Audio"]},
                {"Id":"d","DeviceId":"y","DeviceName":"Script","PlayableMediaTypes":["Video"],"PlayState":null}]"#,
        )
        .unwrap();
        let heard = list[0].heard();
        assert_eq!((heard.item.as_deref(), heard.position, heard.paused), (Some("m1"), 5.0, true));
        assert_eq!((heard.volume, heard.audio, heard.subtitle), (Some(40.0), None, Some(-1)));
        let usable: Vec<Device> =
            list.into_iter().filter(|s| s.can_play(&client)).map(Session::into_device).collect();
        assert_eq!(usable.len(), 1);
        assert_eq!((usable[0].name.as_str(), usable[0].detail.as_str()), ("Living room", "Android TV  ·  Sam"));
    }

    #[test]
    fn the_clock_runs_only_while_playing() {
        let item = Item { run_time_ticks: Some(secs_to_ticks(100.0)), ..Default::default() };
        let mut s = Status { item: Some(Arc::new(item)), ..Default::default() };
        s.position = 40.0;
        s.at = Instant::now().checked_sub(Duration::from_secs(10));
        assert!((s.position() - 50.0).abs() < 0.5);
        s.paused = true;
        assert_eq!(s.position(), 40.0);
        s.paused = false;
        s.position = 95.0;
        assert_eq!(s.position(), 100.0);
    }
}
