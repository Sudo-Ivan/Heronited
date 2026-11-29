//! Signed-in session: cookie jar kept sealed for storage.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::cookies::{self, Jar};

/// Where the flow stops after an email was sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginStep {
    Password,
    Code,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub cookies: Jar,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub logged_in: bool,
}

impl Session {
    pub fn anonymous() -> Self {
        Self::default()
    }

    pub fn seal(&self) -> Result<Vec<u8>> {
        let plain = serde_json::to_vec(self)?;
        heronite_platform::secret::protect(&plain).context("sealing the MyAbandonware session")
    }

    pub fn unseal(data: &[u8]) -> Result<Option<Self>> {
        if data.is_empty() {
            return Ok(None);
        }
        let plain = heronite_platform::secret::unprotect(data).context("opening the MyAbandonware session")?;
        Ok(Some(serde_json::from_slice(&plain)?))
    }

    pub fn cookie_header(&self) -> String {
        cookies::header(&self.cookies)
    }

    pub fn absorb(&mut self, headers: &[(String, String)]) {
        cookies::absorb(&mut self.cookies, headers);
    }

    pub fn login_email(&mut self, email: &str) -> anyhow::Result<LoginStep> {
        crate::client::login_email(self, email)
    }

    pub fn login_password(&mut self, password: &str) -> anyhow::Result<()> {
        crate::client::login_password(self, password)
    }

    pub fn login_code(&mut self, code: &str) -> anyhow::Result<()> {
        crate::client::login_code(self, code)
    }
}

/// Reads and writes sealed session bytes (tests use a memory store).
pub trait SessionStore {
    fn load(&self) -> Result<Option<Session>>;
    fn save(&self, session: &Session) -> Result<()>;
    fn clear(&self) -> Result<()>;
}

/// A file of sealed bytes (`abandonware-session.bin`).
pub struct FileStore {
    path: std::path::PathBuf,
}

impl FileStore {
    pub fn new(path: impl Into<std::path::PathBuf>) -> Self {
        Self { path: path.into() }
    }
}

impl SessionStore for FileStore {
    fn load(&self) -> Result<Option<Session>> {
        let Ok(data) = fs::read(&self.path) else { return Ok(None) };
        Session::unseal(&data)
    }

    fn save(&self, session: &Session) -> Result<()> {
        let sealed = session.seal()?;
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        heronite_data::temps::write_atomic(&self.path, &sealed, None)?;
        Ok(())
    }

    fn clear(&self) -> Result<()> {
        if self.path.is_file() {
            fs::remove_file(&self.path)?;
        }
        Ok(())
    }
}

/// Default session file name beside the local library meta.
pub fn default_session_file(meta_dir: &Path) -> std::path::PathBuf {
    meta_dir.join("abandonware-session.bin")
}
