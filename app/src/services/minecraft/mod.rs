//! Minecraft Java Edition instances, accounts, versions and Java runtimes.
//! The service owns the state the Minecraft page will show; all file and
//! network work runs off the UI thread and reports back as events.
//!
//! There is no page yet: the Collection integration uses the service's first
//! sync, and the public methods below are the API the page handoff builds on.
// The page arrives in the next phase; until then most of this API has no caller.
#![allow(dead_code)]

mod content;
pub mod links;
mod logic;
mod manage;

#[allow(unused_imports)]
pub use links::{is_minecraft_link, parse_minecraft_link, MinecraftLink};

#[allow(unused_imports)]
pub use manage::{DiscoveredInstances, InstanceMedia, WorldBackupEntry};

#[allow(unused_imports)]
pub use content::{
    blocked_file_matches, blocked_file_name, ContentProvider, ContentSearch, ContentSearchResults, ContentSort, ContentUpdate,
    InstallContentRequest, ModpackSearch, ModpackSearchResults,
};

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use futures::StreamExt;
use gpui_kit::*;
use heronite_data::minecraft::MinecraftPrefs;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_minecraft::collection::Report;
use heronite_minecraft::content::{ContentItem, ContentKind};
use heronite_minecraft::modpack::ImportPlan;
use heronite_minecraft::msa::DeviceCode;
use heronite_minecraft::servers::{Server, ServerStatus};
use heronite_minecraft::worlds::World;
use heronite_minecraft::{Account, Accounts, Instance, JavaInstall, PrepareStage, Progress, Root, VersionManifest};

pub use logic::InstanceSpec;

