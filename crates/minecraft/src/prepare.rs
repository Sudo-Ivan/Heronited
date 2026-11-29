//! Resolving and downloading everything one instance needs before it starts.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::account::{Account, Accounts};
use crate::install::InstallOutcome;
use crate::instance::{Instance, Loader};
use crate::java::{self, JavaChoice};
use crate::versions::{VersionJson, VersionRef};
use crate::{Progress, Root};

/// How long the cached version manifest counts as current.
pub const MANIFEST_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// The step the preparation is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrepareStage {
    Version,
    Loader,
    Files,
    Java,
}

/// Everything a launch needs after the downloads.
pub struct PreparedInstance {
    pub version: VersionJson,
    pub java: JavaChoice,
    pub outcome: InstallOutcome,
}

/// The vanilla version JSON, read from the shared versions folder when it is
/// there already, else fetched through the manifest.
pub fn vanilla_version(root: &Root, mc_version: &str) -> Result<VersionJson, String> {
    let local = root.versions_dir().join(mc_version).join(format!("{mc_version}.json"));
    if local.is_file() {
        let text = std::fs::read_to_string(&local).map_err(|e| format!("could not read {}: {e}", local.display()))?;
        return VersionJson::parse(&text);
    }
    let manifest = crate::versions::manifest(&root.cache_dir(), MANIFEST_MAX_AGE)?;
    let reference: &VersionRef = manifest
        .versions
        .iter()
        .find(|v| v.id == mc_version)
        .ok_or_else(|| format!("Minecraft {mc_version} is not in the version list"))?;
    let version = crate::versions::fetch_version(reference)?;
    if let Ok(text) = serde_json::to_vec_pretty(&version) {
        if let Some(parent) = local.parent() {
            if std::fs::create_dir_all(parent).is_ok() {
                let _ = heronite_data::temps::write_atomic(&local, &text, None);
            }
        }
    }
    Ok(version)
}

/// The version with the instance's mod loader merged in. Forge-like loaders
/// need a Java runtime because their installer is a Java program.
pub fn resolve_version(
    root: &Root,
    instance: &Instance,
    java_for_installer: Option<&Path>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<VersionJson, String> {
    let parent = vanilla_version(root, &instance.mc_version)?;
    let loader_version = instance.loader_version.as_deref();
    let child = match (instance.loader, loader_version) {
        (Loader::None, _) => return Ok(parent),
        (Loader::Fabric, Some(v)) => crate::loaders::fabric_profile(&instance.mc_version, v)?,
        (Loader::Quilt, Some(v)) => crate::loaders::quilt_profile(&instance.mc_version, v)?,
        (Loader::Forge, Some(v)) => {
            let java = java_for_installer.ok_or("the Forge installer needs a Java runtime")?;
            crate::loaders::install_forge_like(root, java, Loader::Forge, v, cancel, progress)?
        }
        (Loader::NeoForge, Some(v)) => {
            let java = java_for_installer.ok_or("the NeoForge installer needs a Java runtime")?;
            crate::loaders::install_forge_like(root, java, Loader::NeoForge, v, cancel, progress)?
        }
        (_, None) => return Err("the instance does not name its mod loader version".into()),
    };
    Ok(crate::loaders::merge_inherited(&child, &parent))
}

/// Downloads the version files, prepares a Java runtime and returns the
/// merged version and runtime the launch command uses.
pub fn prepare_instance(
    root: &Root,
    instance: &Instance,
    default_java_override: Option<&Path>,
    cancel: &AtomicBool,
    stage: &mut dyn FnMut(PrepareStage),
    progress: &mut (dyn FnMut(Progress) + Send),
) -> Result<PreparedInstance, String> {
    let java_override = instance.java_override.as_deref().or(default_java_override);
    stage(PrepareStage::Version);
    let forge_like = matches!(instance.loader, Loader::Forge | Loader::NeoForge);
    let (version, installer_java) = if forge_like {
        let parent = vanilla_version(root, &instance.mc_version)?;
        stage(PrepareStage::Java);
        let first = java::resolve(root, &parent, java_override, cancel, progress)?;
        stage(PrepareStage::Loader);
        let version = resolve_version(root, instance, Some(&first.binary), cancel, progress)?;
        (version, Some(first))
    } else {
        if instance.loader != Loader::None {
            stage(PrepareStage::Loader);
        }
        (resolve_version(root, instance, None, cancel, progress)?, None)
    };
    std::fs::create_dir_all(instance.game_dir(root)).map_err(|e| format!("could not write {}: {e}", instance.game_dir(root).display()))?;
    stage(PrepareStage::Files);
    let outcome = crate::install::install(root, &version, cancel, progress)?;
    let java = match installer_java {
        Some(first) if java::required_major(&version) <= first.major => first,
        _ => {
            stage(PrepareStage::Java);
            java::resolve(root, &version, java_override, cancel, progress)?
        }
    };
    Ok(PreparedInstance { version, java, outcome })
}

/// The account an instance launches with: its own override, then the app's
/// preferred account, then the accounts file's selection.
pub fn account_for(root: &Root, instance: &Instance, preferred: Option<&str>) -> Result<Account, String> {
    let accounts = Accounts::load(root)?;
    let by_id = |id: &str| accounts.accounts.iter().find(|a| a.id == id);
    instance
        .account_id
        .as_deref()
        .and_then(by_id)
        .or_else(|| preferred.and_then(by_id))
        .or_else(|| accounts.selected())
        .cloned()
        .ok_or_else(|| "there is no Minecraft account".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vanilla_version_already_downloaded_is_read_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let version_dir = root.versions_dir().join("1.21.4");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(version_dir.join("1.21.4.json"), std::fs::read_to_string("tests/fixtures/modern.json").unwrap()).unwrap();
        let version = vanilla_version(&root, "1.21.4").unwrap();
        assert_eq!(version.id, "1.21.4");
        assert_eq!(version.main_class, "net.minecraft.client.main.Main");
    }

    #[test]
    fn account_choice_prefers_the_instance_then_the_app_choice() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let mut accounts = Accounts::default();
        let first = accounts.add_offline("Steve").unwrap();
        let second = accounts.add_offline("Alex").unwrap();
        accounts.select(&second.id);
        accounts.save(&root).unwrap();
        let mut instance = Instance::new("Test", "1.21.4");
        assert_eq!(account_for(&root, &instance, None).unwrap().username, "Alex");
        assert_eq!(account_for(&root, &instance, Some(&first.id)).unwrap().username, "Steve");
        instance.account_id = Some(second.id.clone());
        assert_eq!(account_for(&root, &instance, Some(&first.id)).unwrap().username, "Alex");
    }
}
