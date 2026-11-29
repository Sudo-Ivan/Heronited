//! Content installed inside an instance: mods, resource packs and shaders,
//! their jar metadata, hashes, enable state and provider provenance.

use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::instance::Instance;
use crate::Root;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum ContentKind {
    Mod,
    ResourcePack,
    ShaderPack,
    DataPack,
}

impl ContentKind {
    pub fn folder(self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::ResourcePack => "resourcepacks",
            Self::ShaderPack => "shaderpacks",
            Self::DataPack => "datapacks",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContentItem {
    pub kind: ContentKind,
    pub file_name: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub id: Option<String>,
    pub name: Option<String>,
    pub version: Option<String>,
    pub description: Option<String>,
    pub authors: Vec<String>,
    pub loader: Option<String>,
    pub icon: Option<String>,
    pub dependencies: Vec<String>,
    /// Provider namespace from heronited-content.json, when this file was installed by one.
    pub provider: Option<String>,
    /// Provider project id from heronited-content.json, when known.
    pub project_id: Option<String>,
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
}

impl ContentItem {
    pub fn display_name(&self) -> &str {
        self.name.as_deref().or(self.id.as_deref()).unwrap_or(&self.file_name)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledContent {
    pub files: Vec<InstalledFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledFile {
    pub path: String,
    pub provider: String,
    pub project_id: String,
    pub version_id: String,
    pub file_id: Option<u64>,
    pub sha1: String,
    pub sha512: String,
    pub required_by: Vec<String>,
    /// True when a modpack installer owns this file. Provider installs the
    /// user requested directly keep this false and survive pack updates.
    #[serde(default)]
    pub pack_managed: bool,
}

pub fn installed_file(root: &Root, instance: &Instance) -> PathBuf {
    root.instance_dir(&instance.id).join("heronited-content.json")
}

pub fn load_installed(root: &Root, instance: &Instance) -> InstalledContent {
    let file = installed_file(root, instance);
    fs::read_to_string(file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_installed(root: &Root, instance: &Instance, installed: &InstalledContent) -> Result<(), String> {
    let file = installed_file(root, instance);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
    }
    heronite_data::temps::write_atomic(&file, serde_json::to_vec_pretty(installed).map_err(|e| e.to_string())?.as_slice(), None)
        .map_err(|e| format!("could not write {}: {e}", file.display()))
}

#[derive(Default, Serialize, Deserialize)]
struct HashCache {
    entries: HashMap<String, CachedHash>,
}

#[derive(Serialize, Deserialize)]
struct CachedHash {
    size: u64,
    mtime: u64,
    sha1: String,
    sha512: String,
}

fn cache_file(root: &Root, instance: &Instance) -> PathBuf {
    root.instance_dir(&instance.id).join("content-cache.json")
}

fn mtime(path: &Path) -> u64 {
    path.metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos().min(u64::MAX as u128) as u64)
}

fn hashes(root: &Root, instance: &Instance, path: &Path) -> Result<(String, String), String> {
    let meta = fs::metadata(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let key = path.to_string_lossy().into_owned();
    let mt = mtime(path);
    let cache_path = cache_file(root, instance);
    let mut cache: HashCache = fs::read_to_string(&cache_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    if let Some(c) = cache.entries.get(&key) {
        if c.size == meta.len() && c.mtime == mt {
            return Ok((c.sha1.clone(), c.sha512.clone()));
        }
    }
    let bytes = fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let sha1 = sha1_smol::Sha1::from(&bytes).digest().to_string();
    let sha512: String = sha2::Sha512::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    cache.entries.insert(key, CachedHash { size: meta.len(), mtime: mt, sha1: sha1.clone(), sha512: sha512.clone() });
    if let Ok(json) = serde_json::to_vec_pretty(&cache) {
        let _ = heronite_data::temps::write_atomic(&cache_path, &json, None);
    }
    Ok((sha1, sha512))
}

fn read_zip_text(path: &Path, names: &[&str]) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    for name in names {
        if let Ok(mut entry) = zip.by_name(name) {
            let mut text = String::new();
            if entry.read_to_string(&mut text).is_ok() {
                return Some(text);
            }
        }
    }
    None
}

pub fn icon_bytes(path: &Path, icon_name: &str) -> Option<Vec<u8>> {
    if icon_name.is_empty() || icon_name.contains("..") {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut zip = zip::ZipArchive::new(file).ok()?;
    let mut entry = zip.by_name(icon_name).ok()?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[derive(Default)]
struct Meta {
    id: Option<String>,
    name: Option<String>,
    version: Option<String>,
    description: Option<String>,
    authors: Vec<String>,
    loader: Option<String>,
    icon: Option<String>,
    dependencies: Vec<String>,
}

fn fabric_meta(text: &str, quilt: bool) -> Meta {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return Meta::default() };
    let authors = v
        .get("contact")
        .and_then(|c| c.get("authors"))
        .or_else(|| v.get("authors"))
        .and_then(serde_json::Value::as_array)
        .map(|a| a.iter().map(|v| v.as_str().unwrap_or_default().to_string()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let deps = v
        .get("depends")
        .and_then(serde_json::Value::as_object)
        .map(|o| o.keys().filter(|k| !k.starts_with("minecraft") && !k.starts_with("fabricloader")).cloned().collect())
        .unwrap_or_default();
    Meta {
        id: v.get("id").and_then(serde_json::Value::as_str).map(str::to_string),
        name: v.get("name").and_then(serde_json::Value::as_str).map(str::to_string),
        version: v.get("version").and_then(serde_json::Value::as_str).map(str::to_string),
        description: v.get("description").and_then(serde_json::Value::as_str).map(str::to_string),
        authors,
        loader: Some(if quilt { "quilt" } else { "fabric" }.into()),
        icon: v.get("icon").and_then(serde_json::Value::as_str).map(str::to_string),
        dependencies: deps,
    }
}

fn quilt_meta(text: &str) -> Meta {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return Meta::default() };
    let loader = v.get("quilt_loader").cloned().unwrap_or(v);
    let metadata = loader.get("metadata").cloned().unwrap_or_default();
    let authors =
        metadata.get("contributors").and_then(serde_json::Value::as_object).map(|o| o.keys().cloned().collect()).unwrap_or_default();
    let dependencies = loader
        .get("depends")
        .and_then(serde_json::Value::as_array)
        .map(|a| a.iter().filter_map(|d| d.get("id").and_then(serde_json::Value::as_str).map(str::to_string)).collect())
        .unwrap_or_default();
    Meta {
        id: loader.get("id").and_then(serde_json::Value::as_str).map(str::to_string),
        name: metadata.get("name").and_then(serde_json::Value::as_str).map(str::to_string),
        version: loader.get("version").and_then(serde_json::Value::as_str).map(str::to_string),
        description: metadata.get("description").and_then(serde_json::Value::as_str).map(str::to_string),
        authors,
        loader: Some("quilt".into()),
        icon: metadata.get("icon").and_then(serde_json::Value::as_str).map(str::to_string),
        dependencies,
    }
}

fn forge_meta(text: &str) -> Meta {
    let Ok(table) = text.parse::<toml::Table>() else { return Meta::default() };
    let first = table.get("mods").and_then(toml::Value::as_array).and_then(|a| a.first());
    let mut meta = Meta::default();
    if let Some(m) = first {
        meta.id = m.get("modId").and_then(toml::Value::as_str).map(str::to_string);
        meta.name = m.get("displayName").and_then(toml::Value::as_str).map(str::to_string);
        meta.version = m.get("version").and_then(toml::Value::as_str).map(str::to_string);
        meta.description = m.get("description").and_then(toml::Value::as_str).map(str::to_string);
        meta.authors = m.get("authors").and_then(toml::Value::as_str).map(|s| vec![s.to_string()]).unwrap_or_default();
    }
    if let Some(dependencies) = table.get("dependencies").and_then(toml::Value::as_table) {
        meta.dependencies = dependencies
            .values()
            .filter_map(toml::Value::as_array)
            .flatten()
            .filter(|dep| dep.get("mandatory").and_then(toml::Value::as_bool).unwrap_or(false))
            .filter_map(|dep| dep.get("modId").and_then(toml::Value::as_str))
            .filter(|id| !matches!(*id, "minecraft" | "forge" | "neoforge"))
            .map(str::to_string)
            .collect();
    }
    meta.loader = Some("forge".into());
    meta.icon = first.and_then(|m| m.get("logoFile")).and_then(toml::Value::as_str).map(str::to_string);
    meta
}

fn legacy_meta(text: &str) -> Meta {
    let text = text.trim().trim_start_matches('\u{feff}');
    let value = if text.starts_with('[') {
        serde_json::from_str::<serde_json::Value>(text).ok().and_then(|v| v.as_array().and_then(|a| a.first().cloned()))
    } else {
        serde_json::from_str::<serde_json::Value>(text).ok()
    };
    let Some(v) = value else { return Meta::default() };
    Meta {
        id: v.get("modid").or(v.get("id")).and_then(serde_json::Value::as_str).map(str::to_string),
        name: v.get("name").and_then(serde_json::Value::as_str).map(str::to_string),
        version: v.get("version").and_then(serde_json::Value::as_str).map(str::to_string),
        description: v.get("description").and_then(serde_json::Value::as_str).map(str::to_string),
        authors: v
            .get("authorList")
            .or(v.get("authors"))
            .and_then(serde_json::Value::as_array)
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default(),
        loader: Some("legacy-forge".into()),
        icon: v.get("logoFile").and_then(serde_json::Value::as_str).map(str::to_string),
        dependencies: Vec::new(),
    }
}

fn metadata(path: &Path) -> Meta {
    if let Some(text) = read_zip_text(path, &["fabric.mod.json"]) {
        return fabric_meta(&text, false);
    }
    if let Some(text) = read_zip_text(path, &["quilt.mod.json"]) {
        return quilt_meta(&text);
    }
    if let Some(text) = read_zip_text(path, &["META-INF/neoforge.mods.toml"]) {
        let mut meta = forge_meta(&text);
        meta.loader = Some("neoforge".into());
        return meta;
    }
    if let Some(text) = read_zip_text(path, &["META-INF/mods.toml"]) {
        return forge_meta(&text);
    }
    if let Some(text) = read_zip_text(path, &["mcmod.info"]) {
        return legacy_meta(&text);
    }
    Meta::default()
}

fn enabled_name(name: &str) -> (String, bool) {
    if let Some(base) = name.strip_suffix(".disabled") {
        (base.to_string(), false)
    } else {
        (name.to_string(), true)
    }
}

fn scan_dir(root: &Root, instance: &Instance, game_dir: &Path, kind: ContentKind, out: &mut Vec<ContentItem>) -> Result<(), String> {
    let dir = game_dir.join(kind.folder());
    if !dir.is_dir() {
        return Ok(());
    }
    let installed = load_installed(root, instance);
    for entry in fs::read_dir(&dir).map_err(|e| format!("could not read {}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if !path.is_file() {
            continue;
        }
        let raw_name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        let lower = raw_name.to_lowercase();
        let accepted = if kind == ContentKind::Mod {
            lower.ends_with(".jar") || lower.ends_with(".jar.disabled")
        } else {
            lower.ends_with(".zip") || lower.ends_with(".zip.disabled") || lower.ends_with(".jar") || lower.ends_with(".jar.disabled")
        };
        if !accepted {
            continue;
        }
        let (file_name, enabled) = enabled_name(&raw_name);
        let meta = if kind == ContentKind::Mod { metadata(&path) } else { Meta::default() };
        let (sha1, sha512) = hashes(root, instance, &path)?;
        let rel = relative_content_path(root, instance, &path);
        let record = installed.files.iter().find(|f| f.path == rel || (!sha512.is_empty() && f.sha512 == sha512));
        out.push(ContentItem {
            kind,
            file_name,
            path: path.clone(),
            enabled,
            id: meta.id,
            name: meta.name,
            version: meta.version,
            description: meta.description,
            authors: meta.authors,
            loader: meta.loader,
            icon: meta.icon,
            dependencies: meta.dependencies,
            provider: record.map(|f| f.provider.clone()),
            project_id: record.map(|f| f.project_id.clone()),
            sha1,
            sha512,
            size: fs::metadata(&path).map(|m| m.len()).unwrap_or(0),
        });
    }
    out.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    Ok(())
}

/// Scans the instance content folders. Missing folders are empty.
pub fn scan(root: &Root, instance: &Instance) -> Result<Vec<ContentItem>, String> {
    let game = instance.game_dir(root);
    let mut out = Vec::new();
    for kind in [ContentKind::Mod, ContentKind::ResourcePack, ContentKind::ShaderPack] {
        scan_dir(root, instance, &game, kind, &mut out)?;
    }
    Ok(out)
}

pub fn set_enabled(item: &ContentItem, enabled: bool) -> Result<PathBuf, String> {
    if item.enabled == enabled {
        return Ok(item.path.clone());
    }
    let name = item.path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let new_name = if enabled { name.strip_suffix(".disabled").unwrap_or(name).to_string() } else { format!("{name}.disabled") };
    let dest = item.path.with_file_name(new_name);
    if dest.exists() {
        return Err(format!("{} already exists", dest.display()));
    }
    fs::rename(&item.path, &dest).map_err(|e| format!("could not rename {}: {e}", item.path.display()))?;
    Ok(dest)
}

/// Renames a file's enabled state and keeps its provider record pointed at the new path.
pub fn set_enabled_tracked(root: &Root, instance: &Instance, item: &ContentItem, enabled: bool) -> Result<PathBuf, String> {
    let old_rel = relative_content_path(root, instance, &item.path);
    let dest = set_enabled(item, enabled)?;
    let new_rel = relative_content_path(root, instance, &dest);
    if old_rel != new_rel {
        let mut installed = load_installed(root, instance);
        let mut changed = false;
        for file in &mut installed.files {
            if file.path == old_rel {
                file.path = new_rel.clone();
                changed = true;
            }
        }
        if changed {
            save_installed(root, instance, &installed)?;
        }
    }
    Ok(dest)
}

pub fn remove(item: &ContentItem) -> Result<(), String> {
    fs::remove_file(&item.path).map_err(|e| format!("could not remove {}: {e}", item.path.display()))
}

fn relative_content_path(root: &Root, instance: &Instance, path: &Path) -> String {
    path.strip_prefix(instance.game_dir(root)).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// Drops the provider record of a file without deleting anything.
pub fn forget_file(root: &Root, instance: &Instance, path: &Path) -> Result<(), String> {
    let rel = relative_content_path(root, instance, path);
    let mut installed = load_installed(root, instance);
    installed.files.retain(|f| f.path != rel);
    save_installed(root, instance, &installed)
}

/// Removes one file and its provider record without touching dependencies.
pub fn remove_tracked(root: &Root, instance: &Instance, item: &ContentItem) -> Result<(), String> {
    let rel = relative_content_path(root, instance, &item.path);
    remove(item)?;
    let mut installed = load_installed(root, instance);
    installed.files.retain(|f| f.path != rel);
    save_installed(root, instance, &installed)
}

/// Removes a tracked file and dependencies that no remaining project needs.
/// Returns every file removed, including the requested file.
pub fn remove_with_dependencies(root: &Root, instance: &Instance, item: &ContentItem) -> Result<Vec<PathBuf>, String> {
    let rel = relative_content_path(root, instance, &item.path);
    let mut installed = load_installed(root, instance);
    let Some(root_record) = installed.files.iter().find(|f| f.path == rel).cloned() else {
        remove(item)?;
        return Ok(vec![item.path.clone()]);
    };
    let mut removed = Vec::new();
    if item.path.exists() {
        remove(item)?;
    }
    removed.push(item.path.clone());
    installed.files.retain(|f| f.path != rel);
    let mut removed_projects = vec![root_record.project_id.clone()];
    let mut index = 0;
    while index < removed_projects.len() {
        let removed_project = removed_projects[index].clone();
        index += 1;
        let mut dependent_paths = Vec::new();
        for file in &mut installed.files {
            if !file.required_by.iter().any(|p| p == &removed_project) {
                continue;
            }
            file.required_by.retain(|p| p != &removed_project);
            if file.required_by.is_empty() {
                dependent_paths.push((file.path.clone(), file.project_id.clone()));
            }
        }
        for (path, project) in dependent_paths {
            let disk = instance.game_dir(root).join(&path);
            if disk.exists() {
                let _ = fs::remove_file(&disk);
            }
            removed.push(disk);
            installed.files.retain(|f| f.path != path);
            if !removed_projects.contains(&project) {
                removed_projects.push(project);
            }
        }
    }
    save_installed(root, instance, &installed)?;
    Ok(removed)
}

pub fn add_file(root: &Root, instance: &Instance, kind: ContentKind, source: &Path) -> Result<PathBuf, String> {
    let name = source.file_name().and_then(|n| n.to_str()).ok_or("the file has no valid name")?;
    if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        return Err("the file name is not valid".into());
    }
    let dir = instance.game_dir(root).join(kind.folder());
    fs::create_dir_all(&dir).map_err(|e| format!("could not write {}: {e}", dir.display()))?;
    let dest = dir.join(name);
    if dest.exists() {
        return Err(format!("{} already exists", dest.display()));
    }
    fs::copy(source, &dest).map_err(|e| format!("could not copy {}: {e}", source.display()))?;
    Ok(dest)
}

fn record_file(
    root: &Root,
    instance: &Instance,
    path: &Path,
    provider: &str,
    project_id: &str,
    version_id: &str,
    file_id: Option<u64>,
    required_by: Vec<String>,
    pack_managed: bool,
) -> Result<(), String> {
    let game = instance.game_dir(root);
    let rel = path.strip_prefix(&game).unwrap_or(path).to_string_lossy().replace('\\', "/");
    let bytes = fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let sha1 = sha1_smol::Sha1::from(&bytes).digest().to_string();
    let sha512: String = sha2::Sha512::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    let mut installed = load_installed(root, instance);
    installed.files.retain(|f| f.path != rel);
    installed.files.push(InstalledFile {
        path: rel,
        provider: provider.into(),
        project_id: project_id.into(),
        version_id: version_id.into(),
        file_id,
        sha1,
        sha512,
        required_by,
        pack_managed,
    });
    save_installed(root, instance, &installed)
}

/// Records provider provenance for one installed file.
pub fn record_installed(
    root: &Root,
    instance: &Instance,
    path: &Path,
    provider: &str,
    project_id: &str,
    version_id: &str,
    file_id: Option<u64>,
) -> Result<(), String> {
    record_file(root, instance, path, provider, project_id, version_id, file_id, Vec::new(), false)
}

/// Records a dependency installed because another project needed it.
pub fn record_dependency(
    root: &Root,
    instance: &Instance,
    path: &Path,
    provider: &str,
    project_id: &str,
    version_id: &str,
    file_id: Option<u64>,
    required_by: Vec<String>,
) -> Result<(), String> {
    record_file(root, instance, path, provider, project_id, version_id, file_id, required_by, false)
}

/// Records provider provenance for a file owned by a modpack installation.
pub fn record_pack_file(
    root: &Root,
    instance: &Instance,
    path: &Path,
    provider: &str,
    project_id: &str,
    version_id: &str,
    file_id: Option<u64>,
) -> Result<(), String> {
    record_file(root, instance, path, provider, project_id, version_id, file_id, Vec::new(), true)
}

/// Adds a dependent project to an installed dependency record. Records with no
/// dependents are user-owned direct installs and are left that way. Returns
/// false when no record for the project exists.
pub fn add_required_by(root: &Root, instance: &Instance, provider: &str, project_id: &str, required_by: &str) -> Result<bool, String> {
    let mut installed = load_installed(root, instance);
    let mut changed = false;
    for file in installed.files.iter_mut().filter(|f| f.provider == provider && f.project_id == project_id) {
        if file.required_by.is_empty() {
            changed = true;
            continue;
        }
        if !file.required_by.iter().any(|p| p == required_by) {
            file.required_by.push(required_by.into());
        }
        changed = true;
    }
    if changed {
        save_installed(root, instance, &installed)?;
    }
    Ok(changed)
}

/// Project ids already installed for one provider.
pub fn installed_project_ids(root: &Root, instance: &Instance, provider: &str) -> std::collections::HashSet<String> {
    load_installed(root, instance).files.into_iter().filter(|f| f.provider == provider).map(|f| f.project_id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn jar(path: &Path, name: &str, text: &str) {
        let file = fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn scans_fabric_metadata_hashes_and_enable_state() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let instance = Instance::new("Test", "1.21.4");
        let mods = instance.game_dir(&root).join("mods");
        fs::create_dir_all(&mods).unwrap();
        jar(
            &mods.join("sodium.jar"),
            "fabric.mod.json",
            r#"{"id":"sodium","name":"Sodium","version":"1.0","authors":["me"],"depends":{"fabric-api":"*"}}"#,
        );
        let scanned = scan(&root, &instance).unwrap();
        record_installed(&root, &instance, &scanned[0].path, "modrinth", "sodium", "v1", None).unwrap();
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].id.as_deref(), Some("sodium"));
        assert_eq!(scanned[0].dependencies, vec!["fabric-api"]);
        assert_eq!(scanned[0].sha1.len(), 40);
        assert_eq!(scanned[0].sha512.len(), 128);
        let disabled = set_enabled_tracked(&root, &instance, &scanned[0], false).unwrap();
        assert!(disabled.to_string_lossy().ends_with(".disabled"));
        assert!(!scan(&root, &instance).unwrap()[0].enabled);
        assert_eq!(load_installed(&root, &instance).files[0].path, "mods/sodium.jar.disabled");
        let enabled = set_enabled_tracked(&root, &instance, &scan(&root, &instance).unwrap()[0], true).unwrap();
        assert!(enabled.ends_with("sodium.jar"));
        assert_eq!(load_installed(&root, &instance).files[0].path, "mods/sodium.jar");
    }

    #[test]
    fn icon_bytes_are_read_lazily_from_the_jar() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("icon.jar");
        let file = fs::File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(br#"{"id":"iconed","icon":"assets/icon.png"}"#).unwrap();
        zip.start_file("assets/icon.png", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"png").unwrap();
        zip.finish().unwrap();
        assert_eq!(metadata(&path).icon.as_deref(), Some("assets/icon.png"));
        assert_eq!(icon_bytes(&path, "assets/icon.png"), Some(b"png".to_vec()));
        assert_eq!(icon_bytes(&path, "../icon.png"), None);
    }

    #[test]
    fn installed_records_distinguish_dependencies_and_pack_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let instance = Instance::new("Test", "1.21.4");
        let file = instance.game_dir(&root).join("mods/dep.jar");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "dep").unwrap();
        record_dependency(&root, &instance, &file, "modrinth", "dep", "v1", None, vec!["root".into()]).unwrap();
        let loaded = load_installed(&root, &instance);
        assert_eq!(loaded.files[0].required_by, vec!["root"]);
        assert!(!loaded.files[0].pack_managed);
        record_pack_file(&root, &instance, &file, "modrinth", "dep", "v1", None).unwrap();
        assert!(load_installed(&root, &instance).files[0].pack_managed);
        assert!(installed_project_ids(&root, &instance, "modrinth").contains("dep"));
    }

    #[test]
    fn removing_a_project_removes_orphaned_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let instance = Instance::new("Test", "1.21.4");
        let mods = instance.game_dir(&root).join("mods");
        fs::create_dir_all(&mods).unwrap();
        let root_file = mods.join("root.jar");
        let dep_file = mods.join("dep.jar");
        let direct_file = mods.join("direct.jar");
        let other_file = mods.join("other.jar");
        let shared_file = mods.join("shared.jar");
        for file in [&root_file, &dep_file, &direct_file, &other_file, &shared_file] {
            fs::write(file, "x").unwrap();
        }
        record_installed(&root, &instance, &root_file, "modrinth", "root", "v1", None).unwrap();
        record_dependency(&root, &instance, &dep_file, "modrinth", "dep", "v1", None, vec!["root".into()]).unwrap();
        record_installed(&root, &instance, &direct_file, "modrinth", "direct", "v1", None).unwrap();
        record_installed(&root, &instance, &other_file, "modrinth", "other", "v1", None).unwrap();
        record_dependency(&root, &instance, &shared_file, "modrinth", "shared", "v1", None, vec!["root".into(), "other".into()]).unwrap();
        let item = ContentItem {
            kind: ContentKind::Mod,
            file_name: "root.jar".into(),
            path: root_file.clone(),
            enabled: true,
            id: None,
            name: None,
            version: None,
            description: None,
            authors: Vec::new(),
            loader: None,
            icon: None,
            dependencies: Vec::new(),
            provider: None,
            project_id: None,
            sha1: String::new(),
            sha512: String::new(),
            size: 1,
        };
        let removed = remove_with_dependencies(&root, &instance, &item).unwrap();
        assert_eq!(removed.len(), 2);
        assert!(!dep_file.exists());
        assert!(shared_file.exists());
        assert!(direct_file.exists());
        assert!(installed_project_ids(&root, &instance, "modrinth").contains("direct"));
    }

    #[test]
    fn parses_forge_and_legacy_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("forge.jar");
        jar(
            &path,
            "META-INF/mods.toml",
            r#"[[mods]]
modId="example"
displayName="Example"
version="1.2"
[[dependencies.example]]
modId="jei"
mandatory=true
"#,
        );
        assert_eq!(metadata(&path).id.as_deref(), Some("example"));
        assert_eq!(metadata(&path).dependencies, vec!["jei"]);
        let legacy = dir.path().join("legacy.jar");
        jar(&legacy, "mcmod.info", r#"[{"modid":"old","name":"Old","version":"1"}]"#);
        assert_eq!(metadata(&legacy).name.as_deref(), Some("Old"));
        let neo = dir.path().join("neo.jar");
        jar(
            &neo,
            "META-INF/neoforge.mods.toml",
            r#"[[mods]]
modId="neo"
"#,
        );
        assert_eq!(metadata(&neo).loader.as_deref(), Some("neoforge"));
    }
}