const PROGRESS_EVERY: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
pub enum MinecraftEvent {
    /// The Collection sync after instances changed (or the startup one).
    Synced(Report),
    /// Instances, accounts, Java runtimes or preferences changed.
    State,
    /// The version manifest changed.
    Versions,
    /// A prepare or Java install's progress or state changed.
    Jobs,
    Notice {
        message: String,
        error: bool,
    },
    /// Microsoft returned the device code the user must enter.
    MicrosoftLoginCode(DeviceCode),
    /// Installed content changed or was scanned.
    Content,
    /// Content update answers changed.
    ContentUpdates,
    /// A content search finished. Stale answers are dropped before emission.
    SearchResults(ContentSearch),
    /// A modpack import plan is ready (or failed).
    ModpackPlan {
        input: String,
        result: Result<ImportPlan, String>,
    },
    /// A modpack search finished.
    ModpackSearchResults(ModpackSearch),
    /// The modpack update check state changed.
    ModpackUpdates,
    /// A modpack install finished with files CurseForge refuses to serve.
    BlockedFiles {
        instance_id: String,
        files: Vec<heronite_minecraft::modpack::BlockedDownload>,
    },
    /// A CurseForge or Modrinth deep link arrived.
    Link(MinecraftLink),
    /// Worlds, servers, media, logs or external instance discovery changed.
    Manage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    PrepareInstance,
    InstallJava,
    MicrosoftLogin,
    InstallContent,
    InstallModpack,
    UpdateContent,
    UpdateModpack,
    ExportModpack,
    BackupWorld,
    ImportWorld,
    ImportInstances,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobStatus {
    Working,
    Done,
    Failed,
    Cancelled,
}

/// A download the user can watch and cancel.
#[derive(Clone, Debug)]
pub struct MinecraftJob {
    pub id: u64,
    pub title: String,
    pub kind: JobKind,
    pub stage: Option<PrepareStage>,
    pub progress: Progress,
    pub status: JobStatus,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    SyncCollection,
    CreateInstance,
    RenameInstance,
    CopyInstance,
    DeleteInstance,
    UpdateSettings,
    AddAccount,
    SelectAccount,
    RemoveAccount,
    RefreshVersions,
    RefreshJava,
    InstallJava,
    PrepareInstance,
    MicrosoftLogin,
    YggdrasilLogin,
    RefreshAccount,
    ScanContent,
    ChangeContent,
    InstallContent,
    SearchContent,
    CheckContentUpdates,
    UpdateContent,
    PlanModpack,
    SearchModpacks,
    InstallModpack,
    UpdateModpack,
    ExportModpack,
    ManageWorlds,
    ManageServers,
    ScanMedia,
    DiscoverInstances,
    ImportInstances,
    SetCurseForgeKey,
    WatchBlockedFile,
}

enum Outcome {
    Synced(Report, logic::Snapshot),
    Snapshot(logic::Snapshot),
    Versions(VersionManifest),
    JavaInstalls(Vec<JavaInstall>),
    Content {
        instance_id: String,
        kind: ContentKind,
        items: Vec<ContentItem>,
    },
    ContentUpdates {
        instance_id: String,
        updates: Vec<ContentUpdate>,
    },
    Search(ContentSearch),
    ModpackSearch(ModpackSearch),
    ModpackPlan {
        input: String,
        result: Result<ImportPlan, String>,
    },
    ModpackUpdates(std::collections::HashMap<String, String>),
    ModpackInstalled {
        report: Report,
        state: logic::Snapshot,
        instance_id: String,
        blocked: Vec<heronite_minecraft::modpack::BlockedDownload>,
    },
    Worlds {
        instance_id: String,
        worlds: Vec<World>,
    },
    Servers {
        instance_id: String,
        servers: Vec<Server>,
    },
    ServerStatuses {
        instance_id: String,
        statuses: HashMap<String, ServerStatus>,
        icons: HashMap<String, PathBuf>,
    },
    Media(InstanceMedia),
    WorldBackups {
        instance_id: String,
        folder: String,
        backups: Vec<WorldBackupEntry>,
    },
    Datapacks {
        instance_id: String,
        folder: String,
        packs: Vec<String>,
    },
    LogText {
        path: PathBuf,
        text: String,
    },
    Discovered(DiscoveredInstances),
    Prepared,
    Cancelled,
    None,
}

enum Msg {
    Stage { job: u64, stage: PrepareStage },
    Progress { job: u64, progress: Progress },
    MicrosoftCode(DeviceCode),
}

impl EventEmitter<MinecraftEvent> for MinecraftService {}

/// The Minecraft service. Views read the state fields or use the accessors;
/// methods start their work in the background and return immediately.
pub struct MinecraftService {
    paths: DataPaths,
    root: Root,
    instances: Vec<Instance>,
    accounts: Accounts,
    versions: Option<VersionManifest>,
    java_installs: Vec<JavaInstall>,
    prefs: MinecraftPrefs,
    pub jobs: Vec<MinecraftJob>,
    content: HashMap<String, Vec<ContentItem>>,
    content_updates: HashMap<String, Vec<ContentUpdate>>,
    worlds: HashMap<String, Vec<World>>,
    servers: HashMap<String, Vec<Server>>,
    server_statuses: HashMap<String, HashMap<String, ServerStatus>>,
    server_icons: HashMap<String, HashMap<String, PathBuf>>,
    media: HashMap<String, InstanceMedia>,
    world_backups: HashMap<(String, String), Vec<WorldBackupEntry>>,
    log_text: HashMap<String, String>,
    datapacks: HashMap<(String, String), Vec<String>>,
    discovered: Vec<heronite_minecraft::discover::DiscoveredInstance>,
    pack_updates: HashMap<String, String>,
    pending_link: Option<MinecraftLink>,
    last_pack_check: Option<Instant>,
    next_search: u64,
    cancels: HashMap<u64, Arc<AtomicBool>>,
    tx: UnboundedSender<Msg>,
    next_job: u64,
}

impl MinecraftService {
    pub fn new(paths: DataPaths, cx: &mut Context<Self>) -> Self {
        let root = Root::default_for(&paths);
        let (tx, rx) = unbounded();
        let mut this = Self {
            paths,
            root,
            instances: Vec::new(),
            accounts: Accounts::default(),
            versions: None,
            java_installs: Vec::new(),
            prefs: MinecraftPrefs::default(),
            jobs: Vec::new(),
            content: HashMap::new(),
            content_updates: HashMap::new(),
            worlds: HashMap::new(),
            servers: HashMap::new(),
            server_statuses: HashMap::new(),
            server_icons: HashMap::new(),
            media: HashMap::new(),
            world_backups: HashMap::new(),
            log_text: HashMap::new(),
            datapacks: HashMap::new(),
            discovered: Vec::new(),
            pack_updates: HashMap::new(),
            pending_link: None,
            last_pack_check: None,
            next_search: 1,
            cancels: HashMap::new(),
            tx,
            next_job: 1,
        };
        this.listen(rx, cx);
        // Instances made before the page exists still enter the Collection.
        this.sync_collection(cx);
        this
    }

