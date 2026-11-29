//! Instance settings drawer and its five tabs.

use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_minecraft::{Instance, Loader};
use std::time::Duration;

use super::logic::{
    filter_versions, format_env, java_major_fallback, join_args, loader_name, parse_env, parse_u32, split_args, validate_memory,
    MemoryProblem, VersionFilter,
};
use super::MinecraftPage;
use crate::dialogs::log_viewer::{LogViewer, Scope, Start};
use crate::theme;
use crate::ui::controls::{action_button, button_sm, segmented, tabs, toggle_row, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{
    input_box, meta_text, new_input, new_textarea, paragraph, select_field, select_menu_field, textarea_box, SelectOption,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Java,
    Memory,
    Launch,
    Logs,
    Worlds,
    Servers,
    Screenshots,
    CrashReports,
    Options,
    Mods,
    ResourcePacks,
    Shaders,
}

pub struct SettingsState {
    pub instance: Instance,
    pub tab: SettingsTab,
    pub name: Entity<InputState>,
    pub group: Entity<InputState>,
    pub icon_text: Entity<InputState>,
    pub version: Entity<InputState>,
    pub version_search: Entity<InputState>,
    pub version_filter: VersionFilter,
    pub version_open: bool,
    pub loader_version: Entity<InputState>,
    pub loader: Loader,
    pub loader_open: bool,
    pub java_custom: Entity<InputState>,
    pub java_open: bool,
    pub account_id: Option<String>,
    pub account_open: bool,
    pub min_memory: Entity<InputState>,
    pub max_memory: Entity<InputState>,
    pub jvm_args: Entity<InputState>,
    pub game_args: Entity<InputState>,
    pub env: Entity<TextareaState>,
    pub wrapper: Entity<InputState>,
    pub pre_launch: Entity<InputState>,
    pub post_exit: Entity<InputState>,
    pub width: Entity<InputState>,
    pub height: Entity<InputState>,
    pub error: Option<String>,
    pub system_memory_mb: u64,
    pub logs: Entity<LogViewer>,
    pub content_filter: Entity<InputState>,
    pub browse_input: Entity<InputState>,
    pub curseforge_key_input: Entity<InputState>,
    pub server_name: Entity<InputState>,
    pub server_address: Entity<InputState>,
    pub editing_server: Option<usize>,
    pub world_name_input: Entity<InputState>,
    pub rename_world: Option<String>,
    pub backup_world: Option<String>,
    pub datapack_world: Option<String>,
    pub confirm_delete_world: Option<String>,
    pub open_crash: Option<String>,
    pub log_search: Entity<InputState>,
    pub selected_log: Option<std::path::PathBuf>,
    pub log_open: bool,
    pub options_raw: Entity<TextareaState>,
    pub opt_fov: Entity<InputState>,
    pub opt_render_distance: Entity<InputState>,
    pub opt_max_fps: Entity<InputState>,
    pub opt_gui_scale: Entity<InputState>,
    pub opt_language: Entity<InputState>,
    pub opt_gamma: Entity<InputState>,
    pub opt_volume: Entity<InputState>,
    pub opt_fullscreen: bool,
    pub browse_open: bool,
    pub browse_provider: crate::services::minecraft::ContentProvider,
    pub browse_sort: crate::services::minecraft::ContentSort,
    pub browse_compatible: bool,
    pub browse_generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl SettingsState {
    pub fn new(instance: Instance, data_paths: heronite_data::DataPaths, window: &mut Window, cx: &mut Context<MinecraftPage>) -> Self {
        let app_name = heronite_minecraft::collection::app_name(&instance.id);
        let logs =
            cx.new(|cx| LogViewer::new(data_paths.clone(), Scope::Game(app_name.clone()), Start::Game(app_name), true, Some(430.), cx));
        fn input(window: &mut Window, cx: &mut Context<MinecraftPage>, value: String, placeholder: &str) -> Entity<InputState> {
            new_input(window, cx, &value, placeholder)
        }
        let version_search = new_input(window, cx, "", tr!("Search versions"));
        let content_filter = new_input(window, cx, "", tr!("Filter installed content"));
        let browse_input = new_input(window, cx, "", tr!("Search Modrinth or CurseForge"));
        let curseforge_key_input = new_input(window, cx, "", tr!("CurseForge API key"));
        let server_name = new_input(window, cx, "", tr!("Server name"));
        let server_address = new_input(window, cx, "", tr!("Server address"));
        let world_name_input = new_input(window, cx, "", tr!("World name"));
        let log_search = new_input(window, cx, "", tr!("Search the log"));
        let mut subscriptions = Vec::new();
        for input in [&version_search, &content_filter, &log_search] {
            subscriptions.push(cx.subscribe_in(input, window, |_, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }));
        }
        subscriptions.push(cx.subscribe_in(&browse_input, window, |page, _, ev: &InputEvent, _, cx| {
            if !matches!(ev, InputEvent::Change) {
                return;
            }
            let Some(settings) = page.settings.as_mut() else { return };
            settings.browse_generation += 1;
            let generation = settings.browse_generation;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(350)).await;
                this.update(cx, |page, cx| {
                    let Some(settings) = page.settings.as_mut().filter(|s| s.browse_open && s.browse_generation == generation) else {
                        return;
                    };
                    let Some(kind) = super::content_ui::content_kind(settings.tab) else { return };
                    let provider = settings.browse_provider;
                    let query = settings.browse_input.read(cx).value().to_string();
                    let instance_id = settings.instance.id.clone();
                    let sort = settings.browse_sort;
                    let compatible = settings.browse_compatible;
                    page.service.update(cx, |service, cx| service.search_content(instance_id, provider, kind, query, sort, compatible, cx));
                })
                .ok();
            })
            .detach();
            cx.notify();
        }));
        let options =
            heronite_minecraft::tuning::load_options(&heronite_minecraft::Root::default_for(&data_paths), &instance).unwrap_or_default();
        let options_raw = new_textarea(window, cx, &options.render(), 8);
        let opt_fov = input(window, cx, options.get("fov").unwrap_or("0.0").to_string(), "0.0");
        let opt_render_distance = input(window, cx, options.get("renderDistance").unwrap_or("12").to_string(), "12");
        let opt_max_fps = input(window, cx, options.get("maxFps").unwrap_or("120").to_string(), "120");
        let opt_gui_scale = input(window, cx, options.get("guiScale").unwrap_or("0").to_string(), "0");
        let opt_language = input(window, cx, options.get("lang").unwrap_or("en_us").to_string(), "en_us");
        let opt_gamma = input(window, cx, options.get("gamma").unwrap_or("1.0").to_string(), "1.0");
        let opt_volume = input(window, cx, options.get("soundCategory_master").unwrap_or("1.0").to_string(), "1.0");
        let opt_fullscreen = options.fullscreen().unwrap_or(false);
        let (width, height) = instance.window_size.unwrap_or((1280, 720));
        let state = Self {
            name: input(window, cx, instance.name.clone(), tr!("Instance name")),
            group: input(window, cx, instance.group.clone(), tr!("Group")),
            icon_text: input(window, cx, instance.icon.clone(), tr!("Icon text")),
            version: input(window, cx, instance.mc_version.clone(), tr!("Minecraft version")),
            version_search,
            version_filter: VersionFilter::Releases,
            version_open: false,
            loader_version: input(window, cx, instance.loader_version.clone().unwrap_or_default(), tr!("Loader version")),
            loader: instance.loader,
            loader_open: false,
            java_custom: input(
                window,
                cx,
                instance.java_override.as_ref().map(|p| p.display().to_string()).unwrap_or_default(),
                tr!("Custom Java binary"),
            ),
            java_open: false,
            account_id: instance.account_id.clone(),
            account_open: false,
            min_memory: input(window, cx, instance.min_memory_mb.to_string(), "512"),
            max_memory: input(window, cx, instance.max_memory_mb.to_string(), "4096"),
            jvm_args: input(window, cx, join_args(&instance.extra_jvm_args), tr!("Extra JVM arguments")),
            game_args: input(window, cx, join_args(&instance.extra_game_args), tr!("Extra game arguments")),
            env: new_textarea(window, cx, &format_env(&instance.env_vars), 4),
            wrapper: input(window, cx, instance.wrapper_command.clone().unwrap_or_default(), tr!("Wrapper command")),
            pre_launch: input(window, cx, instance.pre_launch_command.clone().unwrap_or_default(), tr!("Pre-launch command")),
            post_exit: input(window, cx, instance.post_exit_command.clone().unwrap_or_default(), tr!("Post-exit command")),
            width: input(window, cx, width.to_string(), "1280"),
            height: input(window, cx, height.to_string(), "720"),
            error: None,
            system_memory_mb: 0,
            instance,
            tab: SettingsTab::General,
            logs,
            content_filter,
            browse_input,
            curseforge_key_input,
            server_name,
            server_address,
            editing_server: None,
            world_name_input,
            rename_world: None,
            backup_world: None,
            datapack_world: None,
            confirm_delete_world: None,
            open_crash: None,
            log_search,
            selected_log: None,
            log_open: false,
            options_raw,
            opt_fov,
            opt_render_distance,
            opt_max_fps,
            opt_gui_scale,
            opt_language,
            opt_gamma,
            opt_volume,
            opt_fullscreen,
            browse_open: false,
            browse_provider: crate::services::minecraft::ContentProvider::Modrinth,
            browse_sort: crate::services::minecraft::ContentSort::Relevance,
            browse_compatible: true,
            browse_generation: 0,
            _subscriptions: subscriptions,
        };
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let keep = this
                .update(cx, |page, cx| {
                    let Some(settings) = page.settings.as_ref() else { return false };
                    if settings.tab == SettingsTab::Logs {
                        if let Some(path) = settings.selected_log.clone() {
                            page.service.update(cx, |service, cx| service.read_log(path, cx));
                        }
                    }
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        })
        .detach();
        state
    }
}

