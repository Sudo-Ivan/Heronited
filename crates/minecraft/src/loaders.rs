//! Mod loader metadata and installer helpers.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

use crate::fetch::{self, Checksum};
use crate::instance::Loader;
use crate::versions::VersionJson;
use crate::{Progress, Root};

#[derive(Debug, Deserialize)]
struct LoaderRows {
    loader: LoaderRow,
}

#[derive(Debug, Deserialize)]
struct LoaderRow {
    version: String,
}

/// Fabric loader versions for one Minecraft version, newest first.
pub fn fabric_versions(mc_version: &str) -> Result<Vec<String>, String> {
    let rows: Vec<LoaderRows> = crate::http::get_json(&format!("https://meta.fabricmc.net/v2/versions/loader/{mc_version}"))?;
    Ok(rows.into_iter().map(|r| r.loader.version).collect())
}

/// Quilt loader versions for one Minecraft version, newest first.
pub fn quilt_versions(mc_version: &str) -> Result<Vec<String>, String> {
    let rows: Vec<LoaderRows> = crate::http::get_json(&format!("https://meta.quiltmc.org/v3/versions/loader/{mc_version}"))?;
    Ok(rows.into_iter().map(|r| r.loader.version).collect())
}

/// The Fabric profile: a version JSON inheriting the vanilla one.
pub fn fabric_profile(mc_version: &str, loader_version: &str) -> Result<VersionJson, String> {
    crate::http::get_json(&format!("https://meta.fabricmc.net/v2/versions/loader/{mc_version}/{loader_version}/profile/json"))
        .map_err(Into::into)
}

/// The Quilt profile: a version JSON inheriting the vanilla one.
pub fn quilt_profile(mc_version: &str, loader_version: &str) -> Result<VersionJson, String> {
    crate::http::get_json(&format!("https://meta.quiltmc.org/v3/versions/loader/{mc_version}/{loader_version}/profile/json"))
        .map_err(Into::into)
}

/// Versions in a Maven `maven-metadata.xml` document.
pub fn parse_maven_versions(text: &str) -> Result<Vec<String>, String> {
    let doc = roxmltree::Document::parse(text).map_err(|e| format!("the Maven metadata is corrupt: {e}"))?;
    Ok(doc
        .descendants()
        .filter(|n| n.has_tag_name("version"))
        .filter_map(|n| n.text().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
        .collect())
}

/// Forge versions for one MC version (`<mc>-<loader>` rows).
pub fn forge_versions(mc_version: &str) -> Result<Vec<String>, String> {
    let text = get_text("https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml")?;
    Ok(parse_maven_versions(&text)?.into_iter().filter(|v| v.starts_with(&format!("{mc_version}-"))).collect())
}

/// NeoForge versions whose first part matches the MC line (`21.1.x` for 1.21.1).
pub fn neoforge_versions(mc_version: &str) -> Result<Vec<String>, String> {
    let text = get_text("https://maven.neoforged.net/releases/net/neoforged/neoforge/maven-metadata.xml")?;
    let short = mc_version.strip_prefix("1.").unwrap_or(mc_version);
    Ok(parse_maven_versions(&text)?.into_iter().filter(|v| v.starts_with(&format!("{short}."))).collect())
}

fn get_text(url: &str) -> Result<String, String> {
    crate::http::get_text(url, 8 * 1024 * 1024).map_err(Into::into)
}

/// Child profile over its vanilla parent: child arguments and libraries are
/// appended, its main class wins, and the result no longer inherits.
pub fn merge_inherited(child: &VersionJson, parent: &VersionJson) -> VersionJson {
    let mut out = parent.clone();
    out.id = if child.id.is_empty() { parent.id.clone() } else { child.id.clone() };
    if !child.main_class.is_empty() {
        out.main_class = child.main_class.clone();
    }
    if let Some(args) = child.minecraft_arguments.as_ref().filter(|_| out.minecraft_arguments.is_none()) {
        out.minecraft_arguments = Some(args.clone());
    }
    out.arguments.game.extend(child.arguments.game.iter().cloned());
    out.arguments.jvm.extend(child.arguments.jvm.iter().cloned());
    out.libraries.extend(child.libraries.iter().cloned());
    if child.asset_index.is_some() {
        out.asset_index = child.asset_index.clone();
    }
    if child.downloads.client.is_some() {
        out.downloads = child.downloads.clone();
    }
    if child.java_version.major_version > 0 {
        out.java_version = child.java_version.clone();
    }
    if !child.logging.client.argument.is_empty() {
        out.logging = child.logging.clone();
    }
    if child.kind != crate::versions::VersionKind::Release {
        out.kind = child.kind;
    }
    out.inherits_from = None;
    out
}

fn installer_url(kind: Loader, version: &str) -> Option<String> {
    match kind {
        Loader::Forge => Some(format!("https://maven.minecraftforge.net/net/minecraftforge/forge/{version}/forge-{version}-installer.jar")),
        Loader::NeoForge => {
            Some(format!("https://maven.neoforged.net/releases/net/neoforged/neoforge/{version}/neoforge-{version}-installer.jar"))
        }
        _ => None,
    }
}

/// Runs a Forge or NeoForge installer headless and reads the version JSON it
/// produced. The installer itself decides the exact files it writes.
pub fn install_forge_like(
    root: &Root,
    java: &Path,
    kind: Loader,
    version: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<VersionJson, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("the install was cancelled".into());
    }
    let url = installer_url(kind, version).ok_or("only Forge and NeoForge have installer jars")?;
    let name = url.rsplit('/').next().unwrap_or("installer.jar");
    let jar = root.cache_dir().join("loader-installers").join(name);
    let checksum = crate::http::get_text(&format!("{url}.sha1"), 1024)
        .ok()
        .and_then(|text| text.split_whitespace().next().map(str::to_string))
        .filter(|sum| sum.len() == 40);
    let checksum = checksum.as_deref().map(Checksum::Sha1).unwrap_or(Checksum::None);
    fetch::download(&url, &jar, checksum, cancel, progress)?;
    let before = version_dirs(root);
    let status = Command::new(java)
        .arg("-jar")
        .arg(&jar)
        .arg("--installClient")
        .arg(root.path())
        .current_dir(root.path())
        .status()
        .map_err(|e| format!("could not run the loader installer: {e}"))?;
    if !status.success() {
        return Err(format!("the loader installer exited with {status}"));
    }
    let after = version_dirs(root);
    let new = after.into_iter().find(|p| !before.contains(p)).or_else(|| {
        fs::read_dir(root.versions_dir())
            .ok()?
            .flatten()
            .map(|e| e.path())
            .find(|p| p.join(format!("{}.json", p.file_name().unwrap_or_default().to_string_lossy())).is_file())
    });
    let dir = new.ok_or("the loader installer did not write a version")?;
    let id = dir.file_name().unwrap_or_default().to_string_lossy();
    let text = fs::read_to_string(dir.join(format!("{id}.json"))).map_err(|e| format!("could not read the loader version JSON: {e}"))?;
    VersionJson::parse(&text)
}

