//! Minecraft Java Edition instances: the plan carries what the launch
//! thread resolves and downloads before it writes the final Java command.

use std::path::PathBuf;

use heronite_data::minecraft::MinecraftPrefs;
use heronite_data::models::{GameInfo, LocalGameMeta};
use heronite_i18n::tr;
use heronite_minecraft::Root;

use crate::plan::{Command, LaunchPlan, MinecraftPrep, PrepSpec, ProcessPlan};
use crate::probe::Probe;

fn shell_command(line: &str, cwd: Option<String>) -> Command {
    if cfg!(windows) {
        Command { program: "cmd".into(), args: vec!["/C".into(), line.into()], cwd, ..Default::default() }
    } else {
        Command { program: "sh".into(), args: vec!["-c".into(), line.into()], cwd, ..Default::default() }
    }
}

/// The plan of a Minecraft instance. Its command is a placeholder: the real
/// Java path, classpath and arguments exist after `PrepSpec::minecraft` has
/// downloaded and resolved the version on the launch thread.
pub(crate) fn build(ctx: &crate::plan::PlanContext, _probe: &dyn Probe, game: &GameInfo, meta: &LocalGameMeta) -> LaunchPlan {
    let root_path = ctx.paths.root.join("minecraft");
    let root = Root::at(root_path.clone());
    let id = meta
        .store_game_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .or_else(|| heronite_minecraft::collection::instance_id(&meta.app_name))
        .unwrap_or_default();
    let instance = match heronite_minecraft::instance::load(&root, id) {
        Ok(instance) => instance,
        Err(e) => {
            log::warn!("Minecraft instance {id}: {e}");
            return LaunchPlan::Unavailable(tr!("The Minecraft instance of {title} was not found", title = game.title.clone()));
        }
    };
    let prefs = MinecraftPrefs::load(&ctx.paths);
    let account = match heronite_minecraft::prepare::account_for(&root, &instance, prefs.selected_account.as_deref()) {
        Ok(account) => account,
        Err(e) => {
            log::warn!("Minecraft account of {id}: {e}");
            return LaunchPlan::Unavailable(tr!("Add a Minecraft account before launching {title}", title = game.title.clone()));
        }
    };
    let java_override =
        instance.java_override.clone().or_else(|| prefs.default_java_override.as_deref().filter(|p| !p.is_empty()).map(PathBuf::from));
    let game_dir = instance.game_dir(&root).to_string_lossy().into_owned();
    let prep = MinecraftPrep {
        root: root_path,
        instance: instance.clone(),
        account,
        java_override,
        backup_before_launch: prefs.backup_worlds_before_launch,
        backup_after_exit: prefs.backup_worlds_after_exit,
        backup_keep: prefs.backup_keep,
    };
    LaunchPlan::Native(ProcessPlan {
        command: Command { cwd: Some(game_dir.clone()), ..Default::default() },
        create_dirs: vec![game_dir.clone()],
        before_script: instance
            .pre_launch_command
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .map(|c| shell_command(c, Some(game_dir.clone()))),
        after_script: instance.post_exit_command.as_deref().filter(|c| !c.trim().is_empty()).map(|c| shell_command(c, Some(game_dir))),
        notes: vec![format!("Minecraft instance {}", instance.id)],
        prep: PrepSpec { minecraft: Some(prep), ..Default::default() },
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_data::models::{GameInfo, InstallInfo};
    use heronite_minecraft::account::Accounts;
    use heronite_minecraft::Instance;

    fn fixture() -> (tempfile::TempDir, heronite_data::DataPaths, Root, Instance) {
        let dir = tempfile::tempdir().unwrap();
        let paths = heronite_data::DataPaths::at(dir.path());
        let root = Root::default_for(&paths);
        let mut instance = heronite_minecraft::Instance::new("Survival", "1.21.4");
        instance.pre_launch_command = Some("echo before".into());
        instance.post_exit_command = Some("echo after".into());
        let instance = heronite_minecraft::instance::create(&root, &instance).unwrap();
        (dir, paths, root, instance)
    }

    fn game_and_meta(instance: &Instance) -> (GameInfo, LocalGameMeta) {
        let game = GameInfo {
            runner: "sideload".into(),
            app_name: heronite_minecraft::collection::app_name(&instance.id),
            title: instance.name.clone(),
            is_installed: true,
            install: InstallInfo { install_path: Some("/games".into()), ..Default::default() },
            ..Default::default()
        };
        let meta = LocalGameMeta {
            app_name: game.app_name.clone(),
            runner: "sideload".into(),
            launch_kind: heronite_data::minecraft::LAUNCH_KIND.into(),
            store_game_id: Some(instance.id.clone()),
            ..Default::default()
        };
        (game, meta)
    }

    #[test]
    fn the_plan_carries_the_instance_account_and_scripts_for_preparation() {
        let (_dir, paths, root, instance) = fixture();
        let mut accounts = Accounts::default();
        let account = accounts.add_offline("Steve").unwrap();
        accounts.save(&root).unwrap();
        MinecraftPrefs::update(&paths, |prefs| {
            prefs.selected_account = Some(account.id.clone());
            prefs.default_java_override = Some("/opt/java/bin/java".into());
        })
        .unwrap();
        let ctx = crate::plan::PlanContext::load(&paths);
        let (game, meta) = game_and_meta(&instance);
        let plan = build(&ctx, &crate::probe::SystemProbe, &game, &meta);
        let process = plan.process().expect("a native process plan");
        assert!(process.command.program.is_empty(), "the Java command is written by preparation");
        assert_eq!(process.create_dirs, vec![instance.game_dir(&root).to_string_lossy().into_owned()]);
        assert!(process.before_script.is_some());
        assert!(process.after_script.is_some());
        let prep = process.prep.minecraft.as_ref().unwrap();
        assert_eq!(prep.instance.id, instance.id);
        assert_eq!(prep.account.username, "Steve");
        assert_eq!(prep.java_override.as_deref(), Some(std::path::Path::new("/opt/java/bin/java")));
        assert_eq!(prep.root, root.path());
    }

    #[test]
    fn missing_instances_and_accounts_are_unavailable() {
        let (_dir, paths, _root, instance) = fixture();
        let ctx = crate::plan::PlanContext::load(&paths);
        let (game, mut meta) = game_and_meta(&instance);
        meta.store_game_id = Some("missing".into());
        assert!(matches!(build(&ctx, &crate::probe::SystemProbe, &game, &meta), LaunchPlan::Unavailable(_)));

        let (game, meta) = game_and_meta(&instance);
        assert!(matches!(build(&ctx, &crate::probe::SystemProbe, &game, &meta), LaunchPlan::Unavailable(_)));
    }
}
