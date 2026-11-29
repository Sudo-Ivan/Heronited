//! Worlds on disk: listing, metadata, import/export and datapacks.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::nbt::{self, Value};
use crate::{Instance, Root};

#[derive(Debug, Clone, PartialEq)]
pub struct World {
    pub folder: String,
    pub path: PathBuf,
    pub name: String,
    pub last_played: i64,
    pub game_type: i32,
    pub hardcore: bool,
    pub difficulty: i32,
    pub version_name: String,
    pub data_version: i32,
    pub seed: Option<i64>,
    pub size_bytes: u64,
    pub icon: Option<PathBuf>,
}

impl World {
    pub fn game_mode(&self) -> &'static str {
        match self.game_type {
            1 => "creative",
            2 => "adventure",
            3 => "spectator",
            _ => "survival",
        }
    }
}

pub fn list(root: &Root, instance: &Instance) -> Result<Vec<World>, String> {
    let saves = instance.game_dir(root).join("saves");
    let mut out = Vec::new();
    if saves.is_dir() {
        for entry in fs::read_dir(&saves).map_err(|e| format!("could not read {}: {e}", saves.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            if !path.is_dir() || !path.join("level.dat").is_file() {
                continue;
            }
            if let Ok(world) = read_world(&path, instance) {
                out.push(world);
            }
        }
    }
    out.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| a.name.cmp(&b.name)));
    Ok(out)
}

fn read_world(path: &Path, instance: &Instance) -> Result<World, String> {
    let bytes = fs::read(path.join("level.dat")).map_err(|e| e.to_string())?;
    let nbt = nbt::read_gz(&bytes)?;
    let data = nbt.get("Data").unwrap_or(&nbt);
    let int = |key: &str| data.get(key).and_then(Value::as_i32).unwrap_or(0);
    let seed = data
        .get("RandomSeed")
        .and_then(Value::as_i64)
        .or_else(|| data.get("WorldGenSettings").and_then(|v| v.get("seed")).and_then(Value::as_i64));
    Ok(World {
        folder: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        path: path.into(),
        name: data.get("LevelName").and_then(Value::as_str).unwrap_or("World").into(),
        last_played: data.get("LastPlayed").and_then(Value::as_i64).unwrap_or(0),
        game_type: int("GameType"),
        hardcore: data.get("hardcore").is_some_and(|v| matches!(v, Value::Byte(1))),
        difficulty: int("Difficulty"),
        version_name: data.get("Version").and_then(|v| v.get("Name")).and_then(Value::as_str).unwrap_or(&instance.mc_version).into(),
        data_version: data.get("DataVersion").and_then(Value::as_i32).unwrap_or(0),
        seed,
        size_bytes: size(path, 2_000_000_000),
        icon: path.join("icon.png").is_file().then(|| path.join("icon.png")),
    })
}

fn size(path: &Path, cap: u64) -> u64 {
    fn go(path: &Path, total: &mut u64, cap: u64) {
        if *total >= cap {
            return;
        }
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                let p = entry.path();
                if let Ok(meta) = entry.metadata() {
                    if meta.is_file() {
                        *total = total.saturating_add(meta.len()).min(cap);
                    } else if meta.is_dir() {
                        go(&p, total, cap);
                    }
                }
            }
        }
    }
    let mut total = 0;
    go(path, &mut total, cap);
    total
}

fn data_mut(root: &mut Value) -> Result<&mut Value, String> {
    if root.get("Data").is_some() {
        root.get_mut("Data").ok_or_else(|| "the level data is missing".into())
    } else {
        Ok(root)
    }
}

/// Renames the displayed world name. The previous `level.dat` is kept as
/// `level.dat.bak` and the replacement is atomic.
pub fn rename(world: &World, name: &str) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("the world name is empty".into());
    }
    let file = world.path.join("level.dat");
    let bytes = fs::read(&file).map_err(|e| format!("could not read {}: {e}", file.display()))?;
    let mut root = nbt::read_gz(&bytes)?;
    data_mut(&mut root)?.set("LevelName", Value::String(name.trim().into()));
    let backup = world.path.join("level.dat.bak");
    fs::write(&backup, &bytes).map_err(|e| format!("could not write {}: {e}", backup.display()))?;
    let encoded = nbt::write_gz(&root)?;
    heronite_data::temps::write_atomic(&file, &encoded, None).map_err(|e| format!("could not write {}: {e}", file.display()))
}

pub fn copy_world(world: &World, name: &str) -> Result<PathBuf, String> {
    let parent = world.path.parent().ok_or("the world has no saves folder")?;
    let folder = unique_folder(parent, &crate::instance::slug(name));
    copy_dir(&world.path, &folder)?;
    let mut copy = read_world(&folder, &Instance::new("", ""))?;
    rename(&copy, name)?;
    copy.name = name.into();
    Ok(folder)
}

