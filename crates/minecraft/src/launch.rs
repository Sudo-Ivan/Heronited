//! The command line and environment of one launch.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::account::Account;
use crate::install::library_file;
use crate::instance::Instance;
use crate::versions::{Argument, VersionJson};
use crate::Root;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub java: PathBuf,
    pub cwd: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum QuickPlay {
    #[default]
    None,
    Server {
        address: String,
        port: u16,
    },
    Singleplayer(String),
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuickPlayFile {
    #[serde(default)]
    world: Option<String>,
    #[serde(default)]
    server: Option<String>,
    #[serde(default)]
    port: Option<u16>,
}

fn quick_play_path(root: &crate::Root, instance: &crate::Instance) -> std::path::PathBuf {
    root.instance_dir(&instance.id).join("quickplay.json")
}

/// Requests one quick-play launch. The launch preparation consumes the file,
/// so ordinary later launches are unaffected.
pub fn request_quick_play(root: &crate::Root, instance: &crate::Instance, quick: &QuickPlay) -> Result<(), String> {
    let file = match quick {
        QuickPlay::Singleplayer(world) => QuickPlayFile { world: Some(world.clone()), server: None, port: None },
        QuickPlay::Server { address, port } => QuickPlayFile { world: None, server: Some(address.clone()), port: Some(*port) },
        QuickPlay::None => return Ok(()),
    };
    let path = quick_play_path(root, instance);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
    }
    let bytes = serde_json::to_vec(&file).map_err(|e| e.to_string())?;
    heronite_data::temps::write_atomic(&path, &bytes, None).map_err(|e| e.to_string())
}

/// Reads and removes a pending quick-play request.
pub fn take_quick_play(root: &crate::Root, instance: &crate::Instance) -> QuickPlay {
    let path = quick_play_path(root, instance);
    let Ok(bytes) = std::fs::read(&path) else { return QuickPlay::None };
    let _ = std::fs::remove_file(&path);
    let file: QuickPlayFile = match serde_json::from_slice(&bytes) {
        Ok(file) => file,
        Err(e) => {
            log::warn!("invalid Minecraft quick-play file {}: {e}", path.display());
            return QuickPlay::None;
        }
    };
    if let Some(world) = file.world.filter(|world| !world.trim().is_empty()) {
        return QuickPlay::Singleplayer(world);
    }
    if let Some(server) = file.server.filter(|server| !server.trim().is_empty()) {
        let (host, parsed) = server
            .rsplit_once(':')
            .and_then(|(host, port)| port.parse::<u16>().ok().map(|port| (host, port)))
            .unwrap_or((server.as_str(), 25565));
        return QuickPlay::Server { address: host.trim_matches(['[', ']']).to_string(), port: file.port.unwrap_or(parsed) };
    }
    QuickPlay::None
}

fn classpath_separator() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}

/// Quick play exists in 1.20.2 and later in practice; treating all 1.20+ as
/// capable keeps old-era fallback simple and matches the current arguments.
pub fn supports_quick_play(mc_version: &str) -> bool {
    let mut parts = mc_version.split('.');
    parts.next() == Some("1") && parts.next().and_then(|p| p.parse::<u32>().ok()).is_some_and(|minor| minor >= 20)
}

pub(crate) fn maven_path(name: &str) -> Option<String> {
    let mut parts = name.split(':');
    let group = parts.next()?;
    let artifact = parts.next()?;
    let version = parts.next()?;
    let classifier = parts.next();
    let file = match classifier {
        Some(c) => format!("{artifact}-{version}-{c}.jar"),
        None => format!("{artifact}-{version}.jar"),
    };
    Some(format!("{}/{artifact}/{version}/{file}", group.replace('.', "/")))
}