    pub fn instances(&self) -> &[Instance] {
        &self.instances
    }

    pub fn accounts(&self) -> &[Account] {
        &self.accounts.accounts
    }

    pub fn selected_account(&self) -> Option<&Account> {
        self.accounts.selected()
    }

    pub fn versions(&self) -> Option<&VersionManifest> {
        self.versions.as_ref()
    }

    pub fn java_installs(&self) -> &[JavaInstall] {
        &self.java_installs
    }

    pub fn prefs(&self) -> &MinecraftPrefs {
        &self.prefs
    }

    pub fn root(&self) -> &Root {
        &self.root
    }

    /// Takes the deep link waiting for the Minecraft page.
    pub fn take_link(&mut self) -> Option<MinecraftLink> {
        self.pending_link.take()
    }

    fn listen(&mut self, mut messages: UnboundedReceiver<Msg>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Some(msg) = messages.next().await {
                if this
                    .update(cx, |s, cx| {
                        match msg {
                            Msg::Stage { job, stage } => {
                                if let Some(j) = s.jobs.iter_mut().find(|j| j.id == job && j.status == JobStatus::Working) {
                                    j.stage = Some(stage);
                                    j.progress = Progress::default();
                                    cx.emit(MinecraftEvent::Jobs);
                                }
                            }
                            Msg::Progress { job, progress } => {
                                if let Some(j) = s.jobs.iter_mut().find(|j| j.id == job && j.status == JobStatus::Working) {
                                    j.progress = progress;
                                    cx.emit(MinecraftEvent::Jobs);
                                }
                            }
                            Msg::MicrosoftCode(code) => cx.emit(MinecraftEvent::MicrosoftLoginCode(code)),
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn apply_snapshot(&mut self, state: logic::Snapshot, cx: &mut Context<Self>) {
        self.instances = state.instances;
        self.accounts = state.accounts;
        self.java_installs = state.java_installs;
        self.prefs = state.prefs;
        cx.emit(MinecraftEvent::State);
    }

    fn finish(&mut self, op: Op, result: Result<Outcome, String>, job: Option<u64>, cx: &mut Context<Self>) {
        if let Some(id) = job {
            self.cancels.remove(&id);
        }
        let cancelled = matches!(result, Ok(Outcome::Cancelled));
        let failure = result.as_ref().err().cloned();
        match result {
            Ok(Outcome::Synced(report, state)) => {
                self.apply_snapshot(state, cx);
                if report.added + report.updated + report.removed > 0 {
                    cx.emit(MinecraftEvent::Synced(report));
                }
                if let Some(message) = success(op) {
                    cx.emit(MinecraftEvent::Notice { message, error: false });
                }
            }
            Ok(Outcome::Snapshot(state)) => {
                self.apply_snapshot(state, cx);
                if let Some(message) = success(op) {
                    cx.emit(MinecraftEvent::Notice { message, error: false });
                }
            }
            Ok(Outcome::Versions(versions)) => {
                self.versions = Some(versions);
                cx.emit(MinecraftEvent::Versions);
            }
            Ok(Outcome::Content { instance_id, kind, items }) => {
                self.content.insert(content_key(&instance_id, kind), items);
                cx.emit(MinecraftEvent::Content);
            }
            Ok(Outcome::ContentUpdates { instance_id, updates }) => {
                self.content_updates.insert(instance_id, updates);
                cx.emit(MinecraftEvent::ContentUpdates);
            }
            Ok(Outcome::Search(search)) => {
                if search.id + 1 == self.next_search {
                    cx.emit(MinecraftEvent::SearchResults(search));
                }
            }
            Ok(Outcome::ModpackSearch(search)) => cx.emit(MinecraftEvent::ModpackSearchResults(search)),
            Ok(Outcome::ModpackPlan { input, result }) => cx.emit(MinecraftEvent::ModpackPlan { input, result }),
            Ok(Outcome::ModpackUpdates(updates)) => {
                self.pack_updates = updates;
                cx.emit(MinecraftEvent::ModpackUpdates);
            }
            Ok(Outcome::Worlds { instance_id, worlds }) => {
                self.worlds.insert(instance_id, worlds);
                cx.emit(MinecraftEvent::Manage);
            }
            Ok(Outcome::Servers { instance_id, servers }) => {
                self.servers.insert(instance_id, servers);
                cx.emit(MinecraftEvent::Manage);
            }
            Ok(Outcome::ServerStatuses { instance_id, statuses, icons }) => {
                self.server_icons.insert(instance_id.clone(), icons);
                self.server_statuses.insert(instance_id, statuses);
                cx.emit(MinecraftEvent::Manage);
            }
            Ok(Outcome::Media(media)) => {
                self.media.insert(media.instance_id.clone(), media);
                cx.emit(MinecraftEvent::Manage);
            }
            Ok(Outcome::WorldBackups { instance_id, folder, backups }) => {
                self.world_backups.insert((instance_id, folder), backups);
                cx.emit(MinecraftEvent::Manage);
            }
            Ok(Outcome::Datapacks { instance_id, folder, packs }) => {
                self.datapacks.insert((instance_id, folder), packs);
                cx.emit(MinecraftEvent::Manage);
            }
            Ok(Outcome::LogText { path, text }) => {
                self.log_text.insert(path.display().to_string(), text);
                cx.emit(MinecraftEvent::Manage);
            }
            Ok(Outcome::Discovered(found)) => {
                self.discovered = found.0;
                cx.emit(MinecraftEvent::Manage);
            }
            Ok(Outcome::ModpackInstalled { report, state, instance_id, blocked }) => {
                self.apply_snapshot(state, cx);
                if report.added + report.updated + report.removed > 0 {
                    cx.emit(MinecraftEvent::Synced(report));
                }
                if let Some(message) = success(op) {
                    cx.emit(MinecraftEvent::Notice { message, error: false });
                }
                if !blocked.is_empty() {
                    cx.emit(MinecraftEvent::BlockedFiles { instance_id, files: blocked });
                }
            }
            Ok(Outcome::JavaInstalls(java)) => {
                self.java_installs = java;
                cx.emit(MinecraftEvent::State);
                if op == Op::InstallJava {
                    cx.emit(MinecraftEvent::Notice { message: tr!("The Java runtime is installed.").to_string(), error: false });
                }
            }
            Ok(Outcome::Prepared) => {
                cx.emit(MinecraftEvent::Notice { message: tr!("The Minecraft instance is ready.").to_string(), error: false });
            }
            Ok(Outcome::Cancelled) => {}
            Ok(Outcome::None) => {}
            Err(error) => {
                log::warn!("Minecraft {op:?}: {error}");
                cx.emit(MinecraftEvent::Notice { message: error_message(op, &error), error: true });
            }
        }
        if let Some(id) = job {
            if let Some(j) = self.jobs.iter_mut().find(|j| j.id == id) {
                j.status = if cancelled {
                    JobStatus::Cancelled
                } else if let Some(e) = failure {
                    j.error = Some(e);
                    JobStatus::Failed
                } else {
                    JobStatus::Done
                };
                cx.emit(MinecraftEvent::Jobs);
            }
        }
        cx.notify();
    }

    fn spawn(&mut self, op: Op, cx: &mut Context<Self>, work: impl FnOnce() -> Result<Outcome, String> + Send + 'static) {
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { work() }).await;
            this.update(cx, |s, cx| s.finish(op, result, None, cx)).ok();
        })
        .detach();
    }

    fn start_job(
        &mut self,
        op: Op,
        kind: JobKind,
        title: String,
        cx: &mut Context<Self>,
        work: impl FnOnce(Arc<AtomicBool>, UnboundedSender<Msg>, u64) -> Result<Outcome, String> + Send + 'static,
    ) -> u64 {
        let id = self.next_job;
        self.next_job += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancels.insert(id, cancel.clone());
        self.jobs.push(MinecraftJob {
            id,
            title,
            kind,
            stage: None,
            progress: Progress::default(),
            status: JobStatus::Working,
            error: None,
        });
        cx.emit(MinecraftEvent::Jobs);
        let tx = self.tx.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { work(cancel, tx, id) }).await;
            this.update(cx, |s, cx| s.finish(op, result, Some(id), cx)).ok();
        })
        .detach();
        cx.notify();
        id
    }

