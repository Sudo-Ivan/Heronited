//! The blocking Minecraft work behind the service. No GPUI in here: every
//! function is safe to test in a temporary data folder.

use std::path::PathBuf;
use std::sync::Mutex;

use heronite_data::minecraft::MinecraftPrefs;
use heronite_data::DataPaths;
use heronite_minecraft::account::Accounts;
use heronite_minecraft::instance::{self, Loader};
use heronite_minecraft::{Instance, JavaInstall, Root};

/// Collection writes take turns, so a removal remembered while a sync runs
/// cannot be overwritten by a sync that started earlier.
static COLLECTION_SYNC: Mutex<()> = Mutex::new(());

/// Everything the service keeps, read from disk.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub instances: Vec<Instance>,
    pub accounts: Accounts,
    pub java_installs: Vec<JavaInstall>,
    pub prefs: MinecraftPrefs,
}

/// What a new instance starts with. Memory and Java come from the Minecraft
/// preferences; the rest can be changed with `update_settings`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstanceSpec {
    pub name: String,
    pub mc_version: String,
    pub loader: Loader,
    pub loader_version: Option<String>,
    pub group: String,
    pub icon: String,
}

impl InstanceSpec {
    pub fn vanilla(name: impl Into<String>, mc_version: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            mc_version: mc_version.into(),
            loader: Loader::None,
            loader_version: None,
            group: String::new(),
            icon: String::new(),
        }
    }
}

pub fn snapshot(paths: &DataPaths, root: &Root) -> Result<Snapshot, String> {
    Ok(Snapshot {
        instances: instance::list(root)?,
        accounts: Accounts::load(root)?,
        java_installs: heronite_minecraft::java::detect(root),
        prefs: MinecraftPrefs::load(paths),
    })
}

/// Reads the instances and brings their Collection entries up to date.
pub fn sync_collection(paths: &DataPaths, root: &Root) -> Result<(heronite_minecraft::collection::Report, Snapshot), String> {
    let _turn = COLLECTION_SYNC.lock().unwrap();
    let instances = instance::list(root)?;
    let report = heronite_minecraft::collection::sync(paths, root, &instances).map_err(|e| format!("{e:#}"))?;
    let mut state = snapshot(paths, root)?;
    state.instances = instances;
    Ok((report, state))
}

/// The snapshot after a change to an instance, with the Collection sync that
/// reflects it.
pub fn instances_changed(paths: &DataPaths, root: &Root) -> Result<(heronite_minecraft::collection::Report, Snapshot), String> {
    sync_collection(paths, root)
}

pub fn create_instance(
    paths: &DataPaths,
    root: &Root,
    spec: InstanceSpec,
) -> Result<(heronite_minecraft::collection::Report, Snapshot), String> {
    let prefs = MinecraftPrefs::load(paths);
    let mut instance = Instance::new(spec.name, spec.mc_version);
    instance.loader = spec.loader;
    instance.loader_version = spec.loader_version;
    instance.group = spec.group;
    instance.icon = spec.icon;
    instance.min_memory_mb = prefs.default_min_memory_mb;
    instance.max_memory_mb = prefs.default_max_memory_mb;
    instance.java_override = prefs.default_java_override.as_deref().filter(|p| !p.trim().is_empty()).map(PathBuf::from);
    instance::create(root, &instance)?;
    instances_changed(paths, root)
}

pub fn rename_instance(
    paths: &DataPaths,
    root: &Root,
    id: &str,
    name: &str,
) -> Result<(heronite_minecraft::collection::Report, Snapshot), String> {
    instance::rename(root, id, name)?;
    instances_changed(paths, root)
}

pub fn copy_instance(
    paths: &DataPaths,
    root: &Root,
    id: &str,
    name: &str,
) -> Result<(heronite_minecraft::collection::Report, Snapshot), String> {
    instance::copy(root, id, name)?;
    instances_changed(paths, root)
}

pub fn delete_instance(paths: &DataPaths, root: &Root, id: &str) -> Result<(heronite_minecraft::collection::Report, Snapshot), String> {
    instance::delete(root, id)?;
    instances_changed(paths, root)
}

pub fn update_settings(
    paths: &DataPaths,
    root: &Root,
    instance: &Instance,
) -> Result<(heronite_minecraft::collection::Report, Snapshot), String> {
    instance::save(root, instance)?;
    instances_changed(paths, root)
}

/// Stores an account signed in by Microsoft or an authlib-injector server.
pub fn add_signed_account(paths: &DataPaths, root: &Root, account: heronite_minecraft::Account) -> Result<Snapshot, String> {
    let id = account.id.clone();
    let _ = heronite_minecraft::skins::face(root, &account);
    let mut accounts = Accounts::load(root)?;
    accounts.add_account(account);
    accounts.save(root)?;
    MinecraftPrefs::update(paths, |prefs| {
        if prefs.selected_account.is_none() {
            prefs.selected_account = Some(id);
        }
    })
    .map_err(|e| format!("{e:#}"))?;
    snapshot(paths, root)
}

fn save_selected(root: &Root, accounts: &Accounts) -> Result<(), String> {
    accounts.save(root)
}

