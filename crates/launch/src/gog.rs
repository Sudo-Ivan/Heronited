//! GOG games. Windows builds run their primary play task (from the
//! `goggame-<id>.info` file GOG puts in the install folder): as they are on
//! Windows, through Wine/Proton on Linux. Linux builds start the `start.sh`
//! of their folder. A build this system cannot run is unavailable
//! ([`crate::host::run_mode`]).
//!
//! On Windows the task is started directly rather than through `gogdl
//! launch`: gogdl would only read the same file and start the same program,
//! one process later, and the session follows the game's own process tree
//! (its job object) from the start.

use heronite_data::models::GameInfo;
use heronite_i18n::tr;
use serde_json::Value;

use crate::args::{split_args, split_args_for, split_windows_args};
use crate::env::join;
use crate::host::{run_mode, unavailable_reason, Os, RunMode};
use crate::legendary::{cached_umu_id, known_fixes_env, known_fixes_steps};
use crate::plan::{native_plan, windows_plan, CloudSaves, FirstLaunch, LaunchOptions, LaunchPlan, PlanContext, WineRuntime};
use crate::probe::Probe;
use crate::settings::GameSettings;
use crate::wine;

/// The task a GOG game starts with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayTask {
    /// Relative to the install folder, `/`-separated.
    pub path: String,
    pub arguments: String,
    /// Relative to the install folder; `None` = the install folder.
    pub working_dir: Option<String>,
}

/// `<install>/goggame-<id>.info`.
pub fn info_file(install_path: &str, app_name: &str) -> String {
    under(install_path, &format!("goggame-{app_name}.info"))
}

/// `rel` (`/`-separated) below the folder `base`: lexically joined on Linux
/// ([`join`]), a Windows path with `\` on Windows (`join` drops drive letters).
fn under(base: &str, rel: &str) -> String {
    if cfg!(windows) {
        let mut path = std::path::PathBuf::from(base);
        path.extend(rel.split(['/', '\\']).filter(|p| !p.is_empty() && *p != "."));
        path.to_string_lossy().into_owned()
    } else {
        join(base, rel)
    }
}

/// The primary file task of a `goggame-<id>.info` (else the first file task
/// of the `game` category).
pub fn primary_task(info_text: &str) -> Option<PlayTask> {
    let doc: Value = serde_json::from_str(info_text).ok()?;
    let tasks = doc.get("playTasks")?.as_array()?;
    let is_file = |t: &&Value| t.get("type").and_then(Value::as_str).is_none_or(|k| k == "FileTask") && t.get("path").is_some();
    let task = tasks
        .iter()
        .filter(is_file)
        .find(|t| t.get("isPrimary").and_then(Value::as_bool) == Some(true))
        .or_else(|| tasks.iter().filter(is_file).find(|t| t.get("category").and_then(Value::as_str) == Some("game")))?;
    let text = |k: &str| task.get(k).and_then(Value::as_str).map(|s| s.replace('\\', "/"));
    // Windows reads the arguments as they are written (backslashes in paths);
    // Wine gets them with `/`.
    let arguments = if cfg!(windows) { task.get("arguments").and_then(Value::as_str).map(str::to_string) } else { text("arguments") };
    Some(PlayTask {
        path: text("path").filter(|p| !p.is_empty())?,
        arguments: arguments.unwrap_or_default(),
        working_dir: text("workingDir").filter(|d| !d.is_empty()),
    })
}

/// `rel` under `base`; when that exact path is missing, the same path
/// matched case-insensitively on disk (GOG's tasks and the files often
/// differ in case).
fn resolve(probe: &dyn Probe, base: &str, rel: &str) -> String {
    let exact = under(base, rel);
    if probe.exists(&exact) {
        return exact;
    }
    let mut dir = std::path::PathBuf::from(base);
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        let found = std::fs::read_dir(&dir)
            .ok()
            .and_then(|entries| entries.flatten().map(|e| e.file_name()).find(|n| n.to_string_lossy().eq_ignore_ascii_case(part)));
        match found {
            Some(name) => dir.push(name),
            None => return exact,
        }
    }
    dir.to_string_lossy().into_owned()
}

