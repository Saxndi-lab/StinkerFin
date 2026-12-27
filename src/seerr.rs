//! Requests for movies and shows that aren't in the library yet, through a Seerr server
//! (also Jellyseerr and Overseerr, which share its API).
//!
//! Like the Jellyfin client, every call blocks and belongs on a worker thread.

use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use ureq::ResponseExt;

use crate::api::{ImageRef, POSTER, WIDE, make_agent, percent_encode};
use crate::web::Scores;

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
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
    pub runtime: Option<i64>,
    pub genres: Vec<Genre>,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    pub seasons: Vec<Season>,
    media_info: Option<MediaInfo>,
    external_ids: ExternalIds,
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
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Request {
    status: i64,
    is4k: bool,
    seasons: Vec<Season>,
    media: Option<Box<MediaInfo>>,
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
        let status = self.media_info.as_ref().map_or(0, |m| if is4k { m.status4k } else { m.status });
        Availability::from_media(status)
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
        let mut seerr = Self { agent, base, key: key.trim().to_owned(), user: None, version: info.version };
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

    pub fn trending(&self) -> Result<Vec<Title>> {
        self.list("/discover/trending")
    }

    pub fn popular(&self, kind: Kind) -> Result<Vec<Title>> {
        self.list(if kind == Kind::Tv { "/discover/tv" } else { "/discover/movies" })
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
        let page: Page<Request> = self.get(&format!("/request?take=20&sort=added{by}"))?;
        let mut seen = vec![];
        for media in page.results.into_iter().filter_map(|r| r.media) {
            let key = (media.media_type, media.tmdb_id);
            if !seen.contains(&key) {
                seen.push(key);
            }
        }
        // The list has only numbers. Seerr keeps the names it looked up before.
        Ok(seen.into_iter().take(12).filter_map(|(kind, id)| self.details(kind, id).ok()).collect())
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
