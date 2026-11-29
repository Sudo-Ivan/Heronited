//! Minecraft Java Edition instances (`heronite_minecraft`): each one is a
//! sideload entry of [`LAUNCH_KIND`] whose `source` is [`SOURCE`].

use std::collections::BTreeSet;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::json_store;
use crate::models::Extra;
use crate::paths::DataPaths;

/// `launchKind` of a Minecraft instance.
pub const LAUNCH_KIND: &str = "minecraft";

/// `source` of its Collection entry and the start of its app name
/// (`minecraft_survival`).
pub const SOURCE: &str = "minecraft";

/// The brand (not translated): the "Library" of a game's details.
pub const NAME: &str = "Minecraft";

fn default_min_memory() -> u32 {
    512
}

fn default_max_memory() -> u32 {
    4096
}

fn default_keep_open() -> bool {
    true
}

fn default_ask() -> bool {
    true
}

fn default_backup_keep() -> usize {
    5
}

/// `local_library/minecraft.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MinecraftPrefs {
    /// The account new instances use when they name none (`Account::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_account: Option<String>,
    /// Java home or binary new instances use when they name none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_java_override: Option<String>,
    #[serde(default = "default_min_memory")]
    pub default_min_memory_mb: u32,
    #[serde(default = "default_max_memory")]
    pub default_max_memory_mb: u32,
    /// Whether the launcher window stays open while Minecraft runs.
    #[serde(default = "default_keep_open")]
    pub keep_launcher_open: bool,
    /// Ask before downloading a Java runtime.
    #[serde(default = "default_ask")]
    pub ask_before_installing_java: bool,
    /// Ask before downloading a version's files for the first time.
    #[serde(default = "default_ask")]
    pub ask_before_downloading_instance: bool,
    /// Make a local zip backup of every world before launch.
    #[serde(default)]
    pub backup_worlds_before_launch: bool,
    /// Make a local zip backup of every world after the game exits.
    #[serde(default)]
    pub backup_worlds_after_exit: bool,
    /// Also upload automatic world backups when the saves server is signed in.
    #[serde(default)]
    pub backup_worlds_server: bool,
    /// Automatic local backups kept per world.
    #[serde(default = "default_backup_keep")]
    pub backup_keep: usize,
    /// CurseForge API key, sealed with the platform secret store. Empty means none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub curseforge_api_key: String,
    /// OAuth client id for Microsoft sign-in. Empty means the built-in public id.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub msa_client_id: String,
    /// Instances the user took out of the Collection: the sync leaves them
    /// out until they are deleted or created again under another id.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub removed: BTreeSet<String>,
    #[serde(flatten)]
    pub extra: Extra,
}

impl Default for MinecraftPrefs {
    fn default() -> Self {
        Self {
            selected_account: None,
            default_java_override: None,
            default_min_memory_mb: default_min_memory(),
            default_max_memory_mb: default_max_memory(),
            keep_launcher_open: default_keep_open(),
            ask_before_installing_java: default_ask(),
            ask_before_downloading_instance: default_ask(),
            backup_worlds_before_launch: false,
            backup_worlds_after_exit: false,
            backup_worlds_server: false,
            backup_keep: default_backup_keep(),
            msa_client_id: String::new(),
            curseforge_api_key: String::new(),
            removed: BTreeSet::new(),
            extra: Extra::new(),
        }
    }
}

impl MinecraftPrefs {
    /// A missing or unreadable file: the defaults.
    pub fn load(paths: &DataPaths) -> Self {
        json_store::read(&paths.minecraft()).unwrap_or_default()
    }

    pub fn save(&self, paths: &DataPaths) -> Result<()> {
        json_store::write(&paths.minecraft(), self)
    }

    /// Stores a CurseForge key sealed, or clears it with an empty value.
    pub fn set_curseforge_api_key(&mut self, plain: &str) -> Result<()> {
        self.curseforge_api_key = if plain.trim().is_empty() { String::new() } else { seal_curseforge_key(plain)? };
        Ok(())
    }

    /// Opens the configured CurseForge key. Empty means none.
    pub fn curseforge_key(&self) -> Result<String> {
        unseal_curseforge_key(&self.curseforge_api_key)
    }

    /// Read-modify-write of the shared file.
    pub fn update<R>(paths: &DataPaths, f: impl FnOnce(&mut Self) -> R) -> Result<R> {
        json_store::update(&paths.minecraft(), |prefs| {
            let out = f(prefs);
            Ok(out)
        })
    }
}

/// Seals a CurseForge key for `MinecraftPrefs::curseforge_api_key`.
pub fn seal_curseforge_key(plain: &str) -> Result<String> {
    use base64::Engine;
    let bytes = heronite_platform::secret::protect(plain.trim().as_bytes())?;
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// Opens the sealed CurseForge key. Empty input is no key.
pub fn unseal_curseforge_key(sealed: &str) -> Result<String> {
    use base64::Engine;
    if sealed.is_empty() {
        return Ok(String::new());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(sealed)
        .map_err(|e| anyhow::anyhow!("the sealed CurseForge key does not decode: {e}"))?;
    let plain = heronite_platform::secret::unprotect(&bytes)?;
    String::from_utf8(plain).map_err(|e| anyhow::anyhow!("the sealed CurseForge key is not text: {e}"))
}

/// The user took an instance's entry out of the Collection.
pub fn mark_removed(paths: &DataPaths, app_name: &str) -> Result<()> {
    json_store::update_if_changed::<MinecraftPrefs, _>(&paths.minecraft(), |prefs| {
        prefs.removed.insert(app_name.to_string());
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefs_round_trip_and_keep_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        assert_eq!(MinecraftPrefs::load(&paths), MinecraftPrefs::default());
        std::fs::create_dir_all(paths.minecraft().parent().unwrap()).unwrap();
        std::fs::write(paths.minecraft(), r#"{"selectedAccount":"abc","defaultMinMemoryMb":1024,"keepLauncherOpen":false,"future":1}"#)
            .unwrap();
        let prefs = MinecraftPrefs::load(&paths);
        assert_eq!(prefs.selected_account.as_deref(), Some("abc"));
        assert_eq!(prefs.default_min_memory_mb, 1024);
        assert!(!prefs.keep_launcher_open);
        assert_eq!(prefs.default_max_memory_mb, 4096);
        assert!(prefs.ask_before_installing_java);
        prefs.save(&paths).unwrap();
        let text = std::fs::read_to_string(paths.minecraft()).unwrap();
        assert!(text.contains("\"future\": 1"), "{text}");
    }
}
