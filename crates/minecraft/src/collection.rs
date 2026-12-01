//! Minecraft instances in the Collection: sideload entries
//! (`sideload_apps/library.json`) and their Collection metadata
//! (`local_library/library.json`) of `launchKind` `minecraft`.

use std::collections::{BTreeSet, HashMap};

use anyhow::Result;
use heronite_data::minecraft::{MinecraftPrefs, LAUNCH_KIND, SOURCE};
use heronite_data::models::{GameInfo, InstallInfo, LocalGameMeta, LocalMetaFile, SideloadLibraryFile};
use heronite_data::{json_store, DataPaths};

use crate::{Instance, Root};

/// What a sync changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Report {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

/// The Collection's app name of an instance: `minecraft_<id>`.
pub fn app_name(instance_id: &str) -> String {
    format!("{SOURCE}_{instance_id}")
}

/// The instance id in a Collection app name, when it is one of ours.
pub fn instance_id(app_name: &str) -> Option<&str> {
    app_name.strip_prefix(&format!("{SOURCE}_")).filter(|id| !id.is_empty())
}

fn platform() -> &'static str {
    crate::rules::os_name()
}

fn entry(root: &Root, instance: &Instance) -> GameInfo {
    let mut info = GameInfo {
        runner: "sideload".into(),
        app_name: app_name(&instance.id),
        title: instance.name.clone(),
        is_installed: true,
        is_linux_native: Some(cfg!(not(windows))),
        install: InstallInfo {
            executable: Some(String::new()),
            platform: Some(platform().into()),
            install_path: Some(instance.game_dir(root).to_string_lossy().into_owned()),
            is_dlc: Some(false),
            ..Default::default()
        },
        ..Default::default()
    };
    if let Some(cover) = crate::cover::source(root, instance) {
        info.art_cover = Some(cover.clone());
        info.art_square = Some(cover.clone());
        info.art_background = Some(cover);
    }
    info.rest.insert("canRunOffline".into(), serde_json::Value::Bool(true));
    info
}

fn meta(instance: &Instance, status: &str) -> LocalGameMeta {
    LocalGameMeta {
        app_name: app_name(&instance.id),
        runner: "sideload".into(),
        source: SOURCE.into(),
        launch_kind: LAUNCH_KIND.into(),
        store_game_id: Some(instance.id.clone()),
        title: instance.name.clone(),
        completion_status_id: Some(status.to_string()),
        ..Default::default()
    }
}

fn refresh_entry(info: &mut GameInfo, root: &Root, instance: &Instance) -> bool {
    let fresh = entry(root, instance);
    let mut changed = false;
    if info.title != fresh.title {
        info.title = fresh.title;
        changed = true;
    }
    if !info.is_installed {
        info.is_installed = true;
        changed = true;
    }
    for (now, new) in [
        (&mut info.install.platform, fresh.install.platform),
        (&mut info.install.install_path, fresh.install.install_path),
        (&mut info.install.executable, fresh.install.executable),
        (&mut info.art_cover, fresh.art_cover),
        (&mut info.art_square, fresh.art_square),
        (&mut info.art_background, fresh.art_background),
    ] {
        if *now != new {
            *now = new;
            changed = true;
        }
    }
    if info.is_linux_native != fresh.is_linux_native {
        info.is_linux_native = fresh.is_linux_native;
        changed = true;
    }
    changed
}

fn refresh_meta(meta: &mut LocalGameMeta, instance: &Instance) -> bool {
    let mut changed = false;
    if meta.title != instance.name {
        meta.title = instance.name.clone();
        changed = true;
    }
    if meta.store_game_id.as_deref() != Some(instance.id.as_str()) {
        meta.store_game_id = Some(instance.id.clone());
        changed = true;
    }
    changed
}

