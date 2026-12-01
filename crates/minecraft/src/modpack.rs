//! Modpack import, export, update planning and paste-URL resolution.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::instance::{Instance, Loader, Source};
use crate::{Progress, Root};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackDownload {
    pub path: String,
    pub url: String,
    pub sha1: Option<String>,
    pub sha512: Option<String>,
    pub size: u64,
    pub required: bool,
    /// Provider project that owns this file when the index or API exposes it.
    pub provider_project_id: Option<String>,
    /// Provider version that owns this file when known.
    pub provider_version_id: Option<String>,
    /// Provider file id when the provider has one (CurseForge does).
    pub provider_file_id: Option<u64>,
    /// Additional download URLs from the pack index, tried in order after `url`.
    pub mirrors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedDownload {
    pub path: String,
    pub project_id: String,
    pub file_id: String,
    pub page_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideSource {
    pub archive: PathBuf,
    pub prefix: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImportPlan {
    pub name: String,
    pub mc_version: String,
    pub loader: Loader,
    pub loader_version: Option<String>,
    /// Provider artwork for the pack, when the source exposes it.
    pub cover_url: Option<String>,
    pub source: Source,
    pub files_to_download: Vec<PackDownload>,
    pub blocked: Vec<BlockedDownload>,
    pub overrides: Vec<OverrideSource>,
    pub memory_mb: Option<u32>,
    pub java_args: Vec<String>,
}

impl ImportPlan {
    pub fn instance(&self, id: String) -> Instance {
        let mut instance = Instance::new(&self.name, &self.mc_version);
        instance.id = id;
        instance.loader = self.loader;
        instance.loader_version = self.loader_version.clone();
        instance.cover = self.cover_url.clone();
        instance.source = self.source.clone();
        if let Some(memory) = self.memory_mb {
            instance.max_memory_mb = memory;
            instance.min_memory_mb = instance.min_memory_mb.min(memory);
        }
        instance.extra_jvm_args = self.java_args.clone();
        instance
    }
}

fn safe_relative(path: &str) -> Result<String, String> {
    let path = path.replace('\\', "/");
    if path.starts_with('/')
        || path.as_bytes().get(1) == Some(&b'/')
        || path.as_bytes().get(1) == Some(&b':')
        || path.split('/').any(|p| p == ".." || p.contains(':'))
    {
        return Err(format!("the modpack contains an unsafe path: {path}"));
    }
    Ok(path)
}

fn read_zip_text(path: &Path, names: &[&str]) -> Result<Option<String>, String> {
    let file = fs::File::open(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("{} is not a zip: {e}", path.display()))?;
    for name in names {
        if let Ok(mut entry) = zip.by_name(name) {
            let mut text = String::new();
            entry.read_to_string(&mut text).map_err(|e| format!("could not read {name}: {e}"))?;
            return Ok(Some(text));
        }
    }
    Ok(None)
}

#[derive(Debug, Deserialize)]
struct MrIndex {
    #[serde(default, rename = "formatVersion")]
    format_version: u32,
    #[serde(default)]
    game: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    dependencies: HashMap<String, String>,
    #[serde(default)]
    files: Vec<MrFile>,
}

#[derive(Debug, Deserialize)]
struct MrFile {
    path: String,
    #[serde(default)]
    hashes: HashMap<String, String>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    env: Option<HashMap<String, String>>,
    #[serde(default)]
    file_size: u64,
}

/// Extracts Modrinth project and version ids from a CDN download URL.
pub fn modrinth_download_ids(url: &str) -> (Option<String>, Option<String>) {
    let no_query = url.split(['?', '#']).next().unwrap_or(url);
    let parts: Vec<&str> = no_query.split('/').collect();
    let project = parts.windows(2).find(|w| w[0] == "data").and_then(|w| w.get(1)).map(|s| (*s).to_string());
    let version = parts.windows(2).find(|w| w[0] == "versions").and_then(|w| w.get(1)).map(|s| (*s).to_string());
    (project, version)
}

/// Parses a Modrinth mrpack index. Network resolution is not part of planning.
pub fn plan_mrpack(path: &Path) -> Result<ImportPlan, String> {
    let text = read_zip_text(path, &["modrinth.index.json"])?.ok_or("the mrpack has no modrinth.index.json")?;
    let index: MrIndex = serde_json::from_str(&text).map_err(|e| format!("the mrpack index is invalid: {e}"))?;
    if index.format_version != 1 || index.game != "minecraft" {
        return Err("the mrpack is not a formatVersion 1 Minecraft pack".into());
    }
    let mc_version = index.dependencies.get("minecraft").cloned().ok_or("the mrpack does not name its Minecraft version")?;
    let mut loader = Loader::None;
    let mut loader_version = None;
    for (key, value) in &index.dependencies {
        let found = match key.as_str() {
            "fabric-loader" => Some(Loader::Fabric),
            "quilt-loader" => Some(Loader::Quilt),
            "forge" => Some(Loader::Forge),
            "neoforge" | "neo-forge" => Some(Loader::NeoForge),
            _ => None,
        };
        if let Some(found) = found {
            loader = found;
            loader_version = Some(value.clone());
        }
    }
    let mut files = Vec::new();
    for file in &index.files {
        if file.env.as_ref().and_then(|e| e.get("client")).is_some_and(|v| v == "unsupported") {
            continue;
        }
        let rel = safe_relative(&file.path)?;
        let Some(url) = file.downloads.first() else { continue };
        let (provider_project_id, provider_version_id) = modrinth_download_ids(url);
        files.push(PackDownload {
            path: rel,
            url: url.clone(),
            sha1: file.hashes.get("sha1").cloned(),
            sha512: file.hashes.get("sha512").cloned(),
            size: file.file_size,
            required: true,
            provider_project_id,
            provider_version_id,
            provider_file_id: None,
            mirrors: file.downloads.iter().skip(1).cloned().collect(),
        });
    }
    let mut overrides = Vec::new();
    for prefix in ["overrides/", "client-overrides/"] {
        if zip_has_prefix(path, prefix)? {
            overrides.push(OverrideSource { archive: path.to_path_buf(), prefix: prefix.into() });
        }
    }
    Ok(ImportPlan {
        name: index.name,
        mc_version,
        loader,
        loader_version,
        cover_url: None,
        source: Source::Imported,
        files_to_download: files,
        blocked: Vec::new(),
        overrides,
        memory_mb: None,
        java_args: Vec::new(),
    })
}

fn zip_has_prefix(path: &Path, prefix: &str) -> Result<bool, String> {
    let file = fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        if zip.by_index(i).map_err(|e| e.to_string())?.name().map_err(|e| e.to_string())?.starts_with(prefix) {
            return Ok(true);
        }
    }
    Ok(false)
}

#[derive(Debug, Deserialize)]
struct CfManifest {
    minecraft: CfMinecraft,
    #[serde(default)]
    name: String,
    #[serde(default)]
    files: Vec<CfFile>,
    #[serde(default)]
    overrides: String,
}

#[derive(Debug, Deserialize)]
struct CfMinecraft {
    version: String,
    #[serde(default, rename = "modLoaders")]
    mod_loaders: Vec<CfLoader>,
}

#[derive(Debug, Deserialize)]
struct CfLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Debug, Deserialize)]
struct CfFile {
    #[serde(rename = "projectID")]
    project_id: u64,
    #[serde(rename = "fileID")]
    file_id: u64,
    #[serde(default)]
    required: bool,
}

