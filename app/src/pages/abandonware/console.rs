//! Console mode: search, open a hit, download a file, change the install folder.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_i18n::tr;

use super::AbandonwarePage;
use crate::console::kit::{self, u};
use crate::console::layers::{open_osk, HasLayer};
use crate::console::list::{Outcome, Row};
use crate::console::{hint, Btn, Hint, Pad, PadTarget};
use crate::pages::store_folder::StoreFolder;
use crate::pages::{stores, Page, PageEvent};

impl HasLayer for AbandonwarePage {
    fn layer_mut(&mut self) -> &mut crate::console::Layer {
        &mut self.layer
    }
}

impl AbandonwarePage {
    pub(super) fn console_rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = vec![Row::header(tr!("MyAbandonware"))];
        let query = self.search.read(cx).text().to_string();
        let search_label = if query.is_empty() { tr!("Search the catalog").to_string() } else { query };
        rows.push(Row::action("search", search_label).enabled(!self.busy && !self.downloading));
        if let Some(game) = &self.picked {
            rows.push(Row::header(game.title.clone()));
            for (i, file) in game.files.iter().enumerate() {
                let detail = if file.language.is_empty() { String::new() } else { file.language.clone() };
                rows.push(Row::action(format!("file-{i}"), file.label.clone()).desc(detail).enabled(!self.downloading));
            }
            rows.push(Row::action("back", tr!("Back to results")));
        } else {
            for (i, hit) in self.hits.iter().enumerate() {
                rows.push(Row::action(format!("hit-{i}"), hit.title.clone()));
            }
        }
        if let Some((text, _)) = &self.status {
            rows.push(Row::info("status", text.clone(), ""));
        }
        rows.extend(self.folder.read(cx).console_rows());
        rows
    }

    fn console_activate(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(rest) = id.strip_prefix("hit-") {
            if let Ok(i) = rest.parse::<usize>() {
                if let Some(hit) = self.hits.get(i) {
                    let slug = hit.slug.clone();
                    self.open_game(&slug, cx);
                }
            }
            return;
        }
        if let Some(rest) = id.strip_prefix("file-") {
            if let Ok(i) = rest.parse::<usize>() {
                self.start_download(i, cx);
            }
            return;
        }
        match id {
            "search" => {
                let initial = self.search.read(cx).text().to_string();
                let search = self.search.clone();
                open_osk(&mut self.layer, &tr!("Search the catalog"), &initial, window, cx, move |this, text, window, cx| {
                    search.update(cx, |s, cx| s.set_value(text, window, cx));
                    this.run_search(cx);
                });
            }
            "back" => {
                self.picked = None;
                cx.notify();
            }
            other => {
                let folder = self.folder.clone();
                StoreFolder::console_activate(&folder, other, &mut self.layer, window, cx);
            }
        }
    }

    pub(super) fn render_console(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.console_rows(cx);
        let status = self.status.clone().filter(|(_, err)| *err).map(|(t, _)| t.to_string());
        let list = self.console_list.render_cards("abandonware-console", &rows, !self.layer.is_open());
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
                    .child(kit::wordmark(&stores::title().to_uppercase()))
                    .child(stores::console_tabs(Page::Abandonware))
                    .child(div().flex_1())
                    .child(kit::clock()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .gap(u(10.))
                    .px(u(46.))
                    .pb(u(16.))
                    .child(list)
                    .children(status.map(|e| kit::body_text(e).text_color(crate::theme::danger_text()))),
            )
            .children(self.layer.view())
            .into_any_element()
    }
}

impl PadTarget for AbandonwarePage {
    fn on_pad(&mut self, pad: Pad, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.layer.pad(pad, window, cx) {
            cx.notify();
            return true;
        }
        if let Some(next) = stores::switch(Page::Abandonware, pad) {
            cx.emit(PageEvent::Navigate(next));
            return true;
        }
        let rows = self.console_rows(cx);
        match pad {
            Pad::B if self.picked.is_some() && !self.layer.is_open() => {
                self.picked = None;
            }
            _ => match self.console_list.on_pad(pad, &rows) {
                Outcome::Activate(id) => self.console_activate(id.as_ref(), window, cx),
                Outcome::Ignored => return false,
                _ => {}
            },
        }
        cx.notify();
        true
    }

    fn hints(&self, _: &App) -> Vec<Hint> {
        if self.picked.is_some() {
            vec![hint(Btn::A, tr!("Download")), hint(Btn::B, tr!("Back"))]
        } else {
            vec![hint(Btn::A, tr!("Select")), hint(Btn::B, tr!("Back"))]
        }
    }
}
