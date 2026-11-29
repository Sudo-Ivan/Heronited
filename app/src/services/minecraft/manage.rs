//! Worlds, servers, screenshots, crash reports, logs and external instance
//! discovery behind the Minecraft service.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::*;
use heronite_i18n::tr;
use heronite_minecraft::discover::{self, DiscoveredInstance, ImportMode};
use heronite_minecraft::servers::{self, Server, ServerStatus};
use heronite_minecraft::tuning::{self, CrashReport, LogFile, Screenshot};
use heronite_minecraft::world_backup;
use heronite_minecraft::worlds::{self, World};
use heronite_minecraft::Root;

use super::{JobKind, MinecraftService, Op, Outcome};

#[derive(Clone, Debug, Default)]
pub struct InstanceMedia {
    pub instance_id: String,
    pub screenshots: Vec<Screenshot>,
    pub crashes: Vec<CrashReport>,
    pub logs: Vec<LogFile>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldBackupEntry {
    pub id: String,
    pub label: String,
    pub bytes: u64,
    pub server: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DiscoveredInstances(pub Vec<DiscoveredInstance>);

fn instance(root: &Root, id: &str) -> Result<heronite_minecraft::Instance, String> {
    heronite_minecraft::instance::load(root, id)
}

fn world(root: &Root, id: &str, folder: &str) -> Result<(heronite_minecraft::Instance, World), String> {
    let instance = instance(root, id)?;
    let world = worlds::list(root, &instance)?.into_iter().find(|w| w.folder == folder).ok_or("the world was not found")?;
    Ok((instance, world))
}

fn scan_worlds(root: &Root, instance_id: &str) -> Result<Outcome, String> {
    let instance = instance(root, instance_id)?;
    Ok(Outcome::Worlds { instance_id: instance_id.into(), worlds: worlds::list(root, &instance)? })
}

fn scan_servers(root: &Root, instance_id: &str) -> Result<Outcome, String> {
    let instance = instance(root, instance_id)?;
    Ok(Outcome::Servers { instance_id: instance_id.into(), servers: servers::list(root, &instance)? })
}

fn scan_media(root: &Root, instance_id: &str) -> Result<Outcome, String> {
    let instance = instance(root, instance_id)?;
    Ok(Outcome::Media(InstanceMedia {
        instance_id: instance_id.into(),
        screenshots: tuning::screenshots(root, &instance),
        crashes: tuning::crash_reports(root, &instance),
        logs: tuning::logs(root, &instance),
    }))
}

fn cache_server_icon(paths: &heronite_data::DataPaths, address: &str, data_uri: &str) -> Option<PathBuf> {
    use base64::Engine;
    use std::hash::{Hash, Hasher};
    let encoded = data_uri.strip_prefix("data:image/png;base64,")?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    address.hash(&mut hash);
    let dir = paths.root.join("images-cache/minecraft-servers");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!("{:x}.png", hash.finish()));
    heronite_data::temps::write_atomic(&path, &bytes, None).ok()?;
    Some(path)
}

impl MinecraftService {
    /// Deterministic server rows for fixture screenshots. Not used in normal operation.
    pub fn use_fixture_server_statuses(&mut self, instance_id: &str) {
        let Ok(instance) = instance(&self.root, instance_id) else { return };
        let Ok(list) = servers::list(&self.root, &instance) else { return };
        let mut statuses = HashMap::new();
        if let Some(server) = list.first() {
            statuses.insert(
                server.ip.clone(),
                ServerStatus {
                    online: true,
                    version_name: "1.21.4".into(),
                    protocol: 769,
                    players_online: 128,
                    players_max: 500,
                    players_sample: vec!["Alex".into(), "Steve".into()],
                    description: "Fixture server".into(),
                    favicon: None,
                    latency_ms: 42,
                    error: String::new(),
                },
            );
        }
        if let Some(server) = list.get(1) {
            statuses.insert(server.ip.clone(), ServerStatus { error: "offline".into(), ..Default::default() });
        }
        self.server_statuses.insert(instance_id.into(), statuses);
    }

