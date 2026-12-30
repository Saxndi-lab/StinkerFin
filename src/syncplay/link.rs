//! The connection behind SyncPlay: a websocket on which the server announces what the
//! group does, the requests this app makes, and the difference between both clocks.

use std::collections::VecDeque;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use rustls_platform_verifier::BuilderVerifierExt;
use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

use crate::api::{Client, Item, Result, secs_to_ticks, ticks_to_secs};

type AnyError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Group {
    pub group_id: String,
    pub group_name: String,
    /// Idle, Waiting, Paused or Playing.
    pub state: String,
    pub participants: Vec<String>,
}

/// What the group plays.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    pub reason: String,
    /// Times are seconds since 1970 on the server's clock.
    pub updated: f64,
    /// Ids of the items, and of their places in the queue.
    pub items: Vec<(String, String)>,
    pub index: usize,
    pub start: f64,
    pub playing: bool,
}

impl Queue {
    pub fn current(&self) -> Option<&(String, String)> {
        self.items.get(self.index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Play,
    Pause,
    Seek,
    Stop,
}

/// Something that all members do at the same moment.
#[derive(Clone, Debug, PartialEq)]
pub struct Order {
    pub action: Action,
    /// The place in the queue that this is about.
    pub place: String,
    pub when: f64,
    pub position: f64,
    pub emitted: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The websocket is open. Also after it was lost.
    Connected,
    Joined(Group),
    /// Out of the group, with a reason if this wasn't the user's wish.
    Left(Option<&'static str>),
    UserJoined(String),
    UserLeft(String),
    State(String),
    Queue(Queue),
    Order(Order),
    Failed(String),
}

pub enum Call {
    New(String),
    Join(String),
    /// Ends the connection as well.
    Leave,
    /// Plays an item for the whole group. The rest of the show follows an episode.
    Play(Box<Item>, Option<f64>),
    Simple(&'static str, Value),
}

pub struct Link {
    pub events: Receiver<Event>,
    tx: Sender<Call>,
    clock: Arc<Mutex<Clock>>,
    alive: Arc<AtomicBool>,
}

impl Link {
    pub fn open(ctx: &egui::Context, client: Arc<Client>) -> Self {
        let (events_tx, events) = channel();
        let (tx, calls) = channel();
        let clock = Arc::new(Mutex::new(Clock::default()));
        let alive = Arc::new(AtomicBool::new(true));
        let connected = Arc::new(AtomicBool::new(false));
        let repaint = ctx.clone();
        let tell = move |event| {
            let _ = events_tx.send(event);
            repaint.request_repaint();
        };
        {
            let (client, alive, connected, tell) = (client.clone(), alive.clone(), connected.clone(), tell.clone());
            std::thread::spawn(move || listen(&client, &alive, &connected, &tell));
        }
        {
            let (client, alive, clock) = (client.clone(), alive.clone(), clock.clone());
            std::thread::spawn(move || keep_time(&client, &alive, &clock));
        }
        {
            let alive = alive.clone();
            std::thread::spawn(move || {
                call(&client, &calls, &connected, &tell);
                alive.store(false, Ordering::Relaxed);
            });
        }
        Self { events, tx, clock, alive }
    }

    pub fn send(&self, call: Call) {
        let _ = self.tx.send(call);
    }

    /// The time on the server, once it is known.
    pub fn now(&self) -> Option<f64> {
        self.clock.lock().unwrap().offset().map(|offset| unix_now() + offset)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        // The thread that sends requests ends by itself after the last one.
        self.alive.store(false, Ordering::Relaxed);
    }
}

// ----------------------------------------------------------------- requests

fn call(client: &Client, calls: &Receiver<Call>, connected: &AtomicBool, tell: &impl Fn(Event)) {
    let post = |path: &str, body: &Value| client.post(&format!("/SyncPlay/{path}"), &[], body).map(|_| ());
    while let Ok(call) = calls.recv() {
        let joining = matches!(call, Call::New(_) | Call::Join(_));
        // The answer to these comes over the websocket.
        let since = Instant::now();
        while joining && !connected.load(Ordering::Relaxed) && since.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(30));
        }
        if joining && !connected.load(Ordering::Relaxed) {
            // Often a proxy in front of the server that doesn't let websockets through.
            tell(Event::Failed("SyncPlay needs a live connection (WebSocket), and your server or its proxy didn't allow one".into()));
            continue;
        }
        let done = match &call {
            Call::New(name) => post("New", &json!({ "GroupName": name })),
            Call::Join(id) => post("Join", &json!({ "GroupId": id })),
            Call::Leave => {
                let _ = post("Leave", &json!({}));
                return;
            }
            Call::Play(item, start) => play(client, item, *start).and_then(|body| post("SetNewQueue", &body)),
            Call::Simple(path, body) => post(path, body),
        };
        match (done, &call) {
            (Err(e), Call::Simple(path @ ("Ready" | "Buffering" | "SetIgnoreWait"), _)) => {
                eprintln!("SyncPlay {path}: {e}");
            }
            (Err(e), _) => tell(Event::Failed(e)),
            _ => {}
        }
    }
}

fn play(client: &Client, item: &Item, start: Option<f64>) -> Result<Value> {
    let item = client.item(&item.id)?;
    let start = start.unwrap_or_else(|| item.resume_secs());
    let ids: Vec<String> = client.queue_from(&item).into_iter().map(|i| i.id).collect();
    Ok(json!({ "PlayingQueue": ids, "PlayingItemPosition": 0, "StartPositionTicks": secs_to_ticks(start) }))
}

// -------------------------------------------------------------------- clock

/// How far the server's clock is ahead, from the exchange with the least delay.
#[derive(Default)]
struct Clock(VecDeque<(f64, f64)>);

impl Clock {
    fn add(&mut self, sent: f64, received: f64, answered: f64, back: f64) {
        let offset = ((received - sent) + (answered - back)) / 2.0;
        let delay = (back - sent) - (answered - received);
        self.0.push_back((delay.max(0.0), offset));
        if self.0.len() > 8 {
            self.0.pop_front();
        }
    }

    fn best(&self) -> Option<(f64, f64)> {
        self.0.iter().copied().min_by(|a, b| a.0.total_cmp(&b.0))
    }

    fn offset(&self) -> Option<f64> {
        self.best().map(|b| b.1)
    }
}

fn keep_time(client: &Client, alive: &AtomicBool, clock: &Mutex<Clock>) {
    let mut asked = 0;
    let mut next = Instant::now();
    while alive.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
        if Instant::now() < next {
            continue;
        }
        let sent = unix_now();
        let answer: Result<Value> = client.get("/GetUtcTime", &[]);
        let back = unix_now();
        let time = |v: &Value, key: &str| v[key].as_str().and_then(parse_time);
        if let Ok(v) = &answer
            && let (Some(received), Some(answered)) =
                (time(v, "RequestReceptionTime"), time(v, "ResponseTransmissionTime"))
        {
            asked += 1;
            let mut clock = clock.lock().unwrap();
            clock.add(sent, received, answered, back);
            let ping = clock.best().map_or(0.0, |b| b.0 / 2.0);
            drop(clock);
            let _ = client.post("/SyncPlay/Ping", &[], &json!({ "Ping": (ping * 1000.0).round() as i64 }));
        }
        next = Instant::now() + Duration::from_secs(if asked < 4 { 1 } else { 60 });
    }
}

pub fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// Reads "2026-12-27T02:52:22.7589123Z".
fn parse_time(text: &str) -> Option<f64> {
    let (date, time) = text.trim_end_matches('Z').split_once('T')?;
    let time = time.split('+').next()?;
    let mut date = date.split('-').map(|n| n.parse::<i64>().ok());
    let (y, m, d) = (date.next()??, date.next()??, date.next()??);
    let mut time = time.split(':').map(|n| n.parse::<f64>().ok());
    let (h, min, s) = (time.next()??, time.next()??, time.next()??);
    // Days since 1970, counting years from March so that leap days come last.
    let (y, m) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let (era, year) = (y.div_euclid(400), y.rem_euclid(400));
    let days = era * 146_097 + year * 365 + year / 4 - year / 100 + (153 * m + 2) / 5 + d - 1 - 719_468;
    Some(days as f64 * 86400.0 + h * 3600.0 + min * 60.0 + s)
}

pub fn format_time(unix: f64) -> String {
    let millis = (unix * 1000.0).round() as i64;
    let (days, ms) = (millis.div_euclid(86_400_000) + 719_468, millis.rem_euclid(86_400_000));
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let rest = day - (365 * year + year / 4 - year / 100);
    let m = (5 * rest + 2) / 153;
    let d = rest - (153 * m + 2) / 5 + 1;
    let (y, m) = (year + era * 400 + i64::from(m >= 10), if m < 10 { m + 3 } else { m - 9 });
    let (h, min, s) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}.{:03}Z", ms % 1000)
}

