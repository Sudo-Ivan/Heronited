//! HTTP client: catalog, login and download.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use ureq::http::StatusCode;

use crate::parse::{self, Game, Hit};
use crate::session::{LoginStep, Session};
use crate::throttle;
use crate::{BASE, USER_AGENT};

static SEARCH_KEY: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .user_agent(USER_AGENT)
            .max_redirects(10)
            .timeout_global(Some(std::time::Duration::from_secs(120)))
            .build()
            .into()
    })
}

fn collect_headers(resp: &ureq::http::Response<ureq::Body>) -> Vec<(String, String)> {
    resp.headers().iter().filter_map(|(k, v)| v.to_str().ok().map(|s| (k.as_str().to_string(), s.to_string()))).collect()
}

fn get(session: &mut Session, path: &str, referer: Option<&str>) -> Result<(String, Vec<(String, String)>)> {
    let url = if path.starts_with("http") { path.to_string() } else { format!("{BASE}{path}") };
    let mut req = agent().get(&url);
    let cookie = session.cookie_header();
    if !cookie.is_empty() {
        req = req.header("Cookie", &cookie);
    }
    if let Some(r) = referer {
        req = req.header("Referer", r);
    }
    let resp = req.call().with_context(|| format!("GET {url}"))?;
    let headers = collect_headers(&resp);
    session.absorb(&headers);
    let status = resp.status();
    let body = resp.into_body().with_config().limit(12 * 1024 * 1024).read_to_string()?;
    if status == StatusCode::NOT_FOUND {
        bail!("HTTP 404");
    }
    if !status.is_success() {
        bail!("HTTP {}", status.as_u16());
    }
    Ok((body, headers))
}

