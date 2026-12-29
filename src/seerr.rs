//! Requests for movies and shows that aren't in the library yet, through a Seerr server
//! (also Jellyseerr and Overseerr, which share its API).
//!
//! Like the Jellyfin client, every call blocks and belongs on a worker thread.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ureq::ResponseExt;

use crate::api::{ImageRef, POSTER, WIDE, make_agent, percent_encode};
use crate::filter::{Filter, Length};
use crate::release::More;
use crate::web::Scores;

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Movie,
    Tv,
    /// People turn up in searches too.
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    Missing,
    /// Waiting for somebody to approve it.
    Pending,
    /// Approved, and being downloaded.
    Processing,
    Partial,
    Available,
    Blocked,
}

impl Availability {
    fn from_media(status: i64) -> Self {
        match status {
            2 => Self::Pending,
            3 => Self::Processing,
            4 => Self::Partial,
            5 => Self::Available,
            6 => Self::Blocked,
            // 7 was deleted from the library, so it can be requested again.
            _ => Self::Missing,
        }
    }

    /// `None` for a title that nobody asked for yet.
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Missing => None,
            Self::Pending => Some("Waiting for approval"),
            Self::Processing => Some("Requested"),
            Self::Partial => Some("Partly available"),
            Self::Available => Some("In your library"),
            Self::Blocked => Some("Blocked"),
        }
    }
}

