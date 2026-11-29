//! Worlds, servers, screenshots and crash-report tabs of instance settings.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;
use heronite_minecraft::servers::Server;

use super::MinecraftPage;
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button_sm, icon_action_button, ButtonKind};
use crate::ui::fields::{input_box, meta_text, panel, paragraph};
use crate::ui::icon;

fn row_card() -> Div {
    div().flex().flex_wrap().items_center().gap(px(12.)).p(px(10.)).rounded(px(10.)).bg(theme::recess_a(0.20))
}

fn empty(text: SharedString) -> AnyElement {
    panel().child(paragraph(text)).into_any_element()
}

impl MinecraftPage {
    fn render_world_rename_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.settings.as_ref() else { return div().into_any_element() };
        let instance_id = state.instance.id.clone();
        let folder = state.rename_world.clone().unwrap_or_default();
        panel()
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .child(div().flex_1().child(input_box(&state.world_name_input, false)))
                    .child(button_sm("mc-world-rename-save", ButtonKind::Primary, tr!("Save")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            let Some(state) = this.settings.as_mut() else { return };
                            let name = state.world_name_input.read(cx).value().trim().to_string();
                            if name.is_empty() {
                                return;
                            }
                            state.rename_world = None;
                            this.service.update(cx, |service, cx| service.rename_world(instance_id.clone(), folder.clone(), name, cx));
                        },
                    )))
                    .child(button_sm("mc-world-rename-cancel", ButtonKind::Ghost, tr!("Cancel")).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(state) = this.settings.as_mut() {
                                state.rename_world = None;
                            }
                            cx.notify();
                        },
                    ))),
            )
            .into_any_element()
    }

    fn render_world_backups_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.settings.as_ref() else { return div().into_any_element() };
        let instance_id = state.instance.id.clone();
        let folder = state.backup_world.clone().unwrap_or_default();
        let backups = self.service.read(cx).world_backups(&instance_id, &folder).to_vec();
        let mut list =
            div().flex().flex_col().gap(px(8.)).child(div().flex().items_center().child(div().flex_1().child(tr!("Backups"))).child(
                button_sm("mc-world-backups-close", ButtonKind::Ghost, tr!("Close")).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(state) = this.settings.as_mut() {
                        state.backup_world = None;
                    }
                    cx.notify();
                })),
            ));
        if backups.is_empty() {
            list = list.child(meta_text(tr!("No backups yet.")));
        }
        for backup in backups {
            let restore_instance = instance_id.clone();
            let restore_folder = folder.clone();
            let backup_id = backup.id.clone();
            let server = backup.server;
            list = list.child(
                row_card()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().text_color(theme::text_bright()).child(backup.label.clone()))
                            .child(meta_text(if backup.server {
                                tr!("Server backup · {size} MB", size = backup.bytes / 1_000_000).to_string()
                            } else {
                                tr!("Local backup · {size} MB", size = backup.bytes / 1_000_000).to_string()
                            })),
                    )
                    .child(action_button(
                        "mc-world-backup-restore",
                        ButtonKind::Glass,
                        tr!("Restore"),
                        true,
                        cx.listener(move |this, _, _, cx| {
                            this.service.update(cx, |service, cx| {
                                if server {
                                    service.restore_world_server(restore_instance.clone(), restore_folder.clone(), backup_id.clone(), cx);
                                } else {
                                    service.restore_world(restore_instance.clone(), restore_folder.clone(), backup_id.clone(), cx);
                                }
                            })
                        }),
                    )),
            );
        }
        panel().child(list).into_any_element()
    }

    fn render_datapacks_panel(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.settings.as_ref() else { return div().into_any_element() };
        let instance_id = state.instance.id.clone();
        let folder = state.datapack_world.clone().unwrap_or_default();
        let packs = self.service.read(cx).datapacks(&instance_id, &folder).to_vec();
        let add_instance = instance_id.clone();
        let add_folder = folder.clone();
        let mut list = div().flex().flex_col().gap(px(8.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().flex_1().child(tr!("Datapacks")))
                .child(button_sm("mc-datapack-add", ButtonKind::Glass, tr!("Add datapack")).on_click(cx.listener(
                    move |_this, _, _, cx| {
                        let rx = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: true,
                            multiple: false,
                            prompt: Some(tr!("Choose a datapack zip or folder").into()),
                        });
                        let instance_id = add_instance.clone();
                        let folder = add_folder.clone();
                        cx.spawn(async move |this, cx| {
                            let Ok(Ok(Some(mut paths))) = rx.await else { return };
                            if let Some(path) = paths.pop() {
                                this.update(cx, |this, cx| {
                                    this.service
                                        .update(cx, |service, cx| service.add_datapack(instance_id.clone(), folder.clone(), path, cx))
                                })
                                .ok();
                            }
                        })
                        .detach();
                    },
                )))
                .child(button_sm("mc-datapacks-close", ButtonKind::Ghost, tr!("Close")).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(state) = this.settings.as_mut() {
                        state.datapack_world = None;
                    }
                    cx.notify();
                }))),
        );
        if packs.is_empty() {
            list = list.child(meta_text(tr!("No datapacks.")));
        }
        for pack in packs {
            let instance_id = instance_id.clone();
            let folder = folder.clone();
            let name = pack.clone();
            list = list.child(row_card().child(div().flex_1().min_w_0().child(div().truncate().child(pack))).child(icon_action_button(
                "mc-datapack-remove",
                ButtonKind::Ghost,
                Icon::FaTrash,
                tr!("Remove"),
                cx.listener(move |this, _, _, cx| {
                    this.service.update(cx, |service, cx| service.remove_datapack(instance_id.clone(), folder.clone(), name.clone(), cx))
                }),
            )));
        }
        panel().child(list).into_any_element()
    }

    pub(super) fn render_worlds_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.settings.as_ref() else { return div().into_any_element() };
        let instance_id = state.instance.id.clone();
        let worlds = self.service.read(cx).worlds(&instance_id).to_vec();
        let rename_open = state.rename_world.is_some();
        let backups_open = state.backup_world.is_some();
        let datapacks_open = state.datapack_world.is_some();
        let confirm_delete_target = state.confirm_delete_world.clone();
        let import_id = instance_id.clone();
        let scan_id = instance_id.clone();
        let mut body = div().flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(button_sm("mc-world-import", ButtonKind::Glass, tr!("Import world")).on_click(cx.listener(
                    move |_this, _, _, cx| {
                        let rx = cx.prompt_for_paths(PathPromptOptions {
                            files: true,
                            directories: true,
                            multiple: false,
                            prompt: Some(tr!("Choose a world zip or folder").into()),
                        });
                        let id = import_id.clone();
                        cx.spawn(async move |this, cx| {
                            let Ok(Ok(Some(mut paths))) = rx.await else { return };
                            if let Some(path) = paths.pop() {
                                this.update(cx, |this, cx| {
                                    this.service.update(cx, |service, cx| service.import_world(id.clone(), path, cx))
                                })
                                .ok();
                            }
                        })
                        .detach();
                    },
                )))
                .child(button_sm("mc-world-backup-all", ButtonKind::Glass, tr!("Back up all")).on_click(cx.listener({
                    let instance_id = instance_id.clone();
                    move |this, _, _, cx| {
                        this.service.update(cx, |service, cx| service.backup_all_worlds(instance_id.clone(), cx));
                    }
                })))
                .child(button_sm("mc-world-refresh", ButtonKind::Ghost, tr!("Refresh")).on_click(cx.listener(move |this, _, _, cx| {
                    this.service.update(cx, |service, cx| service.scan_worlds(scan_id.clone(), cx));
                })))
                .child(div().flex_1())
                .child(meta_text(tr!("Worlds are backed up as zip files locally."))),
        );
        let drop_instance = instance_id.clone();
        body = body.drag_over::<ExternalPaths>(|s, _, _, _| s.bg(theme::accent_wash()).rounded(px(theme::R_ITEM))).on_drop(cx.listener(
            move |this, paths: &ExternalPaths, _, cx| {
                this.service.update(cx, |service, cx| {
                    for path in paths.paths() {
                        service.import_world(drop_instance.clone(), path.clone(), cx);
                    }
                });
            },
        ));
        if rename_open {
            body = body.child(self.render_world_rename_panel(cx));
        }
        if backups_open {
            body = body.child(self.render_world_backups_panel(cx));
        }
        if datapacks_open {
            body = body.child(self.render_datapacks_panel(cx));
        }
        if worlds.is_empty() {
            return body.child(empty(tr!("No worlds yet.").into())).into_any_element();
        }
        for world in worlds {
            let instance_id = instance_id.clone();
            let folder = world.folder.clone();
            let confirming_delete = confirm_delete_target.as_deref() == Some(folder.as_str());
            let title = if world.hardcore { tr!("{name} · Hardcore", name = world.name.clone()) } else { world.name.clone() };
            let mut row = row_card()
                .child(
                    div()
                        .size(px(46.))
                        .rounded(px(7.))
                        .overflow_hidden()
                        .bg(theme::recess_a(0.3))
                        .children(world.icon.clone().map(|path| img(path).size_full().object_fit(ObjectFit::Cover)))
                        .children(world.icon.is_none().then(|| {
                            div().flex().size_full().items_center().justify_center().child(icon(
                                Icon::TravelExplore,
                                px(22.),
                                theme::accent(),
                            ))
                        })),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(230.))
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().truncate().text_color(theme::text_bright()).child(title))
                        .child(meta_text(tr!(
                            "{mode} · {version} · {size} MB",
                            mode = world.game_mode(),
                            version = world.version_name.clone(),
                            size = world.size_bytes / 1_000_000
                        )))
                        .child(meta_text(if world.last_played > 0 {
                            let date = chrono::DateTime::from_timestamp_millis(world.last_played)
                                .map(|time| time.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
                                .unwrap_or_default();
                            tr!("Last played {date}", date = date).to_string()
                        } else {
                            tr!("Never played").to_string()
                        })),
                )
                .child(icon_action_button(
                    "mc-world-play",
                    ButtonKind::Primary,
                    Icon::PlayArrow,
                    tr!("Play"),
                    cx.listener({
                        let instance_id = instance_id.clone();
                        let folder = folder.clone();
                        move |this, _, _, cx| {
                            let Some(instance) = this.instance(&instance_id, cx) else { return };
                            let root = this.service.read(cx).root().clone();
                            if let Err(e) = heronite_minecraft::launch::request_quick_play(
                                &root,
                                &instance,
                                &heronite_minecraft::QuickPlay::Singleplayer(folder.clone()),
                            ) {
                                log::warn!("could not request world quick play: {e}");
                                return;
                            }
                            cx.emit(crate::pages::PageEvent::Play(Self::key_of(&instance)));
                        }
                    }),
                ))
                .child(action_button(
                    "mc-world-backup",
                    ButtonKind::Glass,
                    tr!("Back up"),
                    true,
                    cx.listener({
                        let instance_id = instance_id.clone();
                        let folder = folder.clone();
                        move |this, _, _, cx| {
                            this.service.update(cx, |service, cx| service.backup_world(instance_id.clone(), folder.clone(), cx))
                        }
                    }),
                ))
                .child(action_button(
                    "mc-world-backups",
                    ButtonKind::Glass,
                    tr!("Backups"),
                    true,
                    cx.listener({
                        let instance_id = instance_id.clone();
                        let folder = folder.clone();
                        move |this, _, _, cx| {
                            if let Some(state) = this.settings.as_mut() {
                                state.backup_world = Some(folder.clone());
                                state.datapack_world = None;
                                state.rename_world = None;
                            }
                            this.service.update(cx, |service, cx| service.list_world_backups(instance_id.clone(), folder.clone(), cx));
                            cx.notify();
                        }
                    }),
                ))
                .child(action_button(
                    "mc-world-copy",
                    ButtonKind::Glass,
                    tr!("Copy"),
                    true,
                    cx.listener({
                        let instance_id = instance_id.clone();
                        let folder = folder.clone();
                        let name = format!("{} copy", world.name);
                        move |this, _, _, cx| {
                            this.service.update(cx, |service, cx| service.copy_world(instance_id.clone(), folder.clone(), name.clone(), cx))
                        }
                    }),
                ))
                .child(icon_action_button(
                    "mc-world-rename",
                    ButtonKind::Ghost,
                    Icon::Edit,
                    tr!("Rename"),
                    cx.listener({
                        let folder = folder.clone();
                        let name = world.name.clone();
                        move |this, _, window, cx| {
                            if let Some(state) = this.settings.as_mut() {
                                state.rename_world = Some(folder.clone());
                                state.backup_world = None;
                                state.datapack_world = None;
                                state.world_name_input.update(cx, |input, cx| input.set_value(name.clone(), window, cx));
                            }
                            cx.notify();
                        }
                    }),
                ))
                .child(icon_action_button(
                    "mc-world-datapacks",
                    ButtonKind::Ghost,
                    Icon::FolderOpen,
                    tr!("Datapacks"),
                    cx.listener({
                        let instance_id = instance_id.clone();
                        let folder = folder.clone();
                        move |this, _, _, cx| {
                            if let Some(state) = this.settings.as_mut() {
                                state.datapack_world = Some(folder.clone());
                                state.backup_world = None;
                                state.rename_world = None;
                            }
                            this.service.update(cx, |service, cx| service.scan_datapacks(instance_id.clone(), folder.clone(), cx));
                            cx.notify();
                        }
                    }),
                ))
                .child(icon_action_button(
                    "mc-world-open",
                    ButtonKind::Ghost,
                    Icon::FolderOpen,
                    tr!("Open folder"),
                    cx.listener({
                        let path = world.path.clone();
                        move |_, _, _, _| {
                            if let Err(e) = crate::pages::settings::open_folder(&path) {
                                log::warn!("could not open the world folder: {e}");
                            }
                        }
                    }),
                ))
                .child(action_button(
                    "mc-world-delete",
                    if confirming_delete { ButtonKind::Danger } else { ButtonKind::Ghost },
                    if confirming_delete { tr!("Confirm delete") } else { tr!("Delete") },
                    true,
                    cx.listener({
                        let instance_id = instance_id.clone();
                        let folder = folder.clone();
                        move |this, _, _, cx| {
                            let confirmed =
                                this.settings.as_ref().is_some_and(|state| state.confirm_delete_world.as_deref() == Some(folder.as_str()));
                            if confirmed {
                                if let Some(state) = this.settings.as_mut() {
                                    state.confirm_delete_world = None;
                                }
                                this.service.update(cx, |service, cx| service.delete_world(instance_id.clone(), folder.clone(), cx));
                            } else if let Some(state) = this.settings.as_mut() {
                                state.confirm_delete_world = Some(folder.clone());
                                cx.notify();
                            }
                        }
                    }),
                ));
            row = row.child(action_button(
                "mc-world-export",
                ButtonKind::Glass,
                tr!("Export"),
                true,
                cx.listener({
                    let instance_id = instance_id.clone();
                    let folder = world.folder.clone();
                    let file_name = format!("{}.zip", world.folder);
                    move |_this, _, _, cx| {
                        let dir = dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| std::path::PathBuf::from("."));
                        let rx = cx.prompt_for_new_path(&dir, Some(&file_name));
                        let instance_id = instance_id.clone();
                        let folder = folder.clone();
                        cx.spawn(async move |this, cx| {
                            let Ok(Ok(Some(mut path))) = rx.await else { return };
                            if path.extension().is_none() {
                                path.set_extension("zip");
                            }
                            this.update(cx, |this, cx| {
                                this.service.update(cx, |service, cx| service.export_world(instance_id.clone(), folder.clone(), path, cx))
                            })
                            .ok();
                        })
                        .detach();
                    }
                }),
            ));
            body = body.child(row);
        }
        body.into_any_element()
    }

    pub(super) fn render_servers_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.settings.as_ref() else { return div().into_any_element() };
        let instance_id = state.instance.id.clone();
        let servers = self.service.read(cx).servers(&instance_id).to_vec();
        let statuses = self.service.read(cx).server_statuses(&instance_id).clone();
        let scan_id = instance_id.clone();
        let add_label = if state.editing_server.is_some() { tr!("Save server") } else { tr!("Add") };
        let mut body = div().flex().flex_col().gap(px(10.)).child(
            div()
                .flex()
                .gap(px(8.))
                .items_end()
                .child(div().w(px(190.)).child(input_box(&state.server_name, false)))
                .child(div().flex_1().child(input_box(&state.server_address, false)))
                .child(button_sm("mc-server-add", ButtonKind::Glass, add_label).on_click(cx.listener(move |this, _, window, cx| {
                    let Some(state) = this.settings.as_mut() else { return };
                    let id = state.instance.id.clone();
                    let name = state.server_name.read(cx).value().trim().to_string();
                    let ip = state.server_address.read(cx).value().trim().to_string();
                    let editing = state.editing_server.take();
                    if name.is_empty() || ip.is_empty() {
                        return;
                    }
                    state.server_name.update(cx, |input, cx| input.set_value("", window, cx));
                    state.server_address.update(cx, |input, cx| input.set_value("", window, cx));
                    let mut list = this.service.read(cx).servers(&id).to_vec();
                    if let Some(index) = editing.filter(|index| *index < list.len()) {
                        list[index].name = name;
                        list[index].ip = ip;
                    } else {
                        list.push(Server { name, ip, ..Default::default() });
                    }
                    this.service.update(cx, |service, cx| service.save_servers(id, list, cx));
                })))
                .child(button_sm("mc-server-refresh", ButtonKind::Ghost, tr!("Refresh")).on_click(cx.listener(move |this, _, _, cx| {
                    this.service.update(cx, |service, cx| {
                        service.scan_servers(scan_id.clone(), cx);
                        service.ping_servers(scan_id.clone(), cx);
                    });
                }))),
        );
        if servers.is_empty() {
            return body.child(empty(tr!("No servers yet.").into())).into_any_element();
        }
        for (index, server) in servers.into_iter().enumerate() {
            let status = statuses.get(&server.ip);
            let text = status
                .map(|s| {
                    if s.online {
                        tr!(
                            "{players} online · {version} · {ping} ms",
                            players = s.players_online,
                            version = s.version_name.clone(),
                            ping = s.latency_ms
                        )
                        .to_string()
                    } else if !s.error.is_empty() {
                        tr!("Offline").to_string()
                    } else {
                        tr!("Not checked yet").to_string()
                    }
                })
                .unwrap_or_else(|| tr!("Not checked yet").to_string());
            let motd = status.map(|s| s.description.clone()).unwrap_or_default();
            let instance_id = state.instance.id.clone();
            let server_icon = self.service.read(cx).server_icon(&instance_id, &server.ip).cloned();
            let missing_server_icon = server_icon.is_none();
            let status_color = if status.is_some_and(|s| s.online) { theme::success() } else { theme::text_muted() };
            let row = row_card()
                .child(
                    div()
                        .size(px(38.))
                        .rounded(px(7.))
                        .overflow_hidden()
                        .bg(theme::recess_a(0.3))
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(server_icon.map(|path| img(path).size_full().object_fit(ObjectFit::Cover)))
                        .children(missing_server_icon.then(|| icon(Icon::CloudSync, px(20.), status_color))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .child(div().truncate().text_color(theme::text_bright()).child(format!("{} · {}", server.name, server.ip)))
                        .child(meta_text(text))
                        .children((!motd.is_empty()).then(|| meta_text(motd))),
                )
                .child(icon_action_button(
                    "mc-server-join",
                    ButtonKind::Primary,
                    Icon::PlayArrow,
                    tr!("Join"),
                    cx.listener({
                        let instance_id = instance_id.clone();
                        let ip = server.ip.clone();
                        move |this, _, _, cx| {
                            let Some(instance) = this.instance(&instance_id, cx) else { return };
                            let root = this.service.read(cx).root().clone();
                            let (address, port) = heronite_minecraft::servers::split_address(&ip);
                            if let Err(e) = heronite_minecraft::launch::request_quick_play(
                                &root,
                                &instance,
                                &heronite_minecraft::QuickPlay::Server { address, port },
                            ) {
                                log::warn!("could not request server quick play: {e}");
                                return;
                            }
                            cx.emit(crate::pages::PageEvent::Play(Self::key_of(&instance)));
                        }
                    }),
                ))
                .child(icon_action_button(
                    "mc-server-up",
                    ButtonKind::Ghost,
                    Icon::ArrowUpward,
                    tr!("Move up"),
                    cx.listener({
                        let instance_id = instance_id.clone();
                        move |this, _, _, cx| {
                            let mut list = this.service.read(cx).servers(&instance_id).to_vec();
                            heronite_minecraft::servers::reorder(&mut list, index, index.saturating_sub(1));
                            this.service.update(cx, |service, cx| service.save_servers(instance_id.clone(), list, cx));
                        }
                    }),
                ))
                .child(icon_action_button(
                    "mc-server-down",
                    ButtonKind::Ghost,
                    Icon::ArrowDownward,
                    tr!("Move down"),
                    cx.listener({
                        let instance_id = instance_id.clone();
                        move |this, _, _, cx| {
                            let mut list = this.service.read(cx).servers(&instance_id).to_vec();
                            if index + 1 < list.len() {
                                heronite_minecraft::servers::reorder(&mut list, index, index + 1);
                                this.service.update(cx, |service, cx| service.save_servers(instance_id.clone(), list, cx));
                            }
                        }
                    }),
                ))
                .child(icon_action_button(
                    "mc-server-edit",
                    ButtonKind::Ghost,
                    Icon::Edit,
                    tr!("Edit"),
                    cx.listener({
                        let instance_id = instance_id.clone();
                        move |this, _, window, cx| {
                            let Some(server) = this.service.read(cx).servers(&instance_id).get(index).cloned() else { return };
                            if let Some(state) = this.settings.as_mut() {
                                state.editing_server = Some(index);
                                state.server_name.update(cx, |input, cx| input.set_value(server.name.clone(), window, cx));
                                state.server_address.update(cx, |input, cx| input.set_value(server.ip.clone(), window, cx));
                            }
                            cx.notify();
                        }
                    }),
                ))
                .child(icon_action_button(
                    "mc-server-remove",
                    ButtonKind::Ghost,
                    Icon::FaTrash,
                    tr!("Remove"),
                    cx.listener({
                        move |this, _, _, cx| {
                            let mut list = this.service.read(cx).servers(&instance_id).to_vec();
                            if index < list.len() {
                                list.remove(index);
                                this.service.update(cx, |service, cx| service.save_servers(instance_id.clone(), list, cx));
                            }
                        }
                    }),
                ));
            body = body.child(row);
        }
        body.into_any_element()
    }

    pub(super) fn render_screenshots_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.settings.as_ref() else { return div().into_any_element() };
        let media = self.service.read(cx).media(&state.instance.id).cloned().unwrap_or_default();
        if media.screenshots.is_empty() {
            return empty(tr!("No screenshots yet.").into());
        }
        let mut grid = div().flex().flex_wrap().gap(px(10.));
        for shot in media.screenshots {
            grid = grid.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .w(px(180.))
                            .h(px(100.))
                            .rounded(px(8.))
                            .overflow_hidden()
                            .bg(theme::recess_a(0.3))
                            .child(img(shot.path.clone()).size_full().object_fit(ObjectFit::Cover)),
                    )
                    .child(meta_text(shot.file_name.clone()))
                    .child(
                        div()
                            .flex()
                            .gap(px(5.))
                            .child(icon_action_button("mc-shot-open", ButtonKind::Ghost, Icon::FolderOpen, tr!("Open"), {
                                let path = shot.path.clone();
                                move |_, _, _| crate::ui::open_external(&path.display().to_string())
                            }))
                            .child(icon_action_button("mc-shot-copy", ButtonKind::Ghost, Icon::ContentCopy, tr!("Copy path"), {
                                let path = shot.path.display().to_string();
                                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone()))
                            }))
                            .child(icon_action_button(
                                "mc-shot-delete",
                                ButtonKind::Ghost,
                                Icon::FaTrash,
                                tr!("Delete"),
                                cx.listener({
                                    let instance_id = media.instance_id.clone();
                                    let path = shot.path.clone();
                                    move |this, _, _, cx| {
                                        this.service
                                            .update(cx, |service, cx| service.delete_screenshot(instance_id.clone(), path.clone(), cx))
                                    }
                                }),
                            )),
                    ),
            );
        }
        grid.into_any_element()
    }

    pub(super) fn render_crashes_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = self.settings.as_ref() else { return div().into_any_element() };
        let media = self.service.read(cx).media(&state.instance.id).cloned().unwrap_or_default();
        let open_crash = state.open_crash.clone();
        if media.crashes.is_empty() {
            return empty(tr!("No crash reports.").into());
        }
        let mut body = div().flex().flex_col().gap(px(10.));
        for crash in media.crashes {
            let mut row = row_card().child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().truncate().text_color(theme::text_bright()).child(crash.file_name.clone()))
                    .child(meta_text(if crash.description.is_empty() {
                        crash.first_lines.lines().next().unwrap_or("Crash report").to_string()
                    } else {
                        crash.description.clone()
                    })),
            );
            if !crash.mod_hints.is_empty() {
                row = row.child(meta_text(tr!("Mod hint: {mods}", mods = crash.mod_hints.join(", "))));
            }
            let crash_key = crash.file_name.clone();
            row = row.child(action_button(
                "mc-crash-view",
                ButtonKind::Glass,
                if open_crash.as_deref() == Some(crash_key.as_str()) { tr!("Hide") } else { tr!("View") },
                true,
                cx.listener(move |this, _, _, cx| {
                    if let Some(state) = this.settings.as_mut() {
                        state.open_crash =
                            if state.open_crash.as_deref() == Some(crash_key.as_str()) { None } else { Some(crash_key.clone()) };
                    }
                    cx.notify();
                }),
            ));
            body = body.child(row);
            if open_crash.as_deref() == Some(crash.file_name.as_str()) {
                body = body.child(
                    panel().child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .child(meta_text(crash.path.display().to_string()))
                            .child(div().text_size(px(12.)).child(crash.first_lines.clone())),
                    ),
                );
            }
        }
        body.into_any_element()
    }
}
