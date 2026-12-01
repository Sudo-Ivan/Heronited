//! Desktop and console rendering of the Minecraft page.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::{tr, trn};
use heronite_images::ImageRef;
use heronite_minecraft::collection::app_name;
use heronite_minecraft::{Instance, PrepareStage};

use super::logic::{filter_instances, group_instances, version_line, InstanceSort};
use super::{DefaultsState, MinecraftPage, PromptKind};
use crate::icons::Icon;
use crate::pages::side_nav::{self, Dot};
use crate::pages::Page;
use crate::services::minecraft::{JobStatus, MinecraftJob};
use crate::services::widgets::{busy_bar, progress_bar};
use crate::theme;
use crate::ui::controls::{action_button, button, button_sm, icon_action_button, icon_button_sm, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::dropdown::{menu_item, menu_panel, menu_separator};
use crate::ui::fields::{input_box, meta_text, panel, paragraph, search_box, select_field};
use crate::ui::icon;

fn stage_text(stage: Option<PrepareStage>) -> SharedString {
    match stage {
        Some(PrepareStage::Version) => tr!("Version").into(),
        Some(PrepareStage::Loader) => tr!("Loader").into(),
        Some(PrepareStage::Files) => tr!("Files").into(),
        Some(PrepareStage::Java) => tr!("Java").into(),
        None => tr!("Preparing").into(),
    }
}

fn playtime(instance: &Instance) -> String {
    heronite_data::collection::format_playtime_minutes(instance.total_played_seconds / 60)
}

fn last_played(instance: &Instance) -> String {
    let Some(at) = instance.last_played_at else { return tr!("Never played").to_string() };
    let time = chrono::DateTime::from_timestamp(at as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string());
    tr!("Last played {date}", date = time.unwrap_or_default()).to_string()
}

impl MinecraftPage {
    fn render_toolbar(&mut self, cx: &mut Context<Self>) -> Div {
        let sort_label = match self.sort {
            InstanceSort::Name => tr!("Name"),
            InstanceSort::LastPlayed => tr!("Last played"),
            InstanceSort::Playtime => tr!("Playtime"),
        };
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(10.))
            .child(div().w(px(280.)).child(search_box(&self.search)))
            .child(div().w(px(190.)).child(select_field(
                "mc-sort",
                None,
                sort_label,
                false,
                self.sort_open,
                vec![
                    (SharedString::from(tr!("Name")), self.sort == InstanceSort::Name),
                    (SharedString::from(tr!("Last played")), self.sort == InstanceSort::LastPlayed),
                    (SharedString::from(tr!("Playtime")), self.sort == InstanceSort::Playtime),
                ],
                cx,
                |page, _, cx| {
                    page.sort_open = !page.sort_open;
                    cx.notify();
                },
                |page, index, _, cx| {
                    page.sort = match index {
                        1 => InstanceSort::LastPlayed,
                        2 => InstanceSort::Playtime,
                        _ => InstanceSort::Name,
                    };
                    page.sort_open = false;
                    cx.notify();
                },
            )))
            .child(div().flex_1())
            .child(icon_button_sm(
                "mc-refresh",
                ButtonKind::Glass,
                Icon::Refresh,
                tr!("Refresh versions"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.service.update(cx, |service, cx| service.refresh_versions(cx));
                }),
            ))
            .child(button_sm("mc-accounts", ButtonKind::Glass, tr!("Accounts")).on_click(cx.listener(|this, _, _, cx| {
                this.accounts_open = true;
                cx.notify();
            })))
            .child(button_sm("mc-defaults", ButtonKind::Glass, tr!("Defaults")).on_click(cx.listener(|this, _, window, cx| {
                let prefs = this.service.read(cx).prefs().clone();
                this.defaults = Some(super::DefaultsState::new(&prefs, window, cx));
                cx.notify();
            })))
            .child(button_sm("mc-import-instances", ButtonKind::Glass, tr!("Import instances")).on_click(cx.listener(|this, _, _, cx| {
                this.import_external = true;
                this.import_excluded.clear();
                this.service.update(cx, |service, cx| service.discover_instances(cx));
                cx.notify();
            })))
            .child(
                button("mc-create", ButtonKind::Primary, tr!("Create instance"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_create(window, cx))),
            )
    }

    fn render_job(&self, job: &MinecraftJob, cx: &mut Context<Self>) -> Div {
        let working = job.status == JobStatus::Working;
        let frac = job.progress.fraction();
        let mut row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .py(px(7.))
            .child(icon(
                if working { Icon::Download } else { Icon::Warning },
                px(18.),
                if working { theme::text_muted() } else { theme::danger_text() },
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(div().text_size(px(13.5)).text_color(theme::text_bright()).child(job.title.clone()))
                            .child(meta_text(stage_text(job.stage))),
                    )
                    .child(if working {
                        if let Some(f) = frac {
                            progress_bar(Some(f * 100.), 5., theme::accent()).into_any_element()
                        } else {
                            busy_bar(SharedString::from(format!("mc-job-busy-{}", job.id)), 5.)
                        }
                    } else {
                        div().h(px(1.)).into_any_element()
                    }),
            );
        if working {
            let job_id = job.id;
            row = row.child(icon_action_button(
                SharedString::from(format!("mc-job-cancel-{}", job.id)),
                ButtonKind::Ghost,
                Icon::Close,
                tr!("Cancel"),
                cx.listener(move |this, _, _, cx| {
                    this.service.update(cx, |service, cx| service.cancel_job(job_id, cx));
                }),
            ));
        } else if let Some(error) = &job.error {
            row = row.child(
                div()
                    .max_w(px(300.))
                    .text_size(px(12.))
                    .text_color(theme::danger_text())
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(error.clone()),
            );
        }
        row
    }

    fn render_jobs(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let jobs: Vec<MinecraftJob> =
            self.service.read(cx).jobs.iter().filter(|j| matches!(j.status, JobStatus::Working | JobStatus::Failed)).cloned().collect();
        if jobs.is_empty() {
            return None;
        }
        let mut col = div().flex().flex_col().gap(px(2.)).child(crate::ui::fields::field_label(tr!("Downloads").to_string()));
        for job in &jobs {
            col = col.child(self.render_job(job, cx));
        }
        Some(panel().child(col).into_any_element())
    }

    fn instance_picture(&mut self, instance: &Instance, cx: &mut Context<Self>) -> AnyElement {
        if !instance.icon.trim().is_empty() {
            return div().text_size(px(20.)).child(instance.icon.clone()).into_any_element();
        }
        let root = self.service.read(cx).root().clone();
        let image = heronite_minecraft::cover::source(&root, instance).and_then(|source| {
            let reference =
                if source.starts_with("http") { ImageRef::Url(source.clone()) } else { ImageRef::File(std::path::PathBuf::from(&source)) };
            self.images.update(cx, |images, _| images.get(&format!("mc-cover:{}:{source}", instance.id), vec![reference], 48., 48.))
        });
        match image {
            Some(image) => img(image).size_full().object_fit(ObjectFit::Cover).into_any_element(),
            None => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::SportsEsports, px(25.), theme::accent()))
                .into_any_element(),
        }
    }

    fn render_card(&mut self, instance: &Instance, cx: &mut Context<Self>) -> AnyElement {
        let id = instance.id.clone();
        let id2 = instance.id.clone();
        let app = app_name(&instance.id);
        let (launched, preparing) = crate::services::session::launch_state(cx, &app);
        let preparing = preparing.filter(|_| launched);
        let running = launched && preparing.is_none();
        let state_text = if running {
            tr!("Running").to_string()
        } else if instance.last_played_at.is_none() {
            tr!("Never played").to_string()
        } else {
            format!("{} · {}", last_played(instance), playtime(instance))
        };
        let mut state = meta_text(state_text);
        if running {
            state = state.text_color(theme::accent());
        }
        let play_label = if preparing.is_some() {
            tr!("Cancel")
        } else if running {
            tr!("Stop")
        } else {
            tr!("Play")
        };
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(theme::R_CARD))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::card_border())
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_none()
                            .size(px(48.))
                            .rounded(px(14.))
                            .overflow_hidden()
                            .bg(theme::accent_tint())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(self.instance_picture(instance, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .font_family(theme::font_heading())
                                    .text_size(px(17.))
                                    .font_weight(theme::W_BOLD)
                                    .text_color(theme::text_bright())
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .whitespace_nowrap()
                                    .child(instance.name.clone()),
                            )
                            .child(meta_text(version_line(instance)))
                            .child(state),
                    )
                    .child(crate::pages::icon_action(SharedString::from(format!("mc-menu-{id}")), Icon::MoreHoriz, true).on_click(
                        cx.listener(move |this, _ev: &ClickEvent, window, cx| {
                            let position = window.mouse_position();
                            this.menu = Some((id.clone(), position));
                            cx.notify();
                        }),
                    )),
            );
        if self.service.read(cx).modpack_update(&instance.id).is_some() {
            card = card.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .rounded(px(theme::R_ITEM))
                    .bg(theme::accent_tint())
                    .text_color(theme::accent())
                    .text_size(px(12.))
                    .child(tr!("A modpack update is available")),
            );
        }
        if let Some(preparing) = preparing {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(meta_text(preparing))
                    .child(busy_bar(SharedString::from(format!("mc-prepare-busy-{}", instance.id)), 5.)),
            );
        }
        card = card.child(
            button(SharedString::from(format!("mc-play-{id2}")), if running { ButtonKind::Glass } else { ButtonKind::Primary }, play_label)
                .on_click(cx.listener(move |this, _, _, cx| this.play(&id2, cx))),
        );
        let key = instance.id.clone();
        div()
            .w(px(330.))
            .flex_grow(1.)
            .max_w(px(460.))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    this.menu = Some((key.clone(), ev.position));
                    cx.notify();
                }),
            )
            .child(card)
            .into_any_element()
    }

    fn render_groups(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let service = self.service.read(cx);
        let instances = filter_instances(service.instances(), &self.search.read(cx).value());
        if instances.is_empty() {
            let empty = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(16.))
                .py(px(64.))
                .child(icon(Icon::SportsEsports, px(56.), theme::text_muted()))
                .child(
                    div()
                        .font_family(theme::font_heading())
                        .text_size(px(22.))
                        .font_weight(theme::W_BOLD)
                        .text_color(theme::text_bright())
                        .child(if service.instances().is_empty() {
                            tr!("Create your first Minecraft instance")
                        } else {
                            tr!("No instances match the search")
                        }),
                )
                .child(paragraph(tr!(
                    "Pick a Minecraft version, choose a loader if you want mods, and Heronited downloads Java and the game files for you."
                )))
                .children(service.instances().is_empty().then(|| {
                    button("mc-empty-create", ButtonKind::Primary, tr!("Create your first instance"))
                        .on_click(cx.listener(|this, _, window, cx| this.open_create(window, cx)))
                        .into_any_element()
                }));
            return div().w_full().child(empty).into_any_element();
        }
        let groups = group_instances(instances, self.sort);
        let mut out = div().flex().flex_col().gap(px(18.));
        for (group, instances) in groups {
            let collapsed = self.collapsed.contains(&group);
            let group_click = group.clone();
            let title = if group.is_empty() { tr!("Ungrouped").to_string() } else { group.clone() };
            out = out.child(
                div()
                    .id(SharedString::from(format!("mc-group-{}", if group.is_empty() { "ungrouped" } else { &group })))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&group_click) {
                            this.collapsed.insert(group_click.clone());
                        }
                        cx.notify();
                    }))
                    .child(icon(if collapsed { Icon::ChevronRight } else { Icon::ExpandMore }, px(18.), theme::text_muted()))
                    .child(
                        div()
                            .font_family(theme::font_heading())
                            .text_size(px(17.))
                            .font_weight(theme::W_BOLD)
                            .text_color(theme::text_bright())
                            .child(title),
                    )
                    .child(meta_text(trn!(instances.len(), "{n} instance", "{n} instances"))),
            );
            if !collapsed {
                let mut cards = div().flex().flex_wrap().gap(px(14.));
                for instance in instances {
                    cards = cards.child(self.render_card(&instance, cx));
                }
                out = out.child(cards);
            }
        }
        out.into_any_element()
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, position) = self.menu.clone()?;
        let item = |part: &str, ic: Icon, label: SharedString, enabled: bool| {
            let idc = id.clone();
            let action = part.to_string();
            menu_item(SharedString::from(format!("mc-menu-item-{part}")), false)
                .child(icon(ic, px(17.), if enabled { theme::text_muted() } else { theme::text_dim() }))
                .child(div().flex_1().child(label))
                .when(!enabled, |d| d.opacity(0.45).cursor_not_allowed())
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |this, _, window, cx| {
                        let action = action.clone();
                        this.menu_action(&action, idc.clone(), window, cx);
                    }))
                })
        };
        let menu = menu_panel(210.)
            .child(item("play", Icon::PlayArrow, tr!("Play").into(), true))
            .child(item("settings", Icon::Settings, tr!("Settings").into(), true))
            .child(item("folder", Icon::FolderOpen, tr!("Open folder").into(), true))
            .child(menu_separator())
            .child(item("copy", Icon::ContentCopy, tr!("Copy").into(), true))
            .child(item("rename", Icon::Edit, tr!("Rename").into(), true))
            .child(item("group", Icon::Label, tr!("Change group").into(), true))
            .child(item("export", Icon::Download, tr!("Export as mrpack").into(), true))
            .child(item("update-pack", Icon::Update, tr!("Update modpack").into(), self.service.read(cx).modpack_update(&id).is_some()))
            .child(item("export-worlds", Icon::Download, tr!("Export with worlds").into(), true))
            .child(menu_separator())
            .child(item("delete", Icon::DeleteOutline, tr!("Delete").into(), true));
        Some(
            deferred(
                div()
                    .id("mc-menu-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            cx.notify();
                        }),
                    )
                    .child(
                        anchored()
                            .position(position)
                            .snap_to_window_with_margin(px(8.))
                            .child(div().occlude().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(menu)),
                    ),
            )
            .with_priority(20)
            .into_any_element(),
        )
    }

    fn render_accounts(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let service = self.service.read(cx);
        let root = service.root().clone();
        let selected = service.selected_account().map(|a| a.id.clone());
        let mut list = div().flex().flex_col().gap(px(6.));
        if service.accounts().is_empty() {
            list = list.child(meta_text(tr!("No Minecraft accounts yet.")));
        }
        for account in service.accounts() {
            let account_id = account.id.clone();
            let refresh_id = account.id.clone();
            let remove_id = account.id.clone();
            let is_selected = selected.as_deref() == Some(account.id.as_str());
            let kind = match account.kind {
                heronite_minecraft::AccountKind::Microsoft => tr!("Microsoft").to_string(),
                heronite_minecraft::AccountKind::Yggdrasil => tr!("Custom server").to_string(),
                heronite_minecraft::AccountKind::Offline => tr!("Offline").to_string(),
            };
            let state = if account.needs_sign_in {
                tr!("Needs sign-in again").to_string()
            } else if account.kind == heronite_minecraft::AccountKind::Offline {
                kind.clone()
            } else {
                tr!("Signed in").to_string()
            };
            let face = heronite_minecraft::skins::face_file(&root, account);
            let avatar: AnyElement = if face.is_file() {
                img(face).size(px(28.)).rounded(px(5.)).object_fit(ObjectFit::Cover).into_any_element()
            } else {
                icon(Icon::AccountCircle, px(28.), theme::text_muted()).into_any_element()
            };
            let mut row = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .py(px(8.))
                .px(px(10.))
                .rounded(px(theme::R_ITEM))
                .bg(theme::ink_a(0.045))
                .child(avatar)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_color(theme::text_bright()).child(account.username.clone()))
                        .child(meta_text(format!("{kind} · {state}"))),
                );
            if account.kind != heronite_minecraft::AccountKind::Offline {
                row = row.child(icon_action_button(
                    SharedString::from(format!("mc-account-refresh-{refresh_id}")),
                    ButtonKind::Ghost,
                    Icon::Refresh,
                    tr!("Sign in again"),
                    cx.listener(move |this, _, _, cx| {
                        this.service.update(cx, |service, cx| service.refresh_account(refresh_id.clone(), cx));
                    }),
                ));
            }
            row = row
                .child({
                    let button = button_sm(
                        SharedString::from(format!("mc-account-select-{account_id}")),
                        if is_selected { ButtonKind::Primary } else { ButtonKind::Glass },
                        if is_selected { tr!("Selected") } else { tr!("Select") },
                    );
                    if is_selected {
                        button
                    } else {
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.service.update(cx, |service, cx| service.select_account(account_id.clone(), cx));
                        }))
                    }
                })
                .child(icon_action_button(
                    SharedString::from(format!("mc-account-remove-{remove_id}")),
                    ButtonKind::Ghost,
                    Icon::DeleteOutline,
                    tr!("Remove account"),
                    cx.listener(move |this, _, _, cx| {
                        this.service.update(cx, |service, cx| service.sign_out(remove_id.clone(), cx));
                    }),
                ));
            list = list.child(row);
        }

        let mut body = div().flex().flex_col().gap(px(14.)).child(list);

        if let Some(code) = &self.microsoft_code {
            let minutes = code.expires_in / 60;
            let uri = code.verification_uri_complete.clone().unwrap_or_else(|| code.verification_uri.clone());
            let copy = code.user_code.clone();
            body = body.child(
                panel().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(crate::ui::fields::field_label(tr!("Microsoft sign-in").to_string()))
                        .child(
                            div()
                                .text_size(px(28.))
                                .font_weight(FontWeight::BOLD)
                                .text_color(theme::text_bright())
                                .child(code.user_code.clone()),
                        )
                        .child(meta_text(tr!(
                            "Enter this code on Microsoft's sign-in page. The code expires in about {minutes} minutes.",
                            minutes = minutes
                        )))
                        .child(busy_bar("mc-msa-waiting", 5.))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(action_button("mc-msa-copy", ButtonKind::Glass, tr!("Copy code"), true, move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                                }))
                                .child(action_button(
                                    "mc-msa-open",
                                    ButtonKind::Primary,
                                    tr!("Open sign-in page"),
                                    true,
                                    move |_, _, cx| cx.open_url(&uri),
                                ))
                                .child(action_button(
                                    "mc-msa-cancel",
                                    ButtonKind::Glass,
                                    tr!("Cancel"),
                                    true,
                                    cx.listener(|this, _, _, cx| this.cancel_microsoft(cx)),
                                )),
                        ),
                ),
            );
        } else {
            body = body.child(action_button(
                "mc-msa-start",
                ButtonKind::Primary,
                tr!("Add Microsoft account"),
                true,
                cx.listener(|this, _, _, cx| this.start_microsoft(cx)),
            ));
        }

        body = body
            .child(crate::ui::fields::field_label(tr!("Add Ely.by or custom server").to_string()))
            .child(div().flex().gap(px(8.)).child(div().flex_1().child(input_box(&self.ygg_server, false))).child(
                button_sm("mc-ely-preset", ButtonKind::Glass, tr!("Ely.by")).on_click(cx.listener(|this, _, window, cx| {
                    this.ygg_server.update(cx, |input, cx| input.set_value("ely.by", window, cx));
                })),
            ))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().child(input_box(&self.ygg_username, false)))
                    .child(div().flex_1().child(input_box(&self.ygg_password, true))),
            )
            .child(div().flex().gap(px(8.)).child(div().flex_1().child(input_box(&self.ygg_totp, false))).child(action_button(
                "mc-ygg-add",
                ButtonKind::Primary,
                tr!("Add server account"),
                true,
                cx.listener(|this, _, _, cx| this.add_yggdrasil(cx)),
            )));
        if let Some(error) = &self.ygg_error {
            body = body.child(div().text_color(theme::danger_text()).child(error.clone()));
        }

        body = body
            .child(crate::ui::fields::field_label(tr!("Add offline account").to_string()))
            .child(div().flex().gap(px(10.)).child(div().flex_1().child(input_box(&self.account_input, false))).child(action_button(
                "mc-account-add",
                ButtonKind::Primary,
                tr!("Add"),
                true,
                cx.listener(|this, _, window, cx| this.add_account(window, cx)),
            )))
            .child(meta_text(tr!(
                "Offline accounts are for playing without Microsoft online services. Use 1 to 16 letters, numbers or underscores."
            )));
        if let Some(error) = &self.account_error {
            body = body.child(div().text_color(theme::danger_text()).child(error.clone()));
        }
        dialog(
            DialogProps { id: "minecraft-accounts".into(), title: tr!("Minecraft accounts").into(), width: 650., height: None },
            body.into_any_element(),
            None,
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.accounts_open = false;
                        cx.notify();
                    });
                }
            },
        )
    }

    fn render_import_external(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let found = self.service.read(cx).discovered_instances().to_vec();
        let mut body = div().flex().flex_col().gap(px(10.)).child(paragraph(tr!(
            "Heronited looks for Prism Launcher, FreesmLauncher, MultiMC and PolyMC instances. Import copies the game files into Heronited."
        )));
        if found.is_empty() {
            body = body.child(meta_text(tr!("No launcher instances were found.")));
        }
        for item in &found {
            let key = item.path.display().to_string();
            let included = !self.import_excluded.contains(&key);
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(theme::recess_a(0.18))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .child(div().truncate().child(item.name.clone()))
                            .child(meta_text(format!("{} · {} · {}", item.launcher, item.mc_version, item.path.display()))),
                    )
                    .child(
                        button_sm(
                            "mc-import-toggle",
                            if included { ButtonKind::Primary } else { ButtonKind::Glass },
                            if included { tr!("Selected") } else { tr!("Not selected") },
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.import_excluded.remove(&key) {
                                this.import_excluded.insert(key.clone());
                            }
                            cx.notify();
                        })),
                    ),
            );
        }
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(10.))
            .child(action_button(
                "mc-import-cancel",
                ButtonKind::Glass,
                tr!("Cancel"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.import_external = false;
                    cx.notify();
                }),
            ))
            .child(action_button(
                "mc-import-run",
                ButtonKind::Primary,
                tr!("Import copies"),
                !found.is_empty(),
                cx.listener(|this, _, _, cx| {
                    let excluded = this.import_excluded.clone();
                    let items: Vec<_> = this
                        .service
                        .read(cx)
                        .discovered_instances()
                        .iter()
                        .filter(|item| !excluded.contains(&item.path.display().to_string()))
                        .cloned()
                        .collect();
                    this.import_external = false;
                    this.service
                        .update(cx, |service, cx| service.import_discovered(items, heronite_minecraft::discover::ImportMode::Copy, cx));
                }),
            ));
        dialog(
            DialogProps {
                id: "minecraft-import-external".into(),
                title: tr!("Import Minecraft instances").into(),
                width: 680.,
                height: Some(520.),
            },
            body.into_any_element(),
            Some(footer.into_any_element()),
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.import_external = false;
                        cx.notify();
                    });
                }
            },
        )
    }

    fn render_prompt(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let prompt = self.prompt.as_ref()?;
        let title = match prompt.kind {
            PromptKind::Rename => tr!("Rename instance"),
            PromptKind::Copy => tr!("Copy instance"),
            PromptKind::Group => tr!("Change group"),
        };
        let body = div().flex().flex_col().gap(px(12.)).child(input_box(&prompt.input, false));
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(10.))
            .child(action_button(
                "mc-prompt-cancel",
                ButtonKind::Glass,
                tr!("Cancel"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.prompt = None;
                    cx.notify();
                }),
            ))
            .child(action_button(
                "mc-prompt-save",
                ButtonKind::Primary,
                tr!("Save"),
                true,
                cx.listener(|this, _, _, cx| this.run_prompt(cx)),
            ));
        Some(dialog(
            DialogProps { id: "minecraft-prompt".into(), title: title.into(), width: 440., height: None },
            body.into_any_element(),
            Some(footer.into_any_element()),
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.prompt = None;
                        cx.notify();
                    });
                }
            },
        ))
    }

    fn render_delete(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let instance = self.delete.clone()?;
        let id = instance.id.clone();
        let body = div().flex().flex_col().gap(px(12.)).child(paragraph(tr!(
            "Delete {name}? Its worlds, screenshots, settings and downloaded instance files are removed.",
            name = instance.name
        )));
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(10.))
            .child(action_button(
                "mc-delete-cancel",
                ButtonKind::Glass,
                tr!("Cancel"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.delete = None;
                    cx.notify();
                }),
            ))
            .child(action_button(
                "mc-delete-confirm",
                ButtonKind::Danger,
                tr!("Delete"),
                true,
                cx.listener(move |this, _, _, cx| {
                    this.delete = None;
                    this.service.update(cx, |service, cx| service.delete_instance(id.clone(), cx));
                }),
            ));
        Some(dialog(
            DialogProps { id: "minecraft-delete".into(), title: tr!("Delete Minecraft instance").into(), width: 500., height: None },
            body.into_any_element(),
            Some(footer.into_any_element()),
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.delete = None;
                        cx.notify();
                    });
                }
            },
        ))
    }

    fn render_console(&mut self, cx: &mut Context<Self>) -> AnyElement {
        use crate::console::kit::{self, u};
        let rows = self.console_rows(cx);
        let list = self.console_list.render_cards("minecraft-console-list", &rows, true);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(u(76.))
                    .px(u(46.))
                    .gap(u(36.))
                    .child(kit::wordmark("MINECRAFT"))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(div().flex().flex_col().flex_1().min_h_0().px(u(46.)).pb(u(16.)).child(list))
            .into_any_element()
    }

    fn render_nav(&mut self, cx: &mut Context<Self>) -> Div {
        let count = self.service.read(cx).instances().len();
        let instances_line = if count == 0 { tr!("No instances yet").to_string() } else { trn!(count, "{n} instance", "{n} instances") };
        let heading = side_nav::heading(crate::pages::Page::Minecraft.icon(), crate::pages::Page::Minecraft.title(), None);
        let instances = side_nav::item(
            "minecraft-nav-instances",
            crate::pages::Page::Minecraft.icon(),
            tr!("Instances"),
            instances_line,
            Dot::On,
            true,
        )
        .into_any_element();
        let accounts = side_nav::item(
            "minecraft-nav-accounts",
            Icon::AccountCircle,
            tr!("Accounts"),
            tr!("Microsoft, offline and custom auth"),
            Dot::Off,
            false,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.accounts_open = true;
            cx.notify();
        }))
        .into_any_element();
        let defaults = side_nav::item(
            "minecraft-nav-defaults",
            Icon::Settings,
            tr!("Minecraft defaults"),
            tr!("Java, memory and arguments"),
            Dot::Off,
            false,
        )
        .on_click(cx.listener(|this, _, window, cx| {
            let prefs = this.service.read(cx).prefs().clone();
            this.defaults = Some(DefaultsState::new(&prefs, window, cx));
            cx.notify();
        }))
        .into_any_element();
        let create = side_nav::add_item("minecraft-nav-create", tr!("Create instance"), tr!("Vanilla, loader or modpack"))
            .on_click(cx.listener(|this, _, window, cx| this.open_create(window, cx)))
            .into_any_element();
        side_nav::nav("minecraft-nav", heading, [instances, accounts, defaults, create], None, cx)
    }

    pub(super) fn render_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.images.update(cx, |images, _| images.frame(window));
        if crate::console::active() {
            return self.render_console(cx);
        }
        let toolbar = self.render_toolbar(cx);
        let mut column = div().flex().flex_col().gap(px(18.)).child(toolbar);
        if let Some((message, error)) = &self.notice {
            column = column.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(12.))
                    .py(px(8.))
                    .rounded(px(theme::R_ITEM))
                    .bg(if *error { theme::danger_fill() } else { theme::accent_tint() })
                    .text_color(if *error { theme::danger_text() } else { theme::text_primary() })
                    .child(div().flex_1().child(message.clone()))
                    .child(icon_action_button(
                        "mc-notice-close",
                        ButtonKind::Ghost,
                        Icon::Close,
                        tr!("Dismiss"),
                        cx.listener(|this, _, _, cx| {
                            this.notice = None;
                            cx.notify();
                        }),
                    )),
            );
        }
        if let Some(jobs) = self.render_jobs(cx) {
            column = column.child(jobs);
        }
        column = column.child(self.render_groups(cx));
        let body = div().flex().flex_col().gap(px(18.)).child(column);
        let nav = self.render_nav(cx);
        let header = side_nav::header(
            Page::Minecraft.title(),
            [],
            tr!("Minecraft Java Edition instances, accounts, Java runtimes and downloads."),
            None,
        );
        let mut root = div().size_full().relative().child(side_nav::sheet("minecraft-page", nav, header, cx, body));
        if let Some(menu) = self.render_menu(cx) {
            root = root.child(menu);
        }
        if let Some(slug) = self.pending_modpack_link.clone() {
            if self.create.is_none() {
                self.open_create(window, cx);
            }
            if let Some(create) = self.create.as_mut() {
                create.mode = super::create::CreateMode::Modpack;
            }
            self.pending_modpack_link = None;
            let input = format!("https://modrinth.com/modpack/{slug}");
            self.service.update(cx, |service, cx| service.plan_modpack(input, cx));
        }
        if self.create.is_some() {
            root = root.child(self.render_create(window, cx));
        }
        if let Some(link_dialog) = self.render_link_mod(cx) {
            root = root.child(link_dialog);
        }
        if let Some(blocked_dialog) = self.render_blocked_files(cx) {
            root = root.child(blocked_dialog);
        }
        if self.settings.is_some() {
            root = root.child(self.render_settings(window, cx));
        }
        if let Some(browse) = self.render_browse(cx) {
            root = root.child(browse);
        }
        if self.accounts_open {
            root = root.child(self.render_accounts(cx));
        }
        if self.import_external {
            root = root.child(self.render_import_external(cx));
        }
        if self.defaults.is_some() {
            root = root.child(self.render_defaults(window, cx));
        }
        if let Some(prompt) = self.render_prompt(cx) {
            root = root.child(prompt);
        }
        if let Some(delete) = self.render_delete(cx) {
            root = root.child(delete);
        }
        root.into_any_element()
    }
}