/// A movie or show, from a list or with its details.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Title {
    /// The number at The Movie Database.
    pub id: i64,
    pub media_type: Kind,
    /// Movies have a title and shows a name.
    title: Option<String>,
    name: Option<String>,
    release_date: Option<String>,
    first_air_date: Option<String>,
    pub overview: Option<String>,
    pub vote_average: Option<f64>,
    popularity: f64,
    pub runtime: Option<i64>,
    pub genres: Vec<Genre>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    pub seasons: Vec<Season>,
    media_info: Option<MediaInfo>,
    external_ids: ExternalIds,
    /// Only known once the details are loaded, like the numbers above.
    #[serde(flatten)]
    pub more: More,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ExternalIds {
    imdb_id: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Genre {
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Season {
    pub name: String,
    pub season_number: i64,
    pub episode_count: i64,
    status: i64,
    status4k: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MediaInfo {
    tmdb_id: i64,
    media_type: Kind,
    status: i64,
    status4k: i64,
    jellyfin_media_id: Option<String>,
    seasons: Vec<Season>,
    requests: Vec<Request>,
    download_status: Vec<Transfer>,
    download_status4k: Vec<Transfer>,
}

impl MediaInfo {
    fn status_in(&self, is4k: bool) -> i64 {
        if is4k { self.status4k } else { self.status }
    }

    fn downloads(&self, is4k: bool) -> Vec<Download> {
        gather(if is4k { &self.download_status4k } else { &self.download_status })
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Request {
    id: i64,
    status: i64,
    is4k: bool,
    seasons: Vec<Season>,
    media: Option<Box<MediaInfo>>,
    requested_by: Option<Account>,
    profile_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Account {
    id: i64,
    display_name: String,
}

/// An entry in the download queue of Radarr or Sonarr.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Transfer {
    title: Option<String>,
    size: Option<f64>,
    size_left: Option<f64>,
    status: Option<String>,
    time_left: Option<String>,
    download_id: Option<String>,
    episode: Option<Episode>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Episode {
    season_number: i64,
    episode_number: i64,
}

/// One file or pack that is being downloaded.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Download {
    pub name: String,
    /// In bytes.
    pub size: f64,
    pub done: f64,
    pub seconds_left: Option<u64>,
    /// Something other than plain downloading, such as "Paused".
    pub note: Option<&'static str>,
}

/// How much of the downloads is done, from 0 to 1.
pub fn fraction(downloads: &[Download]) -> f32 {
    let size: f64 = downloads.iter().map(|d| d.size).sum();
    let done: f64 = downloads.iter().map(|d| d.done).sum();
    if size > 0.0 { (done / size).clamp(0.0, 1.0) as f32 } else { 0.0 }
}

/// Sonarr lists a season pack once for each of its episodes, always with the size of the whole.
fn gather(transfers: &[Transfer]) -> Vec<Download> {
    let mut groups: Vec<Vec<&Transfer>> = vec![];
    for t in transfers {
        let same = |g: &&mut Vec<&Transfer>| t.download_id.is_some() && g[0].download_id == t.download_id;
        match groups.iter_mut().find(same) {
            Some(group) => group.push(t),
            None => groups.push(vec![t]),
        }
    }
    let download = |group: Vec<&Transfer>| {
        let t = group[0];
        let release = t.title.clone().unwrap_or_else(|| "Download".into());
        let name = match &t.episode {
            Some(e) if group.len() == 1 => format!("S{} E{}  ·  {release}", e.season_number, e.episode_number),
            _ => release,
        };
        let size = t.size.unwrap_or(0.0).max(0.0);
        Download {
            name,
            size,
            done: (size - t.size_left.unwrap_or(size)).clamp(0.0, size),
            seconds_left: t.time_left.as_deref().and_then(parse_time_left),
            note: match t.status.as_deref().unwrap_or_default() {
                "paused" => Some("Paused"),
                "queued" | "delay" => Some("Queued"),
                "completed" => Some("Moving into the library"),
                "warning" => Some("Needs attention in Radarr or Sonarr"),
                "failed" => Some("Failed"),
                "downloadClientUnavailable" => Some("The download program isn't answering"),
                _ => None,
            },
        }
    };
    groups.into_iter().map(download).collect()
}

/// Reads "00:12:30" or, from a day on, "1.02:00:00".
fn parse_time_left(text: &str) -> Option<u64> {
    let (days, clock) = text.split_once('.').filter(|(d, _)| !d.contains(':')).unwrap_or(("0", text));
    let clock = clock.split('.').next()?;
    let parts: Vec<u64> = clock.split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let [h, m, s] = parts[..] else { return None };
    Some(days.parse::<u64>().ok()? * 86400 + h * 3600 + m * 60 + s)
}

/// Where a request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Downloading,
    /// Radarr or Sonarr has it, but nothing is being downloaded.
    Waiting,
    Pending,
    /// Seerr couldn't hand it on.
    Failed,
    Ready,
}

/// A request of this user, without what there is to say about the title.
#[derive(Clone, Debug)]
pub struct Asked {
    pub id: i64,
    pub kind: Kind,
    pub tmdb_id: i64,
    pub is4k: bool,
    pub stage: Stage,
    pub seasons: Vec<i64>,
    pub library_id: Option<String>,
}

/// A requested title and how far it is.
#[derive(Clone, Debug)]
pub struct Wanted {
    pub title: Title,
    pub is4k: bool,
    pub stage: Stage,
    pub downloads: Vec<Download>,
    /// Part of a show is there already.
    pub partly_there: bool,
    /// Another user who asked for it.
    pub asked_by: Option<String>,
    pub quality: Option<String>,
    pub library_id: Option<String>,
}

fn stage(request: i64, media: i64, downloading: bool) -> Option<Stage> {
    match (request, media) {
        // Declined, blocked or deleted.
        (3, _) | (_, 6 | 7) => None,
        _ if downloading => Some(Stage::Downloading),
        (_, 5) => Some(Stage::Ready),
        (1, _) => Some(Stage::Pending),
        (4, _) => Some(Stage::Failed),
        // This request is done, and the rest of the show wasn't asked for.
        (5, _) => Some(Stage::Ready),
        _ => Some(Stage::Waiting),
    }
}

/// A score that Seerr looked up at IMDb or Rotten Tomatoes.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Rating {
    url: String,
    critics_score: Option<f64>,
    audience_score: Option<f64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Ratings {
    imdb: Option<Rating>,
    rt: Option<Rating>,
}

impl From<Ratings> for Scores {
    fn from(found: Ratings) -> Self {
        let percent = |score: Option<f64>| score.map(|s| s.round().clamp(0.0, 100.0) as u8);
        let rt = found.rt.unwrap_or_default();
        Self {
            imdb: found.imdb.and_then(|r| r.critics_score).filter(|s| *s > 0.0),
            rotten_tomatoes: percent(rt.critics_score),
            audience: percent(rt.audience_score),
            // It is opened in the browser, so only the real site will do.
            tomatoes_url: Some(rt.url).filter(|u| u.starts_with("https://www.rottentomatoes.com/")),
            problem: None,
        }
    }
}

/// A quality to request a title in. Seerr keeps 4K apart: a title can be requested, and
/// be in the library, once in normal quality and once in 4K.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Quality {
    pub label: String,
    pub is4k: bool,
    /// The server and its profile. `None` leaves the choice to Seerr and its rules.
    profile: Option<(i64, i64)>,
}

/// A Radarr or Sonarr server that Seerr hands requests to.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Service {
    id: i64,
    name: String,
    is4k: bool,
    is_default: bool,
    active_profile_id: i64,
    active_anime_profile_id: Option<i64>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Profile {
    id: i64,
    name: String,
}

/// What a Seerr user may do, as the bits that Seerr stores.
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default)]
struct Rights {
    permissions: i64,
}

impl Rights {
    const ADMIN: i64 = 2;
    const MANAGE_REQUESTS: i64 = 16;
    const REQUEST_4K: i64 = 1024;
    const REQUEST_4K_MOVIE: i64 = 2048;
    const REQUEST_4K_TV: i64 = 4096;
    const REQUEST_ADVANCED: i64 = 8192;

    /// Without this, Seerr ignores the chosen profile and doesn't say so.
    fn choose_profile(self) -> bool {
        self.permissions & (Self::ADMIN | Self::MANAGE_REQUESTS | Self::REQUEST_ADVANCED) != 0
    }

    fn request_4k(self, kind: Kind) -> bool {
        let for_kind = if kind == Kind::Tv { Self::REQUEST_4K_TV } else { Self::REQUEST_4K_MOVIE };
        self.permissions & (Self::ADMIN | Self::REQUEST_4K | for_kind) != 0
    }
}

/// The choices for a user, with the one that Seerr would make first. `rules` says that
/// Seerr may pick another profile than the server's usual one.
fn qualities(services: &[(Service, Vec<Profile>)], rights: Rights, kind: Kind, rules: bool) -> Vec<Quality> {
    let mut list = vec![];
    for is4k in [false, true] {
        let servers: Vec<_> = services.iter().filter(|(s, _)| s.is4k == is4k).collect();
        if is4k && !rights.request_4k(kind) {
            continue;
        }
        let usual = servers.iter().find(|(s, _)| s.is_default);
        // Known only if neither a rule nor the profile for anime can apply.
        let certain = usual.filter(|(s, _)| {
            !rules && s.active_anime_profile_id.is_none_or(|id| kind != Kind::Tv || id == s.active_profile_id)
        });
        let known = certain.and_then(|(s, p)| Some((s.id, p.iter().find(|p| p.id == s.active_profile_id)?)));
        if usual.is_some() || !is4k {
            let start = if is4k { "4K default" } else { "Default" };
            let label = known.map_or(start.into(), |(_, p)| format!("{start} ({})", p.name));
            list.push(Quality { label, is4k, profile: None });
        }
        if !rights.choose_profile() {
            continue;
        }
        for (server, profiles) in &servers {
            let others = profiles.iter().filter(|p| known.is_none_or(|(id, usual)| (id, usual.id) != (server.id, p.id)));
            list.extend(others.map(|p| {
                let mut label = p.name.clone();
                if is4k || servers.len() > 1 {
                    label = format!("{label}  ·  {}", server.name);
                }
                Quality { label, is4k, profile: Some((server.id, p.id)) }
            }));
        }
    }
    list
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Page<T> {
    results: Vec<T>,
    #[serde(rename = "totalPages")]
    total_pages: u32,
}

/// The lists to discover something in, each of them with many pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shelf {
    Trending,
    Movies,
    Shows,
    Anime,
}

impl Shelf {
    pub const ALL: [Self; 4] = [Self::Trending, Self::Movies, Self::Shows, Self::Anime];

    pub fn name(self) -> &'static str {
        match self {
            Self::Trending => "Trending",
            Self::Movies => "Popular movies",
            Self::Shows => "Popular shows",
            Self::Anime => "Popular anime",
        }
    }

    /// Seerr has fixed lists of what is trending, so those are gone through here.
    pub fn knows_length(self) -> bool {
        self != Self::Trending
    }

    /// Where Seerr has it. Anime is what carries that keyword at The Movie Database.
    fn paths(self) -> &'static [&'static str] {
        match self {
            Self::Trending => &["/discover/trending?"],
            Self::Movies => &["/discover/movies?"],
            Self::Shows => &["/discover/tv?"],
            Self::Anime => &["/discover/tv?keywords=210024&", "/discover/movies?keywords=210024&"],
        }
    }
}

