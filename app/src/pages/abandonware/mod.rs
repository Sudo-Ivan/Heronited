//! MyAbandonware: search, pick a file and download it into the Collection.

mod console;
mod palette;

use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use heronite_abandonware::{collection, download, game, max_bytes_per_sec, parse::Game, search, LoginStep, Session};
use heronite_data::store_folders;
use heronite_i18n::tr;

use super::store_folder::{Owner, StoreFolder};
use super::{empty_row, list_item, stores, Page, PageCtx, PageEvent};
use crate::services::abandonware_session;
use crate::theme;
use crate::ui::controls::{button, caption, card_box, ButtonKind};
use crate::ui::fields::new_input;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AccountPhase {
    Out,
    Email,
    Password,
    Code,
}

pub struct AbandonwarePage {
    ctx: PageCtx,
    session: Session,
    search: Entity<InputState>,
    email: Entity<InputState>,
    secret: Entity<InputState>,
    hits: Vec<heronite_abandonware::Hit>,
    picked: Option<Game>,
    picked_slug: String,
    busy: bool,
    downloading: bool,
    download_pct: Option<f32>,
    status: Option<(SharedString, bool)>,
    account: AccountPhase,
    login_step: Option<LoginStep>,
    folder: Entity<StoreFolder>,
    console_list: crate::console::list::ListNav,
    layer: crate::console::Layer,
}

impl EventEmitter<PageEvent> for AbandonwarePage {}

