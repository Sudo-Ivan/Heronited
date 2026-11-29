//! Mojang's version manifest and version JSON files.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::http;
use crate::rules::{self, Rule};

pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VersionManifest {
    #[serde(default)]
    pub latest: Latest,
    #[serde(default)]
    pub versions: Vec<VersionRef>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Latest {
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub snapshot: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VersionRef {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: VersionKind,
    #[serde(default)]
    pub url: String,
    #[serde(default, rename = "releaseTime")]
    pub release_time: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum VersionKind {
    #[default]
    Release,
    Snapshot,
    OldBeta,
    OldAlpha,
    #[serde(other)]
    Other,
}

/// The manifest, with a copy in `cache_dir` reused while it is younger than
/// `max_age`. A failed refresh falls back to a stale copy.
pub fn manifest(cache_dir: &Path, max_age: Duration) -> Result<VersionManifest, String> {
    let file = cache_dir.join("version-manifest-v2.json");
    let fresh = fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < max_age);
    if fresh {
        let text = fs::read_to_string(&file).map_err(|e| format!("could not read {}: {e}", file.display()))?;
        return serde_json::from_str(&text).map_err(|e| format!("the cached Minecraft version list is corrupt: {e}"));
    }
    match http::get_text(MANIFEST_URL, 32 * 1024 * 1024) {
        Ok(text) => {
            let manifest: VersionManifest =
                serde_json::from_str(&text).map_err(|e| format!("the Minecraft version list is corrupt: {e}"))?;
            fs::create_dir_all(cache_dir).map_err(|e| format!("could not write {}: {e}", cache_dir.display()))?;
            heronite_data::temps::write_atomic(&file, text.as_bytes(), None)
                .map_err(|e| format!("could not write {}: {e}", file.display()))?;
            Ok(manifest)
        }
        Err(_) if file.is_file() => {
            let text = fs::read_to_string(&file).map_err(|e| format!("could not read {}: {e}", file.display()))?;
            serde_json::from_str(&text).map_err(|e| format!("the cached Minecraft version list is corrupt: {e}"))
        }
        Err(e) => Err(e.into()),
    }
}

/// One version's JSON file.
pub fn fetch_version(version: &VersionRef) -> Result<VersionJson, String> {
    Ok(http::get_json(&version.url)?)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct VersionJson {
    #[serde(default)]
    pub id: String,
    #[serde(rename = "type", default)]
    pub kind: VersionKind,
    #[serde(default, rename = "releaseTime")]
    pub release_time: String,
    #[serde(default, rename = "mainClass")]
    pub main_class: String,
    #[serde(default, rename = "minecraftArguments")]
    pub minecraft_arguments: Option<String>,
    #[serde(default)]
    pub arguments: Arguments,
    #[serde(default)]
    pub libraries: Vec<Library>,
    #[serde(default, rename = "assetIndex")]
    pub asset_index: Option<AssetIndex>,
    #[serde(default)]
    pub downloads: Downloads,
    #[serde(default, rename = "javaVersion")]
    pub java_version: JavaVersion,
    #[serde(default)]
    pub logging: Logging,
    #[serde(default, rename = "inheritsFrom")]
    pub inherits_from: Option<String>,
}

impl VersionJson {
    /// The JSON parsed from text.
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_json::from_str(text).map_err(|e| format!("the Minecraft version JSON is corrupt: {e}"))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Arguments {
    #[serde(default)]
    pub game: Vec<Argument>,
    #[serde(default)]
    pub jvm: Vec<Argument>,
}

/// One argument entry: either a plain string or rules plus one or more values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum Argument {
    Plain(String),
    Ruled { rules: Vec<Rule>, value: ArgumentValue },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum ArgumentValue {
    One(String),
    Many(Vec<String>),
}

impl Argument {
    pub fn values(&self, features: &HashSet<String>) -> Vec<String> {
        match self {
            Argument::Plain(s) => vec![s.clone()],
            Argument::Ruled { rules: list, value } if rules::allow(list, features) => match value {
                ArgumentValue::One(s) => vec![s.clone()],
                ArgumentValue::Many(v) => v.clone(),
            },
            Argument::Ruled { .. } => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Library {
    #[serde(default)]
    pub name: String,
    /// Maven base URL used by loader profiles when `downloads` is absent.
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub downloads: LibraryDownloads,
    #[serde(default)]
    pub rules: Vec<Rule>,
    #[serde(default)]
    pub natives: HashMap<String, String>,
    #[serde(default)]
    pub extract: Option<Extract>,
}

impl Library {
    pub fn allowed(&self, features: &HashSet<String>) -> bool {
        rules::allow(&self.rules, features)
    }

    /// Maven names of modern native jars carry `:natives-<os>` as a classifier.
    pub fn is_native(&self) -> bool {
        self.name.contains(":natives-")
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LibraryDownloads {
    #[serde(default)]
    pub artifact: Option<Artifact>,
    #[serde(default)]
    pub classifiers: HashMap<String, Artifact>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Extract {
    #[serde(default)]
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Artifact {
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Downloads {
    #[serde(default)]
    pub client: Option<Artifact>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AssetIndex {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub sha1: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default, rename = "totalSize")]
    pub total_size: u64,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct JavaVersion {
    #[serde(default)]
    pub component: String,
    #[serde(default, rename = "majorVersion")]
    pub major_version: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Logging {
    #[serde(default)]
    pub client: LoggingClient,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LoggingClient {
    #[serde(default)]
    pub argument: String,
    #[serde(default)]
    pub file: Artifact,
    #[serde(default, rename = "type")]
    pub kind: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> VersionJson {
        VersionJson::parse(&std::fs::read_to_string(format!("tests/fixtures/{name}")).unwrap()).unwrap()
    }

    #[test]
    fn modern_arguments_and_fields_parse() {
        let v = fixture("modern.json");
        assert_eq!(v.id, "1.21.4");
        assert_eq!(v.kind, VersionKind::Release);
        assert_eq!(v.java_version.major_version, 21);
        assert_eq!(v.asset_index.as_ref().unwrap().id, "17");
        assert_eq!(v.arguments.game.len(), 3);
        assert_eq!(v.arguments.jvm.len(), 3);
        assert_eq!(v.libraries[0].downloads.artifact.as_ref().unwrap().sha1, "abc");
    }

    #[test]
    fn legacy_minecraft_arguments_parse() {
        let v = fixture("legacy.json");
        assert_eq!(
            v.minecraft_arguments.as_deref(),
            Some("--username ${auth_player_name} --session ${auth_session} --gameDir ${game_directory}")
        );
        assert_eq!(v.java_version.major_version, 8);
        assert_eq!(v.main_class, "net.minecraft.client.main.Main");
    }

    #[test]
    fn natives_classifiers_parse() {
        let v = fixture("natives.json");
        let lib = &v.libraries[0];
        assert_eq!(lib.natives["linux"], "natives-linux");
        assert_eq!(lib.downloads.classifiers["natives-linux"].path, "org/lwjgl/lwjgl-natives-linux.jar");
        assert_eq!(lib.extract.as_ref().unwrap().exclude, vec!["META-INF/"]);
    }
}