const MOST_TRENDING: u32 = 15;

/// What a list is asked for on top, to have it filtered.
fn filter_query(filter: Filter, shows: bool) -> String {
    let mut query = String::new();
    if let Some((from, to)) = filter.released.years() {
        let date = if shows { "firstAirDate" } else { "primaryReleaseDate" };
        query += &format!("&{date}Gte={from}-01-01&{date}Lte={to}-12-31");
    }
    if filter.rating > 0 {
        // A few votes don't say much, and the best scores are all from titles with one.
        query += &format!("&voteAverageGte={}&voteCountGte=50", filter.rating);
    }
    if let Length::Between(from, to) = filter.length {
        // Both ends count, and 0 is for unknown.
        query += &format!("&withRuntimeGte={}&withRuntimeLte={}", from.max(1), to - 1);
    }
    query
}

/// One page of a shelf, and whether there is another.
pub struct Shelved {
    pub titles: Vec<Title>,
    pub more: bool,
}

impl Title {
    pub fn name(&self) -> &str {
        self.title.as_deref().or(self.name.as_deref()).unwrap_or("Untitled")
    }

    pub fn year(&self) -> Option<&str> {
        self.release_date.as_deref().or(self.first_air_date.as_deref())?.get(..4)
    }

    pub fn poster(&self) -> Option<ImageRef> {
        remote_image(POSTER, self.poster_path.as_ref())
    }

