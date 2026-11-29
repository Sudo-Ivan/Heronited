//! authlib-injector compatible third-party accounts: Ely.by, Drasl and
//! compatible servers. Network requests use the same injectable shape as MSA.

use std::sync::atomic::AtomicBool;

use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::account::{now_secs, seal_account, Account, AccountKind, Accounts};
use sha2::Digest;

use crate::msa::{send_json, AuthHttp, AuthRequest, NetAuthHttp};
use crate::{Progress, Root};

pub const ELY_API: &str = "https://authserver.ely.by/api/authlib-injector";

/// Normalizes a host or URL to the authlib-injector API root.
pub fn normalize_server(input: &str) -> String {
    let input = input.trim().trim_end_matches('/');
    if input.eq_ignore_ascii_case("ely.by") || input.eq_ignore_ascii_case("ely") || input.contains("authserver.ely.by") {
        return ELY_API.into();
    }
    let with_scheme = if input.contains("://") { input.to_string() } else { format!("https://{input}") };
    with_scheme
}

/// The root whose `/authserver` endpoints authenticate users.
pub fn authserver_base(api_url: &str) -> String {
    api_url.trim_end_matches('/').strip_suffix("/api/authlib-injector").unwrap_or(api_url.trim_end_matches('/')).to_string()
}

