//! Installed-content tabs and the provider browse drawer of an instance.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_images::ImageRef;
use heronite_minecraft::content::{ContentItem, ContentKind};

use super::logic::{content_warnings, curseforge_logo_url, filter_content};
use super::settings::SettingsTab;
use super::MinecraftPage;
use crate::icons::Icon;
use crate::services::minecraft::{ContentProvider, ContentSearchResults, ContentSort, InstallContentRequest};
use crate::theme;
use crate::ui::controls::{action_button, button_sm, icon_action_button, segmented, toggle_row, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{input_box, meta_text, panel, paragraph, search_box};
use crate::ui::icon;

pub fn content_kind(tab: SettingsTab) -> Option<ContentKind> {
    match tab {
        SettingsTab::Mods => Some(ContentKind::Mod),
        SettingsTab::ResourcePacks => Some(ContentKind::ResourcePack),
        SettingsTab::Shaders => Some(ContentKind::ShaderPack),
        _ => None,
    }
}

fn kind_name(kind: ContentKind) -> &'static str {
    match kind {
        ContentKind::Mod => "mods",
        ContentKind::ResourcePack => "resource packs",
        ContentKind::ShaderPack => "shaders",
        ContentKind::DataPack => "data packs",
    }
}

fn provider_label(update_provider: Option<ContentProvider>) -> SharedString {
    match update_provider {
        Some(ContentProvider::Modrinth) => "Modrinth".into(),
        Some(ContentProvider::CurseForge) => "CurseForge".into(),
        Some(ContentProvider::Technic) => "Technic".into(),
        None => tr!("Local").into(),
    }
}

impl MinecraftPage {
    /// A provider icon cached at card size, with the generic content glyph until it loads.
    pub(super) fn remote_icon(&mut self, id: &str, url: Option<String>, size: f32, cx: &mut Context<Self>) -> Div {
        let src = url
            .filter(|url| url.starts_with("http"))
            .and_then(|url| self.images.update(cx, |images, _| images.get(id, vec![ImageRef::Url(url)], size, size)));
        let base = div().size(px(size)).flex_none().rounded(px(10.)).overflow_hidden().bg(theme::recess_a(0.28));
        match src {
            Some(src) => base.child(img(src).size_full().object_fit(ObjectFit::Cover)),
            None => {
                base.child(div().size_full().flex().items_center().justify_center().child(icon(Icon::Extension, px(22.), theme::accent())))
            }
        }
    }