    pub fn backdrop(&self) -> Option<ImageRef> {
        remote_image(WIDE, self.backdrop_path.as_ref())
    }

    /// In normal quality.
    pub fn availability(&self) -> Availability {
        self.availability_in(false)
    }

    pub fn availability_in(&self, is4k: bool) -> Availability {
        Availability::from_media(self.media_info.as_ref().map_or(0, |m| m.status_in(is4k)))
    }

    /// How far its download is, from 0 to 1, if there is one.
    pub fn download_progress(&self, is4k: bool) -> Option<f32> {
        let downloads = self.media_info.as_ref()?.downloads(is4k);
        (!downloads.is_empty()).then(|| fraction(&downloads))
    }

    /// Whether any of it can still be requested.
    pub fn is_open(&self, is4k: bool) -> bool {
        // A blocked title has that status in normal quality only, but it counts for both.
        self.availability() != Availability::Blocked
            && match self.media_type {
                Kind::Tv => !self.open_seasons(is4k).is_empty(),
                _ => self.availability_in(is4k) == Availability::Missing,
            }
    }

    /// Only known once the details are loaded.
    pub fn imdb_id(&self) -> &str {
        self.external_ids.imdb_id.as_deref().unwrap_or_default()
    }

    /// The item in the library, once it is there.
    pub fn library_id(&self) -> Option<&str> {
        self.media_info.as_ref()?.jellyfin_media_id.as_deref().filter(|id| !id.is_empty())
    }

    pub fn season_availability(&self, number: i64, is4k: bool) -> Availability {
        let Some(info) = &self.media_info else { return Availability::Missing };
        let in_library = info.seasons.iter().find(|s| s.season_number == number).map_or(0, |s| if is4k { s.status4k } else { s.status });
        let known = Availability::from_media(in_library);
        if known != Availability::Missing {
            return known;
        }
        // 1 is waiting and 2 approved. Declined, failed and finished ones don't count.
        let open = info.requests.iter().filter(|r| r.is4k == is4k && matches!(r.status, 1 | 2));
        let asked = open.filter(|r| r.seasons.iter().any(|s| s.season_number == number)).map(|r| r.status).max();
        match asked {
            Some(1) => Availability::Pending,
            Some(_) => Availability::Processing,
            None => Availability::Missing,
        }
    }

    /// Seasons that can still be requested.
    pub fn open_seasons(&self, is4k: bool) -> Vec<i64> {
        let numbers = self.seasons.iter().filter(|s| s.episode_count > 0).map(|s| s.season_number);
        numbers.filter(|n| self.season_availability(*n, is4k) == Availability::Missing).collect()
    }
}

/// Takes from each list in turn what can be requested, and every title only once.
fn mix(lists: Vec<Vec<Title>>, watched: &[(i64, bool)]) -> Vec<Title> {
    let mut out: Vec<Title> = vec![];
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut lists: Vec<_> = lists.into_iter().map(Vec::into_iter).collect();
    for _ in 0..longest {
        for title in lists.iter_mut().filter_map(Iterator::next) {
            let key = (title.id, title.media_type == Kind::Tv);
            let known = watched.contains(&key) || out.iter().any(|o| (o.id, o.media_type == Kind::Tv) == key);
            if !known && title.poster_path.is_some() && title.availability() == Availability::Missing {
                out.push(title);
            }
        }
    }
    out
}

fn remote_image(kind: &'static str, path: Option<&String>) -> Option<ImageRef> {
    path.map(|p| ImageRef { item: String::new(), kind, tag: p.clone() })
}

pub struct Seerr {
    agent: ureq::Agent,
    base: String,
    key: String,
    /// The Seerr account that belongs to the signed-in Jellyfin user.
    user: Option<i64>,
    pub version: String,
    /// Titles by their number, because lists of requests don't have the names.
    titles: Mutex<HashMap<(Kind, i64), Title>>,
}

