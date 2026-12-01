//! Modrinth API v2: search, projects, versions, hash lookups, dependency
//! resolution and verified content downloads.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::content::ContentKind;
use crate::instance::Instance;
use crate::{Progress, Root};

pub const API: &str = "https://api.modrinth.com/v2";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProjectType {
    Mod,
    Modpack,
    Resourcepack,
    Shader,
}

impl ProjectType {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::Modpack => "modpack",
            Self::Resourcepack => "resourcepack",
            Self::Shader => "shader",
        }
    }
    pub fn content_kind(self) -> Option<ContentKind> {
        match self {
            Self::Mod => Some(ContentKind::Mod),
            Self::Resourcepack => Some(ContentKind::ResourcePack),
            Self::Shader => Some(ContentKind::ShaderPack),
            Self::Modpack => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchResult {
    pub hits: Vec<SearchHit>,
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub limit: u32,
    #[serde(default)]
    pub total_hits: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub project_id: String,
    pub project_type: String,
    pub slug: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Project {
    pub id: String,
    pub slug: String,
    pub project_type: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub versions: Vec<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Version {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version_number: String,
    #[serde(default)]
    pub game_versions: Vec<String>,
    #[serde(default)]
    pub loaders: Vec<String>,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default)]
    pub files: Vec<VersionFile>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Dependency {
    #[serde(default)]
    pub version_id: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub dependency_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VersionFile {
    pub url: String,
    pub filename: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub hashes: std::collections::HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HashVersion {
    pub id: String,
    pub project_id: String,
    #[serde(default)]
    pub version_number: String,
    #[serde(default)]
    pub files: Vec<VersionFile>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn get<T: serde::de::DeserializeOwned>(url: String) -> Result<T, String> {
    crate::http::get_json(&url).map_err(|e| e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchIndex {
    Relevance,
    Downloads,
    Follows,
    Newest,
    Updated,
}

impl SearchIndex {
    fn as_str(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Downloads => "downloads",
            Self::Follows => "follows",
            Self::Newest => "newest",
            Self::Updated => "updated",
        }
    }
}

pub fn search(
    query: &str,
    project_type: ProjectType,
    mc_version: Option<&str>,
    loader: Option<&str>,
    index: SearchIndex,
    offset: u32,
    limit: u32,
) -> Result<SearchResult, String> {
    let mut facets: Vec<Vec<String>> = vec![vec![format!("project_type:{}", project_type.as_str())]];
    if let Some(v) = mc_version.filter(|v| !v.is_empty()) {
        facets.push(vec![format!("versions:{v}")]);
    }
    if let Some(l) = loader.filter(|l| !l.is_empty() && *l != "vanilla") {
        facets.push(vec![format!("categories:{l}")]);
    }
    let facets = serde_json::to_string(&facets).map_err(|e| e.to_string())?;
    get(format!("{API}/search?query={}&index={}&offset={offset}&limit={limit}&facets={}", encode(query), index.as_str(), encode(&facets)))
}

pub fn project(id_or_slug: &str) -> Result<Project, String> {
    get(format!("{API}/project/{}", encode(id_or_slug)))
}

pub fn versions(id_or_slug: &str, mc_version: Option<&str>, loader: Option<&str>) -> Result<Vec<Version>, String> {
    let mut query = String::new();
    if let Some(v) = mc_version.filter(|v| !v.is_empty()) {
        query.push_str("&game_versions=");
        query.push_str(&encode(&serde_json::to_string(&vec![v]).unwrap_or_default()));
    }
    if let Some(l) = loader.filter(|l| !l.is_empty() && *l != "vanilla") {
        query.push_str("&loaders=");
        query.push_str(&encode(&serde_json::to_string(&vec![l]).unwrap_or_default()));
    }
    get(format!("{API}/project/{}/version?{query}", encode(id_or_slug)))
}

pub fn version(id: &str) -> Result<Version, String> {
    get(format!("{API}/version/{}", encode(id)))
}

fn post_json<T: serde::de::DeserializeOwned>(url: &str, body: &Value) -> Result<T, String> {
    let mut resp = crate::http::agent()
        .post(url)
        .header("Content-Type", "application/json")
        .header("Accept", "application/json")
        .config()
        .http_status_as_error(false)
        .build()
        .send(body.to_string())
        .map_err(|e| format!("could not reach api.modrinth.com: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string().map_err(|e| e.to_string())?;
    if status >= 400 {
        return Err(format!("api.modrinth.com answered with HTTP {status}"));
    }
    serde_json::from_str(&text).map_err(|e| format!("api.modrinth.com sent invalid JSON: {e}"))
}

/// Looks up versions for file hashes. Returns the hash to version map.
pub fn version_files(hashes: &[String], algorithm: &str) -> Result<std::collections::HashMap<String, HashVersion>, String> {
    post_json(&format!("{API}/version_files"), &serde_json::json!({"hashes":hashes,"algorithm":algorithm}))
}

/// The newest compatible versions for several local file hashes.
pub fn updates_for_hashes(
    hashes: &[String],
    algorithm: &str,
    mc_version: &str,
    loader: &str,
) -> Result<std::collections::HashMap<String, HashVersion>, String> {
    if hashes.is_empty() {
        return Ok(Default::default());
    }
    let loaders: Vec<&str> = if loader.is_empty() || loader == "vanilla" { Vec::new() } else { vec![loader] };
    let body = serde_json::json!({"hashes":hashes,"algorithm":algorithm,"loaders":loaders,"game_versions":[mc_version]});
    post_json(&format!("{API}/version_files/update"), &body)
}

/// The newest compatible version for one local file hash, if any.
pub fn update_for_hash(hash: &str, algorithm: &str, mc_version: &str, loader: &str) -> Result<Option<HashVersion>, String> {
    let url = format!("{API}/version_file/{hash}/update?algorithm={algorithm}");
    let loaders: Vec<&str> = if loader.is_empty() || loader == "vanilla" { Vec::new() } else { vec![loader] };
    let body = serde_json::json!({"loaders":loaders,"game_versions":[mc_version]});
    post_json(&url, &body).map(Some).or_else(|e| if e.contains("HTTP 404") { Ok(None) } else { Err(e) })
}

pub fn primary_file(version: &Version) -> Result<&VersionFile, String> {
    version.files.iter().find(|f| f.primary).or(version.files.first()).ok_or_else(|| "the Modrinth version has no files".into())
}

pub fn target_dir(root: &Root, instance: &Instance, kind: ContentKind) -> PathBuf {
    instance.game_dir(root).join(kind.folder())
}

#[derive(Debug, Clone, PartialEq)]
pub struct AvailableUpdate {
    pub path: PathBuf,
    pub file_name: String,
    pub sha1: String,
    pub current_version_id: Option<String>,
    pub update: HashVersion,
}

/// Finds newer compatible Modrinth versions for the mod jars in an instance.
/// The current versions are batch-resolved by sha1 first; files unknown to
/// Modrinth can still receive an update answer when their hash is a file in
/// an older Modrinth version.
pub fn mod_updates(root: &Root, instance: &Instance, mc_version: &str, loader: &str) -> Result<Vec<AvailableUpdate>, String> {
    let items = crate::content::scan(root, instance)?.into_iter().filter(|i| i.kind == ContentKind::Mod).collect::<Vec<_>>();
    let hashes = items.iter().map(|i| i.sha1.clone()).collect::<Vec<_>>();
    let current = if hashes.is_empty() { Default::default() } else { version_files(&hashes, "sha1")? };
    let updates = updates_for_hashes(&hashes, "sha1", mc_version, loader)?;
    let mut out = Vec::new();
    for item in items {
        if let Some(update) = updates.get(&item.sha1) {
            let current_version_id = current.get(&item.sha1).map(|v| v.id.clone());
            if current_version_id.as_deref() != Some(update.id.as_str()) {
                out.push(AvailableUpdate {
                    path: item.path,
                    file_name: item.file_name,
                    sha1: item.sha1,
                    current_version_id,
                    update: update.clone(),
                });
            }
        }
    }
    Ok(out)
}

/// Downloads the primary file, sha512-verified, into the content folder.
pub fn download_version(
    root: &Root,
    instance: &Instance,
    version: &Version,
    kind: ContentKind,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf, String> {
    let file = primary_file(version)?;
    let sha512 = file.hashes.get("sha512").ok_or("the Modrinth file has no sha512")?;
    let dest = target_dir(root, instance, kind).join(&file.filename);
    let path = crate::fetch::download(&file.url, &dest, crate::fetch::Checksum::Sha512(sha512), cancel, progress)?;
    crate::content::record_installed(root, instance, &path, "modrinth", &version.project_id, &version.id, None)?;
    Ok(path)
}

/// Downloads a version and its required dependencies. Dependencies already
/// recorded in the instance are skipped, and dependency records point back to
/// the root project so orphaned dependencies can be identified later.
pub fn download_version_with_dependencies(
    root: &Root,
    instance: &Instance,
    version: &Version,
    kind: ContentKind,
    mc_version: &str,
    loader: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Vec<PathBuf>, String> {
    let installed = crate::content::installed_project_ids(root, instance, "modrinth");
    let dependencies = resolve_dependencies(version, mc_version, loader, &HashSet::new())?;
    let mut paths = Vec::new();
    for dependency in dependencies {
        if installed.contains(&dependency.project_id) {
            crate::content::add_required_by(root, instance, "modrinth", &dependency.project_id, &version.project_id)?;
            continue;
        }
        let path = download_version(root, instance, &dependency, kind, cancel, progress)?;
        crate::content::record_dependency(
            root,
            instance,
            &path,
            "modrinth",
            &dependency.project_id,
            &dependency.id,
            None,
            vec![version.project_id.clone()],
        )?;
        paths.push(path);
    }
    paths.push(download_version(root, instance, version, kind, cancel, progress)?);
    Ok(paths)
}

/// Required dependencies of `version`, recursively, excluding ids in `skip`.
/// The newest compatible version is chosen for project dependencies.
pub fn resolve_dependencies(version: &Version, mc_version: &str, loader: &str, skip: &HashSet<String>) -> Result<Vec<Version>, String> {
    resolve_dependencies_with(version, mc_version, loader, skip, &mut |project, version_id| {
        if let Some(id) = version_id {
            self::version(id)
        } else {
            versions(project, Some(mc_version), Some(loader))?
                .into_iter()
                .next()
                .ok_or("a required Modrinth dependency has no compatible version".into())
        }
    })
}

fn resolve_dependencies_with(
    version: &Version,
    mc_version: &str,
    loader: &str,
    skip: &HashSet<String>,
    fetch: &mut dyn FnMut(&str, Option<&str>) -> Result<Version, String>,
) -> Result<Vec<Version>, String> {
    fn walk(
        version: &Version,
        skip: &HashSet<String>,
        seen: &mut HashSet<String>,
        out: &mut Vec<Version>,
        fetch: &mut dyn FnMut(&str, Option<&str>) -> Result<Version, String>,
    ) -> Result<(), String> {
        for dep in version.dependencies.iter().filter(|d| d.dependency_type == "required") {
            let key = dep.project_id.clone().or(dep.version_id.clone()).unwrap_or_default();
            if key.is_empty() || skip.contains(&key) || !seen.insert(key.clone()) {
                continue;
            }
            let dep_version = if let Some(id) = dep.version_id.as_deref() {
                fetch("", Some(id))?
            } else if let Some(project) = dep.project_id.as_deref() {
                fetch(project, None)?
            } else {
                continue;
            };
            walk(&dep_version, skip, seen, out, fetch)?;
            out.push(dep_version);
        }
        Ok(())
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let _ = (mc_version, loader);
    walk(version, skip, &mut seen, &mut out, fetch)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_shaped_search_and_version() {
        let search: SearchResult = serde_json::from_str(include_str!("../tests/fixtures/modrinth-search.json")).unwrap();
        assert_eq!(search.hits[0].slug, "sodium");
        let version: Version = serde_json::from_str(include_str!("../tests/fixtures/modrinth-version.json")).unwrap();
        assert_eq!(primary_file(&version).unwrap().filename, "file.jar");
        assert_eq!(version.dependencies[0].project_id.as_deref(), Some("dep"));
    }

    #[test]
    fn project_type_maps_to_content_folders() {
        assert_eq!(ProjectType::Mod.content_kind(), Some(ContentKind::Mod));
        assert_eq!(ProjectType::Shader.content_kind(), Some(ContentKind::ShaderPack));
        assert_eq!(ProjectType::Modpack.content_kind(), None);
    }

    fn dep(id: &str, deps: &[&str]) -> Version {
        Version {
            id: id.into(),
            project_id: id.into(),
            name: id.into(),
            version_number: "1".into(),
            game_versions: vec!["1.21.4".into()],
            loaders: vec!["fabric".into()],
            dependencies: deps
                .iter()
                .map(|d| Dependency { version_id: None, project_id: Some((*d).into()), dependency_type: "required".into() })
                .collect(),
            files: Vec::new(),
            extra: Default::default(),
        }
    }

    #[test]
    fn dependency_resolution_is_recursive_and_skips_installed() {
        let root = dep("root", &["a", "b"]);
        let a = dep("a", &["c"]);
        let b = dep("b", &["c"]);
        let c = dep("c", &[]);
        let mut fetch = |project: &str, _: Option<&str>| match project {
            "a" => Ok(a.clone()),
            "b" => Ok(b.clone()),
            "c" => Ok(c.clone()),
            _ => Err("missing".into()),
        };
        let resolved = resolve_dependencies_with(&root, "1.21.4", "fabric", &HashSet::new(), &mut fetch).unwrap();
        assert_eq!(resolved.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), vec!["c", "a", "b"]);
        let skipped = resolve_dependencies_with(&root, "1.21.4", "fabric", &HashSet::from(["a".to_string()]), &mut fetch).unwrap();
        assert!(!skipped.iter().any(|v| v.id == "a"));
    }
}
