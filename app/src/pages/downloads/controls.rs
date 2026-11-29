//! Speed unit and bandwidth cap controls on the Downloads page.

use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_epic::ops::home;
use heronite_i18n::tr;
use serde_json::json;

use super::DownloadsPage;
use crate::services::downloads::speed::{
    self, cap_option_label, cap_stored_bytes, cap_stored_mib, CAP_PRESETS_MIB,
};
use crate::theme;
use crate::ui::controls::segmented;

impl DownloadsPage {
    pub(super) fn render_speed_controls(&self, dl: &heronite_epic::ops::DownloadSettings, cx: &mut Context<Self>) -> Div {
        let paths = self.ctx.data_paths.clone();
        let user_home = home();
        let view = cx.entity().downgrade();
        let current_mib = cap_stored_mib(dl.max_bytes_per_sec);
        let unit = dl.speed_unit;
        let cap_items: Vec<(SharedString, bool)> =
            CAP_PRESETS_MIB.iter().map(|&mib| (cap_option_label(mib, unit).into(), mib == current_mib)).collect();
        let cap_shown = cap_option_label(current_mib, unit);
        let unit_choices = [(heronite_epic::throttle::SpeedUnit::Bytes, tr!("MiB/s")), (heronite_epic::throttle::SpeedUnit::Bits, tr!("Mbit/s"))];
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.))
            .mt(px(14.))
            .mx(px(6.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(tr!("Speed display")))
                    .child(segmented("dm-speed-unit", &unit_choices, unit, true, {
                        let paths = paths.clone();
                        let home = user_home.clone();
                        let view = view.clone();
                        move |pick, _, cx| {
                            speed::persist(&paths, &home, "speedUnit", json!(pick.as_config()), cx);
                            view.update(cx, |_, cx| cx.notify()).ok();
                        }
                    })),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().text_size(px(12.)).text_color(theme::text_dim()).child(tr!("Bandwidth cap")))
                    .child(self.cap_select(cap_shown, cap_items, paths, user_home, cx)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(200.))
                    .text_size(px(11.5))
                    .line_height(px(16.))
                    .text_color(theme::text_dim())
                    .child(tr!(
                        "The cap limits downloads Heronited fetches itself. Epic, GOG and Amazon Games still follow the worker count only."
                    )),
            )
    }

    fn cap_select(
        &self,
        shown: String,
        items: Vec<(SharedString, bool)>,
        paths: heronite_data::DataPaths,
        home: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let open = self.cap_menu_open;
        div()
            .id("dm-cap")
            .relative()
            .cursor_pointer()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(12.))
            .bg(theme::recess_a(0.25))
            .border_1()
            .border_color(theme::card_border())
            .child(div().text_size(px(13.)).font_weight(theme::W_BOLD).child(shown))
            .on_click(cx.listener(|this, _, _, cx| {
                this.cap_menu_open = !this.cap_menu_open;
                cx.notify();
            }))
            .when(open, |menu| {
                menu.child(
                    div()
                        .absolute()
                        .top(px(40.))
                        .left(px(0.))
                        .min_w(px(160.))
                        .p(px(6.))
                        .rounded(px(12.))
                        .bg(theme::card_fill())
                        .border_1()
                        .border_color(theme::card_border())
                        .shadow_lg()
                        .children(items.into_iter().enumerate().map(|(i, (label, active))| {
                            let paths = paths.clone();
                            let home = home.clone();
                            let bytes = cap_stored_bytes(CAP_PRESETS_MIB[i]);
                            div()
                                .id(SharedString::from(format!("dm-cap-{i}")))
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(8.))
                                .cursor_pointer()
                                .when(active, |r| r.bg(theme::accent_alpha(0.12)))
                                .hover(|r| r.bg(theme::ink_a(0.06)))
                                .text_size(px(13.))
                                .text_color(if active { theme::accent() } else { theme::text_primary() })
                                .child(label)
                                .on_click(cx.listener({
                                    let paths = paths.clone();
                                    let home = home.clone();
                                    move |this, _, _, cx| {
                                        speed::persist(&paths, &home, "maxBytesPerSec", json!(bytes), cx);
                                        this.cap_menu_open = false;
                                        cx.stop_propagation();
                                        cx.notify();
                                    }
                                }))
                        })),
                )
            })
    }
}