/// Brings `instances` into the Collection: new ones are added, known ones
/// refreshed, entries whose instance is gone are removed. Instances the user
/// took out (`MinecraftPrefs::removed`) stay out. Writes nothing when nothing
/// changed.
pub fn sync(paths: &DataPaths, root: &Root, instances: &[Instance]) -> Result<Report> {
    let _ = crate::cover::ensure_default(root);
    let prefs = MinecraftPrefs::load(paths);
    let mut wanted: Vec<&Instance> = Vec::new();
    let mut seen = BTreeSet::new();
    for instance in instances.iter().filter(|i| !i.id.trim().is_empty()) {
        if seen.insert(instance.id.clone()) {
            wanted.push(instance);
        }
    }
    let wanted: HashMap<String, &Instance> =
        wanted.into_iter().map(|i| (app_name(&i.id), i)).filter(|(app, _)| !prefs.removed.contains(app)).collect();
    let statuses = heronite_data::status::load_statuses(paths).unwrap_or_else(|_| heronite_data::status::default_statuses());
    let mut changed = BTreeSet::new();
    let mut removed_meta = 0;
    json_store::update_if_changed::<LocalMetaFile, _>(&paths.local_meta(), |file| {
        let ours: Vec<String> =
            file.games.values().filter(|m| m.source == SOURCE && m.launch_kind == LAUNCH_KIND).map(|m| m.app_name.clone()).collect();
        for app in ours {
            if !wanted.contains_key(&app) && file.games.shift_remove(&app).is_some() {
                removed_meta += 1;
            }
        }
        for (app, instance) in &wanted {
            match file.games.get_mut(app) {
                Some(meta) => {
                    if refresh_meta(meta, instance) {
                        changed.insert(app.clone());
                    }
                }
                None => {
                    let status = heronite_data::status::inferred_status_id(0.0, &statuses);
                    file.games.insert(app.clone(), meta(instance, &status));
                }
            }
        }
        Ok(())
    })?;

    let mut report = Report::default();
    json_store::update_if_changed::<SideloadLibraryFile, _>(&paths.sideload_library(), |file| {
        let mut present = BTreeSet::new();
        file.games.retain_mut(|info| {
            let ours = info.runner == "sideload" && instance_id(&info.app_name).is_some();
            if !ours {
                return true;
            }
            let Some(instance) = wanted.get(&info.app_name) else {
                report.removed += 1;
                return false;
            };
            present.insert(info.app_name.clone());
            if refresh_entry(info, root, instance) {
                changed.insert(info.app_name.clone());
            }
            true
        });
        for (app, instance) in &wanted {
            if !present.contains(app) {
                file.games.push(entry(root, instance));
                report.added += 1;
                changed.remove(app);
            }
        }
        Ok(())
    })?;
    report.updated = changed.len();
    if removed_meta > report.removed {
        report.removed = removed_meta;
    }

    let existing: BTreeSet<String> = instances.iter().map(|i| app_name(&i.id)).collect();
    json_store::update_if_changed::<MinecraftPrefs, _>(&paths.minecraft(), |prefs| {
        prefs.removed.retain(|app| existing.contains(app));
        Ok(())
    })?;
    if report.added > 0 {
        log::info!("Added {} Minecraft instance(s) to the Collection", report.added);
    }
    Ok(report)
}

