//! One Minecraft instance and its `instance.json`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::Root;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Loader {
    #[default]
    None,
    Fabric,
    Quilt,
    Forge,
    NeoForge,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    #[default]
    Manual,
    Modrinth {
        project_id: String,
        version_id: Option<String>,
    },
    CurseForge {
        project_id: u64,
        file_id: Option<u64>,
    },
    Technic {
        slug: String,
    },
    Imported,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Instance {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub icon: String,
    /// Cover image address: a remote URL or a path on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    #[serde(default, rename = "mc_version")]
    pub mc_version: String,
    #[serde(default)]
    pub loader: Loader,
    #[serde(default)]
    pub loader_version: Option<String>,
    #[serde(default)]
    pub java_override: Option<PathBuf>,
    #[serde(default)]
    pub min_memory_mb: u32,
    #[serde(default)]
    pub max_memory_mb: u32,
    #[serde(default)]
    pub extra_jvm_args: Vec<String>,
    #[serde(default)]
    pub extra_game_args: Vec<String>,
    #[serde(default)]
    pub env_vars: Vec<(String, String)>,
    #[serde(default)]
    pub window_size: Option<(u32, u32)>,
    #[serde(default)]
    pub fullscreen: bool,
    #[serde(default)]
    pub pre_launch_command: Option<String>,
    #[serde(default)]
    pub post_exit_command: Option<String>,
    #[serde(default)]
    pub wrapper_command: Option<String>,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub last_played_at: Option<u64>,
    #[serde(default)]
    pub total_played_seconds: u64,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub source: Source,
}

impl Instance {
    pub fn new(name: impl Into<String>, mc_version: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            id: slug(&name),
            name,
            group: String::new(),
            icon: String::new(),
            cover: None,
            mc_version: mc_version.into(),
            loader: Loader::None,
            loader_version: None,
            java_override: None,
            min_memory_mb: 512,
            max_memory_mb: 4096,
            extra_jvm_args: Vec::new(),
            extra_game_args: Vec::new(),
            env_vars: Vec::new(),
            window_size: None,
            fullscreen: false,
            pre_launch_command: None,
            post_exit_command: None,
            wrapper_command: None,
            created_at: now(),
            last_played_at: None,
            total_played_seconds: 0,
            account_id: None,
            source: Source::Manual,
        }
    }

    /// `<instance>/minecraft`, the game directory like Prism's `.minecraft`.
    pub fn game_dir(&self, root: &Root) -> PathBuf {
        root.instance_dir(&self.id).join("minecraft")
    }

    pub fn file(&self, root: &Root) -> PathBuf {
        root.instance_dir(&self.id).join("instance.json")
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Lowercase ASCII slug for folder names.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn unique_id(root: &Root, wanted: &str) -> String {
    let base = if wanted.is_empty() { "instance".to_string() } else { wanted.to_string() };
    for n in 1.. {
        let id = if n == 1 { base.clone() } else { format!("{base}-{n}") };
        if !root.instance_dir(&id).exists() {
            return id;
        }
    }
    unreachable!()
}

/// Creates the instance folder and writes `instance.json`. A clashing id gets
/// a numeric suffix.
pub fn create(root: &Root, instance: &Instance) -> Result<Instance, String> {
    let mut instance = instance.clone();
    instance.id = unique_id(root, &slug(&instance.id));
    save(root, &instance)?;
    fs::create_dir_all(instance.game_dir(root)).map_err(|e| format!("could not write {}: {e}", instance.game_dir(root).display()))?;
    Ok(instance)
}

pub fn save(root: &Root, instance: &Instance) -> Result<(), String> {
    let file = instance.file(root);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
    }
    let bytes = serde_json::to_vec_pretty(instance).map_err(|e| e.to_string())?;
    heronite_data::temps::write_atomic(&file, &bytes, None).map_err(|e| format!("could not write {}: {e}", file.display()))
}

pub fn load(root: &Root, id: &str) -> Result<Instance, String> {
    let file = root.instance_dir(id).join("instance.json");
    let text = fs::read_to_string(&file).map_err(|e| format!("could not read {}: {e}", file.display()))?;
    let mut instance: Instance = serde_json::from_str(&text).map_err(|e| format!("{} is corrupt: {e}", file.display()))?;
    instance.id = id.to_string();
    Ok(instance)
}

