//! Sealed MyAbandonware session on disk (`local_library/abandonware-session.bin`).

use gpui_kit::*;
use heronite_abandonware::{default_session_file, FileStore, Session, SessionStore};
use heronite_data::DataPaths;

fn store(paths: &DataPaths) -> FileStore {
    let meta = paths.local_meta();
    let dir = meta.parent().map(std::path::Path::to_path_buf).unwrap_or(meta);
    FileStore::new(default_session_file(&dir))
}

pub fn load_task(paths: &DataPaths, cx: &mut AsyncApp) -> Task<Result<Option<Session>, String>> {
    let file = store(paths);
    cx.background_spawn(async move { file.load().map_err(|e| e.to_string()) })
}

pub fn save_task(paths: &DataPaths, session: &Session, cx: &App) -> Task<Result<(), String>> {
    let file = store(paths);
    let session = session.clone();
    cx.background_spawn(async move { file.save(&session).map_err(|e| e.to_string()) })
}

pub fn clear_task(paths: &DataPaths, cx: &App) -> Task<Result<(), String>> {
    let file = store(paths);
    cx.background_spawn(async move { file.clear().map_err(|e| e.to_string()) })
}