    /// Cancels a prepare or Java download.
    pub fn cancel_job(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(cancel) = self.cancels.get(&id) {
            cancel.store(true, Ordering::Relaxed);
            cx.emit(MinecraftEvent::Jobs);
            cx.notify();
        }
    }

    /// Syncs instances with the Collection now.
    pub fn sync_collection(&mut self, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::SyncCollection, cx, move || logic::sync_collection(&paths, &root).map(|(r, s)| Outcome::Synced(r, s)));
    }

    /// Creates an instance and its Collection entry.
    pub fn create_instance(&mut self, spec: InstanceSpec, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::CreateInstance, cx, move || logic::create_instance(&paths, &root, spec).map(|(r, s)| Outcome::Synced(r, s)));
    }

    pub fn rename_instance(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::RenameInstance, cx, move || logic::rename_instance(&paths, &root, &id, &name).map(|(r, s)| Outcome::Synced(r, s)));
    }

    pub fn copy_instance(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::CopyInstance, cx, move || logic::copy_instance(&paths, &root, &id, &name).map(|(r, s)| Outcome::Synced(r, s)));
    }

    /// Deletes the instance folder, saves and screenshots included, and its
    /// Collection entry.
    pub fn delete_instance(&mut self, id: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::DeleteInstance, cx, move || logic::delete_instance(&paths, &root, &id).map(|(r, s)| Outcome::Synced(r, s)));
    }

    pub fn update_settings(&mut self, instance: Instance, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::UpdateSettings, cx, move || logic::update_settings(&paths, &root, &instance).map(|(r, s)| Outcome::Synced(r, s)));
    }

    pub fn add_offline_account(&mut self, name: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::AddAccount, cx, move || logic::add_offline_account(&paths, &root, &name).map(Outcome::Snapshot));
    }

    pub fn select_account(&mut self, id: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::SelectAccount, cx, move || logic::select_account(&paths, &root, &id).map(Outcome::Snapshot));
    }

    pub fn remove_account(&mut self, id: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::RemoveAccount, cx, move || logic::remove_account(&paths, &root, &id).map(Outcome::Snapshot));
    }

    /// Starts Microsoft device-code sign-in. The job emits
    /// `MicrosoftLoginCode` when Microsoft answers, then waits for the user.
    pub fn start_microsoft_login(&mut self, cx: &mut Context<Self>) -> u64 {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.start_job(Op::MicrosoftLogin, JobKind::MicrosoftLogin, tr!("Microsoft account").to_string(), cx, move |cancel, tx, _job| {
            let prefs = MinecraftPrefs::load(&paths);
            let client = heronite_minecraft::msa::client_id(&prefs.msa_client_id);
            let http = heronite_minecraft::msa::NetAuthHttp;
            let code = heronite_minecraft::msa::request_device_code(&http, &client)?;
            let _ = tx.unbounded_send(Msg::MicrosoftCode(code.clone()));
            let account = heronite_minecraft::msa::finish_device_login(&http, &client, &code, &cancel)?;
            logic::add_signed_account(&paths, &root, account).map(Outcome::Snapshot)
        })
    }

    /// Adds an Ely.by, Drasl or compatible authlib-injector account.
    pub fn add_yggdrasil_account(
        &mut self,
        server: String,
        username: String,
        password: String,
        totp: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::YggdrasilLogin, cx, move || {
            let http = heronite_minecraft::msa::NetAuthHttp;
            let account = heronite_minecraft::yggdrasil::authenticate(&http, &server, &username, &password, totp.as_deref())?;
            logic::add_signed_account(&paths, &root, account).map(Outcome::Snapshot)
        });
    }

    /// Renews a signed-in account's token.
    pub fn refresh_account(&mut self, id: String, cx: &mut Context<Self>) {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        self.spawn(Op::RefreshAccount, cx, move || {
            let prefs = MinecraftPrefs::load(&paths);
            heronite_minecraft::msa::ensure_fresh(&root, &id, &prefs.msa_client_id)?;
            logic::snapshot(&paths, &root).map(Outcome::Snapshot)
        });
    }

    /// Removes the account and forgets its tokens.
    pub fn sign_out(&mut self, id: String, cx: &mut Context<Self>) {
        self.remove_account(id, cx);
    }

    /// Fetches Mojang's version manifest, keeping its disk cache.
    pub fn refresh_versions(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::RefreshVersions, cx, move || {
            heronite_minecraft::versions::manifest(&root.cache_dir(), heronite_minecraft::prepare::MANIFEST_MAX_AGE).map(Outcome::Versions)
        });
    }

    /// Detects the Java runtimes again.
    pub fn refresh_java(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.spawn(Op::RefreshJava, cx, move || Ok(Outcome::JavaInstalls(heronite_minecraft::java::detect(&root))));
    }

    /// Downloads and verifies a Temurin runtime. Returns the job id.
    pub fn install_java(&mut self, major: u32, cx: &mut Context<Self>) -> u64 {
        let root = self.root.clone();
        self.start_job(Op::InstallJava, JobKind::InstallJava, tr!("Java {major}", major = major).to_string(), cx, move |cancel, tx, id| {
            let _ = tx.unbounded_send(Msg::Stage { job: id, stage: PrepareStage::Java });
            let mut progress = progress_sender(tx.clone(), id);
            if let Err(e) = heronite_minecraft::java::install_temurin(&root, major, &cancel, &mut progress) {
                return if cancel.load(Ordering::Relaxed) { Ok(Outcome::Cancelled) } else { Err(e) };
            }
            Ok(Outcome::JavaInstalls(heronite_minecraft::java::detect(&root)))
        })
    }

    /// Downloads the instance's version, libraries, assets, loader and Java
    /// without starting it. Returns the job id.
    pub fn prepare_instance(&mut self, id: String, cx: &mut Context<Self>) -> u64 {
        let (paths, root) = (self.paths.clone(), self.root.clone());
        let title = self.instances.iter().find(|i| i.id == id).map(|i| i.name.clone()).unwrap_or_else(|| id.clone());
        self.start_job(Op::PrepareInstance, JobKind::PrepareInstance, title, cx, move |cancel, tx, job| {
            let instance = heronite_minecraft::instance::load(&root, &id)?;
            let prefs = MinecraftPrefs::load(&paths);
            let java_override = prefs.default_java_override.as_deref().filter(|p| !p.trim().is_empty()).map(std::path::PathBuf::from);
            let stage_tx = tx.clone();
            let mut stage = move |stage| {
                let _ = stage_tx.unbounded_send(Msg::Stage { job, stage });
            };
            let mut progress = progress_sender(tx, job);
            let result = heronite_minecraft::prepare::prepare_instance(
                &root,
                &instance,
                java_override.as_deref(),
                &cancel,
                &mut stage,
                &mut progress,
            );
            match result {
                Ok(_) => Ok(Outcome::Prepared),
                Err(_) if cancel.load(Ordering::Relaxed) => Ok(Outcome::Cancelled),
                Err(e) => Err(e),
            }
        })
    }

    /// The user took an instance's entry out of the Collection: the sync
    /// leaves it out until the instance is gone.
    pub fn note_removed(&mut self, app_name: &str, cx: &mut Context<Self>) {
        if let Err(e) = heronite_data::minecraft::mark_removed(&self.paths, app_name) {
            log::warn!("Minecraft: could not remember that {app_name} was removed: {e:#}");
            return;
        }
        self.sync_collection(cx);
    }
}

