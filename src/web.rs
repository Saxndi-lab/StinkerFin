//! Facts from public websites: IMDb scores, Rotten Tomatoes scores and actor bios.
//!
//! These requests never carry anything about the user or their server. Like the
//! Jellyfin client, every call blocks and belongs on a worker thread.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::Deserialize;

use crate::api::{make_agent, percent_encode};
use crate::config::data_dir;

/// Every title's score in one file of about 8 MB, free for personal use. It needs no
/// account, and IMDb never learns which titles are looked up.
const IMDB_SCORES: &str = "https://datasets.imdbws.com/title.ratings.tsv.gz";
const IMDB_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
const RETRY_AFTER: Duration = Duration::from_secs(600);
const OMDB: &str = "https://www.omdbapi.com/";
const WIKIPEDIA: &str = "https://en.wikipedia.org/w/api.php";

fn get(url: &str, timeout: u64) -> Result<Vec<u8>, String> {
    let agent = make_agent(Duration::from_secs(timeout));
    let version = concat!("StinkerFin/", env!("CARGO_PKG_VERSION"));
    // The address may hold an API key, so it stays out of the message.
    let response = agent.get(url).header("User-Agent", version).call().map_err(|_| "unreachable".to_owned())?;
    let mut out = vec![];
    let mut body = response.into_body().into_reader().take(64 * 1024 * 1024);
    body.read_to_end(&mut out).map_err(|_| "unreachable".to_owned())?;
    Ok(out)
}

// ------------------------------------------------------------------- scores

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scores {
    /// Out of 10.
    pub imdb: Option<f64>,
    /// Percent of positive reviews.
    pub rotten_tomatoes: Option<u8>,
    /// Percent of viewers on Rotten Tomatoes who liked it.
    pub audience: Option<u8>,
    /// Its page at Rotten Tomatoes.
    pub tomatoes_url: Option<String>,
    /// Something the user has to fix.
    pub problem: Option<&'static str>,
}

/// Looks up a title by its IMDb number. OMDb is asked only if the user has a key for it.
pub fn scores(imdb_id: &str, omdb_key: &str) -> Scores {
    let mut found = Scores::default();
    if !is_imdb_title(imdb_id) {
        return found;
    }
    if !omdb_key.is_empty() {
        found = omdb(imdb_id, omdb_key);
    }
    if found.imdb.is_none() {
        found.imdb = imdb_file().and_then(|f| imdb_score(std::fs::File::open(f).ok()?, imdb_id));
    }
    found
}

/// Adds what is missing in the scores that were found elsewhere.
pub fn complete_scores(found: &mut Scores, imdb_id: &str, omdb_key: &str) {
    // Without a key there is no other source for Rotten Tomatoes.
    if found.imdb.is_some() && (found.rotten_tomatoes.is_some() || omdb_key.is_empty()) {
        return;
    }
    let more = scores(imdb_id, omdb_key);
    found.imdb = found.imdb.or(more.imdb);
    if found.rotten_tomatoes.is_none() {
        found.rotten_tomatoes = more.rotten_tomatoes;
        found.problem = more.problem;
    }
}

