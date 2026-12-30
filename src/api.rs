//! Blocking Jellyfin HTTP client and the subset of its data model the app uses.
//!
//! Every call blocks, so it must run on a worker thread (see `tasks`), never on
//! the UI thread.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::net::{IpAddr, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::APP_NAME;
use crate::filter::{Filter, Length};

/// Marks an address as a file on this PC.
pub const LOCAL: &str = "local:";
pub const TICKS_PER_SECOND: f64 = 10_000_000.0;
/// Pictures from The Movie Database, for titles that aren't on the server.
pub const POSTER: &str = "tmdb-poster";
pub const WIDE: &str = "tmdb-wide";
pub const FACE: &str = "tmdb-face";
/// A picture anywhere. Its tag is the address.
pub const ANYWHERE: &str = "anywhere";
const ITEM_FIELDS: &str = "PrimaryImageAspectRatio,Overview,Genres,ChildCount";

/// Saves the server from counting everything that matches, for lists where nobody asks.
const NO_COUNT: (&str, &str) = ("enableTotalRecordCount", "false");

pub type Result<T> = std::result::Result<T, String>;

pub fn ticks_to_secs(ticks: i64) -> f64 {
    ticks as f64 / TICKS_PER_SECOND
}

pub fn secs_to_ticks(secs: f64) -> i64 {
    (secs.max(0.0) * TICKS_PER_SECOND) as i64
}

// ---------------------------------------------------------------- data model

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ServerInfo {
    pub server_name: String,
    pub version: String,
    pub id: String,
    pub operating_system: String,
}

