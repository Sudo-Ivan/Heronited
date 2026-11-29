//! Minecraft preparation on the launch thread: downloads, loader installer,
//! Java runtime, then the final command.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use heronite_data::minecraft::MinecraftPrefs;
use heronite_i18n::tr;
use heronite_minecraft::prepare::PrepareStage;
use heronite_minecraft::Root;

use crate::args::split_args_for;
use crate::plan::{Command, MinecraftPrep};
use crate::prepare::{Notice, Prep};

pub(super) enum Outcome {
    Command(Command),
    Cancelled,
    Fail(Notice),
}

fn with_cancel_flag<T>(cancel: &(dyn Fn() -> bool + Send + Sync), f: impl FnOnce(&AtomicBool) -> T) -> T {
    let flag = AtomicBool::new(false);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if cancel() {
                    flag.store(true, Ordering::Relaxed);
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });
        struct Done<'a>(&'a AtomicBool);
        impl Drop for Done<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Relaxed);
            }
        }
        let _done = Done(&done);
        f(&flag)
    })
}

fn stage_text(stage: PrepareStage) -> (&'static str, String) {
    match stage {
        PrepareStage::Version => ("Resolving the Minecraft version...", tr!("Resolving the Minecraft version...").into()),
        PrepareStage::Loader => ("Installing the Minecraft mod loader...", tr!("Installing the Minecraft mod loader...").into()),
        PrepareStage::Files => ("Downloading Minecraft files...", tr!("Downloading Minecraft files...").into()),
        PrepareStage::Java => ("Preparing the Java runtime...", tr!("Preparing the Java runtime...").into()),
    }
}

/// Local zip backups of every readable world. Problems are warnings and
/// never stop the launch.
pub(crate) fn backup_worlds(prep: &Prep<'_>, spec: &MinecraftPrep) {
    let root = Root::at(spec.root.clone());
    let worlds = match heronite_minecraft::worlds::list(&root, &spec.instance) {
        Ok(worlds) => worlds,
        Err(e) => {
            prep.notice(Notice::warn(
                format!("Minecraft world backup scan failed: {e}"),
                tr!("Could not look for Minecraft worlds to back up: {error}", error = e),
            ));
            return;
        }
    };
    for world in worlds {
        if (prep.cancel)() {
            return;
        }
        match heronite_minecraft::world_backup::backup_local(&root, &spec.instance, &world, spec.backup_keep.max(1)) {
            Ok(_) => prep.notice(Notice::info(
                format!("Backed up Minecraft world {}", world.name),
                tr!("Backed up the Minecraft world {name}", name = world.name),
            )),
            Err(e) => prep.notice(Notice::warn(
                format!("Minecraft world backup failed for {}: {e}", world.name),
                tr!("Could not back up the Minecraft world {name}: {error}", name = world.name, error = e),
            )),
        }
    }
}

