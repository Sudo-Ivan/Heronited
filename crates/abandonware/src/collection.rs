//! Turn a finished download into a sideloaded Collection game.

use std::path::{Path, PathBuf};

use crate::STORE_KEY;
use anyhow::{Context, Result};
use heronite_data::json_store;
use heronite_data::models::LocalMetaFile;
use heronite_data::sideload::{generate_app_name, save_game, SideloadPlatform, SideloadSpec};
use heronite_data::DataPaths;
use heronite_launch::native::{detect_executable_kind, ExecutableKind};
use heronite_launch::SystemProbe;

/// Adds `file` as a local game with the MyAbandonware store facet.
pub fn add_download(paths: &DataPaths, title: &str, file: &Path, cover_url: &str) -> Result<String> {
    let path = file.to_string_lossy().into_owned();
    let folder = file.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| ".".into());
    let kind = detect_executable_kind(&path, &SystemProbe);
    let platform = match kind {
        ExecutableKind::Linux => SideloadPlatform::Linux,
        ExecutableKind::Windows => SideloadPlatform::Windows,
        ExecutableKind::Unknown => {
            if path.to_ascii_lowercase().ends_with(".exe") || path.to_ascii_lowercase().ends_with(".com") {
                SideloadPlatform::Windows
            } else {
                SideloadPlatform::Linux
            }
        }
    };
    let app_name = generate_app_name();
    let spec = SideloadSpec {
        app_name: app_name.clone(),
        title: title.to_string(),
        executable: path,
        platform,
        art_cover: cover_url.to_string(),
        art_square: cover_url.to_string(),
        browser_url: String::new(),
        custom_user_agent: String::new(),
        launch_full_screen: false,
        run_as: match platform {
            SideloadPlatform::Windows => Some("windows".into()),
            SideloadPlatform::Linux => Some("linux".into()),
            SideloadPlatform::Browser => None,
        },
        install: true,
        install_folder: folder,
        command: String::new(),
    };
    save_game(paths, &spec).context("saving the game")?;
    json_store::update::<LocalMetaFile, _>(&paths.local_meta(), |meta| {
        let entry = meta.games.entry(app_name.clone()).or_default();
        entry.source = STORE_KEY.into();
        entry.app_name = app_name.clone();
        entry.runner = "sideload".into();
        if entry.playnite_id.is_empty() {
            entry.playnite_id = format!("heroic_{app_name}");
        }
        Ok(())
    })?;
    Ok(app_name)
}

/// Where a new download should land under the store folder.
pub fn download_path(base: &str, slug: &str, file_name: &str) -> PathBuf {
    Path::new(base).join(slug).join(file_name)
}
