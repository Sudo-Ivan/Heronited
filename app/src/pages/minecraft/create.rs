//! Create-instance drawer: Minecraft version, loader and loader version,
//! with the name suggested from them.

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_minecraft::versions::VersionRef;
use heronite_minecraft::Loader;

use super::logic::{curseforge_logo_url, filter_versions, loader_name, suggest_name, technic_icon_url, VersionFilter};
use super::MinecraftPage;
use crate::services::minecraft::{ContentProvider, InstanceSpec, ModpackSearchResults};
use crate::theme;
use crate::ui::controls::{action_button, segmented, toggle_row, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{input_box, meta_text, panel, paragraph, select_menu_field, SelectOption};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CreateMode {
    Loader,
    Modpack,
    Import,
}

pub struct CreateState {
    pub mode: CreateMode,
    pub modpack_provider: ContentProvider,
    pub modpack_input: Entity<InputState>,
    pub name: Entity<InputState>,
    pub group: Entity<InputState>,
    pub icon: Entity<InputState>,
    pub version_search: Entity<InputState>,
    pub versions: Vec<VersionRef>,
    pub version: Option<String>,
    pub version_filter: VersionFilter,
    pub version_open: bool,
    pub loader: Loader,
    pub loader_open: bool,
    pub loader_versions: Vec<String>,
    pub loader_version: Option<String>,
    pub loader_version_open: bool,
    pub loading_loader_versions: bool,
    pub loader_versions_error: Option<String>,
    pub prepare_after: bool,
    pub error: Option<String>,
    _subscriptions: Vec<Subscription>,
    suggested: String,
}

impl CreateState {
    pub fn new(versions: Vec<VersionRef>, window: &mut Window, cx: &mut Context<MinecraftPage>) -> Self {
        let version = versions.iter().find(|v| v.kind == heronite_minecraft::versions::VersionKind::Release).map(|v| v.id.clone());
        let suggested = suggest_name(version.as_deref().unwrap_or(""), Loader::None);
        let name = crate::ui::fields::new_input(window, cx, &suggested, tr!("Instance name"));
        let group = crate::ui::fields::new_input(window, cx, "", tr!("Group (optional)"));
        let icon = crate::ui::fields::new_input(window, cx, "", tr!("Icon text (optional)"));
        let version_search = crate::ui::fields::new_input(window, cx, "", tr!("Search versions"));
        let search_sub = cx.subscribe_in(&version_search, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            mode: CreateMode::Loader,
            modpack_provider: ContentProvider::Modrinth,
            modpack_input: crate::ui::fields::new_input(window, cx, "", tr!("Modpack URL, paste link or search text")),
            name,
            group,
            icon,
            version_search,
            versions,
            version,
            version_filter: VersionFilter::Releases,
            version_open: false,
            loader: Loader::None,
            loader_open: false,
            loader_versions: Vec::new(),
            loader_version: None,
            loader_version_open: false,
            loading_loader_versions: false,
            loader_versions_error: None,
            prepare_after: true,
            error: None,
            _subscriptions: vec![search_sub],
            suggested,
        }
    }

    fn suggestion(&self) -> String {
        suggest_name(self.version.as_deref().unwrap_or(""), self.loader)
    }

    /// Updates the suggested name unless the user already changed it.
    fn refresh_suggestion(&mut self, window: &mut Window, cx: &mut Context<MinecraftPage>) {
        let old = self.suggested.clone();
        let new = self.suggestion();
        let current = self.name.read(cx).value().to_string();
        if current.trim().is_empty() || current == old {
            self.name.update(cx, |input, cx| input.set_value(new.clone(), window, cx));
        }
        self.suggested = new;
    }

    fn loader_versions_for(mc: &str, loader: Loader) -> Result<Vec<String>, String> {
        match loader {
            Loader::None => Ok(Vec::new()),
            Loader::Fabric => heronite_minecraft::loaders::fabric_versions(mc),
            Loader::Quilt => heronite_minecraft::loaders::quilt_versions(mc),
            Loader::Forge => heronite_minecraft::loaders::forge_versions(mc).map(|mut v| {
                v.reverse();
                v
            }),
            Loader::NeoForge => heronite_minecraft::loaders::neoforge_versions(mc).map(|mut v| {
                v.reverse();
                v
            }),
        }
    }
}

impl MinecraftPage {
    pub(super) fn refresh_loader_versions(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.create.as_mut() else { return };
        if state.loader == Loader::None {
            state.loader_versions.clear();
            state.loader_version = None;
            state.loading_loader_versions = false;
            state.loader_versions_error = None;
            return;
        }
        let Some(mc) = state.version.clone() else { return };
        let loader = state.loader;
        state.loading_loader_versions = true;
        state.loader_versions_error = None;
        cx.spawn(async move |this, cx| {
            let mc_check = mc.clone();
            let result = cx.background_spawn(async move { CreateState::loader_versions_for(&mc, loader) }).await;
            this.update(cx, |page, cx| {
                if let Some(state) = page.create.as_mut().filter(|s| s.loader == loader && s.version.as_deref() == Some(mc_check.as_str()))
                {
                    state.loading_loader_versions = false;
                    match result {
                        Ok(versions) => {
                            state.loader_version = versions.first().cloned();
                            state.loader_versions = versions;
                            state.loader_versions_error = None;
                        }
                        Err(e) => {
                            state.loader_versions.clear();
                            state.loader_version = None;
                            state.loader_versions_error = Some(e);
                        }
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn create_instance_now(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.create.take() else { return };
        let name = state.name.read(cx).value().trim().to_string();
        let version = state.version.clone().unwrap_or_default();
        if name.is_empty() || version.is_empty() {
            self.create = Some(state);
            if let Some(s) = self.create.as_mut() {
                s.error = Some(tr!("Choose a name and a Minecraft version.").to_string());
            }
            cx.notify();
            return;
        }
        if state.loader != Loader::None && state.loader_version.is_none() {
            self.create = Some(state);
            if let Some(s) = self.create.as_mut() {
                s.error = Some(tr!("This loader is not available for the chosen Minecraft version.").to_string());
            }
            cx.notify();
            return;
        }
        let spec = InstanceSpec {
            name: name.clone(),
            mc_version: version,
            loader: state.loader,
            loader_version: state.loader_version.filter(|v| !v.is_empty()),
            group: state.group.read(cx).value().trim().to_string(),
            icon: state.icon.read(cx).value().trim().to_string(),
        };
        if state.prepare_after {
            self.prepare_after_create = Some(name);
        }
        self.service.update(cx, |service, cx| service.create_instance(spec, cx));
        cx.notify();
    }

    pub(super) fn render_create_loader(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mode_switch = self.create_mode_switch(cx);
        let state = self.create.as_ref().expect("create drawer state");
        let versions = filter_versions(&state.versions, state.version_filter, &state.version_search.read(cx).value());
        let version_options: Vec<SelectOption> = versions
            .iter()
            .take(250)
            .map(|v| SelectOption {
                label: v.id.clone().into(),
                selected: state.version.as_deref() == Some(v.id.as_str()),
                ..Default::default()
            })
            .collect();
        let loaders = [Loader::None, Loader::Fabric, Loader::Quilt, Loader::Forge, Loader::NeoForge];
        let loader_options =
            loaders.iter().map(|l| SelectOption::from((SharedString::from(loader_name(*l)), *l == state.loader))).collect::<Vec<_>>();
        let loader_version_options = state
            .loader_versions
            .iter()
            .take(200)
            .map(|v| SelectOption::from((SharedString::from(v.clone()), state.loader_version.as_deref() == Some(v.as_str()))))
            .collect::<Vec<_>>();

        let mut body = div().flex().flex_col().gap(px(14.));
        body = body.child(mode_switch);
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(crate::ui::fields::field_label(tr!("Name").to_string()))
                .child(input_box(&state.name, false)),
        );
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(crate::ui::fields::field_label(tr!("Minecraft version").to_string()))
                .child(segmented(
                    "mc-version-kind",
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
                                if let Some(s) = page.create.as_mut() {
                                    s.version_filter = filter;
                                    cx.notify();
                                }
                            });
                        }
                    },
                ))
                .child(select_menu_field(
                    "mc-version",
                    None,
                    state.version.clone().unwrap_or_else(|| tr!("Choose a version").to_string()),
                    state.versions.is_empty(),
                    state.version_open,
                    version_options,
                    Some(&state.version_search),
                    cx,
                    |page, _, cx| {
                        if let Some(s) = page.create.as_mut() {
                            s.version_open = !s.version_open;
                        }
                        cx.notify();
                    },
                    |page, index, window, cx| {
                        if let Some(s) = page.create.as_mut() {
                            let query = s.version_search.read(cx).value().to_string();
                            let rows = filter_versions(&s.versions, s.version_filter, &query);
                            if let Some(v) = rows.get(index).cloned() {
                                s.version = Some(v.id);
                                s.version_open = false;
                                s.refresh_suggestion(window, cx);
                                page.refresh_loader_versions(cx);
                            }
                        }
                        cx.notify();
                    },
                )),
        );
        if state.versions.is_empty() {
            body =
                body.child(meta_text(tr!("Versions are being downloaded. If this stays empty, check the network connection and refresh.")));
        }
        body = body.child(select_menu_field(
            "mc-loader",
            Some(tr!("Loader")),
            loader_name(state.loader),
            false,
            state.loader_open,
            loader_options,
            None,
            cx,
            |page, _, cx| {
                if let Some(s) = page.create.as_mut() {
                    s.loader_open = !s.loader_open;
                }
                cx.notify();
            },
            |page, index, window, cx| {
                let loaders = [Loader::None, Loader::Fabric, Loader::Quilt, Loader::Forge, Loader::NeoForge];
                if let Some(loader) = loaders.get(index).copied() {
                    if let Some(s) = page.create.as_mut() {
                        s.loader = loader;
                        s.loader_open = false;
                        s.refresh_suggestion(window, cx);
                    }
                    page.refresh_loader_versions(cx);
                }
                cx.notify();
            },
        ));
        if state.loader != Loader::None {
            let value = if state.loading_loader_versions {
                tr!("Loading loader versions...").to_string()
            } else {
                state.loader_version.clone().unwrap_or_else(|| tr!("Not available for this version").to_string())
            };
            body = body.child(select_menu_field(
                "mc-loader-version",
                Some(tr!("Loader version")),
                value,
                state.loader_versions.is_empty(),
                state.loader_version_open,
                loader_version_options,
                None,
                cx,
                |page, _, cx| {
                    if let Some(s) = page.create.as_mut() {
                        s.loader_version_open = !s.loader_version_open;
                    }
                    cx.notify();
                },
                |page, index, _, cx| {
                    if let Some(s) = page.create.as_mut() {
                        if let Some(v) = s.loader_versions.get(index).cloned() {
                            s.loader_version = Some(v);
                        }
                        s.loader_version_open = false;
                    }
                    cx.notify();
                },
            ));
            if let Some(error) = &state.loader_versions_error {
                body = body.child(meta_text(tr!("Could not load the loader versions: {error}", error = error)));
            } else if !state.loading_loader_versions && state.loader_versions.is_empty() {
                body = body.child(meta_text(tr!("This loader is not available for the chosen Minecraft version.")));
            }
        }
        body = body
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(crate::ui::fields::field_label(tr!("Group").to_string()))
                            .child(input_box(&state.group, false)),
                    )
                    .child(
                        div()
                            .w(px(130.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(crate::ui::fields::field_label(tr!("Icon").to_string()))
                            .child(input_box(&state.icon, false)),
                    ),
            )
            .child(
                toggle_row("mc-prepare-after", tr!("Download the instance after creating it").to_string(), None, state.prepare_after)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.create.as_mut() {
                            s.prepare_after = !s.prepare_after;
                        }
                        cx.notify();
                    })),
            );
        if let Some(error) = &state.error {
            body = body.child(div().text_color(theme::danger_text()).child(error.clone()));
        }
        if state.loader == Loader::Forge || state.loader == Loader::NeoForge {
            body = body.child(paragraph(tr!("The loader installer runs the first time the instance is prepared or started.")));
        }

        let can_create = state.version.is_some() && (state.loader == Loader::None || state.loader_version.is_some());
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(10.))
            .child(action_button(
                "mc-create-cancel",
                ButtonKind::Glass,
                tr!("Cancel"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.create = None;
                    cx.notify();
                }),
            ))
            .child(action_button(
                "mc-create-confirm",
                ButtonKind::Primary,
                tr!("Create instance"),
                can_create,
                cx.listener(|this, _, _, cx| this.create_instance_now(cx)),
            ));

        dialog(
            DialogProps {
                id: "minecraft-create".into(),
                title: tr!("Create a Minecraft instance").into(),
                width: 620.,
                height: Some(620.),
            },
            body.into_any_element(),
            Some(footer.into_any_element()),
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.create = None;
                        cx.notify();
                    });
                }
            },
        )
    }
}

