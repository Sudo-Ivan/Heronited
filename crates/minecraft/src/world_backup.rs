//! World backups: timestamped zip files on disk and snapshots on the saves server.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use heronite_saves::client::{Client, Manifest};
use heronite_saves::snapshot::{self, LocalFile};
use heronite_saves::SnapshotInfo;

use crate::worlds::{copy_dir, World};
use crate::{Instance, Root};

pub const SERVER_SLOT: &str = "world";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalBackup {
    pub id: String,
    pub path: PathBuf,
    pub bytes: u64,
}

pub fn game_id(instance: &Instance, world: &World) -> String {
    format!("minecraft:{}:{}", instance.id, world.folder)
}

pub fn backup_dir(root: &Root, instance: &Instance, world: &World) -> PathBuf {
    root.path().join("backups").join(&instance.id).join(&world.folder)
}

fn timestamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{secs}")
}

pub fn list_local(root: &Root, instance: &Instance, world: &World) -> Vec<LocalBackup> {
    let dir = backup_dir(root, instance, world);
    let mut out: Vec<LocalBackup> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let id = name.strip_suffix(".zip")?.to_string();
            if !id.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(LocalBackup { id, bytes: entry.metadata().ok()?.len(), path })
        })
        .collect();
    out.sort_by(|a, b| b.id.cmp(&a.id));
    out
}

pub fn backup_local(root: &Root, instance: &Instance, world: &World, keep: usize) -> Result<LocalBackup, String> {
    backup_local_cancellable(root, instance, world, keep, &AtomicBool::new(false))
}

