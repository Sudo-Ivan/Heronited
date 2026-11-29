//! "Download an emulator": a build from the project's own releases, checked
//! against the published checksum, then added with the catalog profiles.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_data::DataPaths;
use heronite_emulation::fetch::{self, ChannelKind};
use heronite_i18n::tr;

use super::DialogEvent;
use crate::console::kit::{self, u};
use crate::console::list::{Outcome, Row};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::icons::Icon;
use crate::theme;
use crate::ui::controls::{action_button, button_sm_enabled, ButtonKind};
use crate::ui::dialog::{dialog, DialogProps};
use crate::ui::fields::paragraph;

pub struct FetchEmulatorDialog {
    paths: DataPaths,
    offers: Vec<fetch::ListedOffer>,
    selected: usize,
    channel: ChannelKind,
    busy: bool,
    error: String,
    /// Set when a download finished, so the page can say so.
    pub installed: Option<String>,
    cancel: Arc<AtomicBool>,
    console_list: crate::console::list::ListNav,
}

impl EventEmitter<DialogEvent> for FetchEmulatorDialog {}

impl FetchEmulatorDialog {
    pub fn new(paths: DataPaths, _cx: &mut Context<Self>) -> Self {
        let offers = fetch::available();
        let channel = offers.first().and_then(|o| o.channels.first().copied()).unwrap_or(ChannelKind::Stable);
        Self {
            paths,
            offers,
            selected: 0,
            channel,
            busy: false,
            error: String::new(),
            installed: None,
            cancel: Arc::new(AtomicBool::new(false)),
            console_list: Default::default(),
        }
    }

    fn current(&self) -> Option<&fetch::ListedOffer> {
        self.offers.get(self.selected)
    }

    fn pick(&mut self, index: usize) {
        let Some(offer) = self.offers.get(index) else { return };
        self.selected = index;
        if !offer.channels.contains(&self.channel) {
            self.channel = offer.channels[0];
        }
        self.error.clear();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(offer) = self.current() else { return };
        let id = offer.id.clone();
        let channel = self.channel;
        let paths = self.paths.clone();
        self.cancel.store(false, Ordering::Relaxed);
        let cancel = Arc::clone(&self.cancel);
        self.busy = true;
        self.error.clear();
        cx.spawn(async move |this, cx| {
            let res = cx.background_spawn(async move { fetch::install(&paths, &id, channel, &cancel) }).await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match res {
                    Ok(emu) => {
                        this.installed = Some(emu.name);
                        cx.emit(DialogEvent::ChangedAndClose);
                    }
                    Err(e) => this.error = format!("{e:#}"),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }
}

impl Drop for FetchEmulatorDialog {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

fn channel_label(kind: ChannelKind) -> SharedString {
    match kind {
        ChannelKind::Stable => tr!("Stable").into(),
        ChannelKind::Nightly => tr!("Nightly").into(),
        ChannelKind::Latest => tr!("Latest").into(),
    }
}

impl Render for FetchEmulatorDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console();
        }
        let busy = self.busy;
        let channels = self.current().map(|o| o.channels.clone()).unwrap_or_default();
        let mut list = div().id("fetch-list").flex().flex_col().gap(px(2.)).max_h(px(360.)).overflow_y_scroll();
        for (i, offer) in self.offers.iter().enumerate() {
            let on = i == self.selected;
            list = list.child(
                div()
                    .id(SharedString::from(format!("fetch-row-{i}")))
                    .px(px(10.))
                    .py(px(8.))
                    .rounded(px(theme::R_ITEM))
                    .cursor_pointer()
                    .bg(if on { theme::accent_tint() } else { theme::ink_a(0.) })
                    .hover(|s| s.bg(theme::ink_a(0.06)))
                    .child(div().font_weight(if on { theme::W_BOLD } else { theme::W_REGULAR }).child(offer.name.clone()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.pick(i);
                        cx.notify();
                    })),
            );
        }
        let mut channel_row = div().flex().gap(px(8.)).flex_wrap();
        for kind in channels {
            let on = kind == self.channel;
            channel_row = channel_row.child(
                button_sm_enabled(
                    SharedString::from(format!("fetch-ch-{}", kind.as_str())),
                    if on { ButtonKind::Primary } else { ButtonKind::Glass },
                    channel_label(kind),
                    !busy,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.channel = kind;
                    cx.notify();
                })),
            );
        }
        let download = action_button(
            "fetch-go",
            ButtonKind::Primary,
            if busy { tr!("Downloading\u{2026}") } else { tr!("Download") },
            !busy && self.current().is_some(),
            cx.listener(|this, _, _, cx| this.start(cx)),
        );
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(paragraph(tr!("Download a build from its project and check it before it is installed")))
            .child(list)
            .child(channel_row)
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(tr!("The file is checked against the checksum published with the release.")),
            );
        if !self.error.is_empty() {
            body = body.child(div().text_size(px(13.)).text_color(theme::danger_text()).child(self.error.clone()));
        }
        let entity = cx.entity().downgrade();
        dialog(
            DialogProps {
                id: "emulator-fetch".into(),
                title: tr!("Download an emulator\u{2026}").into(),
                width: 560f32.min(f32::from(crate::ui::content_size(window).width) * 0.9),
                height: None,
            },
            body.into_any_element(),
            Some(download.into_any_element()),
            move |_, cx| {
                entity.update(cx, |_, cx| cx.emit(DialogEvent::Close)).ok();
            },
        )
    }
}

