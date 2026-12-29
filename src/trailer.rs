//! Finds the trailer of a title.

use std::sync::Arc;

use crate::api::{Client, Item, percent_encode};
use crate::seerr::{Kind, Seerr};

pub enum Trailer {
    /// A file on the server, which the player can show.
    File(Box<Item>),
    /// The address of a page for the browser.
    Page(String),
}

/// Looks on the server first, then at Seerr. If neither knows one, it is a search at YouTube.
pub fn find(client: &Client, seerr: Option<&Arc<Seerr>>, item: &Item) -> Result<Trailer, String> {
    // Episodes and seasons have none of their own.
    let id = item.series_id.as_ref().filter(|_| item.kind != "Series").unwrap_or(&item.id);
    let title = client.item(id)?;
    if title.local_trailer_count.unwrap_or(0) > 0
        && let Some(mut file) = client.local_trailers(id)?.into_iter().next()
    {
        file.name = format!("{}  ·  Trailer", title.name);
        return Ok(Trailer::File(Box::new(file)));
    }
    if let Some(page) = title.remote_trailers.iter().flatten().find_map(|t| web_page(t.url.as_deref()?)) {
        return Ok(Trailer::Page(page));
    }
    let kind = if title.kind == "Series" { Kind::Tv } else { Kind::Movie };
    if let (Some(seerr), Some(number)) = (seerr, title.tmdb_id())
        && let Some(page) = seerr.details(kind, number).ok().and_then(|t| t.more.trailer())
    {
        return Ok(Trailer::Page(page));
    }
    Ok(Trailer::Page(search(&title.name, title.production_year.map(|y| y.to_string()).as_deref())))
}

/// For titles whose trailer isn't known.
pub fn search(name: &str, year: Option<&str>) -> String {
    let words = format!("{name} {} trailer", year.unwrap_or_default());
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("https://www.youtube.com/results?search_query={}", percent_encode(&words))
}

pub fn on_youtube(key: &str) -> Option<String> {
    let ok = !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    ok.then(|| format!("https://www.youtube.com/watch?v={key}"))
}

/// Windows would also open files and programs, so only websites get through.
fn web_page(address: &str) -> Option<String> {
    let address = address.trim();
    let rest = address.strip_prefix("https://").or_else(|| address.strip_prefix("http://"))?;
    let ok = !rest.is_empty() && address.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '"' | '<' | '>' | '\\' | '^' | '`'));
    // Jellyfin's plugins write some addresses without encryption.
    ok.then(|| format!("https://{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_websites_are_opened() {
        assert_eq!(web_page("http://www.youtube.com/watch?v=abc").as_deref(), Some("https://www.youtube.com/watch?v=abc"));
        for bad in ["file:///C:/x.exe", "C:\\x.exe", "https://", "https://x/\" --y", "javascript:alert(1)", ""] {
            assert_eq!(web_page(bad), None, "{bad}");
        }
        assert_eq!(on_youtube("a&b"), None);
        assert_eq!(search("Tom & Ann", Some("1999")), "https://www.youtube.com/results?search_query=Tom%20%26%20Ann%201999%20trailer");
        assert_eq!(search("X", None), "https://www.youtube.com/results?search_query=X%20trailer");
    }
}
