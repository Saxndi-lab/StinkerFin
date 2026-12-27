//! Shows what is playing as a Discord status, through the Discord desktop app's
//! local connection (a named pipe). Nothing is sent over the internet from here,
//! and only titles and times are shared, never the server's address.

use std::io::{self, Read, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// How often to look for Discord while it isn't running.
const RETRY: Duration = Duration::from_secs(15);
/// Repeating the status notices when Discord was restarted.
const HEARTBEAT: Duration = Duration::from_secs(30);
/// Discord accepts five updates in 20 seconds.
const MIN_GAP: Duration = Duration::from_secs(4);

#[derive(Clone, Debug)]
pub struct Presence {
    pub title: String,
    pub subtitle: String,
    pub music: bool,
    /// Start and end as Unix seconds. `None` while paused.
    pub span: Option<(i64, i64)>,
}

impl Presence {
    /// Turns a playback position into the wall-clock span Discord wants.
    pub fn span_at(position: f64, duration: f64, speed: f64) -> Option<(i64, i64)> {
        if duration <= 0.0 || speed <= 0.0 {
            return None;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs_f64();
        let start = now - position / speed;
        Some((start as i64, (start + duration / speed) as i64))
    }

    /// Whether Discord would show the same thing. Rounding moves times by a second.
    pub fn same_as(&self, other: &Presence) -> bool {
        let close = match (self.span, other.span) {
            (Some(a), Some(b)) => (a.0 - b.0).abs() <= 2 && (a.1 - b.1).abs() <= 2,
            (a, b) => a == b,
        };
        close && self.title == other.title && self.subtitle == other.subtitle && self.music == other.music
    }

    fn activity(&self) -> Value {
        let mut state = self.subtitle.clone();
        if self.span.is_none() {
            state = if state.is_empty() { "Paused".into() } else { format!("Paused · {state}") };
        }
        let mut a = json!({
            "type": if self.music { 2 } else { 3 }, // Listening, Watching
            "details": fit(&self.title),
            "status_display_type": 2, // The short status names the title, not the app.
            "instance": false,
        });
        if !state.is_empty() {
            a["state"] = json!(fit(&state));
        }
        if let Some((start, end)) = self.span {
            a["timestamps"] = json!({"start": start, "end": end});
        }
        a
    }
}

/// Discord rejects texts shorter than 2 or longer than 128 characters.
fn fit(s: &str) -> String {
    let n = s.chars().count();
    if n > 128 {
        s.chars().take(127).chain(['…']).collect()
    } else if n < 2 {
        format!("{s}\u{200B}\u{200B}")
    } else {
        s.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Off,
    /// The Discord desktop app isn't running.
    Searching,
    Connected,
    Rejected(String),
}

enum Message {
    /// The application id, or `None` to disconnect.
    Use(Option<String>),
    Show(Option<Presence>),
}

pub struct Discord {
    tx: Sender<Message>,
    status: Arc<Mutex<Status>>,
    shown: Option<Presence>,
}

/// An application id is a number of 17 to 20 digits.
pub fn is_app_id(id: &str) -> bool {
    (17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

impl Discord {
    pub fn new(notify: impl Fn() + Send + 'static) -> Self {
        Self::with_opener(notify, open)
    }

    fn with_opener<S: Read + Write>(
        notify: impl Fn() + Send + 'static,
        open: impl Fn() -> Option<S> + Send + 'static,
    ) -> Self {
        let (tx, rx) = channel();
        let status = Arc::new(Mutex::new(Status::Off));
        let shared = status.clone();
        std::thread::spawn(move || {
            run(&rx, open, |s| {
                let mut current = shared.lock().unwrap();
                if *current != s {
                    *current = s;
                    drop(current);
                    notify();
                }
            });
        });
        Self { tx, status, shown: None }
    }

    /// Connects with this application id, or disconnects.
    pub fn configure(&self, enabled: bool, app_id: &str) {
        let id = (enabled && is_app_id(app_id)).then(|| app_id.to_owned());
        let _ = self.tx.send(Message::Use(id));
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// Cheap to call often: only real changes are passed on.
    pub fn show(&mut self, presence: Option<Presence>) {
        let same = match (&self.shown, &presence) {
            (Some(a), Some(b)) => a.same_as(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if !same {
            self.shown = presence.clone();
            let _ = self.tx.send(Message::Show(presence));
        }
    }
}

fn run<S: Read + Write>(rx: &Receiver<Message>, open: impl Fn() -> Option<S>, set_status: impl Fn(Status)) {
    let mut app_id: Option<String> = None;
    let mut wanted: Option<Presence> = None;
    let mut link: Option<S> = None;
    let mut nonce = 0u64;
    // When to act next without a message; `None` waits for one.
    let mut due: Option<Instant> = None;
    let mut last_sent: Option<Instant> = None;

    loop {
        let message = match due {
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
        };
        match message {
            Ok(Message::Use(id)) => {
                if id == app_id {
                    continue;
                }
                app_id = id;
                due = app_id.is_some().then(Instant::now);
                if app_id.is_none() {
                    set_status(Status::Off);
                }
                link = None; // Discord clears the status when the connection closes.
                continue;
            }
            Ok(Message::Show(p)) => {
                wanted = p;
                if link.is_some() {
                    let earliest = last_sent.map_or(Instant::now(), |t| t + MIN_GAP);
                    due = Some(earliest.max(Instant::now()));
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }

        let Some(id) = &app_id else {
            due = None;
            continue;
        };
        if link.is_none() {
            let Some(mut s) = open() else {
                set_status(Status::Searching);
                due = Some(Instant::now() + RETRY);
                continue;
            };
            match handshake(&mut s, id) {
                Ok(()) => {
                    set_status(Status::Connected);
                    link = Some(s);
                }
                Err(Failure::Refused(why)) => {
                    // Asking again with the same id won't help.
                    set_status(Status::Rejected(why));
                    due = None;
                    continue;
                }
                Err(Failure::Lost) => {
                    set_status(Status::Searching);
                    due = Some(Instant::now() + RETRY);
                    continue;
                }
            }
        }
        if let Some(s) = &mut link {
            nonce += 1;
            match set_activity(s, wanted.as_ref(), nonce) {
                Ok(()) => {
                    last_sent = Some(Instant::now());
                    due = Some(Instant::now() + HEARTBEAT);
                }
                Err(_) => {
                    link = None;
                    due = Some(Instant::now() + Duration::from_secs(1));
                }
            }
        }
    }
}

// ------------------------------------------------------------------ protocol

enum Failure {
    /// Discord answered and said no.
    Refused(String),
    Lost,
}

impl From<io::Error> for Failure {
    fn from(_: io::Error) -> Self {
        Failure::Lost
    }
}

fn write_frame(s: &mut impl Write, op: u32, body: &Value) -> io::Result<()> {
    let body = body.to_string();
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend(op.to_le_bytes());
    out.extend((body.len() as u32).to_le_bytes());
    out.extend(body.as_bytes());
    s.write_all(&out)?;
    s.flush()
}

fn read_frame(s: &mut impl Read) -> io::Result<(u32, Value)> {
    let mut head = [0u8; 8];
    s.read_exact(&mut head)?;
    let [a, b, c, d, e, f, g, h] = head;
    let (op, len) = (u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h]));
    if len > 1024 * 1024 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; len as usize];
    s.read_exact(&mut body)?;
    Ok((op, serde_json::from_slice(&body).unwrap_or_default()))
}

/// Reads until `accept` recognises a frame, answering pings on the way.
fn wait_for<S: Read + Write>(s: &mut S, accept: impl Fn(&Value) -> bool) -> Result<Value, Failure> {
    loop {
        let (op, body) = read_frame(s)?;
        match op {
            PING => write_frame(s, PONG, &body)?,
            CLOSE => {
                let why = body["message"].as_str().unwrap_or("Discord closed the connection");
                return Err(Failure::Refused(why.to_owned()));
            }
            FRAME if accept(&body) => return Ok(body),
            _ => {}
        }
    }
}

fn handshake<S: Read + Write>(s: &mut S, app_id: &str) -> Result<(), Failure> {
    write_frame(s, HANDSHAKE, &json!({"v": 1, "client_id": app_id}))?;
    wait_for(s, |b| b["evt"] == "READY").map(|_| ())
}

fn set_activity<S: Read + Write>(s: &mut S, presence: Option<&Presence>, nonce: u64) -> Result<(), Failure> {
    let nonce = nonce.to_string();
    let mut args = json!({"pid": std::process::id()});
    if let Some(p) = presence {
        args["activity"] = p.activity();
    }
    write_frame(s, FRAME, &json!({"cmd": "SET_ACTIVITY", "args": args, "nonce": nonce}))?;
    let reply = wait_for(s, |b| b["nonce"] == nonce.as_str())?;
    if reply["evt"] == "ERROR" {
        eprintln!("Discord refused the status: {}", reply["data"]["message"]);
    }
    Ok(())
}

#[cfg(windows)]
fn open() -> Option<std::fs::File> {
    (0..10).find_map(|n| open_pipe(&format!(r"\\.\pipe\discord-ipc-{n}")))
}

#[cfg(windows)]
fn open_pipe(path: &str) -> Option<std::fs::File> {
    std::fs::File::options().read(true).write(true).open(path).ok()
}

#[cfg(unix)]
fn open() -> Option<std::os::unix::net::UnixStream> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into());
    let dir = std::path::PathBuf::from(dir);
    (0..10).find_map(|n| std::os::unix::net::UnixStream::connect(dir.join(format!("discord-ipc-{n}"))).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "123456789012345678";

    fn presence(span: Option<(i64, i64)>) -> Presence {
        Presence { title: "Aurora Drift".into(), subtitle: "2021".into(), music: false, span }
    }

    /// A one-connection stand-in for Discord over a real pipe or socket.
    #[cfg(windows)]
    fn server(name: &str) -> (std::fs::File, String) {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
        let path = format!(r"\\.\pipe\{name}-{}", std::process::id());
        let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: `wide` is null-terminated, and the checked handle is owned by the File.
        let file = unsafe {
            let h = CreateNamedPipeW(
                wide.as_ptr(),
                PIPE_ACCESS_DUPLEX,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                65536,
                65536,
                0,
                std::ptr::null(),
            );
            assert!(!h.is_null() && h as isize != -1, "create pipe");
            std::fs::File::from_raw_handle(h as _)
        };
        (file, path)
    }

    fn talk<S: Read + Write + Send + 'static>(
        mut peer: S,
        accept: impl FnOnce(&S),
        client: impl Fn() -> Option<S> + Send + 'static,
    ) {
        let mut discord = Discord::with_opener(|| {}, client);
        discord.show(Some(presence(Some((100, 200)))));
        discord.configure(true, ID);
        accept(&peer);

        let (op, hello) = read_frame(&mut peer).unwrap();
        assert_eq!((op, hello["client_id"].as_str()), (HANDSHAKE, Some(ID)));
        write_frame(&mut peer, FRAME, &json!({"cmd": "DISPATCH", "evt": "READY"})).unwrap();

        let (_, set) = read_frame(&mut peer).unwrap();
        assert_eq!(set["cmd"], "SET_ACTIVITY");
        let a = &set["args"]["activity"];
        assert_eq!((a["type"].as_i64(), a["details"].as_str()), (Some(3), Some("Aurora Drift")));
        assert_eq!(a["timestamps"], json!({"start": 100, "end": 200}));
        // A ping in between must not be mistaken for the answer.
        write_frame(&mut peer, PING, &json!({"n": 1})).unwrap();
        assert_eq!(read_frame(&mut peer).unwrap(), (PONG, json!({"n": 1})));
        write_frame(&mut peer, FRAME, &json!({"cmd": "SET_ACTIVITY", "nonce": set["nonce"]})).unwrap();
        assert_eq!(discord.status(), Status::Connected);

        // Stopping clears the status.
        discord.show(None);
        let (_, clear) = read_frame(&mut peer).unwrap();
        assert!(clear["args"].get("activity").is_none());
        write_frame(&mut peer, FRAME, &json!({"nonce": clear["nonce"]})).unwrap();

        // Switching the feature off hangs up.
        discord.configure(false, ID);
        assert!(read_frame(&mut peer).is_err());
        assert_eq!(discord.status(), Status::Off);
    }

    #[cfg(unix)]
    #[test]
    fn status_is_shown_and_cleared() {
        let (peer, client) = std::os::unix::net::UnixStream::pair().unwrap();
        // Handed over, not cloned: a second handle would keep the socket open.
        let client = Mutex::new(Some(client));
        talk(peer, |_| {}, move || client.lock().unwrap().take());
    }

    #[cfg(windows)]
    #[test]
    fn status_is_shown_and_cleared() {
        let (peer, path) = server("stinkerfin-test");
        let accept = |f: &std::fs::File| {
            use std::os::windows::io::AsRawHandle;
            // SAFETY: a valid pipe handle, used synchronously. It fails harmlessly
            // when the client has already connected.
            unsafe {
                windows_sys::Win32::System::Pipes::ConnectNamedPipe(f.as_raw_handle() as _, std::ptr::null_mut())
            };
        };
        talk(peer, accept, move || open_pipe(&path));
    }

    #[test]
    fn paused_has_no_clock() {
        let a = presence(None).activity();
        assert_eq!(a["state"], "Paused · 2021");
        assert!(a.get("timestamps").is_none());
    }

    #[test]
    fn rounding_is_not_a_change_but_seeking_is() {
        let a = presence(Some((100, 200)));
        assert!(a.same_as(&presence(Some((101, 201)))));
        assert!(!a.same_as(&presence(Some((130, 230)))));
        assert!(!a.same_as(&presence(None)));
    }

    #[test]
    fn texts_fit_discords_limits() {
        assert_eq!(fit("M").chars().count(), 3);
        assert_eq!(fit(&"é".repeat(200)).chars().count(), 128);
        assert_eq!(fit("Up"), "Up");
    }

    #[test]
    fn app_ids_are_checked() {
        assert!(is_app_id(ID));
        assert!(!is_app_id("12345"));
        assert!(!is_app_id("12345678901234567x"));
    }
}