    /// The icon stored inside a local jar or zip, extracted once into the image cache.
    fn installed_icon(&self, item: &ContentItem, size: f32) -> Div {
        let base = div().size(px(size)).flex_none().rounded(px(8.)).overflow_hidden().bg(theme::recess_a(0.28));
        let mut extracted = None;
        if let Some(icon_name) = item.icon.as_deref() {
            let extension = std::path::Path::new(icon_name).extension().and_then(|e| e.to_str()).unwrap_or("png");
            let dir = self.ctx.data_paths.images_cache_dir().join("minecraft-content");
            let path = dir.join(format!("{}.{extension}", item.sha1));
            if path.exists() {
                extracted = Some(path);
            } else if let Some(bytes) = heronite_minecraft::content::icon_bytes(&item.path, icon_name) {
                if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&path, bytes).is_ok() {
                    extracted = Some(path);
                }
            }
        }
        match extracted {
            Some(path) => base.child(img(path).size_full().object_fit(ObjectFit::Cover)),
            None => base.child(div().size_full().flex().items_center().justify_center().child(icon(
                Icon::Extension,
                px(20.),
                theme::text_muted(),
            ))),
        }
    }

    fn content_row(
        &mut self,
        instance: heronite_minecraft::Instance,
        all: Vec<ContentItem>,
        item: ContentItem,
        cx: &mut Context<Self>,
    ) -> Div {
        let instance_id = instance.id.clone();
        let updates = self.service.read(cx).content_updates(&instance_id).to_vec();
        let update = updates.iter().find(|u| u.file_name == item.file_name).cloned();
        let mut title =
            div().flex().flex_wrap().items_center().gap(px(8.)).min_w_0().child(
                div().min_w_0().truncate().text_size(px(14.)).text_color(theme::text_bright()).child(item.display_name().to_string()),
            );
        if let Some(version) = &item.version {
            title = title.child(meta_text(version.clone()));
        }
        if !item.enabled {
            title = title.child(meta_text(tr!("Disabled")));
        }
        for warning in content_warnings(&item, instance.loader, &all).into_iter().take(2) {
            title = title.child(
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(theme::R_ITEM))
                    .bg(theme::accent_tint())
                    .text_color(theme::warning())
                    .text_size(px(11.5))
                    .child(warning),
            );
        }
        if let Some(update) = &update {
            title = title.child(
                div()
                    .px(px(7.))
                    .py(px(2.))
                    .rounded(px(theme::R_ITEM))
                    .bg(theme::accent_tint())
                    .text_color(theme::accent())
                    .text_size(px(11.5))
                    .child(tr!("Update to {version}", version = &update.new_version)),
            );
        }
        let item_icon = self.installed_icon(&item, 32.);
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(theme::R_ITEM))
            .bg(theme::input_fill())
            .child(item_icon)
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.)).child(title).child(meta_text(format!(
                "{} · {}",
                item.file_name,
                provider_label(update.as_ref().map(|u| u.provider).or(match item.provider.as_deref() {
                    Some("modrinth") => Some(ContentProvider::Modrinth),
                    Some("curseforge") => Some(ContentProvider::CurseForge),
                    Some("technic") => Some(ContentProvider::Technic),
                    _ => None,
                }))
            ))));
        let enabled = item.enabled;
        let toggle_item = item.clone();
        row = row.child(
            button_sm(
                SharedString::from(format!("mc-content-toggle-{}", item.file_name)),
                ButtonKind::Glass,
                if enabled { tr!("Enabled") } else { tr!("Disabled") },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.service.update(cx, |service, cx| service.set_content_enabled(toggle_item.clone(), !enabled, cx));
            })),
        );
        if let Some(update) = update {
            let update_instance = instance_id.clone();
            row = row.child(action_button(
                SharedString::from(format!("mc-content-update-{}", item.file_name)),
                ButtonKind::Primary,
                tr!("Update"),
                true,
                cx.listener(move |this, _, _, cx| {
                    this.service.update(cx, |service, cx| {
                        service.update_content(update_instance.clone(), vec![update.clone()], cx);
                    });
                }),
            ));
        }
        if let Some(parent) = item.path.parent().map(|p| p.to_path_buf()) {
            row = row.child(icon_action_button(
                SharedString::from(format!("mc-content-folder-{}", item.file_name)),
                ButtonKind::Ghost,
                Icon::FolderOpen,
                tr!("Open folder"),
                cx.listener(move |_, _, _, cx| {
                    cx.open_url(&format!("file://{}", parent.display()));
                }),
            ));
        }
        if let (Some(provider), Some(project)) = (item.provider.clone(), item.project_id.clone()) {
            let url = match provider.as_str() {
                "modrinth" => Some(format!("https://modrinth.com/project/{project}")),
                "curseforge" => Some(format!("https://www.curseforge.com/projects/{project}")),
                _ => None,
            };
            if let Some(url) = url {
                row = row.child(icon_action_button(
                    SharedString::from(format!("mc-content-project-{}", item.file_name)),
                    ButtonKind::Ghost,
                    Icon::OpenInNew,
                    tr!("Open project page"),
                    cx.listener(move |_, _, _, cx| cx.open_url(&url)),
                ));
            }
        }
        let remove_item = item.clone();
        let remove_instance = instance_id.clone();
        row.child(icon_action_button(
            SharedString::from(format!("mc-content-remove-{}", item.file_name)),
            ButtonKind::Ghost,
            Icon::DeleteOutline,
            tr!("Remove"),
            cx.listener(move |this, _, _, cx| {
                this.service.update(cx, |service, cx| service.remove_content(remove_instance.clone(), remove_item.clone(), false, cx));
            }),
        ))
    }

    pub(super) fn render_content_tab(&mut self, kind: ContentKind, cx: &mut Context<Self>) -> Div {
        let Some(state) = self.settings.as_ref() else { return div() };
        let instance = state.instance.clone();
        let content_filter_input = state.content_filter.clone();
        let filter = state.content_filter.read(cx).value();
        let items = filter_content(self.service.read(cx).content_items(&instance.id, kind), &filter);
        let updates = self.service.read(cx).content_updates(&instance.id).to_vec();
        let mut list = div().flex().flex_col().gap(px(8.));
        if items.is_empty() {
            let empty = div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(paragraph(match kind {
                    ContentKind::Mod => tr!("No mods are installed in this instance."),
                    ContentKind::ResourcePack => tr!("No resource packs are installed in this instance."),
                    ContentKind::ShaderPack => tr!("No shaders are installed in this instance."),
                    ContentKind::DataPack => tr!("No data packs are installed in this instance."),
                }))
                .child(meta_text(tr!("Install content with Browse, or add jar and zip files directly.")));
            list = list.child(panel().child(empty));
        } else {
            for item in items {
                list = list.child(self.content_row(
                    instance.clone(),
                    self.service.read(cx).content_items(&instance.id, kind).to_vec(),
                    item,
                    cx,
                ));
            }
        }
        let instance_for_add = instance.id.clone();
        let mut toolbar = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(div().w(px(240.)).child(search_box(&content_filter_input)))
            .child(action_button(
                SharedString::from(format!("mc-add-file-{}", kind.folder())),
                ButtonKind::Glass,
                tr!("Add from file"),
                true,
                cx.listener(move |_this, _, window, cx| {
                    let instance_for_file = instance_for_add.clone();
                    crate::ui::fields::choose_path(window, cx, false, tr!("Choose a jar or zip"), move |page, path, _, cx| {
                        page.service.update(cx, |service, cx| {
                            service.add_content_files(instance_for_file.clone(), kind, vec![std::path::PathBuf::from(path)], cx)
                        });
                    });
                }),
            ))
            .child(action_button(
                SharedString::from(format!("mc-check-updates-{}", kind.folder())),
                ButtonKind::Glass,
                tr!("Check for updates"),
                true,
                cx.listener({
                    let id = instance.id.clone();
                    move |this, _, _, cx| this.service.update(cx, |service, cx| service.check_content_updates(id.clone(), cx))
                }),
            ));
        if !updates.is_empty() {
            toolbar = toolbar.child(action_button(
                SharedString::from(format!("mc-update-all-{}", kind.folder())),
                ButtonKind::Primary,
                tr!("Update all ({count})", count = updates.len()),
                true,
                cx.listener({
                    let id = instance.id.clone();
                    move |this, _, _, cx| {
                        let updates = this.service.read(cx).content_updates(&id).to_vec();
                        this.service.update(cx, |service, cx| service.update_content(id.clone(), updates, cx));
                    }
                }),
            ));
        }
        let browse_instance = instance.id.clone();
        toolbar = toolbar.child(action_button(
            SharedString::from(format!("mc-browse-{}", kind.folder())),
            ButtonKind::Primary,
            tr!("Browse"),
            true,
            cx.listener(move |this, _, window, cx| {
                if let Some(settings) = this.settings.as_mut() {
                    settings.browse_input.update(cx, |input, cx| input.set_value("", window, cx));
                    settings.browse_open = true;
                }
                let id = browse_instance.clone();
                this.service.update(cx, |service, cx| {
                    service.scan_content(id.clone(), kind, cx);
                    service.search_content(id, ContentProvider::Modrinth, kind, String::new(), ContentSort::Relevance, true, cx);
                });
                cx.notify();
            }),
        ));
        let drop_instance = instance.id.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(toolbar)
            .child(list)
            .drag_over::<ExternalPaths>(|s, _, _, _| s.bg(theme::accent_wash()).rounded(px(theme::R_ITEM)))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                this.service.update(cx, |service, cx| {
                    service.add_content_files(drop_instance.clone(), kind, paths.paths().to_vec(), cx);
                });
            }))
    }

    fn search_result_rows(&mut self, instance_id: String, kind: ContentKind, cx: &mut Context<Self>) -> Div {
        let Some(state) = self.settings.as_ref() else { return div() };
        let provider = state.browse_provider;
        let mut rows = div().flex().flex_col().gap(px(8.));
        let Some(search) = self.latest_search.clone().filter(|s| s.instance_id == instance_id && s.provider == provider) else {
            return rows.child(meta_text(tr!("Search results will appear here.")));
        };
        let installed_items = self.service.read(cx).content_items(&instance_id, kind).to_vec();
        let available_updates = self.service.read(cx).content_updates(&instance_id).to_vec();
        match &search.result {
            Err(error) => rows.child(div().text_color(theme::danger_text()).child(error.clone())),
            Ok(ContentSearchResults::Modrinth(hits)) => {
                for hit in hits.iter().take(30) {
                    let update = available_updates.iter().find(|u| u.provider == provider && u.project_id == hit.project_id).cloned();
                    let installed = installed_items
                        .iter()
                        .any(|i| i.provider.as_deref() == Some("modrinth") && i.project_id.as_deref() == Some(hit.project_id.as_str()));
                    let request = InstallContentRequest {
                        instance_id: instance_id.clone(),
                        kind,
                        provider,
                        project_id: hit.project_id.clone(),
                        version_id: None,
                        file_id: None,
                        title: hit.title.clone(),
                    };
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .p(px(10.))
                            .rounded(px(theme::R_ITEM))
                            .bg(theme::input_fill())
                            .child(self.remote_icon(&format!("mc-browse-mr-{}", hit.project_id), hit.icon_url.clone(), 42., cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(div().text_color(theme::text_bright()).child(hit.title.clone()))
                                    .child(meta_text(format!("{} · {} downloads", hit.slug, hit.downloads)))
                                    .child(meta_text(hit.description.clone())),
                            )
                            .child(action_button(
                                SharedString::from(format!("mc-install-mr-{}", hit.project_id)),
                                ButtonKind::Primary,
                                if update.is_some() {
                                    tr!("Update")
                                } else if installed {
                                    tr!("Installed")
                                } else {
                                    tr!("Install")
                                },
                                !installed || update.is_some(),
                                cx.listener(move |this, _, _, cx| {
                                    this.service.update(cx, |service, cx| {
                                        if let Some(update) = update.clone() {
                                            service.update_content(request.instance_id.clone(), vec![update], cx);
                                        } else {
                                            service.install_content(request.clone(), cx);
                                        }
                                    });
                                }),
                            )),
                    );
                }
                rows
            }
            Ok(ContentSearchResults::CurseForge(mods)) => {
                for hit in mods.iter().take(30) {
                    let hit_project = hit.id.to_string();
                    let update = available_updates.iter().find(|u| u.provider == provider && u.project_id == hit_project).cloned();
                    let installed = installed_items
                        .iter()
                        .any(|i| i.provider.as_deref() == Some("curseforge") && i.project_id.as_deref() == Some(hit_project.as_str()));
                    let request = InstallContentRequest {
                        instance_id: instance_id.clone(),
                        kind,
                        provider,
                        project_id: hit.id.to_string(),
                        version_id: None,
                        file_id: None,
                        title: hit.name.clone(),
                    };
                    rows = rows.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .p(px(10.))
                            .rounded(px(theme::R_ITEM))
                            .bg(theme::input_fill())
                            .child(self.remote_icon(&format!("mc-browse-cf-{}", hit.id), curseforge_logo_url(&hit.extra), 42., cx))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(div().text_color(theme::text_bright()).child(hit.name.clone()))
                                    .child(meta_text(format!("{} · {} downloads", hit.slug, hit.download_count)))
                                    .child(meta_text(hit.summary.clone())),
                            )
                            .child(action_button(
                                SharedString::from(format!("mc-install-cf-{}", hit.id)),
                                ButtonKind::Primary,
                                if update.is_some() {
                                    tr!("Update")
                                } else if installed {
                                    tr!("Installed")
                                } else {
                                    tr!("Install")
                                },
                                !installed || update.is_some(),
                                cx.listener(move |this, _, _, cx| {
                                    this.service.update(cx, |service, cx| {
                                        if let Some(update) = update.clone() {
                                            service.update_content(request.instance_id.clone(), vec![update], cx);
                                        } else {
                                            service.install_content(request.clone(), cx);
                                        }
                                    });
                                }),
                            )),
                    );
                }
                rows
            }
            Ok(ContentSearchResults::Technic(_)) => {
                rows.child(meta_text(tr!("Technic results are modpacks. Install them from Create instance.")))
            }
        }
    }

    pub(super) fn render_browse(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.settings.as_ref()?;
        if !state.browse_open {
            return None;
        }
        let kind = content_kind(state.tab).unwrap_or(ContentKind::Mod);
        let instance = state.instance.clone();
        let provider = state.browse_provider;
        let has_key = self.service.read(cx).has_curseforge_key();
        let mut body = div().flex().flex_col().gap(px(12.)).child(segmented(
            "mc-browse-source",
            &[(ContentProvider::Modrinth, tr!("Modrinth")), (ContentProvider::CurseForge, tr!("CurseForge"))],
            provider,
            true,
            {
                let entity = cx.entity();
                move |provider, _, cx| {
                    entity.update(cx, |page, cx| {
                        if let Some(settings) = page.settings.as_mut() {
                            settings.browse_provider = provider;
                            let query = settings.browse_input.read(cx).value();
                            let id = settings.instance.id.clone();
                            let sort = settings.browse_sort;
                            let compatible = settings.browse_compatible;
                            page.service.update(cx, |service, cx| {
                                service.search_content(id, provider, kind, query.to_string(), sort, compatible, cx)
                            });
                        }
                        cx.notify();
                    });
                }
            },
        ));
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(segmented(
                    "mc-browse-sort",
                    &[
                        (ContentSort::Relevance, tr!("Relevance")),
                        (ContentSort::Downloads, tr!("Downloads")),
                        (ContentSort::Newest, tr!("Newest")),
                        (ContentSort::Updated, tr!("Updated")),
                    ],
                    state.browse_sort,
                    true,
                    {
                        let entity = cx.entity();
                        move |sort, _, cx| {
                            entity.update(cx, |page, cx| {
                                if let Some(settings) = page.settings.as_mut() {
                                    settings.browse_sort = sort;
                                    let provider = settings.browse_provider;
                                    let compatible = settings.browse_compatible;
                                    let query = settings.browse_input.read(cx).value().to_string();
                                    let id = settings.instance.id.clone();
                                    page.service
                                        .update(cx, |service, cx| service.search_content(id, provider, kind, query, sort, compatible, cx));
                                }
                                cx.notify();
                            });
                        }
                    },
                ))
                .child(
                    toggle_row(
                        "mc-browse-compatible",
                        tr!("Only versions compatible with this instance").to_string(),
                        None,
                        state.browse_compatible,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(settings) = this.settings.as_mut() {
                            settings.browse_compatible = !settings.browse_compatible;
                            let provider = settings.browse_provider;
                            let sort = settings.browse_sort;
                            let compatible = settings.browse_compatible;
                            let query = settings.browse_input.read(cx).value().to_string();
                            let id = settings.instance.id.clone();
                            this.service.update(cx, |service, cx| service.search_content(id, provider, kind, query, sort, compatible, cx));
                        }
                        cx.notify();
                    })),
                ),
        );
        if provider == ContentProvider::CurseForge && !has_key {
            body = body.child(panel().child(div().flex().flex_col().gap(px(8.)).child(paragraph(tr!(
                "CurseForge needs an API key before Heronited can search or download its files. Create a key at console.curseforge.com, then paste it here."
            ))).child(input_box(&state.curseforge_key_input, false)).child(div().flex().justify_end().child(action_button(
                "mc-save-curseforge-key",
                ButtonKind::Primary,
                tr!("Save key"),
                true,
                cx.listener(|this, _, _, cx| {
                    let Some(settings) = this.settings.as_ref() else { return };
                    let key = settings.curseforge_key_input.read(cx).value().trim().to_string();
                    this.service.update(cx, |service, cx| service.set_curseforge_key(key, cx));
                }),
            )))));
        } else {
            let input = state.browse_input.clone();
            body = body
                .child(div().flex().gap(px(10.)).child(div().flex_1().child(search_box(&input))).child(action_button(
                    "mc-browse-search",
                    ButtonKind::Glass,
                    tr!("Search"),
                    true,
                    cx.listener(move |this, _, _, cx| {
                        let Some(settings) = this.settings.as_ref() else { return };
                        let query = settings.browse_input.read(cx).value();
                        let id = settings.instance.id.clone();
                        let sort = settings.browse_sort;
                        let compatible = settings.browse_compatible;
                        this.service
                            .update(cx, |service, cx| service.search_content(id, provider, kind, query.to_string(), sort, compatible, cx));
                    }),
                )))
                .child(meta_text(tr!(
                    "Filtered for Minecraft {version} and {loader}. Required dependencies install with the mod.",
                    version = instance.mc_version.clone(),
                    loader = super::logic::loader_name(instance.loader)
                )))
                .child(self.search_result_rows(instance.id.clone(), kind, cx));
        }
        Some(dialog(
            DialogProps {
                id: "minecraft-content-browse".into(),
                title: tr!("Browse {kind}", kind = kind_name(kind)).into(),
                width: 780.,
                height: Some(600.),
            },
            body.into_any_element(),
            None,
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        if let Some(settings) = page.settings.as_mut() {
                            settings.browse_open = false;
                        }
                        cx.notify();
                    });
                }
            },
        ))
    }
}

