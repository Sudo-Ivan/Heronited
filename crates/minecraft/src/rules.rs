//! Mojang's `rules` lists: the last matching action wins, default allow.

use std::collections::HashSet;

use regex::Regex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Rule {
    pub action: String,
    #[serde(default)]
    pub os: Option<OsRule>,
    #[serde(default)]
    pub features: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OsRule {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub arch: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

/// Mojang's OS key on this machine.
pub fn os_name() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "osx"
    } else {
        "linux"
    }
}

/// Mojang's architecture key on this machine (`x64`, `aarch64`).
pub fn os_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x64"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else if cfg!(target_arch = "x86") {
        "x86"
    } else {
        "unknown"
    }
}

fn os_matches(rule: &OsRule) -> bool {
    if let Some(name) = &rule.name {
        if name != os_name() {
            return false;
        }
    }
    if let Some(arch) = &rule.arch {
        if arch != os_arch() {
            return false;
        }
    }
    if let Some(version) = &rule.version {
        let Ok(re) = Regex::new(version) else { return false };
        if !re.is_match(os_version()) {
            return false;
        }
    }
    true
}

fn os_version() -> &'static str {
    use std::sync::OnceLock;
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let read = if cfg!(windows) {
            std::process::Command::new("cmd").args(["/c", "ver"]).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        } else {
            std::process::Command::new("uname").arg("-r").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        };
        read.unwrap_or_default()
    })
}

fn features_match(rule: &serde_json::Map<String, serde_json::Value>, features: &HashSet<String>) -> bool {
    rule.iter().all(|(name, wanted)| wanted.as_bool().unwrap_or(false) == features.contains(name))
}

/// Whether a rule list allows its item on this machine. `features` is the
/// launch's feature set (`is_demo_user`, `has_quick_plays_support`, ...).
pub fn allow(rules: &[Rule], features: &HashSet<String>) -> bool {
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for rule in rules {
        if rule.os.as_ref().is_none_or(os_matches) && rule.features.as_ref().is_none_or(|f| features_match(f, features)) {
            allowed = rule.action == "allow";
        }
    }
    allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(action: &str, os: Option<(&str, &str)>) -> Rule {
        Rule {
            action: action.into(),
            os: os.map(|(name, arch)| OsRule { name: Some(name.into()), arch: Some(arch.into()), version: None }),
            features: None,
        }
    }

    #[test]
    fn empty_allows_and_matching_decides() {
        assert!(allow(&[], &HashSet::new()));
        assert_eq!(
            allow(&[rule("allow", Some(("linux", "x64")))], &HashSet::new()),
            cfg!(target_os = "linux") && cfg!(target_arch = "x86_64")
        );
        assert!(
            !allow(&[rule("disallow", Some(("windows", "x64"))), rule("allow", Some(("linux", "x64")))], &HashSet::new())
                || cfg!(target_os = "linux")
        );
    }

    #[test]
    fn features_must_match_exactly() {
        let mut features = serde_json::Map::new();
        features.insert("has_quick_plays_support".into(), true.into());
        let r = Rule { action: "allow".into(), os: None, features: Some(features) };
        assert!(!allow(std::slice::from_ref(&r), &HashSet::new()));
        assert!(allow(&[r], &HashSet::from(["has_quick_plays_support".to_string()])));
    }
}