/// How many Collection entries are Minecraft instances.
pub fn count(paths: &DataPaths) -> usize {
    let metas: LocalMetaFile = json_store::read(&paths.local_meta()).unwrap_or_default();
    metas.games.values().filter(|m| m.source == SOURCE && m.launch_kind == LAUNCH_KIND).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::Library;

    fn make(root: &Root, name: &str, version: &str) -> Instance {
        crate::instance::create(root, &Instance::new(name, version)).unwrap()
    }

    fn times(paths: &DataPaths) -> [Option<std::time::SystemTime>; 3] {
        [json_store::mtime(&paths.local_meta()), json_store::mtime(&paths.sideload_library()), json_store::mtime(&paths.minecraft())]
    }

    #[test]
    fn app_names_hold_the_instance_id() {
        assert_eq!(app_name("survival-1"), "minecraft_survival-1");
        assert_eq!(instance_id("minecraft_survival-1"), Some("survival-1"));
        assert_eq!(instance_id("xbox_survival"), None);
    }

    #[test]
    fn adds_refreshes_and_removes_entries_with_their_instances() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let root = Root::at(dir.path().join("mc"));
        let one = make(&root, "Survival", "1.21.4");
        let two = make(&root, "Creative", "1.20.1");
        let all = vec![one.clone(), two.clone()];
        assert_eq!(sync(&paths, &root, &all).unwrap(), Report { added: 2, updated: 0, removed: 0 });

        let lib = Library::load(&paths).unwrap();
        let game = lib.get("sideload_minecraft_survival").unwrap();
        assert!(game.installed);
        assert_eq!(game.title, "Survival");
        assert_eq!(game.source_label, "Minecraft");
        assert_eq!(game.launch_kind.as_deref(), Some(LAUNCH_KIND));
        assert_eq!(game.game.install.platform.as_deref(), Some(platform()));
        assert_eq!(game.game.install.install_path.as_deref(), Some(one.game_dir(&root).to_str().unwrap()));
        let cover = game.game.art_cover.as_deref().unwrap();
        assert!(cover.ends_with("default-cover.png"), "{cover}");
        assert!(std::path::Path::new(cover).is_file());
        assert_eq!(game.game.art_square.as_deref(), Some(cover));
        let meta = game.meta.as_ref().unwrap();
        assert_eq!((meta.source.as_str(), meta.runner.as_str()), (SOURCE, "sideload"));
        assert_eq!(meta.store_game_id.as_deref(), Some("survival"));
        assert_eq!(count(&paths), 2);

        let before = times(&paths);
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(sync(&paths, &root, &all).unwrap(), Report::default());
        assert_eq!(times(&paths), before);

        let mut renamed = one.clone();
        renamed.name = "Survival Hardcore".into();
        crate::instance::save(&root, &renamed).unwrap();
        assert_eq!(sync(&paths, &root, &[renamed.clone(), two.clone()]).unwrap(), Report { added: 0, updated: 1, removed: 0 });
        assert_eq!(Library::load(&paths).unwrap().get("sideload_minecraft_survival").unwrap().title, "Survival Hardcore");

        crate::instance::delete(&root, &two.id).unwrap();
        assert_eq!(sync(&paths, &root, std::slice::from_ref(&renamed)).unwrap(), Report { added: 0, updated: 0, removed: 1 });
        assert!(Library::load(&paths).unwrap().get("sideload_minecraft_creative").is_none());
        assert_eq!(count(&paths), 1);
    }

    #[test]
    fn modpack_cover_is_used_and_cover_changes_refresh_the_entry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let root = Root::at(dir.path().join("mc"));
        let mut instance = make(&root, "Pack", "1.21.4");
        instance.cover = Some("https://cdn.example/pack.png".into());
        crate::instance::save(&root, &instance).unwrap();
        assert_eq!(sync(&paths, &root, std::slice::from_ref(&instance)).unwrap(), Report { added: 1, updated: 0, removed: 0 });
        let lib = Library::load(&paths).unwrap();
        let game = lib.get("sideload_minecraft_pack").unwrap();
        assert_eq!(game.game.art_cover.as_deref(), Some("https://cdn.example/pack.png"));

        instance.cover = Some("https://cdn.example/new-pack.png".into());
        crate::instance::save(&root, &instance).unwrap();
        assert_eq!(sync(&paths, &root, std::slice::from_ref(&instance)).unwrap(), Report { added: 0, updated: 1, removed: 0 });
        let lib = Library::load(&paths).unwrap();
        assert_eq!(lib.get("sideload_minecraft_pack").unwrap().game.art_cover.as_deref(), Some("https://cdn.example/new-pack.png"));
    }

    #[test]
    fn entries_the_user_removed_stay_out_until_the_instance_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let root = Root::at(dir.path().join("mc"));
        let one = make(&root, "One", "1.21.4");
        let two = make(&root, "Two", "1.21.4");
        heronite_data::minecraft::mark_removed(&paths, "minecraft_two").unwrap();
        assert_eq!(sync(&paths, &root, &[one.clone(), two.clone()]).unwrap(), Report { added: 1, updated: 0, removed: 0 });
        assert!(Library::load(&paths).unwrap().get("sideload_minecraft_two").is_none());
        assert!(MinecraftPrefs::load(&paths).removed.contains("minecraft_two"));
        crate::instance::delete(&root, &two.id).unwrap();
        sync(&paths, &root, std::slice::from_ref(&one)).unwrap();
        assert!(MinecraftPrefs::load(&paths).removed.is_empty());
    }

    #[test]
    fn other_entries_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path());
        let root = Root::at(dir.path().join("mc"));
        json_store::write(
            &paths.sideload_library(),
            &serde_json::json!({"games": [{"app_name": "mine", "runner": "sideload", "title": "Mine", "is_installed": true}]}),
        )
        .unwrap();
        sync(&paths, &root, &[]).unwrap();
        assert!(Library::load(&paths).unwrap().get("sideload_mine").unwrap().installed);
    }
}
