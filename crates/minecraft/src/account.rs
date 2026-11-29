//! Minecraft accounts. Only offline accounts can be made now; the Microsoft
//! and Yggdrasil fields are part of the format for the sign-in phases.

use std::fs;

use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::Root;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccountKind {
    Offline,
    Microsoft,
    Yggdrasil,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub kind: AccountKind,
    pub uuid: String,
    pub username: String,
    #[serde(skip)]
    pub access_token: Option<String>,
    #[serde(skip)]
    pub refresh_token: Option<String>,
    #[serde(skip)]
    pub client_token: Option<String>,
    #[serde(default)]
    pub sealed_access_token: Option<String>,
    #[serde(default)]
    pub sealed_refresh_token: Option<String>,
    #[serde(default)]
    pub sealed_client_token: Option<String>,
    #[serde(default)]
    pub user_type: String,
    #[serde(default)]
    pub xuid: Option<String>,
    #[serde(default)]
    pub server_url: Option<String>,
    #[serde(default)]
    pub token_expires_at: Option<u64>,
    #[serde(default)]
    pub owns_game: Option<bool>,
    #[serde(default)]
    pub skin_url: Option<String>,
    #[serde(default)]
    pub needs_sign_in: bool,
}

impl Account {
    /// An offline account. The UUID is Java's `UUID.nameUUIDFromBytes` of
    /// `OfflinePlayer:<name>`, dashes included.
    pub fn offline(username: &str) -> Result<Self, String> {
        validate_offline_name(username)?;
        let uuid = offline_uuid(username);
        Ok(Self {
            id: uuid.clone(),
            kind: AccountKind::Offline,
            uuid,
            username: username.to_string(),
            access_token: None,
            refresh_token: None,
            client_token: None,
            sealed_access_token: None,
            sealed_refresh_token: None,
            sealed_client_token: None,
            user_type: "legacy".into(),
            xuid: None,
            server_url: None,
            token_expires_at: None,
            owns_game: None,
            skin_url: None,
            needs_sign_in: false,
        })
    }
}

/// Whether `name` is a valid offline Minecraft name.
pub fn validate_offline_name(name: &str) -> Result<(), String> {
    if (1..=16).contains(&name.chars().count()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        Ok(())
    } else {
        Err("offline names are 1-16 letters, numbers or underscores".into())
    }
}

fn hex_uuid(bytes: &[u8; 16]) -> String {
    let h = |range: std::ops::Range<usize>| range.map(|i| format!("{:02x}", bytes[i])).collect::<String>();
    format!("{}-{}-{}-{}-{}", h(0..4), h(4..6), h(6..8), h(8..10), h(10..16))
}

/// Java's `UUID.nameUUIDFromBytes`: MD5, then version 3 and RFC variant bits.
pub fn offline_uuid(username: &str) -> String {
    let mut bytes: [u8; 16] = md5::Md5::digest(format!("OfflinePlayer:{username}").as_bytes()).into();
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    hex_uuid(&bytes)
}

#[cfg(test)]
static PLAIN_TEST_SECRETS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn protect_secret(plain: &str) -> Result<Vec<u8>, String> {
    #[cfg(test)]
    if PLAIN_TEST_SECRETS.load(std::sync::atomic::Ordering::Relaxed) {
        return Ok(format!("test:{plain}").into_bytes());
    }
    heronite_platform::secret::protect(plain.as_bytes()).map_err(|e| format!("this system cannot seal secrets (no keyring): {e}"))
}

fn unprotect_secret(bytes: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(test)]
    if bytes.starts_with(b"test:") {
        return Ok(bytes[5..].to_vec());
    }
    heronite_platform::secret::unprotect(bytes).map_err(|e| format!("the stored Minecraft secret does not open here: {e}"))
}

/// Seals one account token for `accounts.json`.
pub fn seal_secret(plain: &str) -> Result<String, String> {
    Ok(base64::engine::general_purpose::STANDARD.encode(protect_secret(plain)?))
}

/// Opens one token read from `accounts.json`.
pub fn unseal_secret(sealed: &str) -> Result<String, String> {
    let bytes =
        base64::engine::general_purpose::STANDARD.decode(sealed).map_err(|_| "the stored Minecraft secret does not decode".to_string())?;
    let plain = unprotect_secret(&bytes)?;
    String::from_utf8(plain).map_err(|_| "the stored Minecraft secret is not text".into())
}

/// Moves an account's in-memory tokens into its sealed fields.
pub fn seal_account(account: &mut Account) -> Result<(), String> {
    if let Some(token) = account.access_token.as_deref().filter(|t| !t.is_empty()) {
        account.sealed_access_token = Some(seal_secret(token)?);
    }
    if let Some(token) = account.refresh_token.as_deref().filter(|t| !t.is_empty()) {
        account.sealed_refresh_token = Some(seal_secret(token)?);
    }
    if let Some(token) = account.client_token.as_deref().filter(|t| !t.is_empty()) {
        account.sealed_client_token = Some(seal_secret(token)?);
    }
    Ok(())
}