impl MinecraftPage {
    pub(super) fn render_link_mod(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let link = self.link_mod.clone()?;
        let instances = self.service.read(cx).instances().to_vec();
        let mut rows = div().flex().flex_col().gap(px(8.));
        for instance in instances.into_iter().filter(|i| i.loader != heronite_minecraft::Loader::None) {
            let request = match &link {
                crate::services::minecraft::MinecraftLink::ModrinthMod { slug } => InstallContentRequest {
                    instance_id: instance.id.clone(),
                    kind: ContentKind::Mod,
                    provider: ContentProvider::Modrinth,
                    project_id: slug.clone(),
                    version_id: None,
                    file_id: None,
                    title: slug.clone(),
                },
                crate::services::minecraft::MinecraftLink::CurseForgeInstall { addon_id, file_id } => InstallContentRequest {
                    instance_id: instance.id.clone(),
                    kind: ContentKind::Mod,
                    provider: ContentProvider::CurseForge,
                    project_id: addon_id.to_string(),
                    version_id: None,
                    file_id: *file_id,
                    title: format!("CurseForge {addon_id}"),
                },
                crate::services::minecraft::MinecraftLink::ModrinthModpack { .. } => continue,
            };
            rows = rows.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(10.))
                    .rounded(px(theme::R_ITEM))
                    .bg(theme::input_fill())
                    .child(div().flex_1().child(instance.name.clone()))
                    .child(action_button(
                        SharedString::from(format!("mc-link-install-{}", instance.id)),
                        ButtonKind::Primary,
                        tr!("Install"),
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.service.update(cx, |service, cx| service.install_content(request.clone(), cx));
                            this.link_mod = None;
                            cx.notify();
                        }),
                    )),
            );
        }
        Some(dialog(
            DialogProps {
                id: "minecraft-link-instance".into(),
                title: tr!("Choose a Minecraft instance").into(),
                width: 520.,
                height: Some(420.),
            },
            rows.into_any_element(),
            None,
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.link_mod = None;
                        cx.notify();
                    });
                }
            },
        ))
    }
}