impl Seerr {
    /// Checks the address and key, and finds the user's own Seerr account, so that
    /// requests count as theirs instead of the administrator's.
    pub fn connect(address: &str, key: &str, jellyfin_user: &str) -> Result<Self> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Info {
            version: String,
        }
        #[derive(Deserialize)]
        struct User {
            id: i64,
        }
        let agent = make_agent(Duration::from_secs(30));
        let status = format!("{}/api/v1/status", tidy_address(address));
        let mut response = agent.get(&status).call().map_err(|_| "No Seerr server answers at this address".to_owned())?;
        // Where a redirect led, such as from http to https. Requests can't follow one.
        let found = response.get_uri().to_string();
        let info: Info = response.body_mut().read_json().map_err(|_| "That address isn't a Seerr server".to_owned())?;
        let base = found.split("/api/v1/status").next().unwrap_or_default().to_owned();
        if info.version.is_empty() || base.is_empty() {
            return Err("That address isn't a Seerr server".into());
        }
        let mut seerr = Self { agent, base, key: key.trim().to_owned(), user: None, version: info.version, titles: Mutex::default() };
        seerr.get::<User>("/auth/me").map_err(|_| "Seerr didn't accept the API key".to_owned())?;
        seerr.user = seerr.get::<User>(&format!("/user/jellyfin/{jellyfin_user}")).ok().map(|u| u.id);
        Ok(seerr)
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let mut request = self.agent.get(format!("{}/api/v1{path}", self.base)).header("X-Api-Key", &self.key);
        if let Some(user) = self.user {
            request = request.header("X-API-User", user.to_string());
        }
        let mut response = request.call().map_err(describe)?;
        response.body_mut().read_json().map_err(|e| format!("Unexpected answer from Seerr: {e}"))
    }

    fn list(&self, path: &str) -> Result<Vec<Title>> {
        let page: Page<Title> = self.get(path)?;
        Ok(page.results.into_iter().filter(|t| t.media_type != Kind::Other).collect())
    }

    pub fn search(&self, term: &str) -> Result<Vec<Title>> {
        self.list(&format!("/search?query={}", percent_encode(term)))
    }

    /// Pages count from 1.
    pub fn shelf(&self, shelf: Shelf, filter: Filter, page: u32) -> Result<Shelved> {
        let mut all = Shelved { titles: vec![], more: false };
        for path in shelf.paths() {
            let extra = if shelf == Shelf::Trending { String::new() } else { filter_query(filter, path.contains("/tv")) };
            let found: Page<Title> = self.get(&format!("{path}page={page}{extra}"))?;
            all.more |= page < found.total_pages;
            all.titles.extend(found.results.into_iter().filter(|t| t.media_type != Kind::Other));
        }
        if shelf.paths().len() > 1 {
            all.titles.sort_by(|a, b| b.popularity.total_cmp(&a.popularity));
        }
        if shelf == Shelf::Trending && filter.is_on() {
            all.titles.retain(|t| filter.has(t.year().and_then(|y| y.parse().ok()), t.vote_average));
            // Little that is further down passes, and each page is a question to Seerr.
            all.more &= page < MOST_TRENDING;
        }
        Ok(all)
    }

    /// Titles that aren't in the library, going by what was watched: numbers at The Movie
    /// Database, and whether each is a show.
    pub fn suggestions(&self, watched: &[(i64, bool)]) -> Result<Vec<Title>> {
        let mut lists = vec![];
        for (id, is_show) in watched.iter().take(5) {
            let path = if *is_show { "tv" } else { "movie" };
            // Some titles have none, and one that is unknown shouldn't cost the whole row.
            lists.push(self.list(&format!("/{path}/{id}/recommendations")).unwrap_or_default());
        }
        let mut found = mix(lists, watched);
        if found.len() < 10 {
            found = mix(vec![found, self.shelf(Shelf::Trending, Filter::default(), 1)?.titles], watched);
        }
        found.truncate(20);
        Ok(found)
    }

    pub fn details(&self, kind: Kind, id: i64) -> Result<Title> {
        let path = if kind == Kind::Tv { "tv" } else { "movie" };
        let mut title: Title = self.get(&format!("/{path}/{id}"))?;
        title.media_type = kind;
        Ok(title)
    }

    /// What this user asked for most recently.
    pub fn my_requests(&self) -> Result<Vec<Title>> {
        let by = self.user.map(|u| format!("&requestedBy={u}")).unwrap_or_default();
        let page: Page<Request> = self.get(&format!("/request?take=60&sort=added{by}"))?;
        let mut seen = vec![];
        for media in page.results.into_iter().filter_map(|r| r.media) {
            let key = (media.media_type, media.tmdb_id);
            if !seen.contains(&key) {
                seen.push(key);
            }
        }
        // The list has only numbers. Seerr keeps the names it looked up before.
        Ok(seen.into_iter().take(30).filter_map(|(kind, id)| self.details(kind, id).ok()).collect())
    }

    /// The latest requests of this user, except for declined ones.
    pub fn asked(&self) -> Result<Vec<Asked>> {
        let by = self.user.map(|u| format!("&requestedBy={u}")).unwrap_or_default();
        let page: Page<Request> = self.get(&format!("/request?take=100&sort=added{by}"))?;
        let asked = page.results.into_iter().filter_map(|r| {
            let media = r.media?;
            Some(Asked {
                id: r.id,
                kind: media.media_type,
                tmdb_id: media.tmdb_id,
                is4k: r.is4k,
                stage: stage(r.status, media.status_in(r.is4k), !media.downloads(r.is4k).is_empty())?,
                seasons: r.seasons.iter().map(|s| s.season_number).collect(),
                library_id: media.jellyfin_media_id.filter(|id| !id.is_empty()),
            })
        });
        Ok(asked.collect())
    }

    fn named(&self, kind: Kind, id: i64) -> Option<Title> {
        let known = self.titles.lock().unwrap().get(&(kind, id)).cloned();
        known.or_else(|| {
            let title = self.details(kind, id).ok()?;
            self.titles.lock().unwrap().insert((kind, id), title.clone());
            Some(title)
        })
    }

    /// The latest requests that this user may see, with their downloads.
    pub fn wanted(&self) -> Result<Vec<Wanted>> {
        let page: Page<Request> = self.get("/request?take=60&sort=added")?;
        let mut out: Vec<Wanted> = vec![];
        for r in page.results {
            let Some(media) = r.media else { continue };
            let downloads = media.downloads(r.is4k);
            let Some(stage) = stage(r.status, media.status_in(r.is4k), !downloads.is_empty()) else { continue };
            // A show may have several requests, for different seasons.
            let same = |w: &&mut Wanted| {
                (w.title.media_type, w.title.id, w.is4k) == (media.media_type, media.tmdb_id, r.is4k)
            };
            if let Some(known) = out.iter_mut().find(same) {
                if known.stage == Stage::Ready {
                    known.stage = stage;
                }
                continue;
            }
            if stage == Stage::Ready && out.iter().filter(|w| w.stage == Stage::Ready).count() >= 12 {
                continue;
            }
            let Some(title) = self.named(media.media_type, media.tmdb_id) else { continue };
            out.push(Wanted {
                title,
                is4k: r.is4k,
                stage,
                downloads,
                partly_there: media.status_in(r.is4k) == 4,
                asked_by: r.requested_by.filter(|a| Some(a.id) != self.user).map(|a| a.display_name),
                quality: r.profile_name,
                library_id: media.jellyfin_media_id.filter(|id| !id.is_empty()),
            });
        }
        Ok(out)
    }

    /// What Seerr knows of the scores. Its search at Rotten Tomatoes goes by name and year.
    pub fn scores(&self, kind: Kind, id: i64) -> Result<Scores> {
        let ratings = if kind == Kind::Tv {
            Ratings { rt: Some(self.get(&format!("/tv/{id}/ratings"))?), imdb: None }
        } else {
            self.get(&format!("/movie/{id}/ratingscombined"))?
        };
        Ok(ratings.into())
    }

    /// The qualities that this user can choose from, never empty.
    pub fn qualities(&self, kind: Kind) -> Result<Vec<Quality>> {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Details {
            profiles: Vec<Profile>,
        }
        let path = if kind == Kind::Tv { "/service/sonarr" } else { "/service/radarr" };
        let rights: Rights = self.get("/auth/me")?;
        // Others wouldn't get to see the list of rules.
        let rules = !rights.choose_profile() || self.get::<Vec<Value>>("/overrideRule").map_or(true, |r| !r.is_empty());
        let services: Vec<Service> = self.get(path)?;
        let with_profiles = services.into_iter().map(|s| {
            // One server that is switched off shouldn't hide the choices of the others.
            let details = self.get::<Details>(&format!("{path}/{}", s.id)).unwrap_or_default();
            (s, details.profiles)
        });
        Ok(qualities(&with_profiles.collect::<Vec<_>>(), rights, kind, rules))
    }

    /// Asks for a movie, or for the given seasons of a show.
    pub fn request(&self, kind: Kind, id: i64, seasons: &[i64], quality: &Quality) -> Result<()> {
        let mut body = json!({ "mediaType": kind, "mediaId": id, "is4k": quality.is4k });
        if let Some((server, profile)) = quality.profile {
            body["serverId"] = json!(server);
            body["profileId"] = json!(profile);
        }
        if kind == Kind::Tv {
            body["seasons"] = json!(seasons);
        }
        // Errors explain themselves in the body, which ureq drops unless told otherwise.
        let mut request = self
            .agent
            .post(format!("{}/api/v1/request", self.base))
            .config()
            .http_status_as_error(false)
            .build()
            .header("X-Api-Key", &self.key);
        if let Some(user) = self.user {
            request = request.header("X-API-User", user.to_string());
        }
        let mut response = request.send_json(&body).map_err(describe)?;
        if response.status().as_u16() == 201 {
            return Ok(());
        }
        let answer: Value = response.body_mut().read_json().unwrap_or_default();
        let why = answer["message"].as_str().or(answer["error"].as_str());
        Err(why.unwrap_or("Seerr couldn't create the request").to_owned())
    }
}

