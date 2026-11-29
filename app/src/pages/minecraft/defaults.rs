//! Minecraft defaults drawer: the preferences new instances and launches use.

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::minecraft::MinecraftPrefs;
use heronite_i18n::tr;

use super::logic::parse_u32;
use super::MinecraftPage;
use crate::ui::controls::{action_button, toggle_row, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::{input_box, new_input, paragraph};

pub struct DefaultsState {
    pub java: Entity<InputState>,
    pub min_memory: Entity<InputState>,
    pub max_memory: Entity<InputState>,
    pub keep_open: bool,
    pub ask_java: bool,
    pub ask_download: bool,
    pub backup_before: bool,
    pub backup_after: bool,
    pub backup_server: bool,
    pub backup_keep: Entity<InputState>,
    pub error: Option<String>,
}

impl DefaultsState {
    pub fn new(prefs: &MinecraftPrefs, window: &mut Window, cx: &mut Context<MinecraftPage>) -> Self {
        Self {
            java: new_input(window, cx, prefs.default_java_override.as_deref().unwrap_or(""), tr!("Java binary or folder")),
            min_memory: new_input(window, cx, &prefs.default_min_memory_mb.to_string(), "512"),
            max_memory: new_input(window, cx, &prefs.default_max_memory_mb.to_string(), "4096"),
            keep_open: prefs.keep_launcher_open,
            ask_java: prefs.ask_before_installing_java,
            ask_download: prefs.ask_before_downloading_instance,
            backup_before: prefs.backup_worlds_before_launch,
            backup_after: prefs.backup_worlds_after_exit,
            backup_server: prefs.backup_worlds_server,
            backup_keep: new_input(window, cx, &prefs.backup_keep.to_string(), "5"),
            error: None,
        }
    }
}

impl MinecraftPage {
    pub(super) fn save_defaults(&mut self, cx: &mut Context<Self>) {
        let Some(state) = self.defaults.take() else { return };
        let min = parse_u32(&state.min_memory.read(cx).value()).unwrap_or(512);
        let max = parse_u32(&state.max_memory.read(cx).value()).unwrap_or(4096);
        if min < 256 || max < min {
            self.defaults = Some(state);
            if let Some(s) = self.defaults.as_mut() {
                s.error = Some(tr!("Use a minimum of at least 256 MiB and a maximum not below it.").to_string());
            }
            cx.notify();
            return;
        }
        let java = state.java.read(cx).value().trim().to_string();
        let (keep_open, ask_java, ask_download) = (state.keep_open, state.ask_java, state.ask_download);
        let (backup_before, backup_after, backup_server) = (state.backup_before, state.backup_after, state.backup_server);
        let backup_keep = parse_u32(&state.backup_keep.read(cx).value()).unwrap_or(5).max(1) as usize;
        let paths = self.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    MinecraftPrefs::update(&paths, |prefs| {
                        prefs.default_java_override = (!java.is_empty()).then_some(java);
                        prefs.default_min_memory_mb = min;
                        prefs.default_max_memory_mb = max;
                        prefs.keep_launcher_open = keep_open;
                        prefs.ask_before_installing_java = ask_java;
                        prefs.ask_before_downloading_instance = ask_download;
                        prefs.backup_worlds_before_launch = backup_before;
                        prefs.backup_worlds_after_exit = backup_after;
                        prefs.backup_worlds_server = backup_server;
                        prefs.backup_keep = backup_keep;
                    })
                    .map_err(|e| e.to_string())
                })
                .await;
            this.update(cx, |page, cx| {
                if let Err(error) = result {
                    page.notice = Some((tr!("Could not save the Minecraft defaults: {error}", error = error).to_string(), true));
                }
                page.service.update(cx, |service, cx| service.sync_collection(cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_defaults(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let state = self.defaults.as_ref().expect("defaults state");
        let field = |label: &str, input: &Entity<InputState>| {
            div().flex().flex_col().gap(px(6.)).child(crate::ui::fields::field_label(label.to_string())).child(input_box(input, false))
        };
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(paragraph(tr!("New instances start with these values.")))
            .child(field(tr!("Default Java binary or folder"), &state.java))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .child(div().flex_1().child(field(tr!("Default minimum memory (MiB)"), &state.min_memory)))
                    .child(div().flex_1().child(field(tr!("Default maximum memory (MiB)"), &state.max_memory))),
            )
            .child(
                toggle_row("mc-default-keep-open", tr!("Keep the launcher open while Minecraft runs").to_string(), None, state.keep_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.defaults.as_mut() {
                            s.keep_open = !s.keep_open;
                        }
                        cx.notify();
                    })),
            )
            .child(toggle_row("mc-default-ask-java", tr!("Ask before installing Java").to_string(), None, state.ask_java).on_click(
                cx.listener(|this, _, _, cx| {
                    if let Some(s) = this.defaults.as_mut() {
                        s.ask_java = !s.ask_java;
                    }
                    cx.notify();
                }),
            ))
            .child(
                toggle_row("mc-default-ask-download", tr!("Ask before downloading instance files").to_string(), None, state.ask_download)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.defaults.as_mut() {
                            s.ask_download = !s.ask_download;
                        }
                        cx.notify();
                    })),
            );

        let toggles = [
            ("mc-backup-before", tr!("Back up worlds before launch"), state.backup_before, 0usize),
            ("mc-backup-after", tr!("Back up worlds after exit"), state.backup_after, 1usize),
            ("mc-backup-server", tr!("Also upload automatic backups to the saves server"), state.backup_server, 2usize),
        ];
        for (id, label, value, which) in toggles {
            body = body.child(toggle_row(id, label.to_string(), None, value).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(s) = this.defaults.as_mut() {
                    match which {
                        0 => s.backup_before = !s.backup_before,
                        1 => s.backup_after = !s.backup_after,
                        _ => s.backup_server = !s.backup_server,
                    }
                }
                cx.notify();
            })));
        }
        body = body.child(field(tr!("World backups kept per world"), &state.backup_keep)).child(paragraph(tr!(
            "The saves server uses the account configured in Settings. Server upload is skipped when no server session is available."
        )));

        if let Some(error) = &state.error {
            body = body.child(div().text_color(crate::theme::danger_text()).child(error.clone()));
        }
        let footer = div()
            .flex()
            .justify_end()
            .gap(px(10.))
            .child(action_button(
                "mc-defaults-cancel",
                ButtonKind::Glass,
                tr!("Cancel"),
                true,
                cx.listener(|this, _, _, cx| {
                    this.defaults = None;
                    cx.notify();
                }),
            ))
            .child(action_button(
                "mc-defaults-save",
                ButtonKind::Primary,
                tr!("Save"),
                true,
                cx.listener(|this, _, _, cx| this.save_defaults(cx)),
            ));
        dialog(
            DialogProps { id: "minecraft-defaults".into(), title: tr!("Minecraft defaults").into(), width: 560., height: None },
            body.into_any_element(),
            Some(footer.into_any_element()),
            {
                let entity = cx.entity();
                move |_, cx| {
                    entity.update(cx, |page, cx| {
                        page.defaults = None;
                        cx.notify();
                    });
                }
            },
        )
    }
}