fn client_token(username: &str) -> String {
    let bytes: [u8; 16] = md5::Md5::digest(format!("{username}:{}", now_secs()).as_bytes()).into();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn json_request(url: String, body: Value) -> AuthRequest {
    AuthRequest::json(url, body)
}

pub fn authenticate_request(api_url: &str, username: &str, password: &str, totp: Option<&str>, client_token: &str) -> AuthRequest {
    let password = match totp.map(str::trim).filter(|t| !t.is_empty()) {
        Some(code) => format!("{password}:{code}"),
        None => password.into(),
    };
    json_request(
        format!("{}/authserver/authenticate", authserver_base(api_url)),
        json!({"agent":{"name":"Minecraft","version":1},"username":username,"password":password,"clientToken":client_token,"requestUser":true}),
    )
}

pub fn refresh_request(api_url: &str, access_token: &str, client_token: &str) -> AuthRequest {
    json_request(
        format!("{}/authserver/refresh", authserver_base(api_url)),
        json!({"accessToken":access_token,"clientToken":client_token,"requestUser":true}),
    )
}

pub fn validate_request(api_url: &str, access_token: &str, client_token: &str) -> AuthRequest {
    json_request(
        format!("{}/authserver/validate", authserver_base(api_url)),
        json!({"accessToken":access_token,"clientToken":client_token}),
    )
}

pub fn invalidate_request(api_url: &str, access_token: &str, client_token: &str) -> AuthRequest {
    json_request(
        format!("{}/authserver/invalidate", authserver_base(api_url)),
        json!({"accessToken":access_token,"clientToken":client_token}),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YggdrasilTokens {
    pub access_token: String,
    pub client_token: String,
    pub uuid: String,
    pub username: String,
}

pub fn parse_authenticate(value: &Value, fallback_client_token: &str) -> Result<YggdrasilTokens, String> {
    let access = value.get("accessToken").and_then(Value::as_str).ok_or_else(|| tr!("The account server did not send an access token"))?;
    let client = value.get("clientToken").and_then(Value::as_str).unwrap_or(fallback_client_token);
    let selected =
        value.get("selectedProfile").or_else(|| value.get("availableProfiles").and_then(Value::as_array).and_then(|p| p.first()));
    let profile = selected.ok_or_else(|| tr!("The account server did not select a Minecraft profile"))?;
    let uuid = profile.get("id").and_then(Value::as_str).ok_or_else(|| tr!("The account server did not send the profile id"))?;
    let username = profile.get("name").and_then(Value::as_str).ok_or_else(|| tr!("The account server did not send the profile name"))?;
    Ok(YggdrasilTokens { access_token: access.into(), client_token: client.into(), uuid: dashed(uuid), username: username.into() })
}

fn dashed(id: &str) -> String {
    if id.len() == 32 && !id.contains('-') {
        format!("{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..])
    } else {
        id.into()
    }
}

fn account_from(api_url: &str, tokens: YggdrasilTokens) -> Result<Account, String> {
    let mut account = Account {
        id: format!("ygg:{api_url}:{}", tokens.uuid),
        kind: AccountKind::Yggdrasil,
        uuid: tokens.uuid,
        username: tokens.username,
        access_token: Some(tokens.access_token),
        refresh_token: None,
        client_token: Some(tokens.client_token),
        sealed_access_token: None,
        sealed_refresh_token: None,
        sealed_client_token: None,
        user_type: "mojang".into(),
        xuid: None,
        server_url: Some(api_url.into()),
        token_expires_at: None,
        owns_game: None,
        skin_url: None,
        needs_sign_in: false,
    };
    seal_account(&mut account)?;
    Ok(account)
}

pub fn authenticate(http: &dyn AuthHttp, server: &str, username: &str, password: &str, totp: Option<&str>) -> Result<Account, String> {
    let api = normalize_server(server);
    let client = client_token(username);
    let answer = send_json(http, authenticate_request(&api, username, password, totp, &client))?;
    account_from(&api, parse_authenticate(&answer, &client)?)
}

/// Refreshes a Yggdrasil access token. Offline accounts pass through here only
/// because `msa::ensure_fresh` shares one account-selection entry point.
pub fn ensure_fresh(root: &Root, account_id: &str) -> Result<Account, String> {
    let mut accounts = Accounts::load(root)?;
    let index = accounts.accounts.iter().position(|a| a.id == account_id).ok_or_else(|| tr!("The Minecraft account is gone"))?;
    let account = accounts.accounts[index].clone();
    if account.kind == AccountKind::Offline {
        return Ok(account);
    }
    if account.kind != AccountKind::Yggdrasil {
        return crate::msa::ensure_fresh(root, account_id, "");
    }
    if account.needs_sign_in {
        return Err(tr!("Sign in to this Minecraft account again").to_string());
    }
    let api = account.server_url.clone().ok_or_else(|| tr!("The account server is missing"))?;
    let access = account.access_token.clone().ok_or_else(|| tr!("Sign in to this Minecraft account again").to_string())?;
    let client = account.client_token.clone().ok_or_else(|| tr!("Sign in to this Minecraft account again").to_string())?;
    let http = NetAuthHttp;
    let req = validate_request(&api, &access, &client);
    let valid = http.send(req).map(|(status, _)| (200..300).contains(&status)).unwrap_or(false);
    if valid {
        return Ok(account);
    }
    let result = send_json(&http, refresh_request(&api, &access, &client))
        .and_then(|answer| parse_authenticate(&answer, &client))
        .and_then(|tokens| account_from(&api, tokens));
    match result {
        Ok(mut fresh) => {
            fresh.id = account.id.clone();
            seal_account(&mut fresh)?;
            accounts.accounts[index] = fresh.clone();
            accounts.save(root)?;
            Ok(fresh)
        }
        Err(e) => {
            accounts.accounts[index].needs_sign_in = true;
            let _ = accounts.save(root);
            Err(format!("{e} {}", tr!("Sign in again.")))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthlibArtifact {
    pub download_url: String,
    pub sha256: String,
}

pub fn parse_authlib_latest(value: &Value) -> Result<AuthlibArtifact, String> {
    let download_url = value.get("download_url").and_then(Value::as_str).ok_or("authlib-injector did not send a download URL")?;
    let sha256 = value
        .get("checksums")
        .and_then(|c| c.get("sha256"))
        .and_then(Value::as_str)
        .or_else(|| value.get("sha256").and_then(Value::as_str))
        .ok_or("authlib-injector did not send a sha256")?;
    Ok(AuthlibArtifact { download_url: download_url.into(), sha256: sha256.into() })
}

pub fn authlib_jar(root: &Root) -> std::path::PathBuf {
    root.path().join("authlib").join("authlib-injector.jar")
}

/// Downloads the current authlib-injector jar, checksum-verified.
pub fn ensure_authlib(root: &Root, cancel: &AtomicBool, progress: &mut dyn FnMut(Progress)) -> Result<std::path::PathBuf, String> {
    let latest: Value = crate::http::get_json("https://authlib-injector.yushi.moe/artifact/latest.json")?;
    let artifact = parse_authlib_latest(&latest)?;
    crate::fetch::download(&artifact.download_url, &authlib_jar(root), crate::fetch::Checksum::Sha256(&artifact.sha256), cancel, progress)
}

/// The javaagent argument authlib-injector expects for one account server.
pub fn javaagent_arg(root: &Root, api_url: &str) -> String {
    format!("-javaagent:{}={}", authlib_jar(root).display(), api_url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::msa::AuthBody;

    #[test]
    fn normalizes_ely_and_custom_hosts() {
        assert_eq!(normalize_server("ely.by"), ELY_API);
        assert_eq!(normalize_server("authserver.ely.by"), ELY_API);
        assert_eq!(normalize_server("drasl.example.com"), "https://drasl.example.com");
        assert_eq!(authserver_base(ELY_API), "https://authserver.ely.by");
    }

    #[test]
    fn authenticate_request_maps_totp_into_password() {
        let req = authenticate_request(ELY_API, "steve", "secret", Some("123456"), "client");
        assert_eq!(req.url, "https://authserver.ely.by/authserver/authenticate");
        let AuthBody::Json(body) = req.body else { panic!() };
        assert_eq!(body["password"], "secret:123456");
        assert_eq!(body["agent"]["name"], "Minecraft");
    }

    #[test]
    fn parses_selected_profile() {
        let tokens = parse_authenticate(&json!({"accessToken":"access","clientToken":"client","selectedProfile":{"id":"0123456789abcdef0123456789abcdef","name":"Steve"}}), "client").unwrap();
        assert_eq!(tokens.uuid, "01234567-89ab-cdef-0123-456789abcdef");
        assert_eq!(tokens.username, "Steve");
    }

    #[test]
    fn parses_authlib_latest_and_builds_javaagent() {
        let artifact = parse_authlib_latest(&json!({"download_url":"https://example/authlib.jar","checksums":{"sha256":"abc"}})).unwrap();
        assert_eq!(artifact.sha256, "abc");
        let root = Root::at("/mc");
        assert_eq!(javaagent_arg(&root, ELY_API), format!("-javaagent:/mc/authlib/authlib-injector.jar={ELY_API}"));
    }
}
