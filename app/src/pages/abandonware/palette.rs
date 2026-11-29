//! Command palette entries for the MyAbandonware page.

use gpui_kit::*;
use heronite_i18n::tr;

use super::AbandonwarePage;
use crate::pages::commands::{CommandCtx, PageCommand, PaletteCommands};

impl PaletteCommands for AbandonwarePage {
    fn palette_commands(_: Option<&Self>, _: &CommandCtx, _: &App) -> Vec<PageCommand> {
        vec![PageCommand::new(
            "abandonware-open",
            "MyAbandonware",
            tr!("Browse and download abandonware"),
            crate::icons::Icon::BrandAbandonware,
        )]
    }

    fn run_palette_command(&mut self, id: &str, _: &mut Window, cx: &mut Context<Self>) {
        if id == "abandonware-open" {
            cx.emit(crate::pages::PageEvent::Navigate(crate::pages::Page::Abandonware));
        }
    }

    fn page_modal(&self) -> bool {
        false
    }

    fn close_modal(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
        false
    }
}
