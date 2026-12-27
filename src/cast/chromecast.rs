//! Chromecasts: finding them on the network, and the Cast protocol to start and
//! control Jellyfin's receiver app.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};
use serde_json::{Value, json};
use socket2::{Domain, Protocol, Socket, Type};

use super::{Command, Device, Heard, Order, Remote, Target};
use crate::api::{Client, Result, secs_to_ticks, ticks_to_secs};

// ------------------------------------------------------------------ finding

const SERVICE: &str = "_googlecast._tcp.local";
const MDNS: (Ipv4Addr, u16) = (Ipv4Addr::new(224, 0, 0, 251), 5353);

/// Asks the local network. The question comes from an ordinary port, so the answers
/// come straight back and Windows has no reason to ask about its firewall.
pub fn find() -> Vec<Device> {
    let sockets: Vec<UdpSocket> = local_addresses().into_iter().filter_map(|ip| mdns_socket(ip).ok()).collect();
    let question = mdns_question(SERVICE);
    let started = Instant::now();
    let mut asked = 0;
    let mut buf = [0u8; 9000];
    let mut records = vec![];
    while started.elapsed() < Duration::from_millis(2200) {
        // Asked twice, because a packet may get lost.
        if asked == 0 || (asked == 1 && started.elapsed() > Duration::from_millis(800)) {
            asked += 1;
            for socket in &sockets {
                let _ = socket.send_to(&question, MDNS);
            }
        }
        for socket in &sockets {
            while let Ok((n, _)) = socket.recv_from(&mut buf) {
                read_records(&buf[..n], &mut records);
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    devices(&records)
}

/// A computer may be on several networks, such as Wi-Fi and a VPN.
fn local_addresses() -> Vec<Ipv4Addr> {
    let mut out = vec![Ipv4Addr::UNSPECIFIED];
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    if let Ok(found) = (name.as_str(), 0).to_socket_addrs()
        && !name.is_empty()
    {
        out.extend(found.filter_map(|a| match a.ip() {
            IpAddr::V4(ip) if !ip.is_loopback() => Some(ip),
            _ => None,
        }));
    }
    out
}

fn mdns_socket(ip: Ipv4Addr) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.bind(&SocketAddr::from((ip, 0)).into())?;
    if !ip.is_unspecified() {
        socket.set_multicast_if_v4(&ip)?;
    }
    socket.set_multicast_ttl_v4(255)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

fn mdns_question(name: &str) -> Vec<u8> {
    let mut q = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    for label in name.split('.') {
        q.push(label.len() as u8);
        q.extend(label.as_bytes());
    }
    q.extend([0, 0, 12, 0, 1]); // PTR, internet
    q
}

#[derive(Debug, PartialEq)]
enum Record {
    Service { name: String, port: u16, host: String },
    Text { name: String, values: Vec<(String, String)> },
    Address { name: String, ip: Ipv4Addr },
}

/// Reads a name and returns where it ends. Names may point back into the packet.
fn read_name(packet: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut end = None;
    for _ in 0..64 {
        let len = *packet.get(at)? as usize;
        if len & 0xC0 == 0xC0 {
            end = end.or(Some(at + 2));
            at = (len & 0x3F) << 8 | *packet.get(at + 1)? as usize;
        } else if len == 0 {
            return Some((name, end.unwrap_or(at + 1)));
        } else {
            if !name.is_empty() {
                name.push('.');
            }
            name.push_str(&String::from_utf8_lossy(packet.get(at + 1..at + 1 + len)?));
            at += 1 + len;
        }
    }
    None
}

fn read_records(packet: &[u8], out: &mut Vec<Record>) -> Option<()> {
    let number = |at: usize| Some(u16::from_be_bytes([*packet.get(at)?, *packet.get(at + 1)?]));
    let mut at = 12;
    for _ in 0..number(4)? {
        at = read_name(packet, at)?.1 + 4;
    }
    for _ in 0..number(6)? as usize + number(8)? as usize + number(10)? as usize {
        let (name, next) = read_name(packet, at)?;
        let kind = number(next)?;
        let len = number(next + 8)? as usize;
        let start = next + 10;
        let data = packet.get(start..start + len)?;
        at = start + len;
        let record = match kind {
            1 if len == 4 => Record::Address { name, ip: Ipv4Addr::new(data[0], data[1], data[2], data[3]) },
            33 if len > 6 => {
                Record::Service { name, port: number(start + 4)?, host: read_name(packet, start + 6)?.0 }
            }
            16 => {
                let mut values = vec![];
                let mut rest = data;
                while let Some((&n, tail)) = rest.split_first()
                    && let Some(entry) = tail.get(..n as usize)
                {
                    if let Some((key, value)) = String::from_utf8_lossy(entry).split_once('=') {
                        values.push((key.to_owned(), value.to_owned()));
                    }
                    rest = &tail[n as usize..];
                }
                Record::Text { name, values }
            }
            _ => continue,
        };
        out.push(record);
    }
    Some(())
}

fn devices(records: &[Record]) -> Vec<Device> {
    let mut out: Vec<Device> = vec![];
    for record in records {
        let Record::Service { name: instance, port, host } = record else { continue };
        let ip = records.iter().find_map(|r| match r {
            Record::Address { name, ip } if name.eq_ignore_ascii_case(host) => Some(*ip),
            _ => None,
        });
        let text = |key: &str| {
            records.iter().find_map(|r| match r {
                Record::Text { name, values } if name == instance => {
                    values.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
                }
                _ => None,
            })
        };
        let Some(ip) = ip.filter(|_| instance.to_lowercase().ends_with(SERVICE)) else { continue };
        let device = Device {
            id: text("id").unwrap_or_else(|| instance.clone()),
            name: text("fn").unwrap_or_else(|| "Chromecast".into()),
            detail: match text("md") {
                Some(model) if model != "Chromecast" => format!("Google Cast  ·  {model}"),
                _ => "Chromecast".into(),
            },
            target: Target::Chromecast((ip, *port).into()),
        };
        // The first of the capability bits says whether there is a screen.
        let has_screen = text("ca").and_then(|c| c.parse::<u32>().ok()).is_none_or(|c| c & 1 == 1);
        if has_screen && !out.iter().any(|d| d.id == device.id) {
            out.push(device);
        }
    }
    out
}

// ------------------------------------------------------------------ protocol

const CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
const HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
const JELLYFIN: &str = "urn:x-cast:com.connectsdk";
const ME: &str = "sender-0";
const PLATFORM: &str = "receiver-0";
/// Jellyfin's receiver app, unless the server names another.
const APP_ID: &str = "F007D354";

#[derive(Debug, Default, PartialEq)]
struct Message {
    source: String,
    destination: String,
    namespace: String,
    payload: String,
}

impl Message {
    /// A length, then the fields of a CastMessage in protobuf.
    fn encode(&self) -> Vec<u8> {
        let mut m = vec![0x08, 0]; // protocol version 2.1.0
        for (field, text) in [(2u8, &self.source), (3, &self.destination), (4, &self.namespace)] {
            put_text(&mut m, field, text);
        }
        m.extend([0x28, 0]); // the payload is text
        put_text(&mut m, 6, &self.payload);
        let mut out = (m.len() as u32).to_be_bytes().to_vec();
        out.extend(m);
        out
    }

    fn decode(mut data: &[u8]) -> Option<Self> {
        let mut out = Self::default();
        while !data.is_empty() {
            let tag = take_number(&mut data)?;
            if tag & 7 == 0 {
                take_number(&mut data)?;
                continue;
            }
            if tag & 7 != 2 {
                return None;
            }
            let len = usize::try_from(take_number(&mut data)?).ok()?;
            let bytes = data.get(..len)?;
            data = &data[len..];
            let text = String::from_utf8_lossy(bytes).into_owned();
            match tag >> 3 {
                2 => out.source = text,
                3 => out.destination = text,
                4 => out.namespace = text,
                6 => out.payload = text,
                _ => {}
            }
        }
        Some(out)
    }
}

fn put_text(out: &mut Vec<u8>, field: u8, text: &str) {
    out.push(field << 3 | 2);
    let mut n = text.len();
    while n > 0x7F {
        out.push(n as u8 | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
    out.extend(text.as_bytes());
}

fn take_number(data: &mut &[u8]) -> Option<u64> {
    let mut n = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        n |= u64::from(byte & 0x7F) << shift;
        if byte < 0x80 {
            return Some(n);
        }
    }
    None
}

/// Chromecasts sign their own certificates, so there is nothing to check them against.
#[derive(Debug)]
struct AcceptAny(Vec<SignatureScheme>);

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.clone()
    }
}

/// A connection to the device that sends and receives whole messages.
struct Link {
    stream: StreamOwned<ClientConnection, TcpStream>,
    buffer: Vec<u8>,
    pinged: Instant,
    heard: Instant,
}

impl Link {
    fn open(at: SocketAddr) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let schemes = provider.signature_verification_algorithms.supported_schemes();
        let config = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny(schemes)))
            .with_no_client_auth();
        let tls = ClientConnection::new(Arc::new(config), ServerName::from(at.ip()))?;
        let tcp = TcpStream::connect_timeout(&at, Duration::from_secs(6))?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(Duration::from_secs(6)))?;
        tcp.set_write_timeout(Some(Duration::from_secs(6)))?;
        let mut stream = StreamOwned::new(tls, tcp);
        while stream.conn.is_handshaking() {
            stream.conn.complete_io(&mut stream.sock)?;
        }
        stream.sock.set_read_timeout(Some(Duration::from_millis(120)))?;
        Ok(Self { stream, buffer: vec![], pinged: Instant::now(), heard: Instant::now() })
    }

    fn send(&mut self, to: &str, namespace: &str, payload: &Value) -> std::io::Result<()> {
        let message = Message {
            source: ME.into(),
            destination: to.into(),
            namespace: namespace.into(),
            payload: payload.to_string(),
        };
        self.stream.write_all(&message.encode())?;
        self.stream.flush()
    }

    /// The next message, or `None` if there was none for a moment.
    fn receive(&mut self) -> std::io::Result<Option<(Message, Value)>> {
        if self.pinged.elapsed() > Duration::from_secs(5) {
            self.pinged = Instant::now();
            self.send(PLATFORM, HEARTBEAT, &json!({ "type": "PING" }))?;
        }
        if self.heard.elapsed() > Duration::from_secs(20) {
            return Err(ErrorKind::TimedOut.into());
        }
        let mut chunk = [0u8; 8192];
        loop {
            if let Some(size) = self.buffer.first_chunk::<4>().map(|b| u32::from_be_bytes(*b) as usize) {
                // The protocol allows 64 KB. Anything far beyond isn't a Chromecast.
                if size > 1 << 20 {
                    return Err(ErrorKind::InvalidData.into());
                }
                if self.buffer.len() >= 4 + size {
                    let message = Message::decode(&self.buffer[4..4 + size]);
                    self.buffer.drain(..4 + size);
                    self.heard = Instant::now();
                    let Some(message) = message else { continue };
                    let body: Value = serde_json::from_str(&message.payload).unwrap_or_default();
                    if body["type"] == "PING" {
                        self.send(&message.source, HEARTBEAT, &json!({ "type": "PONG" }))?;
                        continue;
                    }
                    return Ok(Some((message, body)));
                }
            }
            match self.stream.read(&mut chunk) {
                Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
                Ok(n) => self.buffer.extend(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Ok(None),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

pub struct Chromecast {
    link: Link,
    name: String,
    app: String,
    /// Where messages for the app go, and what stops it.
    transport: String,
    session: String,
    /// Sent along with every command, so the app can reach the server.
    server: Value,
    request: u64,
    now: Heard,
    news: bool,
    /// A first "stopped" only describes what is playing.
    joined: Option<Instant>,
    problem: Option<String>,
}

impl Chromecast {
    pub fn connect(client: &Client, name: &str, at: SocketAddr) -> Result<Self> {
        let lost = |e: &dyn std::fmt::Display| format!("Couldn't connect to {name}: {e}");
        let address = reachable_address(client)?;
        let info: Value = client.get("/System/Info/Public", &[])?;
        let user: Value = client.get("/Users/Me", &[]).unwrap_or_default();
        let app = user["Configuration"]["CastReceiverId"].as_str().filter(|id| !id.is_empty()).unwrap_or(APP_ID);
        let link = Link::open(at).map_err(|e| lost(&e))?;
        let mut this = Self {
            link,
            name: name.to_owned(),
            app: app.to_owned(),
            transport: String::new(),
            session: String::new(),
            server: json!({
                "userId": client.user_id,
                "deviceId": client.device_id(),
                "accessToken": client.token,
                "serverAddress": address,
                "serverId": info["Id"],
                "serverVersion": info["Version"],
                "receiverName": name,
            }),
            request: 0,
            now: Heard::default(),
            news: false,
            joined: None,
            problem: None,
        };
        this.launch().map_err(|e| lost(&e))?;
        Ok(this)
    }

    /// Joins Jellyfin's app if it runs already, else starts it.
    fn launch(&mut self) -> std::result::Result<(), Box<dyn std::error::Error>> {
        self.link.send(PLATFORM, CONNECTION, &json!({ "type": "CONNECT", "origin": {} }))?;
        self.ask(json!({ "type": "GET_STATUS" }))?;
        let started = Instant::now();
        let mut launched = false;
        while self.transport.is_empty() {
            if started.elapsed() > Duration::from_secs(25) {
                return Err("it didn't start Jellyfin's app".into());
            }
            let Some((_, body)) = self.link.receive()? else { continue };
            match body["type"].as_str() {
                Some("RECEIVER_STATUS") => {
                    self.read_status(&body["status"]);
                    if self.transport.is_empty() && !launched {
                        launched = true;
                        let app = self.app.clone();
                        self.ask(json!({ "type": "LAUNCH", "appId": app }))?;
                    }
                }
                Some("LAUNCH_ERROR") => return Err("it can't run Jellyfin's app".into()),
                _ => {}
            }
        }
        let to = self.transport.clone();
        self.link.send(&to, CONNECTION, &json!({ "type": "CONNECT", "origin": {} }))?;
        self.joined = Some(Instant::now());
        self.tell("Identify", json!({}))?;
        Ok(())
    }

    /// A request to the device itself rather than the app.
    fn ask(&mut self, mut body: Value) -> std::io::Result<()> {
        self.request += 1;
        body["requestId"] = json!(self.request);
        self.link.send(PLATFORM, RECEIVER, &body)
    }

    fn tell(&mut self, command: &str, options: Value) -> std::io::Result<()> {
        let mut body = self.server.clone();
        body["command"] = json!(command);
        body["options"] = options;
        let to = self.transport.clone();
        self.link.send(&to, JELLYFIN, &body)
    }

    fn read_status(&mut self, status: &Value) {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let app = status["applications"].as_array().and_then(|a| a.iter().find(|a| a["appId"] == *self.app));
        self.transport = app.map(|a| text(&a["transportId"])).unwrap_or_default();
        self.session = app.map(|a| text(&a["sessionId"])).unwrap_or_default();
        if let Some(level) = status["volume"]["level"].as_f64() {
            self.now.volume = Some((level * 100.0).round());
            self.news = true;
        }
    }

    fn read_report(&mut self, body: &Value) {
        let joining = self.joined.take_if(|_| true).is_some_and(|at| at.elapsed() < Duration::from_secs(6));
        let data = &body["data"];
        match body["type"].as_str().unwrap_or_default() {
            "playbackstop" if !joining => {
                self.now = Heard { volume: self.now.volume, ..Default::default() };
                self.news = true;
            }
            "connectionerror" => {
                let address = self.server["serverAddress"].as_str().unwrap_or_default();
                self.problem = Some(format!("{} can't reach your server at {address}", self.name));
            }
            "playbackerror" | "error" => self.problem = Some(format!("{} couldn't play this", self.name)),
            _ => {
                let Some(id) = data["ItemId"].as_str() else { return };
                let state = &data["PlayState"];
                self.now = Heard {
                    item: Some(id.to_owned()),
                    position: ticks_to_secs(state["PositionTicks"].as_f64().unwrap_or(0.0) as i64),
                    paused: state["IsPaused"].as_bool().unwrap_or(false),
                    volume: self.now.volume,
                    audio: state["AudioStreamIndex"].as_i64(),
                    subtitle: state["SubtitleStreamIndex"].as_i64(),
                };
                self.news = true;
            }
        }
    }

    fn lost(&self) -> String {
        format!("The connection to {} was lost", self.name)
    }
}

impl Remote for Chromecast {
    fn play(&mut self, order: &Order) -> Result<()> {
        let items: Vec<Value> = order
            .items
            .iter()
            .map(|i| {
                json!({
                    "Id": i.id,
                    "ServerId": self.server["serverId"],
                    "Name": i.name,
                    "Type": i.kind,
                    "MediaType": if i.kind == "Audio" { "Audio" } else { "Video" },
                    "IsFolder": false,
                })
            })
            .collect();
        let mut options =
            json!({ "items": items, "startIndex": 0, "startPositionTicks": secs_to_ticks(order.start) });
        if let Some(v) = &order.source {
            options["mediaSourceId"] = json!(v);
        }
        if let Some(v) = order.audio {
            options["audioStreamIndex"] = json!(v);
        }
        if let Some(v) = order.subtitle {
            options["subtitleStreamIndex"] = json!(v);
        }
        self.joined = None;
        self.tell("PlayNow", options).map_err(|_| self.lost())
    }

    fn command(&mut self, command: &Command) -> Result<()> {
        let sent = match command {
            Command::Play(..) => Ok(()),
            Command::Pause(true) => self.tell("Pause", json!({})),
            Command::Pause(false) => self.tell("Unpause", json!({})),
            Command::Seek(to) => self.tell("Seek", json!({ "position": to })),
            Command::Next => self.tell("NextTrack", json!({})),
            Command::Previous => self.tell("PreviousTrack", json!({})),
            Command::Stop => self.tell("Stop", json!({})),
            Command::Volume(v) => self.ask(json!({ "type": "SET_VOLUME", "volume": { "level": v / 100.0 } })),
            Command::Audio(i) => self.tell("SetAudioStreamIndex", json!({ "index": i })),
            Command::Subtitle(i) => self.tell("SetSubtitleStreamIndex", json!({ "index": i })),
        };
        sent.map_err(|_| self.lost())
    }

    fn listen(&mut self) -> Result<Option<Heard>> {
        if let Some((message, body)) = self.link.receive().map_err(|_| self.lost())? {
            match message.namespace.as_str() {
                RECEIVER if body["type"] == "RECEIVER_STATUS" => {
                    self.read_status(&body["status"]);
                    if self.transport.is_empty() {
                        return Err(format!("Jellyfin was closed on {}", self.name));
                    }
                }
                CONNECTION if body["type"] == "CLOSE" => {
                    return Err(format!("Jellyfin was closed on {}", self.name));
                }
                JELLYFIN => self.read_report(&body),
                _ => {}
            }
        }
        Ok(std::mem::take(&mut self.news).then(|| self.now.clone()))
    }

    fn problem(&mut self) -> Option<String> {
        self.problem.take()
    }

    fn leave(&mut self) {
        // Without anything playing, the app would only sit there.
        if self.now.item.is_none() {
            let session = self.session.clone();
            let _ = self.ask(json!({ "type": "STOP", "sessionId": session }));
        }
        let _ = self.link.send(PLATFORM, CONNECTION, &json!({ "type": "CLOSE" }));
    }
}

/// The server's address as another device can use it. A Chromecast asks Google for
/// names, so it doesn't know those that only exist at home.
fn reachable_address(client: &Client) -> Result<String> {
    let Some((scheme, rest)) = client.base.split_once("://") else { return Ok(client.base.clone()) };
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, format!(":{port}")),
        _ => (authority, String::new()),
    };
    let is_name = host.parse::<Ipv4Addr>().is_err() && !host.starts_with('[');
    let at_home = is_name && scheme == "http" && (!host.contains('.') || host.ends_with(".local"));
    let ip = if at_home { (host, 0).to_socket_addrs().ok() } else { None }
        .and_then(|mut found| found.find_map(|a| if let IpAddr::V4(ip) = a.ip() { Some(ip) } else { None }));
    let is_this_pc = host == "[::1]" || ip.or(host.parse().ok()).is_some_and(|ip| ip.is_loopback());
    if is_this_pc {
        let info: Value = client.get("/System/Info/Public", &[])?;
        return Ok(info["LocalAddress"].as_str().unwrap_or(&client.base).trim_end_matches('/').to_owned());
    }
    Ok(ip.map_or(client.base.clone(), |ip| format!("{scheme}://{ip}{port}{path}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_round_trip() {
        let message = Message {
            source: ME.into(),
            destination: PLATFORM.into(),
            namespace: RECEIVER.into(),
            payload: "é".repeat(5000),
        };
        let bytes = message.encode();
        assert_eq!(u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize, bytes.len() - 4);
        assert_eq!(Message::decode(&bytes[4..]), Some(message));
        assert_eq!(Message::decode(&[0x12, 200, 1]), None);
    }

    #[test]
    fn answers_from_the_network_are_read() {
        assert_eq!(&mdns_question("_a.local")[12..], b"\x02_a\x05local\x00\x00\x0c\x00\x01");

        let mut p = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3];
        let mut add = |name: &[u8], kind: u8, data: &[u8]| {
            p.extend(name);
            p.extend([0, kind, 0x80, 1, 0, 0, 0, 120, 0, data.len() as u8]);
            p.extend(data);
            p.len()
        };
        // "_googlecast._tcp.local" starts at 12, and the instance's name after its record's head.
        let service = b"\x0b_googlecast\x04_tcp\x05local\x00";
        add(service, 12, b"\x04TV-1\xc0\x0c");
        let instance = [0xc0, 12 + service.len() as u8 + 10];
        let mut srv = vec![0, 0, 0, 0, 0x1f, 0x49];
        let host_at = add(&instance, 16, b"\x07id=abcd\x11fn=Wohnzimmer \xc3\xbc.\x10md=Chromecast 4K\x04ca=5") + 12 + 6;
        srv.extend(b"\x04host\xc0\x1d");
        add(&instance, 33, &srv);
        add(&[0xc0, host_at as u8], 1, &[192, 168, 1, 20]);

        let mut records = vec![];
        read_records(&p, &mut records).unwrap();
        let found = devices(&records);
        assert_eq!(found.len(), 1, "{records:?}");
        assert_eq!(found[0].name, "Wohnzimmer ü.");
        assert_eq!(found[0].detail, "Google Cast  ·  Chromecast 4K");
        assert_eq!(found[0].target, Target::Chromecast(([192, 168, 1, 20], 8009).into()));
        // Cut short, it must fail quietly.
        for n in 0..p.len() {
            read_records(&p[..n], &mut vec![]);
        }
    }

    #[test]
    fn addresses_that_other_devices_know_stay_as_they_are() {
        for base in ["http://192.168.1.5:8096", "https://media.example.com/jellyfin", "http://10.0.0.2"] {
            assert_eq!(reachable_address(&Client::new(base, "x")).unwrap(), base);
        }
    }
}