/// The Linux build's platform name in `installed.json`.
fn is_linux(game: &GameInfo) -> bool {
    game.install.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("linux"))
}

/// The play task of a Windows build: program, arguments and working folder.
fn play_task(
    probe: &dyn Probe,
    install_path: &str,
    app: &str,
    windows: bool,
    wine_prefix: Option<&str>,
) -> Result<(String, Vec<String>, String), String> {
    let info = info_file(install_path, app);
    let Some(task) = probe.read_head(&info, 4 << 20).and_then(|b| primary_task(&String::from_utf8_lossy(&b))) else {
        return Err(tr!("The game's launch information was not found: {path}", path = info));
    };
    let mut exe = resolve(probe, install_path, &task.path);
    let mut arguments = task.arguments.clone();
    let working_dir = task.working_dir.clone();
    let mut shortcut_cwd = None;
    if exe.to_ascii_lowercase().ends_with(".lnk") && probe.exists(&exe) {
        let Some(bytes) = probe.read_head(&exe, 1 << 20) else {
            return Err(tr!("The game's shortcut could not be read: {path}", path = exe));
        };
        let Some(link) = parse_lnk(&bytes) else {
            return Err(tr!("The game's shortcut could not be read: {path}", path = exe));
        };
        exe = windows_target_to_host(&link.target, wine_prefix).unwrap_or(link.target);
        if !link.arguments.is_empty() {
            arguments = if arguments.is_empty() { link.arguments } else { format!("{arguments} {}", link.arguments) };
        }
        if working_dir.is_none() {
            shortcut_cwd = link.working_dir.and_then(|d| windows_target_to_host(&d, wine_prefix).or(Some(d)));
        }
    }
    if !probe.exists(&exe) {
        return Err(tr!("The game's executable was not found: {path}", path = exe));
    }
    let cwd = shortcut_cwd
        .or_else(|| working_dir.as_deref().map(|d| resolve(probe, install_path, d)))
        .unwrap_or_else(|| install_path.to_string());
    let args = if windows { split_windows_args(&arguments) } else { split_args(&arguments) };
    Ok((exe, args, cwd))
}

/// The target, arguments and working folder of a Windows `.lnk`, read without
/// the shell. Only the local-base-path form installers write is understood.
struct Lnk {
    target: String,
    arguments: String,
    working_dir: Option<String>,
}

fn parse_lnk(bytes: &[u8]) -> Option<Lnk> {
    let u16le = |at: usize| bytes.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32le = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if bytes.len() < 0x4c || u32le(0) != Some(0x4c) {
        return None;
    }
    let flags = u32le(0x14)?;
    let mut at = 0x4c;
    if flags & 1 != 0 {
        at += 2 + u16le(at)? as usize;
    }
    let mut target = String::new();
    let mut link_info_end = at;
    if flags & 2 != 0 {
        let start = at;
        let size = u32le(start)? as usize;
        let header = u32le(start + 4)? as usize;
        if size < header || start.checked_add(size)? > bytes.len() {
            return None;
        }
        let info_flags = u32le(start + 8)?;
        if info_flags & 1 != 0 {
            let unicode = header >= 0x24 && flags & 0x80 != 0;
            let base_offset = if unicode { u32le(start + 28)? } else { u32le(start + 16)? };
            let base_at = start.checked_add(base_offset as usize)?;
            if unicode && base_offset != 0 {
                target = utf16z(&bytes[base_at..start + size]);
            } else if base_offset != 0 {
                target = ansi_z(&bytes[base_at..start + size]);
            }
        }
        link_info_end = start + size;
    }
    if target.is_empty() {
        return None;
    }
    at = link_info_end;
    let unicode = flags & 0x80 != 0;
    let mut string_data = |present: u32| -> Option<String> {
        if flags & present == 0 {
            return Some(String::new());
        }
        let chars = u16le(at)? as usize;
        at += 2;
        let len = chars * if unicode { 2 } else { 1 };
        let raw = bytes.get(at..at + len)?;
        at += len;
        Some(if unicode {
            String::from_utf16_lossy(&utf16_units(raw).collect::<Vec<_>>())
        } else {
            raw.iter().map(|&c| if c.is_ascii() { c as char } else { '?' }).collect()
        })
    };
    // NAME_STRING, RELATIVE_PATH_STRING and WORKING_DIR_STRING come before
    // COMMAND_LINE_ARGUMENTS in Shell Link string data.
    let _name = string_data(0x4)?;
    let _relative = string_data(0x10)?;
    let working = string_data(0x20).filter(|s| !s.is_empty());
    let arguments = string_data(0x40)?;
    Some(Lnk { target, arguments, working_dir: working })
}