impl AbandonwarePage {
    pub fn new(ctx: PageCtx, window: &mut Window, cx: &mut Context<Self>) -> Self {
        stores::watch(cx);
        let search = new_input(window, cx, "", tr!("Search the catalog"));
        let email = new_input(window, cx, "", tr!("Email address"));
        let secret = new_input(window, cx, "", tr!("Password or 6-digit code"));
        let paths = ctx.data_paths.clone();
        let folder = cx.new(|cx| {
            StoreFolder::new(paths.clone(), Owner::Store(store_folders::ABANDONWARE, "MyAbandonware"), cx)
        });
        cx.observe(&folder, |_, _, cx| cx.notify()).detach();
        let this = Self {
            ctx,
            session: Session::anonymous(),
            search,
            email,
            secret,
            hits: Vec::new(),
            picked: None,
            picked_slug: String::new(),
            busy: false,
            downloading: false,
            download_pct: None,
            status: None,
            account: AccountPhase::Out,
            login_step: None,
            folder,
            console_list: Default::default(),
            layer: Default::default(),
        };
        let paths = this.ctx.data_paths.clone();
        cx.spawn(async move |this, cx| {
            let loaded = abandonware_session::load_task(&paths, cx).await;
            this.update(cx, |page, cx| {
                if let Ok(Some(s)) = loaded {
                    page.session = s;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        this
    }

    pub fn shown(&mut self, cx: &mut Context<Self>) {
        self.folder.update(cx, |f, cx| f.reload(cx));
    }

    fn set_status(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        self.status = Some((text.into(), error));
        cx.notify();
    }

    pub(super) fn run_search(&mut self, cx: &mut Context<Self>) {
        let q = self.search.read(cx).text().to_string();
        if q.trim().is_empty() {
            return;
        }
        self.busy = true;
        self.picked = None;
        self.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { search(&q) }).await;
            this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(hits) => {
                        page.hits = hits;
                        if page.hits.is_empty() {
                            page.set_status(tr!("No games matched your search"), false, cx);
                        }
                    }
                    Err(e) => page.set_status(format!("{e:#}"), true, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn open_game(&mut self, slug: &str, cx: &mut Context<Self>) {
        let slug = slug.to_string();
        self.busy = true;
        self.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let fetch = slug.clone();
            let result = cx.background_spawn(async move { game(&fetch) }).await;
            this.update(cx, |page, cx| {
                page.busy = false;
                match result {
                    Ok(g) => {
                        page.picked = Some(g);
                        page.picked_slug = slug;
                    }
                    Err(e) => page.set_status(format!("{e:#}"), true, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn start_download(&mut self, file_index: usize, cx: &mut Context<Self>) {
        let Some(game) = self.picked.clone() else { return };
        let Some(file) = game.files.get(file_index).cloned() else { return };
        let slug = self.picked_slug.clone();
        let paths = self.ctx.data_paths.clone();
        let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_else(|_| ".".into());
        let global = heronite_data::game_config::load_global(&paths, &home);
        let base = store_folders::install_dir(&global, store_folders::ABANDONWARE, &home);
        let dest = collection::download_path(&base, &slug, Path::new(&file.path).file_name().and_then(|n| n.to_str()).unwrap_or("download.bin"));
        let cap = max_bytes_per_sec(&paths, &home);
        let mut session = self.session.clone();
        let game_page = format!("/game/{slug}");
        let cover = game.cover_url.clone();
        let title = game.title.clone();
        self.downloading = true;
        self.download_pct = None;
        self.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let saved = download(&mut session, &game_page, &file.path, &dest, cap, &|_| {})
                        .and_then(|_| collection::add_download(&paths, &title, &dest, &cover).map(|_| dest))
                        .map_err(|e| e.to_string());
                    (session, saved)
                })
                .await;
            this.update(cx, |page, cx| {
                page.downloading = false;
                page.download_pct = None;
                let (session, saved) = result;
                page.session = session;
                match saved {
                    Ok(path) => {
                        abandonware_session::save_task(&page.ctx.data_paths, &page.session, cx).detach();
                        page.set_status(tr!("Downloaded to {path}", path = path.display()), false, cx);
                        cx.emit(PageEvent::LibraryChanged);
                    }
                    Err(e) => page.set_status(e, true, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn submit_account(&mut self, cx: &mut Context<Self>) {
        match self.account {
            AccountPhase::Email => {
                let email = self.email.read(cx).text().to_string();
                self.busy = true;
                cx.notify();
                let mut session = self.session.clone();
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            let step = session.login_email(&email);
                            (session, step)
                        })
                        .await;
                    this.update(cx, |page, cx| {
                        page.busy = false;
                        let (session, result) = result;
                        page.session = session;
                        match result {
                            Ok(step) => {
                                page.login_step = Some(step);
                                page.account = match step {
                                    LoginStep::Password => AccountPhase::Password,
                                    LoginStep::Code => AccountPhase::Code,
                                };
                            }
                            Err(e) => page.set_status(format!("{e:#}"), true, cx),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            AccountPhase::Password | AccountPhase::Code => {
                let value = self.secret.read(cx).text().to_string();
                let code_mode = self.account == AccountPhase::Code;
                self.busy = true;
                cx.notify();
                let mut session = self.session.clone();
                cx.spawn(async move |this, cx| {
                    let result = cx
                        .background_spawn(async move {
                            let step = if code_mode { session.login_code(&value) } else { session.login_password(&value) };
                            (session, step)
                        })
                        .await;
                    this.update(cx, |page, cx| {
                        page.busy = false;
                        let (session, result) = result;
                        page.session = session;
                        match result {
                            Ok(()) => {
                                page.account = AccountPhase::Out;
                                let paths = page.ctx.data_paths.clone();
                                let session = page.session.clone();
                                abandonware_session::save_task(&paths, &session, cx).detach();
                                page.set_status(tr!("Signed in to your MyAbandonware account"), false, cx);
                            }
                            Err(e) => page.set_status(format!("{e:#}"), true, cx),
                        }
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            AccountPhase::Out => {}
        }
    }

    fn logout(&mut self, cx: &mut Context<Self>) {
        self.session = Session::anonymous();
        self.account = AccountPhase::Out;
        let paths = self.ctx.data_paths.clone();
        abandonware_session::clear_task(&paths, cx).detach();
        self.set_status(tr!("Signed out of MyAbandonware"), false, cx);
    }

    fn account_card(&mut self, cx: &mut Context<Self>) -> Div {
        let signed_in = self.session.logged_in;
        let email = self.session.email.clone().unwrap_or_default();
        let mut body = card_box();
        if signed_in {
            body = body
                .child(note(tr!("Signed in as {email}", email = email)))
                .child(note(tr!("Premium sessions use faster download servers.")))
                .child(
                    button("abandonware-logout", ButtonKind::Glass, tr!("Log out")).on_click(cx.listener(|this, _, _, cx| this.logout(cx))),
                );
        } else {
            match self.account {
                AccountPhase::Out => {
                    body = body.child(note(tr!("You can download without an account."))).child(
                        button("abandonware-login", ButtonKind::Primary, tr!("Sign in with email")).on_click(cx.listener(|this, _, _, cx| {
                            this.account = AccountPhase::Email;
                            cx.notify();
                        })),
                    );
                }
                AccountPhase::Email => {
                    body = body.child(self.email.clone()).child(
                        button("abandonware-email-next", ButtonKind::Primary, tr!("Continue")).on_click(cx.listener(|this, _, _, cx| {
                            this.submit_account(cx);
                        })),
                    );
                }
                AccountPhase::Password => {
                    body = body
                        .child(note(tr!("Enter your MyAbandonware password.")))
                        .child(self.secret.clone())
                        .child(button("abandonware-pass", ButtonKind::Primary, tr!("Sign in")).on_click(cx.listener(|this, _, _, cx| {
                            this.submit_account(cx);
                        })));
                }
                AccountPhase::Code => {
                    body = body
                        .child(note(tr!("Enter the 6-digit code sent to your email.")))
                        .child(self.secret.clone())
                        .child(button("abandonware-code", ButtonKind::Primary, tr!("Sign in")).on_click(cx.listener(|this, _, _, cx| {
                            this.submit_account(cx);
                        })));
                }
            }
        }
        block(tr!("Account"), body)
    }

    fn results_card(&mut self, cx: &mut Context<Self>) -> Div {
        let mut col = card_box();
        if self.hits.is_empty() && !self.busy {
            col = col.child(empty_row(tr!("Search for a game to begin.")));
        }
        for (i, hit) in self.hits.iter().enumerate() {
            let slug = hit.slug.clone();
            let title = hit.title.clone();
            let meta = match hit.year {
                Some(y) => format!("{y}"),
                None => String::new(),
            };
            let platforms = hit.platforms.join(", ");
            col = col.child(
                list_item(
                    None,
                    div().child(title).child(div().text_size(px(12.)).text_color(theme::text_muted()).child(format!("{meta} {platforms}"))),
                    button(SharedString::from(format!("abandonware-open-{i}")), ButtonKind::Glass, tr!("Open")).on_click(cx.listener(
                        move |this, _, _, cx| this.open_game(&slug, cx),
                    )),
                ),
            );
        }
        block(tr!("Results"), col)
    }

    fn game_card(&mut self, cx: &mut Context<Self>) -> Option<Div> {
        let game = self.picked.clone()?;
        let mut col = card_box().children(game.year.map(|y| note(tr!("Released {year}", year = y))));
        if !game.description.is_empty() {
            col = col.child(note(game.description.clone()));
        }
        for (i, file) in game.files.iter().enumerate() {
            let size = format_bytes(file.bytes);
            let detail = if file.language.is_empty() { size } else { format!("{size} \u{b7} {}", file.language) };
            col = col.child(
                list_item(
                    None,
                    div()
                        .child(file.label.clone())
                        .child(div().text_size(px(12.)).text_color(theme::text_muted()).child(detail)),
                    button(SharedString::from(format!("abandonware-dl-{i}")), ButtonKind::Primary, tr!("Download"))
                        .when(!self.downloading, |b| b.on_click(cx.listener(move |this, _, _, cx| this.start_download(i, cx))))
                        .when(self.downloading, |b| b.opacity(0.5)),
                ),
            );
        }
        Some(block(game.title.clone(), col))
    }
}

impl Render for AbandonwarePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if crate::console::active() {
            return self.render_console(window, cx);
        }
        let lead = tr!("Browse and download games from MyAbandonware. Open a game page before each file, as the site requires.");
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(block(
                tr!("Search"),
                card_box().child(div().flex().gap(px(8.)).items_center().child(self.search.clone()).child(
                    button("abandonware-search-btn", ButtonKind::Primary, tr!("Search"))
                        .when(!self.busy, |b| b.on_click(cx.listener(|this, _, _, cx| this.run_search(cx))))
                        .when(self.busy, |b| b.opacity(0.5)),
                )),
            ))
            .child(self.account_card(cx))
            .child(self.results_card(cx))
            .children(self.game_card(cx))
            .child(self.folder.clone())
            .children(self.status.as_ref().map(|(t, err)| {
                note(t.clone()).text_color(if *err { theme::danger_text() } else { theme::text_muted() })
            }))
            .children(self.downloading.then(|| {
                let label = match self.download_pct {
                    Some(p) => tr!("Downloading\u{2026} {percent}%", percent = (p * 100.) as u32),
                    None => tr!("Downloading\u{2026}").to_string(),
                };
                note(label)
            }));
        div()
            .size_full()
            .child(stores::sheet(
                "abandonware-page",
                Page::Abandonware,
                lead,
                cx,
                div().flex().flex_col().gap(px(16.)).child(body),
            ))
            .into_any_element()
    }
}

fn block(title: impl Into<SharedString>, body: Div) -> Div {
    div().flex().flex_col().child(caption(title)).child(body)
}

fn note(text: impl Into<SharedString>) -> Div {
    div().py(px(8.)).text_size(px(14.)).text_color(theme::text_primary()).child(text.into())
}

fn format_bytes(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024. * 1024.))
    } else if n >= 1024 {
        format!("{:.1} KB", n as f64 / 1024.)
    } else {
        format!("{n} B")
    }
}

use std::path::Path;