impl MinecraftPage {
    pub(super) fn save_settings(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.settings.take() else { return };
        let mut instance = state.instance.clone();
        instance.name = state.name.read(cx).value().trim().to_string();
        instance.group = state.group.read(cx).value().trim().to_string();
        instance.icon = state.icon_text.read(cx).value().trim().to_string();
        instance.mc_version = state.version.read(cx).value().trim().to_string();
        instance.loader = state.loader;
        instance.loader_version = Some(state.loader_version.read(cx).value().trim().to_string()).filter(|v| !v.is_empty());
        instance.account_id = state.account_id.clone();
        let custom_java = state.java_custom.read(cx).value().trim().to_string();
        instance.java_override = (!custom_java.is_empty()).then(|| std::path::PathBuf::from(custom_java));
        let min = parse_u32(&state.min_memory.read(cx).value()).unwrap_or(instance.min_memory_mb);
        let max = parse_u32(&state.max_memory.read(cx).value()).unwrap_or(instance.max_memory_mb);
        let system_mb = state.system_memory_mb;
        if let Err(problem) = validate_memory(min, max, system_mb) {
            let message = match problem {
                MemoryProblem::MinTooSmall => tr!("The minimum memory must be at least 256 MiB."),
                MemoryProblem::MaxBelowMin => tr!("The maximum memory must be at least the minimum memory."),
                MemoryProblem::MaxAboveSystem => tr!("The maximum memory is above the memory of this computer."),
            };
            self.settings = Some(state);
            if let Some(s) = self.settings.as_mut() {
                s.tab = SettingsTab::Memory;
                s.error = Some(message.to_string());
            }
            cx.notify();
            return;
        }
        instance.min_memory_mb = min;
        instance.max_memory_mb = max;
        instance.extra_jvm_args = split_args(&state.jvm_args.read(cx).value());
        instance.extra_game_args = split_args(&state.game_args.read(cx).value());
        instance.env_vars = parse_env(&state.env.read(cx).value());
        instance.wrapper_command = Some(state.wrapper.read(cx).value().trim().to_string()).filter(|v| !v.is_empty());
        instance.pre_launch_command = Some(state.pre_launch.read(cx).value().trim().to_string()).filter(|v| !v.is_empty());
        instance.post_exit_command = Some(state.post_exit.read(cx).value().trim().to_string()).filter(|v| !v.is_empty());
        let width = parse_u32(&state.width.read(cx).value());
        let height = parse_u32(&state.height.read(cx).value());
        instance.window_size = width.zip(height);
        if instance.name.is_empty() || instance.mc_version.is_empty() {
            self.settings = Some(state);
            if let Some(s) = self.settings.as_mut() {
                s.tab = SettingsTab::General;
                s.error = Some(tr!("The instance needs a name and a Minecraft version.").to_string());
            }
            cx.notify();
            return;
        }
        let mut options = heronite_minecraft::tuning::Options::parse(&state.options_raw.read(cx).value());
        options.set("fov", state.opt_fov.read(cx).value().trim().to_string());
        options.set("renderDistance", state.opt_render_distance.read(cx).value().trim().to_string());
        options.set("maxFps", state.opt_max_fps.read(cx).value().trim().to_string());
        options.set("guiScale", state.opt_gui_scale.read(cx).value().trim().to_string());
        options.set("lang", state.opt_language.read(cx).value().trim().to_string());
        options.set("gamma", state.opt_gamma.read(cx).value().trim().to_string());
        options.set("soundCategory_master", state.opt_volume.read(cx).value().trim().to_string());
        options.set("fullscreen", if state.opt_fullscreen { "true" } else { "false" });
        let root = self.service.read(cx).root().clone();
        if let Err(e) = heronite_minecraft::tuning::save_options(&root, &instance, &options) {
            log::warn!("could not save Minecraft options.txt: {e}");
        }
        self.service.update(cx, |service, cx| service.update_settings(instance, cx));
        cx.notify();
    }