/// The classpath libraries rules allow, without native jars, plus the client jar last.
pub fn classpath(root: &Root, version: &VersionJson) -> Vec<PathBuf> {
    let features = HashSet::new();
    let mut out = Vec::new();
    for lib in version.libraries.iter().filter(|l| l.allowed(&features) && !l.is_native()) {
        if let Some(artifact) = lib.downloads.artifact.as_ref().filter(|a| !a.path.is_empty()) {
            out.push(library_file(root, artifact));
        } else if let Some(path) = maven_path(&lib.name) {
            out.push(root.libraries_dir().join(path));
        }
    }
    out.push(root.versions_dir().join(&version.id).join(format!("{}.jar", version.id)));
    out
}

struct Values<'a> {
    root: &'a Root,
    instance: &'a Instance,
    version: &'a VersionJson,
    account: &'a Account,
    classpath: &'a str,
    game_dir: &'a Path,
    quick: &'a QuickPlay,
}

impl Values<'_> {
    fn get(&self, key: &str) -> Option<String> {
        let uuid = self.account.uuid.replace('-', "");
        let token = self.account.access_token.clone().unwrap_or_else(|| "0".into());
        let quick_name = match self.quick {
            QuickPlay::Singleplayer(world) => Some(world.clone()),
            _ => None,
        };
        let quick_server = match self.quick {
            QuickPlay::Server { address, port } => Some(format!("{address}:{port}")),
            _ => None,
        };
        match key {
            "auth_player_name" => Some(self.account.username.clone()),
            "auth_uuid" => Some(uuid),
            "auth_access_token" | "auth_session" => Some(token),
            "version_name" => Some(self.version.id.clone()),
            "game_directory" => Some(self.game_dir.to_string_lossy().into_owned()),
            "assets_root" | "game_assets" => Some(self.root.assets_dir().to_string_lossy().into_owned()),
            "assets_index_name" => Some(self.version.asset_index.as_ref().map(|a| a.id.clone()).unwrap_or_default()),
            "user_type" => Some(if self.account.user_type.is_empty() { "legacy".into() } else { self.account.user_type.clone() }),
            "version_type" => Some(format!("{:?}", self.version.kind).to_lowercase()),
            "launcher_name" => Some("Heronited".into()),
            "launcher_version" => Some(env!("CARGO_PKG_VERSION").into()),
            "classpath" => Some(self.classpath.to_string()),
            "natives_directory" => Some(self.root.natives_dir(&self.version.id).to_string_lossy().into_owned()),
            "resolution_width" => self.instance.window_size.map(|(w, _)| w.to_string()),
            "resolution_height" => self.instance.window_size.map(|(_, h)| h.to_string()),
            "clientid" => Some(String::new()),
            "auth_xuid" => Some(self.account.xuid.clone().unwrap_or_else(|| "0".into())),
            "quickPlaySingleplayer" => quick_name,
            "quickPlayMultiplayer" => quick_server,
            "quickPlayRealms" => None,
            "path" => {
                Some(self.root.assets_dir().join("log_configs").join(&self.version.logging.client.file.id).to_string_lossy().into_owned())
            }
            _ => None,
        }
    }
}

/// Substitutes Minecraft's `${name}` placeholders. Unknown quick-play values
/// remove the token, so the flags are absent when quick play was not asked.
fn substitute(text: &str, values: &Values<'_>) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            return Some(out);
        };
        let key = &after[..end];
        let Some(value) = values.get(key) else {
            if key.starts_with("quickPlay") || key.starts_with("resolution_") {
                return None;
            }
            out.push_str(&rest[start..end + start + 3]);
            rest = &after[end + 1..];
            continue;
        };
        out.push_str(&value);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Some(out)
}

fn expand_arguments(arguments: &[Argument], features: &HashSet<String>, values: &Values<'_>) -> Vec<String> {
    let mut out = Vec::new();
    for argument in arguments {
        let raw = argument.values(features);
        let mut substituted = Vec::new();
        let mut drop_group = false;
        for token in raw {
            match substitute(&token, values) {
                Some(token) => substituted.push(token),
                None if token.contains("${quickPlay") || token.contains("${resolution_") => {
                    drop_group = true;
                    break;
                }
                None => {}
            }
        }
        if !drop_group {
            out.extend(substituted);
        }
    }
    out
}