fn progress_sender(tx: UnboundedSender<Msg>, job: u64) -> impl FnMut(Progress) + Send {
    let mut last = Instant::now() - PROGRESS_EVERY;
    let mut sent = None;
    move |progress| {
        if sent == Some(progress) {
            return;
        }
        if last.elapsed() >= PROGRESS_EVERY || progress.done == progress.total {
            last = Instant::now();
            sent = Some(progress);
            let _ = tx.unbounded_send(Msg::Progress { job, progress });
        }
    }
}

fn error_message(op: Op, error: &str) -> String {
    match op {
        Op::SyncCollection => tr!("Could not sync the Minecraft instances: {error}", error = error),
        Op::CreateInstance | Op::RenameInstance | Op::CopyInstance | Op::DeleteInstance | Op::UpdateSettings => {
            tr!("Could not change the Minecraft instance: {error}", error = error)
        }
        Op::AddAccount | Op::SelectAccount | Op::RemoveAccount => {
            tr!("Could not change the Minecraft accounts: {error}", error = error)
        }
        Op::RefreshVersions => tr!("Could not read the Minecraft versions: {error}", error = error),
        Op::RefreshJava | Op::InstallJava => tr!("Could not install the Java runtime: {error}", error = error),
        Op::PrepareInstance => tr!("Could not prepare Minecraft: {error}", error = error),
        Op::MicrosoftLogin | Op::YggdrasilLogin | Op::RefreshAccount => {
            tr!("Could not sign in to the Minecraft account: {error}", error = error)
        }
        Op::ScanContent | Op::ChangeContent | Op::InstallContent => tr!("Could not change the Minecraft content: {error}", error = error),
        Op::SearchContent => tr!("Could not search Minecraft content: {error}", error = error),
        Op::CheckContentUpdates | Op::UpdateContent => tr!("Could not update the Minecraft content: {error}", error = error),
        Op::PlanModpack | Op::SearchModpacks | Op::InstallModpack | Op::UpdateModpack => {
            tr!("Could not install the Minecraft modpack: {error}", error = error)
        }
        Op::ExportModpack => tr!("Could not export the Minecraft modpack: {error}", error = error),
        Op::ManageWorlds => tr!("Could not change the Minecraft worlds: {error}", error = error),
        Op::ManageServers => tr!("Could not change the Minecraft servers: {error}", error = error),
        Op::ScanMedia => tr!("Could not read the Minecraft instance files: {error}", error = error),
        Op::DiscoverInstances | Op::ImportInstances => tr!("Could not import Minecraft instances: {error}", error = error),
        Op::SetCurseForgeKey => tr!("Could not save the CurseForge key: {error}", error = error),
        Op::WatchBlockedFile => tr!("Could not import the blocked file: {error}", error = error),
    }
}