// ---------------------------------------------------------------- websocket

enum Stream {
    Plain(TcpStream),
    Secure(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.read(buf),
            Stream::Secure(s) => s.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Stream::Plain(s) => s.write(buf),
            Stream::Secure(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Stream::Plain(s) => s.flush(),
            Stream::Secure(s) => s.flush(),
        }
    }
}

fn connect(client: &Client) -> std::result::Result<WebSocket<Stream>, AnyError> {
    let (secure, rest) = match client.base.split_once("://") {
        Some(("https", rest)) => (true, rest),
        Some((_, rest)) => (false, rest),
        None => return Err("no address".into()),
    };
    let url = format!("{}://{rest}/socket", if secure { "wss" } else { "ws" });
    let mut request = url.into_client_request()?;
    let host = request.uri().host().ok_or("no host")?.to_owned();
    let port = request.uri().port_u16().unwrap_or(if secure { 443 } else { 80 });
    request.headers_mut().insert("Authorization", client.auth_header().parse()?);

    let limit = Duration::from_secs(8);
    let mut last: AnyError = "the name wasn't found".into();
    let mut tcp = None;
    for address in (host.trim_matches(['[', ']']), port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, limit) {
            Ok(s) => {
                tcp = Some(s);
                break;
            }
            Err(e) => last = e.into(),
        }
    }
    let tcp = tcp.ok_or(last)?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(limit))?;
    tcp.set_write_timeout(Some(limit))?;
    let watch = tcp.try_clone()?;
    let stream = if secure {
        let config = ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()?
            .with_platform_verifier()?
            .with_no_client_auth();
        let name = ServerName::try_from(host.trim_matches(['[', ']']).to_owned())?;
        Stream::Secure(Box::new(StreamOwned::new(ClientConnection::new(Arc::new(config), name)?, tcp)))
    } else {
        Stream::Plain(tcp)
    };
    let (socket, _) = tungstenite::client(request, stream).map_err(|e| e.to_string())?;
    watch.set_read_timeout(Some(Duration::from_millis(500)))?;
    Ok(socket)
}

