//! Blocking HTTP with the workspace's ureq setup.

use std::fmt;
use std::sync::OnceLock;
use std::time::Duration;

use serde::de::DeserializeOwned;

const JSON_TIMEOUT: Duration = Duration::from_secs(40);
const JSON_LIMIT: u64 = 64 * 1024 * 1024;

pub fn agent() -> ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT
        .get_or_init(|| {
            ureq::Agent::config_builder()
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_recv_response(Some(Duration::from_secs(30)))
                .max_redirects(10)
                .user_agent(concat!("Heronited/", env!("CARGO_PKG_VERSION"), " (https://github.com/Sudo-Ivan/Heronited)"))
                .build()
                .into()
        })
        .clone()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HttpError(String);

impl HttpError {
    pub(crate) fn status(url: &str, status: u16) -> Self {
        Self(format!("{} answered with HTTP {status}", host_of(url)))
    }
    pub(crate) fn network(url: &str, error: impl fmt::Display) -> Self {
        Self(format!("could not reach {}: {error}", host_of(url)))
    }
    pub(crate) fn unexpected(url: &str, error: impl fmt::Display) -> Self {
        Self(format!("{} sent an answer Heronited does not understand: {error}", host_of(url)))
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<HttpError> for String {
    fn from(e: HttpError) -> String {
        e.0
    }
}

pub fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.split(['/', '?', '#']).next().unwrap_or("").rsplit('@').next().unwrap_or("").to_string()
}

pub(crate) fn check(url: &str, resp: ureq::http::Response<ureq::Body>) -> Result<ureq::http::Response<ureq::Body>, HttpError> {
    let status = resp.status().as_u16();
    if status >= 400 {
        return Err(HttpError::status(url, status));
    }
    Ok(resp)
}

pub(crate) fn get_stream(url: &str) -> Result<ureq::http::Response<ureq::Body>, HttpError> {
    let resp = agent().get(url).config().http_status_as_error(false).build().call().map_err(|e| HttpError::network(url, e))?;
    check(url, resp)
}

pub(crate) fn get_json<T: DeserializeOwned>(url: &str) -> Result<T, HttpError> {
    let resp = agent()
        .get(url)
        .header("Accept", "application/json")
        .config()
        .http_status_as_error(false)
        .timeout_global(Some(JSON_TIMEOUT))
        .build()
        .call()
        .map_err(|e| HttpError::network(url, e))?;
    let mut resp = check(url, resp)?;
    let body = resp.body_mut().with_config().limit(JSON_LIMIT).read_to_string().map_err(|e| HttpError::network(url, e))?;
    serde_json::from_str(&body).map_err(|e| HttpError::unexpected(url, e))
}

pub(crate) fn get_text(url: &str, limit: u64) -> Result<String, HttpError> {
    let mut resp = get_stream(url)?;
    resp.body_mut().with_config().limit(limit).read_to_string().map_err(|e| HttpError::network(url, e))
}