/// Downloads and resolves `spec`, then builds the command it starts.
pub(super) fn command(prep: &Prep<'_>, spec: &MinecraftPrep) -> Outcome {
    let root = Root::at(spec.root.clone());
    let current_stage = Mutex::new(PrepareStage::Version);
    let last_percent = Mutex::new(None::<u64>);
    let mut progress = |p: heronite_minecraft::Progress| {
        let Some(percent) = p.fraction().map(|f| (f * 100.0) as u64) else { return };
        let mut last = last_percent.lock().unwrap();
        if *last == Some(percent) || (last.is_some_and(|l| percent < l + 5) && percent != 100) {
            return;
        }
        *last = Some(percent);
        drop(last);
        let stage = *current_stage.lock().unwrap();
        let (log, message): (&str, String) = match stage {
            PrepareStage::Files => ("Downloading Minecraft files...", tr!("Downloading Minecraft files... {percent}%", percent = percent)),
            PrepareStage::Java => ("Preparing the Java runtime...", tr!("Preparing the Java runtime... {percent}%", percent = percent)),
            PrepareStage::Loader => {
                ("Installing the Minecraft mod loader...", tr!("Installing the Minecraft mod loader... {percent}%", percent = percent))
            }
            PrepareStage::Version => return,
        };
        prep.notice(Notice::info(log, message));
    };
    let mut stage_notice = |stage: PrepareStage| {
        *current_stage.lock().unwrap() = stage;
        *last_percent.lock().unwrap() = None;
        let (log, message) = stage_text(stage);
        prep.notice(Notice::info(log, message));
    };
    if spec.backup_before_launch {
        backup_worlds(prep, spec);
    }
    let prepared = with_cancel_flag(prep.cancel, |cancel| {
        heronite_minecraft::prepare::prepare_instance(
            &root,
            &spec.instance,
            spec.java_override.as_deref(),
            cancel,
            &mut stage_notice,
            &mut progress,
        )
    });
    if (prep.cancel)() {
        return Outcome::Cancelled;
    }
    let account = match spec.account.kind {
        heronite_minecraft::AccountKind::Offline => Ok(spec.account.clone()),
        _ => {
            let data_root = root.path().parent().unwrap_or_else(|| root.path());
            let prefs = MinecraftPrefs::load(&heronite_data::DataPaths::at(data_root));
            heronite_minecraft::msa::ensure_fresh(&root, &spec.account.id, &prefs.msa_client_id)
        }
    };
    let account = match account {
        Ok(account) => account,
        Err(e) => {
            return Outcome::Fail(Notice::warn(
                format!("Minecraft account refresh failed: {e}"),
                tr!("Could not sign in to the Minecraft account: {error}", error = e),
            ))
        }
    };
    if account.owns_game == Some(false) {
        return Outcome::Fail(Notice::warn(
            "this Microsoft account does not own Minecraft".to_string(),
            tr!("This Microsoft account does not own Minecraft: Java Edition. Buy the game or use an offline account."),
        ));
    }
    if account.kind == heronite_minecraft::AccountKind::Yggdrasil {
        let authlib = with_cancel_flag(prep.cancel, |cancel| heronite_minecraft::yggdrasil::ensure_authlib(&root, cancel, &mut |_| {}));
        if let Err(e) = authlib {
            return Outcome::Fail(Notice::warn(
                format!("authlib-injector download failed: {e}"),
                tr!("Could not download the account server launcher support: {error}", error = e),
            ));
        }
    }
    let prepared = match prepared {
        Ok(p) => p,
        Err(e) => {
            return Outcome::Fail(Notice::warn(
                format!("Minecraft preparation failed: {e}"),
                tr!("Could not prepare Minecraft: {error}", error = e),
            ))
        }
    };
    let quick_play = heronite_minecraft::launch::take_quick_play(&root, &spec.instance);
    let built = heronite_minecraft::launch::build(&root, &spec.instance, &prepared.version, &account, &prepared.java.binary, &quick_play);
    let launch = match built {
        Ok(l) => l,
        Err(e) => {
            return Outcome::Fail(Notice::warn(
                format!("Minecraft launch command failed: {e}"),
                tr!("Could not prepare Minecraft: {error}", error = e),
            ))
        }
    };
    let java = launch.java.to_string_lossy().into_owned();
    let mut program = java.clone();
    let mut args = launch.args;
    if let Some(wrapper) = spec.instance.wrapper_command.as_deref().map(str::trim).filter(|w| !w.is_empty()) {
        let mut parts = split_args_for(cfg!(windows), wrapper);
        if !parts.is_empty() {
            program = parts.remove(0);
            parts.push(java);
            parts.extend(args);
            args = parts;
        }
    }
    Outcome::Command(Command { program, args, env: launch.env.into_iter().collect(), cwd: Some(launch.cwd.to_string_lossy().into_owned()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_flags_follow_the_closure() {
        let flag = AtomicBool::new(false);
        with_cancel_flag(&|| true, |cancel| {
            for _ in 0..100 {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            flag.store(cancel.load(Ordering::Relaxed), Ordering::Relaxed);
        });
        assert!(flag.load(Ordering::Relaxed));
    }
}