/// Unix seconds now.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Accounts {
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub selected: Option<String>,
}

impl Accounts {
    pub fn load(root: &Root) -> Result<Self, String> {
        let file = root.accounts_file();
        if !file.is_file() {
            return Ok(Self::default());
        }
        let text = fs::read_to_string(&file).map_err(|e| format!("could not read {}: {e}", file.display()))?;
        let mut accounts: Self = serde_json::from_str(&text).map_err(|e| format!("the Minecraft accounts file is corrupt: {e}"))?;
        for account in &mut accounts.accounts {
            account.access_token = account.sealed_access_token.as_deref().and_then(|s| unseal_secret(s).ok());
            account.refresh_token = account.sealed_refresh_token.as_deref().and_then(|s| unseal_secret(s).ok());
            account.client_token = account.sealed_client_token.as_deref().and_then(|s| unseal_secret(s).ok());
        }
        Ok(accounts)
    }

    /// Writes `accounts.json` atomically, readable only by this user.
    pub fn save(&self, root: &Root) -> Result<(), String> {
        let file = root.accounts_file();
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
        }
        let mut stored = self.clone();
        for account in &mut stored.accounts {
            seal_account(account)?;
        }
        let bytes = serde_json::to_vec_pretty(&stored).map_err(|e| e.to_string())?;
        heronite_data::temps::write_atomic(&file, &bytes, Some(0o600)).map_err(|e| format!("could not write {}: {e}", file.display()))
    }

    /// Adds an offline account and selects it when it is the first one.
    pub fn add_offline(&mut self, username: &str) -> Result<Account, String> {
        let account = Account::offline(username)?;
        if let Some(existing) = self.accounts.iter().find(|a| a.id == account.id) {
            return Ok(existing.clone());
        }
        if self.selected.is_none() {
            self.selected = Some(account.id.clone());
        }
        self.accounts.push(account.clone());
        Ok(account)
    }

    /// Adds a signed-in account and selects it when it is the first one.
    pub fn add_account(&mut self, account: Account) -> Account {
        let id = account.id.clone();
        if let Some(pos) = self.accounts.iter().position(|a| a.id == id) {
            self.accounts[pos] = account;
        } else {
            if self.selected.is_none() {
                self.selected = Some(id.clone());
            }
            self.accounts.push(account);
        }
        self.accounts.iter().find(|a| a.id == id).unwrap().clone()
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.accounts.len();
        self.accounts.retain(|a| a.id != id);
        if self.selected.as_deref() == Some(id) {
            self.selected = self.accounts.first().map(|a| a.id.clone());
        }
        before != self.accounts.len()
    }

    pub fn selected(&self) -> Option<&Account> {
        self.selected.as_ref().and_then(|id| self.accounts.iter().find(|a| &a.id == id)).or(self.accounts.first())
    }

    pub fn select(&mut self, id: &str) -> bool {
        if self.accounts.iter().any(|a| a.id == id) {
            self.selected = Some(id.to_string());
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_names_are_validated() {
        assert!(validate_offline_name("Steve_42").is_ok());
        assert!(validate_offline_name("").is_err());
        assert!(validate_offline_name("too_long_name_12345").is_err());
        assert!(validate_offline_name("bad-name").is_err());
    }

    #[test]
    fn offline_uuid_is_java_name_uuid_version_three() {
        assert_eq!(offline_uuid("Steve"), "5627dd98-e6be-3c21-b8a8-e92344183641");
    }

    #[test]
    fn sealed_tokens_round_trip() {
        PLAIN_TEST_SECRETS.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut account = Account::offline("Steve").unwrap();
        account.access_token = Some("access".into());
        account.refresh_token = Some("refresh".into());
        account.client_token = Some("client".into());
        seal_account(&mut account).unwrap();
        assert!(!account.sealed_access_token.as_deref().unwrap().contains("access"));
        assert_eq!(unseal_secret(account.sealed_access_token.as_deref().unwrap()).unwrap(), "access");
        assert_eq!(unseal_secret(account.sealed_refresh_token.as_deref().unwrap()).unwrap(), "refresh");
        assert_eq!(unseal_secret(account.sealed_client_token.as_deref().unwrap()).unwrap(), "client");
    }

    #[test]
    fn accounts_round_trip_with_0600() {
        let t = tempfile::tempdir().unwrap();
        let root = Root::at(t.path());
        let mut accounts = Accounts::default();
        let account = accounts.add_offline("Steve").unwrap();
        assert_eq!(accounts.selected().unwrap().id, account.id);
        accounts.save(&root).unwrap();
        let read = Accounts::load(&root).unwrap();
        assert_eq!(read, accounts);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(root.accounts_file()).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
