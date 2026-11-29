//! Instance content, provider browsing, modpack installs and blocked-file
//! imports behind the Minecraft service. The network and filesystem work is
//! blocking and runs through the service's background jobs.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use gpui_kit::*;
use heronite_data::minecraft::MinecraftPrefs;
use heronite_i18n::tr;
use heronite_minecraft::content::{self, ContentItem, ContentKind};
use heronite_minecraft::curseforge::{self, ClassId, SortField};
use heronite_minecraft::instance::{Instance, Loader};
use heronite_minecraft::modpack::{self, BlockedDownload, ImportPlan};
use heronite_minecraft::modrinth::{self, ProjectType};
use heronite_minecraft::{technic, Progress};

use super::{content_key, JobKind, MinecraftService, Op, Outcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentSort {
    Relevance,
    Downloads,
    Newest,
    Updated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentProvider {
    Modrinth,
    CurseForge,
    Technic,
}

impl ContentProvider {
    pub fn name(self) -> &'static str {
        match self {
            Self::Modrinth => "Modrinth",
            Self::CurseForge => "CurseForge",
            Self::Technic => "Technic",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ModpackSearch {
    pub provider: ContentProvider,
    pub query: String,
    pub result: Result<ModpackSearchResults, String>,
}

#[derive(Clone, Debug)]
pub enum ModpackSearchResults {
    Modrinth(Vec<modrinth::SearchHit>),
    CurseForge(Vec<curseforge::Mod>),
    Technic(Vec<technic::SearchHit>),
}

/// One content search. `id` drops stale answers: the service only emits the
/// newest request for the same instance and provider.
#[derive(Clone, Debug)]
pub struct ContentSearch {
    pub id: u64,
    pub instance_id: String,
    pub provider: ContentProvider,
    pub kind: ContentKind,
    pub query: String,
    pub result: Result<ContentSearchResults, String>,
}

#[derive(Clone, Debug)]
pub enum ContentSearchResults {
    Modrinth(Vec<modrinth::SearchHit>),
    CurseForge(Vec<curseforge::Mod>),
    Technic(Vec<technic::SearchHit>),
}

/// A newer provider file for an installed item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentUpdate {
    pub path: PathBuf,
    pub file_name: String,
    pub provider: ContentProvider,
    pub project_id: String,
    pub version_id: String,
    pub file_id: Option<u64>,
    pub current_version: String,
    pub new_version: String,
}

#[derive(Clone, Debug)]
pub struct InstallContentRequest {
    pub instance_id: String,
    pub kind: ContentKind,
    pub provider: ContentProvider,
    pub project_id: String,
    pub version_id: Option<String>,
    pub file_id: Option<u64>,
    pub title: String,
}

fn loader_name(loader: Loader) -> Option<&'static str> {
    match loader {
        Loader::Fabric => Some("fabric"),
        Loader::Quilt => Some("quilt"),
        Loader::Forge => Some("forge"),
        Loader::NeoForge => Some("neoforge"),
        Loader::None => None,
    }
}

fn project_type(kind: ContentKind) -> ProjectType {
    match kind {
        ContentKind::Mod => ProjectType::Mod,
        ContentKind::ResourcePack => ProjectType::Resourcepack,
        ContentKind::ShaderPack => ProjectType::Shader,
        ContentKind::DataPack => ProjectType::Mod,
    }
}

fn class_id(kind: ContentKind) -> ClassId {
    match kind {
        ContentKind::Mod => ClassId::Mods,
        ContentKind::ResourcePack => ClassId::ResourcePacks,
        ContentKind::ShaderPack => ClassId::Shaders,
        ContentKind::DataPack => ClassId::Mods,
    }
}

fn instance(root: &heronite_minecraft::Root, id: &str) -> Result<Instance, String> {
    heronite_minecraft::instance::load(root, id)
}

fn curseforge_key(paths: &heronite_data::DataPaths) -> Option<String> {
    let prefs = MinecraftPrefs::load(paths);
    let sealed = prefs.curseforge_key().unwrap_or_default();
    heronite_minecraft::curseforge::key_from_sources(&sealed)
}

fn modrinth_install(
    root: &heronite_minecraft::Root,
    instance: &Instance,
    request: &InstallContentRequest,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Vec<PathBuf>, String> {
    let loader = loader_name(instance.loader).unwrap_or("");
    let version = if let Some(id) = request.version_id.as_deref() {
        modrinth::version(id)?
    } else {
        modrinth::versions(&request.project_id, Some(&instance.mc_version), loader_name(instance.loader))?
            .into_iter()
            .next()
            .ok_or("this project has no compatible version for the instance")?
    };
    modrinth::download_version_with_dependencies(root, instance, &version, request.kind, &instance.mc_version, loader, cancel, progress)
}

fn curseforge_install(
    root: &heronite_minecraft::Root,
    instance: &Instance,
    key: &str,
    request: &InstallContentRequest,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Vec<PathBuf>, String> {
    let project_id = request.project_id.parse::<u64>().map_err(|_| "the CurseForge project id is not valid")?;
    let file = if let Some(id) = request.file_id {
        curseforge::files_bulk(key, &[id]).map_err(|e| e.to_string())?.data.into_iter().next().ok_or("the CurseForge file is missing")?
    } else {
        curseforge::files(key, project_id, Some(&instance.mc_version), loader_name(instance.loader))
            .map_err(|e| e.to_string())?
            .data
            .into_iter()
            .next()
            .ok_or("this project has no compatible version for the instance")?
    };
    let page = curseforge::get_mod(key, project_id).map(|m| m.data.website_url).unwrap_or_default();
    let url = match curseforge::distribution(&file, &page) {
        curseforge::Distribution::Allowed(url) => url,
        curseforge::Distribution::Blocked { page_url } => {
            return Err(format!("this file does not allow third-party downloads: {page_url}"))
        }
    };
    curseforge::download_file_with_dependencies(
        root,
        instance,
        key,
        &file,
        &url,
        request.kind,
        &instance.mc_version,
        loader_name(instance.loader).unwrap_or(""),
        cancel,
        progress,
    )
}

/// The file name a CurseForge blocked download should have. Used by the
/// Downloads watcher and by manual file picking.
pub fn blocked_file_name(blocked: &BlockedDownload) -> String {
    Path::new(&blocked.path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| blocked.path.clone())
}

/// Whether a dropped or downloaded file can satisfy a blocked entry. Matching
/// is deliberately by exact file name because the manifest does not carry the
/// blocked file's hash.
pub fn blocked_file_matches(blocked: &BlockedDownload, path: &Path) -> bool {
    path.file_name().map(|n| n.to_string_lossy() == blocked_file_name(blocked)).unwrap_or(false)
}

fn scan_instance(root: &heronite_minecraft::Root, instance_id: &str, kind: ContentKind) -> Result<Outcome, String> {
    let instance = instance(root, instance_id)?;
    let items = content::scan(root, &instance)?.into_iter().filter(|item| item.kind == kind).collect();
    Ok(Outcome::Content { instance_id: instance_id.into(), kind, items })
}

fn modrinth_updates(root: &heronite_minecraft::Root, instance: &Instance) -> Result<Vec<ContentUpdate>, String> {
    let loader = loader_name(instance.loader).unwrap_or("");
    Ok(modrinth::mod_updates(root, instance, &instance.mc_version, loader)?
        .into_iter()
        .map(|update| ContentUpdate {
            path: update.path,
            file_name: update.file_name,
            provider: ContentProvider::Modrinth,
            project_id: update.update.project_id,
            version_id: update.update.id,
            file_id: None,
            current_version: update.current_version_id.unwrap_or_else(|| tr!("local").to_string()),
            new_version: update.update.version_number,
        })
        .collect())
}

fn curseforge_updates(root: &heronite_minecraft::Root, instance: &Instance, key: &str) -> Result<Vec<ContentUpdate>, String> {
    let items = content::scan(root, instance)?.into_iter().filter(|item| item.kind == ContentKind::Mod).collect::<Vec<_>>();
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let mut fingerprints = Vec::new();
    let mut by_print = std::collections::HashMap::new();
    for item in &items {
        let print = curseforge::fingerprint_file(&item.path)?;
        fingerprints.push(print);
        by_print.insert(print, item.clone());
    }
    let answer = curseforge::fingerprints(key, &fingerprints).map_err(|e| e.to_string())?.data;
    let mut out = Vec::new();
    for (index, exact) in answer.exact_matches.iter().enumerate() {
        let Some(print) = answer.exact_fingerprints.get(index).copied() else { continue };
        let Some(item) = by_print.get(&print) else { continue };
        let Some(current) = exact.file.as_ref() else { continue };
        let newest = curseforge::files(key, current.mod_id, Some(&instance.mc_version), loader_name(instance.loader))
            .map_err(|e| e.to_string())?
            .data
            .into_iter()
            .next();
        let Some(newest) = newest else { continue };
        if newest.id != current.id {
            out.push(ContentUpdate {
                path: item.path.clone(),
                file_name: item.file_name.clone(),
                provider: ContentProvider::CurseForge,
                project_id: current.mod_id.to_string(),
                version_id: newest.id.to_string(),
                file_id: Some(newest.id),
                current_version: current.display_name.clone(),
                new_version: newest.display_name,
            });
        }
    }
    Ok(out)
}

impl MinecraftService {
    /// The cached scan for one instance and content kind.
    pub fn content_items(&self, instance_id: &str, kind: ContentKind) -> &[ContentItem] {
        self.content.get(&content_key(instance_id, kind)).map(Vec::as_slice).unwrap_or(&[])
    }

    /// The last update answers for an instance.
    pub fn content_updates(&self, instance_id: &str) -> &[ContentUpdate] {
        self.content_updates.get(instance_id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Modpack versions newer than the imported one, by instance id.
    pub fn modpack_update(&self, instance_id: &str) -> Option<&str> {
        self.pack_updates.get(instance_id).map(String::as_str)
    }

    /// Scans an instance kind in the background. Cheap enough to repeat after
    /// every install or removal, and the UI reads the cache through events.
    pub fn scan_content(&mut self, instance_id: String, kind: ContentKind, cx: &mut Context<Self>) {
        if self.content.contains_key(&super::content_key(&instance_id, kind)) {
            return;
        }
        let root = self.root.clone();
        self.spawn(Op::ScanContent, cx, move || scan_instance(&root, &instance_id, kind));
    }

    /// Enables or disables one item and rescans its kind.
    pub fn set_content_enabled(&mut self, item: ContentItem, enabled: bool, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let instance_id =
            item.path.ancestors().nth(3).and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.spawn(Op::ChangeContent, cx, move || {
            let instance = instance(&root, &instance_id)?;
            content::set_enabled_tracked(&root, &instance, &item, enabled)?;
            scan_instance(&root, &instance_id, item.kind)
        });
    }

    /// Removes one item. With `orphans`, dependency records that no other
    /// direct install still needs are removed too.
    pub fn remove_content(&mut self, instance_id: String, item: ContentItem, orphans: bool, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ChangeContent, cx, move || {
            let instance = instance(&root, &instance_id)?;
            if orphans {
                content::remove_with_dependencies(&root, &instance, &item)?;
            } else {
                content::remove_tracked(&root, &instance, &item)?;
            }
            scan_instance(&root, &instance_id, item.kind)
        });
    }

    /// Copies local jars or zips into the matching content folder.
    pub fn add_content_files(&mut self, instance_id: String, kind: ContentKind, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::ChangeContent, cx, move || {
            let instance = instance(&root, &instance_id)?;
            for path in &paths {
                content::add_file(&root, &instance, kind, path)?;
            }
            scan_instance(&root, &instance_id, kind)
        });
    }

    /// Starts a provider search. The id lets callers discard old answers, and
    /// the service also drops work answers that are no longer the newest.
    pub fn search_content(
        &mut self,
        instance_id: String,
        provider: ContentProvider,
        kind: ContentKind,
        query: String,
        sort: ContentSort,
        compatible: bool,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = self.next_search;
        self.next_search += 1;
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::SearchContent, cx, move || {
            let instance = instance(&root, &instance_id)?;
            let mc_version = compatible.then_some(instance.mc_version.as_str());
            let loader = if compatible { loader_name(instance.loader) } else { None };
            let result = match provider {
                ContentProvider::Modrinth => modrinth::search(
                    &query,
                    project_type(kind),
                    mc_version,
                    loader,
                    match sort {
                        ContentSort::Relevance => modrinth::SearchIndex::Relevance,
                        ContentSort::Downloads => modrinth::SearchIndex::Downloads,
                        ContentSort::Newest => modrinth::SearchIndex::Newest,
                        ContentSort::Updated => modrinth::SearchIndex::Updated,
                    },
                    0,
                    30,
                )
                .map(|r| ContentSearchResults::Modrinth(r.hits)),
                ContentProvider::CurseForge => {
                    let key = curseforge_key(&paths).ok_or_else(|| curseforge::CurseForgeError::MissingKey.to_string())?;
                    curseforge::search(
                        &key,
                        class_id(kind),
                        &query,
                        mc_version,
                        loader,
                        match sort {
                            ContentSort::Relevance => SortField::Popularity,
                            ContentSort::Downloads => SortField::TotalDownloads,
                            ContentSort::Newest => SortField::Featured,
                            ContentSort::Updated => SortField::LastUpdated,
                        },
                        0,
                        30,
                    )
                    .map(|r| ContentSearchResults::CurseForge(r.data))
                    .map_err(|e| e.to_string())
                }
                ContentProvider::Technic => technic::search(&query).map(|r| ContentSearchResults::Technic(r.modpacks)),
            };
            Ok(Outcome::Search(ContentSearch { id, instance_id, provider, kind, query, result }))
        });
        id
    }

    /// Installs provider content, including required dependencies.
    pub fn install_content(&mut self, request: InstallContentRequest, cx: &mut Context<Self>) -> u64 {
        let root = self.root.clone();
        let paths = self.paths.clone();
        let kind = request.kind;
        let instance_id = request.instance_id.clone();
        self.start_job(Op::InstallContent, JobKind::InstallContent, request.title.clone(), cx, move |cancel, tx, job| {
            let mut progress = super::progress_sender(tx, job);
            let instance = instance(&root, &request.instance_id)?;
            let result = match request.provider {
                ContentProvider::Modrinth => modrinth_install(&root, &instance, &request, &cancel, &mut progress),
                ContentProvider::CurseForge => {
                    let key = curseforge_key(&paths).ok_or_else(|| curseforge::CurseForgeError::MissingKey.to_string())?;
                    curseforge_install(&root, &instance, &key, &request, &cancel, &mut progress)
                }
                ContentProvider::Technic => Err("Technic projects are modpacks, not instance content".into()),
            };
            if cancel.load(Ordering::Relaxed) {
                return Ok(Outcome::Cancelled);
            }
            result?;
            scan_instance(&root, &instance_id, kind)
        })
    }

    /// Checks Modrinth hashes and, when a key exists, CurseForge fingerprints.
    pub fn check_content_updates(&mut self, instance_id: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::CheckContentUpdates, cx, move || {
            let instance = instance(&root, &instance_id)?;
            let mut updates = modrinth_updates(&root, &instance).unwrap_or_default();
            if let Some(key) = curseforge_key(&paths) {
                updates.extend(curseforge_updates(&root, &instance, &key).unwrap_or_default());
            }
            Ok(Outcome::ContentUpdates { instance_id, updates })
        });
    }

    /// Installs the newer provider files and removes the superseded files only
    /// after their replacements are present.
    pub fn update_content(&mut self, instance_id: String, updates: Vec<ContentUpdate>, cx: &mut Context<Self>) -> u64 {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        let title = tr!("Update Minecraft content").to_string();
        self.start_job(Op::UpdateContent, JobKind::UpdateContent, title, cx, move |cancel, tx, job| {
            let mut progress = super::progress_sender(tx, job);
            let instance = instance(&root, &instance_id)?;
            let total = updates.len() as u64;
            for (index, update) in updates.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(Outcome::Cancelled);
                }
                let downloaded = match update.provider {
                    ContentProvider::Modrinth => {
                        let version = modrinth::version(&update.version_id)?;
                        Some(modrinth::download_version(&root, &instance, &version, ContentKind::Mod, &cancel, &mut progress)?)
                    }
                    ContentProvider::CurseForge => {
                        let key = curseforge_key(&paths).ok_or_else(|| curseforge::CurseForgeError::MissingKey.to_string())?;
                        let file_id = update.file_id.ok_or("the CurseForge update has no file id")?;
                        let file = curseforge::files_bulk(&key, &[file_id])
                            .map_err(|e| e.to_string())?
                            .data
                            .into_iter()
                            .next()
                            .ok_or("the CurseForge update file is missing")?;
                        let page = curseforge::get_mod(&key, file.mod_id).map(|m| m.data.website_url).unwrap_or_default();
                        let url = match curseforge::distribution(&file, &page) {
                            curseforge::Distribution::Allowed(url) => url,
                            curseforge::Distribution::Blocked { page_url } => {
                                return Err(format!("the update does not allow third-party downloads: {page_url}"))
                            }
                        };
                        Some(curseforge::download_file(&root, &instance, &file, &url, ContentKind::Mod, &cancel, &mut progress)?)
                    }
                    ContentProvider::Technic => None,
                };
                if update.path.exists() && downloaded.as_deref() != Some(update.path.as_path()) {
                    let _ = std::fs::remove_file(&update.path);
                    let _ = content::forget_file(&root, &instance, &update.path);
                }
                progress(Progress { done: index as u64 + 1, total });
            }
            scan_instance(&root, &instance_id, ContentKind::Mod)
        })
    }

    /// Searches modpacks on the selected provider.
    pub fn search_modpacks(&mut self, provider: ContentProvider, query: String, cx: &mut Context<Self>) {
        let paths = self.paths.clone();
        self.spawn(Op::SearchModpacks, cx, move || {
            let result = match provider {
                ContentProvider::Modrinth => {
                    modrinth::search(&query, ProjectType::Modpack, None, None, modrinth::SearchIndex::Relevance, 0, 30)
                        .map(|r| ModpackSearchResults::Modrinth(r.hits))
                }
                ContentProvider::CurseForge => {
                    let key = curseforge_key(&paths).ok_or_else(|| curseforge::CurseForgeError::MissingKey.to_string())?;
                    curseforge::search(&key, ClassId::Modpacks, &query, None, None, SortField::Popularity, 0, 30)
                        .map(|r| ModpackSearchResults::CurseForge(r.data))
                        .map_err(|e| e.to_string())
                }
                ContentProvider::Technic => technic::search(&query).map(|r| ModpackSearchResults::Technic(r.modpacks)),
            };
            Ok(Outcome::ModpackSearch(ModpackSearch { provider, query, result }))
        });
    }

    /// Parses and plans a pasted modpack target or local archive.
    pub fn plan_modpack(&mut self, input: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        let plan_input = input.clone();
        self.spawn(Op::PlanModpack, cx, move || {
            let key = curseforge_key(&paths);
            let result = if Path::new(&input).is_file() {
                modpack::plan_archive_file(Path::new(&input))
            } else {
                let target = modpack::parse_target(&input).ok_or("this is not a supported Minecraft modpack link or archive")?;
                modpack::plan_target(
                    &target,
                    None,
                    None,
                    key.as_deref(),
                    &root.cache_dir(),
                    &std::sync::atomic::AtomicBool::new(false),
                    &mut |_| {},
                )
            };
            let result = match (result, key.as_deref()) {
                (Ok(plan), Some(key)) if matches!(plan.source, heronite_minecraft::instance::Source::Imported) => {
                    modpack::resolve_curseforge_plan(plan, key)
                }
                (other, _) => other,
            };
            Ok(Outcome::ModpackPlan { input: plan_input, result })
        });
    }

    /// Creates and installs a planned modpack. `name` replaces the pack's
    /// default instance name; `group` is applied after creation.
    pub fn install_modpack(&mut self, mut plan: ImportPlan, name: String, group: String, cx: &mut Context<Self>) -> u64 {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        if !name.trim().is_empty() {
            plan.name = name.trim().to_string();
        }
        let title = tr!("Install {name}", name = &plan.name).to_string();
        self.start_job(Op::InstallModpack, JobKind::InstallModpack, title, cx, move |cancel, tx, job| {
            let mut progress = super::progress_sender(tx, job);
            let mut id = heronite_minecraft::instance::Instance::new(&plan.name, &plan.mc_version).id;
            let base = id.clone();
            for n in 2.. {
                if !root.instance_dir(&id).exists() {
                    break;
                }
                id = format!("{base}-{n}");
            }
            modpack::execute(&plan, &root, &id, &cancel, &mut progress)?;
            if !group.trim().is_empty() {
                let mut made = heronite_minecraft::instance::load(&root, &id)?;
                made.group = group.trim().to_string();
                heronite_minecraft::instance::save(&root, &made)?;
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(Outcome::Cancelled);
            }
            let blocked = plan.blocked.clone();
            super::logic::instances_changed(&paths, &root).map(|(report, state)| Outcome::ModpackInstalled {
                report,
                state,
                instance_id: id,
                blocked,
            })
        })
    }

    /// Checks every Modrinth or CurseForge sourced instance for a newer pack.
    pub fn check_modpack_updates(&mut self, cx: &mut Context<Self>) {
        if self.last_pack_check.is_some_and(|at| at.elapsed() < Duration::from_secs(600)) {
            return;
        }
        self.last_pack_check = Some(Instant::now());
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::CheckContentUpdates, cx, move || {
            let key = curseforge_key(&paths);
            let mut updates = std::collections::HashMap::new();
            for instance in heronite_minecraft::instance::list(&root)? {
                if let Some(version) = modpack::check_update(&root, &instance, key.as_deref()).unwrap_or(None) {
                    updates.insert(instance.id.clone(), version);
                }
            }
            Ok(Outcome::ModpackUpdates(updates))
        });
    }

    /// Applies the newest version of the instance's Modrinth or CurseForge pack.
    pub fn update_modpack(&mut self, instance_id: String, cx: &mut Context<Self>) -> u64 {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        let title = self.instances.iter().find(|i| i.id == instance_id).map(|i| i.name.clone()).unwrap_or_else(|| instance_id.clone());
        self.start_job(Op::UpdateModpack, JobKind::UpdateModpack, title, cx, move |cancel, tx, job| {
            let mut progress = super::progress_sender(tx, job);
            let instance = instance(&root, &instance_id)?;
            let key = curseforge_key(&paths);
            modpack::update_instance(&root, &instance, key.as_deref(), &cancel, &mut progress)?;
            if cancel.load(Ordering::Relaxed) {
                return Ok(Outcome::Cancelled);
            }
            super::logic::instances_changed(&paths, &root).map(|(r, s)| Outcome::Synced(r, s))
        })
    }

    /// Exports an instance as a Modrinth mrpack.
    pub fn export_modpack(&mut self, instance_id: String, path: PathBuf, include_worlds: bool, cx: &mut Context<Self>) -> u64 {
        let root = self.root.clone();
        let title = self.instances.iter().find(|i| i.id == instance_id).map(|i| i.name.clone()).unwrap_or_else(|| instance_id.clone());
        self.start_job(Op::ExportModpack, JobKind::ExportModpack, title, cx, move |cancel, _tx, _job| {
            if cancel.load(Ordering::Relaxed) {
                return Ok(Outcome::Cancelled);
            }
            let instance = instance(&root, &instance_id)?;
            modpack::export_mrpack(&root, &instance, &path, include_worlds)?;
            Ok(Outcome::None)
        })
    }

    /// Saves a CurseForge key in the sealed Minecraft preferences. An empty
    /// key removes it.
    pub fn set_curseforge_key(&mut self, key: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::SetCurseForgeKey, cx, move || {
            let mut prefs = MinecraftPrefs::load(&paths);
            prefs.set_curseforge_api_key(&key).map_err(|e| e.to_string())?;
            prefs.save(&paths).map_err(|e| format!("{e:#}"))?;
            super::logic::snapshot(&paths, &root).map(Outcome::Snapshot)
        });
    }

    /// Whether any CurseForge key source is available.
    pub fn has_curseforge_key(&self) -> bool {
        curseforge_key(&self.paths).is_some()
    }

    /// Moves a user-picked file for a blocked CurseForge download into the
    /// instance and verifies only the exact expected file name, because the
    /// manifest entries do not include hashes for blocked files.
    pub fn import_blocked_file(&mut self, instance_id: String, blocked: BlockedDownload, source: PathBuf, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::WatchBlockedFile, cx, move || {
            if !blocked_file_matches(&blocked, &source) {
                return Err(tr!(
                    "This file is named {actual}; the modpack needs {expected}",
                    actual = source.file_name().map(|n| n.to_string_lossy()).unwrap_or_default(),
                    expected = blocked_file_name(&blocked)
                )
                .to_string());
            }
            let instance = instance(&root, &instance_id)?;
            let target = instance.game_dir(&root).join(&blocked.path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
            }
            std::fs::copy(&source, &target).map_err(|e| format!("could not copy {}: {e}", source.display()))?;
            scan_instance(&root, &instance_id, ContentKind::Mod)
        });
    }

    /// Watches the desktop Downloads folder briefly for a blocked file after
    /// the user opens its CurseForge page.
    pub fn watch_blocked_file(&mut self, instance_id: String, blocked: BlockedDownload, cx: &mut Context<Self>) -> u64 {
        let root = self.root.clone();
        let title = blocked_file_name(&blocked);
        self.start_job(Op::WatchBlockedFile, JobKind::InstallContent, title, cx, move |cancel, tx, job| {
            let mut progress = super::progress_sender(tx, job);
            let Some(downloads) = dirs::download_dir() else { return Err("the Downloads folder was not found".into()) };
            let expected = blocked_file_name(&blocked);
            let deadline = Instant::now() + Duration::from_secs(180);
            while Instant::now() < deadline {
                if cancel.load(Ordering::Relaxed) {
                    return Ok(Outcome::Cancelled);
                }
                let candidate = downloads.join(&expected);
                if candidate.is_file() {
                    let instance = instance(&root, &instance_id)?;
                    let target = instance.game_dir(&root).join(&blocked.path);
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
                    }
                    std::fs::copy(&candidate, &target).map_err(|e| format!("could not copy {}: {e}", candidate.display()))?;
                    return scan_instance(&root, &instance_id, ContentKind::Mod);
                }
                progress(Progress { done: 0, total: 0 });
                std::thread::sleep(Duration::from_secs(2));
            }
            Err(format!("{expected} did not appear in the Downloads folder"))
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use heronite_minecraft::content::ContentKind;
    use heronite_minecraft::Instance;

    use super::{blocked_file_matches, blocked_file_name, scan_instance, BlockedDownload, Outcome};

    fn blocked(path: &str) -> BlockedDownload {
        BlockedDownload { path: path.into(), project_id: "1".into(), file_id: "2".into(), page_url: "https://example.test".into() }
    }

    #[test]
    fn blocked_files_match_only_the_exact_file_name() {
        let file = blocked("mods/blocked-mod.jar");
        assert_eq!(blocked_file_name(&file), "blocked-mod.jar");
        assert!(blocked_file_matches(&file, Path::new("/home/user/Downloads/blocked-mod.jar")));
        assert!(!blocked_file_matches(&file, Path::new("/home/user/Downloads/other-mod.jar")));
        assert!(!blocked_file_matches(&file, Path::new("/home/user/Downloads/blocked-mod.jar.part")));
    }

    #[test]
    fn scan_instance_returns_the_matching_content_kind() {
        let temp = tempfile::tempdir().unwrap();
        let root = heronite_minecraft::Root::at(temp.path());
        let instance = Instance::new("Test", "1.21.1");
        heronite_minecraft::instance::save(&root, &instance).unwrap();
        let mods = instance.game_dir(&root).join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("one.jar"), b"one").unwrap();
        std::fs::write(mods.join("two.txt"), b"two").unwrap();
        let outcome = scan_instance(&root, &instance.id, ContentKind::Mod).unwrap();
        let Outcome::Content { items, .. } = outcome else { panic!("scan outcome") };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].file_name, "one.jar");
    }
}