/// Parses CurseForge's `forge-47.3.0`, `fabric-0.16.9` and neoforge loader ids.
pub fn parse_curse_loader(id: &str) -> Option<(Loader, String)> {
    let (name, version) = id.split_once('-')?;
    let loader = match name {
        "forge" => Loader::Forge,
        "fabric" => Loader::Fabric,
        "quilt" => Loader::Quilt,
        "neoforge" => Loader::NeoForge,
        _ => return None,
    };
    Some((loader, version.into()))
}

/// Reads a CurseForge manifest. The returned plan records file references as
/// blocked-resolution entries; `resolve_curseforge_plan` turns them into real
/// downloads with the API.
pub fn plan_curseforge_zip(path: &Path) -> Result<ImportPlan, String> {
    let text = read_zip_text(path, &["manifest.json"])?.ok_or("the modpack zip has no manifest.json")?;
    let manifest: CfManifest = serde_json::from_str(&text).map_err(|e| format!("the CurseForge manifest is invalid: {e}"))?;
    let chosen = manifest.minecraft.mod_loaders.iter().find(|l| l.primary).or(manifest.minecraft.mod_loaders.first());
    let (loader, loader_version) = chosen.and_then(|l| parse_curse_loader(&l.id)).unwrap_or((Loader::None, String::new()));
    let prefix = format!("{}/", if manifest.overrides.is_empty() { "overrides" } else { manifest.overrides.as_str() });
    let overrides = if zip_has_prefix(path, &prefix)? { vec![OverrideSource { archive: path.to_path_buf(), prefix }] } else { Vec::new() };
    let blocked = manifest
        .files
        .iter()
        .filter(|f| f.required)
        .map(|f| BlockedDownload {
            path: format!("mods/{}.jar", f.file_id),
            project_id: f.project_id.to_string(),
            file_id: f.file_id.to_string(),
            page_url: String::new(),
        })
        .collect();
    Ok(ImportPlan {
        name: manifest.name,
        mc_version: manifest.minecraft.version,
        loader,
        loader_version: (!loader_version.is_empty()).then_some(loader_version),
        cover_url: None,
        source: Source::Imported,
        files_to_download: Vec::new(),
        blocked,
        overrides,
        memory_mb: None,
        java_args: Vec::new(),
    })
}

#[derive(Debug, Deserialize)]
struct MmcPack {
    #[serde(default)]
    components: Vec<MmcComponent>,
}

#[derive(Debug, Deserialize)]
struct MmcComponent {
    #[serde(default)]
    uid: String,
    #[serde(default)]
    version: String,
    #[serde(default, rename = "cachedVersion")]
    cached_version: String,
}

impl MmcComponent {
    fn version(&self) -> &str {
        if self.version.is_empty() {
            &self.cached_version
        } else {
            &self.version
        }
    }
}

/// Maps a Prism/MultiMC component uid to Heronited's loader model.
pub fn mmc_component(uid: &str, version: &str) -> Option<(Loader, Option<String>)> {
    match uid {
        "net.fabricmc.fabric-loader" => Some((Loader::Fabric, Some(version.into()))),
        "org.quiltmc.quilt-loader" => Some((Loader::Quilt, Some(version.into()))),
        "net.minecraftforge" => Some((Loader::Forge, Some(version.into()))),
        "net.neoforged" => Some((Loader::NeoForge, Some(version.into()))),
        _ => None,
    }
}

fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote = None;
    for c in text.chars() {
        if Some(c) == quote {
            quote = None;
        } else if quote.is_none() && matches!(c, '\'' | '"') {
            quote = Some(c);
        } else if quote.is_none() && c.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn cfg_value(text: &str, key: &str) -> Option<String> {
    text.lines().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == key).map(|(_, v)| v.trim().to_string())
}

/// Imports a Prism/MultiMC/Freesm instance zip. Memory and Java arguments are
/// read from instance.cfg when present.
pub fn plan_prism_zip(path: &Path) -> Result<ImportPlan, String> {
    let pack_text = read_zip_text(path, &["mmc-pack.json"])?.ok_or("the instance zip has no mmc-pack.json")?;
    let cfg = read_zip_text(path, &["instance.cfg"])?.unwrap_or_default();
    let pack: MmcPack = serde_json::from_str(&pack_text).map_err(|e| format!("mmc-pack.json is invalid: {e}"))?;
    let mc_version = pack
        .components
        .iter()
        .find(|c| c.uid == "net.minecraft")
        .map(|c| c.version().to_string())
        .ok_or("mmc-pack.json has no net.minecraft component")?;
    let mut loader = Loader::None;
    let mut loader_version = None;
    for component in &pack.components {
        if let Some((l, v)) = mmc_component(&component.uid, component.version()) {
            loader = l;
            loader_version = v;
        }
    }
    let name =
        cfg_value(&cfg, "name").unwrap_or_else(|| path.file_stem().and_then(|n| n.to_str()).unwrap_or("Imported instance").to_string());
    let memory = cfg_value(&cfg, "MaxMemAlloc").or_else(|| cfg_value(&cfg, "maxMemory")).and_then(|v| v.parse().ok());
    let java_args = cfg_value(&cfg, "JvmArgs").map(|a| split_args(&a)).unwrap_or_default();
    let prefix = if zip_has_prefix(path, ".minecraft/")? { ".minecraft/" } else { "minecraft/" };
    let overrides = if zip_has_prefix(path, prefix)? {
        vec![OverrideSource { archive: path.to_path_buf(), prefix: prefix.into() }]
    } else {
        Vec::new()
    };
    Ok(ImportPlan {
        name,
        mc_version,
        loader,
        loader_version,
        cover_url: None,
        source: Source::Imported,
        files_to_download: Vec::new(),
        blocked: Vec::new(),
        overrides,
        memory_mb: memory,
        java_args,
    })
}

fn checksum<'a>(sha1: Option<&'a str>, sha512: Option<&'a str>) -> crate::fetch::Checksum<'a> {
    if let Some(sha512) = sha512 {
        crate::fetch::Checksum::Sha512(sha512)
    } else if let Some(sha1) = sha1 {
        crate::fetch::Checksum::Sha1(sha1)
    } else {
        crate::fetch::Checksum::None
    }
}