fn listen(client: &Client, alive: &AtomicBool, connected: &AtomicBool, tell: &impl Fn(Event)) {
    let mut pause = 1;
    while alive.load(Ordering::Relaxed) {
        match connect(client) {
            Ok(mut socket) => {
                pause = 1;
                connected.store(true, Ordering::Relaxed);
                tell(Event::Connected);
                if let Err(e) = read(&mut socket, alive, tell) {
                    eprintln!("websocket: {e}");
                }
                connected.store(false, Ordering::Relaxed);
                let _ = socket.close(None);
                let _ = socket.flush();
            }
            Err(e) => eprintln!("websocket: {e}"),
        }
        let since = Instant::now();
        while alive.load(Ordering::Relaxed) && since.elapsed() < Duration::from_secs(pause) {
            std::thread::sleep(Duration::from_millis(100));
        }
        pause = (pause * 2).min(20);
    }
}

fn read(socket: &mut WebSocket<Stream>, alive: &AtomicBool, tell: &impl Fn(Event)) -> tungstenite::Result<()> {
    // The server ends connections that stay silent for longer than it says.
    let mut every = Duration::from_secs(30);
    let mut kept = Instant::now();
    let mut heard = Instant::now();
    while alive.load(Ordering::Relaxed) {
        if kept.elapsed() >= every {
            kept = Instant::now();
            socket.send(Message::text(r#"{"MessageType":"KeepAlive"}"#))?;
        }
        if heard.elapsed() > every * 4 {
            return Err(tungstenite::Error::ConnectionClosed);
        }
        let text = match socket.read() {
            Ok(Message::Text(text)) => text,
            Ok(_) => continue,
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                continue;
            }
            Err(e) => return Err(e),
        };
        heard = Instant::now();
        let message: Value = serde_json::from_str(&text).unwrap_or_default();
        if message["MessageType"] == "ForceKeepAlive" {
            let limit = message["Data"].as_f64().unwrap_or(60.0).max(2.0);
            every = Duration::from_secs_f64(limit / 2.0);
            kept = Instant::now();
            socket.send(Message::text(r#"{"MessageType":"KeepAlive"}"#))?;
        } else if let Some(event) = parse(&message) {
            tell(event);
        }
    }
    Ok(())
}

fn parse(message: &Value) -> Option<Event> {
    let data = &message["Data"];
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let time = |v: &Value| v.as_str().and_then(parse_time).unwrap_or(0.0);
    let secs = |v: &Value| ticks_to_secs(v.as_i64().unwrap_or(0));
    if message["MessageType"] == "SyncPlayCommand" {
        return Some(Event::Order(Order {
            action: match data["Command"].as_str()? {
                "Unpause" => Action::Play,
                "Pause" => Action::Pause,
                "Seek" => Action::Seek,
                "Stop" => Action::Stop,
                _ => return None,
            },
            place: text(&data["PlaylistItemId"]),
            when: time(&data["When"]),
            position: secs(&data["PositionTicks"]),
            emitted: time(&data["EmittedAt"]),
        }));
    }
    if message["MessageType"] != "SyncPlayGroupUpdate" {
        return None;
    }
    let inner = &data["Data"];
    Some(match data["Type"].as_str()? {
        "GroupJoined" => Event::Joined(serde_json::from_value(inner.clone()).ok()?),
        "GroupLeft" => Event::Left(None),
        "NotInGroup" => Event::Left(Some("You're no longer in the group")),
        "GroupDoesNotExist" => Event::Left(Some("That group doesn't exist any more")),
        "LibraryAccessDenied" => Event::Left(Some("The group plays something you can't open")),
        "UserJoined" => Event::UserJoined(text(inner)),
        "UserLeft" => Event::UserLeft(text(inner)),
        "StateUpdate" => Event::State(text(&inner["State"])),
        "PlayQueue" => Event::Queue(Queue {
            reason: text(&inner["Reason"]),
            updated: time(&inner["LastUpdate"]),
            items: inner["Playlist"]
                .as_array()
                .map(|list| list.iter().map(|i| (text(&i["ItemId"]), text(&i["PlaylistItemId"]))).collect())
                .unwrap_or_default(),
            // -1 while nothing is chosen, which then finds no item.
            index: inner["PlayingItemIndex"].as_u64().map_or(usize::MAX, |i| i as usize),
            start: secs(&inner["StartPositionTicks"]),
            playing: inner["IsPlaying"].as_bool().unwrap_or(false),
        }),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_survive_the_round_trip() {
        assert_eq!(parse_time("1970-01-01T00:00:01.5000000Z"), Some(1.5));
        assert_eq!(parse_time("2024-02-29T12:30:00Z"), Some(1_709_209_800.0));
        for text in ["2026-12-31T23:59:59.999Z", "2028-02-29T00:00:00.000Z", "2100-03-01T01:02:03.004Z"] {
            assert_eq!(format_time(parse_time(text).unwrap()), text);
        }
        assert_eq!(parse_time("soon"), None);
    }

    #[test]
    fn the_clock_trusts_the_quickest_answer() {
        let mut clock = Clock::default();
        assert_eq!(clock.offset(), None);
        // The server is 100 s ahead. The first answer was slow on the way back.
        clock.add(10.0, 110.1, 110.1, 12.0);
        clock.add(20.0, 120.1, 120.1, 20.2);
        assert!((clock.offset().unwrap() - 100.0).abs() < 1e-6);
    }

    #[test]
    fn messages_become_events() {
        let read = |text: &str| parse(&serde_json::from_str(text).unwrap());
        let group = r#"{"MessageType":"SyncPlayGroupUpdate","Data":{"GroupId":"g","Type":"GroupJoined",
            "Data":{"GroupId":"g","GroupName":"Film night","State":"Idle","Participants":["Sam"]}}}"#;
        let Some(Event::Joined(g)) = read(group) else { panic!() };
        assert_eq!((g.group_name.as_str(), g.participants.len()), ("Film night", 1));
        let queue = r#"{"MessageType":"SyncPlayGroupUpdate","Data":{"Type":"PlayQueue","Data":{"Reason":"NewPlaylist",
            "LastUpdate":"1970-01-01T00:01:00Z","Playlist":[{"ItemId":"a","PlaylistItemId":"p"}],
            "PlayingItemIndex":0,"StartPositionTicks":20000000,"IsPlaying":true}}}"#;
        let Some(Event::Queue(q)) = read(queue) else { panic!() };
        assert_eq!((q.updated, q.start, q.playing), (60.0, 2.0, true));
        assert_eq!(q.current(), Some(&("a".to_owned(), "p".to_owned())));
        let order = r#"{"MessageType":"SyncPlayCommand","Data":{"PlaylistItemId":"p","When":"1970-01-01T00:01:01Z",
            "PositionTicks":30000000,"Command":"Unpause","EmittedAt":"1970-01-01T00:01:00Z"}}"#;
        let Some(Event::Order(o)) = read(order) else { panic!() };
        assert_eq!((o.action, o.when, o.position, o.emitted), (Action::Play, 61.0, 3.0, 60.0));
        assert_eq!(read(r#"{"MessageType":"UserDataChanged","Data":{}}"#), None);
    }
}
