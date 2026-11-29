//! `servers.dat` and the Minecraft Server List Ping protocol.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::nbt::{self, Value};
use crate::{Instance, Root};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Server {
    pub name: String,
    pub ip: String,
    pub icon: Option<String>,
    pub accept_textures: bool,
    pub hidden: bool,
    /// Tags Heronited does not know yet, preserved byte-for-byte semantically.
    pub extra: Vec<(String, Value)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerStatus {
    pub online: bool,
    pub version_name: String,
    pub protocol: i64,
    pub players_online: i64,
    pub players_max: i64,
    /// Names in the sample the server sends, when it sends one.
    pub players_sample: Vec<String>,
    pub description: String,
    pub favicon: Option<String>,
    pub latency_ms: u64,
    pub error: String,
}

pub fn file(root: &Root, instance: &Instance) -> std::path::PathBuf {
    instance.game_dir(root).join("servers.dat")
}

pub fn list(root: &Root, instance: &Instance) -> Result<Vec<Server>, String> {
    read_file(&file(root, instance))
}

pub fn read_file(path: &Path) -> Result<Vec<Server>, String> {
    if !path.is_file() {
        return Ok(Vec::new());
    }
    let bytes = fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    parse(&bytes)
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Server>, String> {
    let root = nbt::read(bytes)?;
    let Some(Value::List { items, .. }) = root.get("servers") else { return Ok(Vec::new()) };
    Ok(items.iter().map(server_of).collect())
}

fn server_of(value: &Value) -> Server {
    let mut server = Server::default();
    for (key, value) in value.compound().unwrap_or_default() {
        match (key.as_str(), value) {
            ("name", Value::String(v)) => server.name = v.clone(),
            ("ip", Value::String(v)) => server.ip = v.clone(),
            ("icon", Value::String(v)) => server.icon = Some(v.clone()),
            ("acceptTextures", Value::Byte(v)) => server.accept_textures = *v == 1,
            ("hidden", Value::Byte(v)) => server.hidden = *v == 1,
            _ => server.extra.push((key.clone(), value.clone())),
        }
    }
    server
}

fn nbt_of(server: &Server) -> Value {
    let mut entries = vec![("name".into(), Value::String(server.name.clone())), ("ip".into(), Value::String(server.ip.clone()))];
    if let Some(icon) = &server.icon {
        entries.push(("icon".into(), Value::String(icon.clone())));
    }
    if server.accept_textures {
        entries.push(("acceptTextures".into(), Value::Byte(1)));
    }
    if server.hidden {
        entries.push(("hidden".into(), Value::Byte(1)));
    }
    entries.extend(server.extra.clone());
    Value::Compound(entries)
}

pub fn write_file(path: &Path, servers: &[Server]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let root = Value::Compound(vec![("servers".into(), Value::List { tag: 10, items: servers.iter().map(nbt_of).collect() })]);
    let bytes = nbt::write(&root)?;
    heronite_data::temps::write_atomic(path, &bytes, None).map_err(|e| format!("could not write {}: {e}", path.display()))
}

pub fn save(root: &Root, instance: &Instance, servers: &[Server]) -> Result<(), String> {
    write_file(&file(root, instance), servers)
}

pub fn reorder(servers: &mut Vec<Server>, from: usize, to: usize) {
    if from < servers.len() && to < servers.len() && from != to {
        let server = servers.remove(from);
        servers.insert(to, server);
    }
}

fn varint(value: i32) -> Vec<u8> {
    let mut value = value as u32;
    let mut out = Vec::new();
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
    out
}

fn packet(id: i32, body: &[u8]) -> Vec<u8> {
    let mut payload = varint(id);
    payload.extend_from_slice(body);
    let mut out = varint(payload.len() as i32);
    out.extend(payload);
    out
}

fn write_string(out: &mut Vec<u8>, value: &str) {
    out.extend(varint(value.len() as i32));
    out.extend_from_slice(value.as_bytes());
}

fn read_varint(stream: &mut TcpStream) -> Result<i32, String> {
    let mut value = 0i32;
    for shift in (0..35).step_by(7) {
        let mut b = [0u8; 1];
        stream.read_exact(&mut b).map_err(|e| e.to_string())?;
        value |= i32::from(b[0] & 0x7f) << shift;
        if b[0] & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err("the server sent a bad varint".into())
}

fn read_exact(stream: &mut TcpStream, len: usize) -> Result<Vec<u8>, String> {
    let mut bytes = vec![0; len];
    stream.read_exact(&mut bytes).map_err(|e| e.to_string())?;
    Ok(bytes)
}

fn read_packet(stream: &mut TcpStream) -> Result<(i32, Vec<u8>), String> {
    let len = read_varint(stream)?;
    if !(0..2_000_000).contains(&len) {
        return Err("the server sent a bad packet length".into());
    }
    let mut bytes = std::io::Cursor::new(read_exact(stream, len as usize)?);
    let mut shift = 0;
    let mut id = 0i32;
    loop {
        let mut b = [0u8; 1];
        bytes.read_exact(&mut b).map_err(|e| e.to_string())?;
        id |= i32::from(b[0] & 0x7f) << shift;
        if b[0] & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    let pos = bytes.position() as usize;
    Ok((id, bytes.into_inner()[pos..].to_vec()))
}

fn clean_motd(text: String) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{00a7}' {
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

fn flatten_text(json: &Json) -> String {
    let flat = match json {
        Json::String(s) => s.clone(),
        Json::Object(map) => {
            let mut out = map.get("text").and_then(Json::as_str).unwrap_or_default().to_string();
            if let Some(extra) = map.get("extra").and_then(Json::as_array) {
                for part in extra {
                    out.push_str(&flatten_text(part));
                }
            }
            if out.is_empty() {
                if let Some(translate) = map.get("translate").and_then(Json::as_str) {
                    out = translate.into();
                }
            }
            out
        }
        Json::Array(parts) => parts.iter().map(flatten_text).collect(),
        _ => String::new(),
    };
    clean_motd(flat)
}

/// Pings one server with the status protocol. `address` may be `host` or
/// `host:port`; the default port is 25565. SRV lookup is not compiled in.
pub fn ping(address: &str) -> ServerStatus {
    ping_timeout(address, Duration::from_secs(5))
}

pub fn ping_timeout(address: &str, timeout: Duration) -> ServerStatus {
    match ping_inner(address, timeout) {
        Ok(status) => status,
        Err(error) => ServerStatus { error, ..Default::default() },
    }
}

fn ping_inner(address: &str, timeout: Duration) -> Result<ServerStatus, String> {
    let (host, port) = split_address(address);
    let start = Instant::now();
    let addr = (host.as_str(), port).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("the server address did not resolve")?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
    stream.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    stream.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let mut handshake = Vec::new();
    handshake.extend(varint(-1));
    write_string(&mut handshake, &host);
    handshake.extend(port.to_be_bytes());
    handshake.extend(varint(1));
    stream.write_all(&packet(0, &handshake)).map_err(|e| e.to_string())?;
    stream.write_all(&packet(0, &[])).map_err(|e| e.to_string())?;
    let (id, body) = read_packet(&mut stream)?;
    if id != 0 {
        return Err("the server answered with the wrong packet".into());
    }
    let mut cursor = std::io::Cursor::new(body);
    let mut len = 0i32;
    let mut shift = 0;
    loop {
        let mut b = [0u8; 1];
        cursor.read_exact(&mut b).map_err(|e| e.to_string())?;
        len |= i32::from(b[0] & 0x7f) << shift;
        if b[0] & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    let pos = cursor.position() as usize;
    let bytes = cursor.into_inner();
    let json: Json =
        serde_json::from_slice(bytes.get(pos..pos + len as usize).ok_or("the server sent a bad status")?).map_err(|e| e.to_string())?;
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.as_millis() as u64).unwrap_or(0);
    let ping_start = Instant::now();
    let latency = if stream.write_all(&packet(1, &nonce.to_be_bytes())).is_ok() {
        match read_packet(&mut stream) {
            Ok((1, pong)) if pong == nonce.to_be_bytes() => ping_start.elapsed().as_millis() as u64,
            _ => start.elapsed().as_millis() as u64,
        }
    } else {
        start.elapsed().as_millis() as u64
    };
    Ok(ServerStatus {
        online: true,
        version_name: json.pointer("/version/name").and_then(Json::as_str).unwrap_or_default().into(),
        protocol: json.pointer("/version/protocol").and_then(Json::as_i64).unwrap_or(0),
        players_online: json.pointer("/players/online").and_then(Json::as_i64).unwrap_or(0),
        players_max: json.pointer("/players/max").and_then(Json::as_i64).unwrap_or(0),
        players_sample: json
            .pointer("/players/sample")
            .and_then(Json::as_array)
            .map(|sample| {
                sample
                    .iter()
                    .filter_map(|entry| entry.get("name").and_then(Json::as_str).or_else(|| entry.as_str()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        description: json.get("description").map(flatten_text).unwrap_or_default(),
        favicon: json.get("favicon").and_then(Json::as_str).map(str::to_string),
        latency_ms: latency,
        ..Default::default()
    })
}

pub fn split_address(address: &str) -> (String, u16) {
    if let Some((host, port)) = address.rsplit_once(':').and_then(|(h, p)| p.parse::<u16>().ok().map(|p| (h, p))) {
        (host.trim_matches(['[', ']']).into(), port)
    } else {
        (address.into(), 25565)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn roundtrip_preserves_unknown_tags() {
        let server = Server {
            name: "Mine".into(),
            ip: "localhost".into(),
            icon: Some("data:image/png;base64,xx".into()),
            accept_textures: true,
            hidden: true,
            extra: vec![("future".into(), Value::Int(9))],
        };
        let root = Value::Compound(vec![("servers".into(), Value::List { tag: 10, items: vec![nbt_of(&server)] })]);
        assert_eq!(parse(&nbt::write(&root).unwrap()).unwrap(), vec![server]);
    }

    #[test]
    fn ping_reads_framed_status() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            std::thread::sleep(Duration::from_millis(30));
            read_packet(&mut stream).unwrap();
            read_packet(&mut stream).unwrap();
            let json = br#"{"version":{"name":"1.20.1","protocol":763},"players":{"online":2,"max":20,"sample":[{"name":"Alex"}]},"description":{"text":"Hello","extra":[{"text":" world"}]}}"#;
            let mut body = varint(json.len() as i32);
            body.extend_from_slice(json);
            stream.write_all(&packet(0, &body)).unwrap();
            let (id, ping) = read_packet(&mut stream).unwrap();
            assert_eq!(id, 1);
            stream.write_all(&packet(1, &ping)).unwrap();
        });
        let status = ping_timeout(&format!("127.0.0.1:{port}"), Duration::from_secs(2));
        assert!(status.online, "{}", status.error);
        assert_eq!(status.players_online, 2);
        assert_eq!(status.description, "Hello world");
        assert_eq!(status.players_sample, vec!["Alex"]);
        assert_eq!(varint(-1), vec![0xff, 0xff, 0xff, 0xff, 0x0f]);
    }
}