fn is_imdb_title(id: &str) -> bool {
    id.strip_prefix("tt").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The day of the answer, IMDb's score and that of Rotten Tomatoes.
type Answered = (u64, Option<f64>, Option<u8>);

/// What OMDb answered before. A free key is good for 1,000 questions a day, and a long list
/// of titles would use that up.
#[derive(Default)]
struct Omdb {
    known: Option<HashMap<String, Answered>>,
    /// The key that was turned down last, when, and why.
    refused: Option<(String, Instant, &'static str)>,
}

const OMDB_DAYS: u64 = 14;

fn omdb(imdb_id: &str, key: &str) -> Scores {
    static OMDB_STATE: LazyLock<Mutex<Omdb>> = LazyLock::new(Mutex::default);
    let state = || OMDB_STATE.lock().unwrap_or_else(|e| e.into_inner());
    let path = data_dir().join("omdb-scores.json");
    let today = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |t| t.as_secs() / 86400);
    {
        let mut state = state();
        let load = || std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let known = state.known.get_or_insert_with(load);
        if let Some((day, imdb, tomatoes)) = known.get(imdb_id)
            && day + OMDB_DAYS > today
        {
            return Scores { imdb: *imdb, rotten_tomatoes: *tomatoes, ..Default::default() };
        }
        if let Some((_, _, why)) = state.refused.as_ref().filter(|(k, at, _)| k == key && at.elapsed() < RETRY_AFTER) {
            return Scores { problem: Some(why), ..Default::default() };
        }
    }
    let url = format!("{OMDB}?apikey={}&i={imdb_id}", percent_encode(key));
    let request = make_agent(Duration::from_secs(15)).get(&url).header("User-Agent", concat!("StinkerFin/", env!("CARGO_PKG_VERSION")));
    // The answer says why, also when it is an error.
    let Ok(mut answer) = request.config().http_status_as_error(false).build().call() else { return Scores::default() };
    let status = answer.status().as_u16();
    let Ok(body) = answer.body_mut().read_to_vec() else { return Scores::default() };
    let mut state = state();
    match status {
        200 => {
            // A fault on their side isn't an answer to remember.
            let Some(found) = parse_omdb(&body) else { return Scores::default() };
            let known = state.known.get_or_insert_default();
            known.retain(|_, (day, ..)| *day + OMDB_DAYS > today);
            known.insert(imdb_id.to_owned(), (today, found.imdb, found.rotten_tomatoes));
            if let Ok(json) = serde_json::to_vec(known) {
                let _ = std::fs::write(&path, json);
            }
            found
        }
        401 => {
            let limit = String::from_utf8_lossy(&body).contains("limit");
            let why = if limit { "OMDb answers no more questions today." } else { "OMDb didn't accept the key in Settings." };
            state.refused = Some((key.to_owned(), Instant::now(), why));
            Scores { problem: Some(why), ..Default::default() }
        }
        _ => Scores::default(),
    }
}

/// `None` if this says nothing about the title.
fn parse_omdb(body: &[u8]) -> Option<Scores> {
    #[derive(Default, Deserialize)]
    #[serde(default, rename_all = "PascalCase")]
    struct Answer {
        #[serde(rename = "imdbRating")]
        imdb: String,
        ratings: Vec<Rating>,
        response: String,
        error: String,
    }
    #[derive(Default, Deserialize)]
    #[serde(default, rename_all = "PascalCase")]
    struct Rating {
        source: String,
        value: String,
    }
    let answer: Answer = serde_json::from_slice(body).ok()?;
    if answer.response != "True" && !["Incorrect IMDb ID", "not found"].iter().any(|e| answer.error.contains(e)) {
        return None;
    }
    let tomatoes = answer.ratings.iter().find(|r| r.source == "Rotten Tomatoes");
    Some(Scores {
        // "N/A" when there is no score.
        imdb: answer.imdb.parse().ok(),
        rotten_tomatoes: tomatoes.and_then(|r| r.value.trim_end_matches('%').parse().ok()),
        ..Default::default()
    })
}

/// The path of a recent copy of IMDb's score file, downloading it when needed.
fn imdb_file() -> Option<PathBuf> {
    // Held during the download, so pages opened meanwhile wait for the same file.
    static LAST_FAILURE: Mutex<Option<Instant>> = Mutex::new(None);
    let mut failed = LAST_FAILURE.lock().unwrap_or_else(|e| e.into_inner());

    let path = data_dir().join("imdb-scores.bin");
    let age = |p: &Path| SystemTime::now().duration_since(p.metadata().ok()?.modified().ok()?).ok();
    let fresh = age(&path).is_some_and(|a| a < IMDB_MAX_AGE);
    if !fresh && failed.is_none_or(|t| t.elapsed() > RETRY_AFTER) {
        let tmp = path.with_extension("tmp");
        let saved = get(IMDB_SCORES, 180).is_ok_and(|bytes| {
            let scores = pack_scores(&bytes);
            // Anything else would be an error page.
            !scores.is_empty() && std::fs::write(&tmp, scores).is_ok() && std::fs::rename(&tmp, &path).is_ok()
        });
        if saved {
            // What versions before 0.4.1 kept.
            let _ = std::fs::remove_file(path.with_extension("tsv.gz"));
        }
        *failed = (!saved).then(Instant::now);
    }
    // An old copy is better than none.
    path.is_file().then_some(path)
}

/// The number of a title and ten times its score.
const RECORD: usize = 5;

/// Turns IMDb's file into records in the order of their numbers. Going through the
/// original takes a fifth of a second for each title.
fn pack_scores(gz: &[u8]) -> Vec<u8> {
    let mut all: Vec<(u32, u8)> = vec![];
    let mut lines = BufReader::with_capacity(256 * 1024, flate2::read::GzDecoder::new(gz));
    let mut line = String::new();
    loop {
        match lines.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return vec![],
        }
        let mut parts = line.split('\t');
        let id = parts.next().and_then(imdb_number);
        let score = parts.next().and_then(|s| s.parse::<f64>().ok());
        if let (Some(id), Some(score)) = (id, score) {
            all.push((id, (score * 10.0).round() as u8));
        }
        line.clear();
    }
    all.sort_unstable();
    all.iter().flat_map(|(id, score)| id.to_be_bytes().into_iter().chain([*score])).collect()
}

fn imdb_number(id: &str) -> Option<u32> {
    id.strip_prefix("tt")?.parse().ok()
}

fn imdb_score(mut file: impl Read + Seek, id: &str) -> Option<f64> {
    let id = imdb_number(id)?;
    let (mut low, mut high) = (0, file.seek(SeekFrom::End(0)).ok()? / RECORD as u64);
    while low < high {
        let middle = (low + high) / 2;
        let mut record = [0; RECORD];
        file.seek(SeekFrom::Start(middle * RECORD as u64)).ok()?;
        file.read_exact(&mut record).ok()?;
        let [a, b, c, d, score] = record;
        match u32::from_be_bytes([a, b, c, d]).cmp(&id) {
            Ordering::Less => low = middle + 1,
            Ordering::Greater => high = middle,
            Ordering::Equal => return Some(score as f64 / 10.0),
        }
    }
    None
}

