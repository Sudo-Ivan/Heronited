//! Nexus Mods' single sign-on: a websocket handshake that ends in the user's
//! personal API key after they approve Heronited on the site.

use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use heronite_i18n::tr;
use serde_json::Value;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Error, Message, WebSocket};

/// The application slug Nexus Mods shows the sign-in approval for. Nexus
/// Mods must approve this slug before sign-in works with it.
pub const SSO_APPLICATION: &str = "heronited";

const SSO_WS: &str = "wss://sso.nexusmods.com";
const TIMEOUT: Duration = Duration::from_secs(5 * 60);
const READ_POLL: Duration = Duration::from_millis(500);
const PING_EVERY: Duration = Duration::from_secs(30);

/// The page the user approves the application on.
fn browser_url(id: &str, application: &str) -> String {
    format!("https://www.nexusmods.com/sso?id={id}&application={application}")
}

/// The registration message. `token` is the connection token Nexus gave an
/// earlier connection, which a reconnect carries back.
fn auth_message(id: &str, token: Option<&str>) -> String {
    serde_json::json!({"id": id, "token": token, "protocol": 2}).to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Reply {
    ConnectionToken(String),
    ApiKey(String),
    Failed(String),
    Other,
}

/// One text message of the SSO websocket.
fn parse_reply(text: &str) -> Reply {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return Reply::Other };
    let data = v.get("data");
    if v.get("success").and_then(Value::as_bool) == Some(true) {
        if let Some(token) = data.and_then(|d| d.get("connection_token")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return Reply::ConnectionToken(token.to_string());
        }
        if let Some(key) = data.and_then(|d| d.get("api_key")).and_then(Value::as_str).filter(|s| !s.is_empty()) {
            return Reply::ApiKey(key.to_string());
        }
    }
    if v.get("success").and_then(Value::as_bool) == Some(false) {
        let error = data
            .and_then(|d| d.get("error"))
            .or_else(|| data.and_then(|d| d.get("message")))
            .or_else(|| v.get("error"))
            .or_else(|| v.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("Nexus Mods refused the sign-in");
        return Reply::Failed(error.to_string());
    }
    Reply::Other
}

fn read_timed_out(e: &Error) -> bool {
    matches!(e, Error::Io(io) if matches!(io.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut))
}

fn set_read_timeout(socket: &mut WebSocket<MaybeTlsStream<TcpStream>>, timeout: Option<Duration>) {
    match socket.get_mut() {
        MaybeTlsStream::Plain(s) => {
            let _ = s.set_read_timeout(timeout);
        }
        MaybeTlsStream::Rustls(s) => {
            let _ = s.get_mut().set_read_timeout(timeout);
        }
        _ => {}
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn connect(id: &str, token: Option<&str>) -> Result<Socket, String> {
    let (mut socket, _) =
        tungstenite::connect(SSO_WS).map_err(|e| tr!("Could not reach Nexus Mods sign-in: {error}", error = e).to_string())?;
    set_read_timeout(&mut socket, Some(READ_POLL));
    socket
        .send(Message::Text(auth_message(id, token).into()))
        .map_err(|e| tr!("Could not reach Nexus Mods sign-in: {error}", error = e).to_string())?;
    Ok(socket)
}

/// Runs the SSO handshake. `open_url` receives the approval page once the
/// websocket is ready. The answer is the API key, `Ok(None)` when `cancel`
/// was set. Blocking, with pings and a five-minute ceiling; a dropped socket
/// reconnects with the connection token Nexus first returned.
pub fn sign_in(cancel: &AtomicBool, open_url: impl FnOnce(String)) -> Result<Option<String>, String> {
    let id = uuid::Uuid::new_v4().to_string();
    let mut connection_token: Option<String> = None;
    let mut open_url = Some(open_url);
    let mut browser_open = false;
    let deadline = Instant::now() + TIMEOUT;
    let mut first = true;

    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let mut socket = match connect(&id, connection_token.as_deref()) {
            Ok(socket) => socket,
            Err(e) if first => return Err(e),
            Err(_) => {
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        };
        first = false;
        let mut pinged = Instant::now();
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = socket.close(None);
                return Ok(None);
            }
            if Instant::now() >= deadline {
                let _ = socket.close(None);
                return Err(tr!("Nexus Mods sign-in did not finish in time").to_string());
            }
            if pinged.elapsed() >= PING_EVERY {
                if socket.send(Message::Ping(Vec::new().into())).is_err() {
                    break;
                }
                pinged = Instant::now();
            }
            let msg = match socket.read() {
                Ok(msg) => msg,
                Err(e) if read_timed_out(&e) => continue,
                Err(_) => break,
            };
            match msg {
                Message::Text(text) => match parse_reply(&text) {
                    Reply::ConnectionToken(token) => {
                        connection_token = Some(token);
                        if !browser_open {
                            browser_open = true;
                            if let Some(open) = open_url.take() {
                                open(browser_url(&id, SSO_APPLICATION));
                            }
                        }
                    }
                    Reply::ApiKey(key) => {
                        let _ = socket.close(None);
                        return Ok(Some(key));
                    }
                    Reply::Failed(error) => {
                        let _ = socket.close(None);
                        return Err(tr!("Nexus Mods sign-in failed: {error}", error).to_string());
                    }
                    Reply::Other => {}
                },
                Message::Close(_) => break,
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(tr!("Nexus Mods sign-in did not finish in time").to_string())
}

#[cfg(test)]
mod tests {
    use super::{auth_message, browser_url, parse_reply, Reply};

    #[test]
    fn the_registration_message_is_json_with_protocol_two() {
        let v: serde_json::Value = serde_json::from_str(&auth_message("abc", None)).unwrap();
        assert_eq!(v, serde_json::json!({"id":"abc","token":null,"protocol":2}));
        let v: serde_json::Value = serde_json::from_str(&auth_message("abc", Some("tok"))).unwrap();
        assert_eq!(v, serde_json::json!({"id":"abc","token":"tok","protocol":2}));
    }

    #[test]
    fn the_browser_url_carries_id_and_application() {
        assert_eq!(browser_url("abc", "heronited"), "https://www.nexusmods.com/sso?id=abc&application=heronited");
    }

    #[test]
    fn connection_tokens_and_api_keys_are_read() {
        assert_eq!(parse_reply(r#"{"success":true,"data":{"connection_token":"tok"}}"#), Reply::ConnectionToken("tok".into()));
        assert_eq!(parse_reply(r#"{"success":true,"data":{"api_key":"key"}}"#), Reply::ApiKey("key".into()));
        assert_eq!(parse_reply(r#"{"success":true,"data":{}}"#), Reply::Other);
        assert_eq!(parse_reply("not json"), Reply::Other);
    }

    #[test]
    fn failures_keep_their_message() {
        assert_eq!(parse_reply(r#"{"success":false,"data":{"error":"no"}}"#), Reply::Failed("no".into()));
        assert_eq!(parse_reply(r#"{"success":false,"message":"wait"}"#), Reply::Failed("wait".into()));
    }
}