pub(super) fn content_key(instance_id: &str, kind: ContentKind) -> String {
    format!("{instance_id}:{}", kind.folder())
}

fn success(op: Op) -> Option<String> {
    match op {
        Op::CreateInstance => Some(tr!("The Minecraft instance was created.").to_string()),
        Op::RenameInstance | Op::UpdateSettings => Some(tr!("The Minecraft instance was saved.").to_string()),
        Op::CopyInstance => Some(tr!("The Minecraft instance was copied.").to_string()),
        Op::DeleteInstance => Some(tr!("The Minecraft instance was deleted.").to_string()),
        Op::AddAccount | Op::MicrosoftLogin | Op::YggdrasilLogin => Some(tr!("The Minecraft account was added.").to_string()),
        Op::RemoveAccount => Some(tr!("The Minecraft account was removed.").to_string()),
        Op::ChangeContent => Some(tr!("The Minecraft content was changed.").to_string()),
        Op::InstallModpack | Op::UpdateModpack => Some(tr!("The Minecraft modpack is installed.").to_string()),
        Op::ExportModpack => Some(tr!("The Minecraft modpack was exported.").to_string()),
        Op::ImportInstances => Some(tr!("The Minecraft instances were imported.").to_string()),
        Op::SetCurseForgeKey => Some(tr!("The CurseForge key was saved.").to_string()),
        _ => None,
    }
}