    fn settings_field(label: &str, input: &Entity<InputState>) -> Div {
        div().flex().flex_col().gap(px(6.)).child(crate::ui::fields::field_label(label.to_string())).child(input_box(input, false))
    }

    pub(super) fn render_settings(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let content_tab = self
            .settings
            .as_ref()
            .and_then(|state| super::content_ui::content_kind(state.tab))
            .map(|kind| self.render_content_tab(kind, cx));
        let manage_tab = self.settings.as_ref().map(|state| state.tab).and_then(|tab| match tab {
            SettingsTab::Worlds => Some(self.render_worlds_tab(cx)),
            SettingsTab::Servers => Some(self.render_servers_tab(cx)),
            SettingsTab::Screenshots => Some(self.render_screenshots_tab(cx)),
            SettingsTab::CrashReports => Some(self.render_crashes_tab(cx)),
            _ => None,
        });
        let state = self.settings.as_ref().expect("settings state");
        let tab = state.tab;
        let instance_name = state.instance.name.clone();
        let tabs_bar = tabs(
            "mc-settings-tabs",
            &[
                (SettingsTab::General, tr!("General")),
                (SettingsTab::Java, tr!("Java")),
                (SettingsTab::Memory, tr!("Memory")),
                (SettingsTab::Launch, tr!("Launch")),
                (SettingsTab::Logs, tr!("Logs")),
                (SettingsTab::Worlds, tr!("Worlds")),
                (SettingsTab::Servers, tr!("Servers")),
                (SettingsTab::Screenshots, tr!("Screenshots")),
                (SettingsTab::CrashReports, tr!("Crash reports")),
                (SettingsTab::Options, tr!("Options")),
                (SettingsTab::Mods, tr!("Mods")),
                (SettingsTab::ResourcePacks, tr!("Resource packs")),
                (SettingsTab::Shaders, tr!("Shaders")),
            ],
            tab,
            {
                let entity = cx.entity();
                move |tab, _, cx| {
                    entity.update(cx, |page, cx| {
                        if let Some(s) = page.settings.as_mut() {
                            s.tab = tab;
                            if tab == SettingsTab::Logs && s.selected_log.is_none() {
                                let instance_id = s.instance.id.clone();
                                if let Some(log) =
                                    page.service.read(cx).media(&instance_id).and_then(|m| m.logs.first()).map(|l| l.path.clone())
                                {
                                    s.selected_log = Some(log.clone());
                                    page.service.update(cx, |service, cx| service.read_log(log, cx));
                                }
                            }
                        }
                        cx.notify();
                    });
                }
            },
        );
        let mut body = div().flex().flex_col().gap(px(14.)).child(tabs_bar);
        match tab {
            SettingsTab::General => {
                body = body.child(Self::settings_field(tr!("Name"), &state.name)).child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(div().flex_1().child(Self::settings_field(tr!("Group"), &state.group)))
                        .child(div().w(px(130.)).child(Self::settings_field(tr!("Icon"), &state.icon_text))),
                );
                let versions = self.service.read(cx).versions().map(|v| v.versions.clone()).unwrap_or_default();
                let filtered = filter_versions(&versions, state.version_filter, &state.version_search.read(cx).value());
                let version_options: Vec<SelectOption> = filtered
                    .iter()
                    .take(250)
                    .map(|v| SelectOption::from((SharedString::from(v.id.clone()), state.version.read(cx).value() == v.id)))
                    .collect();
                body = body
                    .child(segmented(
                        "mc-settings-version-kind",
                        &[
                            (VersionFilter::Releases, tr!("Releases")),
                            (VersionFilter::Snapshots, tr!("Snapshots")),
                            (VersionFilter::Old, tr!("Old versions")),
                            (VersionFilter::All, tr!("All")),
                        ],
                        state.version_filter,
                        true,
                        {
                            let entity = cx.entity();
                            move |filter, _, cx| {
                                entity.update(cx, |page, cx| {
                                    if let Some(s) = page.settings.as_mut() {
                                        s.version_filter = filter;
                                    }
                                    cx.notify();
                                });
                            }
                        },
                    ))
                    .child(select_menu_field(
                        "mc-settings-version",
                        Some(tr!("Minecraft version")),
                        state.version.read(cx).value().to_string(),
                        versions.is_empty(),
                        state.version_open,
                        version_options,
                        Some(&state.version_search),
                        cx,
                        |page, _, cx| {
                            if let Some(s) = page.settings.as_mut() {
                                s.version_open = !s.version_open;
                            }
                            cx.notify();
                        },
                        |page, index, window, cx| {
                            let versions = page.service.read(cx).versions().map(|v| v.versions.clone()).unwrap_or_default();
                            if let Some(s) = page.settings.as_mut() {
                                let query = s.version_search.read(cx).value().to_string();
                                let rows = filter_versions(&versions, s.version_filter, &query);
                                if let Some(v) = rows.get(index) {
                                    let id = v.id.clone();
                                    s.version.update(cx, |input, cx| input.set_value(id, window, cx));
                                }
                                s.version_open = false;
                            }
                            cx.notify();
                        },
                    ));
                if versions.is_empty() {
                    body = body.child(meta_text(tr!(
                        "Versions are being downloaded. If this stays empty, check the network connection and refresh."
                    )));
                }
                let loaders = [Loader::None, Loader::Fabric, Loader::Quilt, Loader::Forge, Loader::NeoForge];
                body = body.child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(div().flex_1().child(select_field(
                            "mc-settings-loader",
                            Some(tr!("Loader")),
                            loader_name(state.loader),
                            false,
                            state.loader_open,
                            loaders.iter().map(|l| (SharedString::from(loader_name(*l)), *l == state.loader)).collect(),
                            cx,
                            |page, _, cx| {
                                if let Some(s) = page.settings.as_mut() {
                                    s.loader_open = !s.loader_open;
                                }
                                cx.notify();
                            },
                            move |page, index, _, cx| {
                                if let (Some(s), Some(loader)) = (page.settings.as_mut(), loaders.get(index).copied()) {
                                    s.loader = loader;
                                    s.loader_open = false;
                                }
                                cx.notify();
                            },
                        )))
                        .child(div().flex_1().child(Self::settings_field(tr!("Loader version"), &state.loader_version))),
                );
                let accounts = self.service.read(cx).accounts().to_vec();
                let selected_pos =
                    state.account_id.as_deref().and_then(|id| accounts.iter().position(|a| a.id == id).map(|p| p + 1)).unwrap_or(0);
                let selected_label = if selected_pos == 0 {
                    tr!("Default account").to_string()
                } else {
                    accounts.get(selected_pos - 1).map(|a| a.username.clone()).unwrap_or_default()
                };
                let mut account_options = vec![(SharedString::from(tr!("Default account")), selected_pos == 0)];
                account_options
                    .extend(accounts.iter().enumerate().map(|(i, a)| (SharedString::from(a.username.clone()), selected_pos == i + 1)));
                body = body.child(select_field(
                    "mc-instance-account",
                    Some(tr!("Account")),
                    selected_label,
                    false,
                    state.account_open,
                    account_options,
                    cx,
                    |page, _, cx| {
                        if let Some(s) = page.settings.as_mut() {
                            s.account_open = !s.account_open;
                        }
                        cx.notify();
                    },
                    |page, index, _, cx| {
                        if let Some(s) = page.settings.as_mut() {
                            let accounts = page.service.read(cx).accounts().to_vec();
                            s.account_id = if index == 0 { None } else { accounts.get(index - 1).map(|a| a.id.clone()) };
                            s.account_open = false;
                        }
                        cx.notify();
                    },
                ));
                body = body.child(paragraph(tr!(
                    "Version and loader changes apply to the next prepare or launch. Files of the old version stay cached."
                )));
            }
            SettingsTab::Java => {
                let required = java_major_fallback(&state.version.read(cx).value());
                let service = self.service.read(cx);
                let installs = service.java_installs();
                let custom = state.java_custom.read(cx).value().trim().to_string();
                let selected = if custom.is_empty() { tr!("Automatic").to_string() } else { custom.clone() };
                let mut options = vec![(SharedString::from(tr!("Automatic")), custom.is_empty())];
                for install in installs {
                    let binary = install.binary.display().to_string();
                    options.push((SharedString::from(format!("Java {} · {}", install.major, binary)), custom == binary));
                }
                body = body
                    .child(paragraph(tr!(
                        "Minecraft {version} needs Java {major} or newer.",
                        version = state.version.read(cx).value().to_string(),
                        major = required
                    )))
                    .child(select_field(
                        "mc-java",
                        Some(tr!("Java runtime")),
                        selected,
                        false,
                        state.java_open,
                        options,
                        cx,
                        |page, _, cx| {
                            if let Some(s) = page.settings.as_mut() {
                                s.java_open = !s.java_open;
                            }
                            cx.notify();
                        },
                        |page, index, window, cx| {
                            let installs = page.service.read(cx).java_installs().to_vec();
                            if let Some(s) = page.settings.as_mut() {
                                let value = if index == 0 {
                                    String::new()
                                } else if let Some(install) = installs.get(index - 1) {
                                    install.binary.display().to_string()
                                } else {
                                    s.java_custom.read(cx).value().to_string()
                                };
                                s.java_custom.update(cx, |input, cx| input.set_value(value, window, cx));
                                s.java_open = false;
                            }
                            cx.notify();
                        },
                    ))
                    .child(Self::settings_field(tr!("Custom Java binary"), &state.java_custom))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(action_button(
                                "mc-install-java",
                                ButtonKind::Glass,
                                tr!("Install Java {major}", major = required),
                                true,
                                cx.listener(move |this, _, _, cx| {
                                    this.service.update(cx, |service, cx| {
                                        service.install_java(required, cx);
                                    });
                                }),
                            ))
                            .child(action_button(
                                "mc-refresh-java",
                                ButtonKind::Ghost,
                                tr!("Refresh"),
                                true,
                                cx.listener(|this, _, _, cx| {
                                    this.service.update(cx, |service, cx| service.refresh_java(cx));
                                }),
                            )),
                    );
            }
            SettingsTab::Memory => {
                let system_mb = state.system_memory_mb;
                body = body
                    .child(paragraph(tr!("This computer has {memory} MiB.", memory = system_mb)))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(Self::settings_field(tr!("Minimum memory (MiB)"), &state.min_memory)))
                            .child(div().flex_1().child(Self::settings_field(tr!("Maximum memory (MiB)"), &state.max_memory))),
                    )
                    .child(meta_text(tr!("Minecraft usually runs well with 2 to 4 GiB. Modded instances may need more.")));
                let mods = self.service.read(cx).content_items(&state.instance.id, heronite_minecraft::content::ContentKind::Mod).len();
                let recommended = heronite_minecraft::tuning::recommend_memory(
                    state.system_memory_mb as u32,
                    mods,
                    state.instance.loader != Loader::None,
                );
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(meta_text(tr!("Recommended {memory} MiB for {mods} mods", memory = recommended, mods = mods)))
                        .child(button_sm("mc-memory-apply", ButtonKind::Glass, tr!("Apply")).on_click(cx.listener(
                            move |this, _, window, cx| {
                                if let Some(s) = this.settings.as_ref() {
                                    let input = s.max_memory.clone();
                                    input.update(cx, |input, cx| input.set_value(recommended.to_string(), window, cx));
                                }
                            },
                        ))),
                );
                let mut presets = div().flex().flex_wrap().gap(px(8.));
                for preset in heronite_minecraft::tuning::jvm_presets() {
                    let args = preset.args.join(" ");
                    presets = presets.child(button_sm("mc-jvm-preset", ButtonKind::Ghost, preset.name).on_click(cx.listener(
                        move |this, _, window, cx| {
                            if let Some(s) = this.settings.as_mut() {
                                let input = s.jvm_args.clone();
                                input.update(cx, |input, cx| input.set_value(args.clone(), window, cx));
                                s.tab = SettingsTab::Launch;
                            }
                            cx.notify();
                        },
                    )));
                }
                body = body.child(crate::ui::fields::field_label(tr!("JVM presets").to_string())).child(presets);
            }
            SettingsTab::Launch => {
                body = body
                    .child(Self::settings_field(tr!("Extra JVM arguments"), &state.jvm_args))
                    .child(Self::settings_field(tr!("Extra game arguments"), &state.game_args))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(crate::ui::fields::field_label(tr!("Environment variables, one KEY=value per line").to_string()))
                            .child(textarea_box(&state.env, 4)),
                    )
                    .child(Self::settings_field(tr!("Wrapper command"), &state.wrapper))
                    .child(Self::settings_field(tr!("Pre-launch command"), &state.pre_launch))
                    .child(Self::settings_field(tr!("Post-exit command"), &state.post_exit))
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(Self::settings_field(tr!("Window width"), &state.width)))
                            .child(div().flex_1().child(Self::settings_field(tr!("Window height"), &state.height))),
                    )
                    .child(toggle_row("mc-fullscreen", tr!("Start fullscreen").to_string(), None, state.instance.fullscreen).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(s) = this.settings.as_mut() {
                                s.instance.fullscreen = !s.instance.fullscreen;
                            }
                            cx.notify();
                        }),
                    ));
            }
            SettingsTab::Worlds | SettingsTab::Servers | SettingsTab::Screenshots | SettingsTab::CrashReports => {
                if let Some(manage) = manage_tab {
                    body = body.child(manage);
                }
            }
            SettingsTab::Options => {
                body = body
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(Self::settings_field(tr!("Field of view"), &state.opt_fov)))
                            .child(div().flex_1().child(Self::settings_field(tr!("Render distance"), &state.opt_render_distance))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(Self::settings_field(tr!("Maximum FPS"), &state.opt_max_fps)))
                            .child(div().flex_1().child(Self::settings_field(tr!("GUI scale"), &state.opt_gui_scale))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(12.))
                            .child(div().flex_1().child(Self::settings_field(tr!("Language"), &state.opt_language)))
                            .child(div().flex_1().child(Self::settings_field(tr!("Brightness"), &state.opt_gamma))),
                    )
                    .child(Self::settings_field(tr!("Master volume"), &state.opt_volume))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(crate::ui::fields::field_label(tr!("Raw options.txt").to_string()))
                            .child(crate::ui::fields::textarea_box(&state.options_raw, 8)),
                    )
                    .child(toggle_row("mc-options-fullscreen", tr!("Fullscreen").to_string(), None, state.opt_fullscreen).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(s) = this.settings.as_mut() {
                                s.opt_fullscreen = !s.opt_fullscreen;
                            }
                            cx.notify();
                        }),
                    ))
                    .child(meta_text(tr!("Unknown options.txt keys are preserved when these values are saved.")));
            }
            SettingsTab::Mods | SettingsTab::ResourcePacks | SettingsTab::Shaders => {
                if let Some(content) = content_tab {
                    body = body.child(content);
                }
            }
            SettingsTab::Logs => {
                let key = Self::key_of(&state.instance);
                let logs = self.service.read(cx).media(&state.instance.id).map(|m| m.logs.clone()).unwrap_or_default();
                let selected_label = state
                    .selected_log
                    .as_ref()
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| tr!("Choose a log").to_string());
                let log_options: Vec<(SharedString, bool)> = logs
                    .iter()
                    .map(|log| (SharedString::from(log.file_name.clone()), state.selected_log.as_ref() == Some(&log.path)))
                    .collect();
                body = body.child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.))
                        .child(div().w(px(240.)).child(select_field(
                            "mc-log-picker",
                            Some(tr!("Log file")),
                            selected_label,
                            logs.is_empty(),
                            state.log_open,
                            log_options,
                            cx,
                            |page, _, cx| {
                                if let Some(s) = page.settings.as_mut() {
                                    s.log_open = !s.log_open;
                                }
                                cx.notify();
                            },
                            |page, index, _, cx| {
                                let Some(s) = page.settings.as_mut() else { return };
                                let instance_id = s.instance.id.clone();
                                let logs = page.service.read(cx).media(&instance_id).map(|m| m.logs.clone()).unwrap_or_default();
                                if let Some(log) = logs.get(index) {
                                    let path = log.path.clone();
                                    s.selected_log = Some(path.clone());
                                    s.log_open = false;
                                    page.service.update(cx, |service, cx| service.read_log(path, cx));
                                }
                                cx.notify();
                            },
                        )))
                        .child(div().flex_1().child(input_box(&state.log_search, false)))
                        .child(button_sm("mc-log-refresh", ButtonKind::Glass, tr!("Refresh")).on_click(cx.listener(|this, _, _, cx| {
                            let Some(state) = this.settings.as_ref() else { return };
                            if let Some(path) = state.selected_log.clone() {
                                this.service.update(cx, |service, cx| service.read_log(path, cx));
                            }
                        }))),
                );
                if let Some(path) = state.selected_log.clone() {
                    let text = self.service.read(cx).log_text(&path).unwrap_or("");
                    let query = state.log_search.read(cx).value();
                    let lines = heronite_minecraft::tuning::search_log(text, &query);
                    let shown = if lines.len() > 600 {
                        lines[lines.len() - 600..].join(
                            "
",
                        )
                    } else {
                        lines.join(
                            "
",
                        )
                    };
                    body = body.child(
                        div().id("mc-log-lines").h(px(285.)).overflow_y_scroll().rounded(px(8.)).bg(theme::recess_a(0.2)).p(px(10.)).child(
                            div().text_size(px(12.)).child(if shown.is_empty() { tr!("No log lines match.").to_string() } else { shown }),
                        ),
                    );
                } else {
                    body = body.child(meta_text(tr!("Choose a Minecraft log file.")));
                }
                body = body
                    .child(crate::ui::fields::field_label(tr!("Launcher log").to_string()))
                    .child(state.logs.clone().into_any_element())
                    .child(div().flex().justify_end().child(action_button(
                        "mc-troubleshoot",
                        ButtonKind::Glass,
                        tr!("Troubleshoot"),
                        true,
                        cx.listener(move |_, _, _, cx| {
                            cx.emit(crate::pages::PageEvent::Troubleshoot(key.clone()));
                        }),
                    )));
            }
        }
        if let Some(error) = &state.error {
            body = body.child(div().text_color(theme::danger_text()).child(error.clone()));
        }
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(10.))
            .child(action_button(
                "mc-settings-cancel",
                ButtonKind::Glass,
                tr!("Cancel"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.settings = None;
                    cx.notify();
                }),
            ))
            .child(action_button(
                "mc-settings-save",
                ButtonKind::Primary,
                tr!("Save"),
                true,
                cx.listener(|this, _, _, cx| this.save_settings(cx)),
            ));
        dialog(
            DialogProps {
                id: "minecraft-settings".into(),
                title: tr!("Minecraft instance - {name}", name = instance_name).into(),
                width: 880.,
                height: Some(640.),
            },
            body.into_any_element(),
            Some(footer.into_any_element()),
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.settings = None;
                        cx.notify();
                    });
                }
            },
        )
    }
}