pub fn backup_local_cancellable(
    root: &Root,
    instance: &Instance,
    world: &World,
    keep: usize,
    cancel: &AtomicBool,
) -> Result<LocalBackup, String> {
    let dir = backup_dir(root, instance, world);
    fs::create_dir_all(&dir).map_err(|e| format!("could not write {}: {e}", dir.display()))?;
    let id = unique_id(&dir, &timestamp());
    let dest = dir.join(format!("{id}.zip"));
    let tmp = heronite_data::temps::unique_tmp_path(&dest);
    let result = (|| {
        let file = fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut zip = zip::ZipWriter::new(file);
        write_world_zip(&mut zip, &world.path, cancel)?;
        zip.finish().map_err(|e| e.to_string())?;
        heronite_platform::fs::rename_replacing(&tmp, &dest).map_err(|e| format!("could not write {}: {e}", dest.display()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result?;
    for old in list_local(root, instance, world).into_iter().skip(keep.max(1)) {
        let _ = fs::remove_file(old.path);
    }
    Ok(LocalBackup { id, bytes: fs::metadata(&dest).map(|m| m.len()).unwrap_or(0), path: dest })
}

fn unique_id(dir: &Path, base: &str) -> String {
    if !dir.join(format!("{base}.zip")).exists() {
        return base.into();
    }
    for n in 1..100 {
        let id = format!("{base}{n:02}");
        if !dir.join(format!("{id}.zip")).exists() {
            return id;
        }
    }
    format!("{base}x")
}

fn write_world_zip(zip: &mut zip::ZipWriter<fs::File>, dir: &Path, cancel: &AtomicBool) -> Result<(), String> {
    fn go(zip: &mut zip::ZipWriter<fs::File>, dir: &Path, prefix: &str, cancel: &AtomicBool) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".into());
            }
            let path = entry.map_err(|e| e.to_string())?.path();
            let rel = if prefix.is_empty() {
                path.file_name().unwrap_or_default().to_string_lossy().into_owned()
            } else {
                format!("{prefix}/{}", path.file_name().unwrap_or_default().to_string_lossy())
            };
            if path.is_dir() {
                go(zip, &path, &rel, cancel)?;
            } else if path.is_file() {
                zip.start_file(rel, zip::write::SimpleFileOptions::default()).map_err(|e| e.to_string())?;
                zip.write_all(&fs::read(&path).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    go(zip, dir, "", cancel)
}

pub fn restore_local(root: &Root, instance: &Instance, world: &World, backup_id: &str, keep: usize) -> Result<(), String> {
    let backup = list_local(root, instance, world).into_iter().find(|b| b.id == backup_id).ok_or("that backup does not exist")?;
    backup_local(root, instance, world, keep)?;
    clear_dir(&world.path)?;
    extract_world_zip(&backup.path, &world.path)
}

fn clear_dir(path: &Path) -> Result<(), String> {
    fs::create_dir_all(path).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
        } else {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn extract_world_zip(zip_path: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().map_err(|e| e.to_string())?.replace('\\', "/");
        if name.split('/').any(|p| p.is_empty() || p == "." || p == "..") || name.contains(':') {
            return Err(format!("the backup contains an unsafe path: {name}"));
        }
        let path = dest.join(&name);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        heronite_data::temps::write_atomic(&path, &bytes, None).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Files of a world as saves-server paths, relative to the world root.
pub fn snapshot_files(world: &World) -> Result<Vec<LocalFile>, String> {
    let mut out = Vec::new();
    fn go(base: &Path, dir: &Path, prefix: &mut Vec<String>, out: &mut Vec<LocalFile>) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
            let path = entry.map_err(|e| e.to_string())?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            prefix.push(snapshot::escape_name(&name));
            if path.is_dir() {
                go(base, &path, prefix, out)?;
            } else if path.is_file() {
                out.push(LocalFile { path: prefix.join("/"), full: path.strip_prefix(base).map(|_| path.clone()).unwrap_or(path) });
            }
            prefix.pop();
        }
        Ok(())
    }
    go(&world.path, &world.path, &mut Vec::new(), &mut out)?;
    Ok(out)
}

/// Uploads a world snapshot. The caller owns sign-in and passes the server
/// client plus the account limits from `me`.
pub fn backup_server(
    client: &Client,
    me: &heronite_saves::client::Me,
    instance: &Instance,
    world: &World,
    progress: &dyn Fn(u64, u64),
) -> Result<heronite_saves::snapshot::PushOutcome, String> {
    let files = snapshot_files(world)?;
    let app = game_id(instance, world);
    let prepared = snapshot::prepare(files, &me.effective_limits(), "Heronited", &world.name, None).map_err(|e| e.to_string())?;
    snapshot::push(client, me, &app, SERVER_SLOT, prepared, progress).map_err(|e| e.to_string())
}

pub fn list_server(client: &Client, instance: &Instance, world: &World) -> Result<Vec<SnapshotInfo>, String> {
    client.snapshots(&game_id(instance, world), SERVER_SLOT).map_err(|e| e.to_string())
}

/// Downloads and restores one server snapshot. The current world is not
/// removed until every file of the snapshot was downloaded and checked.
pub fn restore_server(client: &Client, instance: &Instance, world: &World, snapshot_id: &str) -> Result<(), String> {
    let app = game_id(instance, world);
    let manifest: Manifest = client.manifest(&app, SERVER_SLOT, snapshot_id).map_err(|e| e.to_string())?;
    let parent = world.path.parent().ok_or("the world has no saves folder")?;
    let tmp = parent.join(format!(".restore-{}", world.folder));
    if tmp.exists() {
        let _ = fs::remove_dir_all(&tmp);
    }
    let result = restore_manifest(client, &app, &manifest, &tmp);
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
        return result;
    }
    let old = parent.join(format!(".before-restore-{}", world.folder));
    if old.exists() {
        let _ = fs::remove_dir_all(&old);
    }
    fs::rename(&world.path, &old).map_err(|e| format!("could not move the current world aside: {e}"))?;
    if let Err(e) = fs::rename(&tmp, &world.path) {
        let _ = fs::rename(&old, &world.path);
        return Err(format!("could not put the restored world in place: {e}"));
    }
    copy_dir(&old, &parent.join(format!("{}.restore-backup", world.folder))).ok();
    let _ = fs::remove_dir_all(&old);
    Ok(())
}

fn restore_manifest(client: &Client, app: &str, manifest: &Manifest, dest: &Path) -> Result<(), String> {
    for file in &manifest.files {
        if !snapshot::is_safe_path(&file.path) {
            return Err(format!("the saves server sent an unsafe path: {}", file.path));
        }
        let rel = snapshot::unescape_path(&file.path);
        let path = dest.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let bytes = if let Some(inline) = &file.inline {
            base64::engine::general_purpose::STANDARD.decode(inline).map_err(|e| e.to_string())?
        } else {
            let mut bytes = Vec::new();
            for chunk in file.chunks.iter().flatten() {
                bytes.extend(client.chunk(app, &chunk.h).map_err(|e| e.to_string())?);
            }
            bytes
        };
        if bytes.len() as i64 != file.size {
            return Err(format!("the saves server sent a damaged file: {}", file.path));
        }
        heronite_data::temps::write_atomic(&path, &bytes, None).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worlds::test_level;

    #[test]
    fn local_backup_restores_and_prunes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = Root::at(tmp.path());
        let instance = Instance::new("Test", "1.20.1");
        let dir = instance.game_dir(&root).join("saves/world");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("level.dat"), test_level("World", 1)).unwrap();
        let world = crate::worlds::list(&root, &instance).unwrap().remove(0);
        let first = backup_local(&root, &instance, &world, 2).unwrap();
        fs::write(world.path.join("new.txt"), b"new").unwrap();
        let second = backup_local(&root, &instance, &world, 2).unwrap();
        fs::remove_file(world.path.join("new.txt")).unwrap();
        fs::write(world.path.join("bad.txt"), b"bad").unwrap();
        restore_local(&root, &instance, &world, &second.id, 2).unwrap();
        assert!(world.path.join("new.txt").is_file());
        assert!(!world.path.join("bad.txt").exists());
        assert!(backup_local(&root, &instance, &world, 2).is_ok());
        assert!(list_local(&root, &instance, &world).len() <= 2);
        assert!(first.path.file_name().is_some());
    }
}