fn post_form(session: &mut Session, path: &str, fields: &[(&str, &str)], referer: &str) -> Result<(String, StatusCode)> {
    let url = format!("{BASE}{path}");
    let body = fields.iter().map(|(k, v)| format!("{}={}", urlencoding_pair(k), urlencoding_pair(v))).collect::<Vec<_>>().join("&");
    let resp = agent()
        .post(&url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Cookie", session.cookie_header())
        .header("Referer", referer)
        .send(body)
        .with_context(|| format!("POST {url}"))?;
    let status = resp.status();
    let headers = collect_headers(&resp);
    session.absorb(&headers);
    let text = resp.into_body().with_config().limit(4 * 1024 * 1024).read_to_string()?;
    Ok((text, status))
}

fn urlencoding_pair(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn csrf_token(html: &str) -> Option<String> {
    if let Some(content) = html.split("csrf-token").nth(1).and_then(|s| s.split("content=\"").nth(1)).and_then(|s| s.split('"').next()) {
        return Some(content.to_string());
    }
    html.split("name=\"_token\"").nth(1).and_then(|s| s.split("value=\"").nth(1)).and_then(|s| s.split('"').next()).map(str::to_string)
}

fn honeypot_fields(html: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(rel) = html[i..].find("name=\"") {
        let at = i + rel + 6;
        let end = html[at..].find('"').unwrap_or(0) + at;
        let name = &html[at..end];
        if name.starts_with("my_name_") || name == "valid_from" {
            out.push((name.to_string(), String::new()));
        }
        i = end;
    }
    out
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let at = tag.find(&needle)? + needle.len();
    let end = tag[at..].find('"')? + at;
    Some(tag[at..end].to_string())
}

fn hidden_input_value(html: &str, id: &str) -> Option<String> {
    let id_at = html.find(&format!("id=\"{id}\""))?;
    let start = html[..id_at].rfind("<input")?;
    let end = html[id_at..].find('>')? + id_at;
    attr_value(&html[start..end], "value").filter(|value| !value.is_empty())
}

fn typesense_key() -> Result<Option<String>> {
    let slot = SEARCH_KEY.get_or_init(|| Mutex::new(None));
    let mut guard = slot.lock().unwrap();
    if guard.is_some() {
        return Ok(guard.clone());
    }
    let (html, _) = {
        let mut session = Session::anonymous();
        get(&mut session, "/", None)?
    };
    let key = hidden_input_value(&html, "tsQsKey");
    *guard = key.clone();
    Ok(key)
}

fn clear_typesense_key() {
    if let Some(slot) = SEARCH_KEY.get() {
        *slot.lock().unwrap() = None;
    }
}

pub fn search(query: &str) -> Result<Vec<Hit>> {
    let q = query.trim();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    if let Ok(Some(key)) = typesense_key() {
        match search_typesense(q, &key) {
            Ok(hits) if !hits.is_empty() => return Ok(hits),
            Ok(_) => {}
            Err(first_error) => {
                clear_typesense_key();
                if let Ok(Some(fresh)) = typesense_key() {
                    if fresh != key {
                        if let Ok(hits) = search_typesense(q, &fresh) {
                            if !hits.is_empty() {
                                return Ok(hits);
                            }
                        }
                    }
                }
                log::debug!("MyAbandonware quick search failed: {first_error:#}");
            }
        }
    }
    search_browse_name(q)
}

fn search_typesense(query: &str, key: &str) -> Result<Vec<Hit>> {
    let body = serde_json::json!({
        "searches": [{
            "collection": "games",
            "q": query,
            "query_by": "name,alt_names",
            "per_page": 40
        }]
    });
    let resp = agent()
        .post("https://ts.myabandonware.com/multi_search")
        .header("X-TYPESENSE-API-KEY", key)
        .header("Content-Type", "application/json")
        .send(body.to_string())?;
    if resp.status() == StatusCode::UNAUTHORIZED || resp.status() == StatusCode::FORBIDDEN {
        bail!("search key rejected");
    }
    let text = resp.into_body().with_config().limit(2 * 1024 * 1024).read_to_string()?;
    parse_typesense(&text)
}

fn parse_typesense(text: &str) -> Result<Vec<Hit>> {
    let v: serde_json::Value = serde_json::from_str(text)?;
    let hits = v.pointer("/results/0/hits").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
    let mut out = Vec::new();
    for h in hits {
        let doc = h.get("document").unwrap_or(&h);
        let title = doc.get("name").or_else(|| doc.get("title")).and_then(serde_json::Value::as_str).unwrap_or("").to_string();
        let slug = doc
            .get("short_url")
            .or_else(|| doc.get("slug"))
            .or_else(|| doc.get("url"))
            .and_then(serde_json::Value::as_str)
            .unwrap_or("")
            .trim_start_matches("/game/")
            .to_string();
        if title.is_empty() || slug.is_empty() {
            continue;
        }
        let year = doc.get("year").and_then(serde_json::Value::as_u64).map(|y| y as u16);
        let platforms = doc
            .get("platform")
            .or_else(|| doc.get("platforms"))
            .and_then(|p| {
                if let Some(s) = p.as_str() {
                    Some(vec![s.to_string()])
                } else {
                    p.as_array().map(|a| a.iter().filter_map(serde_json::Value::as_str).map(str::to_string).collect())
                }
            })
            .unwrap_or_default();
        out.push(Hit { title, slug, year, platforms });
    }
    Ok(out)
}

fn search_browse_name(query: &str) -> Result<Vec<Hit>> {
    let letter = query.chars().next().unwrap_or('a').to_ascii_lowercase();
    let path = format!("/browse/name/{letter}/");
    let mut session = Session::anonymous();
    let (html, _) = get(&mut session, &path, None)?;
    let q = query.to_ascii_lowercase();
    Ok(parse::parse_browse_cards(&html)
        .into_iter()
        .filter(|h| h.title.to_ascii_lowercase().contains(&q) || h.slug.to_ascii_lowercase().contains(&q))
        .collect())
}

pub fn browse_year(year: u16) -> Result<Vec<Hit>> {
    let mut session = Session::anonymous();
    let (html, _) = get(&mut session, &format!("/browse/year/{year}/"), None)?;
    Ok(parse::parse_browse_cards(&html))
}

pub fn game(slug: &str) -> Result<Game> {
    let mut session = Session::anonymous();
    let (html, _) = get(&mut session, &format!("/game/{slug}"), None)?;
    parse::parse_game_page(&html)
}

pub fn login_email(session: &mut Session, email: &str) -> Result<LoginStep> {
    let (login_html, _) = get(session, "/login", None)?;
    let token = csrf_token(&login_html).context("login page had no token")?;
    let mut fields: Vec<(&str, &str)> = vec![("_token", &token), ("email", email.trim())];
    let mut owned = Vec::new();
    for (k, v) in honeypot_fields(&login_html) {
        owned.push((k, v));
    }
    for (k, v) in &owned {
        fields.push((k.as_str(), v.as_str()));
    }
    let referer = format!("{BASE}/login");
    let (next_html, _) = post_form(session, "/login/email", &fields, &referer)?;
    session.email = Some(email.trim().to_string());
    let step = if next_html.contains("6-digit") || next_html.contains("6 digit") { LoginStep::Code } else { LoginStep::Password };
    Ok(step)
}

pub fn login_password(session: &mut Session, password: &str) -> Result<()> {
    finish_login(session, "/login/password", "password", password)
}

pub fn login_code(session: &mut Session, code: &str) -> Result<()> {
    finish_login(session, "/login/code", "code", code.trim())
}

fn finish_login(session: &mut Session, path: &str, field: &str, value: &str) -> Result<()> {
    let (html, _) = get(session, "/login", Some(&format!("{BASE}/login")))?;
    let token = csrf_token(&html).context("login step had no token")?;
    let email = session.email.clone().unwrap_or_default();
    let mut owned = honeypot_fields(&html);
    owned.push((field.to_string(), value.to_string()));
    let mut fields: Vec<(&str, &str)> = vec![("_token", &token), ("email", &email)];
    for (k, v) in &owned {
        fields.push((k.as_str(), v.as_str()));
    }
    let referer = format!("{BASE}/login");
    let (next, status) = post_form(session, path, &fields, &referer)?;
    if !status.is_success() || still_on_login(&next) {
        bail!("sign in did not complete");
    }
    session.logged_in = true;
    Ok(())
}

fn still_on_login(html: &str) -> bool {
    html.contains("action=\"/login/") || html.contains("action='/login/")
}

pub struct DownloadProgress {
    pub bytes: u64,
    pub total: Option<u64>,
}

/// Fetches the game page, then the file path (both with the same jar).
pub fn download(
    session: &mut Session,
    game_page_url: &str,
    file_path: &str,
    dest: &Path,
    cap_bytes_per_sec: u64,
    progress: &dyn Fn(DownloadProgress),
) -> Result<()> {
    let referer = if game_page_url.starts_with("http") { game_page_url.to_string() } else { format!("{BASE}{game_page_url}") };
    let page_path = game_page_url.trim_start_matches(BASE);
    get(session, page_path, None).context("opening the game page before the download")?;

    let file_url = if file_path.starts_with("http") { file_path.to_string() } else { format!("{BASE}{file_path}") };
    let mut req = agent().get(&file_url);
    if !session.cookie_header().is_empty() {
        req = req.header("Cookie", session.cookie_header());
    }
    req = req.header("Referer", &referer);
    let resp = req.call().with_context(|| format!("GET {file_url}"))?;
    session.absorb(&collect_headers(&resp));

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).filter(|n| *n > 0);
    let name = content_filename(&resp).unwrap_or_else(|| {
        Path::new(file_path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "download.bin".into())
    });
    let target = if dest.is_dir() { dest.join(name) } else { dest.to_path_buf() };
    let part = target.with_extension("part");
    let mut file = std::fs::File::create(&part)?;
    let mut raw = resp.into_body();
    let mut body = raw.with_config().limit(u64::MAX).reader();
    let mut buf = vec![0u8; 256 * 1024];
    let started = Instant::now();
    let mut sent = 0u64;
    loop {
        let n = body.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        sent += n as u64;
        throttle::pace(cap_bytes_per_sec, sent, started);
        progress(DownloadProgress { bytes: sent, total });
    }
    file.flush()?;
    std::fs::rename(&part, &target)?;
    Ok(())
}

fn content_filename(resp: &ureq::http::Response<ureq::Body>) -> Option<String> {
    let v = resp.headers().get("content-disposition")?.to_str().ok()?.to_string();
    let name = v
        .split("filename*=")
        .nth(1)
        .and_then(|s| s.split("''").nth(1))
        .or_else(|| v.split("filename=").nth(1).map(|s| s.trim_matches('"').trim_matches('\'')))?;
    let file = Path::new(name).file_name()?.to_string_lossy().to_string();
    (!file.is_empty()).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn download_hits_the_game_page_before_the_file() {
        let order = Arc::new(AtomicUsize::new(0));
        let hits = Arc::new(std::sync::Mutex::new(Vec::new()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let order_c = order.clone();
        let hits_c = hits.clone();
        thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("/");
                hits_c.lock().unwrap().push(path.to_string());
                let n = order_c.fetch_add(1, Ordering::SeqCst);
                let body: &[u8] = if n == 0 { b"<html><h1 class=\"game-intro__title\">T</h1></html>" } else { b"data" };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Disposition: attachment; filename=\"f.bin\"\r\n\r\n",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
            }
        });

        let base = format!("http://{addr}");
        let mut session = Session::anonymous();
        let game_page = format!("{base}/game/test");
        let file_path = format!("{base}/download/1-test");
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f.bin");

        download(&mut session, &game_page, &file_path, &dest, 0, &|_| {}).unwrap();

        let seen = hits.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].contains("/game/test"));
        assert!(seen[1].contains("/download/"));
        assert_eq!(std::fs::read(&dest).unwrap(), b"data");
    }

    #[test]
    fn the_search_key_is_read_whatever_order_the_input_attributes_have() {
        let html = r#"<input type="hidden" value="scoped-key" id="tsQsKey"/><input id="other" value="other"/>"#;
        assert_eq!(hidden_input_value(html, "tsQsKey").as_deref(), Some("scoped-key"));
        let html = r#"<input id="tsQsKey" type="hidden" value="scoped-key"/>"#;
        assert_eq!(hidden_input_value(html, "tsQsKey").as_deref(), Some("scoped-key"));
    }

    #[test]
    fn typesense_hits_use_the_current_document_shape() {
        let json = r#"{"results":[{"hits":[{"document":{"name":"Doom","short_url":"doom-1nd","year":1993,"platforms":["DOS","3DO"]}}]}]}"#;
        let hits = parse_typesense(json).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Doom");
        assert_eq!(hits[0].slug, "doom-1nd");
        assert_eq!(hits[0].year, Some(1993));
        assert_eq!(hits[0].platforms, vec!["DOS", "3DO"]);
    }
}