pub fn delete(world: &World) -> Result<(), String> {
    fs::remove_dir_all(&world.path).map_err(|e| format!("could not delete {}: {e}", world.path.display()))
}

pub fn datapacks(world: &World) -> Result<Vec<String>, String> {
    let dir = world.path.join("datapacks");
    let mut out = Vec::new();
    if dir.is_dir() {
        for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            if entry.path().is_dir() || entry.path().extension().is_some_and(|x| x == "zip") {
                out.push(entry.file_name().to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    Ok(out)
}

pub fn add_datapack(world: &World, source: &Path) -> Result<PathBuf, String> {
    if !(source.is_dir() || source.extension().is_some_and(|x| x == "zip")) {
        return Err("a datapack must be a zip file or folder".into());
    }
    let dir = world.path.join("datapacks");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = source.file_name().ok_or("the datapack has no file name")?;
    let dest = dir.join(name);
    if source.is_dir() {
        copy_dir(source, &dest)?;
    } else {
        fs::copy(source, &dest).map_err(|e| format!("could not copy {}: {e}", source.display()))?;
    }
    Ok(dest)
}

pub fn remove_datapack(world: &World, name: &str) -> Result<(), String> {
    if name.contains('/') || name.contains('\\') || name == ".." {
        return Err("the datapack name is unsafe".into());
    }
    let path = world.path.join("datapacks").join(name);
    if path.is_dir() {
        fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
    } else if path.is_file() {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn export_zip(world: &World, dest: &Path) -> Result<(), String> {
    export_zip_cancellable(world, dest, &AtomicBool::new(false))
}

pub fn export_zip_cancellable(world: &World, dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = heronite_data::temps::unique_tmp_path(dest);
    let result = (|| {
        let file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipWriter::new(file);
        add_dir_to_zip(&mut zip, &world.path, &world.folder, cancel)?;
        zip.finish().map_err(|e| e.to_string())?;
        heronite_platform::fs::rename_replacing(&tmp, dest).map_err(|e| format!("could not write {}: {e}", dest.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn add_dir_to_zip(zip: &mut zip::ZipWriter<fs::File>, dir: &Path, prefix: &str, cancel: &AtomicBool) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let path = entry.map_err(|e| e.to_string())?.path();
        let rel = format!("{prefix}/{}", path.file_name().unwrap_or_default().to_string_lossy());
        if path.is_dir() {
            add_dir_to_zip(zip, &path, &rel, cancel)?;
        } else if path.is_file() {
            zip.start_file(rel, zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
            zip.write_all(&fs::read(&path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

pub fn import_zip(root: &Root, instance: &Instance, zip_path: &Path) -> Result<PathBuf, String> {
    import_zip_cancellable(root, instance, zip_path, &AtomicBool::new(false))
}

pub fn import_zip_cancellable(root: &Root, instance: &Instance, zip_path: &Path, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let file = fs::File::open(zip_path).map_err(|e| format!("could not read {}: {e}", zip_path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut prefix = None;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
        if name.ends_with("level.dat") {
            prefix = name.strip_suffix("level.dat").map(str::to_string);
            break;
        }
    }
    let prefix = prefix.ok_or("the zip does not contain a level.dat")?;
    let folder_name = prefix.trim_end_matches('/').rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("world");
    let saves = instance.game_dir(root).join("saves");
    fs::create_dir_all(&saves).map_err(|e| e.to_string())?;
    let dest = unique_folder(&saves, folder_name);
    for i in 0..zip.len() {
        if cancel.load(Ordering::Relaxed) {
            let _ = fs::remove_dir_all(&dest);
            return Err("cancelled".into());
        }
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
        if entry.is_dir() || !name.starts_with(&prefix) {
            continue;
        }
        let rel = safe_rel(&name[prefix.len()..])?;
        if rel.is_empty() {
            continue;
        }
        let path = dest.join(&rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        heronite_data::temps::write_atomic(&path, &bytes, None).map_err(|e| e.to_string())?;
    }
    Ok(dest)
}

pub fn import_folder(root: &Root, instance: &Instance, source: &Path) -> Result<PathBuf, String> {
    import_folder_cancellable(root, instance, source, &AtomicBool::new(false))
}

pub fn import_folder_cancellable(root: &Root, instance: &Instance, source: &Path, cancel: &AtomicBool) -> Result<PathBuf, String> {
    let source = if source.join("level.dat").is_file() {
        source.to_path_buf()
    } else {
        find_level_dir(source).ok_or("the folder does not contain a level.dat")?
    };
    let saves = instance.game_dir(root).join("saves");
    fs::create_dir_all(&saves).map_err(|e| e.to_string())?;
    let name = source.file_name().unwrap_or_default().to_string_lossy();
    let dest = unique_folder(&saves, &name);
    copy_dir_cancellable(&source, &dest, cancel)?;
    Ok(dest)
}

fn find_level_dir(path: &Path) -> Option<PathBuf> {
    for entry in fs::read_dir(path).ok()? {
        let p = entry.ok()?.path();
        if p.is_dir() {
            if p.join("level.dat").is_file() {
                return Some(p);
            }
            if let Some(found) = find_level_dir(&p) {
                return Some(found);
            }
        }
    }
    None
}

fn safe_rel(rel: &str) -> Result<String, String> {
    let rel = rel.trim_start_matches('/');
    if rel.split('/').any(|p| p.is_empty() || p == "." || p == "..") || rel.contains(':') {
        return Err(format!("the world zip contains an unsafe path: {rel}"));
    }
    Ok(rel.into())
}

fn unique_folder(parent: &Path, wanted: &str) -> PathBuf {
    let base = if wanted.is_empty() { "world" } else { wanted };
    let mut out = parent.join(base);
    for i in 2..1000 {
        if !out.exists() {
            return out;
        }
        out = parent.join(format!("{base}-{i}"));
    }
    out
}

pub fn copy_dir(source: &Path, dest: &Path) -> Result<(), String> {
    copy_dir_cancellable(source, dest, &AtomicBool::new(false))
}

pub fn copy_dir_cancellable(source: &Path, dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    for entry in fs::read_dir(source).map_err(|e| format!("could not read {}: {e}", source.display()))? {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let path = entry.map_err(|e| e.to_string())?.path();
        let target = dest.join(path.file_name().unwrap_or_default());
        if path.is_dir() {
            copy_dir_cancellable(&path, &target, cancel)?;
        } else if path.is_file() {
            fs::copy(&path, &target).map_err(|e| format!("could not copy {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub fn test_level(name: &str, data_version: i32) -> Vec<u8> {
    let data = Value::Compound(vec![
        ("LevelName".into(), Value::String(name.into())),
        ("LastPlayed".into(), Value::Long(123)),
        ("GameType".into(), Value::Int(0)),
        ("hardcore".into(), Value::Byte(0)),
        ("Difficulty".into(), Value::Int(2)),
        ("DataVersion".into(), Value::Int(data_version)),
        ("Version".into(), Value::Compound(vec![("Name".into(), Value::String("1.20.1".into()))])),
        ("RandomSeed".into(), Value::Long(42)),
    ]);
    nbt::write_gz(&Value::Compound(vec![("Data".into(), data)])).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, Root, Instance, World) {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        let instance = Instance::new("Test", "1.20.1");
        let dir = instance.game_dir(&root).join("saves/world");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("level.dat"), test_level("World", 3200)).unwrap();
        let world = list(&root, &instance).unwrap().remove(0);
        (tmp, root, instance, world)
    }

    #[test]
    fn reads_and_renames_world() {
        let (_t, _r, _i, world) = fixture();
        assert_eq!(world.name, "World");
        assert_eq!(world.seed, Some(42));
        rename(&world, "New name").unwrap();
        assert!(world.path.join("level.dat.bak").is_file());
        assert_eq!(read_world(&world.path, &Instance::new("", "")).unwrap().name, "New name");
    }

    #[test]
    fn export_import_roundtrip() {
        let (_t, root, instance, world) = fixture();
        let zip_path = world.path.parent().unwrap().join("world.zip");
        export_zip(&world, &zip_path).unwrap();
        let imported = import_zip(&root, &instance, &zip_path).unwrap();
        assert!(imported.join("level.dat").is_file());
        assert_ne!(imported, world.path);
    }

    #[test]
    fn traversal_is_rejected() {
        let (_t, root, instance, world) = fixture();
        let zip_path = world.path.parent().unwrap().join("bad.zip");
        let file = fs::File::create(&zip_path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        zip.start_file("world/level.dat", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(&fs::read(world.path.join("level.dat")).unwrap()).unwrap();
        zip.start_file("world/../evil", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(b"bad").unwrap();
        zip.finish().unwrap();
        assert!(import_zip(&root, &instance, &zip_path).is_err());
    }
    #[test]
    fn export_can_be_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("world");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("level.dat"), test_level("World", 1)).unwrap();
        let root = Root::at(tmp.path());
        let instance = Instance::new("Test", "1.20.1");
        let world = read_world(&dir, &instance).unwrap();
        let cancel = AtomicBool::new(true);
        assert_eq!(export_zip_cancellable(&world, &tmp.path().join("world.zip"), &cancel), Err("cancelled".into()));
        let _ = root;
    }
}
