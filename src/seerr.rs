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
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct MediaInfo {
    tmdb_id: i64,
    media_type: Kind,
    status: i64,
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

    pub fn availability(&self) -> Availability {
        Availability::from_media(self.media_info.as_ref().map_or(0, |m| m.status))
    }

    /// The item in the library, once it is there.
    pub fn library_id(&self) -> Option<&str> {
        self.media_info.as_ref()?.jellyfin_media_id.as_deref().filter(|id| !id.is_empty())
    }

    pub fn season_availability(&self, number: i64) -> Availability {
        let Some(info) = &self.media_info else { return Availability::Missing };
        let in_library = info.seasons.iter().find(|s| s.season_number == number).map_or(0, |s| s.status);
        let known = Availability::from_media(in_library);
        if known != Availability::Missing {
            return known;
        }
        // 1 is waiting and 2 approved. Declined, failed and finished ones don't count.
        let open = info.requests.iter().filter(|r| !r.is4k && matches!(r.status, 1 | 2));
        let asked = open.filter(|r| r.seasons.iter().any(|s| s.season_number == number)).map(|r| r.status).max();
        match asked {
            Some(1) => Availability::Pending,
            Some(_) => Availability::Processing,
            None => Availability::Missing,
        }
    }

    /// Seasons that can still be requested.
    pub fn open_seasons(&self) -> Vec<i64> {
        let numbers = self.seasons.iter().filter(|s| s.episode_count > 0).map(|s| s.season_number);
        numbers.filter(|n| self.season_availability(*n) == Availability::Missing).collect()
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

    /// Asks for a movie, or for the given seasons of a show.
    pub fn request(&self, kind: Kind, id: i64, seasons: &[i64]) -> Result<()> {
        let mut body = json!({ "mediaType": kind, "mediaId": id });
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
        assert_eq!(show.season_availability(1), Availability::Available);
        assert_eq!(show.season_availability(2), Availability::Processing);
        assert_eq!(show.open_seasons(), [3, 4]);
    }
}
