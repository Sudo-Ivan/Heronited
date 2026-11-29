//! CurseForge Core API access for Minecraft content. No key is embedded in
//! Heronited; the user, environment or build system must provide one.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::content::ContentKind;
use crate::instance::Instance;
use crate::{Progress, Root};

pub const API: &str = "https://api.curseforge.com/v1";
pub const GAME_ID: u32 = 432;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CurseForgeError {
    MissingKey,
    Other(String),
}

impl std::fmt::Display for CurseForgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MissingKey => f.write_str("CurseForge needs an API key. Add one in Minecraft settings."),
            Self::Other(e) => f.write_str(e),
        }
    }
}

impl From<CurseForgeError> for String {
    fn from(value: CurseForgeError) -> Self {
        value.to_string()
    }
}

type CfResult<T> = Result<T, CurseForgeError>;

pub fn key_from_sources(sealed_pref: &str) -> Option<String> {
    heronite_data::minecraft::unseal_curseforge_key(sealed_pref)
        .ok()
        .filter(|k| !k.trim().is_empty())
        .or_else(|| std::env::var("HERONITED_CURSEFORGE_KEY").ok().filter(|k| !k.trim().is_empty()))
        .or_else(|| option_env!("HERONITED_CURSEFORGE_KEY").filter(|k| !k.trim().is_empty()).map(str::to_string))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Reply<T> {
    pub data: T,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Mod {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, rename = "downloadCount")]
    pub download_count: u64,
    #[serde(default, rename = "websiteUrl")]
    pub website_url: String,
    #[serde(default)]
    pub links: Option<Value>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct File {
    pub id: u64,
    #[serde(default, rename = "modId")]
    pub mod_id: u64,
    #[serde(default, rename = "displayName")]
    pub display_name: String,
    #[serde(default, rename = "fileName")]
    pub file_name: String,
    #[serde(default, rename = "downloadUrl")]
    pub download_url: Option<String>,
    #[serde(default)]
    pub hashes: Vec<FileHash>,
    #[serde(default)]
    pub dependencies: Vec<FileDependency>,
    #[serde(default, rename = "gameVersions")]
    pub game_versions: Vec<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileHash {
    pub value: String,
    #[serde(default)]
    pub algo: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileDependency {
    #[serde(default, rename = "modId")]
    pub mod_id: u64,
    #[serde(default, rename = "relationType")]
    pub relation_type: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Distribution {
    Allowed(String),
    Blocked { page_url: String },
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn request<T: serde::de::DeserializeOwned>(key: &str, method: &str, url: String, body: Option<Value>) -> CfResult<T> {
    if key.is_empty() {
        return Err(CurseForgeError::MissingKey);
    }
    let resp = if method == "GET" {
        crate::http::agent()
            .get(&url)
            .header("x-api-key", key)
            .header("Accept", "application/json")
            .config()
            .http_status_as_error(false)
            .build()
            .call()
    } else {
        crate::http::agent()
            .post(&url)
            .header("x-api-key", key)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .config()
            .http_status_as_error(false)
            .build()
            .send(body.as_ref().map_or_else(String::new, |b| b.to_string()))
    };
    let mut resp = resp.map_err(|e| CurseForgeError::Other(format!("could not reach api.curseforge.com: {e}")))?;
    let status = resp.status().as_u16();
    let text = resp.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string().map_err(|e| CurseForgeError::Other(e.to_string()))?;
    if status >= 400 {
        return Err(CurseForgeError::Other(format!("api.curseforge.com answered with HTTP {status}")));
    }
    serde_json::from_str(&text).map_err(|e| CurseForgeError::Other(format!("api.curseforge.com sent invalid JSON: {e}")))
}

fn get<T: serde::de::DeserializeOwned>(key: &str, url: String) -> CfResult<T> {
    request(key, "GET", url, None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClassId {
    Mods = 6,
    Modpacks = 4471,
    ResourcePacks = 12,
    Shaders = 6552,
}

impl ClassId {
    pub fn content_kind(self) -> Option<ContentKind> {
        match self {
            Self::Mods => Some(ContentKind::Mod),
            Self::ResourcePacks => Some(ContentKind::ResourcePack),
            Self::Shaders => Some(ContentKind::ShaderPack),
            Self::Modpacks => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortField {
    Featured = 1,
    Popularity = 2,
    LastUpdated = 3,
    Name = 4,
    Author = 5,
    TotalDownloads = 6,
    Category = 7,
    GameVersion = 8,
}

pub fn loader_type(loader: &str) -> Option<u32> {
    match loader {
        "forge" => Some(1),
        "fabric" => Some(4),
        "quilt" => Some(5),
        "neoforge" => Some(6),
        _ => None,
    }
}

pub fn search(
    key: &str,
    class: ClassId,
    query: &str,
    mc_version: Option<&str>,
    loader: Option<&str>,
    sort: SortField,
    index: u32,
    page_size: u32,
) -> CfResult<Reply<Vec<Mod>>> {
    let mut url = format!(
        "{API}/mods/search?gameId={GAME_ID}&classId={}&searchFilter={}&sortField={}&index={index}&pageSize={page_size}",
        class as u32,
        encode(query),
        sort as u32
    );
    if let Some(v) = mc_version.filter(|v| !v.is_empty()) {
        url.push_str("&gameVersion=");
        url.push_str(&encode(v));
    }
    if let Some(t) = loader.and_then(loader_type) {
        url.push_str(&format!("&modLoaderType={t}"));
    }
    get(key, url)
}

pub fn get_mod(key: &str, id: u64) -> CfResult<Reply<Mod>> {
    get(key, format!("{API}/mods/{id}"))
}

pub fn files(key: &str, id: u64, mc_version: Option<&str>, loader: Option<&str>) -> CfResult<Reply<Vec<File>>> {
    let mut url = format!("{API}/mods/{id}/files?");
    if let Some(v) = mc_version.filter(|v| !v.is_empty()) {
        url.push_str("&gameVersion=");
        url.push_str(&encode(v));
    }
    if let Some(t) = loader.and_then(loader_type) {
        url.push_str(&format!("&modLoaderType={t}"));
    }
    get(key, url)
}

pub fn file(key: &str, mod_id: u64, file_id: u64) -> CfResult<Reply<File>> {
    get(key, format!("{API}/mods/{mod_id}/files/{file_id}"))
}

pub fn files_bulk(key: &str, ids: &[u64]) -> CfResult<Reply<Vec<File>>> {
    request(key, "POST", format!("{API}/mods/files"), Some(serde_json::json!({"fileIds":ids})))
}

pub fn download_url(key: &str, mod_id: u64, file_id: u64) -> CfResult<Reply<String>> {
    get(key, format!("{API}/mods/{mod_id}/files/{file_id}/download-url"))
}

pub fn distribution(file: &File, mod_page: &str) -> Distribution {
    match file.download_url.clone().filter(|u| !u.is_empty()) {
        Some(url) => Distribution::Allowed(url),
        None => Distribution::Blocked { page_url: mod_page.into() },
    }
}

/// CurseForge's MurmurHash2 fingerprint: bytes 9, 10, 13 and 32 are removed first.
pub fn murmur2(bytes: &[u8]) -> u32 {
    fn filtered(bytes: &[u8]) -> Vec<u8> {
        bytes.iter().copied().filter(|b| !matches!(b, 9 | 10 | 13 | 32)).collect()
    }
    murmur2_filtered(&filtered(bytes), 1)
}

fn murmur2_filtered(data: &[u8], seed: u32) -> u32 {
    const M: u32 = 0x5bd1e995;
    const R: u32 = 24;
    let mut h = seed ^ (data.len() as u32);
    let (chunks, rem) = data.as_chunks::<4>();
    for chunk in chunks {
        let mut k = u32::from_le_bytes(*chunk);
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h = h.wrapping_mul(M);
        h ^= k;
    }
    if rem.len() == 3 {
        h ^= (rem[2] as u32) << 16;
    }
    if rem.len() >= 2 {
        h ^= (rem[1] as u32) << 8;
    }
    if !rem.is_empty() {
        h ^= rem[0] as u32;
        h = h.wrapping_mul(M);
    }
    h ^= h >> 13;
    h = h.wrapping_mul(M);
    h ^ (h >> 15)
}

pub fn fingerprint_file(path: &std::path::Path) -> Result<u32, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    Ok(murmur2(&bytes))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FingerprintMatch {
    pub id: u64,
    #[serde(default)]
    pub file: Option<File>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FingerprintMatches {
    #[serde(default, rename = "isCacheBuilt")]
    pub is_cache_built: bool,
    #[serde(default, rename = "exactMatches")]
    pub exact_matches: Vec<FingerprintMatch>,
    #[serde(default, rename = "exactFingerprints")]
    pub exact_fingerprints: Vec<u32>,
    #[serde(default, rename = "partialMatches")]
    pub partial_matches: Vec<FingerprintMatch>,
    #[serde(default, rename = "partialMatchFingerprints")]
    pub partial_match_fingerprints: std::collections::HashMap<String, Vec<u32>>,
    #[serde(default, rename = "installedFingerprints")]
    pub installed_fingerprints: Vec<u32>,
    #[serde(default, rename = "unmatchedFingerprints")]
    pub unmatched_fingerprints: Vec<u32>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

pub fn fingerprints(key: &str, fingerprints: &[u32]) -> CfResult<Reply<FingerprintMatches>> {
    request(key, "POST", format!("{API}/fingerprints"), Some(serde_json::json!({"fingerprints":fingerprints})))
}

pub fn download_file(
    root: &Root,
    instance: &Instance,
    file: &File,
    url: &str,
    kind: ContentKind,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf, String> {
    let sha1 = file.hashes.iter().find(|h| h.algo == 1).map(|h| h.value.as_str());
    let dest = instance.game_dir(root).join(kind.folder()).join(&file.file_name);
    let path =
        crate::fetch::download(url, &dest, sha1.map_or(crate::fetch::Checksum::None, crate::fetch::Checksum::Sha1), cancel, progress)?;
    crate::content::record_installed(root, instance, &path, "curseforge", &file.mod_id.to_string(), &file.id.to_string(), Some(file.id))?;
    Ok(path)
}

/// Downloads a file and its required dependencies. Dependencies already
/// recorded in the instance are skipped, and dependency records point back to
/// the root project so orphaned dependencies can be identified later.
pub fn download_file_with_dependencies(
    root: &Root,
    instance: &Instance,
    key: &str,
    file: &File,
    url: &str,
    kind: ContentKind,
    mc_version: &str,
    loader: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Vec<PathBuf>, String> {
    let installed = crate::content::installed_project_ids(root, instance, "curseforge");
    let dependencies = resolve_dependencies(key, file, mc_version, loader, &std::collections::HashSet::new()).map_err(|e| e.to_string())?;
    let mut paths = Vec::new();
    for dependency in dependencies {
        if installed.contains(&dependency.mod_id.to_string()) {
            crate::content::add_required_by(root, instance, "curseforge", &dependency.mod_id.to_string(), &file.mod_id.to_string())?;
            continue;
        }
        let url = match distribution(&dependency, "") {
            Distribution::Allowed(url) => url,
            Distribution::Blocked { .. } => {
                return Err(format!("required dependency {} does not allow third-party downloads", dependency.mod_id))
            }
        };
        let path = download_file(root, instance, &dependency, &url, kind, cancel, progress)?;
        crate::content::record_dependency(
            root,
            instance,
            &path,
            "curseforge",
            &dependency.mod_id.to_string(),
            &dependency.id.to_string(),
            Some(dependency.id),
            vec![file.mod_id.to_string()],
        )?;
        paths.push(path);
    }
    paths.push(download_file(root, instance, file, url, kind, cancel, progress)?);
    Ok(paths)
}

/// Required dependencies, recursively. The newest compatible file is chosen
/// for each dependency; ids in `seen` are not repeated.
pub fn resolve_dependencies(
    key: &str,
    file: &File,
    mc_version: &str,
    loader: &str,
    skip: &std::collections::HashSet<u64>,
) -> CfResult<Vec<File>> {
    resolve_dependencies_with(file, skip, &mut |mod_id| files(key, mod_id, Some(mc_version), Some(loader)).map(|reply| reply.data))
}

fn resolve_dependencies_with(
    file: &File,
    skip: &std::collections::HashSet<u64>,
    fetch: &mut dyn FnMut(u64) -> CfResult<Vec<File>>,
) -> CfResult<Vec<File>> {
    fn walk(
        file: &File,
        seen: &mut std::collections::HashSet<u64>,
        out: &mut Vec<File>,
        fetch: &mut dyn FnMut(u64) -> CfResult<Vec<File>>,
    ) -> CfResult<()> {
        for dep in file.dependencies.iter().filter(|d| d.relation_type == 3) {
            if !seen.insert(dep.mod_id) {
                continue;
            }
            let dep_file = fetch(dep.mod_id)?.into_iter().next();
            let Some(dep_file) = dep_file else { continue };
            walk(&dep_file, seen, out, fetch)?;
            out.push(dep_file);
        }
        Ok(())
    }
    let mut seen = skip.clone();
    seen.insert(file.mod_id);
    let mut out = Vec::new();
    walk(file, &mut seen, &mut out, fetch)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mod_and_file() {
        let file: File = serde_json::from_str(include_str!("../tests/fixtures/curseforge-file.json")).unwrap();
        assert_eq!(file.file_name, "sodium.jar");
        assert_eq!(file.dependencies[0].mod_id, 3);
        assert_eq!(distribution(&file, "https://page"), Distribution::Blocked { page_url: "https://page".into() });
    }

    #[test]
    fn parses_fingerprint_matches() {
        let reply: Reply<FingerprintMatches> =
            serde_json::from_str(include_str!("../tests/fixtures/curseforge-fingerprints.json")).unwrap();
        assert_eq!(reply.data.exact_matches[0].file.as_ref().unwrap().file_name, "a.jar");
        assert_eq!(reply.data.exact_fingerprints, vec![123]);
    }

    #[test]
    fn murmur2_has_stable_vectors_and_ignores_whitespace() {
        assert_eq!(murmur2(b""), 1540447798);
        assert_eq!(murmur2(b"abc"), 1621425345);
        assert_eq!(murmur2(b"a b\nc"), murmur2(b"abc"));
        for bytes in [b"".as_slice(), b"abc", b"abcdefghijklmnopqrstuvwxyz", &[0, 1, 2, 3, 4, 5, 6, 7, 255]] {
            let filtered = bytes.iter().copied().filter(|b| !matches!(b, 9 | 10 | 13 | 32)).collect::<Vec<_>>();
            assert_eq!(murmur2(bytes), murmur2::murmur2(&filtered, 1));
        }
    }

    #[test]
    fn empty_key_is_a_typed_missing_key_error() {
        assert!(matches!(search("", ClassId::Mods, "sodium", None, None, SortField::Popularity, 0, 1), Err(CurseForgeError::MissingKey)));
    }

    #[test]
    fn dependency_resolution_is_recursive_and_skips_installed() {
        fn file(id: u64, deps: &[u64]) -> File {
            File {
                id,
                mod_id: id,
                display_name: id.to_string(),
                file_name: format!("{id}.jar"),
                download_url: None,
                hashes: Vec::new(),
                dependencies: deps.iter().map(|mod_id| FileDependency { mod_id: *mod_id, relation_type: 3 }).collect(),
                game_versions: Vec::new(),
                extra: Default::default(),
            }
        }
        let root = file(1, &[2, 3]);
        let mut fetch = |id: u64| match id {
            2 => Ok(vec![file(2, &[4])]),
            3 => Ok(vec![file(3, &[4])]),
            4 => Ok(vec![file(4, &[])]),
            _ => Err(CurseForgeError::Other("missing".into())),
        };
        let resolved = resolve_dependencies_with(&root, &std::collections::HashSet::new(), &mut fetch).unwrap();
        assert_eq!(resolved.iter().map(|f| f.id).collect::<Vec<_>>(), vec![4, 2, 3]);
        let skipped = resolve_dependencies_with(&root, &std::collections::HashSet::from([2]), &mut fetch).unwrap();
        assert!(!skipped.iter().any(|f| f.id == 2));
    }

    #[test]
    fn loader_ids_match_curseforge() {
        assert_eq!(loader_type("forge"), Some(1));
        assert_eq!(loader_type("fabric"), Some(4));
        assert_eq!(loader_type("quilt"), Some(5));
        assert_eq!(loader_type("neoforge"), Some(6));
    }
}