fn override_relative_paths(plan: &ImportPlan) -> Result<BTreeSet<String>, String> {
    let mut out = BTreeSet::new();
    for source in &plan.overrides {
        let file = fs::File::open(&source.archive).map_err(|e| format!("could not read {}: {e}", source.archive.display()))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        for i in 0..zip.len() {
            let entry = zip.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
            if entry.is_dir() || !name.starts_with(&source.prefix) {
                continue;
            }
            let rel = safe_relative(name.strip_prefix(&source.prefix).unwrap_or(&name))?;
            if !rel.is_empty() {
                out.insert(rel);
            }
        }
    }
    Ok(out)
}

fn extract_overrides(
    plan: &ImportPlan,
    game_dir: &Path,
    overwrite_modified_configs: bool,
    cancel: &AtomicBool,
) -> Result<Vec<String>, String> {
    let preexisting: BTreeSet<String> = override_relative_paths(plan)?.into_iter().filter(|rel| game_dir.join(rel).is_file()).collect();
    let mut extracted = Vec::new();
    for source in &plan.overrides {
        let file = fs::File::open(&source.archive).map_err(|e| format!("could not read {}: {e}", source.archive.display()))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
        for i in 0..zip.len() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("the modpack install was cancelled".into());
            }
            let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
            if entry.is_dir() || !name.starts_with(&source.prefix) {
                continue;
            }
            let rel = safe_relative(name.strip_prefix(&source.prefix).unwrap_or(&name))?;
            if rel.is_empty() {
                continue;
            }
            let path = game_dir.join(&rel);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
            }
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            if overwrite_modified_configs
                || !(preexisting.contains(&rel)
                    && rel.starts_with("config/")
                    && path.is_file()
                    && fs::read(&path).ok().is_some_and(|old| old != bytes))
            {
                heronite_data::temps::write_atomic(&path, &bytes, None).map_err(|e| format!("could not write {}: {e}", path.display()))?;
            }
            extracted.push(rel);
        }
    }
    Ok(extracted)
}

/// Executes a plan into an existing instance. Downloads go to their exact
/// paths below the game dir and hashes from the pack are verified.
pub fn execute(
    plan: &ImportPlan,
    root: &Root,
    instance_id: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    execute_with_options(plan, root, instance_id, false, cancel, progress)
}

/// Executes a plan. `overwrite_modified_configs` is the explicit user choice
/// to replace config files they changed; the safe default keeps them.
pub fn execute_with_options(
    plan: &ImportPlan,
    root: &Root,
    instance_id: &str,
    overwrite_modified_configs: bool,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    let instance = match crate::instance::load(root, instance_id) {
        Ok(instance) => instance,
        Err(error) => {
            let instance = plan.instance(instance_id.into());
            if instance.file(root).exists() {
                return Err(error);
            }
            crate::instance::save(root, &instance)?;
            instance
        }
    };
    let game = instance.game_dir(root);
    fs::create_dir_all(&game).map_err(|e| format!("could not write {}: {e}", game.display()))?;
    if let Source::Technic { slug } = &plan.source {
        let pack = crate::technic::pack(slug)?;
        crate::technic::install_pack(root, &instance, &pack, cancel, progress)?;
    }
    let total = plan.files_to_download.len() as u64;
    let total_bytes = plan.files_to_download.iter().map(|f| f.size).sum::<u64>();
    let byte_progress = total_bytes > 0;
    let mut completed_bytes = 0u64;
    for (i, file) in plan.files_to_download.iter().enumerate() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("the modpack install was cancelled".into());
        }
        let rel = safe_relative(&file.path)?;
        let dest = game.join(rel);
        let checksum = checksum(file.sha1.as_deref(), file.sha512.as_deref());
        let mut urls = std::iter::once(file.url.as_str()).chain(file.mirrors.iter().map(String::as_str));
        let mut path = None;
        let mut last_error = String::new();
        for url in urls.by_ref() {
            let mut inner = |p: Progress| {
                if byte_progress {
                    progress(Progress { done: completed_bytes.saturating_add(p.done).min(total_bytes), total: total_bytes });
                }
            };
            match crate::fetch::download(url, &dest, checksum, cancel, &mut inner) {
                Ok(downloaded) => {
                    path = Some(downloaded);
                    break;
                }
                Err(error) => last_error = error,
            }
        }
        let path = path.ok_or_else(|| if last_error.is_empty() { format!("{} has no download URL", file.path) } else { last_error })?;
        let (provider, fallback_project, fallback_version, fallback_file) = match &plan.source {
            Source::Modrinth { project_id, version_id } => ("modrinth", project_id.clone(), version_id.clone().unwrap_or_default(), None),
            Source::CurseForge { project_id, file_id } => {
                ("curseforge", project_id.to_string(), file_id.map(|f| f.to_string()).unwrap_or_default(), *file_id)
            }
            Source::Technic { slug } => ("technic", slug.clone(), String::new(), None),
            Source::Manual | Source::Imported => ("imported", String::new(), String::new(), None),
        };
        let project = file.provider_project_id.clone().unwrap_or(fallback_project);
        let version = file.provider_version_id.clone().unwrap_or(fallback_version);
        let file_id = file.provider_file_id.or(fallback_file);
        crate::content::record_pack_file(root, &instance, &path, provider, &project, &version, file_id)?;
        if byte_progress {
            completed_bytes = completed_bytes.saturating_add(fs::metadata(&path).map(|m| m.len()).unwrap_or(file.size));
            progress(Progress { done: completed_bytes.min(total_bytes), total: total_bytes });
        } else {
            progress(Progress { done: i as u64 + 1, total });
        }
    }
    let extracted = extract_overrides(plan, &game, overwrite_modified_configs, cancel)?;
    let (provider, project, version, file_id) = match &plan.source {
        Source::Modrinth { project_id, version_id } => ("modrinth", project_id.clone(), version_id.clone().unwrap_or_default(), None),
        Source::CurseForge { project_id, file_id } => {
            ("curseforge", project_id.to_string(), file_id.map(|f| f.to_string()).unwrap_or_default(), *file_id)
        }
        Source::Technic { slug } => ("technic", slug.clone(), String::new(), None),
        Source::Manual | Source::Imported => ("imported", String::new(), String::new(), None),
    };
    for rel in extracted {
        let path = game.join(rel);
        if path.is_file() {
            crate::content::record_pack_file(root, &instance, &path, provider, &project, &version, file_id)?;
        }
    }
    Ok(())
}