fn version_dirs(root: &Root) -> Vec<PathBuf> {
    fs::read_dir(root.versions_dir())
        .map(|entries| entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::VersionJson;

    #[test]
    fn maven_versions_parse() {
        let xml = r#"<?xml version="1.0"?><metadata><versioning><versions><version>1.20.1-47.2.0</version><version>1.20.1-47.3.0</version></versions></versioning></metadata>"#;
        assert_eq!(parse_maven_versions(xml).unwrap(), vec!["1.20.1-47.2.0", "1.20.1-47.3.0"]);
    }

    #[test]
    fn child_arguments_and_libraries_append_and_main_class_wins() {
        let mut parent = VersionJson::parse(&std::fs::read_to_string("tests/fixtures/modern.json").unwrap()).unwrap();
        parent.libraries.truncate(1);
        let child = VersionJson::parse(
            r#"{"id":"fabric-loader-0.16.9-1.21.4","inheritsFrom":"1.21.4","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient","arguments":{"game":["--fabric","x"],"jvm":["-Dfabric=y"]},"libraries":[{"name":"net.fabricmc:loader:0.16.9"}]}"#,
        )
        .unwrap();
        let merged = merge_inherited(&child, &parent);
        assert_eq!(merged.id, "fabric-loader-0.16.9-1.21.4");
        assert_eq!(merged.main_class, "net.fabricmc.loader.impl.launch.knot.KnotClient");
        assert_eq!(merged.inherits_from, None);
        assert_eq!(merged.arguments.game.len(), parent.arguments.game.len() + 2);
        assert_eq!(merged.arguments.jvm.len(), parent.arguments.jvm.len() + 1);
        assert_eq!(merged.libraries.len(), 2);
        assert_eq!(merged.libraries[1].name, "net.fabricmc:loader:0.16.9");
    }

    #[test]
    fn installer_urls_match_the_mavens() {
        assert_eq!(
            installer_url(Loader::Forge, "1.20.1-47.3.0").unwrap(),
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.20.1-47.3.0/forge-1.20.1-47.3.0-installer.jar"
        );
        assert_eq!(
            installer_url(Loader::NeoForge, "21.1.95").unwrap(),
            "https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.95/neoforge-21.1.95-installer.jar"
        );
    }
}
