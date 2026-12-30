//! The quality and the scores of titles in a list, looked up for those on the screen.

use std::collections::HashMap;

use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{Color32, Ui, Vec2};

use super::Cx;
use super::detail::video_quality;
use super::requests::title_scores;
use super::theme::{self, Weight, font};
use super::widgets::{IMDB_YELLOW, tomato_color};
use crate::api::Item;
use crate::seerr::{Kind, Title};
use crate::tasks::Load;
use crate::web::{self, Scores};

/// How many are looked up at the same time, so that pictures don't have to wait.
const AT_ONCE: usize = 3;
const MANY: usize = 3000;

#[derive(Default)]
struct Entry {
    /// What the server or Seerr knows.
    about: Load<About>,
    scores: Load<Scores>,
    /// The frame that it was last on the screen.
    seen: u64,
}

#[derive(Default)]
struct About {
    quality: Option<String>,
    imdb_id: String,
    tomatoes: Option<u8>,
    title: Option<Title>,
}

#[derive(Default)]
pub struct Facts {
    all: HashMap<String, Entry>,
    /// The key for OMDb that they were looked up with.
    key: String,
    /// The frame that `running` is for.
    frame: u64,
    /// How many lookups are under way.
    running: usize,
}

impl Facts {
    /// Returns how it stands with this title, and whether another lookup may start now.
    fn seen(&mut self, ui: &Ui, id: &str, key: &str) -> (&mut Entry, bool) {
        if self.key != key || self.all.len() > MANY {
            *self = Self { key: key.to_owned(), ..Default::default() };
        }
        let frame = ui.ctx().cumulative_frame_nr();
        // There can be thousands, so not again for each card.
        if self.frame != frame {
            self.frame = frame;
            // Whatever left the screen before its turn, or failed, gets another try when it is back.
            self.all.retain(|_, e| {
                let done = e.scores.value.is_some() || e.about.value.is_some() && !e.scores.is_loading() && e.scores.error.is_none();
                done || e.seen + 10 > frame
            });
            self.running = self.all.values().filter(|e| e.about.is_loading() || e.scores.is_loading()).count();
        }
        // Not for everything that flies by.
        let still = ui.input(|i| i.smooth_scroll_delta() == Vec2::ZERO && !i.pointer.any_down());
        let entry = self.all.entry(id.to_owned()).or_default();
        entry.seen = frame;
        entry.about.poll();
        entry.scores.poll();
        if entry.scores.is_idle()
            && let Some(about) = entry.about.value.as_ref().filter(|a| a.title.is_none() && a.imdb_id.is_empty())
        {
            // Without a number at IMDb, there is nothing more to ask.
            entry.scores.value = Some(Scores { rotten_tomatoes: about.tomatoes, ..Default::default() });
        }
        let missing = entry.about.is_idle() || entry.about.value.is_some() && entry.scores.is_idle();
        let go = still && self.running < AT_ONCE;
        if missing && !go {
            ui.ctx().request_repaint_after_secs(0.1);
        }
        self.running += usize::from(missing && go);
        (entry, go)
    }
}

/// What a line of facts gets in the middle: the quality, and the scores with their colors.
#[derive(Default)]
pub struct Extra {
    pub quality: Option<String>,
    scores: Scores,
}

pub fn of_item(ui: &Ui, cx: &mut Cx, item: &Item) -> Extra {
    let from_file = item.media_sources.first().and_then(|s| video_quality(&s.media_streams));
    let tomatoes = item.critic_rating.map(|r| r.round() as u8);
    let known = matches!(item.kind.as_str(), "Movie" | "Series" | "Episode" | "Video" | "MusicVideo");
    if !known || !cx.offline.is_online() {
        return Extra { quality: from_file, scores: Scores { rotten_tomatoes: tomatoes, ..Default::default() } };
    }
    let (entry, go) = cx.facts.seen(ui, &item.id, &cx.settings.omdb_key);
    if go && entry.about.is_idle() {
        let (c, id, is_show) = (cx.client.clone(), item.id.clone(), item.kind == "Series");
        entry.about.look_up(ui.ctx(), move || {
            let facts = c.file_facts(&id)?;
            // A show has no file of its own, so this goes by the newest episode.
            let streams = if is_show { c.newest_episode_streams(&id).unwrap_or_default() } else { facts.media_streams };
            Ok(About {
                quality: video_quality(&streams),
                imdb_id: facts.provider_ids.get("Imdb").cloned().flatten().unwrap_or_default(),
                tomatoes: facts.critic_rating.map(|r| r.round() as u8),
                title: None,
            })
        });
    } else if go
        && entry.scores.is_idle()
        && let Some(about) = &entry.about.value
    {
        let (id, key) = (about.imdb_id.clone(), cx.settings.omdb_key.clone());
        let mut found = Scores { rotten_tomatoes: about.tomatoes, ..Default::default() };
        entry.scores.look_up(ui.ctx(), move || {
            web::complete_scores(&mut found, &id, &key);
            Ok(found)
        });
    }
    let about = entry.about.value.as_ref();
    let mut scores = entry.scores.value.clone().unwrap_or_default();
    scores.rotten_tomatoes = scores.rotten_tomatoes.or(about.and_then(|a| a.tomatoes)).or(tomatoes);
    Extra { quality: from_file.or_else(|| about?.quality.clone()), scores }
}