pub fn add_offline_account(paths: &DataPaths, root: &Root, name: &str) -> Result<Snapshot, String> {
    let mut accounts = Accounts::load(root)?;
    let account = accounts.add_offline(name)?;
    let _ = heronite_minecraft::skins::face(root, &account);
    save_selected(root, &accounts)?;
    MinecraftPrefs::update(paths, |prefs| {
        if prefs.selected_account.is_none() {
            prefs.selected_account = Some(account.id.clone());
        }
    })
    .map_err(|e| format!("{e:#}"))?;
    snapshot(paths, root)
}

pub fn select_account(paths: &DataPaths, root: &Root, id: &str) -> Result<Snapshot, String> {
    let mut accounts = Accounts::load(root)?;
    if !accounts.select(id) {
        return Err("the Minecraft account was not found".into());
    }
    save_selected(root, &accounts)?;
    MinecraftPrefs::update(paths, |prefs| prefs.selected_account = Some(id.to_string())).map_err(|e| format!("{e:#}"))?;
    snapshot(paths, root)
}

pub fn remove_account(paths: &DataPaths, root: &Root, id: &str) -> Result<Snapshot, String> {
    let mut accounts = Accounts::load(root)?;
    let before = accounts.accounts.len();
    accounts.accounts.retain(|a| a.id != id);
    if accounts.accounts.len() == before {
        return Err("the Minecraft account was not found".into());
    }
    if accounts.selected.as_deref() == Some(id) {
        accounts.selected = accounts.accounts.first().map(|a| a.id.clone());
    }
    save_selected(root, &accounts)?;
    MinecraftPrefs::update(paths, |prefs| {
        if prefs.selected_account.as_deref() == Some(id) {
            prefs.selected_account = accounts.selected.clone();
        }
    })
    .map_err(|e| format!("{e:#}"))?;
    snapshot(paths, root)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs() -> (tempfile::TempDir, DataPaths, Root) {
        let dir = tempfile::tempdir().unwrap();
        let paths = DataPaths::at(dir.path().join("data"));
        let root = Root::at(dir.path().join("minecraft"));
        (dir, paths, root)
    }

    #[test]
    fn instances_are_created_with_preference_defaults_and_synced() {
        let (_dir, paths, root) = dirs();
        MinecraftPrefs::update(&paths, |prefs| {
            prefs.default_min_memory_mb = 1024;
            prefs.default_max_memory_mb = 6144;
            prefs.default_java_override = Some("/opt/java/bin/java".into());
        })
        .unwrap();
        let (report, state) = create_instance(&paths, &root, InstanceSpec::vanilla("Survival", "1.21.4")).unwrap();
        assert_eq!(report.added, 1);
        assert_eq!(state.instances.len(), 1);
        let instance = &state.instances[0];
        assert_eq!((instance.min_memory_mb, instance.max_memory_mb), (1024, 6144));
        assert_eq!(instance.java_override.as_deref(), Some(std::path::Path::new("/opt/java/bin/java")));
        let library = heronite_data::Library::load(&paths).unwrap();
        assert!(library.get("sideload_minecraft_survival").is_some());
    }

    #[test]
    fn rename_copy_update_and_delete_keep_the_collection_in_step() {
        let (_dir, paths, root) = dirs();
        create_instance(&paths, &root, InstanceSpec::vanilla("One", "1.21.4")).unwrap();
        rename_instance(&paths, &root, "one", "One Hardcore").unwrap();
        let library = heronite_data::Library::load(&paths).unwrap();
        assert_eq!(library.get("sideload_minecraft_one").unwrap().title, "One Hardcore");
        copy_instance(&paths, &root, "one", "Copy").unwrap();
        assert!(heronite_data::Library::load(&paths).unwrap().get("sideload_minecraft_copy").is_some());
        let mut copy = instance::load(&root, "copy").unwrap();
        copy.name = "Copy Renamed".into();
        update_settings(&paths, &root, &copy).unwrap();
        assert_eq!(heronite_data::Library::load(&paths).unwrap().get("sideload_minecraft_copy").unwrap().title, "Copy Renamed");
        let (report, state) = delete_instance(&paths, &root, "copy").unwrap();
        assert_eq!(report.removed, 1);
        assert_eq!(state.instances.len(), 1);
        assert!(heronite_data::Library::load(&paths).unwrap().get("sideload_minecraft_copy").is_none());
    }

    #[test]
    fn offline_accounts_are_added_selected_and_removed() {
        let (_dir, paths, root) = dirs();
        let state = add_offline_account(&paths, &root, "Steve").unwrap();
        let steve = state.accounts.accounts[0].id.clone();
        assert_eq!(state.accounts.selected.as_deref(), Some(steve.as_str()));
        assert_eq!(state.prefs.selected_account.as_deref(), Some(steve.as_str()));
        let state = add_offline_account(&paths, &root, "Alex").unwrap();
        let alex = state.accounts.accounts.iter().find(|a| a.username == "Alex").unwrap().id.clone();
        select_account(&paths, &root, &alex).unwrap();
        assert_eq!(MinecraftPrefs::load(&paths).selected_account.as_deref(), Some(alex.as_str()));
        let state = remove_account(&paths, &root, &alex).unwrap();
        assert_eq!(state.accounts.accounts.len(), 1);
        assert_eq!(state.accounts.selected.as_deref(), Some(steve.as_str()));
        assert_eq!(state.prefs.selected_account.as_deref(), Some(steve.as_str()));
        assert!(remove_account(&paths, &root, "missing").is_err());
    }
}
