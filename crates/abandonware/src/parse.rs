//! Small HTML scanners for the server-rendered MyAbandonware pages.

use anyhow::{bail, Result};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Hit {
    pub title: String,
    pub slug: String,
    pub year: Option<u16>,
    pub platforms: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct File {
    pub label: String,
    pub platform: String,
    pub language: String,
    pub bytes: u64,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Game {
    pub title: String,
    pub year: Option<u16>,
    pub platforms: Vec<String>,
    pub description: String,
    pub cover_url: String,
    pub files: Vec<File>,
}

pub fn parse_browse_cards(html: &str) -> Vec<Hit> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(start) = html[i..].find("c-game-card__title") {
        let at = i + start;
        let href = attr_after(&html[at..], "href").unwrap_or_default();
        let title = inner_text_after(&html[at..], '>');
        let slug = href.strip_prefix("/game/").unwrap_or(&href).trim_matches('/').to_string();
        if slug.is_empty() || title.is_empty() {
            i = at + 1;
            continue;
        }
        let card_end = html[at..].find("</div>").map(|o| at + o).unwrap_or(html.len());
        let card = &html[at..card_end];
        let year = find_class_text(card, "c-game-card__year").and_then(|y| y.parse().ok());
        let platform = find_class_text(card, "c-game-card__platform");
        let platforms = platform.map(|p| vec![p]).unwrap_or_default();
        if !out.iter().any(|h: &Hit| h.slug == slug) {
            out.push(Hit { title, slug, year, platforms });
        }
        i = at + 1;
    }
    out
}

pub fn parse_game_page(html: &str) -> Result<Game> {
    let title = find_class_text(html, "game-intro__title").ok_or_else(|| anyhow::anyhow!("game title missing"))?;
    let year = find_class_text(html, "game-intro__subtitle-year").and_then(|y| y.parse().ok());
    let description = find_class_text(html, "game-intro__description").unwrap_or_default();
    let cover_url = cover_from_screenshots(html);
    let files = parse_downloads(html);
    if files.is_empty() {
        bail!("no download files on this page");
    }
    let platforms = files.iter().map(|f| f.platform.clone()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    Ok(Game { title, year, platforms, description, cover_url, files })
}

fn cover_from_screenshots(html: &str) -> String {
    let Some(pos) = html.find("game-screenshots") else { return String::new() };
    attr_after(&html[pos..], "src").unwrap_or_default()
}

pub fn parse_downloads(html: &str) -> Vec<File> {
    let mut out = Vec::new();
    let mut platform = String::from("Unknown");
    let mut i = 0;
    while i < html.len() {
        let title = html[i..].find("game-downloads__platforms-title").map(|r| i + r);
        let dos = html[i..].find("game-downloads__platform-download").map(|r| i + r);
        let acc = html[i..].find("c-accordion__download").map(|r| i + r);
        let next_link = dos.into_iter().chain(acc).min();
        let next = title.into_iter().chain(next_link).min();
        let Some(at) = next else { break };
        if title == Some(at) {
            let text = inner_text_after(&html[at..], '>');
            if !text.is_empty() {
                platform = text.trim_end_matches("version").trim().to_string();
            }
            i = at + 20;
            continue;
        }
        if html[at..].contains("mawa-") {
            i = at + 5;
            continue;
        }
        let href = attr_after(&html[at..], "href").unwrap_or_default();
        if href.is_empty() || !href.starts_with("/download/") {
            i = at + 5;
            continue;
        }
        let bytes = attr_after(&html[at..], "data-file-size").and_then(|s| s.parse().ok()).unwrap_or(0);
        let language = inner_text_after(&html[at..], '>').trim().to_string();
        let label = format!("{platform} — {language}");
        let path = href.to_string();
        if !out.iter().any(|f: &File| f.path == path) {
            out.push(File { label, platform: platform.clone(), language, bytes, path });
        }
        i = at + 20;
    }
    out
}

fn find_class_text(html: &str, class: &str) -> Option<String> {
    let pos = html.find(class)?;
    let text = inner_text_after(&html[pos..], '>');
    (!text.is_empty()).then_some(text)
}

fn attr_after(html: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = html.find(&needle)? + needle.len();
    let end = html[start..].find('"')? + start;
    Some(html[start..end].to_string())
}

fn inner_text_after(html: &str, after: char) -> String {
    let Some(pos) = html.find(after) else { return String::new() };
    let rest = &html[pos + 1..];
    let end = rest.find('<').unwrap_or(rest.len());
    rest[..end].trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn browse_cards_from_fixture() {
        let html = fs::read_to_string("tests/fixtures/browse_year.html").unwrap();
        let hits = parse_browse_cards(&html);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].slug, "duke-nukem-3d");
        assert_eq!(hits[0].year, Some(1996));
        assert_eq!(hits[0].platforms, ["DOS"]);
    }

    #[test]
    fn game_page_files_from_fixture() {
        let html = fs::read_to_string("tests/fixtures/game_page.html").unwrap();
        let game = parse_game_page(&html).unwrap();
        assert_eq!(game.title, "Duke Nukem 3D");
        assert_eq!(game.year, Some(1996));
        assert_eq!(game.files.len(), 3);
        assert_eq!(game.files[0].bytes, 1_048_576);
        assert_eq!(game.files[0].path, "/download/42-duke-nukem-3d");
        assert!(game.cover_url.contains("duke.jpg"));
    }
}
