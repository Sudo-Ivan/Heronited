//! The Nexus Mods account (the user's personal API key), and fuse-overlayfs.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use gpui_kit::*;
use heronite_i18n::tr;
use heronite_mods::nexus::{self, StoredAccount};
use heronite_mods::{tool, Progress};

use super::jobs::{Change, Msg, Outcome};
use super::{Job, JobStage, ModsEvent, ModsService};

impl ModsService {
    /// Reads `nexus.json` at start.
    pub(super) fn read_account(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let account = cx.background_spawn(async move { nexus::load_account(&root) }).await;
            this.update(cx, |s, cx| {
                if account.is_some() {
                    s.account = account;
                    cx.emit(ModsEvent::Account);
                    s.load_tracked_games(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn validate_key(&mut self, key: String, cx: &mut Context<Self>) {
        let key = key.trim().to_string();
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if key.is_empty() {
                        return Err(tr!("Paste your Nexus Mods API key first").to_string());
                    }
                    let account = nexus::validate(&key).map_err(|e| tr!("Nexus Mods did not accept the key: {error}", error = e))?;
                    let stored = StoredAccount::new(&key, account);
                    nexus::save_account(&root, &stored).map_err(|e| tr!("Could not keep the key: {error}", error = e))?;
                    Ok(stored)
                })
                .await;
            this.update(cx, |s, cx| {
                match result {
                    Ok(stored) => {
                        let message = tr!("Connected to Nexus Mods as {name}", name = stored.account.name.clone());
                        s.account = Some(stored);
                        s.tracked.clear();
                        s.tracked_loading.clear();
                        cx.emit(ModsEvent::Notice { game_key: String::new(), message, error: false });
                        s.load_tracked_games(cx);
                    }
                    Err(message) => cx.emit(ModsEvent::Notice { game_key: String::new(), message, error: true }),
                }
                cx.emit(ModsEvent::Account);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn forget_account(&mut self, cx: &mut Context<Self>) {
        self.account = None;
        self.tracked.clear();
        self.tracked_loading.clear();
        if let Some(cancel) = &self.sso_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        cx.emit(ModsEvent::Account);
        let root = self.root.clone();
        cx.background_spawn(async move { nexus::forget_account(&root) }).detach();
    }

    /// Looks for fuse-overlayfs and FUSE again (Settings → Mods).
    pub fn refresh_support(&mut self, cx: &mut Context<Self>) {
        let bin = self.data_paths.root.join("tools/bin");
        cx.spawn(async move |this, cx| {
            let support = cx.background_spawn(async move { tool::support(&bin) }).await;
            this.update(cx, |s, cx| {
                if s.support.as_ref() != Some(&support) {
                    s.support = Some(support);
                    cx.emit(ModsEvent::Account);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A job without a game that downloads fuse-overlayfs; its progress shows
    /// in `jobs(None)` with the `Tool` stage.
    pub(super) fn download_tool(&mut self, cx: &mut Context<Self>) {
        if self.jobs.iter().any(|j| j.stage == JobStage::Tool) {
            return;
        }
        let id = self.next_job_id();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.work.cancels_insert(id, cancel.clone());
        self.jobs.push(Job {
            id,
            game_key: String::new(),
            name: "fuse-overlayfs".into(),
            stage: JobStage::Tool,
            progress: Progress::default(),
            error: None,
            warning: None,
            dependencies: 0,
        });
        let (tx, bin) = (self.work.tx.clone(), self.data_paths.root.join("tools/bin"));
        let spawned = std::thread::Builder::new().name("mods-tool".into()).spawn({
            let tx = tx.clone();
            move || {
                let mut progress = |p: Progress| {
                    let _ = tx.unbounded_send(Msg::Update { job: id, change: Change::Progress(p) });
                };
                let outcome = match tool::ensure(&bin, &mut progress, &cancel) {
                    Ok(_) if cancel.load(Ordering::Relaxed) => Outcome::Cancelled,
                    Ok(_) => Outcome::Finished(tr!("fuse-overlayfs is ready: mods can be applied").to_string()),
                    Err(e) => Outcome::Failed(e),
                };
                let _ = tx.unbounded_send(Msg::Finished { job: id, outcome });
            }
        });
        if let Err(e) = spawned {
            let _ = tx.unbounded_send(Msg::Finished { job: id, outcome: Outcome::Failed(e.to_string()) });
        }
        cx.emit(ModsEvent::Jobs);
    }

    /// The tracked-mod list of every Nexus game a loaded manager uses, once
    /// per account and game.
    pub(super) fn load_tracked(&mut self, domain: &str, cx: &mut Context<Self>) {
        let Some(account) = self.account.clone() else { return };
        let key = (account.account.user_id, domain.to_string());
        if self.tracked.contains_key(&key) || self.tracked_loading.contains(&key) {
            return;
        }
        self.tracked_loading.insert(key.clone());
        let domain = domain.to_string();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { nexus::tracked(&account.api_key) }).await;
            this.update(cx, |s, cx| {
                s.tracked_loading.remove(&key);
                match result {
                    Ok(all) => {
                        let ids = all.into_iter().filter(|m| m.domain_name == domain).map(|m| m.mod_id).collect();
                        if s.account.as_ref().is_some_and(|a| a.account.user_id == account.account.user_id) {
                            s.tracked.insert(key, ids);
                            cx.emit(ModsEvent::Account);
                        }
                    }
                    Err(e) => log::warn!("reading Nexus tracked mods: {e}"),
                }
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn load_tracked_games(&mut self, cx: &mut Context<Self>) {
        let mut domains = std::collections::HashSet::new();
        for game in self.games.values() {
            domains.extend(game.info.nexus_domain.clone());
            domains.extend(game.list.mods.iter().filter_map(|m| match &m.source {
                heronite_mods::ModSource::Nexus { domain, .. } => Some(domain.clone()),
                _ => None,
            }));
        }
        for domain in domains {
            self.load_tracked(&domain, cx);
        }
    }

    /// Writes one track / untrack and updates the cache when Nexus accepts.
    pub(super) fn write_tracked(&mut self, domain: &str, mod_id: u64, on: bool, cx: &mut Context<Self>) {
        let Some(account) = self.account.clone() else { return };
        let domain_owned = domain.to_string();
        cx.spawn(async move |this, cx| {
            let domain = domain_owned.clone();
            let result = cx
                .background_spawn(async move {
                    if on {
                        nexus::track(&account.api_key, &domain, mod_id)
                    } else {
                        nexus::untrack(&account.api_key, &domain, mod_id)
                    }
                })
                .await;
            this.update(cx, |s, cx| match result {
                Ok(()) => {
                    let key = (account.account.user_id, domain_owned);
                    if let Some(ids) = s.tracked.get_mut(&key) {
                        if on {
                            ids.insert(mod_id);
                        } else {
                            ids.remove(&mod_id);
                        }
                    }
                    cx.emit(ModsEvent::Account);
                }
                Err(message) => cx.emit(ModsEvent::Notice { game_key: String::new(), message, error: true }),
            })
            .ok();
        })
        .detach();
    }

    /// Nexus SSO in a background task: the browser approval happens while the
    /// websocket waits, then the resulting key follows the pasted-key path.
    pub(super) fn start_nexus_sso(&mut self, cx: &mut Context<Self>) {
        if self.sso_cancel.is_some() {
            return;
        }
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.sso_cancel = Some(cancel.clone());
        cx.emit(ModsEvent::Account);
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let key = nexus::sso::sign_in(&cancel, |url| crate::ui::open_external(&url)).map_err(|e| e.to_string())?;
                    let Some(key) = key else { return Ok(None) };
                    let account =
                        nexus::validate(&key).map_err(|e| tr!("Nexus Mods did not accept the key: {error}", error = e).to_string())?;
                    let stored = StoredAccount::new(&key, account);
                    nexus::save_account(&root, &stored).map_err(|e| tr!("Could not keep the key: {error}", error = e).to_string())?;
                    Ok(Some(stored))
                })
                .await;
            this.update(cx, |s, cx| {
                s.sso_cancel = None;
                match result {
                    Ok(Some(stored)) => {
                        let message = tr!("Connected to Nexus Mods as {name}", name = stored.account.name.clone());
                        s.account = Some(stored);
                        s.tracked.clear();
                        s.tracked_loading.clear();
                        cx.emit(ModsEvent::Notice { game_key: String::new(), message, error: false });
                        s.load_tracked_games(cx);
                    }
                    Ok(None) => {}
                    Err(message) => cx.emit(ModsEvent::Notice { game_key: String::new(), message, error: true }),
                }
                cx.emit(ModsEvent::Account);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn stop_nexus_sso(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = &self.sso_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        cx.emit(ModsEvent::Account);
    }
}