fn utf16_units(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    (0..bytes.len() / 2).map(|i| u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]))
}

fn ansi_z(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    bytes[..end].iter().map(|&c| if c.is_ascii() { c as char } else { '?' }).collect()
}

fn utf16z(bytes: &[u8]) -> String {
    let units: Vec<u16> = utf16_units(bytes).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&units)
}

/// A Windows target as the host path Wine uses for it. `Z:` is the host root;
/// other drives are read from the prefix's `dosdevices` when possible.
fn windows_target_to_host(target: &str, wine_prefix: Option<&str>) -> Option<String> {
    if cfg!(windows) {
        return Some(target.to_string());
    }
    let t = target.replace('\\', "/");
    let drive = t.as_bytes();
    if drive.len() < 3 || drive[1] != b':' || drive[2] != b'/' {
        return Some(t);
    }
    let letter = (drive[0] as char).to_ascii_lowercase();
    let rest = t[2..].trim_start_matches('/').to_string();
    if letter == 'z' {
        return Some(format!("/{rest}"));
    }
    let prefix = wine_prefix?;
    for devices in [format!("{prefix}/pfx/dosdevices"), format!("{prefix}/dosdevices")] {
        let link = std::path::Path::new(&devices).join(format!("{letter}:"));
        if let Ok(root) = std::fs::read_link(&link) {
            return Some(root.join(rest).to_string_lossy().into_owned());
        }
    }
    None
}

/// A Windows build on Windows: its play task started as it is, from its
/// working folder, like a game added by hand. Cloud saves around the launch
/// and the store's setup the first time (redistributables, install scripts)
/// still apply; Wine's known fixes do not.
fn native_windows(
    probe: &dyn Probe,
    game: &GameInfo,
    settings: &GameSettings,
    install_path: &str,
    override_exe: Option<String>,
    extra: Vec<String>,
) -> LaunchPlan {
    let app = game.app_name.as_str();
    let (exe, mut args, cwd) = match override_exe {
        Some(exe) => (exe, Vec::new(), None),
        None => match play_task(probe, install_path, app, true, None) {
            Ok((exe, args, cwd)) => (exe, args, Some(cwd)),
            Err(why) => return LaunchPlan::Unavailable(why),
        },
    };
    args.extend(extra);
    let mut plan = windows_plan(probe, game, settings, &exe, args, "gog");
    if let LaunchPlan::Native(process) = &mut plan {
        if let Some(cwd) = cwd.filter(|c| probe.exists(c)) {
            process.command.cwd = Some(cwd);
        }
        if settings.auto_sync_saves {
            process.prep.cloud_saves = Some(CloudSaves::new("gog", ""));
        }
        process.prep.first_launch = Some(FirstLaunch {
            runner: "gog".into(),
            app_name: app.to_string(),
            install_path: install_path.to_string(),
            platform: game.install.platform.clone().unwrap_or_default(),
            ..Default::default()
        });
        process.prep.galaxy = true;
    }
    plan
}

