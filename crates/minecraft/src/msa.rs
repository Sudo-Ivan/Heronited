//! Microsoft, Xbox Live and Minecraft Services sign-in. The network is
//! behind [`AuthHttp`] so request building and polling are testable offline.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use heronite_i18n::tr;
use serde_json::{json, Value};

use crate::account::{now_secs, seal_account, Account, AccountKind, Accounts};
use crate::Root;

pub const MSA_CLIENT_ID: &str = "c36a9fb6-4f2a-41ff-90bd-ae7cc92031eb";
const AUTHORITY: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0";
const SCOPE: &str = "XboxLive.signin offline_access";

#[derive(Debug, Clone, PartialEq)]
pub enum AuthBody {
    None,
    Form(Vec<(String, String)>),
    Json(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuthRequest {
    pub url: String,
    pub body: AuthBody,
    pub bearer: Option<String>,
}

impl AuthRequest {
    pub fn get(url: impl Into<String>, bearer: Option<String>) -> Self {
        Self { url: url.into(), body: AuthBody::None, bearer }
    }
    pub fn form(url: impl Into<String>, form: Vec<(String, String)>) -> Self {
        Self { url: url.into(), body: AuthBody::Form(form), bearer: None }
    }
    pub fn json(url: impl Into<String>, body: Value) -> Self {
        Self { url: url.into(), body: AuthBody::Json(body), bearer: None }
    }
}

pub trait AuthHttp: Send + Sync {
    fn send(&self, req: AuthRequest) -> Result<(u16, String), String>;
}

pub struct NetAuthHttp;

impl AuthHttp for NetAuthHttp {
    fn send(&self, req: AuthRequest) -> Result<(u16, String), String> {
        let fail = |e: ureq::Error| format!("{}: {e}", crate::http::host_of(&req.url));
        let mut resp = match &req.body {
            AuthBody::None => {
                let mut r = crate::http::agent().get(&req.url);
                if let Some(token) = &req.bearer {
                    r = r.header("Authorization", format!("Bearer {token}"));
                }
                r.config().http_status_as_error(false).build().call().map_err(fail)?
            }
            AuthBody::Form(form) => crate::http::agent()
                .post(&req.url)
                .config()
                .http_status_as_error(false)
                .build()
                .send_form(form.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .map_err(fail)?,
            AuthBody::Json(body) => crate::http::agent()
                .post(&req.url)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json")
                .config()
                .http_status_as_error(false)
                .build()
                .send(body.to_string())
                .map_err(fail)?,
        };
        let status = resp.status().as_u16();
        let text = resp.body_mut().with_config().limit(8 * 1024 * 1024).read_to_string().map_err(fail)?;
        Ok((status, text))
    }
}

fn parse_json(url: &str, status: u16, text: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(text).map_err(|e| format!("{} sent invalid JSON: {e}", crate::http::host_of(url)))?;
    if status >= 400 {
        let error = value.get("error").and_then(Value::as_str).unwrap_or("request failed");
        let description = value.get("error_description").and_then(Value::as_str).unwrap_or(error);
        return Err(description.to_string());
    }
    Ok(value)
}

pub fn send_json(http: &dyn AuthHttp, req: AuthRequest) -> Result<Value, String> {
    let url = req.url.clone();
    let (status, text) = http.send(req)?;
    parse_json(&url, status, &text)
}

pub fn client_id(configured: &str) -> String {
    std::env::var("HERONITED_MSA_CLIENT_ID")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            let configured = configured.trim();
            (!configured.is_empty()).then(|| configured.to_string())
        })
        .unwrap_or_else(|| MSA_CLIENT_ID.into())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    pub user_code: String,
    pub device_code: String,
    pub verification_uri: String,
    pub verification_uri_complete: Option<String>,
    pub expires_in: u64,
    pub interval: u64,
}

pub fn device_code_request(client_id: &str) -> AuthRequest {
    AuthRequest::form(format!("{AUTHORITY}/devicecode"), vec![("client_id".into(), client_id.into()), ("scope".into(), SCOPE.into())])
}

pub fn parse_device_code(value: &Value) -> Result<DeviceCode, String> {
    Ok(DeviceCode {
        user_code: value.get("user_code").and_then(Value::as_str).ok_or("Microsoft did not send a sign-in code")?.into(),
        device_code: value.get("device_code").and_then(Value::as_str).ok_or("Microsoft did not send a device code")?.into(),
        verification_uri: value.get("verification_uri").and_then(Value::as_str).unwrap_or("https://microsoft.com/link").into(),
        verification_uri_complete: value.get("verification_uri_complete").and_then(Value::as_str).map(str::to_string),
        expires_in: value.get("expires_in").and_then(Value::as_u64).unwrap_or(900),
        interval: value.get("interval").and_then(Value::as_u64).unwrap_or(5).max(1),
    })
}

pub fn request_device_code(http: &dyn AuthHttp, client_id: &str) -> Result<DeviceCode, String> {
    parse_device_code(&send_json(http, device_code_request(client_id))?)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrosoftTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at: u64,
}

pub fn token_request(client_id: &str, grant: &str, secret_name: &str, secret: &str) -> AuthRequest {
    AuthRequest::form(
        format!("{AUTHORITY}/token"),
        vec![("client_id".into(), client_id.into()), ("grant_type".into(), grant.into()), (secret_name.into(), secret.into())],
    )
}

pub fn parse_microsoft_tokens(value: &Value, previous_refresh: Option<&str>) -> Result<MicrosoftTokens, String> {
    let access = value.get("access_token").and_then(Value::as_str).ok_or("Microsoft did not send an access token")?;
    let refresh =
        value.get("refresh_token").and_then(Value::as_str).or(previous_refresh).ok_or("Microsoft did not send a refresh token")?;
    let expires = value.get("expires_in").and_then(Value::as_u64).unwrap_or(3600);
    Ok(MicrosoftTokens { access_token: access.into(), refresh_token: refresh.into(), expires_at: now_secs() + expires })
}

fn token_error_kind(value: &Value) -> Option<&str> {
    value.get("error").and_then(Value::as_str)
}

pub fn poll_device_code(http: &dyn AuthHttp, client_id: &str, code: &DeviceCode, cancel: &AtomicBool) -> Result<MicrosoftTokens, String> {
    let mut interval = code.interval.max(1);
    let deadline = now_secs() + code.expires_in;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(tr!("Microsoft sign-in was cancelled").to_string());
        }
        if now_secs() >= deadline {
            return Err(tr!("The Microsoft sign-in code expired").to_string());
        }
        let req = token_request(client_id, "urn:ietf:params:oauth:grant-type:device_code", "device_code", &code.device_code);
        let url = req.url.clone();
        let (status, text) = http.send(req)?;
        let value: Value = serde_json::from_str(&text).map_err(|e| format!("{} sent invalid JSON: {e}", crate::http::host_of(&url)))?;
        if (200..300).contains(&status) {
            return parse_microsoft_tokens(&value, None);
        }
        match token_error_kind(&value) {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            Some("expired_token") => return Err(tr!("The Microsoft sign-in code expired").to_string()),
            Some("authorization_declined") => return Err(tr!("Microsoft sign-in was declined").to_string()),
            Some(other) => {
                let description = value.get("error_description").and_then(Value::as_str).unwrap_or(other);
                return Err(description.into());
            }
            None => return Err(tr!("Microsoft sign-in failed").to_string()),
        }
        for _ in 0..interval * 10 {
            if cancel.load(Ordering::Relaxed) {
                return Err(tr!("Microsoft sign-in was cancelled").to_string());
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

pub fn refresh_microsoft_token(http: &dyn AuthHttp, client_id: &str, refresh: &str) -> Result<MicrosoftTokens, String> {
    let value = send_json(http, token_request(client_id, "refresh_token", "refresh_token", refresh))?;
    parse_microsoft_tokens(&value, Some(refresh))
}

pub fn xbl_request(access_token: &str) -> AuthRequest {
    AuthRequest::json(
        "https://user.auth.xboxlive.com/user/authenticate",
        json!({"Properties":{"AuthMethod":"RPS","SiteName":"user.auth.xboxlive.com","RpsTicket":format!("d={access_token}")},"RelyingParty":"http://auth.xboxlive.com","TokenType":"JWT"}),
    )
}

pub fn parse_xbl(value: &Value) -> Result<(String, String), String> {
    let token = value.get("Token").and_then(Value::as_str).ok_or("Xbox Live did not send a token")?;
    let uhs = value.pointer("/DisplayClaims/xui/0/uhs").and_then(Value::as_str).ok_or("Xbox Live did not send a user hash")?;
    Ok((token.into(), uhs.into()))
}

pub fn xsts_request(xbl_token: &str) -> AuthRequest {
    AuthRequest::json(
        "https://xsts.auth.xboxlive.com/xsts/authorize",
        json!({"Properties":{"SandboxId":"RETAIL","UserTokens":[xbl_token]},"RelyingParty":"rp://api.minecraftservices.com/","TokenType":"JWT"}),
    )
}

pub fn xsts_error(value: &Value) -> String {
    match value.get("XErr").and_then(Value::as_u64) {
        Some(2148916233) => tr!("This Microsoft account has no Xbox profile. Create one at xbox.com, then sign in again.").into(),
        Some(2148916235) => tr!("Xbox Live is not available in this account's country or region.").into(),
        Some(2148916236) | Some(2148916237) => tr!("This Xbox account needs adult verification before it can play online.").into(),
        Some(2148916238) => tr!("This child account must be added to a Microsoft family before it can play online.").into(),
        Some(code) => tr!("Xbox sign-in failed (error {code})", code = code),
        None => tr!("Xbox sign-in failed").into(),
    }
}

pub fn parse_xsts_answer(status: u16, value: &Value) -> Result<(String, String, String), String> {
    if status >= 400 {
        return Err(xsts_error(value));
    }
    let (token, uhs) = parse_xbl(value)?;
    let xuid = value.pointer("/DisplayClaims/xui/0/xid").and_then(Value::as_str).unwrap_or_default().to_string();
    Ok((token, uhs, xuid))
}

pub fn minecraft_login_request(uhs: &str, xsts: &str) -> AuthRequest {
    AuthRequest::json(
        "https://api.minecraftservices.com/authentication/login_with_xbox",
        json!({"identityToken":format!("XBL3.0 x={uhs};{xsts}")}),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinecraftToken {
    pub access_token: String,
    pub expires_at: u64,
}

pub fn parse_minecraft_token(value: &Value) -> Result<MinecraftToken, String> {
    let access = value.get("access_token").and_then(Value::as_str).ok_or("Minecraft Services did not send an access token")?;
    let expires = value.get("expires_in").and_then(Value::as_u64).unwrap_or(86400);
    Ok(MinecraftToken { access_token: access.into(), expires_at: now_secs() + expires })
}

pub fn entitlements_request(token: &str) -> AuthRequest {
    AuthRequest::get("https://api.minecraftservices.com/entitlements/mcstore", Some(token.into()))
}

pub fn owns_minecraft(value: &Value) -> bool {
    value.get("items").and_then(Value::as_array).is_some_and(|items| {
        items.iter().filter_map(|i| i.get("name").and_then(Value::as_str)).any(|n| matches!(n, "product_minecraft" | "game_minecraft"))
    })
}

pub fn profile_request(token: &str) -> AuthRequest {
    AuthRequest::get("https://api.minecraftservices.com/minecraft/profile", Some(token.into()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinecraftProfile {
    pub uuid: String,
    pub username: String,
    pub skin_url: Option<String>,
}

pub fn parse_profile(value: &Value) -> Result<MinecraftProfile, String> {
    let uuid = value.get("id").and_then(Value::as_str).ok_or("Minecraft Services did not send the profile id")?;
    let username = value.get("name").and_then(Value::as_str).ok_or("Minecraft Services did not send the profile name")?;
    let skin_url = value
        .get("skins")
        .and_then(Value::as_array)
        .and_then(|skins| skins.iter().find(|s| s.get("state").and_then(Value::as_str) == Some("ACTIVE")).or(skins.first()))
        .and_then(|s| s.get("url").and_then(Value::as_str))
        .map(str::to_string);
    Ok(MinecraftProfile { uuid: uuid.into(), username: username.into(), skin_url })
}

fn dashed_uuid(id: &str) -> String {
    if id.len() == 32 && !id.contains('-') {
        format!("{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..])
    } else {
        id.into()
    }
}

/// Runs Xbox and Minecraft Services with an already fresh Microsoft token.
pub fn minecraft_account(http: &dyn AuthHttp, tokens: &MicrosoftTokens) -> Result<Account, String> {
    let xbl_answer = send_json(http, xbl_request(&tokens.access_token))?;
    let (xbl, _) = parse_xbl(&xbl_answer)?;
    let req = xsts_request(&xbl);
    let url = req.url.clone();
    let (status, text) = http.send(req)?;
    let xsts_json: Value = serde_json::from_str(&text).map_err(|e| format!("{} sent invalid JSON: {e}", crate::http::host_of(&url)))?;
    let (xsts, uhs, xuid) = parse_xsts_answer(status, &xsts_json)?;
    let mc_answer = send_json(http, minecraft_login_request(&uhs, &xsts))?;
    let mc = parse_minecraft_token(&mc_answer)?;
    let entitlements = send_json(http, entitlements_request(&mc.access_token))?;
    let owned = owns_minecraft(&entitlements);
    let profile_answer = send_json(http, profile_request(&mc.access_token))?;
    let profile = parse_profile(&profile_answer)?;
    let mut account = Account {
        id: format!("msa:{}", profile.uuid),
        kind: AccountKind::Microsoft,
        uuid: dashed_uuid(&profile.uuid),
        username: profile.username,
        access_token: Some(mc.access_token),
        refresh_token: Some(tokens.refresh_token.clone()),
        client_token: None,
        sealed_access_token: None,
        sealed_refresh_token: None,
        sealed_client_token: None,
        user_type: "msa".into(),
        xuid: (!xuid.is_empty()).then_some(xuid),
        server_url: None,
        token_expires_at: Some(mc.expires_at),
        owns_game: Some(owned),
        skin_url: profile.skin_url,
        needs_sign_in: false,
    };
    seal_account(&mut account)?;
    Ok(account)
}

/// The whole device-code sign-in after the UI has shown the code.
pub fn finish_device_login(http: &dyn AuthHttp, client_id: &str, code: &DeviceCode, cancel: &AtomicBool) -> Result<Account, String> {
    let tokens = poll_device_code(http, client_id, code, cancel)?;
    minecraft_account(http, &tokens)
}

/// Refreshes the account when its Minecraft token is expired or about to be.
pub fn ensure_fresh(root: &Root, account_id: &str, configured_client_id: &str) -> Result<Account, String> {
    let mut accounts = Accounts::load(root)?;
    let index =
        accounts.accounts.iter().position(|a| a.id == account_id).ok_or_else(|| tr!("The Minecraft account is gone").to_string())?;
    let account = accounts.accounts[index].clone();
    match account.kind {
        AccountKind::Offline => return Ok(account),
        AccountKind::Yggdrasil => return crate::yggdrasil::ensure_fresh(root, account_id),
        AccountKind::Microsoft => {}
    }
    if account.needs_sign_in {
        return Err(tr!("Sign in to this Microsoft account again").to_string());
    }
    if account.token_expires_at.is_some_and(|at| at > now_secs() + 120) && account.access_token.is_some() {
        return Ok(account);
    }
    let refresh = account.refresh_token.clone().ok_or_else(|| tr!("Sign in to this Microsoft account again").to_string())?;
    let http = NetAuthHttp;
    let result =
        refresh_microsoft_token(&http, &client_id(configured_client_id), &refresh).and_then(|tokens| minecraft_account(&http, &tokens));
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct Fake {
        answers: Mutex<VecDeque<(u16, String)>>,
        sent: Mutex<Vec<AuthRequest>>,
    }
    impl Fake {
        fn new(answers: &[(u16, &str)]) -> Self {
            Self { answers: Mutex::new(answers.iter().map(|(s, b)| (*s, b.to_string())).collect()), sent: Mutex::new(Vec::new()) }
        }
    }
    impl AuthHttp for Fake {
        fn send(&self, req: AuthRequest) -> Result<(u16, String), String> {
            self.sent.lock().unwrap().push(req);
            self.answers.lock().unwrap().pop_front().ok_or_else(|| "no answer".into())
        }
    }

    #[test]
    fn device_code_request_and_parse() {
        let req = device_code_request("client");
        assert!(req.url.ends_with("/devicecode"));
        let AuthBody::Form(form) = req.body else { panic!() };
        assert!(form.contains(&("scope".into(), SCOPE.into())));
        let code = parse_device_code(&json!({"user_code":"ABCD","device_code":"dev","verification_uri":"https://microsoft.com/link","verification_uri_complete":"https://microsoft.com/link?otc=ABCD","expires_in":900,"interval":5})).unwrap();
        assert_eq!(code.user_code, "ABCD");
        assert_eq!(code.verification_uri_complete.as_deref(), Some("https://microsoft.com/link?otc=ABCD"));
    }

    #[test]
    fn polling_waits_through_pending_and_slowdown() {
        let fake = Fake::new(&[
            (400, r#"{"error":"authorization_pending"}"#),
            (400, r#"{"error":"slow_down"}"#),
            (400, r#"{"error":"authorization_pending"}"#),
            (200, r#"{"access_token":"msa","refresh_token":"refresh","expires_in":3600}"#),
        ]);
        let mut code =
            parse_device_code(&json!({"user_code":"A","device_code":"dev","verification_uri":"u","expires_in":900,"interval":1})).unwrap();
        code.interval = 1;
        let tokens = poll_device_code(&fake, "client", &code, &AtomicBool::new(false)).unwrap();
        assert_eq!(tokens.access_token, "msa");
        assert_eq!(fake.sent.lock().unwrap().len(), 4);
    }

    #[test]
    fn polling_maps_declined_and_expired() {
        for (error, expected) in [("authorization_declined", "declined"), ("expired_token", "expired")] {
            let fake = Fake::new(&[(400, &format!("{{\"error\":\"{error}\"}}"))]);
            let code =
                parse_device_code(&json!({"user_code":"A","device_code":"dev","verification_uri":"u","expires_in":900,"interval":1}))
                    .unwrap();
            assert!(poll_device_code(&fake, "client", &code, &AtomicBool::new(false)).unwrap_err().contains(expected));
        }
    }

    #[test]
    fn xbox_requests_and_xerr_mapping() {
        let req = xbl_request("token");
        let AuthBody::Json(body) = req.body else { panic!() };
        assert_eq!(body["Properties"]["RpsTicket"], "d=token");
        let (token, uhs) = parse_xbl(&json!({"Token":"xbl","DisplayClaims":{"xui":[{"uhs":"uhs"}]}})).unwrap();
        assert_eq!((token.as_str(), uhs.as_str()), ("xbl", "uhs"));
        let err = xsts_error(&json!({"XErr":2148916233u64}));
        assert!(err.contains("no Xbox profile"));
    }

    #[test]
    fn minecraft_token_entitlements_and_profile_parse() {
        assert!(owns_minecraft(&json!({"items":[{"name":"product_minecraft"}]})));
        assert!(!owns_minecraft(&json!({"items":[]})));
        let token = parse_minecraft_token(&json!({"access_token":"mc","expires_in":100})).unwrap();
        assert_eq!(token.access_token, "mc");
        let profile = parse_profile(
            &json!({"id":"0123456789abcdef0123456789abcdef","name":"Steve","skins":[{"state":"ACTIVE","url":"https://textures/skin.png"}]}),
        )
        .unwrap();
        assert_eq!(profile.username, "Steve");
        assert_eq!(dashed_uuid(&profile.uuid), "01234567-89ab-cdef-0123-456789abcdef");
        assert_eq!(profile.skin_url.as_deref(), Some("https://textures/skin.png"));
    }
}