impl MinecraftPage {
    pub(super) fn create_mode_switch(&mut self, cx: &mut Context<Self>) -> Div {
        let mode = self.create.as_ref().map(|s| s.mode).unwrap_or(CreateMode::Loader);
        segmented(
            "mc-create-mode",
            &[(CreateMode::Loader, tr!("Vanilla or loader")), (CreateMode::Modpack, tr!("Modpack")), (CreateMode::Import, tr!("Import"))],
            mode,
            true,
            {
                let entity = cx.entity();
                move |mode, _, cx| {
                    entity.update(cx, |page, cx| {
                        if let Some(state) = page.create.as_mut() {
                            state.mode = mode;
                        }
                        cx.notify();
                    });
                }
            },
        )
    }

    fn plan_input_for_hit(provider: ContentProvider, slug: &str) -> String {
        match provider {
            ContentProvider::Modrinth => format!("https://modrinth.com/modpack/{slug}"),
            ContentProvider::CurseForge => format!("https://www.curseforge.com/minecraft/modpacks/{slug}"),
            ContentProvider::Technic => format!("https://www.technicpack.net/modpack/{slug}"),
        }
    }

    fn modpack_result_rows(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(search) = self.modpack_search.clone() else {
            return div().child(meta_text(tr!("Search results will appear here.")));
        };
        let provider = search.provider;
        let mut rows = div().flex().flex_col().gap(px(8.));
        match &search.result {
            Err(error) => rows.child(div().text_color(theme::danger_text()).child(error.clone())),
            Ok(ModpackSearchResults::Modrinth(hits)) => {
                for hit in hits.iter().take(20) {
                    rows = rows.child(self.modpack_card(
                        provider,
                        &hit.slug,
                        &hit.title,
                        &hit.description,
                        hit.downloads,
                        hit.icon_url.clone(),
                        cx,
                    ));
                }
                rows
            }
            Ok(ModpackSearchResults::CurseForge(hits)) => {
                for hit in hits.iter().take(20) {
                    rows = rows.child(self.modpack_card(
                        provider,
                        &hit.slug,
                        &hit.name,
                        &hit.summary,
                        hit.download_count,
                        curseforge_logo_url(&hit.extra),
                        cx,
                    ));
                }
                rows
            }
            Ok(ModpackSearchResults::Technic(hits)) => {
                for hit in hits.iter().take(20) {
                    rows = rows.child(self.modpack_card(
                        provider,
                        &hit.slug,
                        &hit.display_name,
                        &hit.description,
                        hit.downloads,
                        technic_icon_url(&hit.extra),
                        cx,
                    ));
                }
                rows
            }
        }
    }

