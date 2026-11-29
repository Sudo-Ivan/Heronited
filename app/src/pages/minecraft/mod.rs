//! The Minecraft page: instances and their play state, accounts, downloads
//! and the drawers that create and configure instances.

mod content_ui;
mod create;
mod defaults;
pub mod logic;
mod manage_ui;
mod render;
mod settings;

use std::collections::HashSet;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_minecraft::collection::app_name;
use heronite_minecraft::msa::DeviceCode;
use heronite_minecraft::Instance;

use crate::console::list::{ListNav, Outcome, Row};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::dialogs::art_images::DialogImages;
use crate::pages::commands::{CommandCtx, PageCommand, PaletteCommands};
use crate::pages::{PageCtx, PageEvent};
use crate::services::minecraft::{MinecraftEvent, MinecraftService};
use logic::InstanceSort;

pub use create::CreateState;
pub use defaults::DefaultsState;
pub use settings::SettingsState;

/// What the inline single-field prompt edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    Rename,
    Copy,
    Group,
}

pub struct TextPrompt {
    pub instance: String,
    pub kind: PromptKind,
    pub input: Entity<InputState>,
}

pub struct MinecraftPage {
    ctx: PageCtx,
    service: Entity<MinecraftService>,
    images: Entity<DialogImages>,
    search: Entity<InputState>,
    sort: InstanceSort,
    sort_open: bool,
    collapsed: HashSet<String>,
    create: Option<CreateState>,
    prepare_after_create: Option<String>,
    settings: Option<SettingsState>,
    accounts_open: bool,
    account_input: Entity<InputState>,
    account_error: Option<String>,
    microsoft_code: Option<DeviceCode>,
    microsoft_job: Option<u64>,
    latest_search: Option<crate::services::minecraft::ContentSearch>,
    modpack_search: Option<crate::services::minecraft::ModpackSearch>,
    modpack_plan: Option<(String, Result<heronite_minecraft::modpack::ImportPlan, String>)>,
    pending_modpack_link: Option<String>,
    link_mod: Option<crate::services::minecraft::MinecraftLink>,
    blocked_files: Option<(String, Vec<heronite_minecraft::modpack::BlockedDownload>)>,
    ygg_server: Entity<InputState>,
    ygg_username: Entity<InputState>,
    ygg_password: Entity<InputState>,
    ygg_totp: Entity<InputState>,
    ygg_error: Option<String>,
    defaults: Option<DefaultsState>,
    import_external: bool,
    import_excluded: HashSet<String>,
    menu: Option<(String, Point<Pixels>)>,
    delete: Option<Instance>,
    prompt: Option<TextPrompt>,
    notice: Option<(String, bool)>,
    console_list: ListNav,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PageEvent> for MinecraftPage {}

impl MinecraftPage {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let service = crate::services::minecraft(cx);
        let search = crate::ui::fields::new_input(window, cx, "", tr!("Search instances"));
        let account_input = crate::ui::fields::new_input(window, cx, "", tr!("Offline username"));
        let ygg_server = crate::ui::fields::new_input(window, cx, "", tr!("Server URL"));
        let ygg_username = crate::ui::fields::new_input(window, cx, "", tr!("Email or username"));
        let ygg_password = crate::ui::fields::new_input(window, cx, "", tr!("Password"));
        let ygg_totp = crate::ui::fields::new_input(window, cx, "", tr!("2FA code, if needed"));
        let images = cx.new(|cx| DialogImages::new_parts(&ctx.data_paths, &ctx.app, cx));
        let mut subscriptions = vec![cx.observe(&images, |_, _, cx| cx.notify())];
        subscriptions.push(cx.subscribe(&service, |this, _, ev, cx| match ev {
            MinecraftEvent::Notice { message, error } => {
                this.notice = Some((message.clone(), *error));
                cx.notify();
            }
            MinecraftEvent::Synced(_) => {
                cx.emit(PageEvent::LibraryChanged);
                cx.notify();
            }
            MinecraftEvent::State => {
                if let Some(name) = this.prepare_after_create.clone() {
                    if let Some(instance) = this.service.read(cx).instances().iter().find(|i| i.name == name).cloned() {
                        this.prepare_after_create = None;
                        let id = instance.id.clone();
                        this.service.update(cx, |service, cx| {
                            service.prepare_instance(id, cx);
                        });
                    }
                }
                cx.notify();
            }
            MinecraftEvent::Versions => {
                if let Some(create) = this.create.as_mut() {
                    create.versions = this.service.read(cx).versions().map(|v| v.versions.clone()).unwrap_or_default();
                    if create.version.is_none() {
                        create.version = create
                            .versions
                            .iter()
                            .find(|v| v.kind == heronite_minecraft::versions::VersionKind::Release)
                            .map(|v| v.id.clone());
                    }
                }
                cx.notify();
            }
            MinecraftEvent::Jobs => cx.notify(),
            MinecraftEvent::MicrosoftLoginCode(code) => {
                this.microsoft_code = Some(code.clone());
                cx.notify();
            }
            MinecraftEvent::Content | MinecraftEvent::ContentUpdates | MinecraftEvent::ModpackUpdates | MinecraftEvent::Manage => {
                cx.notify()
            }
            MinecraftEvent::BlockedFiles { instance_id, files } => {
                this.blocked_files = Some((instance_id.clone(), files.clone()));
                cx.notify();
            }
            MinecraftEvent::SearchResults(search) => {
                this.latest_search = Some(search.clone());
                cx.notify();
            }
            MinecraftEvent::ModpackPlan { input, result } => {
                this.modpack_plan = Some((input.clone(), result.clone()));
                cx.notify();
            }
            MinecraftEvent::ModpackSearchResults(search) => {
                this.modpack_search = Some(search.clone());
                cx.notify();
            }
            MinecraftEvent::Link(link) => {
                let _ = this.service.update(cx, |service, _| service.take_link());
                match link {
                    crate::services::minecraft::MinecraftLink::ModrinthModpack { slug } => {
                        this.pending_modpack_link = Some(slug.clone());
                    }
                    crate::services::minecraft::MinecraftLink::ModrinthMod { .. }
                    | crate::services::minecraft::MinecraftLink::CurseForgeInstall { .. } => {
                        this.link_mod = Some(link.clone());
                    }
                }
                cx.notify();
            }
        }));
        subscriptions.push(cx.observe(&service, |_, _, cx| cx.notify()));
        subscriptions.push(cx.subscribe_in(&search, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        if let Some(session) = crate::services::session::get(cx) {
            subscriptions.push(cx.observe(&session, |_, _, cx| cx.notify()));
        }
        // The manifest is cheap and cached; versions are ready when Create opens.
        service.update(cx, |service, cx| {
            if service.versions().is_none() {
                service.refresh_versions(cx);
            }
            if service.java_installs().is_empty() {
                service.refresh_java(cx);
            }
            service.check_modpack_updates(cx);
        });
        let mut this = Self {
            ctx,
            service: service.clone(),
            images,
            search,
            sort: InstanceSort::Name,
            sort_open: false,
            collapsed: HashSet::new(),
            create: None,
            prepare_after_create: None,
            settings: None,
            accounts_open: false,
            account_input,
            account_error: None,
            microsoft_code: None,
            microsoft_job: None,
            latest_search: None,
            modpack_search: None,
            modpack_plan: None,
            pending_modpack_link: None,
            link_mod: None,
            blocked_files: None,
            ygg_server,
            ygg_username,
            ygg_password,
            ygg_totp,
            ygg_error: None,
            defaults: None,
            import_external: false,
            import_excluded: HashSet::new(),
            menu: None,
            delete: None,
            prompt: None,
            notice: None,
            console_list: ListNav::default(),
            _subscriptions: subscriptions,
        };
        if let Some(link) = service.update(cx, |service, _| service.take_link()) {
            match link {
                crate::services::minecraft::MinecraftLink::ModrinthModpack { slug } => this.pending_modpack_link = Some(slug),
                crate::services::minecraft::MinecraftLink::ModrinthMod { .. }
                | crate::services::minecraft::MinecraftLink::CurseForgeInstall { .. } => this.link_mod = Some(link),
            }
        }
        match crate::env::value("HERONITE_DEBUG_MINECRAFT").as_deref() {
            Some("create-modpack") => {
                this.open_create(window, cx);
                if let Some(create) = this.create.as_mut() {
                    create.mode = create::CreateMode::Modpack;
                }
                this.service.update(cx, |service, cx| {
                    service.search_modpacks(crate::services::minecraft::ContentProvider::Modrinth, String::new(), cx);
                });
            }
            Some("settings-mods")
            | Some("browse")
            | Some("settings-worlds")
            | Some("settings-servers")
            | Some("settings-crashes")
            | Some("settings-screenshots") => {
                let root = this.service.read(cx).root().clone();
                if let Some(instance) = heronite_minecraft::instance::list(&root).ok().and_then(|mut i| i.drain(..).next()) {
                    let instance_id = instance.id.clone();
                    this.settings = Some(SettingsState::new(instance, this.ctx.data_paths.clone(), window, cx));
                    if let Some(settings) = this.settings.as_mut() {
                        settings.tab = match crate::env::value("HERONITE_DEBUG_MINECRAFT").as_deref() {
                            Some("settings-worlds") => settings::SettingsTab::Worlds,
                            Some("settings-servers") => settings::SettingsTab::Servers,
                            Some("settings-crashes") => settings::SettingsTab::CrashReports,
                            Some("settings-screenshots") => settings::SettingsTab::Screenshots,
                            _ => settings::SettingsTab::Mods,
                        };
                        settings.browse_open = crate::env::value("HERONITE_DEBUG_MINECRAFT").as_deref() == Some("browse");
                    }
                    let browse = crate::env::value("HERONITE_DEBUG_MINECRAFT").as_deref() == Some("browse");
                    this.service.update(cx, |service, cx| {
                        service.scan_content(instance_id.clone(), heronite_minecraft::content::ContentKind::Mod, cx);
                        service.check_content_updates(instance_id.clone(), cx);
                        service.scan_worlds(instance_id.clone(), cx);
                        service.scan_servers(instance_id.clone(), cx);
                        if crate::env::value("HERONITE_DEBUG_MINECRAFT").as_deref() == Some("settings-servers") {
                            service.use_fixture_server_statuses(&instance_id);
                        } else {
                            service.ping_servers(instance_id.clone(), cx);
                        }
                        service.scan_media(instance_id.clone(), cx);
                        if browse {
                            service.search_content(
                                instance_id,
                                crate::services::minecraft::ContentProvider::Modrinth,
                                heronite_minecraft::content::ContentKind::Mod,
                                String::new(),
                                crate::services::minecraft::ContentSort::Relevance,
                                true,
                                cx,
                            );
                        }
                    });
                }
            }
            Some("import-instances") => {
                this.import_external = true;
                this.service.update(cx, |service, cx| service.discover_instances(cx));
            }
            _ => {}
        }
        this
    }

    pub fn key_of(instance: &Instance) -> String {
        format!("sideload_{}", app_name(&instance.id))
    }

    fn instance(&self, id: &str, cx: &App) -> Option<Instance> {
        self.service.read(cx).instances().iter().find(|i| i.id == id).cloned()
    }

    fn play(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(instance) = self.instance(id, cx) {
            cx.emit(PageEvent::Play(Self::key_of(&instance)));
        }
    }

    fn open_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let versions = self.service.read(cx).versions().map(|v| v.versions.clone()).unwrap_or_default();
        self.create = Some(CreateState::new(versions, window, cx));
        self.menu = None;
        cx.notify();
    }