/// Paths removed between two versions of one pack. User files absent from both
/// indexes are not part of the diff.
pub fn update_diff(old: &BTreeSet<String>, new: &BTreeSet<String>) -> (Vec<String>, Vec<String>) {
    (old.difference(new).cloned().collect(), new.difference(old).cloned().collect())
}

#[derive(Debug, Serialize)]
struct ExportIndex {
    #[serde(rename = "formatVersion")]
    format_version: u32,
    game: String,
    #[serde(rename = "versionId")]
    version_id: String,
    name: String,
    files: Vec<ExportFile>,
    dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
struct ExportFile {
    path: String,
    hashes: HashMap<String, String>,
    downloads: Vec<String>,
    #[serde(rename = "fileSize")]
    file_size: u64,
}

/// Paths export skips: runtime state, worlds by default and Heronited's own metadata.
pub fn export_skip(path: &str, include_worlds: bool) -> bool {
    let path = path.replace('\\', "/");
    path.starts_with("logs/")
        || path.starts_with("crash-reports/")
        || path.starts_with("screenshots/")
        || path.starts_with(".git")
        || path == "heronited-content.json"
        || (!include_worlds && (path.starts_with("saves/") || path == "level.dat"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    ModrinthModpack { slug: String, version: Option<String> },
    ModrinthProject { slug: String },
    CurseForgeModpack { slug: String },
    TechnicModpack { slug: String },
    ArchiveUrl(String),
}

/// Parses the paste-URL forms the launcher understands.
pub fn parse_target(input: &str) -> Option<Target> {
    let input = input.trim();
    let no_query = input.split(['?', '#']).next().unwrap_or(input);
    if let Some(rest) =
        no_query.strip_prefix("https://modrinth.com/modpack/").or_else(|| no_query.strip_prefix("http://modrinth.com/modpack/"))
    {
        let mut parts = rest.trim_matches('/').split('/');
        let slug = parts.next()?.to_string();
        let version = if parts.next() == Some("version") { parts.next().map(str::to_string) } else { None };
        return Some(Target::ModrinthModpack { slug, version });
    }
    if let Some(rest) = no_query.strip_prefix("https://modrinth.com/mod/") {
        return Some(Target::ModrinthProject { slug: rest.trim_matches('/').split('/').next()?.into() });
    }
    if let Some(rest) = no_query
        .strip_prefix("https://www.curseforge.com/minecraft/modpacks/")
        .or_else(|| no_query.strip_prefix("https://curseforge.com/minecraft/modpacks/"))
    {
        return Some(Target::CurseForgeModpack { slug: rest.trim_matches('/').split('/').next()?.into() });
    }
    if let Some(rest) =
        no_query.strip_prefix("https://www.technicpack.net/modpack/").or_else(|| no_query.strip_prefix("https://technicpack.net/modpack/"))
    {
        return Some(Target::TechnicModpack { slug: rest.trim_matches('/').split('/').next()?.into() });
    }
    if no_query.ends_with(".mrpack") || no_query.ends_with(".zip") {
        return Some(Target::ArchiveUrl(input.into()));
    }
    None
}

/// Reads Technic pack metadata into a plan. Technic metadata does not expose
/// the mod loader in a reliable form, so the plan keeps the loader as Vanilla;
/// install_pack applies the pack zip or Solder layout as-is.
pub fn plan_technic(slug: &str) -> Result<ImportPlan, String> {
    let pack = crate::technic::pack(slug)?;
    if pack.url.as_deref().is_none_or(str::is_empty) && pack.solder.as_deref().is_none_or(str::is_empty) {
        return Err("this Technic pack does not expose downloadable files".into());
    }
    Ok(ImportPlan {
        name: if pack.display_name.is_empty() { pack.name.clone() } else { pack.display_name.clone() },
        mc_version: pack.minecraft.clone(),
        loader: Loader::None,
        loader_version: None,
        cover_url: pack.icon.as_ref().or(pack.logo.as_ref()).map(|asset| asset.url.clone()).filter(|url| url.starts_with("http")),
        source: Source::Technic { slug: slug.into() },
        files_to_download: Vec::new(),
        blocked: Vec::new(),
        overrides: Vec::new(),
        memory_mb: None,
        java_args: Vec::new(),
    })
}

/// Resolves a Modrinth modpack project/version, downloads its mrpack into the
/// cache with the provider hash verified, then parses it.
pub fn plan_modrinth(
    project_id: &str,
    version_id: Option<&str>,
    mc_version: Option<&str>,
    loader: Option<&str>,
    cache_dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ImportPlan, String> {
    let version = if let Some(id) = version_id {
        crate::modrinth::version(id)?
    } else {
        crate::modrinth::versions(project_id, mc_version, loader)?
            .into_iter()
            .next()
            .ok_or("the Modrinth modpack has no compatible version")?
    };
    let file = crate::modrinth::primary_file(&version)?;
    if !file.filename.ends_with(".mrpack") {
        return Err("the Modrinth version does not contain a mrpack".into());
    }
    let sha512 = file.hashes.get("sha512").ok_or("the Modrinth mrpack has no sha512")?;
    let archive = crate::fetch::download(
        &file.url,
        &cache_dir.join("modpacks").join(&file.filename),
        crate::fetch::Checksum::Sha512(sha512),
        cancel,
        progress,
    )?;
    let mut plan = plan_mrpack(&archive)?;
    plan.cover_url = crate::modrinth::project(project_id).ok().and_then(|project| project.icon_url);
    plan.source = Source::Modrinth { project_id: version.project_id.clone(), version_id: Some(version.id.clone()) };
    if plan.name.is_empty() {
        plan.name = version.name.clone();
    }
    Ok(plan)
}

/// Downloads a bare mrpack or zip URL into the cache and chooses the right parser.
pub fn plan_archive_url(
    url: &str,
    cache_dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ImportPlan, String> {
    let name = url.split(['?', '#']).next().unwrap_or(url).rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("pack.mrpack");
    let archive = crate::fetch::download(url, &cache_dir.join("modpacks").join(name), crate::fetch::Checksum::None, cancel, progress)?;
    plan_archive_file(&archive)
}

/// Chooses the archive parser from the files inside the zip.
pub fn plan_archive_file(path: &Path) -> Result<ImportPlan, String> {
    if read_zip_text(path, &["modrinth.index.json"])?.is_some() {
        return plan_mrpack(path);
    }
    if read_zip_text(path, &["manifest.json"])?.is_some() {
        return plan_curseforge_zip(path);
    }
    if read_zip_text(path, &["mmc-pack.json"])?.is_some() {
        return plan_prism_zip(path);
    }
    Err("the archive is not a supported Minecraft modpack or instance".into())
}

/// Resolves CurseForge manifest file references through the API. Files whose
/// authors disabled third-party distribution stay in `blocked` with their page.
pub fn resolve_curseforge_plan(mut plan: ImportPlan, api_key: &str) -> Result<ImportPlan, String> {
    let refs = plan.blocked.clone();
    if refs.is_empty() {
        return Ok(plan);
    }
    let ids: Vec<u64> = refs.iter().filter_map(|r| r.file_id.parse().ok()).collect();
    let files = crate::curseforge::files_bulk(api_key, &ids).map_err(|e| e.to_string())?.data;
    let mut downloads = Vec::new();
    let mut blocked = Vec::new();
    let mut pages = HashMap::new();
    for reference in refs {
        let file_id = reference.file_id.parse::<u64>().unwrap_or_default();
        let Some(file) = files.iter().find(|f| f.id == file_id) else {
            blocked.push(reference);
            continue;
        };
        let page = if file.download_url.is_some() {
            String::new()
        } else {
            pages
                .entry(file.mod_id)
                .or_insert_with(|| crate::curseforge::get_mod(api_key, file.mod_id).map(|m| m.data.website_url).unwrap_or_default())
                .clone()
        };
        match crate::curseforge::distribution(file, &page) {
            crate::curseforge::Distribution::Allowed(url) => {
                let sha1 = file.hashes.iter().find(|h| h.algo == 1).map(|h| h.value.clone());
                downloads.push(PackDownload {
                    path: safe_relative(&format!("mods/{}", file.file_name))?,
                    url,
                    sha1,
                    sha512: None,
                    size: file.extra.get("fileLength").and_then(serde_json::Value::as_u64).unwrap_or_default(),
                    required: true,
                    provider_project_id: Some(file.mod_id.to_string()),
                    provider_version_id: Some(file.id.to_string()),
                    provider_file_id: Some(file.id),
                    mirrors: Vec::new(),
                });
            }
            crate::curseforge::Distribution::Blocked { page_url } => {
                blocked.push(BlockedDownload {
                    path: format!("mods/{}", file.file_name),
                    project_id: reference.project_id,
                    file_id: reference.file_id,
                    page_url,
                });
            }
        }
    }
    plan.files_to_download = downloads;
    plan.blocked = blocked;
    Ok(plan)
}

fn curseforge_cover_url(project: &crate::curseforge::Mod) -> Option<String> {
    let logo = project.extra.get("logo")?;
    logo.get("thumbnailUrl")
        .or_else(|| logo.get("url"))
        .and_then(serde_json::Value::as_str)
        .filter(|url| url.starts_with("http"))
        .map(str::to_string)
}

/// Resolves and downloads a CurseForge modpack file, then resolves its
/// manifest entries. The project file itself must allow third-party downloads.
pub fn plan_curseforge_project(
    project_id: u64,
    file_id: Option<u64>,
    mc_version: Option<&str>,
    api_key: &str,
    cache_dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ImportPlan, String> {
    let file = if let Some(id) = file_id {
        crate::curseforge::files_bulk(api_key, &[id])
            .map_err(|e| e.to_string())?
            .data
            .into_iter()
            .next()
            .ok_or("the CurseForge pack file is missing")?
    } else {
        crate::curseforge::files(api_key, project_id, mc_version, None)
            .map_err(|e| e.to_string())?
            .data
            .into_iter()
            .next()
            .ok_or("the CurseForge modpack has no compatible file")?
    };
    let project = crate::curseforge::get_mod(api_key, project_id).map(|m| m.data).ok();
    let page = project.as_ref().map(|m| m.website_url.clone()).unwrap_or_default();
    let cover_url = project.as_ref().and_then(curseforge_cover_url);
    let url = match crate::curseforge::distribution(&file, &page) {
        crate::curseforge::Distribution::Allowed(url) => url,
        crate::curseforge::Distribution::Blocked { page_url } => {
            return Err(format!("this CurseForge modpack does not allow third-party downloads: {page_url}"))
        }
    };
    let sha1 = file.hashes.iter().find(|h| h.algo == 1).map(|h| h.value.as_str());
    let archive = crate::fetch::download(
        &url,
        &cache_dir.join("modpacks").join(&file.file_name),
        sha1.map_or(crate::fetch::Checksum::None, crate::fetch::Checksum::Sha1),
        cancel,
        progress,
    )?;
    let plan = plan_curseforge_zip(&archive)?;
    let mut plan = resolve_curseforge_plan(plan, api_key)?;
    plan.cover_url = cover_url;
    plan.source = Source::CurseForge { project_id, file_id: Some(file.id) };
    Ok(plan)
}

/// Finds a CurseForge modpack by exact slug, then plans its newest compatible file.
pub fn plan_curseforge_slug(
    slug: &str,
    mc_version: Option<&str>,
    api_key: &str,
    cache_dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ImportPlan, String> {
    let result = crate::curseforge::search(
        api_key,
        crate::curseforge::ClassId::Modpacks,
        slug,
        mc_version,
        None,
        crate::curseforge::SortField::Popularity,
        0,
        20,
    )
    .map_err(|e| e.to_string())?;
    let project = result.data.into_iter().find(|m| m.slug == slug).ok_or("the CurseForge modpack was not found")?;
    plan_curseforge_project(project.id, None, mc_version, api_key, cache_dir, cancel, progress)
}

/// Plans a paste target. Modrinth modpacks, Technic packs, CurseForge packs
/// and bare archive URLs are supported. A Modrinth project target is ordinary
/// content rather than a modpack and is rejected here.
pub fn plan_target(
    target: &Target,
    mc_version: Option<&str>,
    loader: Option<&str>,
    curseforge_key: Option<&str>,
    cache_dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ImportPlan, String> {
    match target {
        Target::ModrinthModpack { slug, version } => {
            plan_modrinth(slug, version.as_deref(), mc_version, loader, cache_dir, cancel, progress)
        }
        Target::CurseForgeModpack { slug } => {
            let key = curseforge_key.ok_or("CurseForge needs an API key before modpacks can be imported")?;
            plan_curseforge_slug(slug, mc_version, key, cache_dir, cancel, progress)
        }
        Target::TechnicModpack { slug } => plan_technic(slug),
        Target::ArchiveUrl(url) => plan_archive_url(url, cache_dir, cancel, progress),
        Target::ModrinthProject { .. } => Err("that link is a Modrinth project, not a modpack".into()),
    }
}

/// Parses and plans a pasted modpack URL.
pub fn plan_input(
    input: &str,
    mc_version: Option<&str>,
    loader: Option<&str>,
    curseforge_key: Option<&str>,
    cache_dir: &Path,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<ImportPlan, String> {
    let path = Path::new(input.trim());
    if path.is_file() {
        return plan_archive_file(path);
    }
    let target = parse_target(input).ok_or("the pasted link is not a supported modpack address")?;
    plan_target(&target, mc_version, loader, curseforge_key, cache_dir, cancel, progress)
}

/// The newest provider version of an instance's source when it differs from
/// the version recorded at import time.
pub fn check_update(_root: &Root, instance: &Instance, curseforge_key: Option<&str>) -> Result<Option<String>, String> {
    match &instance.source {
        Source::Modrinth { project_id, version_id } => {
            let loader = match instance.loader {
                Loader::Fabric => "fabric",
                Loader::Quilt => "quilt",
                Loader::Forge => "forge",
                Loader::NeoForge => "neoforge",
                Loader::None => "",
            };
            let versions = crate::modrinth::versions(project_id, None, Some(loader))?;
            let newest = versions.first().map(|v| v.id.clone());
            Ok(newest.filter(|id| Some(id) != version_id.as_ref()))
        }
        Source::CurseForge { project_id, file_id } => {
            let Some(key) = curseforge_key else { return Ok(None) };
            let files = crate::curseforge::files(key, *project_id, None, None).map_err(|e| e.to_string())?.data;
            let newest = files.first().map(|f| f.id.to_string());
            Ok(newest.filter(|id| Some(id) != file_id.map(|f| f.to_string()).as_ref()))
        }
        _ => Ok(None),
    }
}

/// Applies a newer pack plan. Files tracked from the old install and absent
/// from the new plan are removed; files the user added are left alone.
pub fn apply_update(
    plan: &ImportPlan,
    root: &Root,
    instance_id: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    apply_update_with_options(plan, root, instance_id, false, cancel, progress)
}

/// Applies a newer pack plan. `overwrite_modified_configs` is the explicit
/// user choice to replace config files they changed.
pub fn apply_update_with_options(
    plan: &ImportPlan,
    root: &Root,
    instance_id: &str,
    overwrite_modified_configs: bool,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    let instance = crate::instance::load(root, instance_id)?;
    let mut installed = crate::content::load_installed(root, &instance);
    let mut new_paths: BTreeSet<String> = plan.files_to_download.iter().map(|f| f.path.clone()).collect();
    new_paths.extend(override_relative_paths(plan)?);
    let old_paths: BTreeSet<String> = installed.files.iter().filter(|f| f.pack_managed).map(|f| f.path.clone()).collect();
    let (removed, _) = update_diff(&old_paths, &new_paths);
    let changed = !removed.is_empty();
    for old in removed {
        let path = instance.game_dir(root).join(&old);
        if path.is_file() {
            let _ = fs::remove_file(path);
        }
        installed.files.retain(|f| f.path != old);
    }
    if changed {
        crate::content::save_installed(root, &instance, &installed)?;
    }
    execute_with_options(plan, root, instance_id, overwrite_modified_configs, cancel, progress)
}

/// Updates a Modrinth or CurseForge sourced instance to its newest compatible
/// pack version. CurseForge updates need an API key.
pub fn update_instance(
    root: &Root,
    instance: &Instance,
    curseforge_key: Option<&str>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<bool, String> {
    let Some(new_id) = check_update(root, instance, curseforge_key)? else {
        return Ok(false);
    };
    match &instance.source {
        Source::Modrinth { project_id, .. } => {
            let loader = match instance.loader {
                Loader::Fabric => "fabric",
                Loader::Quilt => "quilt",
                Loader::Forge => "forge",
                Loader::NeoForge => "neoforge",
                Loader::None => "",
            };
            let plan = plan_modrinth(project_id, None, None, Some(loader), &root.cache_dir(), cancel, progress)?;
            apply_update(&plan, root, &instance.id, cancel, progress)?;
            let mut updated = crate::instance::load(root, &instance.id)?;
            updated.mc_version = plan.mc_version.clone();
            updated.loader = plan.loader;
            updated.loader_version = plan.loader_version.clone();
            updated.cover = plan.cover_url.clone().or(updated.cover);
            updated.source = plan.source;
            crate::instance::save(root, &updated)?;
            Ok(true)
        }
        Source::CurseForge { project_id, .. } => {
            let Some(key) = curseforge_key else { return Err("CurseForge needs an API key before this modpack can be updated".into()) };
            let file_id = new_id.parse::<u64>().map_err(|_| "the CurseForge update id is not valid")?;
            let plan =
                plan_curseforge_project(*project_id, Some(file_id), Some(&instance.mc_version), key, &root.cache_dir(), cancel, progress)?;
            apply_update(&plan, root, &instance.id, cancel, progress)?;
            let mut updated = crate::instance::load(root, &instance.id)?;
            updated.mc_version = plan.mc_version.clone();
            updated.loader = plan.loader;
            updated.loader_version = plan.loader_version.clone();
            updated.cover = plan.cover_url.clone().or(updated.cover);
            updated.source = plan.source;
            crate::instance::save(root, &updated)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| format!("could not read {}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| e.to_string())?;
        if meta.is_dir() {
            collect_files(&path, out)?;
        } else if meta.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn loader_dependency(instance: &Instance) -> Option<(&'static str, String)> {
    let version = instance.loader_version.clone()?;
    Some(match instance.loader {
        Loader::Fabric => ("fabric-loader", version),
        Loader::Quilt => ("quilt-loader", version),
        Loader::Forge => ("forge", version),
        Loader::NeoForge => ("neoforge", version),
        Loader::None => return None,
    })
}

/// Exports an instance as a Modrinth mrpack. Files Modrinth recognizes by
/// sha1 become indexed downloads; everything else goes into overrides.
pub fn export_mrpack(root: &Root, instance: &Instance, dest: &Path, include_worlds: bool) -> Result<(), String> {
    export_mrpack_with_lookup(root, instance, dest, include_worlds, &mut |hashes| {
        crate::modrinth::version_files(hashes, "sha1").unwrap_or_default()
    })
}

fn export_mrpack_with_lookup(
    root: &Root,
    instance: &Instance,
    dest: &Path,
    include_worlds: bool,
    lookup: &mut dyn FnMut(&[String]) -> HashMap<String, crate::modrinth::HashVersion>,
) -> Result<(), String> {
    let game = instance.game_dir(root);
    let mut paths = Vec::new();
    if game.is_dir() {
        collect_files(&game, &mut paths)?;
    }
    let mut hashes = Vec::new();
    let mut rows: Vec<(String, Vec<u8>, String, String)> = Vec::new();
    for path in paths {
        let rel = path.strip_prefix(&game).map_err(|e| e.to_string())?.to_string_lossy().replace('\\', "/");
        if export_skip(&rel, include_worlds) {
            continue;
        }
        let bytes = fs::read(&path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
        let sha1 = sha1_smol::Sha1::from(&bytes).digest().to_string();
        let sha512: String = sha2::Sha512::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
        hashes.push(sha1.clone());
        rows.push((rel, bytes, sha1, sha512));
    }
    let recognized = lookup(&hashes);
    let mut files = Vec::new();
    let mut overrides: Vec<(String, Vec<u8>, String, String)> = Vec::new();
    for (rel, bytes, sha1, sha512) in rows {
        if let Some(version) = recognized.get(&sha1) {
            if let Some(file) = version
                .files
                .iter()
                .find(|f| f.hashes.get("sha1") == Some(&sha1))
                .or_else(|| version.files.iter().find(|f| f.primary))
                .or(version.files.first())
            {
                files.push(ExportFile {
                    path: rel.clone(),
                    hashes: HashMap::from([("sha1".into(), sha1.clone()), ("sha512".into(), sha512.clone())]),
                    downloads: vec![file.url.clone()],
                    file_size: bytes.len() as u64,
                });
                continue;
            }
        }
        overrides.push((rel, bytes, sha1, sha512));
    }
    let mut dependencies = BTreeMap::from([("minecraft".to_string(), instance.mc_version.clone())]);
    if let Some((key, version)) = loader_dependency(instance) {
        dependencies.insert(key.into(), version);
    }
    let index = ExportIndex {
        format_version: 1,
        game: "minecraft".into(),
        version_id: instance.id.clone(),
        name: instance.name.clone(),
        files,
        dependencies,
    };
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
    }
    let tmp = heronite_data::temps::unique_tmp_path(dest);
    let result = (|| {
        let file = fs::File::create(&tmp).map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("modrinth.index.json", zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        use std::io::Write;
        zip.write_all(serde_json::to_string_pretty(&index).map_err(|e| e.to_string())?.as_bytes()).map_err(|e| e.to_string())?;
        for (rel, bytes, _, _) in overrides {
            zip.start_file(format!("overrides/{rel}"), zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
            zip.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        zip.finish().map_err(|e| e.to_string())?;
        heronite_platform::fs::rename_replacing(&tmp, dest).map_err(|e| format!("could not write {}: {e}", dest.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_file(path: &Path, entries: &[(&str, &str)]) {
        let file = fs::File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        for (name, text) in entries {
            zip.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn parses_curse_and_mmc_loader_ids() {
        assert_eq!(parse_curse_loader("forge-47.3.0"), Some((Loader::Forge, "47.3.0".into())));
        assert_eq!(parse_curse_loader("neoforge-21.1.5"), Some((Loader::NeoForge, "21.1.5".into())));
        assert_eq!(mmc_component("net.fabricmc.fabric-loader", "0.16.9"), Some((Loader::Fabric, Some("0.16.9".into()))));
        assert_eq!(mmc_component("org.quiltmc.quilt-loader", "0.28"), Some((Loader::Quilt, Some("0.28".into()))));
    }

    #[test]
    fn mrpack_plan_rejects_traversal_and_reads_dependencies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.mrpack");
        let index = r#"{"formatVersion":1,"game":"minecraft","name":"Pack","dependencies":{"minecraft":"1.21.4","fabric-loader":"0.16.9"},"files":[{"path":"mods/x.jar","hashes":{"sha1":"a","sha512":"b"},"downloads":["https://x"],"fileSize":2}]}"#;
        zip_file(&path, &[("modrinth.index.json", index), ("overrides/config/x.txt", "x")]);
        let plan = plan_mrpack(&path).unwrap();
        assert_eq!(plan.loader, Loader::Fabric);
        assert_eq!(plan.loader_version.as_deref(), Some("0.16.9"));
        assert_eq!(plan.files_to_download[0].path, "mods/x.jar");
        assert_eq!(plan.overrides.len(), 1);

        let bad = dir.path().join("bad.mrpack");
        let bad_index = index.replace("mods/x.jar", "../evil.jar");
        zip_file(&bad, &[("modrinth.index.json", &bad_index)]);
        assert!(plan_mrpack(&bad).is_err());
        assert!(safe_relative("C:/evil.jar").is_err());
    }

    #[test]
    fn parses_modrinth_cdn_ids() {
        assert_eq!(
            modrinth_download_ids("https://cdn.modrinth.com/data/AANobbMI/versions/abc123/sodium.jar?x=1"),
            (Some("AANobbMI".into()), Some("abc123".into()))
        );
        assert_eq!(modrinth_download_ids("https://example.com/file.jar"), (None, None));
    }

    #[test]
    fn curseforge_zip_plan_reads_manifest_and_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cf.zip");
        let manifest = r#"{"minecraft":{"version":"1.20.1","modLoaders":[{"id":"forge-47.3.0","primary":true}]},"name":"CF Pack","overrides":"overrides","files":[{"projectID":10,"fileID":20,"required":true},{"projectID":11,"fileID":21,"required":false}]}"#;
        zip_file(&path, &[("manifest.json", manifest), ("overrides/config/a.cfg", "a")]);
        let plan = plan_curseforge_zip(&path).unwrap();
        assert_eq!(plan.mc_version, "1.20.1");
        assert_eq!(plan.loader, Loader::Forge);
        assert_eq!(plan.loader_version.as_deref(), Some("47.3.0"));
        assert_eq!(plan.blocked.len(), 1);
        assert_eq!(plan.blocked[0].project_id, "10");
        assert_eq!(plan.overrides.len(), 1);
    }

    #[test]
    fn mrpack_skips_client_unsupported_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.mrpack");
        let index = r#"{"formatVersion":1,"game":"minecraft","name":"Pack","dependencies":{"minecraft":"1.21.4"},"files":[{"path":"mods/client.jar","hashes":{},"downloads":["https://x/client.jar"],"env":{"client":"required","server":"unsupported"}},{"path":"mods/server.jar","hashes":{},"downloads":["https://x/server.jar"],"env":{"client":"unsupported","server":"required"}}]}"#;
        zip_file(&path, &[("modrinth.index.json", index)]);
        let plan = plan_mrpack(&path).unwrap();
        assert_eq!(plan.files_to_download.len(), 1);
        assert_eq!(plan.files_to_download[0].path, "mods/client.jar");
    }

    #[test]
    fn prism_plan_reads_memory_and_java_args() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("instance.zip");
        zip_file(
            &path,
            &[
                (
                    "mmc-pack.json",
                    r#"{"components":[{"uid":"net.minecraft","version":"1.21.4"},{"uid":"net.minecraftforge","cachedVersion":"47.3.0"}]}"#,
                ),
                ("instance.cfg", "name=Prism Pack\nMaxMemAlloc=4096\nJvmArgs=-Dtest=1\n"),
                (".minecraft/mods/a.jar", "x"),
            ],
        );
        let plan = plan_prism_zip(&path).unwrap();
        assert_eq!(plan.name, "Prism Pack");
        assert_eq!(plan.loader, Loader::Forge);
        assert_eq!(plan.memory_mb, Some(4096));
        let instance = plan.instance("prism".into());
        assert_eq!(instance.min_memory_mb, 512);
        assert_eq!(instance.max_memory_mb, 4096);
        assert_eq!(plan.java_args, vec!["-Dtest=1"]);
    }

    #[test]
    fn update_diff_and_export_skip_are_pure() {
        let old = BTreeSet::from(["a".to_string(), "b".to_string()]);
        let new = BTreeSet::from(["b".to_string(), "c".to_string()]);
        assert_eq!(update_diff(&old, &new), (vec!["a".to_string()], vec!["c".to_string()]));
        assert!(export_skip("logs/latest.log", false));
        assert!(export_skip("saves/world/level.dat", false));
        assert!(!export_skip("saves/world/level.dat", true));
    }

    #[test]
    fn mrpack_export_import_roundtrip_keeps_unknown_files_in_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path().join("root"));
        let mut instance = Instance::new("Roundtrip", "1.21.4");
        instance.id = "roundtrip".into();
        instance.loader = Loader::Fabric;
        instance.loader_version = Some("0.16.9".into());
        let config = instance.game_dir(&root).join("config/test.txt");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, "hello").unwrap();
        let dest = dir.path().join("roundtrip.mrpack");
        export_mrpack_with_lookup(&root, &instance, &dest, false, &mut |_| HashMap::new()).unwrap();
        let plan = plan_mrpack(&dest).unwrap();
        assert_eq!(plan.name, "Roundtrip");
        assert_eq!(plan.mc_version, "1.21.4");
        assert_eq!(plan.loader, Loader::Fabric);
        assert!(plan.files_to_download.is_empty());
        assert_eq!(plan.overrides.len(), 1);
    }

    #[test]
    fn override_extraction_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("bad.mrpack");
        let index = r#"{"formatVersion":1,"game":"minecraft","name":"Bad","dependencies":{"minecraft":"1.21.4"},"files":[]}"#;
        zip_file(&archive, &[("modrinth.index.json", index), ("overrides/../evil.txt", "evil")]);
        let plan = plan_mrpack(&archive).unwrap();
        let root = Root::at(dir.path().join("root"));
        assert!(execute(&plan, &root, "bad", &AtomicBool::new(false), &mut |_| {}).is_err());
        assert!(!dir.path().join("root/instances/evil.txt").exists());
    }

    #[test]
    fn parses_paste_targets() {
        assert!(matches!(
            parse_target("https://modrinth.com/modpack/fabulously-optimized/version/abc"),
            Some(Target::ModrinthModpack { .. })
        ));
        assert!(matches!(parse_target("https://modrinth.com/mod/sodium"), Some(Target::ModrinthProject { .. })));
        assert!(matches!(
            parse_target("https://www.curseforge.com/minecraft/modpacks/all-the-mods-9"),
            Some(Target::CurseForgeModpack { .. })
        ));
        assert!(matches!(parse_target("https://www.technicpack.net/modpack/test-pack"), Some(Target::TechnicModpack { .. })));
        assert!(matches!(parse_target("https://example.com/pack.mrpack"), Some(Target::ArchiveUrl(_))));
    }
    #[test]
    fn pack_update_removes_only_pack_managed_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path().join("root"));
        let mut instance = Instance::new("Pack", "1.21.4");
        instance.id = "pack".into();
        let instance = crate::instance::create(&root, &instance).unwrap();
        let mods = instance.game_dir(&root).join("mods");
        fs::create_dir_all(&mods).unwrap();
        let pack_file = mods.join("pack.jar");
        let user_file = mods.join("user.jar");
        fs::write(&pack_file, "pack").unwrap();
        fs::write(&user_file, "user").unwrap();
        crate::content::record_pack_file(&root, &instance, &pack_file, "modrinth", "pack", "old", None).unwrap();
        crate::content::record_installed(&root, &instance, &user_file, "modrinth", "user-mod", "v1", None).unwrap();
        let plan = ImportPlan {
            name: "Pack".into(),
            mc_version: "1.21.4".into(),
            loader: Loader::Fabric,
            loader_version: Some("0.16.9".into()),
            cover_url: None,
            source: Source::Modrinth { project_id: "pack".into(), version_id: Some("new".into()) },
            files_to_download: Vec::new(),
            blocked: Vec::new(),
            overrides: Vec::new(),
            memory_mb: None,
            java_args: Vec::new(),
        };
        apply_update(&plan, &root, &instance.id, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert!(!pack_file.exists());
        assert!(user_file.exists());
        assert!(!crate::content::load_installed(&root, &instance).files.iter().any(|f| f.path == "mods/pack.jar"));
    }

    #[test]
    fn execute_creates_a_missing_instance_with_the_plan_source() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path().join("root"));
        let plan = ImportPlan {
            name: "Created".into(),
            mc_version: "1.21.4".into(),
            loader: Loader::Fabric,
            loader_version: Some("0.16.9".into()),
            cover_url: None,
            source: Source::Modrinth { project_id: "pack".into(), version_id: Some("v1".into()) },
            files_to_download: Vec::new(),
            blocked: Vec::new(),
            overrides: Vec::new(),
            memory_mb: None,
            java_args: Vec::new(),
        };
        execute(&plan, &root, "created", &AtomicBool::new(false), &mut |_| {}).unwrap();
        let instance = crate::instance::load(&root, "created").unwrap();
        assert_eq!(instance.name, "Created");
        assert_eq!(instance.source, Source::Modrinth { project_id: "pack".into(), version_id: Some("v1".into()) });
    }

    #[test]
    fn overrides_do_not_replace_modified_configs() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("pack.mrpack");
        let index = r#"{"formatVersion":1,"game":"minecraft","name":"Pack","dependencies":{"minecraft":"1.21.4"},"files":[]}"#;
        zip_file(
            &archive,
            &[
                ("modrinth.index.json", index),
                ("overrides/config/settings.txt", "pack config"),
                ("overrides/options.txt", "pack options"),
                ("client-overrides/options.txt", "client options"),
            ],
        );
        let plan = plan_mrpack(&archive).unwrap();
        let root = Root::at(dir.path().join("root"));
        let mut instance = Instance::new("Pack", "1.21.4");
        instance.id = "pack-config".into();
        let instance = crate::instance::create(&root, &instance).unwrap();
        let config = instance.game_dir(&root).join("config/settings.txt");
        fs::create_dir_all(config.parent().unwrap()).unwrap();
        fs::write(&config, "user config").unwrap();
        execute(&plan, &root, &instance.id, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), "user config");
        assert_eq!(fs::read_to_string(instance.game_dir(&root).join("options.txt")).unwrap(), "client options");
        execute_with_options(&plan, &root, &instance.id, true, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), "pack config");
    }
}