impl MinecraftPage {
    pub(super) fn render_blocked_files(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (instance_id, files) = self.blocked_files.clone()?;
        let mut rows = div().flex().flex_col().gap(px(8.));
        for blocked in files {
            let watch_instance = instance_id.clone();
            let watch_blocked = blocked.clone();
            let url = blocked.page_url.clone();
            let choose_instance = instance_id.clone();
            let choose_blocked = blocked.clone();
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .p(px(10.))
                    .rounded(px(theme::R_ITEM))
                    .bg(theme::input_fill())
                    .child(div().text_color(theme::text_bright()).child(blocked.path.clone()))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(action_button(
                                SharedString::from(format!("mc-blocked-open-{}-{}", blocked.project_id, blocked.file_id)),
                                ButtonKind::Glass,
                                tr!("Open page"),
                                true,
                                cx.listener(move |this, _, _, cx| {
                                    cx.open_url(&url);
                                    this.service.update(cx, |service, cx| {
                                        service.watch_blocked_file(watch_instance.clone(), watch_blocked.clone(), cx);
                                    });
                                }),
                            ))
                            .child(action_button(
                                SharedString::from(format!("mc-blocked-choose-{}-{}", blocked.project_id, blocked.file_id)),
                                ButtonKind::Primary,
                                tr!("Choose downloaded file"),
                                true,
                                cx.listener(move |_this, _, window, cx| {
                                    let choose_instance = choose_instance.clone();
                                    let choose_blocked = choose_blocked.clone();
                                    crate::ui::fields::choose_path(
                                        window,
                                        cx,
                                        false,
                                        tr!("Choose downloaded file"),
                                        move |page, path, _, cx| {
                                            page.service.update(cx, |service, cx| {
                                                service.import_blocked_file(
                                                    choose_instance.clone(),
                                                    choose_blocked.clone(),
                                                    std::path::PathBuf::from(path),
                                                    cx,
                                                );
                                            });
                                            if let Some((_, files)) = page.blocked_files.as_mut() {
                                                files.retain(|file| {
                                                    file.project_id != choose_blocked.project_id || file.file_id != choose_blocked.file_id
                                                });
                                            }
                                            cx.notify();
                                        },
                                    );
                                }),
                            )),
                    ),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(paragraph(tr!(
                "CurseForge does not allow Heronited to download these files directly. Open each page, download the file, and Heronited watches your Downloads folder for three minutes. You can also choose the file yourself."
            )))
            .child(rows);
        Some(dialog(
            DialogProps {
                id: "minecraft-blocked-files".into(),
                title: tr!("Manual CurseForge downloads").into(),
                width: 640.,
                height: Some(460.),
            },
            body.into_any_element(),
            None,
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.blocked_files = None;
                        cx.notify();
                    });
                }
            },
        ))
    }
}
