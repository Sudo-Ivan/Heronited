//! Minecraft service events that need the Collection to move first.

use gpui_kit::prelude::*;
use gpui_kit::*;

use super::CollectionView;
use crate::pages::Page;
use crate::services::minecraft::MinecraftEvent;

impl CollectionView {
    /// Deep links open the Minecraft page. The service keeps the link until
    /// the page exists and takes it.
    pub(super) fn init_minecraft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !heronite_platform::supported(heronite_platform::Feature::Minecraft) {
            return;
        }
        let service = crate::services::minecraft(cx);
        cx.subscribe_in(&service, window, |this, _, ev: &MinecraftEvent, window, cx| {
            if matches!(ev, MinecraftEvent::Link(_)) {
                this.navigate(Page::Minecraft, window, cx);
            }
        })
        .detach();
    }
}