fn describe(err: ureq::Error) -> String {
    match err {
        ureq::Error::StatusCode(401 | 403) => "Seerr doesn't allow that".into(),
        ureq::Error::StatusCode(code) => format!("Seerr answered with error {code}"),
        ureq::Error::Timeout(_) => "Seerr took too long to answer".into(),
        _ => "Couldn't connect to Seerr".into(),
    }
}

/// The address without what people paste along with it.
fn tidy_address(input: &str) -> String {
    let input = input.trim();
    let input = input.split("/api/v1").next().unwrap_or(input).trim_end_matches('/');
    if input.contains("://") { input.to_owned() } else { format!("http://{input}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Released;

    #[test]
    fn filters_become_a_query() {
        let mut filter = Filter { released: Released::Decade(1990), rating: 7, length: Length::Between(0, 30) };
        assert_eq!(
            filter_query(filter, false),
            "&primaryReleaseDateGte=1990-01-01&primaryReleaseDateLte=1999-12-31&voteAverageGte=7&voteCountGte=50\
             &withRuntimeGte=1&withRuntimeLte=29"
        );
        filter = Filter { released: Released::Before1970, ..Default::default() };
        assert_eq!(filter_query(filter, true), "&firstAirDateGte=1880-01-01&firstAirDateLte=1969-12-31");
        assert_eq!(filter_query(Filter::default(), true), "");
    }

    #[test]
    fn suggestions_leave_out_what_is_there_already() {
        let title = |id, status| Title {
            id,
            poster_path: Some("/p.jpg".into()),
            media_info: Some(MediaInfo { status, ..Default::default() }),
            ..Default::default()
        };
        let bare = Title { poster_path: None, ..title(9, 0) };
        let lists = vec![vec![title(1, 0), title(2, 5), title(3, 0)], vec![title(4, 0), title(1, 0), title(5, 2), bare]];
        let ids: Vec<i64> = mix(lists, &[(3, false), (4, true)]).iter().map(|t| t.id).collect();
        assert_eq!(ids, [1, 4]);
    }

    #[test]
    fn addresses_are_tidied() {
        assert_eq!(tidy_address(" 192.168.1.5:5055/ "), "http://192.168.1.5:5055");
        assert_eq!(tidy_address("https://x.example/seerr/api/v1/status"), "https://x.example/seerr");
    }

    #[test]
    fn lists_hold_movies_shows_and_people() {
        let page: Page<Title> = serde_json::from_str(
            r#"{"results":[
                {"id":1,"mediaType":"movie","title":"A","releaseDate":"2019-10-11","voteAverage":9,"posterPath":"/a.jpg",
                 "mediaInfo":{"status":5,"jellyfinMediaId":"abc"}},
                {"id":2,"mediaType":"tv","name":"B","firstAirDate":"","posterPath":null},
                {"id":3,"mediaType":"person","name":"C"}]}"#,
        )
        .unwrap();
        let [a, b, c] = &page.results[..] else { panic!() };
        assert_eq!((a.name(), a.year(), a.library_id()), ("A", Some("2019"), Some("abc")));
        assert_eq!(a.availability(), Availability::Available);
        assert_eq!((b.name(), b.year(), b.availability()), ("B", None, Availability::Missing));
        assert!(b.poster().is_none());
        assert_eq!(c.media_type, Kind::Other);
    }

    #[test]
    fn only_missing_seasons_can_be_requested() {
        let show: Title = serde_json::from_str(
            r#"{"id":1,"name":"S","seasons":[
                {"seasonNumber":1,"episodeCount":7},{"seasonNumber":2,"episodeCount":7},{"seasonNumber":3,"episodeCount":7},
                {"seasonNumber":4,"episodeCount":7},{"seasonNumber":5,"episodeCount":0}],
              "mediaInfo":{"status":4,"seasons":[{"seasonNumber":1,"status":5}],"requests":[
                {"status":2,"seasons":[{"seasonNumber":2,"status":2}]},
                {"status":3,"seasons":[{"seasonNumber":3,"status":3}]},
                {"status":1,"is4k":true,"seasons":[{"seasonNumber":4,"status":1}]}]}}"#,
        )
        .unwrap();
        assert_eq!(show.season_availability(1, false), Availability::Available);
        assert_eq!(show.season_availability(2, false), Availability::Processing);
        assert_eq!(show.open_seasons(false), [3, 4]);
        assert_eq!(show.season_availability(4, true), Availability::Pending);
        assert_eq!(show.open_seasons(true), [1, 2, 3]);
    }

    #[test]
    fn downloads_are_added_up_once_per_pack() {
        let media: MediaInfo = serde_json::from_str(
            r#"{"status":3,"downloadStatus":[
                {"title":"Show.S01","size":1000,"sizeLeft":250,"status":"downloading","timeLeft":"00:01:30","downloadId":"A",
                 "episode":{"seasonNumber":1,"episodeNumber":1}},
                {"title":"Show.S01","size":1000,"sizeLeft":250,"status":"downloading","timeLeft":"00:01:30","downloadId":"A",
                 "episode":{"seasonNumber":1,"episodeNumber":2}},
                {"title":"Show.S02E03","size":1000,"sizeLeft":1000,"status":"queued","timeLeft":null,"downloadId":"B",
                 "episode":{"seasonNumber":2,"episodeNumber":3}}]}"#,
        )
        .unwrap();
        let found = media.downloads(false);
        let names: Vec<_> = found.iter().map(|d| (d.name.as_str(), d.seconds_left, d.note)).collect();
        assert_eq!(names, [("Show.S01", Some(90), None), ("S2 E3  ·  Show.S02E03", None, Some("Queued"))]);
        assert_eq!(fraction(&found), 0.375);
        assert!(media.downloads(true).is_empty());
        assert_eq!(parse_time_left("1.02:00:05"), Some(93605));
        assert_eq!(parse_time_left("00:00:07.123"), Some(7));
        assert_eq!(parse_time_left("soon"), None);
    }

    #[test]
    fn requests_have_a_stage() {
        assert_eq!(stage(2, 3, true), Some(Stage::Downloading));
        assert_eq!(stage(2, 3, false), Some(Stage::Waiting));
        assert_eq!(stage(1, 2, false), Some(Stage::Pending));
        assert_eq!(stage(4, 3, false), Some(Stage::Failed));
        assert_eq!(stage(5, 5, false), Some(Stage::Ready));
        assert_eq!(stage(3, 1, false), None);
    }

    #[test]
    fn scores_are_read_and_may_be_missing() {
        let scores = |json: &str| Scores::from(serde_json::from_str::<Ratings>(json).unwrap());
        let both = scores(
            r#"{"rt":{"title":"A","url":"https://www.rottentomatoes.com/m/a","criticsRating":"Fresh","criticsScore":87,
                "audienceRating":"Upright","audienceScore":91,"year":2010},
                "imdb":{"title":"A","url":"https://www.imdb.com/title/tt1","criticsScore":8.8,"criticsScoreCount":5}}"#,
        );
        assert_eq!((both.imdb, both.rotten_tomatoes, both.audience), (Some(8.8), Some(87), Some(91)));
        assert_eq!(both.tomatoes_url.as_deref(), Some("https://www.rottentomatoes.com/m/a"));
        let odd = scores(r#"{"rt":{"url":"file:///x","audienceScore":null}}"#);
        assert_eq!(odd, Scores::default());
    }

    #[test]
    fn a_movie_can_be_open_in_4k_only() {
        let movie = |info: &str| -> Title { serde_json::from_str(&format!(r#"{{"id":1,"mediaInfo":{info}}}"#)).unwrap() };
        let here = movie(r#"{"status":5,"status4k":1}"#);
        assert_eq!((here.is_open(false), here.is_open(true)), (false, true));
        let blocked = movie(r#"{"status":6,"status4k":1}"#);
        assert_eq!((blocked.is_open(false), blocked.is_open(true)), (false, false));
    }

    #[test]
    fn qualities_follow_the_servers_and_the_users_rights() {
        let profile = |id, name: &str| Profile { id, name: name.into() };
        let server = |id, name: &str, is4k| Service {
            id,
            name: name.into(),
            is4k,
            is_default: true,
            active_profile_id: 4,
            active_anime_profile_id: Some(6),
        };
        let services = [
            (server(0, "Radarr", false), vec![profile(4, "HD-1080p"), profile(6, "HD-720p")]),
            (server(1, "Radarr 4K", true), vec![profile(4, "Ultra-HD"), profile(5, "Any")]),
        ];
        let labels = |permissions, kind, rules| -> Vec<String> {
            qualities(&services, Rights { permissions }, kind, rules).into_iter().map(|q| q.label).collect()
        };
        let all = ["Default (HD-1080p)", "HD-720p", "4K default (Ultra-HD)", "Any  ·  Radarr 4K"];
        assert_eq!(labels(Rights::ADMIN, Kind::Movie, false), all);
        // The profile for anime differs, so the default isn't certain and all are listed.
        assert_eq!(labels(Rights::REQUEST_ADVANCED, Kind::Tv, false), ["Default", "HD-1080p", "HD-720p"]);
        assert_eq!(labels(Rights::REQUEST_4K_MOVIE, Kind::Movie, true), ["Default", "4K default"]);
        assert_eq!(labels(32, Kind::Movie, true), ["Default"]);
        assert_eq!(qualities(&[], Rights::default(), Kind::Movie, true).len(), 1);
    }
}