impl ServerInfo {
    /// Whether this is Jellyswarrm, which makes several servers look like one. It calls
    /// itself Jellyfin, but names the system in small letters. Jellyfin does it in large
    /// ones, or not at all.
    fn is_jellyswarrm(&self) -> bool {
        self.server_name.to_lowercase().contains("jellyswarrm")
            || ["linux", "windows", "macos", "freebsd"].contains(&self.operating_system.as_str())
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct DiscoveredServer {
    pub address: String,
    pub name: String,
    pub id: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct User {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct AuthResult {
    pub user: User,
    pub access_token: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct QuickConnect {
    pub secret: String,
    pub code: String,
    pub authenticated: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct UserData {
    pub playback_position_ticks: i64,
    pub played_percentage: Option<f64>,
    pub unplayed_item_count: Option<i64>,
    pub is_favorite: bool,
    pub played: bool,
    pub last_played_date: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Person {
    pub id: String,
    pub name: String,
    pub role: Option<String>,
    #[serde(rename = "Type")]
    pub kind: String,
    pub primary_image_tag: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Chapter {
    pub start_position_ticks: i64,
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Trickplay {
    pub width: u32,
    pub height: u32,
    pub tile_width: u32,
    pub tile_height: u32,
    pub thumbnail_count: u32,
    /// Milliseconds between thumbnails.
    pub interval: u32,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MediaStream {
    #[serde(rename = "Type")]
    pub kind: String,
    pub index: i64,
    pub codec: Option<String>,
    pub profile: Option<String>,
    pub display_title: Option<String>,
    pub title: Option<String>,
    pub language: Option<String>,
    /// The language's name in the server's own language.
    pub localized_language: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub video_range_type: Option<String>,
    pub channel_layout: Option<String>,
    pub is_external: bool,
    pub path: Option<String>,
    pub delivery_method: Option<String>,
    pub delivery_url: Option<String>,
}

/// Subtitles that the server found on the internet.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct RemoteSubtitle {
    pub id: String,
    pub name: Option<String>,
    pub download_count: Option<i64>,
    /// Made for exactly this file, so the timing fits.
    pub is_hash_match: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MediaSource {
    pub id: Option<String>,
    pub name: Option<String>,
    pub container: Option<String>,
    pub bitrate: Option<i64>,
    pub size: Option<i64>,
    pub supports_direct_play: bool,
    pub supports_direct_stream: bool,
    pub transcoding_url: Option<String>,
    pub media_streams: Vec<MediaStream>,
    pub default_audio_stream_index: Option<i64>,
    pub default_subtitle_stream_index: Option<i64>,
    pub live_stream_id: Option<String>,
}

/// Tracks picked before playback starts. They are kept as descriptions rather than
/// numbers, so a choice also carries over to the next episodes.
#[derive(Clone, Debug, Default)]
pub struct TrackChoice {
    /// `None` leaves the choice to the server's language settings.
    pub audio: Option<MediaStream>,
    pub subtitle: Option<SubtitleChoice>,
}

#[derive(Clone, Debug)]
pub enum SubtitleChoice {
    Off,
    Track(Box<MediaStream>),
}

impl TrackChoice {
    pub fn is_empty(&self) -> bool {
        self.audio.is_none() && self.subtitle.is_none()
    }

    pub fn audio_index(&self, streams: &[MediaStream]) -> Option<i64> {
        best_match(streams, self.audio.as_ref()?)
    }

    /// -1 is Jellyfin's number for "no subtitles".
    pub fn subtitle_index(&self, streams: &[MediaStream]) -> Option<i64> {
        match self.subtitle.as_ref()? {
            SubtitleChoice::Off => Some(-1),
            SubtitleChoice::Track(t) => best_match(streams, t),
        }
    }
}

/// The track most like `wanted`: always the same kind and language, then the
/// same name, then the same position and codec.
fn best_match(streams: &[MediaStream], wanted: &MediaStream) -> Option<i64> {
    let score = |m: &MediaStream| {
        8 * (m.display_title == wanted.display_title) as u8
            + 4 * (m.title == wanted.title) as u8
            + 2 * (m.index == wanted.index) as u8
            + (m.codec == wanted.codec) as u8
    };
    streams
        .iter()
        .filter(|m| m.kind == wanted.kind && m.language == wanted.language)
        // `rev`, because max_by_key returns the last of equals.
        .rev()
        .max_by_key(|m| score(m))
        .map(|m| m.index)
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Item {
    pub id: String,
    pub name: String,
    #[serde(rename = "Type")]
    pub kind: String,
    pub collection_type: Option<String>,
    pub overview: Option<String>,
    pub taglines: Vec<String>,
    pub genres: Vec<String>,
    pub production_year: Option<i64>,
    pub official_rating: Option<String>,
    pub community_rating: Option<f64>,
    /// The Rotten Tomatoes score, for servers that look it up.
    pub critic_rating: Option<f64>,
    pub provider_ids: HashMap<String, Option<String>>,
    /// For a person, their birth, death and birthplace.
    pub premiere_date: Option<String>,
    pub end_date: Option<String>,
    pub production_locations: Vec<String>,
    pub run_time_ticks: Option<i64>,
    pub index_number: Option<i64>,
    pub parent_index_number: Option<i64>,
    pub series_id: Option<String>,
    pub series_name: Option<String>,
    pub season_id: Option<String>,
    pub album_id: Option<String>,
    pub album_artist: Option<String>,
    pub album_primary_image_tag: Option<String>,
    pub series_primary_image_tag: Option<String>,
    pub primary_image_aspect_ratio: Option<f64>,
    pub image_tags: HashMap<String, String>,
    pub backdrop_image_tags: Vec<String>,
    pub parent_backdrop_item_id: Option<String>,
    pub parent_backdrop_image_tags: Vec<String>,
    pub user_data: UserData,
    pub people: Vec<Person>,
    pub media_sources: Vec<MediaSource>,
    pub chapters: Vec<Chapter>,
    pub trickplay: HashMap<String, HashMap<String, Trickplay>>,
    /// How many trailers are files on the server.
    pub local_trailer_count: Option<i64>,
    /// Trailers on websites, nearly always YouTube.
    pub remote_trailers: Option<Vec<MediaUrl>>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct MediaUrl {
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct FileFacts {
    pub provider_ids: HashMap<String, Option<String>>,
    pub critic_rating: Option<f64>,
    pub media_streams: Vec<MediaStream>,
}

/// A picture that one of the server's metadata services has for a title.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Picture {
    #[serde(rename = "Type")]
    pub kind: String,
    pub url: Option<String>,
    /// Smaller, to look at.
    pub thumbnail_url: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub language: Option<String>,
    pub provider_name: Option<String>,
    pub community_rating: Option<f64>,
}

impl Picture {
    pub fn preview(&self) -> Option<ImageRef> {
        let small = self.thumbnail_url.as_deref().filter(|u| !u.is_empty());
        let address = small.or(self.url.as_deref())?;
        let ok = address.starts_with("https://") || address.starts_with("http://");
        // Jellyfin rarely says where the smaller ones are, and the originals have several MB.
        let width = if self.kind == "Backdrop" { "w780" } else { "w500" };
        let address = address
            .replace("//image.tmdb.org/t/p/original/", &format!("//image.tmdb.org/t/p/{width}/"))
            .replace("//assets.fanart.tv/fanart/", "//assets.fanart.tv/preview/");
        ok.then_some(ImageRef { item: String::new(), kind: ANYWHERE, tag: address })
    }
}

/// A picture that a title has on the server. There can be several banners, and the first is used.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct OwnPicture {
    #[serde(rename = "ImageType")]
    pub kind: String,
    #[serde(rename = "ImageIndex")]
    index: Option<i64>,
    #[serde(rename = "ImageTag")]
    tag: Option<String>,
    pub width: Option<i64>,
    pub height: Option<i64>,
}

impl OwnPicture {
    pub fn index(&self) -> i64 {
        self.index.unwrap_or(0)
    }
}

/// An image the server can render at any size.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageRef {
    pub item: String,
    pub kind: &'static str,
    pub tag: String,
}

impl Item {
    pub fn is_playable(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "Movie" | "Episode" | "Video" | "MusicVideo" | "Audio" | "Trailer"
        )
    }

    /// Its number at The Movie Database.
    pub fn tmdb_id(&self) -> Option<i64> {
        self.provider_ids.iter().find(|(k, _)| k.eq_ignore_ascii_case("tmdb"))?.1.as_deref()?.parse().ok()
    }

    pub fn is_square(&self) -> bool {
        matches!(self.kind.as_str(), "MusicAlbum" | "Audio" | "MusicArtist" | "Playlist")
    }

    pub fn resume_secs(&self) -> f64 {
        ticks_to_secs(self.user_data.playback_position_ticks)
    }

    pub fn runtime_secs(&self) -> f64 {
        ticks_to_secs(self.run_time_ticks.unwrap_or(0))
    }

    pub fn progress(&self) -> Option<f32> {
        let runtime = self.runtime_secs();
        let pos = self.resume_secs();
        (pos > 0.0 && runtime > 0.0).then(|| (pos / runtime).clamp(0.0, 1.0) as f32)
    }

    fn own_image(&self, kind: &'static str) -> Option<ImageRef> {
        self.image_tags.get(kind).map(|tag| ImageRef { item: self.id.clone(), kind, tag: tag.clone() })
    }

    pub fn poster(&self) -> Option<ImageRef> {
        if self.kind == "Episode"
            && let (Some(id), Some(tag)) = (&self.series_id, &self.series_primary_image_tag)
        {
            return Some(ImageRef { item: id.clone(), kind: "Primary", tag: tag.clone() });
        }
        self.own_image("Primary").or_else(|| {
            let (id, tag) = (self.album_id.as_ref()?, self.album_primary_image_tag.as_ref()?);
            Some(ImageRef { item: id.clone(), kind: "Primary", tag: tag.clone() })
        })
    }

    /// A 16:9 picture: the episode still, a thumb, or the backdrop.
    pub fn landscape(&self) -> Option<ImageRef> {
        if self.kind == "Episode"
            && let Some(still) = self.own_image("Primary")
        {
            return Some(still);
        }
        self.own_image("Thumb").or_else(|| self.backdrop()).or_else(|| self.own_image("Primary"))
    }

    pub fn backdrop(&self) -> Option<ImageRef> {
        if let Some(tag) = self.backdrop_image_tags.first() {
            return Some(ImageRef { item: self.id.clone(), kind: "Backdrop", tag: tag.clone() });
        }
        let id = self.parent_backdrop_item_id.as_ref()?;
        let tag = self.parent_backdrop_image_tags.first()?;
        Some(ImageRef { item: id.clone(), kind: "Backdrop", tag: tag.clone() })
    }

    /// Pictures for the timeline: the smallest that still look sharp, with their width.
    pub fn preview(&self, source: &str) -> Option<(u32, &Trickplay)> {
        let mut sizes: Vec<_> = self
            .trickplay
            .get(source)?
            .values()
            .filter(|t| t.interval > 0 && t.tile_width > 0 && t.tile_height > 0)
            .collect();
        sizes.sort_by_key(|t| t.width);
        sizes.iter().find(|t| t.width >= 300).or(sizes.last()).map(|t| (t.width, *t))
    }

    pub fn episode_code(&self) -> Option<String> {
        match (self.parent_index_number, self.index_number) {
            (Some(s), Some(e)) => Some(format!("S{s} E{e}")),
            (None, Some(e)) => Some(format!("E{e}")),
            _ => None,
        }
    }

    pub fn card_title(&self) -> &str {
        match (&self.series_name, self.kind.as_str()) {
            (Some(series), "Episode") => series,
            _ => &self.name,
        }
    }

    pub fn card_subtitle(&self) -> String {
        match self.kind.as_str() {
            "Episode" => match self.episode_code() {
                Some(code) => format!("{code} · {}", self.name),
                None => self.name.clone(),
            },
            "MusicAlbum" | "Audio" => self.album_artist.clone().unwrap_or_default(),
            _ => self.production_year.map(|y| y.to_string()).unwrap_or_default(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ItemList {
    pub items: Vec<Item>,
    pub total_record_count: usize,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct PlaybackInfo {
    pub media_sources: Vec<MediaSource>,
    pub play_session_id: Option<String>,
    pub error_code: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Segment {
    #[serde(rename = "Type")]
    pub kind: String,
    pub start_ticks: i64,
    pub end_ticks: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct SegmentList {
    #[serde(rename = "Items")]
    items: Vec<Segment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SortBy {
    Name,
    DateAdded,
    ReleaseDate,
    Rating,
    Random,
}

impl SortBy {
    pub const ALL: [SortBy; 5] =
        [SortBy::Name, SortBy::DateAdded, SortBy::ReleaseDate, SortBy::Rating, SortBy::Random];

    pub fn label(self) -> &'static str {
        match self {
            SortBy::Name => "Name",
            SortBy::DateAdded => "Recently added",
            SortBy::ReleaseDate => "Release date",
            SortBy::Rating => "Rating",
            SortBy::Random => "Random",
        }
    }

    fn query(self) -> (&'static str, &'static str) {
        match self {
            SortBy::Name => ("SortName", "Ascending"),
            SortBy::DateAdded => ("DateCreated,SortName", "Descending"),
            SortBy::ReleaseDate => ("PremiereDate,ProductionYear,SortName", "Descending"),
            SortBy::Rating => ("CommunityRating,SortName", "Descending"),
            SortBy::Random => ("Random", "Ascending"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LibraryQuery {
    pub parent: Option<String>,
    pub collection_type: Option<String>,
    pub sort: SortBy,
    pub unplayed: bool,
    pub favorites: bool,
    pub genre: Option<String>,
    pub filter: Filter,
    /// Whether to say what each title is about too.
    pub detailed: bool,
}

impl LibraryQuery {
    /// Whether the titles have a release date, a rating and a length to go by.
    pub fn can_filter(&self) -> bool {
        matches!(self.collection_type.as_deref(), None | Some("movies" | "tvshows" | "musicvideos" | "homevideos"))
    }

    /// Whether `library_page` gives everything at once, instead of a page.
    pub fn is_whole(&self) -> bool {
        // The server shuffles again for each page, so titles would come twice or not at all.
        self.filter.length != Length::Any || self.sort == SortBy::Random
    }
}

fn library_item_types(collection_type: Option<&str>) -> &'static str {
    match collection_type {
        Some("movies") => "Movie",
        Some("tvshows") => "Series",
        Some("music") => "MusicAlbum",
        Some("musicvideos") => "MusicVideo",
        Some("boxsets") => "BoxSet",
        Some("playlists") => "Playlist",
        Some("homevideos") => "Video",
        _ => "Movie,Series,Video,MusicVideo,MusicAlbum",
    }
}

// -------------------------------------------------------------------- client

#[derive(Clone)]
pub struct Client {
    agent: ureq::Agent,
    pub base: String,
    pub user_id: String,
    pub token: String,
    device_id: String,
    /// Whether the server ignores how many titles are wanted, once that is known. Clones
    /// share it.
    reads_all: Arc<Mutex<Option<bool>>>,
}

/// How long a server gets to say what was started, before it is asked in another way.
const RESUME_WAIT: Duration = Duration::from_secs(6);
/// For lists of a whole library, which may come from several servers, one of them slow.
const LIST_WAIT: Duration = Duration::from_secs(120);

pub fn make_agent(timeout: Duration) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig};
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .timeout_connect(Some(Duration::from_secs(8)))
        .max_idle_connections_per_host(8)
        // Certificates are checked against the Windows store, so a private CA the
        // user installed for a home server is accepted.
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .build()
        .into()
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn describe(err: ureq::Error) -> String {
    match err {
        ureq::Error::StatusCode(401) => "The server rejected the sign-in".into(),
        ureq::Error::StatusCode(403) => "You don't have permission for that".into(),
        ureq::Error::StatusCode(404) => "Not found on the server".into(),
        ureq::Error::StatusCode(code) => format!("The server answered with error {code}"),
        ureq::Error::Timeout(_) => "The server took too long to answer".into(),
        ureq::Error::HostNotFound => "No server with that name was found".into(),
        ureq::Error::ConnectionFailed => "Couldn't connect to the server".into(),
        ureq::Error::Io(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => "Couldn't connect to the server".into(),
        other => format!("Connection problem: {other}"),
    }
}

/// Whether the server is there, but can't cope with this request.
fn is_overwhelmed(err: &ureq::Error) -> bool {
    match err {
        ureq::Error::StatusCode(code) => *code >= 500,
        ureq::Error::Timeout(at) => !matches!(at, ureq::Timeout::Resolve | ureq::Timeout::Connect),
        _ => false,
    }
}

/// Leaves out titles that came before, by their numbers at The Movie Database and the like.
fn without_copies(mut items: Vec<Item>) -> Vec<Item> {
    let mut seen: HashSet<(String, String, String)> = HashSet::new();
    items.retain(|item| {
        let ids: Vec<_> = item
            .provider_ids
            .iter()
            .filter(|(site, _)| ["tmdb", "imdb", "tvdb"].iter().any(|s| site.eq_ignore_ascii_case(s)))
            .filter_map(|(site, id)| Some((item.kind.clone(), site.to_lowercase(), id.clone().filter(|id| !id.is_empty())?)))
            .collect();
        let new = !ids.iter().any(|id| seen.contains(id));
        seen.extend(ids);
        new
    });
    items
}

/// One of each in turn, until both are used up.
fn alternate(a: Vec<Item>, b: Vec<Item>) -> Vec<Item> {
    let (mut a, mut b) = (a.into_iter(), b.into_iter());
    let mut out = vec![];
    loop {
        let two = [a.next(), b.next()];
        if two.iter().all(Option::is_none) {
            return out;
        }
        out.extend(two.into_iter().flatten());
    }
}

/// Whether an error means that there is no connection to the server, or that the server
/// behind it is down.
pub fn unreachable(error: &str) -> bool {
    const SIGNS: [&str; 7] = [
        "took too long",
        "No server with that name",
        "Couldn't connect",
        "Connection problem",
        "error 502",
        "error 503",
        "error 504",
    ];
    SIGNS.iter().any(|s| error.contains(s))
}

/// The rest of a file, and the size of the whole file if the server said it.
pub struct Rest {
    pub body: ureq::Body,
    pub size: Option<u64>,
    /// Where `body` starts.
    pub from: u64,
}

impl Client {
    pub fn new(base: &str, device_id: &str) -> Self {
        Self {
            agent: make_agent(Duration::from_secs(30)),
            base: base.trim_end_matches('/').to_owned(),
            user_id: String::new(),
            token: String::new(),
            device_id: device_id.to_owned(),
            reads_all: Default::default(),
        }
    }

    pub fn with_session(mut self, user_id: &str, token: &str) -> Self {
        self.user_id = user_id.to_owned();
        self.token = token.to_owned();
        self
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    pub fn auth_header(&self) -> String {
        let device = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Desktop".into());
        let mut h = format!(
            "MediaBrowser Client=\"{APP_NAME}\", Device=\"{}\", DeviceId=\"{}\", Version=\"{}\"",
            percent_encode(&device),
            percent_encode(&self.device_id),
            env!("CARGO_PKG_VERSION"),
        );
        if !self.token.is_empty() {
            h.push_str(&format!(", Token=\"{}\"", percent_encode(&self.token)));
        }
        h
    }

    fn url(&self, path: &str, query: &[(&str, &str)]) -> String {
        let mut url = format!("{}{path}", self.base);
        for (i, (k, v)) in query.iter().enumerate() {
            url.push(if i == 0 { '?' } else { '&' });
            url.push_str(k);
            url.push('=');
            url.push_str(&percent_encode(v));
        }
        url
    }

    pub fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        Self::parse(self.fetch(path, query, None).map_err(describe)?)
    }

    /// The same for lists that may take the server a while.
    fn get_list(&self, query: &[(&str, &str)]) -> Result<ItemList> {
        Self::parse(self.fetch("/Items", query, Some(LIST_WAIT)).map_err(describe)?)
    }

    /// The bytes of an answer. `limit` replaces the usual time that a request may take.
    fn fetch(&self, path: &str, query: &[(&str, &str)], limit: Option<Duration>) -> std::result::Result<Vec<u8>, ureq::Error> {
        let mut request = self.agent.get(self.url(path, query)).header("Authorization", self.auth_header());
        if limit.is_some() {
            request = request.config().timeout_global(limit).build();
        }
        // Large libraries exceed ureq's default 10 MB body limit.
        request.call()?.body_mut().with_config().limit(256 * 1024 * 1024).read_to_vec()
    }

    fn parse<T: DeserializeOwned>(json: Vec<u8>) -> Result<T> {
        // A lot faster than parsing while it arrives.
        serde_json::from_slice(&json).map_err(|e| format!("Unexpected answer from the server: {e}"))
    }

    pub fn post(&self, path: &str, query: &[(&str, &str)], body: &Value) -> Result<ureq::Body> {
        self.agent
            .post(self.url(path, query))
            .header("Authorization", self.auth_header())
            .send_json(body)
            .map(|r| r.into_body())
            .map_err(describe)
    }

    fn post_json<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)], body: &Value) -> Result<T> {
        self.post(path, query, body)?
            .read_json()
            .map_err(|e| format!("Unexpected answer from the server: {e}"))
    }

    pub fn get_bytes(&self, url: &str) -> Result<Vec<u8>> {
        let mut request = self.agent.get(url);
        // Only the server itself may see the sign-in.
        if url.strip_prefix(&self.base).is_some_and(|rest| rest.starts_with('/')) {
            request = request.header("Authorization", self.auth_header());
        }
        let resp = request.call().map_err(describe)?;
        let mut out = Vec::new();
        resp.into_body()
            .into_reader()
            .take(64 * 1024 * 1024)
            .read_to_end(&mut out)
            .map_err(|e| e.to_string())?;
        Ok(out)
    }

    // ---------------------------------------------------------- sign-in

    /// Finds a working address for what the user typed.
    pub fn probe(input: &str, device_id: &str) -> Result<(String, ServerInfo)> {
        let candidates = address_candidates(input);
        if candidates.is_empty() {
            return Err("Enter your server's address".into());
        }
        let mut last = String::new();
        for base in candidates {
            let mut client = Client::new(&base, device_id);
            client.agent = make_agent(Duration::from_secs(8));
            match client.get::<ServerInfo>("/System/Info/Public", &[]) {
                Ok(info) if !info.id.is_empty() => return Ok((base, info)),
                Ok(_) => last = "That address isn't a Jellyfin server".into(),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    pub fn login(&self, name: &str, password: &str) -> Result<AuthResult> {
        self.post_json("/Users/AuthenticateByName", &[], &json!({"Username": name, "Pw": password}))
            .map_err(|e| {
                if e.contains("rejected the sign-in") { "Wrong user name or password".into() } else { e }
            })
    }

    pub fn quick_connect_start(&self) -> Result<QuickConnect> {
        self.post_json("/QuickConnect/Initiate", &[], &json!({}))
            .map_err(|_| "Quick Connect is turned off on this server".to_owned())
    }

    pub fn quick_connect_poll(&self, secret: &str) -> Result<QuickConnect> {
        self.get("/QuickConnect/Connect", &[("secret", secret)])
    }

    pub fn quick_connect_finish(&self, secret: &str) -> Result<AuthResult> {
        self.post_json("/Users/AuthenticateWithQuickConnect", &[], &json!({"Secret": secret}))
    }

    pub fn logout(&self) -> Result<()> {
        self.post("/Sessions/Logout", &[], &json!({})).map(|_| ())
    }

    // ---------------------------------------------------------- browsing

    pub fn views(&self) -> Result<Vec<Item>> {
        let list: ItemList = self.get("/UserViews", &[("userId", &self.user_id)])?;
        Ok(list
            .items
            .into_iter()
            .filter(|v| !matches!(v.collection_type.as_deref(), Some("livetv" | "books" | "photos")))
            .collect())
    }

    /// Whether the server ignores the limit of a list. Jellyswarrm 1.0 reads every title that
    /// fits a request from each of its servers, a hundred at a time, to answer with twenty.
    /// Only `/Items/Suggestions` and `/Items/Latest` are exempt.
    fn reads_all(&self) -> bool {
        if let Some(known) = *self.reads_all.lock().unwrap() {
            return known;
        }
        let Ok(info) = self.get::<ServerInfo>("/System/Info/Public", &[]) else { return false };
        *self.reads_all.lock().unwrap().get_or_insert(info.is_jellyswarrm())
    }

    /// What was started and not finished, the last one first.
    pub fn resume(&self) -> Result<Vec<Item>> {
        // Jellyswarrm looks for these among all titles of all its servers, for minutes.
        if self.reads_all() {
            return self.resume_by_filter();
        }
        let query = [("userId", self.user_id.as_str()), ("limit", "20"), ("mediaTypes", "Video"), ("fields", ITEM_FIELDS)];
        match self.fetch("/UserItems/Resume", &query, Some(RESUME_WAIT)) {
            Ok(json) => Ok(Self::parse::<ItemList>(json)?.items),
            Err(e) if is_overwhelmed(&e) => self.resume_by_filter(),
            Err(e) => Err(describe(e)),
        }
    }

    /// The same as a search, which servers answer from what they know about the user.
    fn resume_by_filter(&self) -> Result<Vec<Item>> {
        let fields = format!("{ITEM_FIELDS},ProviderIds");
        let query = [
            ("userId", self.user_id.as_str()),
            ("recursive", "true"),
            ("filters", "IsResumable"),
            ("mediaTypes", "Video"),
            ("sortBy", "DatePlayed"),
            ("sortOrder", "Descending"),
            // More than needed, because the same title may be there from several servers.
            ("limit", "40"),
            ("fields", &fields),
            NO_COUNT,
        ];
        let mut items = without_copies(self.get::<ItemList>("/Items", &query)?.items);
        items.truncate(20);
        Ok(items)
    }

    /// Unwatched movies and shows by chance, from a list that every server keeps short.
    fn some_unwatched(&self) -> Result<Vec<Item>> {
        let fields = format!("{ITEM_FIELDS},ProviderIds");
        let query = [("userId", self.user_id.as_str()), ("type", "Movie,Series"), ("limit", "300"), ("fields", &fields)];
        let mut items = without_copies(self.get::<ItemList>("/Items/Suggestions", &query)?.items);
        items.retain(|i| !i.user_data.played && i.progress().is_none());
        Ok(items)
    }

    /// What the user finished last, the newest first.
    fn watched(&self) -> Result<Vec<Item>> {
        if self.reads_all() {
            // All episodes ever watched would be too many. What is next up says it as well.
            let (movies, shows) = std::thread::scope(|s| {
                let shows = s.spawn(|| self.next_up(None).unwrap_or_default());
                (self.played("Movie"), shows.join().unwrap_or_default())
            });
            return Ok(alternate(shows, movies?));
        }
        self.played("Movie,Episode")
    }

    fn played(&self, kinds: &str) -> Result<Vec<Item>> {
        let query = [
            ("userId", self.user_id.as_str()),
            ("recursive", "true"),
            ("sortOrder", "Descending"),
            ("isPlayed", "true"),
            ("includeItemTypes", kinds),
            ("sortBy", "DatePlayed"),
            ("limit", "40"),
            ("fields", "Genres"),
            NO_COUNT,
        ];
        Ok(self.get::<ItemList>("/Items", &query)?.items)
    }

    fn unwatched(&self, sort: &str, limit: &str, more: &[(&str, &str)]) -> Result<Vec<Item>> {
        let mut query = vec![
            ("userId", self.user_id.as_str()),
            ("recursive", "true"),
            ("sortOrder", "Descending"),
            ("isPlayed", "false"),
            ("includeItemTypes", "Movie,Series"),
            ("sortBy", sort),
            ("limit", limit),
            ("fields", ITEM_FIELDS),
            NO_COUNT,
        ];
        query.extend(more);
        Ok(self.get::<ItemList>("/Items", &query)?.items)
    }

    fn of_genre(&self, genre: &str) -> Result<Vec<Item>> {
        self.unwatched("Random", "20", &[("genres", genre)])
    }

    /// Unwatched movies and shows, the best fit for this user first.
    pub fn suggestions(&self) -> Result<Vec<Item>> {
        let watched = self.watched()?;
        if self.reads_all() {
            let mut items = self.some_unwatched()?;
            items.retain(|i| i.backdrop().is_some());
            return Ok(rank_suggestions(items, &watched));
        }
        Ok(rank_suggestions(self.unwatched("Random", "60", &[("imageTypes", "Backdrop")])?, &watched))
    }

    /// Rows of suggestions. As long as nothing new was watched, `old` stays as it is,
    /// apart from titles that were started since.
    pub fn ideas(&self, old: Option<Ideas>) -> Result<Ideas> {
        let watched = self.watched()?;
        let seeds = seeds(&watched);
        if let Some(mut old) = old.filter(|old| old.seeds == seeds) {
            let mut all: Vec<Item> = old.lists().flat_map(|l| l.iter().cloned()).collect();
            all.sort_by(|a, b| a.id.cmp(&b.id));
            all.dedup_by(|a, b| a.id == b.id);
            let left = if all.is_empty() { all } else { self.still_unwatched(&all)? };
            for list in old.lists() {
                *list = list.iter().filter_map(|i| left.iter().find(|l| l.id == i.id)).cloned().collect();
            }
            return Ok(old);
        }
        let fresh = |mut items: Vec<Item>, used: &[(String, Vec<Item>)]| {
            // A show counts as unwatched until its last episode.
            let known = |i: &Item| i.user_data.played || i.progress().is_some() || seeds.iter().any(|s| s.0 == i.id);
            // Each title is in one of these rows only, or they would all look alike.
            items.retain(|i| !known(i) && !used.iter().flat_map(|u| &u.1).any(|u| u.id == i.id));
            items
        };
        let liked = favorite_genres(&watched);
        // Instead of a list per genre and one of the best.
        let pool = if self.reads_all() { Some(self.some_unwatched()?) } else { None };
        let of_genre = |genre: &String| match &pool {
            Some(pool) => Ok(pool.iter().filter(|i| i.genres.contains(genre)).take(20).cloned().collect()),
            None => self.of_genre(genre),
        };
        // Side by side, because each waits for the server. The first few are usually enough.
        let (mut similar, by_genre, best) = std::thread::scope(|s| {
            // One title that has gone missing shouldn't cost the whole page.
            let similar: Vec<_> =
                seeds.iter().take(3).map(|(id, _)| s.spawn(|| self.similar(id).unwrap_or_default())).collect();
            let by_genre = s.spawn(|| liked.iter().take(2).map(of_genre).collect::<Result<Vec<_>>>());
            let best = match &pool {
                Some(pool) => Ok(best_of(pool)),
                None => self.unwatched("CommunityRating", "20", &[("minCommunityRating", "6")]),
            };
            let similar: Vec<_> = similar.into_iter().map(|t| t.join().unwrap_or_default()).collect();
            (similar.into_iter(), by_genre.join().unwrap_or(Ok(vec![])), best)
        });
        let mut because = vec![];
        for (id, name) in &seeds {
            let found = similar.next().unwrap_or_else(|| self.similar(id).unwrap_or_default());
            let similar = fresh(found, &because);
            if similar.len() >= 3 {
                because.push((name.clone(), similar));
            }
            if because.len() == 3 {
                break;
            }
        }
        let (rows, mut genres) = (because.len(), because);
        let mut by_genre = by_genre?.into_iter();
        for genre in liked {
            let found = by_genre.next().map_or_else(|| of_genre(&genre), Ok)?;
            let items = fresh(found, &genres);
            if items.len() >= 3 {
                genres.push((genre, items));
            }
            if genres.len() == rows + 2 {
                break;
            }
        }
        let best = fresh(best?, &[]);
        let because = genres.drain(..rows).collect();
        Ok(Ideas { seeds, because, genres, best })
    }

    /// The Movie Database's numbers of what was watched last, and whether each is a show.
    pub fn watched_numbers(&self) -> Result<Vec<(i64, bool)>> {
        let seeds = seeds(&self.watched()?);
        if seeds.is_empty() {
            return Ok(vec![]);
        }
        let ids: Vec<&str> = seeds.iter().map(|s| s.0.as_str()).collect();
        let query = [("userId", self.user_id.as_str()), ("ids", &ids.join(",")), ("fields", "ProviderIds")];
        let items = self.get::<ItemList>("/Items", &query)?.items;
        let in_order = ids.iter().filter_map(|id| items.iter().find(|i| i.id == *id));
        Ok(in_order.filter_map(|i| Some((i.tmdb_id()?, i.kind == "Series"))).collect())
    }

    /// The same suggestions, without those the user has started since.
    pub fn still_unwatched(&self, items: &[Item]) -> Result<Vec<Item>> {
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        let query = [("userId", self.user_id.as_str()), ("ids", &ids.join(",")), ("fields", ITEM_FIELDS)];
        let mut found = self.get::<ItemList>("/Items", &query)?.items;
        found.retain(|i| !i.user_data.played && i.progress().is_none());
        found.sort_by_key(|i| ids.iter().position(|id| *id == i.id));
        Ok(found)
    }

    /// More than there is room for, because the user may have taken some out.
    pub fn next_up(&self, series: Option<&str>) -> Result<Vec<Item>> {
        let mut q = vec![("userId", self.user_id.as_str()), ("limit", "50"), ("fields", ITEM_FIELDS)];
        match series {
            Some(id) => q.push(("seriesId", id)),
            // Resumable episodes already show under "Continue watching".
            None => q.push(("enableResumable", "false")),
        }
        let list: ItemList = self.get("/Shows/NextUp", &q)?;
        Ok(list.items)
    }

    pub fn latest(&self, view: &str) -> Result<Vec<Item>> {
        self.get(
            "/Items/Latest",
            &[("userId", &self.user_id), ("parentId", view), ("limit", "20"), ("fields", ITEM_FIELDS)],
        )
    }

    pub fn library_page(&self, q: &LibraryQuery, start: usize, limit: usize) -> Result<ItemList> {
        let (sort, order) = q.sort.query();
        let (start, limit) = (start.to_string(), limit.to_string());
        let mut query = vec![
            ("userId", self.user_id.as_str()),
            ("recursive", "true"),
            ("includeItemTypes", library_item_types(q.collection_type.as_deref())),
            ("sortBy", sort),
            ("sortOrder", order),
            ("startIndex", &start),
            ("limit", &limit),
            ("fields", if q.detailed { ITEM_FIELDS } else { "PrimaryImageAspectRatio" }),
            ("enableImageTypes", "Primary,Backdrop,Thumb"),
            ("imageTypeLimit", "1"),
        ];
        if let Some(p) = &q.parent {
            query.push(("parentId", p));
        }
        if q.unplayed {
            query.push(("isPlayed", "false"));
        }
        if q.favorites {
            query.push(("isFavorite", "true"));
        }
        if let Some(g) = &q.genre {
            query.push(("genres", g));
        }
        let years = q.filter.released.years().map(|(from, to)| {
            (from..=to).map(|y| y.to_string()).collect::<Vec<_>>().join(",")
        });
        if let Some(years) = &years {
            query.push(("years", years));
        }
        let rating = q.filter.rating.to_string();
        if q.filter.rating > 0 {
            query.push(("minCommunityRating", &rating));
        }
        if !q.is_whole() {
            return self.get_list(&query);
        }
        query.retain(|(name, _)| !["startIndex", "limit"].contains(name));
        let mut list = self.get_list(&query)?;
        // Jellyfin can't filter by length, but says how long each title is.
        list.items.retain(|i| q.filter.length.has(i.runtime_secs() / 60.0));
        list.total_record_count = list.items.len();
        Ok(list)
    }

    pub fn genres(&self, view: &str) -> Result<Vec<String>> {
        let list: ItemList =
            self.get("/Genres", &[("userId", &self.user_id), ("parentId", view), ("sortBy", "SortName")])?;
        Ok(list.items.into_iter().map(|g| g.name).collect())
    }

    fn search(&self, term: &str) -> Result<Vec<Item>> {
        let list = self.get_list(
            &[
                ("userId", &self.user_id),
                ("searchTerm", term),
                ("recursive", "true"),
                ("limit", "60"),
                NO_COUNT,
                ("includeItemTypes", "Movie,Series,Episode,Video,MusicVideo,MusicAlbum,Audio,BoxSet"),
                ("fields", "PrimaryImageAspectRatio"),
            ],
        )?;
        Ok(list.items)
    }

    /// Titles first, then people.
    pub fn search_all(&self, term: &str) -> Result<Vec<Item>> {
        std::thread::scope(|s| {
            let people = s.spawn(|| self.search_people(term).unwrap_or_default());
            let mut found = self.search(term)?;
            found.extend(people.join().unwrap_or_default());
            Ok(found)
        })
    }

    fn search_people(&self, term: &str) -> Result<Vec<Item>> {
        let list: ItemList =
            self.get("/Persons", &[("userId", &self.user_id), ("searchTerm", term), ("limit", "20")])?;
        Ok(list.items)
    }

    /// Everything in the library that a person worked on, newest first.
    pub fn titles_with(&self, person: &str) -> Result<Vec<Item>> {
        let list: ItemList = self.get(
            "/Items",
            &[
                ("userId", &self.user_id),
                ("personIds", person),
                ("recursive", "true"),
                ("includeItemTypes", "Movie,Series,Episode,Video,MusicVideo"),
                ("sortBy", "PremiereDate,ProductionYear,SortName"),
                ("sortOrder", "Descending"),
                ("limit", "500"),
                NO_COUNT,
                ("fields", "PrimaryImageAspectRatio"),
            ],
        )?;
        Ok(list.items)
    }

    pub fn item(&self, id: &str) -> Result<Item> {
        self.get(&format!("/Items/{id}"), &[("userId", &self.user_id)])
    }

    /// What a list shows about the file of a title, and what its scores are found by.
    pub fn file_facts(&self, id: &str) -> Result<FileFacts> {
        let query = [("userId", self.user_id.as_str()), ("ids", id), ("fields", "ProviderIds,MediaStreams")];
        self.first_facts(&query)
    }

    pub fn newest_episode_streams(&self, series: &str) -> Result<Vec<MediaStream>> {
        let query = [
            ("userId", self.user_id.as_str()),
            ("parentId", series),
            ("recursive", "true"),
            ("includeItemTypes", "Episode"),
            ("isMissing", "false"),
            ("sortBy", "DateCreated"),
            ("sortOrder", "Descending"),
            ("limit", "1"),
            ("fields", "MediaStreams"),
        ];
        Ok(self.first_facts(&query)?.media_streams)
    }

    fn first_facts(&self, query: &[(&str, &str)]) -> Result<FileFacts> {
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "PascalCase", default)]
        struct List {
            items: Vec<FileFacts>,
        }
        let list: List = self.get("/Items", query)?;
        Ok(list.items.into_iter().next().unwrap_or_default())
    }

    /// All pictures that the metadata services have for a title, of every kind.
    pub fn pictures(&self, id: &str) -> Result<Vec<Picture>> {
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "PascalCase", default)]
        struct Found {
            images: Option<Vec<Picture>>,
        }
        let found: Found = self.get(&format!("/Items/{id}/RemoteImages"), &[("includeAllLanguages", "true")])?;
        Ok(found.images.unwrap_or_default())
    }

    pub fn own_pictures(&self, id: &str) -> Result<Vec<OwnPicture>> {
        self.get(&format!("/Items/{id}/Images"), &[])
    }

    pub fn own_picture(&self, id: &str, picture: &OwnPicture) -> ImageRef {
        let path = format!("/Items/{id}/Images/{}/{}", picture.kind, picture.index());
        let tag = picture.tag.as_deref().unwrap_or_default();
        ImageRef { item: String::new(), kind: ANYWHERE, tag: self.url(&path, &[("maxWidth", "780"), ("quality", "90"), ("tag", tag)]) }
    }

    /// Has the server fetch this picture and use it for the title.
    pub fn use_picture(&self, id: &str, kind: &str, address: &str) -> Result<()> {
        self.post(&format!("/Items/{id}/RemoteImages/Download"), &[("type", kind), ("imageUrl", address)], &json!({}))?;
        // Banners are added to those there are, as the last one.
        let last = self.own_pictures(id)?.iter().filter(|p| p.kind == kind).map(OwnPicture::index).max().unwrap_or(0);
        if kind == "Backdrop" && last > 0 { self.use_own_picture(id, kind, last) } else { Ok(()) }
    }

    /// Swaps this picture with the first one, which is the one in use.
    pub fn use_own_picture(&self, id: &str, kind: &str, index: i64) -> Result<()> {
        self.post(&format!("/Items/{id}/Images/{kind}/{index}/Index"), &[("newIndex", "0")], &json!({})).map(|_| ())
    }

    /// Only administrators may change what is on the server.
    pub fn is_admin(&self) -> Result<bool> {
        let me: Value = self.get("/Users/Me", &[])?;
        Ok(me["Policy"]["IsAdministrator"].as_bool().unwrap_or(false))
    }

    pub fn local_trailers(&self, id: &str) -> Result<Vec<Item>> {
        self.get(&format!("/Items/{id}/LocalTrailers"), &[("userId", &self.user_id)])
    }

    pub fn children(&self, id: &str) -> Result<Vec<Item>> {
        let list: ItemList = self.get(
            "/Items",
            &[
                ("userId", &self.user_id),
                ("parentId", id),
                ("sortBy", "ParentIndexNumber,IndexNumber,SortName"),
                ("fields", ITEM_FIELDS),
            ],
        )?;
        Ok(list.items)
    }

    pub fn similar(&self, id: &str) -> Result<Vec<Item>> {
        let list: ItemList = self
            .get(&format!("/Items/{id}/Similar"), &[("userId", &self.user_id), ("limit", "16"), ("fields", ITEM_FIELDS)])?;
        Ok(list.items)
    }

    pub fn seasons(&self, series: &str) -> Result<Vec<Item>> {
        let list: ItemList =
            self.get(&format!("/Shows/{series}/Seasons"), &[("userId", &self.user_id)])?;
        Ok(list.items)
    }

    pub fn episodes(&self, series: &str, season: Option<&str>) -> Result<Vec<Item>> {
        let mut q = vec![("userId", self.user_id.as_str()), ("fields", ITEM_FIELDS), ("isMissing", "false")];
        if let Some(s) = season {
            q.push(("seasonId", s));
        }
        let list: ItemList = self.get(&format!("/Shows/{series}/Episodes"), &q)?;
        Ok(list.items)
    }

    /// The items that play after `item`, starting with `item` itself.
    pub fn queue_from(&self, item: &Item) -> Vec<Item> {
        let found = match (item.kind.as_str(), &item.series_id, &item.album_id) {
            ("Episode", Some(series), _) => self
                .get::<ItemList>(
                    &format!("/Shows/{series}/Episodes"),
                    &[
                        ("userId", &self.user_id),
                        ("startItemId", &item.id),
                        ("limit", "50"),
                        ("isMissing", "false"),
                    ],
                )
                .map(|l| l.items),
            ("Audio", _, Some(album)) => self.children(album).map(|tracks| {
                tracks.into_iter().skip_while(|t| t.id != item.id).collect()
            }),
            _ => Ok(vec![]),
        };
        match found {
            Ok(items) if items.first().is_some_and(|i| i.id == item.id) => items,
            _ => vec![item.clone()],
        }
    }

    pub fn set_favorite(&self, id: &str, on: bool) -> Result<()> {
        self.toggle(&format!("/UserFavoriteItems/{id}"), on)
    }

    pub fn set_played(&self, id: &str, on: bool) -> Result<()> {
        self.toggle(&format!("/UserPlayedItems/{id}"), on)
    }

    fn toggle(&self, path: &str, on: bool) -> Result<()> {
        let query = [("userId", self.user_id.as_str())];
        if on {
            return self.post(path, &query, &json!({})).map(|_| ());
        }
        self.agent
            .delete(self.url(path, &query))
            .header("Authorization", self.auth_header())
            .call()
            .map(|_| ())
            .map_err(describe)
    }

    pub fn image_url(&self, img: &ImageRef, width: u32) -> String {
        if img.kind == ANYWHERE {
            return img.tag.clone();
        }
        if matches!(img.kind, POSTER | WIDE | FACE) {
            let sizes: &[u32] = match img.kind {
                POSTER => &[185, 342, 500, 780],
                FACE => &[185],
                _ => &[780, 1280],
            };
            let size = sizes.iter().find(|s| **s >= width).map_or("original".into(), |s| format!("w{s}"));
            return format!("https://image.tmdb.org/t/p/{size}{}", img.tag);
        }
        let width = width.to_string();
        self.url(
            &format!("/Items/{}/Images/{}", img.item, img.kind),
            &[("maxWidth", &width), ("quality", "90"), ("tag", &img.tag)],
        )
    }

    pub fn trickplay_url(&self, item: &str, width: u32, index: u32, source: &str) -> String {
        self.url(&format!("/Videos/{item}/Trickplay/{width}/{index}.jpg"), &[("mediaSourceId", source)])
    }

    // ---------------------------------------------------------- playback

    pub fn playback_info(&self, item: &str, req: &PlaybackRequest) -> Result<PlaybackInfo> {
        let mut body = json!({
            "UserId": self.user_id,
            "MaxStreamingBitrate": req.max_bitrate,
            "StartTimeTicks": req.start_ticks,
            "EnableDirectPlay": !req.force_transcode,
            "EnableDirectStream": !req.force_transcode,
            "EnableTranscoding": true,
            "AutoOpenLiveStream": true,
            "DeviceProfile": device_profile(req.max_bitrate),
        });
        if let Some(v) = &req.media_source {
            body["MediaSourceId"] = json!(v);
        }
        if let Some(v) = req.audio_index {
            body["AudioStreamIndex"] = json!(v);
        }
        if let Some(v) = req.subtitle_index {
            body["SubtitleStreamIndex"] = json!(v);
        }
        self.post_json(&format!("/Items/{item}/PlaybackInfo"), &[("userId", &self.user_id)], &body)
    }

    /// The URL of the untouched original file.
    pub fn direct_url(&self, item: &Item, source: &MediaSource, session: &str) -> String {
        let root = if item.kind == "Audio" { "Audio" } else { "Videos" };
        let source_id = source.id.as_deref().unwrap_or(&item.id);
        self.url(
            &format!("/{root}/{}/stream", item.id),
            &[("static", "true"), ("mediaSourceId", source_id), ("playSessionId", session)],
        )
    }

    /// The original file from byte `from` on.
    pub fn download(&self, item: &Item, source: &MediaSource, from: u64) -> Result<Rest> {
        // The first request goes where the server checks the permission to download and
        // notes it in its activity log. The rest would only fill that log.
        let url = match from {
            0 => self.url(&format!("/Items/{}/Download", source.id.as_deref().unwrap_or(&item.id)), &[]),
            _ => self.direct_url(item, source, ""),
        };
        let answer = self
            .agent
            .get(url)
            .config()
            .timeout_global(None)
            .timeout_recv_response(Some(Duration::from_secs(60)))
            // A connection can go silent without closing. The next request continues there.
            .timeout_recv_body(Some(Duration::from_secs(600)))
            .build()
            .header("Authorization", self.auth_header())
            .header("Range", format!("bytes={from}-"))
            .header("Accept-Encoding", "identity")
            .call();
        let answer = match answer {
            // Nothing after `from`.
            Err(ureq::Error::StatusCode(416)) if from > 0 => return self.download(item, source, 0),
            Err(ureq::Error::StatusCode(403)) => {
                return Err("Your account isn't allowed to download from this server".into());
            }
            answer => answer.map_err(describe)?,
        };
        let header = |name: &str| answer.headers().get(name).and_then(|v| v.to_str().ok());
        let (from, size) = if answer.status().as_u16() == 206 {
            // Such as "bytes 100-999/1000".
            (from, header("Content-Range").and_then(|r| r.rsplit('/').next()?.parse().ok()))
        } else {
            (0, header("Content-Length").and_then(|l| l.parse().ok()))
        };
        Ok(Rest { size, from, body: answer.into_body() })
    }

    /// Whether these were watched, and how far.
    pub fn watch_states(&self, ids: &[String]) -> Result<Vec<(String, UserData)>> {
        let mut out = vec![];
        for ids in ids.chunks(50) {
            let list: ItemList = self.get("/Items", &[("userId", &self.user_id), ("ids", &ids.join(","))])?;
            out.extend(list.items.into_iter().map(|i| (i.id, i.user_data)));
        }
        Ok(out)
    }

    /// Tells the server what was watched while it wasn't reachable.
    pub fn set_watch_state(&self, id: &str, ticks: i64, played: bool, at: &str) -> Result<()> {
        let body = json!({"PlaybackPositionTicks": ticks, "Played": played, "LastPlayedDate": at});
        self.post(&format!("/UserItems/{id}/UserData"), &[("userId", &self.user_id)], &body).map(|_| ())
    }

    pub fn absolute(&self, url: &str) -> String {
        if let Some(file) = url.strip_prefix(LOCAL) {
            file.to_owned()
        } else if url.starts_with("http://") || url.starts_with("https://") {
            url.to_owned()
        } else {
            format!("{}/{}", self.base, url.trim_start_matches('/'))
        }
    }

    pub fn segments(&self, item: &str) -> Vec<Segment> {
        self.get::<SegmentList>(&format!("/MediaSegments/{item}"), &[])
            .map(|l| l.items)
            .unwrap_or_default()
    }

    /// Subtitles from the server's subtitle plugins, the best fit first. `language` has
    /// three letters.
    pub fn find_subtitles(&self, item: &str, language: &str) -> Result<Vec<RemoteSubtitle>> {
        let mut found: Vec<RemoteSubtitle> =
            self.get(&format!("/Items/{item}/RemoteSearch/Subtitles/{language}"), &[]).map_err(no_subtitle_rights)?;
        found.sort_by_key(|f| std::cmp::Reverse((f.is_hash_match, f.download_count)));
        Ok(found)
    }

    /// Has the server save these subtitles with the file. Waits until they are there and
    /// returns the file with its new list of tracks, and which one is new.
    pub fn add_subtitles(&self, item: &str, source: &MediaSource, id: &str) -> Result<(MediaSource, i64)> {
        self.post(&format!("/Items/{item}/RemoteSearch/Subtitles/{}", percent_encode(id)), &[], &json!({}))
            .map_err(no_subtitle_rights)?;
        // The server adds the file in its own time, and doesn't say if it couldn't get it.
        for _ in 0..20 {
            std::thread::sleep(Duration::from_secs(1));
            let request = PlaybackRequest {
                max_bitrate: 1_000_000_000,
                media_source: source.id.clone(),
                ..Default::default()
            };
            let now = self.playback_info(item, &request)?.media_sources.into_iter().next();
            if let Some((now, new)) = now.and_then(|n| new_subtitles(source, &n).map(|new| (n, new))) {
                return Ok((now, new));
            }
        }
        Err("The server couldn't get these subtitles. It may have reached a download limit.".into())
    }

    pub fn report(&self, event: &str, body: &Value) -> Result<()> {
        self.post(&format!("/Sessions/Playing{event}"), &[], body).map(|_| ())
    }
}

fn no_subtitle_rights(e: String) -> String {
    if e.contains("permission") { "Your account isn't allowed to add subtitles on this server".into() } else { e }
}

/// The subtitle file in `now` that `before` doesn't have.
fn new_subtitles(before: &MediaSource, now: &MediaSource) -> Option<i64> {
    let files = |s: &MediaSource| {
        s.media_streams.iter().filter(|m| m.kind == "Subtitle" && m.is_external).cloned().collect::<Vec<_>>()
    };
    let mut old = files(before);
    let same = |a: &MediaStream, b: &MediaStream| (&a.path, &a.display_title) == (&b.path, &b.display_title);
    files(now)
        .into_iter()
        .find(|m| match old.iter().position(|o| same(o, m)) {
            Some(n) => {
                old.remove(n);
                false
            }
            None => true,
        })
        .map(|m| m.index)
}

#[derive(Clone, Debug, Default)]
pub struct PlaybackRequest {
    pub start_ticks: i64,
    pub max_bitrate: i64,
    pub force_transcode: bool,
    pub media_source: Option<String>,
    pub audio_index: Option<i64>,
    pub subtitle_index: Option<i64>,
}

/// Tells the server that this client plays every container and codec itself.
///
/// mpv bundles FFmpeg, so a profile without container or codec lists ("anything")
/// is accurate. Transcoding then only happens under a bitrate limit, or as a
/// fallback when a file won't open.
fn device_profile(max_bitrate: i64) -> Value {
    const SUBTITLES: [&str; 12] = [
        "srt", "subrip", "ass", "ssa", "vtt", "webvtt", "mov_text", "ttml", "pgssub", "dvdsub", "dvbsub", "pgs",
    ];
    let mut subs: Vec<Value> =
        SUBTITLES.iter().map(|f| json!({"Format": f, "Method": "Embed"})).collect();
    subs.extend(
        ["srt", "subrip", "ass", "ssa", "vtt", "pgssub", "sub"]
            .iter()
            .map(|f| json!({"Format": f, "Method": "External"})),
    );
    // Converted video comes in MPEG-TS pieces, not MP4: FFmpeg finds no video or sound
    // after jumping within a stream made of MP4 pieces, so it could only start at 0:00.
    json!({
        "Name": APP_NAME,
        "MaxStreamingBitrate": max_bitrate,
        "MaxStaticBitrate": max_bitrate,
        "MusicStreamingTranscodingBitrate": 384000,
        "DirectPlayProfiles": [{"Type": "Video"}, {"Type": "Audio"}],
        "TranscodingProfiles": [
            {
                "Type": "Video", "Context": "Streaming", "Protocol": "hls", "Container": "ts",
                "VideoCodec": "h264,hevc", "AudioCodec": "aac,ac3,eac3",
                "MaxAudioChannels": "8", "MinSegments": 1, "BreakOnNonKeyFrames": false
            },
            {
                "Type": "Audio", "Context": "Streaming", "Protocol": "http", "Container": "mp3",
                "AudioCodec": "mp3", "MaxAudioChannels": "2"
            }
        ],
        "ContainerProfiles": [],
        "CodecProfiles": [],
        "SubtitleProfiles": subs,
    })
}

/// Suggestions for the home page, each list with what it is based on.
#[derive(Clone, Debug, Default)]
pub struct Ideas {
    /// Id and name of what was watched last.
    seeds: Vec<(String, String)>,
    /// By the name of a watched title.
    pub because: Vec<(String, Vec<Item>)>,
    pub genres: Vec<(String, Vec<Item>)>,
    pub best: Vec<Item>,
}

impl Ideas {
    fn lists(&mut self) -> impl Iterator<Item = &mut Vec<Item>> {
        self.because.iter_mut().chain(&mut self.genres).map(|l| &mut l.1).chain([&mut self.best])
    }
}

/// The latest movies and shows among what was watched.
fn seeds(watched: &[Item]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    for item in watched {
        let id = item.series_id.as_ref().unwrap_or(&item.id);
        if out.len() < 6 && !out.iter().any(|s| s.0 == *id) {
            out.push((id.clone(), item.card_title().to_owned()));
        }
    }
    out
}

/// The genres watched most, the favorite first.
fn favorite_genres(watched: &[Item]) -> Vec<String> {
    let mut counts: Vec<(usize, &String)> = vec![];
    for genre in watched.iter().flat_map(|w| &w.genres) {
        match counts.iter_mut().find(|c| c.1 == genre) {
            Some(count) => count.0 += 1,
            None => counts.push((1, genre)),
        }
    }
    counts.sort_by_key(|c| std::cmp::Reverse(c.0));
    counts.into_iter().take(4).map(|c| c.1.clone()).collect()
}

/// The best rated, as long as they are good.
fn best_of(items: &[Item]) -> Vec<Item> {
    let rating = |i: &Item| i.community_rating.unwrap_or(0.0);
    let mut best: Vec<Item> = items.iter().filter(|i| rating(i) >= 6.0).cloned().collect();
    best.sort_by(|a, b| rating(b).total_cmp(&rating(a)));
    best.truncate(20);
    best
}

/// Orders by rating plus how often the genres were watched lately, and keeps the top.
fn rank_suggestions(mut items: Vec<Item>, watched: &[Item]) -> Vec<Item> {
    let liked = |genre: &String| watched.iter().filter(|w| w.genres.contains(genre)).count() as f64;
    let score = |item: &Item| {
        let best = item.genres.iter().map(liked).fold(0.0, f64::max);
        // Unrated titles count as slightly below average.
        item.community_rating.unwrap_or(5.5) + 3.0 * best / watched.len().max(1) as f64
    };
    items.retain(|i| !i.user_data.played && i.progress().is_none());
    items.sort_by(|a, b| score(b).total_cmp(&score(a)));
    items.truncate(16);
    items
}

fn address_candidates(input: &str) -> Vec<String> {
    let input = input.trim().trim_end_matches('/');
    if input.is_empty() {
        return vec![];
    }
    // People paste the address of the web client.
    let input = input.split("/web").next().unwrap_or(input).trim_end_matches('/');
    if input.starts_with("http://") || input.starts_with("https://") {
        return vec![input.to_owned()];
    }
    let (host, path) = match input.split_once('/') {
        Some((h, p)) => (h, format!("/{p}")),
        None => (input, String::new()),
    };
    let has_port = host.rsplit_once(':').is_some_and(|(_, p)| p.parse::<u16>().is_ok());
    match (has_port, is_local_host(host)) {
        (true, true) => vec![format!("http://{host}{path}"), format!("https://{host}{path}")],
        (true, false) => vec![format!("https://{host}{path}"), format!("http://{host}{path}")],
        (false, true) => vec![
            format!("http://{host}:8096{path}"),
            format!("https://{host}{path}"),
            format!("http://{host}{path}"),
        ],
        (false, false) => vec![
            format!("https://{host}{path}"),
            format!("https://{host}:8920{path}"),
            format!("http://{host}:8096{path}"),
            format!("http://{host}{path}"),
        ],
    }
}

/// Whether `host` (with or without a port) is on this machine or the home network.
pub fn is_local_host(host: &str) -> bool {
    let bare = match host.rsplit_once(':') {
        Some((h, p)) if p.parse::<u16>().is_ok() => h,
        _ => host,
    };
    if let Ok(ip) = bare.trim_matches(['[', ']']).parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_private() || v4.is_loopback() || v4.is_link_local(),
            IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
        };
    }
    !bare.contains('.') || bare.ends_with(".local") || bare.ends_with(".lan") || bare.ends_with(".home.arpa")
}

/// Whether traffic to `base` could be read by others on the way.
pub fn is_exposed(base: &str) -> bool {
    base.strip_prefix("http://")
        .is_some_and(|rest| !is_local_host(rest.split('/').next().unwrap_or(rest)))
}

/// Asks the local network for Jellyfin servers (Jellyfin's UDP discovery).
pub fn discover() -> Vec<DiscoveredServer> {
    let mut found: Vec<DiscoveredServer> = vec![];
    let Ok(socket) = UdpSocket::bind("0.0.0.0:0") else { return found };
    let _ = socket.set_broadcast(true);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = socket.send_to(b"Who is JellyfinServer?", "255.255.255.255:7359");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        if let Ok((n, _)) = socket.recv_from(&mut buf)
            && let Ok(server) = serde_json::from_slice::<DiscoveredServer>(&buf[..n])
            && !server.address.is_empty()
            && !found.iter().any(|s| s.id == server.id)
        {
            found.push(server);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_start_from_what_was_watched_last() {
        let film = |id: &str, genres: &[&str]| Item {
            id: id.into(),
            name: id.to_uppercase(),
            genres: genres.iter().map(|g| g.to_string()).collect(),
            ..Default::default()
        };
        let episode = |id: &str| Item {
            kind: "Episode".into(),
            series_id: Some("s".into()),
            series_name: Some("Show".into()),
            ..film(id, &["Drama"])
        };
        let watched = [film("a", &["Crime"]), episode("e2"), episode("e1"), film("b", &["Crime", "Horror"]), film("c", &["Crime"])];
        let names: Vec<_> = seeds(&watched).into_iter().map(|s| s.1).collect();
        assert_eq!(names, ["A", "Show", "B", "C"]);
        assert_eq!(favorite_genres(&watched), ["Crime", "Drama", "Horror"]);
    }

    #[test]
    fn suggestions_prefer_genres_the_user_watches() {
        let item = |name: &str, rating: f64, genre: &str| Item {
            name: name.into(),
            community_rating: Some(rating),
            genres: vec![genre.into()],
            ..Default::default()
        };
        let watched = [item("", 0.0, "Drama"), item("", 0.0, "Drama")];
        let mut seen = item("Seen", 9.9, "Drama");
        seen.user_data.played = true;
        let ranked = rank_suggestions(vec![item("A", 7.5, "Horror"), seen, item("B", 6.5, "Drama")], &watched);
        let names: Vec<_> = ranked.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["B", "A"]);
    }

    #[test]
    fn copies_on_other_servers_are_left_out() {
        let item = |name: &str, kind: &str, ids: &[(&str, &str)]| Item {
            name: name.into(),
            kind: kind.into(),
            provider_ids: ids.iter().map(|(k, v)| (k.to_string(), Some(v.to_string()))).collect(),
            ..Default::default()
        };
        let items = vec![
            item("A [one]", "Movie", &[("Tmdb", "1"), ("Imdb", "tt1")]),
            item("A [two]", "Movie", &[("Imdb", "tt1")]),
            item("B", "Episode", &[("Tmdb", "1")]),
            item("C", "Movie", &[("Tmdb", "")]),
            item("D", "Movie", &[("Tmdb", ""), ("TmdbCollection", "1")]),
        ];
        let names = |items: Vec<Item>| items.into_iter().map(|i| i.name).collect::<Vec<_>>();
        assert_eq!(names(without_copies(items.clone())), ["A [one]", "B", "C", "D"]);
        assert_eq!(names(alternate(items[..1].to_vec(), items[2..].to_vec())), ["A [one]", "B", "C", "D"]);
    }

    /// Answers requests as `answer` says for their first line, and `None` never.
    fn stand_in(answer: fn(&str) -> Option<&'static str>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{BufRead, BufReader, Write};
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut open = vec![];
            for stream in server.incoming() {
                let mut stream = stream.unwrap();
                let lines: Vec<_> =
                    BufReader::new(&stream).lines().map_while(|l| l.ok()).take_while(|l| !l.is_empty()).collect();
                let _ = tx.send(lines[0].clone());
                match answer(&lines[0]) {
                    Some(text) => stream.write_all(text.as_bytes()).unwrap(),
                    None => open.push(stream),
                }
            }
        });
        (base, rx)
    }

    const ONE_ITEM: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"Items\":[{\"Id\":\"a\",\"Name\":\"\"}]}";

    #[test]
    fn jellyswarrm_is_not_asked_for_what_it_has_to_search() {
        let (base, asked) = stand_in(|line| {
            Some(if line.contains("/System/Info/Public") {
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"ServerName\":\"Home\",\"OperatingSystem\":\"linux\"}"
            } else {
                ONE_ITEM
            })
        });
        let client = Client::new(&base, "d");
        assert_eq!(client.resume().unwrap()[0].id, "a");
        // A clone knows what the server is.
        client.clone().ideas(None).unwrap();
        client.suggestions().unwrap();
        let asked: Vec<_> = asked.try_iter().collect();
        assert_eq!(asked.iter().filter(|line| line.contains("/System/Info")).count(), 1);
        assert!(!asked.iter().any(|line| line.contains("/UserItems/Resume") || line.contains("Random")), "{asked:?}");
        assert!(!asked.iter().any(|line| line.contains("isPlayed=true") && line.contains("Episode")), "{asked:?}");
    }

    #[test]
    fn a_server_that_fails_at_resume_is_asked_in_another_way() {
        let (base, asked) = stand_in(|line| {
            Some(if line.contains("/UserItems/Resume") {
                "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            } else {
                ONE_ITEM
            })
        });
        assert_eq!(Client::new(&base, "d").resume().unwrap()[0].id, "a");
        assert_eq!(asked.try_iter().filter(|line| line.contains("IsResumable")).count(), 1);
    }

    #[test]
    fn a_late_answer_is_not_a_missing_server() {
        let (base, _asked) = stand_in(|_| None);
        let late = Client::new(&base, "d").fetch("/", &[], Some(Duration::from_millis(200))).unwrap_err();
        assert!(is_overwhelmed(&late), "{late:?}");
        assert!(!is_overwhelmed(&ureq::Error::Timeout(ureq::Timeout::Connect)));
        assert!(!is_overwhelmed(&ureq::Error::ConnectionFailed));
        assert!(!is_overwhelmed(&ureq::Error::StatusCode(404)));
    }

    #[test]
    fn pictures_from_elsewhere_have_their_own_address() {
        let client = Client::new("http://server:8096", "d");
        let image = ImageRef { item: String::new(), kind: POSTER, tag: "/a.jpg".into() };
        assert_eq!(client.image_url(&image, 240), "https://image.tmdb.org/t/p/w342/a.jpg");
        assert_eq!(client.image_url(&image, 960), "https://image.tmdb.org/t/p/original/a.jpg");
    }

    #[test]
    fn candidates_prefer_the_likely_scheme() {
        assert_eq!(address_candidates("192.168.1.5")[0], "http://192.168.1.5:8096");
        assert_eq!(address_candidates("192.168.1.5:8096")[0], "http://192.168.1.5:8096");
        assert_eq!(address_candidates("media.example.com")[0], "https://media.example.com");
        assert_eq!(address_candidates("media.example.com:444/jf/")[0], "https://media.example.com:444/jf");
        assert_eq!(address_candidates("https://a.example.com/"), ["https://a.example.com"]);
        assert_eq!(address_candidates("http://nas:8096/web/index.html#/home"), ["http://nas:8096"]);
        assert!(address_candidates("  ").is_empty());
    }

    #[test]
    fn plain_http_is_only_flagged_outside_the_home_network() {
        assert!(is_exposed("http://media.example.com:8096"));
        assert!(!is_exposed("http://10.0.0.2:8096"));
        assert!(!is_exposed("http://nas:8096/jf"));
        assert!(!is_exposed("https://media.example.com"));
    }

    #[test]
    fn track_choice_carries_over_to_another_episode() {
        let track = |kind: &str, index, lang: &str, title: &str| MediaStream {
            kind: kind.into(),
            index,
            language: Some(lang.into()),
            title: Some(title.into()),
            ..Default::default()
        };
        let choice = TrackChoice {
            audio: Some(track("Audio", 2, "ger", "")),
            subtitle: Some(SubtitleChoice::Track(Box::new(track("Subtitle", 4, "eng", "Signs")))),
        };
        // The next episode has its tracks in a different order.
        let next = [
            track("Audio", 1, "ger", ""),
            track("Audio", 2, "eng", ""),
            track("Subtitle", 3, "eng", "Signs"),
            track("Subtitle", 4, "eng", "Full"),
        ];
        assert_eq!(choice.audio_index(&next), Some(1));
        assert_eq!(choice.subtitle_index(&next), Some(3));
        // Without a track in that language the server decides.
        assert_eq!(choice.audio_index(&next[1..]), None);
        let off = TrackChoice { subtitle: Some(SubtitleChoice::Off), ..Default::default() };
        assert_eq!((off.audio_index(&next), off.subtitle_index(&next)), (None, Some(-1)));
    }

    #[test]
    fn added_subtitles_are_told_from_the_ones_before() {
        let file = |index, name: &str| MediaStream {
            kind: "Subtitle".into(),
            is_external: true,
            index,
            path: Some(format!("/m/{name}.srt")),
            display_title: Some("English".into()),
            ..Default::default()
        };
        let source = |media_streams| MediaSource { media_streams, ..Default::default() };
        let before = source(vec![file(0, "a")]);
        assert_eq!(new_subtitles(&before, &source(vec![file(0, "a"), file(1, "b")])), Some(1));
        assert_eq!(new_subtitles(&before, &source(vec![file(0, "b"), file(1, "a")])), Some(0));
        assert_eq!(new_subtitles(&before, &before), None);
    }

    #[test]
    fn auth_header_encodes_values() {
        let c = Client::new("http://x/", "a\"b").with_session("u", "t");
        let h = c.auth_header();
        assert!(h.contains("DeviceId=\"a%22b\""), "{h}");
        assert!(h.ends_with("Token=\"t\""), "{h}");
        assert_eq!(c.base, "http://x");
    }

    #[test]
    fn items_parse_with_missing_and_null_fields() {
        let item: Item = serde_json::from_str(
            r#"{"Id":"1","Name":"Pilot","Type":"Episode","SeriesName":"S","ParentIndexNumber":1,
                "IndexNumber":2,"RunTimeTicks":1000,"UserData":{"PlaybackPositionTicks":250}}"#,
        )
        .unwrap();
        assert_eq!(item.card_title(), "S");
        assert_eq!(item.card_subtitle(), "S1 E2 · Pilot");
        assert_eq!(item.progress(), Some(0.25));
        assert!(item.is_playable());
    }
}