fn expand_legacy(text: &str, values: &Values<'_>) -> Vec<String> {
    text.split_whitespace().filter_map(|a| substitute(a, values)).collect()
}

/// Builds the launch command. It only arranges paths and strings: downloads,
/// account refresh and native extraction happen before this.
pub fn build(
    root: &Root,
    instance: &Instance,
    version: &VersionJson,
    account: &Account,
    java: &Path,
    quick: &QuickPlay,
) -> Result<LaunchSpec, String> {
    let game_dir = instance.game_dir(root);
    let classpath_list = classpath(root, version);
    let classpath = classpath_list.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join(&classpath_separator().to_string());
    let values = Values { root, instance, version, account, classpath: &classpath, game_dir: &game_dir, quick };
    let mut features = HashSet::new();
    if supports_quick_play(&version.id) {
        features.insert("has_quick_plays_support".to_string());
        match quick {
            QuickPlay::Singleplayer(_) => {
                features.insert("is_quick_play_singleplayer".to_string());
            }
            QuickPlay::Server { .. } => {
                features.insert("is_quick_play_multiplayer".to_string());
            }
            QuickPlay::None => {}
        }
    }
    if instance.window_size.is_some() {
        features.insert("has_custom_resolution".to_string());
    }

    let mut jvm = Vec::new();
    if account.kind == crate::AccountKind::Yggdrasil {
        if let Some(server) = account.server_url.as_deref() {
            jvm.push(crate::yggdrasil::javaagent_arg(root, server));
        }
    }
    if instance.min_memory_mb > 0 {
        jvm.push(format!("-Xms{}M", instance.min_memory_mb));
    }
    if instance.max_memory_mb > 0 {
        jvm.push(format!("-Xmx{}M", instance.max_memory_mb));
    }
    if !version.logging.client.argument.is_empty() && !version.logging.client.file.id.is_empty() {
        if let Some(arg) = substitute(&version.logging.client.argument, &values) {
            jvm.push(arg);
        }
    }
    jvm.extend(instance.extra_jvm_args.iter().cloned());
    if version.arguments.jvm.is_empty() {
        jvm.push(format!("-Djava.library.path={}", root.natives_dir(&version.id).display()));
        jvm.push("-cp".into());
        jvm.push(classpath.clone());
    } else {
        jvm.extend(expand_arguments(&version.arguments.jvm, &features, &values));
    }

    let mut game = if let Some(legacy) = &version.minecraft_arguments {
        expand_legacy(legacy, &values)
    } else {
        expand_arguments(&version.arguments.game, &features, &values)
    };
    match quick {
        QuickPlay::Server { address, port } if !supports_quick_play(&version.id) => {
            game.extend(["--server".into(), address.clone(), "--port".into(), port.to_string()]);
        }
        _ => {}
    }
    if instance.fullscreen {
        game.push("--fullscreen".into());
    }
    game.extend(instance.extra_game_args.iter().cloned());

    let mut args = jvm;
    args.push(version.main_class.clone());
    args.extend(game);
    Ok(LaunchSpec { java: java.to_path_buf(), cwd: game_dir, args, env: instance.env_vars.clone() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::VersionJson;

    fn fixture(name: &str) -> VersionJson {
        VersionJson::parse(&std::fs::read_to_string(format!("tests/fixtures/{name}")).unwrap()).unwrap()
    }

    fn instance() -> Instance {
        let mut i = Instance::new("Test", "1.21.4");
        i.id = "test".into();
        i.min_memory_mb = 512;
        i.max_memory_mb = 2048;
        i
    }

    #[test]
    fn modern_launch_args_substitute_exactly() {
        let root = Root::at("/mc");
        let version = fixture("modern.json");
        let account = Account::offline("Steve").unwrap();
        let spec = build(&root, &instance(), &version, &account, Path::new("/java/bin/java"), &QuickPlay::None).unwrap();
        let sep = classpath_separator();
        let path = |parts: &[&str]| parts.iter().fold(PathBuf::from("/mc"), |path, part| path.join(part)).to_string_lossy().into_owned();
        let classpath = format!(
            "{}{sep}{}",
            PathBuf::from("/mc").join("libraries").join("com/example/core/1.0/core-1.0.jar").to_string_lossy().into_owned(),
            path(&["versions", "1.21.4", "1.21.4.jar"])
        );
        assert_eq!(
            spec.args,
            vec![
                "-Xms512M",
                "-Xmx2048M",
                &format!("-Dlog4j.configurationFile={}", path(&["assets", "log_configs", "client-1.12.xml"])),
                &format!("-Djava.library.path={}", path(&["natives", "1.21.4"])),
                "-cp",
                &classpath,
                "net.minecraft.client.main.Main",
                "--username",
                "Steve",
            ]
        );
        assert_eq!(spec.cwd, PathBuf::from("/mc").join("instances").join("test").join("minecraft"));
    }

    #[test]
    fn yggdrasil_accounts_add_the_authlib_javaagent_before_the_game() {
        let root = Root::at("/mc");
        let version = fixture("modern.json");
        let mut account = Account::offline("Steve").unwrap();
        account.kind = crate::AccountKind::Yggdrasil;
        account.server_url = Some(crate::yggdrasil::ELY_API.into());
        account.user_type = "mojang".into();
        let spec = build(&root, &instance(), &version, &account, Path::new("/java/bin/java"), &QuickPlay::None).unwrap();
        assert_eq!(spec.args[0], crate::yggdrasil::javaagent_arg(&root, crate::yggdrasil::ELY_API));
        assert!(spec.args.iter().position(|a| a == "net.minecraft.client.main.Main").unwrap() > 0);
    }

    #[test]
    fn quick_play_request_is_consumed_once() {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::Root::at(tmp.path());
        let instance = crate::Instance::new("Test", "1.21.4");
        request_quick_play(&root, &instance, &QuickPlay::Singleplayer("world".into())).unwrap();
        assert_eq!(take_quick_play(&root, &instance), QuickPlay::Singleplayer("world".into()));
        assert_eq!(take_quick_play(&root, &instance), QuickPlay::None);
        request_quick_play(&root, &instance, &QuickPlay::Server { address: "example.org".into(), port: 25566 }).unwrap();
        assert_eq!(take_quick_play(&root, &instance), QuickPlay::Server { address: "example.org".into(), port: 25566 });
    }

    #[test]
    fn quick_play_singleplayer_is_present_when_asked() {
        let root = Root::at("/mc");
        let version = fixture("modern.json");
        let account = Account::offline("Steve").unwrap();
        let spec = build(&root, &instance(), &version, &account, Path::new("/java"), &QuickPlay::Singleplayer("World".into())).unwrap();
        assert!(spec.args.windows(2).any(|w| w == ["--quickPlaySingleplayer", "World"]));
    }

    #[test]
    fn legacy_launch_uses_session_and_default_jvm_args() {
        let root = Root::at("/mc");
        let version = fixture("legacy.json");
        let account = Account::offline("Steve").unwrap();
        let spec = build(&root, &instance(), &version, &account, Path::new("/java"), &QuickPlay::None).unwrap();
        let sep = classpath_separator();
        let path = |parts: &[&str]| parts.iter().fold(PathBuf::from("/mc"), |path, part| path.join(part)).to_string_lossy().into_owned();
        let classpath = format!(
            "{}{sep}{}",
            PathBuf::from("/mc").join("libraries").join("com/example/legacy/1.0/legacy-1.0.jar").to_string_lossy().into_owned(),
            path(&["versions", "1.7.10", "1.7.10.jar"])
        );
        assert_eq!(
            spec.args,
            vec![
                "-Xms512M",
                "-Xmx2048M",
                &format!("-Djava.library.path={}", path(&["natives", "1.7.10"])),
                "-cp",
                &classpath,
                "net.minecraft.client.main.Main",
                "--username",
                "Steve",
                "--session",
                "0",
                "--gameDir",
                &path(&["instances", "test", "minecraft"]),
            ]
        );
    }
}