    fn open_settings(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(instance) = self.instance(id, cx) {
            let instance_id = instance.id.clone();
            self.settings = Some(SettingsState::new(instance, self.ctx.data_paths.clone(), window, cx));
            self.service.update(cx, |service, cx| {
                for kind in [
                    heronite_minecraft::content::ContentKind::Mod,
                    heronite_minecraft::content::ContentKind::ResourcePack,
                    heronite_minecraft::content::ContentKind::ShaderPack,
                ] {
                    service.scan_content(instance_id.clone(), kind, cx);
                }
                service.check_content_updates(instance_id.clone(), cx);
                service.scan_worlds(instance_id.clone(), cx);
                service.scan_servers(instance_id.clone(), cx);
                service.ping_servers(instance_id.clone(), cx);
                service.scan_media(instance_id.clone(), cx);
            });
            self.menu = None;
            cx.spawn(async move |this, cx| {
                let memory = cx.background_spawn(async move { crate::pages::settings::sysinfo::gather().memory_kb / 1024 }).await;
                this.update(cx, |page, cx| {
                    if page.settings.as_ref().is_some_and(|s| s.instance.id == instance_id) {
                        if let Some(s) = page.settings.as_mut() {
                            s.system_memory_mb = memory;
                        }
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
            cx.notify();
        }
    }

    fn open_prompt(&mut self, id: String, kind: PromptKind, initial: &str, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = match kind {
            PromptKind::Rename => tr!("Instance name"),
            PromptKind::Copy => tr!("Copy name"),
            PromptKind::Group => tr!("Group"),
        };
        let input = crate::ui::fields::new_input(window, cx, initial, placeholder);
        self.prompt = Some(TextPrompt { instance: id, kind, input });
        self.menu = None;
        cx.notify();
    }

    fn run_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(prompt) = self.prompt.take() else { return };
        let value = prompt.input.read(cx).value().trim().to_string();
        if matches!(prompt.kind, PromptKind::Rename | PromptKind::Copy) && value.is_empty() {
            return;
        }
        self.service.update(cx, |service, cx| match prompt.kind {
            PromptKind::Rename => service.rename_instance(prompt.instance, value, cx),
            PromptKind::Copy => service.copy_instance(prompt.instance, value, cx),
            PromptKind::Group => {
                if let Some(mut instance) = service.instances().iter().find(|i| i.id == prompt.instance).cloned() {
                    instance.group = value;
                    service.update_settings(instance, cx);
                }
            }
        });
        cx.notify();
    }

    fn menu_action(&mut self, action: &str, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        match action {
            "play" => self.play(&id, cx),
            "settings" => self.open_settings(&id, window, cx),
            "folder" => {
                if let Some(instance) = self.instance(&id, cx) {
                    let dir = self.service.read(cx).root().instance_dir(&instance.id);
                    if let Err(e) = crate::pages::settings::open_folder(&dir) {
                        cx.emit(PageEvent::Toast(tr!("Could not open the folder: {error}", error = e.to_string()).to_string(), true));
                    }
                }
            }
            "copy" => {
                if let Some(instance) = self.instance(&id, cx) {
                    let copy_name = tr!("{name} copy", name = instance.name);
                    self.open_prompt(id, PromptKind::Copy, &copy_name, window, cx);
                }
            }
            "rename" => {
                if let Some(instance) = self.instance(&id, cx) {
                    let name = instance.name.clone();
                    self.open_prompt(id, PromptKind::Rename, &name, window, cx);
                }
            }
            "group" => {
                if let Some(instance) = self.instance(&id, cx) {
                    let group = instance.group.clone();
                    self.open_prompt(id, PromptKind::Group, &group, window, cx);
                }
            }
            "delete" => {
                self.delete = self.instance(&id, cx);
                cx.notify();
            }
            "export" | "export-worlds" => {
                let export_id = id.clone();
                let include_worlds = action == "export-worlds";
                let file_name = self
                    .instance(&id, cx)
                    .map(|instance| format!("{}.mrpack", instance.name.replace(['/', '\\'], "-")))
                    .unwrap_or_else(|| "instance.mrpack".into());
                let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| std::path::PathBuf::from("."));
                let rx = cx.prompt_for_new_path(&dir, Some(&file_name));
                cx.spawn(async move |this, cx| {
                    let Ok(Ok(Some(mut path))) = rx.await else { return };
                    if path.extension().is_none() {
                        path.set_extension("mrpack");
                    }
                    this.update(cx, |this, cx| {
                        this.service.update(cx, |service, cx| {
                            service.export_modpack(export_id.clone(), path, include_worlds, cx);
                        });
                    })
                    .ok();
                })
                .detach();
            }
            "update-pack" => {
                self.service.update(cx, |service, cx| {
                    service.update_modpack(id.clone(), cx);
                });
            }
            _ => {}
        }
    }

    fn add_account(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.account_input.read(cx).value().trim().to_string();
        if !logic::valid_offline_name(&name) {
            self.account_error = Some(tr!("Use 1 to 16 letters, numbers or underscores.").to_string());
            cx.notify();
            return;
        }
        self.account_error = None;
        self.service.update(cx, |service, cx| service.add_offline_account(name, cx));
        self.account_input.update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn start_microsoft(&mut self, cx: &mut Context<Self>) {
        self.microsoft_code = None;
        let job = self.service.update(cx, |service, cx| service.start_microsoft_login(cx));
        self.microsoft_job = Some(job);
        cx.notify();
    }

    fn cancel_microsoft(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.microsoft_job.take() {
            self.service.update(cx, |service, cx| service.cancel_job(job, cx));
        }
        self.microsoft_code = None;
        cx.notify();
    }

    fn add_yggdrasil(&mut self, cx: &mut Context<Self>) {
        let server = self.ygg_server.read(cx).value().trim().to_string();
        let username = self.ygg_username.read(cx).value().trim().to_string();
        let password = self.ygg_password.read(cx).value().to_string();
        let totp = self.ygg_totp.read(cx).value().trim().to_string();
        if server.is_empty() || username.is_empty() || password.is_empty() {
            self.ygg_error = Some(tr!("Enter the server, username and password.").to_string());
            cx.notify();
            return;
        }
        self.ygg_error = None;
        self.service
            .update(cx, |service, cx| service.add_yggdrasil_account(server, username, password, (!totp.is_empty()).then_some(totp), cx));
        cx.notify();
    }

    fn close_modals(&mut self) -> bool {
        let was = self.create.is_some()
            || self.settings.is_some()
            || self.accounts_open
            || self.defaults.is_some()
            || self.delete.is_some()
            || self.prompt.is_some()
            || self.link_mod.is_some();
        self.create = None;
        self.settings = None;
        self.accounts_open = false;
        self.defaults = None;
        self.delete = None;
        self.prompt = None;
        self.link_mod = None;
        self.menu = None;
        was
    }

    fn console_rows(&self, cx: &App) -> Vec<Row> {
        let service = self.service.read(cx);
        let mut rows = vec![
            Row::action("create", tr!("Create instance")).icon(crate::icons::Icon::Add).verb(tr!("Create")),
            Row::action("accounts", tr!("Accounts")).icon(crate::icons::Icon::AccountCircle).verb(tr!("Open")),
            Row::action("defaults", tr!("Minecraft defaults")).icon(crate::icons::Icon::Settings).verb(tr!("Open")),
        ];
        for instance in service.instances() {
            let app = app_name(&instance.id);
            let (running, preparing) = crate::services::session::launch_state(cx, &app);
            let state = if running {
                tr!("Running").to_string()
            } else if let Some(p) = preparing {
                p
            } else {
                logic::version_line(instance)
            };
            rows.push(
                Row::action(format!("play:{}", instance.id), instance.name.clone())
                    .desc(state)
                    .icon(crate::icons::Icon::PlayArrow)
                    .verb(if running { tr!("Stop") } else { tr!("Play") }),
            );
            rows.push(Row::action(format!("settings:{}", instance.id), tr!("Settings of {name}", name = &instance.name)).verb(tr!("Open")));
        }
        rows
    }
}

impl PadTarget for MinecraftPage {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if pad == Pad::B {
            return self.close_modals();
        }
        if self.create.is_some()
            || self.settings.is_some()
            || self.accounts_open
            || self.defaults.is_some()
            || self.delete.is_some()
            || self.prompt.is_some()
        {
            return false;
        }
        let rows = self.console_rows(cx);
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Moved => true,
            Outcome::Activate(id) => {
                let id = id.as_ref();
                if id == "create" {
                    self.open_create(window, cx);
                } else if id == "accounts" {
                    self.accounts_open = true;
                    cx.notify();
                } else if id == "defaults" {
                    let prefs = self.service.read(cx).prefs().clone();
                    self.defaults = Some(DefaultsState::new(&prefs, window, cx));
                    cx.notify();
                } else if let Some(rest) = id.strip_prefix("play:") {
                    self.play(rest, cx);
                } else if let Some(rest) = id.strip_prefix("settings:") {
                    self.open_settings(rest, window, cx);
                }
                true
            }
            Outcome::Edge(Pad::Up) => false,
            _ => matches!(pad, Pad::Up | Pad::Down | Pad::ScrollUp | Pad::ScrollDown),
        }
    }

    fn hints(&self, _cx: &App) -> Vec<Hint> {
        vec![hint(Btn::A, tr!("Select")), hint(Btn::B, tr!("Back"))]
    }
}

impl PaletteCommands for MinecraftPage {
    fn palette_commands(_page: Option<&Self>, _ctx: &CommandCtx, _cx: &App) -> Vec<PageCommand> {
        vec![
            PageCommand::new("create", tr!("Create Minecraft instance"), "Minecraft", crate::icons::Icon::Add)
                .keywords("minecraft instance create new"),
            PageCommand::new("accounts", tr!("Minecraft accounts"), "Minecraft", crate::icons::Icon::AccountCircle)
                .keywords("minecraft account offline"),
            PageCommand::new("refresh-versions", tr!("Refresh Minecraft versions"), "Minecraft", crate::icons::Icon::Refresh)
                .keywords("minecraft versions refresh")
                .stay(),
        ]
    }

    fn run_palette_command(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        match id {
            "create" => self.open_create(window, cx),
            "accounts" => {
                self.accounts_open = true;
                cx.notify();
            }
            "refresh-versions" => self.service.update(cx, |service, cx| service.refresh_versions(cx)),
            _ => {}
        }
    }

    fn page_modal(&self) -> bool {
        self.create.is_some()
            || self.settings.is_some()
            || self.accounts_open
            || self.defaults.is_some()
            || self.delete.is_some()
            || self.prompt.is_some()
            || self.link_mod.is_some()
    }

    fn close_modal(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let closed = self.close_modals();
        if closed {
            cx.notify();
        }
        closed
    }
}

impl Render for MinecraftPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_page(window, cx)
    }
}
