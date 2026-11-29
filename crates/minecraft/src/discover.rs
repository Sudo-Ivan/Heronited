//! Discovery and import of Prism-family instances.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;

use crate::worlds::copy_dir;
use crate::{Instance, Loader, Root, Source};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredInstance {
    pub launcher: String,
    pub name: String,
    pub path: PathBuf,
    pub mc_version: String,
    pub loader: Loader,
    pub loader_version: Option<String>,
    pub memory_mb: Option<u32>,
    pub java_args: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportMode {
    Copy,
    Link,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
}

/// Usual install locations on Linux and Windows. Flatpak Prism and Freesm are included.
pub fn launcher_roots() -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Some(home) = home() {
        if cfg!(windows) {
            if let Some(appdata) = std::env::var_os("APPDATA") {
                let appdata = PathBuf::from(appdata);
                for (name, folder) in [
                    ("Prism Launcher", "PrismLauncher"),
                    ("FreesmLauncher", "FreesmLauncher"),
                    ("MultiMC", "MultiMC"),
                    ("PolyMC", "PolyMC"),
                ] {
                    out.push((name.into(), appdata.join(folder).join("instances")));
                }
            }
        } else {
            for (name, folder) in
                [("Prism Launcher", "PrismLauncher"), ("FreesmLauncher", "FreesmLauncher"), ("MultiMC", "multimc"), ("PolyMC", "polymc")]
            {
                out.push((name.into(), home.join(".local/share").join(folder).join("instances")));
            }
            out.push((
                "Prism Launcher (Flatpak)".into(),
                home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher/instances"),
            ));
            out.push((
                "FreesmLauncher (Flatpak)".into(),
                home.join(".var/app/org.freesmlauncher.FreesmLauncher/data/FreesmLauncher/instances"),
            ));
        }
    }
    out
}

pub fn discover() -> Vec<DiscoveredInstance> {
    let mut out = Vec::new();
    for (launcher, root) in launcher_roots() {
        out.extend(scan_root(&launcher, &root));
    }
    out.sort_by_key(|item| item.name.to_lowercase());
    out
}

pub fn scan_root(launcher: &str, root: &Path) -> Vec<DiscoveredInstance> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && path.join("instance.cfg").is_file() {
                if let Some(instance) = read_prism(launcher, &path) {
                    out.push(instance);
                }
            }
        }
    }
    out
}

fn cfg_values(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            (!line.is_empty() && !line.starts_with('#') && !line.starts_with('['))
                .then(|| line.split_once('=').map(|(k, v)| (k.into(), v.into())))
                .flatten()
        })
        .collect()
}

fn cfg_get<'a>(entries: &'a [(String, String)], key: &str) -> Option<&'a str> {
    entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

pub fn read_prism(launcher: &str, path: &Path) -> Option<DiscoveredInstance> {
    let cfg = fs::read_to_string(path.join("instance.cfg")).ok()?;
    let entries = cfg_values(&cfg);
    let name = cfg_get(&entries, "name").unwrap_or_else(|| path.file_name().and_then(|n| n.to_str()).unwrap_or("Instance")).to_string();
    let pack: Json = serde_json::from_str(&fs::read_to_string(path.join("mmc-pack.json")).ok()?).ok().unwrap_or_default();
    let mut mc_version = String::new();
    let mut loader = Loader::None;
    let mut loader_version = None;
    for component in pack.get("components").and_then(Json::as_array).into_iter().flatten() {
        let uid = component.get("uid").and_then(Json::as_str).unwrap_or_default();
        let version =
            component.get("version").or_else(|| component.get("cachedVersion")).and_then(Json::as_str).unwrap_or_default().to_string();
        match uid {
            "net.minecraft" => mc_version = version,
            "net.fabricmc.fabric-loader" => {
                loader = Loader::Fabric;
                loader_version = Some(version);
            }
            "org.quiltmc.quilt-loader" => {
                loader = Loader::Quilt;
                loader_version = Some(version);
            }
            "net.minecraftforge" => {
                loader = Loader::Forge;
                loader_version = Some(version);
            }
            "net.neoforged" => {
                loader = Loader::NeoForge;
                loader_version = Some(version);
            }
            _ => {}
        }
    }
    let memory =
        cfg_get(&entries, "MaxMemAlloc").and_then(|v| v.parse().ok()).filter(|_| cfg_get(&entries, "OverrideMemory") == Some("true"));
    let java_args = cfg_get(&entries, "JvmArgs").map(|v| v.split_whitespace().map(str::to_string).collect()).unwrap_or_default();
    Some(DiscoveredInstance {
        launcher: launcher.into(),
        name,
        path: path.into(),
        mc_version,
        loader,
        loader_version,
        memory_mb: memory,
        java_args,
    })
}

/// Imports by copying the game folder. `Link` is rejected: moving or deleting
/// the source launcher instance would otherwise break this instance silently.
pub fn import_instance(root: &Root, discovered: &DiscoveredInstance, mode: ImportMode) -> Result<Instance, String> {
    if mode == ImportMode::Link {
        return Err("linked Prism imports are not supported; copy the instance instead".into());
    }
    let mut instance = Instance::new(&discovered.name, if discovered.mc_version.is_empty() { "1.20.1" } else { &discovered.mc_version });
    instance.loader = discovered.loader;
    instance.loader_version = discovered.loader_version.clone();
    instance.max_memory_mb = discovered.memory_mb.unwrap_or(4096);
    instance.extra_jvm_args = discovered.java_args.clone();
    instance.source = Source::Imported;
    let instance = crate::instance::create(root, &instance)?;
    let game =
        if discovered.path.join(".minecraft").is_dir() { discovered.path.join(".minecraft") } else { discovered.path.join("minecraft") };
    if game.is_dir() {
        copy_dir(&game, &instance.game_dir(root))?;
    }
    Ok(instance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_and_imports_fake_prism() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("instances/test");
        fs::create_dir_all(src.join(".minecraft/saves")).unwrap();
        fs::write(src.join("instance.cfg"), "name=Test Pack\nOverrideMemory=true\nMaxMemAlloc=6144\nJvmArgs=-XX:+UseG1GC -Dtest=x\n")
            .unwrap();
        fs::write(
            src.join("mmc-pack.json"),
            r#"{"components":[{"uid":"net.minecraft","version":"1.21.4"},{"uid":"net.fabricmc.fabric-loader","cachedVersion":"0.16.9"}]}"#,
        )
        .unwrap();
        fs::write(src.join(".minecraft/options.txt"), "renderDistance:12\n").unwrap();
        let found = scan_root("Prism Launcher", &tmp.path().join("instances"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].loader, Loader::Fabric);
        assert_eq!(found[0].memory_mb, Some(6144));
        let root = Root::at(tmp.path().join("hero"));
        let imported = import_instance(&root, &found[0], ImportMode::Copy).unwrap();
        assert!(imported.game_dir(&root).join("options.txt").is_file());
        assert!(import_instance(&root, &found[0], ImportMode::Link).is_err());
    }
}
