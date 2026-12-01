//! Minecraft support: Mojang's version files, the shared runtime files,
//! instances and the command a launch runs. Everything blocks; the app calls
//! it from worker threads.

pub mod account;
pub mod collection;
pub mod content;
pub mod cover;
pub mod curseforge;
pub mod discover;
pub mod fetch;
mod http;
pub mod install;
pub mod instance;
pub mod java;
pub mod launch;
pub mod loaders;
pub mod modpack;
pub mod modrinth;
pub mod msa;
pub mod nbt;
pub mod prepare;
pub mod rules;
pub mod servers;
pub mod skins;
pub mod technic;
pub mod tuning;
pub mod versions;
pub mod world_backup;
pub mod worlds;
pub mod yggdrasil;

use std::path::{Path, PathBuf};

use heronite_data::DataPaths;

pub use account::{Account, AccountKind, Accounts};
pub use instance::{Instance, Loader, Source};
pub use java::{JavaChoice, JavaInstall, JavaSource};
pub use launch::{LaunchSpec, QuickPlay};
pub use prepare::{PrepareStage, PreparedInstance};
pub use versions::{VersionJson, VersionKind, VersionManifest, VersionRef};

/// Progress of a download or install (`total` 0 = unknown).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
}

impl Progress {
    /// 0.0..=1.0, `None` while the total is unknown.
    pub fn fraction(self) -> Option<f32> {
        (self.total > 0).then(|| (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32)
    }
}

/// The Minecraft root: `<data>/minecraft` in the app's data folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root(PathBuf);

impl Root {
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    pub fn default_for(paths: &DataPaths) -> Self {
        Self(paths.root.join("minecraft"))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn cache_dir(&self) -> PathBuf {
        self.0.join("cache")
    }
    pub fn versions_dir(&self) -> PathBuf {
        self.0.join("versions")
    }
    pub fn libraries_dir(&self) -> PathBuf {
        self.0.join("libraries")
    }
    pub fn assets_dir(&self) -> PathBuf {
        self.0.join("assets")
    }
    pub fn instances_dir(&self) -> PathBuf {
        self.0.join("instances")
    }
    pub fn java_dir(&self) -> PathBuf {
        self.0.join("java")
    }
    pub fn natives_dir(&self, version: &str) -> PathBuf {
        self.0.join("natives").join(version)
    }
    pub fn accounts_file(&self) -> PathBuf {
        self.0.join("accounts.json")
    }
    pub fn instance_dir(&self, id: &str) -> PathBuf {
        self.instances_dir().join(id)
    }
}