    fn modpack_card(
        &mut self,
        provider: ContentProvider,
        slug: &str,
        title: &str,
        summary: &str,
        downloads: u64,
        icon_url: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let input = Self::plan_input_for_hit(provider, slug);
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .p(px(10.))
            .rounded(px(theme::R_ITEM))
            .bg(theme::input_fill())
            .child(self.remote_icon(&format!("mc-pack-{provider:?}-{slug}"), icon_url, 42., cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(div().text_color(theme::text_bright()).child(title.to_string()))
                    .child(meta_text(format!("{} · {} downloads", provider.name(), downloads)))
                    .child(meta_text(summary.to_string())),
            )
            .child(action_button(
                SharedString::from(format!("mc-pack-plan-{provider:?}-{slug}")),
                ButtonKind::Primary,
                tr!("Choose"),
                true,
                cx.listener(move |this, _, _, cx| {
                    this.service.update(cx, |service, cx| service.plan_modpack(input.clone(), cx));
                }),
            ))
    }

    fn render_plan_summary(&mut self, cx: &mut Context<Self>) -> Div {
        let mut out = div().flex().flex_col().gap(px(8.));
        let Some((input, result)) = self.modpack_plan.clone() else { return out };
        match result {
            Err(error) => out.child(div().text_color(theme::danger_text()).child(error)),
            Ok(plan) => {
                let title = tr!(
                    "{name} · Minecraft {version} · {loader} · {count} files",
                    name = &plan.name,
                    version = &plan.mc_version,
                    loader = loader_name(plan.loader),
                    count = plan.files_to_download.len()
                )
                .to_string();
                let mut blocked_rows = div().flex().flex_col().gap(px(5.));
                for blocked in plan.blocked.iter().take(5) {
                    let url = blocked.page_url.clone();
                    blocked_rows = blocked_rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().flex_1().min_w_0().child(meta_text(blocked.path.clone())))
                            .child(action_button(
                                SharedString::from(format!("mc-open-blocked-{}-{}", blocked.project_id, blocked.file_id)),
                                ButtonKind::Ghost,
                                tr!("Open page"),
                                true,
                                cx.listener(move |_, _, _, cx| cx.open_url(&url)),
                            )),
                    );
                }
                out = out.child(
                    panel().child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().text_color(theme::text_bright()).child(title))
                            .child(meta_text(if plan.blocked.is_empty() {
                                tr!("No blocked files.").to_string()
                            } else {
                                tr!("{count} files need manual download from CurseForge.", count = plan.blocked.len()).to_string()
                            }))
                            .child(blocked_rows),
                    ),
                );
                out = out.child(div().flex().justify_end().child(action_button(
                    SharedString::from(format!("mc-install-planned-{input}")),
                    ButtonKind::Primary,
                    tr!("Install modpack"),
                    true,
                    cx.listener(move |this, _, _, cx| {
                        let Some(state) = this.create.as_ref() else { return };
                        let name = state.name.read(cx).value().trim().to_string();
                        let group = state.group.read(cx).value().trim().to_string();
                        this.service.update(cx, |service, cx| service.install_modpack(plan.clone(), name, group, cx));
                        this.create = None;
                        cx.notify();
                    }),
                )));
                out
            }
        }
    }

    pub(super) fn render_create_modpack(&mut self, _window: &mut Window, cx: &mut Context<Self>, import: bool) -> AnyElement {
        let mode_switch = self.create_mode_switch(cx);
        let state = self.create.as_ref().expect("create drawer state");
        let mut body = div().flex().flex_col().gap(px(14.)).child(mode_switch);
        body = body.child(
            div()
                .flex()
                .gap(px(12.))
                .child(div().flex_1().child(crate::ui::fields::labeled(tr!("Name"), input_box(&state.name, false))))
                .child(div().flex_1().child(crate::ui::fields::labeled(tr!("Group"), input_box(&state.group, false)))),
        );
        if !import {
            body = body.child(segmented(
                "mc-pack-provider",
                &[
                    (ContentProvider::Modrinth, tr!("Modrinth")),
                    (ContentProvider::CurseForge, tr!("CurseForge")),
                    (ContentProvider::Technic, tr!("Technic")),
                ],
                state.modpack_provider,
                true,
                {
                    let entity = cx.entity();
                    move |provider, _, cx| {
                        entity.update(cx, |page, cx| {
                            if let Some(state) = page.create.as_mut() {
                                state.modpack_provider = provider;
                            }
                            cx.notify();
                        });
                    }
                },
            ));
        }
        let provider = state.modpack_provider;
        body =
            body.child(div().flex().gap(px(10.)).child(div().flex_1().child(input_box(&state.modpack_input, false))).child(action_button(
                if import { "mc-plan-import" } else { "mc-pack-search" },
                ButtonKind::Glass,
                if import { tr!("Plan import") } else { tr!("Search") },
                true,
                cx.listener(move |this, _, _, cx| {
                    let Some(state) = this.create.as_ref() else { return };
                    let input = state.modpack_input.read(cx).value().trim().to_string();
                    if import || input.starts_with("http") || std::path::Path::new(&input).is_file() {
                        this.service.update(cx, |service, cx| service.plan_modpack(input, cx));
                    } else {
                        this.service.update(cx, |service, cx| service.search_modpacks(provider, input, cx));
                    }
                }),
            )));
        if import {
            body = body.child(div().flex().justify_end().child(action_button(
                "mc-import-choose-file",
                ButtonKind::Glass,
                tr!("Choose file"),
                true,
                cx.listener(|_this, _, window, cx| {
                    crate::ui::fields::choose_path(
                        window,
                        cx,
                        false,
                        tr!("Choose a modpack or instance archive"),
                        |page, path, window, cx| {
                            if let Some(state) = page.create.as_ref() {
                                state.modpack_input.update(cx, |input, cx| input.set_value(path, window, cx));
                            }
                        },
                    );
                }),
            )));
            body = body.child(meta_text(tr!(
                "Paste a Modrinth, CurseForge or Technic link, a pack archive URL, or choose a local mrpack or instance zip."
            )));
        } else {
            body = body.child(self.modpack_result_rows(cx));
        }
        body = body.child(self.render_plan_summary(cx));
        let footer = div().flex().justify_end().child(action_button(
            "mc-create-pack-cancel",
            ButtonKind::Glass,
            tr!("Cancel"),
            true,
            cx.listener(|this, _, _, cx| {
                this.create = None;
                cx.notify();
            }),
        ));
        dialog(
            DialogProps {
                id: "minecraft-create-modpack".into(),
                title: if import { tr!("Import a Minecraft instance or modpack").into() } else { tr!("Create from a modpack").into() },
                width: 780.,
                height: Some(640.),
            },
            body.into_any_element(),
            Some(footer.into_any_element()),
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.create = None;
                        cx.notify();
                    });
                }
            },
        )
    }

    pub(super) fn render_create(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.create.as_ref().map(|s| s.mode).unwrap_or(CreateMode::Loader) {
            CreateMode::Loader => self.render_create_loader(window, cx),
            CreateMode::Modpack => self.render_create_modpack(window, cx, false),
            CreateMode::Import => self.render_create_modpack(window, cx, true),
        }
    }
}
