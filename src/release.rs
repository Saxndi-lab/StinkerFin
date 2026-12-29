//! Who made a title and where it came out, from the details that Seerr passes on from
//! The Movie Database.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

use crate::api::{FACE, ImageRef};
use crate::trailer;

/// The part of a title's details that only its page shows.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct More {
    #[serde(deserialize_with = "lenient")]
    credits: Credits,
    /// Only shows have networks, such as HBO or Netflix.
    #[serde(deserialize_with = "lenient")]
    networks: Vec<Named>,
    #[serde(deserialize_with = "lenient")]
    origin_country: Vec<String>,
    #[serde(deserialize_with = "lenient")]
    production_countries: Vec<Country>,
    /// Only movies have these.
    #[serde(deserialize_with = "lenient")]
    releases: Releases,
    #[serde(deserialize_with = "lenient")]
    watch_providers: Vec<Providers>,
    #[serde(deserialize_with = "lenient")]
    related_videos: Vec<Video>,
}

/// None of this is worth failing for, so what has another form than expected is left out.
fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Credits {
    cast: Vec<Person>,
    crew: Vec<Person>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Person {
    id: i64,
    pub name: String,
    character: Option<String>,
    job: Option<String>,
    profile_path: Option<String>,
}

impl Person {
    /// Whom they play, or what they did.
    pub fn role(&self) -> &str {
        self.character.as_deref().or(self.job.as_deref()).unwrap_or_default()
    }

    pub fn face(&self) -> Option<ImageRef> {
        self.profile_path.as_ref().map(|p| ImageRef { item: String::new(), kind: FACE, tag: p.clone() })
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Named {
    name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Country {
    iso_3166_1: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Releases {
    results: Vec<ReleasesIn>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct ReleasesIn {
    iso_3166_1: String,
    release_dates: Vec<ReleaseDate>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct ReleaseDate {
    release_date: String,
    /// 1 is a premiere, 2 and 3 are movie theaters, 4 is digital, 5 a disc, 6 TV.
    #[serde(rename = "type")]
    kind: i64,
    /// Often the service that a digital release was on.
    note: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Providers {
    iso_3166_1: String,
    /// Those with a subscription.
    flatrate: Vec<Named>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Video {
    site: Option<String>,
    key: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

impl More {
    /// The cast in the order of the credits, then who made it. Each person once.
    pub fn people(&self) -> Vec<&Person> {
        const JOBS: [&str; 7] =
            ["Director", "Writer", "Screenplay", "Novel", "Producer", "Original Music Composer", "Director of Photography"];
        let crew = JOBS.iter().flat_map(|job| self.credits.crew.iter().filter(move |p| p.job.as_deref() == Some(*job)));
        let mut out: Vec<&Person> = vec![];
        for person in self.credits.cast.iter().take(18).chain(crew) {
            if out.len() < 26 && !person.name.is_empty() && !out.iter().any(|p| p.id == person.id) {
                out.push(person);
            }
        }
        out
    }

    /// The first release that everyone could see, and its country. Among several on that day, one
    /// in a country that made it.
    fn first(&self) -> Option<(&str, &ReleaseDate)> {
        let all = || self.releases.results.iter().flat_map(|r| r.release_dates.iter().map(|d| (r.iso_3166_1.as_str(), d)));
        let day = |d: &ReleaseDate| d.release_date.get(..10).map(str::to_owned);
        let made = |c: &str| self.production_countries.iter().position(|p| p.iso_3166_1 == c).unwrap_or(usize::MAX);
        let earliest = |premiere: bool| {
            let known = all().filter(|(_, d)| (d.kind == 1) == premiere && day(d).is_some());
            known.min_by_key(|(c, d)| (day(d), made(c)))
        };
        earliest(false).or_else(|| earliest(true))
    }

    /// Where it came out: the network of a show, or how a movie was released.
    pub fn platform(&self) -> Option<String> {
        if !self.networks.is_empty() {
            return list(self.networks.iter().map(|n| n.name.clone()), 4);
        }
        let (country, first) = self.first()?;
        let there = self.releases.results.iter().filter(|r| r.iso_3166_1 == country).flat_map(|r| &r.release_dates);
        let named = |kind: i64| {
            let of = there.clone().filter(move |d| d.kind == kind);
            of.filter_map(|d| d.note.as_deref().map(str::trim)).find(|n| !n.is_empty()).map(str::to_owned)
        };
        let has = |kinds: &[i64]| there.clone().any(|d| kinds.contains(&d.kind));
        let mut out = vec![];
        if has(&[2, 3]) {
            out.push("Movie theaters".to_owned());
        }
        if has(&[4]) {
            out.push(named(4).unwrap_or_else(|| "Digital".into()));
        }
        if has(&[6]) {
            out.push(named(6).unwrap_or_else(|| "TV".into()));
        }
        if out.is_empty() {
            out.push(if first.kind == 5 { "Disc" } else { "Premiere only" }.to_owned());
        }
        list(out.into_iter(), 4)
    }

    /// The countries a show is from, or where a movie came out first, with the day.
    pub fn release_country(&self) -> Option<(String, Option<&str>)> {
        if let Some((country, date)) = self.first() {
            return Some((country_name(country), date.release_date.get(..10)));
        }
        let from = if self.origin_country.is_empty() { self.made_in() } else { self.countries(self.origin_country.iter()) };
        from.map(|c| (c, None))
    }

    pub fn made_in(&self) -> Option<String> {
        self.countries(self.production_countries.iter().map(|c| &c.iso_3166_1))
    }

    fn countries<'a>(&self, codes: impl Iterator<Item = &'a String>) -> Option<String> {
        list(codes.map(|c| country_name(c)), 5)
    }

    /// The subscriptions that have it now in this country, a code such as "US".
    pub fn streams_on(&self, region: &str) -> Option<String> {
        let here = self.watch_providers.iter().find(|p| p.iso_3166_1 == region)?;
        list(here.flatrate.iter().map(|p| p.name.clone()), 5)
    }

    /// The address of the trailer, or of a teaser if there is no other.
    pub fn trailer(&self) -> Option<String> {
        let of = |kind: &str| {
            let on_youtube = self.related_videos.iter().filter(|v| v.site.as_deref() == Some("YouTube"));
            on_youtube.filter(|v| v.kind.as_deref() == Some(kind)).find_map(|v| trailer::on_youtube(v.key.as_deref()?))
        };
        of("Trailer").or_else(|| of("Teaser"))
    }
}

/// The first `most` of them in one line, each once.
fn list(names: impl Iterator<Item = String>, most: usize) -> Option<String> {
    let mut out: Vec<String> = vec![];
    for name in names {
        if out.len() < most && !name.is_empty() && !out.contains(&name) {
            out.push(name);
        }
    }
    (!out.is_empty()).then(|| out.join(", "))
}

/// The name for a code such as "US", or the code itself if it isn't known.
pub fn country_name(code: &str) -> String {
    let lines = include_str!("../assets/countries.txt").lines();
    let name = lines.filter_map(|l| l.split_once(' ')).find(|(c, _)| *c == code).map(|(_, name)| name);
    name.unwrap_or(code).to_owned()
}

/// The country that Windows is set to.
pub fn region() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultGeoName;
        let mut name = [0u16; 16];
        // SAFETY: The length is that of the buffer.
        let len = unsafe { GetUserDefaultGeoName(name.as_mut_ptr(), name.len() as i32) };
        let name = String::from_utf16_lossy(&name[..(len.max(1) - 1) as usize]);
        // It may also be a part of the world, such as "001".
        if name.len() == 2 {
            return name;
        }
    }
    "US".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn more(json: &str) -> More {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn movies_say_where_they_came_out_first() {
        let movie = more(
            r#"{"productionCountries":[{"iso_3166_1":"US","name":"United States of America"},{"iso_3166_1":"GB","name":"United Kingdom"}],
                "releases":{"results":[
                    {"iso_3166_1":"FR","release_dates":[{"release_date":"2010-05-02T00:00:00.000Z","type":1,"note":"Cannes"},
                                                        {"release_date":"2010-07-16T00:00:00.000Z","type":3}]},
                    {"iso_3166_1":"US","release_dates":[{"release_date":"2010-07-16T00:00:00.000Z","type":3,"note":""},
                                                        {"release_date":"2010-12-01T00:00:00.000Z","type":4,"note":"Netflix"}]}]}}"#,
        );
        assert_eq!(movie.release_country(), Some(("United States".into(), Some("2010-07-16"))));
        assert_eq!(movie.platform().as_deref(), Some("Movie theaters, Netflix"));
        assert_eq!(movie.made_in().as_deref(), Some("United States, United Kingdom"));
        let festival = more(r#"{"releases":{"results":[{"iso_3166_1":"DE","release_dates":[{"release_date":"2020-01-01","type":1}]}]}}"#);
        assert_eq!(festival.platform().as_deref(), Some("Premiere only"));
        assert_eq!(more("{}").platform(), None);
    }

    #[test]
    fn shows_have_networks() {
        let show = more(
            r#"{"networks":[{"id":1,"name":"HBO"},{"id":2,"name":"HBO"},{"id":3,"name":"Sky Atlantic"}],"originCountry":["KR","ZZ"],
                "watchProviders":[{"iso_3166_1":"US","flatrate":[{"id":1,"name":"Max"}]},{"iso_3166_1":"DE"}]}"#,
        );
        assert_eq!(show.platform().as_deref(), Some("HBO, Sky Atlantic"));
        assert_eq!(show.release_country(), Some(("South Korea, ZZ".into(), None)));
        assert_eq!((show.streams_on("US").as_deref(), show.streams_on("DE"), show.streams_on("FR")), (Some("Max"), None, None));
    }

    #[test]
    fn people_come_once_and_odd_answers_do_no_harm() {
        let title = more(
            r#"{"credits":{"cast":[{"id":1,"name":"A","character":"Hero","profilePath":null},{"id":2,"name":"B","character":null}],
                "crew":[{"id":3,"name":"C","job":"Producer"},{"id":4,"name":"D","job":"Director"},{"id":1,"name":"A","job":"Director"},
                        {"id":5,"name":"E","job":"Catering"}]},
                "networks":null,"originCountry":"US","releases":[],"watchProviders":null,"relatedVideos":null}"#,
        );
        let people: Vec<_> = title.people().iter().map(|p| (p.name.as_str(), p.role())).collect();
        assert_eq!(people, [("A", "Hero"), ("B", ""), ("D", "Director"), ("C", "Producer")]);
        assert_eq!((title.platform(), title.release_country(), title.trailer()), (None, None, None));
    }

    #[test]
    fn trailers_come_before_teasers() {
        let videos = |list: &str| more(&format!(r#"{{"relatedVideos":[{list}]}}"#)).trailer();
        let teaser = r#"{"site":"YouTube","key":"aaaaaaaaaaa","type":"Teaser","url":"x"}"#;
        let trailer = r#"{"site":"YouTube","key":"bbb_bbb-bbb","type":"Trailer"}"#;
        let elsewhere = r#"{"site":"Vimeo","key":"1","type":"Trailer"}"#;
        let first = videos(&format!("{elsewhere},{teaser},{trailer}"));
        assert_eq!(first.as_deref(), Some("https://www.youtube.com/watch?v=bbb_bbb-bbb"));
        assert_eq!(videos(teaser).as_deref(), Some("https://www.youtube.com/watch?v=aaaaaaaaaaa"));
        assert_eq!(videos(elsewhere), None);
    }
}
