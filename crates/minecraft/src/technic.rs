//! Technic Platform and Solder metadata. Only packs exposing downloadable
//! files are installable.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Digest;

use crate::instance::Instance;
use crate::{Progress, Root};

pub const API: &str = "https://api.technicpack.net";
pub const BUILD: &str = "heronited";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchResult {
    #[serde(default)]
    pub modpacks: Vec<SearchHit>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "displayName")]
    pub display_name: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub minecraft: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub runs: u64,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Pack {
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "displayName")]
    pub display_name: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub minecraft: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub solder: Option<String>,
    #[serde(default)]
    pub icon: Option<Asset>,
    #[serde(default)]
    pub logo: Option<Asset>,
    #[serde(default)]
    pub background: Option<Asset>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub downloads: u64,
    #[serde(default)]
    pub runs: u64,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Asset {
    #[serde(default)]
    pub url: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SolderBuild {
    #[serde(default)]
    pub minecraft: String,
    #[serde(default)]
    pub mods: Vec<SolderMod>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SolderMod {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub md5: String,
    #[serde(default)]
    pub url: String,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.') { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

pub fn search(query: &str) -> Result<SearchResult, String> {
    crate::http::get_json(&format!("{API}/search?q={}&build={BUILD}", encode(query))).map_err(|e| e.to_string())
}

pub fn pack(slug: &str) -> Result<Pack, String> {
    crate::http::get_json(&format!("{API}/modpack/{}?build={BUILD}", encode(slug))).map_err(|e| e.to_string())
}

pub fn solder_build(solder: &str, slug: &str, build: &str) -> Result<SolderBuild, String> {
    crate::http::get_json(&format!("{}/modpack/{}/{}", solder.trim_end_matches('/'), encode(slug), encode(build)))
        .map_err(|e| e.to_string())
}

pub fn safe_member_path(base: &Path, name: &str) -> Option<PathBuf> {
    let mut out = base.to_path_buf();
    for part in Path::new(name).components() {
        match part {
            std::path::Component::Normal(p) => out.push(p),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(out)
}

pub fn extract_zip_safe(zip_path: &Path, dest: &Path) -> Result<usize, String> {
    extract_zip_safe_with_cancel(zip_path, dest, &AtomicBool::new(false))
}

fn extract_zip_safe_with_cancel(zip_path: &Path, dest: &Path, cancel: &AtomicBool) -> Result<usize, String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("could not read {}: {e}", zip_path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("{} is not a zip: {e}", zip_path.display()))?;
    let mut count = 0;
    for i in 0..zip.len() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("the extraction was cancelled".into());
        }
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
        if entry.is_dir() {
            continue;
        }
        let Some(path) = safe_member_path(dest, &name) else {
            return Err(format!("the zip contains an unsafe path: {name}"));
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| format!("could not read {name}: {e}"))?;
        heronite_data::temps::write_atomic(&path, &bytes, None).map_err(|e| format!("could not write {}: {e}", path.display()))?;
        count += 1;
    }
    Ok(count)
}

/// Installs a direct Technic client zip over the instance game directory.
/// Old `bin/modpack.jar` Forge packaging is extracted as-is; mapping it to a
/// loader install is a later best-effort step.
pub fn install_pack_zip(root: &Root, instance: &Instance, zip_path: &Path, cancel: &AtomicBool) -> Result<usize, String> {
    extract_zip_safe_with_cancel(zip_path, &instance.game_dir(root), cancel)
}

pub fn download_pack_zip(
    root: &Root,
    instance: &Instance,
    url: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf, String> {
    let name = url.rsplit('/').next().filter(|n| n.ends_with(".zip")).unwrap_or("modpack.zip");
    let dest = root.cache_dir().join("technic").join(format!("{}-{name}", instance.id));
    crate::fetch::download(url, &dest, crate::fetch::Checksum::None, cancel, progress)
}

/// Downloads every mod zip a Solder build lists and extracts it over the game dir.
pub fn install_solder(
    root: &Root,
    instance: &Instance,
    build: &SolderBuild,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<usize, String> {
    let mut extracted = 0;
    for (i, module) in build.mods.iter().enumerate() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("the download was cancelled".into());
        }
        let cache = root.cache_dir().join("technic-solder").join(format!("{}-{}.zip", module.name, module.version));
        let zip_path = crate::fetch::download(&module.url, &cache, crate::fetch::Checksum::None, cancel, progress)?;
        if !module.md5.is_empty() {
            let bytes = fs::read(&zip_path).map_err(|e| e.to_string())?;
            let digest: [u8; 16] = md5::Md5::digest(&bytes).into();
            let md5 = digest.iter().map(|b| format!("{b:02x}")).collect::<String>();
            if !md5.eq_ignore_ascii_case(&module.md5) {
                let _ = fs::remove_file(&zip_path);
                return Err(format!("{} downloaded with the wrong md5", module.name));
            }
        }
        extracted += extract_zip_safe_with_cancel(&zip_path, &instance.game_dir(root), cancel)?;
        progress(Progress { done: i as u64 + 1, total: build.mods.len() as u64 });
    }
    Ok(extracted)
}

/// Downloads and installs a Technic pack with the method its metadata exposes.
/// Solder packs are used when the pack has both URLs. Direct client zips are
/// extracted as-is; old bin/modpack.jar loader conversion remains best-effort.
pub fn install_pack(
    root: &Root,
    instance: &Instance,
    pack: &Pack,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    if let Some(solder) = pack.solder.as_deref().filter(|s| !s.trim().is_empty()) {
        let build = solder_build(solder, &pack.name, &pack.version)?;
        install_solder(root, instance, &build, cancel, progress)?;
        return Ok(());
    }
    let url = pack.url.as_deref().filter(|u| !u.trim().is_empty()).ok_or("this Technic pack does not expose a downloadable zip")?;
    let zip = download_pack_zip(root, instance, url, cancel, progress)?;
    install_pack_zip(root, instance, &zip, cancel)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parses_pack_and_solder() {
        let pack: Pack = serde_json::from_str(include_str!("../tests/fixtures/technic-pack.json")).unwrap();
        assert_eq!(pack.name, "testpack");
        let solder: SolderBuild = serde_json::from_str(include_str!("../tests/fixtures/technic-solder.json")).unwrap();
        assert_eq!(solder.mods[0].name, "mod");
    }

    #[test]
    fn safe_extraction_rejects_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("bad.zip");
        let file = fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("../evil.txt", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"evil").unwrap();
        zip.finish().unwrap();
        assert!(extract_zip_safe(&zip_path, dir.path()).is_err());
        assert_eq!(safe_member_path(Path::new("/mc"), "mods/a.jar"), Some(PathBuf::from("/mc/mods/a.jar")));
        assert_eq!(safe_member_path(Path::new("/mc"), "../a"), None);
    }
}