    pub fn worlds(&self, instance_id: &str) -> &[World] {
        self.worlds.get(instance_id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn servers(&self, instance_id: &str) -> &[Server] {
        self.servers.get(instance_id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn server_statuses(&self, instance_id: &str) -> &HashMap<String, ServerStatus> {
        static EMPTY: std::sync::OnceLock<HashMap<String, ServerStatus>> = std::sync::OnceLock::new();
        self.server_statuses.get(instance_id).unwrap_or_else(|| EMPTY.get_or_init(HashMap::new))
    }

    pub fn server_icon(&self, instance_id: &str, address: &str) -> Option<&PathBuf> {
        self.server_icons.get(instance_id).and_then(|icons| icons.get(address))
    }

    pub fn media(&self, instance_id: &str) -> Option<&InstanceMedia> {
        self.media.get(instance_id)
    }

    pub fn world_backups(&self, instance_id: &str, folder: &str) -> &[WorldBackupEntry] {
        self.world_backups.get(&(instance_id.into(), folder.into())).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn datapacks(&self, instance_id: &str, folder: &str) -> &[String] {
        self.datapacks.get(&(instance_id.into(), folder.into())).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn discovered_instances(&self) -> &[DiscoveredInstance] {
        &self.discovered
    }

    pub fn scan_worlds(&mut self, instance_id: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageWorlds, cx, move || scan_worlds(&root, &instance_id));
    }

    pub fn scan_servers(&mut self, instance_id: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageServers, cx, move || scan_servers(&root, &instance_id));
    }

    pub fn ping_servers(&mut self, instance_id: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let paths = self.paths.clone();
        self.spawn(Op::ManageServers, cx, move || {
            let instance = instance(&root, &instance_id)?;
            let list = servers::list(&root, &instance)?;
            let statuses: HashMap<String, ServerStatus> =
                list.iter().map(|server| (server.ip.clone(), servers::ping(&server.ip))).collect();
            let mut icons = HashMap::new();
            for (address, status) in &statuses {
                if let Some(path) = status.favicon.as_deref().and_then(|icon| cache_server_icon(&paths, address, icon)) {
                    icons.insert(address.clone(), path);
                }
            }
            Ok(Outcome::ServerStatuses { instance_id, statuses, icons })
        });
    }

    pub fn save_servers(&mut self, instance_id: String, list: Vec<Server>, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageServers, cx, move || {
            let instance = instance(&root, &instance_id)?;
            servers::save(&root, &instance, &list)?;
            scan_servers(&root, &instance_id)
        });
    }

    pub fn delete_screenshot(&mut self, instance_id: String, path: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ScanMedia, cx, move || {
            tuning::delete_screenshot(&path)?;
            scan_media(&root, &instance_id)
        });
    }

    pub fn scan_media(&mut self, instance_id: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ScanMedia, cx, move || scan_media(&root, &instance_id));
    }

    pub fn log_text(&self, path: &std::path::Path) -> Option<&str> {
        self.log_text.get(&path.display().to_string()).map(String::as_str)
    }

    pub fn read_log(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.spawn(Op::ScanMedia, cx, move || {
            let text = tuning::read_log_tail(&path, 512_000)?;
            Ok(Outcome::LogText { path, text })
        });
    }

    pub fn backup_world(&mut self, instance_id: String, folder: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let paths = self.paths.clone();
        let title = tr!("Back up Minecraft world").to_string();
        self.start_job(Op::ManageWorlds, JobKind::BackupWorld, title, cx, move |cancel, _tx, _id| {
            let (instance, world) = world(&root, &instance_id, &folder)?;
            let prefs = heronite_data::minecraft::MinecraftPrefs::load(&paths);
            match world_backup::backup_local_cancellable(&root, &instance, &world, prefs.backup_keep.max(1), &cancel) {
                Err(e) if e == "cancelled" => return Ok(Outcome::Cancelled),
                result => result?,
            };
            if prefs.backup_worlds_server {
                if let Err(e) = heronite_emulation::saves::account::with_connection(&paths, |conn| {
                    world_backup::backup_server(&conn.client, &conn.me, &instance, &world, &|_, _| {})
                        .map_err(heronite_saves::SavesError::local)
                }) {
                    log::warn!("Minecraft server world backup failed: {e}");
                }
            }
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn backup_all_worlds(&mut self, instance_id: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let paths = self.paths.clone();
        let title = tr!("Back up Minecraft worlds").to_string();
        self.start_job(Op::ManageWorlds, JobKind::BackupWorld, title, cx, move |cancel, _tx, _id| {
            let instance = instance(&root, &instance_id)?;
            let worlds = worlds::list(&root, &instance)?;
            let prefs = heronite_data::minecraft::MinecraftPrefs::load(&paths);
            for world in &worlds {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return Ok(Outcome::Cancelled);
                }
                match world_backup::backup_local_cancellable(&root, &instance, world, prefs.backup_keep.max(1), &cancel) {
                    Err(e) if e == "cancelled" => return Ok(Outcome::Cancelled),
                    result => result?,
                };
                if prefs.backup_worlds_server {
                    if let Err(e) = heronite_emulation::saves::account::with_connection(&paths, |conn| {
                        world_backup::backup_server(&conn.client, &conn.me, &instance, world, &|_, _| {})
                            .map_err(heronite_saves::SavesError::local)
                    }) {
                        log::warn!("Minecraft server world backup failed for {}: {e}", world.name);
                    }
                }
            }
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn restore_world(&mut self, instance_id: String, folder: String, backup_id: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let paths = self.paths.clone();
        self.spawn(Op::ManageWorlds, cx, move || {
            let (instance, world) = world(&root, &instance_id, &folder)?;
            let keep = heronite_data::minecraft::MinecraftPrefs::load(&paths).backup_keep.max(1);
            world_backup::restore_local(&root, &instance, &world, &backup_id, keep)?;
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn export_world(&mut self, instance_id: String, folder: String, dest: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let title = tr!("Export Minecraft world").to_string();
        self.start_job(Op::ManageWorlds, JobKind::BackupWorld, title, cx, move |cancel, _tx, _id| {
            let (_, world) = world(&root, &instance_id, &folder)?;
            match worlds::export_zip_cancellable(&world, &dest, &cancel) {
                Err(e) if e == "cancelled" => return Ok(Outcome::Cancelled),
                result => result?,
            };
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn import_world(&mut self, instance_id: String, path: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let title = tr!("Import Minecraft world").to_string();
        self.start_job(Op::ManageWorlds, JobKind::ImportWorld, title, cx, move |cancel, _tx, _id| {
            let instance = instance(&root, &instance_id)?;
            let result = if path.is_dir() {
                worlds::import_folder_cancellable(&root, &instance, &path, &cancel)
            } else {
                worlds::import_zip_cancellable(&root, &instance, &path, &cancel)
            };
            match result {
                Err(e) if e == "cancelled" => return Ok(Outcome::Cancelled),
                result => result?,
            };
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn delete_world(&mut self, instance_id: String, folder: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageWorlds, cx, move || {
            let (_, world) = world(&root, &instance_id, &folder)?;
            worlds::delete(&world)?;
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn rename_world(&mut self, instance_id: String, folder: String, name: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageWorlds, cx, move || {
            let (_, world) = world(&root, &instance_id, &folder)?;
            worlds::rename(&world, &name)?;
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn copy_world(&mut self, instance_id: String, folder: String, name: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageWorlds, cx, move || {
            let (_, world) = world(&root, &instance_id, &folder)?;
            worlds::copy_world(&world, &name)?;
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn list_world_backups(&mut self, instance_id: String, folder: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let paths = self.paths.clone();
        self.spawn(Op::ManageWorlds, cx, move || {
            let (instance, world) = world(&root, &instance_id, &folder)?;
            let mut backups: Vec<WorldBackupEntry> = world_backup::list_local(&root, &instance, &world)
                .into_iter()
                .map(|backup| WorldBackupEntry { id: backup.id.clone(), label: backup.id, bytes: backup.bytes, server: false })
                .collect();
            if let Ok(server) = heronite_emulation::saves::account::with_connection(&paths, |conn| {
                world_backup::list_server(&conn.client, &instance, &world).map_err(heronite_saves::SavesError::local)
            }) {
                backups.extend(server.into_iter().map(|snapshot| WorldBackupEntry {
                    id: snapshot.id,
                    label: if snapshot.created_at.is_empty() {
                        snapshot.device.clone()
                    } else {
                        format!("{} · {}", snapshot.created_at, snapshot.device)
                    },
                    bytes: snapshot.bytes,
                    server: true,
                }));
            }
            backups.sort_by(|a, b| b.label.cmp(&a.label));
            Ok(Outcome::WorldBackups { instance_id, folder, backups })
        });
    }

    pub fn restore_world_server(&mut self, instance_id: String, folder: String, snapshot_id: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let paths = self.paths.clone();
        let title = tr!("Restore Minecraft world").to_string();
        self.start_job(Op::ManageWorlds, JobKind::BackupWorld, title, cx, move |_cancel, _tx, _id| {
            let (instance, world) = world(&root, &instance_id, &folder)?;
            heronite_emulation::saves::account::with_connection(&paths, |conn| {
                world_backup::restore_server(&conn.client, &instance, &world, &snapshot_id).map_err(heronite_saves::SavesError::local)
            })
            .map_err(|e| e.to_string())?;
            scan_worlds(&root, &instance_id)
        });
    }

    pub fn scan_datapacks(&mut self, instance_id: String, folder: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageWorlds, cx, move || {
            let (_, world) = world(&root, &instance_id, &folder)?;
            let packs = worlds::datapacks(&world)?;
            Ok(Outcome::Datapacks { instance_id, folder, packs })
        });
    }

    pub fn add_datapack(&mut self, instance_id: String, folder: String, path: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageWorlds, cx, move || {
            let (_, world) = world(&root, &instance_id, &folder)?;
            worlds::add_datapack(&world, &path)?;
            let packs = worlds::datapacks(&world)?;
            Ok(Outcome::Datapacks { instance_id, folder, packs })
        });
    }

    pub fn remove_datapack(&mut self, instance_id: String, folder: String, name: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ManageWorlds, cx, move || {
            let (_, world) = world(&root, &instance_id, &folder)?;
            worlds::remove_datapack(&world, &name)?;
            let packs = worlds::datapacks(&world)?;
            Ok(Outcome::Datapacks { instance_id, folder, packs })
        });
    }

    pub fn discover_instances(&mut self, cx: &mut Context<Self>) {
        self.spawn(Op::DiscoverInstances, cx, move || Ok(Outcome::Discovered(DiscoveredInstances(discover::discover()))));
    }

    pub fn import_discovered(&mut self, items: Vec<DiscoveredInstance>, mode: ImportMode, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let paths = self.paths.clone();
        let title = tr!("Import Minecraft instances").to_string();
        self.start_job(Op::ImportInstances, JobKind::ImportInstances, title, cx, move |_cancel, _tx, _id| {
            for item in &items {
                discover::import_instance(&root, item, mode)?;
            }
            let (report, state) = super::logic::sync_collection(&paths, &root)?;
            Ok(Outcome::Synced(report, state))
        });
    }

    pub fn set_backup_prefs(&mut self, before: bool, after: bool, server: bool, keep: usize, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        self.spawn(Op::UpdateSettings, cx, move || {
            heronite_data::minecraft::MinecraftPrefs::update(&paths, |prefs| {
                prefs.backup_worlds_before_launch = before;
                prefs.backup_worlds_after_exit = after;
                prefs.backup_worlds_server = server;
                prefs.backup_keep = keep.max(1);
            })
            .map_err(|e| format!("{e:#}"))?;
            super::logic::snapshot(&paths, &Root::default_for(&paths)).map(Outcome::Snapshot)
        });
    }
}