/// For a title from Seerr, also with its details, which have the length and the genres.
pub fn of_title(ui: &Ui, cx: &mut Cx, title: &Title) -> (Option<Title>, Extra) {
    let Some(seerr) = &cx.seerr.value else { return Default::default() };
    let id = format!("{}{}", if title.media_type == Kind::Tv { "tv" } else { "movie" }, title.id);
    let (entry, go) = cx.facts.seen(ui, &id, &cx.settings.omdb_key);
    if go && entry.about.is_idle() {
        let (s, kind, id) = (seerr.clone(), title.media_type, title.id);
        entry.about.look_up(ui.ctx(), move || Ok(About { title: Some(s.details(kind, id)?), ..Default::default() }));
    } else if go
        && entry.scores.is_idle()
        && let Some(full) = entry.about.value.as_ref().and_then(|a| a.title.clone())
    {
        let (s, key) = (seerr.clone(), cx.settings.omdb_key.clone());
        entry.scores.look_up(ui.ctx(), move || Ok(title_scores(&s, &full, &key)));
    }
    let full = entry.about.value.as_ref().and_then(|a| a.title.clone());
    (full, Extra { quality: None, scores: entry.scores.value.clone().unwrap_or_default() })
}

/// One line with everything, where the names of the sites have their colors. When it gets
/// tight, genres go first, then the server's own score and the length.
pub fn line(ui: &Ui, before: &[String], extra: &Extra, after: &[String], width: f32) -> LayoutJob {
    let (mut before, mut after) = (before.to_vec(), after.to_vec());
    let less_important = |f: &String| f.starts_with('★') || f.ends_with(" min");
    loop {
        let mut job = whole_line(&before, extra, &after, width);
        if ui.painter().layout_job(job.clone()).size().x <= width {
            return job;
        }
        if after.pop().is_none() {
            match before.iter().rposition(less_important) {
                Some(n) => drop(before.remove(n)),
                None => {
                    job.wrap = TextWrapping { max_width: width, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
                    return job;
                }
            }
        }
    }
}

fn whole_line(before: &[String], extra: &Extra, after: &[String], width: f32) -> LayoutJob {
    let format = |color: Color32| TextFormat::simple(font(13.0, Weight::Medium), color);
    let mut job = LayoutJob::default();
    let next = |job: &mut LayoutJob| {
        if !job.text.is_empty() {
            job.append("  ·  ", 0.0, format(theme::MUTED));
        }
    };
    for fact in before.iter().filter(|f| !f.is_empty()) {
        next(&mut job);
        job.append(fact, 0.0, format(theme::MUTED));
    }
    let tomatoes = if width > 560.0 { "Rotten Tomatoes" } else { "RT" };
    let imdb = extra.scores.imdb.map(|s| ("IMDb", format!(" {s:.1}"), IMDB_YELLOW));
    let critics = extra.scores.rotten_tomatoes.map(|s| (tomatoes, format!(" {s}%"), tomato_color(s)));
    for (site, score, color) in imdb.into_iter().chain(critics) {
        next(&mut job);
        job.append(site, 0.0, format(color));
        job.append(&score, 0.0, format(theme::TEXT));
    }
    for fact in after.iter().filter(|f| !f.is_empty()) {
        next(&mut job);
        job.append(fact, 0.0, format(theme::MUTED));
    }
    job.wrap = TextWrapping::no_max_width();
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_are_in_the_middle() {
        let extra = Extra { quality: None, scores: Scores { imdb: Some(7.0), rotten_tomatoes: Some(92), ..Default::default() } };
        let text = |width| whole_line(&["2026".into(), String::new()], &extra, &["Horror".into()], width).text;
        assert_eq!(text(900.0), "2026  ·  IMDb 7.0  ·  Rotten Tomatoes 92%  ·  Horror");
        assert_eq!(text(300.0), "2026  ·  IMDb 7.0  ·  RT 92%  ·  Horror");
    }
}
