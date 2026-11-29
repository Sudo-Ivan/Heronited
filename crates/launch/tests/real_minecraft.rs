//! Opt-in Minecraft launch preparation against Mojang's and Adoptium's real
//! services. The Java process itself is fake: a real client needs a display.
//! Built only with `--features manual-tests`. Run with
//! `cargo test -p heronite-launch --features manual-tests --test real_minecraft -- --ignored --nocapture`.

use std::sync::mpsc::RecvTimeoutError;
use std::sync::Arc;
use std::time::{Duration, Instant};

use heronite_data::models::{GameInfo, InstallInfo, LocalGameMeta};
use heronite_data::DataPaths;
use heronite_launch::procs::FakeProcs;
use heronite_launch::runtime::FakeSpawner;
use heronite_launch::settings::GlobalSettings;
use heronite_launch::steam::SteamLocator;
use heronite_launch::{build_plan, LaunchEvent, LaunchOptions, LaunchRequest, Launcher, LauncherConfig, SystemProbe};
use heronite_minecraft::account::Accounts;
use heronite_minecraft::{Instance, Root};

#[test]
#[ignore = "downloads Minecraft and a Java runtime from the internet"]
fn the_latest_release_prepares_and_builds_its_java_command() {
    let dir = tempfile::tempdir().unwrap();
    let paths = DataPaths::at(dir.path().join("data"));
    let root = Root::default_for(&paths);
    let manifest = heronite_minecraft::versions::manifest(&root.cache_dir(), Duration::from_secs(60)).unwrap();
    let mc_version = manifest.latest.release.clone();
    println!("Minecraft {mc_version}");
    let instance = heronite_minecraft::instance::create(&root, &Instance::new("Live Test", &mc_version)).unwrap();
    let mut accounts = Accounts::default();
    accounts.add_offline("Steve").unwrap();
    accounts.save(&root).unwrap();

    let app_name = heronite_minecraft::collection::app_name(&instance.id);
    let game = GameInfo {
        runner: "sideload".into(),
        app_name: app_name.clone(),
        title: instance.name.clone(),
        is_installed: true,
        install: InstallInfo { install_path: Some(instance.game_dir(&root).to_string_lossy().into_owned()), ..Default::default() },
        ..Default::default()
    };
    let meta = LocalGameMeta {
        app_name: app_name.clone(),
        runner: "sideload".into(),
        source: heronite_data::minecraft::SOURCE.into(),
        launch_kind: heronite_data::minecraft::LAUNCH_KIND.into(),
        store_game_id: Some(instance.id.clone()),
        ..Default::default()
    };
    let ctx = heronite_launch::PlanContext::load(&paths);
    let plan = build_plan(&ctx, &SystemProbe, &game, Some(&meta), &LaunchOptions::default());
    assert!(plan.process().and_then(|p| p.prep.minecraft.as_ref()).is_some(), "{plan:?}");

    let (tx, rx) = std::sync::mpsc::channel();
    let fake = Arc::new(FakeSpawner::new());
    let steam = SteamLocator::detect(&GlobalSettings::default(), &SystemProbe);
    let config = LauncherConfig { poll_interval: Duration::from_millis(50), record: false, ..Default::default() };
    let launcher = Launcher::new(paths.clone(), steam, fake.clone(), Arc::new(FakeProcs::new()), config, tx);
    launcher.launch(LaunchRequest { app_name: app_name.clone(), runner: "sideload".into(), title: instance.name.clone(), plan }).unwrap();

    let deadline = Instant::now() + Duration::from_secs(8 * 60);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "Minecraft preparation timed out");
        match rx.recv_timeout(left.min(Duration::from_secs(1))) {
            Ok(LaunchEvent::Running { .. }) => break,
            Ok(LaunchEvent::Error { message, .. }) => panic!("launch failed: {message}"),
            Ok(LaunchEvent::Exited { exit, .. }) => panic!("the fake game exited before it was seen: {exit:?}"),
            Ok(LaunchEvent::Preparing { message, .. }) => println!("{message}"),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => panic!("launch events stopped"),
        }
    }

    let spawned = fake.spawned();
    let command = spawned.first().expect("the prepared Java command");
    println!("{} {}", command.program, command.args.join(" "));
    assert!(command.program.ends_with("bin/java") || command.program.ends_with("bin/java.exe"), "{}", command.program);
    assert!(command.args.iter().any(|a| a == "net.minecraft.client.main.Main"));
    assert!(command.args.windows(2).any(|w| w[0] == "--accessToken" && w[1] == "0"));
    assert!(!command.args.iter().any(|a| a.contains("${")), "unsubstituted placeholder: {:?}", command.args);
    let game_dir = instance.game_dir(&root).to_string_lossy().into_owned();
    assert_eq!(command.cwd.as_deref(), Some(game_dir.as_str()));

    fake.finish(0, 0);
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(LaunchEvent::Exited { exit, .. }) => {
                assert_eq!(exit.and_then(|e| e.code), Some(0));
                break;
            }
            Ok(LaunchEvent::Error { message, .. }) => panic!("launch failed after the fake exit: {message}"),
            Ok(_) => {}
            Err(RecvTimeoutError::Timeout) if Instant::now() < end => {}
            Err(e) => panic!("no exit event: {e:?}"),
        }
        assert!(Instant::now() < end, "no exit event");
    }
}