// --------------------------------------------------------------------- bios

#[derive(Clone, Debug, PartialEq)]
pub struct Bio {
    pub text: String,
    /// The article, which Wikipedia's licence asks to link.
    pub url: String,
}

/// The introduction of a film or television person's Wikipedia article.
pub fn wikipedia_bio(name: &str) -> Result<Option<Bio>, String> {
    // A bare name may belong to somebody more famous, or list several people.
    let name = name.replace('|', " ");
    let titles = percent_encode(&format!("{name}|{name} (actor)|{name} (actress)"));
    let url = format!(
        "{WIKIPEDIA}?action=query&format=json&formatversion=2&redirects=1&prop=extracts%7Cdescription%7Cinfo\
         &inprop=url&exintro=1&explaintext=1&exlimit=max&titles={titles}"
    );
    Ok(parse_wikipedia(&get(&url, 15)?))
}

fn parse_wikipedia(body: &[u8]) -> Option<Bio> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Answer {
        query: Query,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Query {
        pages: Vec<Article>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Article {
        description: String,
        extract: String,
        fullurl: String,
    }
    let answer: Answer = serde_json::from_slice(body).ok()?;
    let mut pages = answer.query.pages.into_iter();
    let page = pages.find(|p| works_in_film(&p.description) && !p.extract.trim().is_empty())?;
    Some(Bio { text: page.extract.trim().replace('\n', "\n\n"), url: page.fullurl })
}

/// Whether Wikipedia's one-line description, such as "American actor (born 1956)", fits.
/// This keeps out namesakes, for whom a wrong bio would be worse than none.
fn works_in_film(description: &str) -> bool {
    const JOBS: [&str; 16] = [
        "actor", "actress", "actors", "comedian", "filmmaker", "director", "screenwriter", "producer", "composer",
        "cinematographer", "entertainer", "presenter", "writer", "performer", "singer", "television",
    ];
    let text = description.to_lowercase();
    text.split(|c: char| !c.is_alphanumeric()).any(|word| JOBS.contains(&word))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn omdb_answers_are_read() {
        let body = br#"{"Title":"X","Ratings":[{"Source":"Internet Movie Database","Value":"8.1/10"},
            {"Source":"Rotten Tomatoes","Value":"93%"}],"imdbRating":"8.1","Response":"True"}"#;
        assert_eq!(parse_omdb(body), Some(Scores { imdb: Some(8.1), rotten_tomatoes: Some(93), ..Default::default() }));
        let missing = br#"{"Ratings":[],"imdbRating":"N/A","Response":"True"}"#;
        assert_eq!(parse_omdb(missing), Some(Scores::default()));
        assert_eq!(parse_omdb(br#"{"Response":"False","Error":"Incorrect IMDb ID."}"#), Some(Scores::default()));
        // Not kept, so that it is asked again.
        assert_eq!(parse_omdb(br#"{"Response":"False","Error":"Error getting data."}"#), None);
        assert_eq!(parse_omdb(b"<html>"), None);
    }

    #[test]
    fn imdb_scores_match_the_whole_number() {
        let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
        gz.write_all(b"tconst\taverageRating\tnumVotes\ntt00012\t5.7\t2174\ntt0001\t8.4\t99\n").unwrap();
        let file = pack_scores(&gz.finish().unwrap());
        let score = |id| imdb_score(std::io::Cursor::new(&file), id);
        assert_eq!((score("tt0001"), score("tt00012"), score("tt9")), (Some(8.4), Some(5.7), None));
        assert!(pack_scores(b"<html>").is_empty());
        assert!(is_imdb_title("tt0109830"));
        assert!(!is_imdb_title("tt1&x=2") && !is_imdb_title("nm0000158") && !is_imdb_title(""));
    }

    #[test]
    fn bios_skip_namesakes_and_missing_articles() {
        let body = br#"{"query":{"pages":[
            {"title":"Sam Doe","description":"Topics referred to by the same term","extract":"Sam Doe may refer to:"},
            {"title":"Sam Doe (actress)","missing":true},
            {"title":"Sam Doe (actor)","description":"British actor (born 1970)",
             "extract":"Sam Doe is a British actor.\nMore.","fullurl":"https://en.wikipedia.org/wiki/Sam_Doe_(actor)"}]}}"#;
        let bio = parse_wikipedia(body).unwrap();
        assert_eq!(bio.text, "Sam Doe is a British actor.\n\nMore.");
        assert!(bio.url.ends_with("Sam_Doe_(actor)"));
        assert!(!works_in_film("English footballer (born 1980)"));
        assert!(!works_in_film("Factory in Leeds"));
    }
}