pub fn build(ctx: &PlanContext, probe: &dyn Probe, game: &GameInfo, settings: &GameSettings, opts: &LaunchOptions) -> LaunchPlan {
    let app = game.app_name.as_str();
    if !game.is_installed {
        return LaunchPlan::Unavailable(tr!("This GOG game is not installed").into());
    }
    let install_path = game.install.install_path.as_deref().unwrap_or("");
    if install_path.is_empty() || !probe.exists(install_path) {
        return LaunchPlan::Unavailable(tr!("Install folder not found: {install_path}", install_path));
    }
    let override_exe =
        opts.alt_exe.clone().filter(|e| !e.is_empty()).or_else(|| Some(settings.target_exe.clone()).filter(|e| !e.is_empty()));

    let os = if is_linux(game) { Os::Linux } else { Os::from_name(game.install.platform.as_deref().unwrap_or("")).unwrap_or(Os::Windows) };
    let mut extra = split_args_for(os != Os::Linux, &settings.launcher_args);
    extra.extend(opts.extra_args.iter().cloned());
    match (run_mode(os), os) {
        (RunMode::Unavailable, _) => return LaunchPlan::Unavailable(unavailable_reason(os)),
        (RunMode::Native, Os::Linux) => {
            let exe = override_exe.unwrap_or_else(|| join(install_path, "start.sh"));
            return native_plan(ctx, probe, game, settings, &exe, extra, "gog");
        }
        (RunMode::Native, _) => return native_windows(probe, game, settings, install_path, override_exe, extra),
        (RunMode::Wine, _) => {}
    }

    let (exe, mut args, cwd) = match override_exe {
        Some(exe) => {
            let cwd = crate::emulators::node_dirname(&exe);
            (exe, Vec::new(), cwd)
        }
        None => match play_task(probe, install_path, app, false, Some(&settings.wine_prefix)) {
            Ok(task) => task,
            Err(why) => return LaunchPlan::Unavailable(why),
        },
    };
    args.extend(extra);

    let mut plan = wine::build_wine_plan(ctx, probe, game, settings, &exe, &args);
    if let LaunchPlan::Wine { process, runtime, .. } = &mut plan {
        process.command.cwd = Some(cwd);
        process.command.env.extend(known_fixes_env(ctx, "gog", app));
        if *runtime == WineRuntime::Umu {
            if let Some(id) = cached_umu_id(ctx, "gog", app) {
                process.command.env.insert("GAMEID".into(), id);
            }
        }
        // GOG keeps the saves itself (its own locations): synced around the
        // launch when `autoSyncSaves` is on.
        if settings.auto_sync_saves {
            process.prep.cloud_saves = Some(CloudSaves::new("gog", ""));
        }
        // A game in a sandbox without the network cannot reach Comet.
        process.prep.galaxy = !settings.sandbox.enabled || settings.sandbox.network;
        // Redistributables, the game's install scripts and known fixes: once per game and prefix.
        let (winetricks, run_in_prefix) = known_fixes_steps(ctx, "gog", app);
        process.prep.first_launch = Some(FirstLaunch {
            runner: "gog".into(),
            app_name: app.to_string(),
            install_path: install_path.to_string(),
            platform: game.install.platform.clone().unwrap_or_default(),
            winetricks,
            run_in_prefix,
            ..Default::default()
        });
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = r#"{
        "gameId": "1207658924", "name": "Game",
        "playTasks": [
            {"category": "document", "type": "FileTask", "path": "manual.pdf", "name": "Manual"},
            {"category": "game", "isPrimary": true, "type": "FileTask", "path": "Bin\\Game.exe",
             "arguments": "-nolauncher -data \"C:\\x\"", "workingDir": "Bin", "name": "Game"},
            {"category": "launcher", "type": "URLTask", "link": "https://gog.com"}
        ]}"#;

    #[test]
    fn the_primary_task_is_picked() {
        let t = primary_task(INFO).unwrap();
        assert_eq!(t.path, "Bin/Game.exe");
        assert_eq!(t.working_dir.as_deref(), Some("Bin"));
        if cfg!(windows) {
            assert_eq!(split_windows_args(&t.arguments), ["-nolauncher", "-data", r"C:\x"]);
        } else {
            assert_eq!(split_args(&t.arguments), ["-nolauncher", "-data", "C:/x"]);
        }
    }

    #[test]
    fn without_a_primary_task_the_game_task_is_used() {
        let info = r#"{"playTasks": [{"category": "document", "path": "a.pdf"}, {"category": "game", "path": "Game.exe"}]}"#;
        let t = primary_task(info).unwrap();
        assert_eq!((t.path.as_str(), t.working_dir), ("Game.exe", None));
        assert!(primary_task(r#"{"playTasks": []}"#).is_none());
        assert!(primary_task("not json").is_none());
    }

    #[test]
    fn paths_resolve_case_insensitively_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("BIN")).unwrap();
        std::fs::write(dir.path().join("BIN/game.EXE"), "").unwrap();
        let base = dir.path().to_str().unwrap();
        let probe = crate::probe::SystemProbe;
        // Windows' own folders do not mind the case.
        let found = if cfg!(windows) { "Bin/Game.exe" } else { "BIN/game.EXE" };
        assert_eq!(resolve(&probe, base, "Bin/Game.exe"), under(base, found));
        assert_eq!(resolve(&probe, base, "Other/Game.exe"), under(base, "Other/Game.exe"));
    }

    #[cfg(unix)]
    fn lnk_bytes(target: &str, working: &str, arguments: &str) -> Vec<u8> {
        fn wide(text: &str) -> Vec<u8> {
            text.encode_utf16().flat_map(u16::to_le_bytes).collect()
        }
        let mut out = vec![0u8; 0x4c];
        out[..4].copy_from_slice(&0x4cu32.to_le_bytes());
        // HasLinkInfo | HasWorkingDir | HasArguments | IsUnicode.
        out[0x14..0x18].copy_from_slice(&0xe2u32.to_le_bytes());
        let target = wide(target);
        let header = 0x24usize;
        let suffix_at = header;
        let target_at = suffix_at + 1;
        let size = target_at + target.len() + 2;
        let mut info = vec![0u8; size];
        info[0..4].copy_from_slice(&(size as u32).to_le_bytes());
        info[4..8].copy_from_slice(&(header as u32).to_le_bytes());
        info[8..12].copy_from_slice(&1u32.to_le_bytes());
        info[24..28].copy_from_slice(&(suffix_at as u32).to_le_bytes());
        info[28..32].copy_from_slice(&(target_at as u32).to_le_bytes());
        info[target_at..target_at + target.len()].copy_from_slice(&target);
        out.extend(info);
        for text in [working, arguments] {
            let raw = wide(text);
            out.extend((text.chars().count() as u16).to_le_bytes());
            out.extend(raw);
        }
        out
    }

    #[cfg(unix)]
    #[test]
    fn shortcuts_resolve_to_their_windows_target() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().to_str().unwrap().replace('/', "\\");
        let target = format!(r"Z:{base}\bin\game.exe");
        let bytes = lnk_bytes(&target, &format!(r"Z:{base}"), "-fast");
        let link = parse_lnk(&bytes).unwrap();
        assert_eq!(link.target, target);
        assert_eq!(link.arguments, "-fast");
        assert_eq!(link.working_dir.as_deref(), Some(format!(r"Z:{base}").as_str()));
        assert_eq!(windows_target_to_host(&link.target, None).unwrap(), format!("{}/bin/game.exe", dir.path().display()));

        let host_game = dir.path().join("bin/game.exe");
        let shortcut = dir.path().join("Launch Game.lnk");
        let probe = crate::probe::FakeProbe::new("/home/u")
            .with_path(dir.path().to_str().unwrap())
            .with_path(&host_game.to_string_lossy())
            .with_path(&shortcut.to_string_lossy())
            .with_file(&shortcut.to_string_lossy(), &bytes)
            .with_file(
                &dir.path().join("goggame-42.info").to_string_lossy(),
                br#"{"playTasks":[{"category":"game","isPrimary":true,"type":"FileTask","path":"Launch Game.lnk"}]}"#,
            );
        let (exe, args, cwd) = play_task(&probe, dir.path().to_str().unwrap(), "42", false, Some("/pfx")).unwrap();
        assert_eq!(exe, host_game.to_string_lossy());
        assert_eq!(args, ["-fast"]);
        assert_eq!(cwd, dir.path().to_string_lossy());
    }

    #[test]
    fn a_missing_primary_executable_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let probe = crate::probe::FakeProbe::new("/home/u").with_path(dir.path().to_str().unwrap()).with_file(
            &dir.path().join("goggame-42.info").to_string_lossy(),
            br#"{"playTasks":[{"category":"game","isPrimary":true,"type":"FileTask","path":"missing.exe"}]}"#,
        );
        let err = play_task(&probe, dir.path().to_str().unwrap(), "42", false, Some("/pfx")).unwrap_err();
        assert!(err.contains("missing.exe"), "{err}");
    }

    // Wine and its prefix are Linux's.
    #[cfg(unix)]
    #[test]
    fn a_windows_build_gets_the_users_arguments_the_windows_way() {
        use crate::plan::build_plan_with_settings;
        use crate::probe::FakeProbe;
        use heronite_data::models::InstallInfo;
        let umu = "/hr/tools/runtimes/umu/umu_run.py";
        let info = br#"{"playTasks": [{"category": "game", "isPrimary": true, "type": "FileTask", "path": "game.exe"}]}"#;
        let probe = FakeProbe::new("/home/u")
            .with_path("/games/gog")
            .with_path("/games/gog/game.exe")
            .with_path("/p/GE/proton")
            .with_path(umu)
            .with_path("/pfx")
            .with_file("/games/gog/goggame-42.info", info);
        let game = GameInfo {
            runner: "gog".into(),
            app_name: "42".into(),
            title: "Game".into(),
            is_installed: true,
            install: InstallInfo { install_path: Some("/games/gog".into()), platform: Some("windows".into()), ..Default::default() },
            ..Default::default()
        };
        let wine = serde_json::json!({
            "wineVersion": {"bin": "/p/GE/proton", "name": "GE-Proton9", "type": "proton"}, "winePrefix": "/pfx",
            "launcherArgs": r"-userdir C:\Users\me\saves -x 'a b' --path /home/u/My\ Games"
        });
        let settings = GameSettings::from_map(wine.as_object().unwrap(), "/home/u");
        let ctx = PlanContext::load(&heronite_data::DataPaths::at("/hr"));
        let plan = build_plan_with_settings(&ctx, &probe, &game, None, &settings, &Default::default());
        let crate::plan::LaunchPlan::Wine { process, .. } = plan else { panic!("{plan:?}") };
        let expected = ["-userdir", r"C:\Users\me\saves", "-x", "a b", "--path", r"/home/u/My\", "Games"];
        assert!(process.command.args.ends_with(&expected.map(String::from)), "{:?}", process.command.args);
        assert!(process.prep.galaxy, "Comet runs beside it");

        // In a sandbox without the network the game cannot reach Comet.
        let mut sandboxed = wine.clone();
        sandboxed["heroniteSandbox"] = serde_json::json!({"enabled": true});
        let settings = GameSettings::from_map(sandboxed.as_object().unwrap(), "/home/u");
        let probe = probe.with_bwrap((0, 9, 0));
        let plan = build_plan_with_settings(&ctx, &probe, &game, None, &settings, &Default::default());
        assert!(!plan.process().unwrap_or_else(|| panic!("{plan:?}")).prep.galaxy, "{plan:?}");
        sandboxed["heroniteSandbox"] = serde_json::json!({"enabled": true, "network": true});
        let settings = GameSettings::from_map(sandboxed.as_object().unwrap(), "/home/u");
        let plan = build_plan_with_settings(&ctx, &probe, &game, None, &settings, &Default::default());
        assert!(plan.process().unwrap().prep.galaxy, "{plan:?}");
    }

    #[cfg(windows)]
    mod windows {
        use super::*;
        use crate::plan::build_plan_with_settings;
        use crate::probe::FakeProbe;
        use heronite_data::models::InstallInfo;

        fn game(platform: &str) -> GameInfo {
            GameInfo {
                runner: "gog".into(),
                app_name: "42".into(),
                title: "The Game".into(),
                is_installed: true,
                install: InstallInfo {
                    install_path: Some(r"C:\Games\The Game".into()),
                    platform: Some(platform.into()),
                    ..Default::default()
                },
                ..Default::default()
            }
        }

        fn ctx() -> PlanContext {
            PlanContext::load(&heronite_data::DataPaths::at(r"C:\hr"))
        }

        const TASK: &[u8] = br#"{"playTasks": [{"category": "game", "isPrimary": true, "type": "FileTask", "path": "bin\\game.exe",
            "arguments": "-data \"C:\\Games\\The Game\\data\" -x", "workingDir": "bin"}]}"#;

        fn probe() -> FakeProbe {
            FakeProbe::new(r"C:\Users\u")
                .with_path(r"C:\Games\The Game")
                .with_path(r"C:\Games\The Game\bin")
                .with_path(r"C:\Games\The Game\bin\game.exe")
                .with_file(r"C:\Games\The Game\goggame-42.info", TASK)
        }

        #[test]
        fn windows_builds_run_their_play_task_natively() {
            let settings = GameSettings { launcher_args: "-windowed".into(), ..Default::default() };
            let plan = build_plan_with_settings(&ctx(), &probe(), &game("windows"), None, &settings, &Default::default());
            let LaunchPlan::Native(p) = plan else { panic!("{plan:?}") };
            assert_eq!(p.command.program, r"C:\Games\The Game\bin\game.exe");
            assert_eq!(p.command.args, ["-data", r"C:\Games\The Game\data", "-x", "-windowed"]);
            assert_eq!(p.command.cwd.as_deref(), Some(r"C:\Games\The Game\bin"));
            assert_eq!(p.command.env.get("HEROIC_APP_SOURCE").map(String::as_str), Some("gog"), "{:?}", p.command.env);
            assert_eq!(p.stop.kill_patterns, ["game.exe"]);
            assert_eq!(p.prep.cloud_saves, None);
            assert!(p.prep.wine.is_none());
            let first = p.prep.first_launch.expect("the store setup");
            assert_eq!((first.runner.as_str(), first.app_name.as_str(), first.install_path.as_str()), ("gog", "42", r"C:\Games\The Game"));
            assert!(first.winetricks.is_empty() && first.run_in_prefix.is_empty());
            assert!(p.prep.galaxy, "Comet runs beside it");

            let sync = GameSettings { auto_sync_saves: true, ..Default::default() };
            let plan = build_plan_with_settings(&ctx(), &probe(), &game("windows"), None, &sync, &Default::default());
            assert_eq!(plan.process().unwrap().prep.cloud_saves, Some(CloudSaves::new("gog", "")));
        }

        #[test]
        fn another_program_can_be_picked_and_missing_files_say_so() {
            let settings = GameSettings { target_exe: r"C:\Games\The Game\tools\editor.exe".into(), ..Default::default() };
            let probe = probe().with_path(r"C:\Games\The Game\tools\editor.exe");
            let plan = build_plan_with_settings(&ctx(), &probe, &game("windows"), None, &settings, &Default::default());
            let p = plan.process().unwrap();
            assert_eq!(p.command.program, r"C:\Games\The Game\tools\editor.exe");
            assert_eq!(p.command.cwd.as_deref(), Some(r"C:\Games\The Game\tools"));

            let bare = FakeProbe::new(r"C:\Users\u").with_path(r"C:\Games\The Game");
            let plan = build_plan_with_settings(&ctx(), &bare, &game("windows"), None, &GameSettings::default(), &Default::default());
            assert!(plan.unavailable_reason().unwrap().contains(r"C:\Games\The Game\goggame-42.info"), "{plan:?}");
        }

        #[test]
        fn linux_and_mac_builds_do_not_run_on_windows() {
            for platform in ["linux", "osx"] {
                let plan = build_plan_with_settings(&ctx(), &probe(), &game(platform), None, &GameSettings::default(), &Default::default());
                assert!(plan.unavailable_reason().is_some(), "{platform}: {plan:?}");
            }
            assert_eq!(info_file(r"C:\Games\G", "7"), r"C:\Games\G\goggame-7.info");
        }
    }
}