/// Every instance folder with a readable `instance.json`, by name.
pub fn list(root: &Root) -> Result<Vec<Instance>, String> {
    let dir = root.instances_dir();
    let mut out = Vec::new();
    if dir.is_dir() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("could not read {}: {e}", dir.display()))?.flatten() {
            if entry.path().is_dir() {
                if let Some(id) = entry.file_name().to_str() {
                    if let Ok(instance) = load(root, id) {
                        out.push(instance);
                    }
                }
            }
        }
    }
    out.sort_by_key(|i| i.name.to_lowercase());
    Ok(out)
}

pub fn rename(root: &Root, id: &str, name: &str) -> Result<Instance, String> {
    let mut instance = load(root, id)?;
    instance.name = name.to_string();
    save(root, &instance)?;
    Ok(instance)
}

/// Copies the whole instance folder, including saves and settings, under a free id.
pub fn copy(root: &Root, id: &str, new_name: &str) -> Result<Instance, String> {
    let original = load(root, id)?;
    let mut copy = original.clone();
    copy.name = new_name.to_string();
    copy.id = unique_id(root, &slug(new_name));
    copy.created_at = now();
    copy.last_played_at = None;
    copy.total_played_seconds = 0;
    copy_dir(&root.instance_dir(id), &root.instance_dir(&copy.id))?;
    save(root, &copy)?;
    Ok(copy)
}

pub fn delete(root: &Root, id: &str) -> Result<(), String> {
    let dir = root.instance_dir(id);
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| format!("could not remove {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// Counts a finished play session on the instance.
pub fn note_played(root: &Root, id: &str, elapsed_seconds: u64) -> Result<(), String> {
    let mut instance = load(root, id)?;
    instance.last_played_at = Some(now());
    instance.total_played_seconds = instance.total_played_seconds.saturating_add(elapsed_seconds);
    save(root, &instance)
}

fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|e| format!("could not write {}: {e}", to.display()))?;
    for entry in fs::read_dir(from).map_err(|e| format!("could not read {}: {e}", from.display()))?.flatten() {
        let source = entry.path();
        let dest = to.join(entry.file_name());
        if source.is_dir() {
            copy_dir(&source, &dest)?;
        } else {
            fs::copy(&source, &dest).map_err(|e| format!("could not copy {}: {e}", source.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_safe() {
        assert_eq!(slug("My World 1.20"), "my-world-1-20");
        assert_eq!(slug("  "), "");
        assert_eq!(slug("déjà Vu"), "d-j-vu");
    }

    #[test]
    fn instances_create_list_copy_rename_delete() {
        let t = tempfile::tempdir().unwrap();
        let root = Root::at(t.path());
        let mut first = Instance::new("Survival", "1.21.4");
        first.window_size = Some((854, 480));
        first.env_vars.push(("A".into(), "B".into()));
        let first = create(&root, &first).unwrap();
        assert_eq!(first.id, "survival");
        fs::write(first.game_dir(&root).join("options.txt"), "x").unwrap();
        let second = create(&root, &Instance::new("Survival", "1.21.4")).unwrap();
        assert_eq!(second.id, "survival-2");
        assert_eq!(list(&root).unwrap().len(), 2);
        let renamed = rename(&root, &first.id, "Hardcore").unwrap();
        assert_eq!(renamed.name, "Hardcore");
        let copied = copy(&root, &first.id, "Copy of Hardcore").unwrap();
        assert!(copied.game_dir(&root).join("options.txt").is_file());
        assert_eq!(copied.total_played_seconds, 0);
        delete(&root, &first.id).unwrap();
        assert!(load(&root, &first.id).is_err());
    }

    #[test]
    fn note_played_counts_the_session() {
        let t = tempfile::tempdir().unwrap();
        let root = Root::at(t.path());
        let first = create(&root, &Instance::new("One", "1.21.4")).unwrap();
        note_played(&root, &first.id, 125).unwrap();
        let loaded = load(&root, &first.id).unwrap();
        assert_eq!(loaded.total_played_seconds, 125);
        assert!(loaded.last_played_at.is_some());
    }
}