impl FetchEmulatorDialog {
    fn console_rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        for (i, offer) in self.offers.iter().enumerate() {
            let mut row = Row::action(format!("e:{i}"), offer.name.clone()).icon(Icon::SportsEsports);
            if i == self.selected {
                row = row.desc(tr!("Selected"));
            }
            rows.push(row);
        }
        if let Some(offer) = self.current() {
            for kind in &offer.channels {
                let id = format!("c:{}", kind.as_str());
                let mut row = Row::action(id, channel_label(*kind));
                if *kind == self.channel {
                    row = row.desc(tr!("Selected"));
                }
                rows.push(row);
            }
        }
        rows.push(Row::action("go", if self.busy { tr!("Downloading\u{2026}") } else { tr!("Download") }).icon(Icon::Download));
        rows.push(Row::action("close", tr!("Close")));
        rows
    }

    fn render_console(&mut self) -> AnyElement {
        let rows = self.console_rows();
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(u(8.))
            .child(kit::body_text(tr!("Download a build from its project and check it before it is installed")));
        if !self.error.is_empty() {
            body = body.child(kit::body_text(self.error.clone()).text_color(theme::danger_text()));
        }
        let list = self.console_list.render("console-fetch", &rows, true);
        div()
            .absolute()
            .inset_0()
            .child(kit::modal(tr!("Download an emulator\u{2026}"), 820., body.child(list.flex_1().min_h_0())))
            .into_any_element()
    }
}

impl PadTarget for FetchEmulatorDialog {
    fn on_pad(&mut self, pad: Pad, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy {
            return true;
        }
        let rows = self.console_rows();
        match self.console_list.on_pad(pad, &rows) {
            Outcome::Activate(id) => match id.as_ref() {
                "go" => self.start(cx),
                "close" => cx.emit(DialogEvent::Close),
                other => {
                    if let Some(n) = other.strip_prefix("e:").and_then(|n| n.parse::<usize>().ok()) {
                        self.pick(n);
                    } else if let Some(name) = other.strip_prefix("c:") {
                        if let Some(kind) = self.current().and_then(|o| o.channels.iter().copied().find(|k| k.as_str() == name)) {
                            self.channel = kind;
                        }
                    }
                }
            },
            Outcome::Ignored => return false,
            _ => {}
        }
        cx.notify();
        true
    }

    fn hints(&self, _cx: &App) -> Vec<Hint> {
        vec![hint(Btn::A, tr!("Select")), hint(Btn::B, tr!("Close"))]
    }
}
