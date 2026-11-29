//! Pure view logic of the Minecraft page: filtering, grouping, sorting,
//! names and field conversion.

use heronite_i18n::tr;
use heronite_minecraft::content::ContentItem;
use heronite_minecraft::versions::{VersionKind, VersionRef};
use heronite_minecraft::Loader;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstanceSort {
    Name,
    LastPlayed,
    Playtime,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VersionFilter {
    Releases,
    Snapshots,
    Old,
    All,
}

/// Thumbnail URL of a CurseForge search result. The API nests it under `logo`.
pub fn curseforge_logo_url(extra: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    let logo = extra.get("logo")?;
    logo.get("thumbnailUrl").or_else(|| logo.get("url"))?.as_str().filter(|url| url.starts_with("http")).map(str::to_string)
}

/// Icon URL of a Technic search result.
pub fn technic_icon_url(extra: &serde_json::Map<String, serde_json::Value>) -> Option<String> {
    extra
        .get("iconUrl")
        .or_else(|| extra.get("icon_url"))
        .and_then(|value| value.as_str())
        .filter(|url| url.starts_with("http"))
        .map(str::to_string)
}

/// Instances whose name, group, Minecraft version or loader contains `query`.
pub fn filter_instances(instances: &[heronite_minecraft::Instance], query: &str) -> Vec<heronite_minecraft::Instance> {
    let query = query.trim().to_lowercase();
    let mut out: Vec<_> = instances
        .iter()
        .filter(|i| {
            query.is_empty()
                || i.name.to_lowercase().contains(&query)
                || i.group.to_lowercase().contains(&query)
                || i.mc_version.to_lowercase().contains(&query)
                || loader_name(i.loader).to_lowercase().contains(&query)
        })
        .cloned()
        .collect();
    out.sort_by_key(|i| i.name.to_lowercase());
    out
}

/// Groups sorted instances by their group. Ungrouped instances come first.
pub fn group_instances(
    mut instances: Vec<heronite_minecraft::Instance>,
    sort: InstanceSort,
) -> Vec<(String, Vec<heronite_minecraft::Instance>)> {
    sort_instances(&mut instances, sort);
    let mut groups: Vec<(String, Vec<heronite_minecraft::Instance>)> = Vec::new();
    for instance in instances {
        let group = instance.group.clone();
        if let Some((_, items)) = groups.iter_mut().find(|(name, _)| *name == group) {
            items.push(instance);
        } else {
            groups.push((group, vec![instance]));
        }
    }
    groups.sort_by_key(|(name, _)| (!name.is_empty(), name.to_lowercase()));
    groups
}

pub fn sort_instances(instances: &mut [heronite_minecraft::Instance], sort: InstanceSort) {
    match sort {
        InstanceSort::Name => instances.sort_by_key(|i| i.name.to_lowercase()),
        InstanceSort::LastPlayed => instances.sort_by_key(|i| std::cmp::Reverse(i.last_played_at)),
        InstanceSort::Playtime => instances.sort_by_key(|i| std::cmp::Reverse(i.total_played_seconds)),
    }
}

/// Suggested instance name for a Minecraft version and loader.
pub fn suggest_name(mc_version: &str, loader: Loader) -> String {
    match loader {
        Loader::None => format!("Minecraft {mc_version}"),
        loader => format!("{} {mc_version}", loader_name(loader)),
    }
}

pub fn loader_name(loader: Loader) -> &'static str {
    match loader {
        Loader::None => "Vanilla",
        Loader::Fabric => "Fabric",
        Loader::Quilt => "Quilt",
        Loader::Forge => "Forge",
        Loader::NeoForge => "NeoForge",
    }
}

/// `1.21.4 · Fabric 0.16.9`, or `1.21.4 · Vanilla` for a vanilla instance.
pub fn version_line(instance: &heronite_minecraft::Instance) -> String {
    let loader = loader_name(instance.loader);
    match (&instance.loader, instance.loader_version.as_deref()) {
        (Loader::None, _) => format!("{} · {loader}", instance.mc_version),
        (_, Some(v)) if !v.is_empty() => format!("{} · {loader} {v}", instance.mc_version),
        _ => format!("{} · {loader}", instance.mc_version),
    }
}

/// Version rows matching the release-kind filter and search text.
pub fn filter_versions(versions: &[VersionRef], filter: VersionFilter, query: &str) -> Vec<VersionRef> {
    let query = query.trim().to_lowercase();
    versions
        .iter()
        .filter(|v| {
            let kind_match = match filter {
                VersionFilter::Releases => v.kind == VersionKind::Release,
                VersionFilter::Snapshots => v.kind == VersionKind::Snapshot,
                VersionFilter::Old => matches!(v.kind, VersionKind::OldBeta | VersionKind::OldAlpha),
                VersionFilter::All => true,
            };
            kind_match && (query.is_empty() || v.id.to_lowercase().contains(&query))
        })
        .cloned()
        .collect()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MemoryProblem {
    MinTooSmall,
    MaxBelowMin,
    MaxAboveSystem,
}

/// Memory limits in MiB. The system amount is a validation ceiling, matching
/// what the page displays, because allocating much beyond RAM almost always
/// means a mistyped value.
pub fn validate_memory(min_mb: u32, max_mb: u32, system_mb: u64) -> Result<(), MemoryProblem> {
    if min_mb < 256 {
        return Err(MemoryProblem::MinTooSmall);
    }
    if max_mb < min_mb {
        return Err(MemoryProblem::MaxBelowMin);
    }
    if system_mb > 0 && u64::from(max_mb) > system_mb {
        return Err(MemoryProblem::MaxAboveSystem);
    }
    Ok(())
}

/// `KEY=value` lines as backend environment pairs. Empty lines and malformed
/// lines are dropped.
pub fn parse_env(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            (!line.is_empty()).then_some(line)?;
            let (key, value) = line.split_once('=')?;
            (!key.trim().is_empty()).then(|| (key.trim().to_string(), value.trim().to_string()))
        })
        .collect()
}

pub fn format_env(env: &[(String, String)]) -> String {
    env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("\n")
}

pub fn split_args(text: &str) -> Vec<String> {
    shlex::split(text).unwrap_or_else(|| text.split_whitespace().map(str::to_string).collect())
}

/// Joins typed arguments back into a line the same splitter reads back.
pub fn join_args(args: &[String]) -> String {
    args.iter()
        .map(|arg| {
            if arg.chars().any(char::is_whitespace) {
                format!("\"{}\"", arg.replace('\\', "\\\\").replace('"', "\\\""))
            } else {
                arg.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn parse_u32(text: &str) -> Option<u32> {
    text.trim().parse().ok()
}

/// Whether `name` is a valid offline Minecraft username.
pub fn valid_offline_name(name: &str) -> bool {
    let len = name.chars().count();
    (1..=16).contains(&len) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Java major version by Minecraft's version era, the same fallback the
/// backend uses before a version JSON names its exact requirement.
pub fn java_major_fallback(mc_version: &str) -> u32 {
    let mut parts = mc_version.split('.').filter_map(|p| p.parse::<u32>().ok());
    let Some(minor) = parts.nth(1) else { return 17 };
    if minor < 17 {
        8
    } else if minor < 20 {
        17
    } else if minor == 20 {
        let patch = mc_version.split('.').nth(2).and_then(|p| p.parse::<u32>().ok()).unwrap_or(0);
        if patch >= 5 {
            21
        } else {
            17
        }
    } else {
        21
    }
}

pub fn filter_content(items: &[ContentItem], query: &str) -> Vec<ContentItem> {
    let q = query.trim().to_lowercase();
    items
        .iter()
        .filter(|item| {
            q.is_empty()
                || item.display_name().to_lowercase().contains(&q)
                || item.file_name.to_lowercase().contains(&q)
                || item.id.as_deref().unwrap_or_default().to_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

/// Warnings the installed-content list can derive without network access:
/// a mod built for another loader, and metadata dependencies no installed mod
/// provides. Metadata quality varies, so these are hints rather than errors.
pub fn content_warnings(
    item: &heronite_minecraft::content::ContentItem,
    instance_loader: heronite_minecraft::Loader,
    all: &[heronite_minecraft::content::ContentItem],
) -> Vec<String> {
    let mut out = Vec::new();
    let expected = loader_name(instance_loader).to_lowercase();
    if item.kind == heronite_minecraft::content::ContentKind::Mod && instance_loader != heronite_minecraft::Loader::None {
        if let Some(loader) = item.loader.as_deref().map(str::to_lowercase).filter(|l| !l.is_empty() && *l != expected) {
            out.push(tr!("built for {loader}", loader = loader).to_string());
        }
    }
    if item.kind == heronite_minecraft::content::ContentKind::Mod {
        let installed: std::collections::HashSet<&str> = all.iter().filter(|i| i.enabled).filter_map(|i| i.id.as_deref()).collect();
        for dependency in &item.dependencies {
            if !installed.contains(dependency.as_str()) {
                out.push(tr!("needs {dependency}", dependency = dependency).to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod content_filter_tests {
    use super::*;
    use heronite_minecraft::content::ContentKind;

    #[test]
    fn content_filter_matches_names_files_and_ids() {
        let item = heronite_minecraft::content::ContentItem {
            kind: ContentKind::Mod,
            file_name: "sodium.jar".into(),
            path: std::path::PathBuf::from("sodium.jar"),
            enabled: true,
            id: Some("sodium".into()),
            name: Some("Sodium".into()),
            version: None,
            description: None,
            authors: vec![],
            loader: None,
            icon: None,
            dependencies: vec![],
            provider: None,
            project_id: None,
            sha1: String::new(),
            sha512: String::new(),
            size: 0,
        };
        assert_eq!(filter_content(std::slice::from_ref(&item), "sod").len(), 1);
        assert_eq!(filter_content(std::slice::from_ref(&item), "jar").len(), 1);
        assert!(filter_content(std::slice::from_ref(&item), "lithium").is_empty());
        let mut fabric = item.clone();
        fabric.loader = Some("fabric".into());
        assert!(content_warnings(&fabric, Loader::Forge, std::slice::from_ref(&fabric)).iter().any(|w| w.contains("fabric")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heronite_minecraft::versions::VersionKind;

    fn instance(name: &str, group: &str, played: u64, seconds: u64) -> heronite_minecraft::Instance {
        let mut i = heronite_minecraft::Instance::new(name, "1.21.4");
        i.group = group.into();
        i.last_played_at = Some(played);
        i.total_played_seconds = seconds;
        i
    }

    #[test]
    fn grouping_sorting_and_filtering() {
        let a = instance("Alpha", "Modded", 10, 100);
        let b = instance("Beta", "", 30, 50);
        let c = instance("Gamma", "Modded", 20, 300);
        let filtered = filter_instances(&[a.clone(), b.clone(), c.clone()], "modded");
        assert_eq!(filtered.len(), 2);
        let groups = group_instances(vec![a, b, c], InstanceSort::Playtime);
        assert_eq!(groups[0].0, "");
        assert_eq!(groups[1].0, "Modded");
        assert_eq!(groups[1].1[0].name, "Gamma");
        assert_eq!(groups[1].1[1].name, "Alpha");
    }

    #[test]
    fn version_filtering_uses_kind_and_search() {
        let versions = vec![
            VersionRef { id: "1.21.4".into(), kind: VersionKind::Release, url: String::new(), release_time: String::new() },
            VersionRef { id: "25w01a".into(), kind: VersionKind::Snapshot, url: String::new(), release_time: String::new() },
            VersionRef { id: "b1.7.3".into(), kind: VersionKind::OldBeta, url: String::new(), release_time: String::new() },
        ];
        assert_eq!(filter_versions(&versions, VersionFilter::Releases, "21").len(), 1);
        assert_eq!(filter_versions(&versions, VersionFilter::Snapshots, "").len(), 1);
        assert_eq!(filter_versions(&versions, VersionFilter::Old, "b1").len(), 1);
        assert_eq!(filter_versions(&versions, VersionFilter::All, "").len(), 3);
    }

    #[test]
    fn suggestions_versions_memory_and_env() {
        assert_eq!(suggest_name("1.21.4", Loader::None), "Minecraft 1.21.4");
        assert_eq!(suggest_name("1.21.4", Loader::Fabric), "Fabric 1.21.4");
        let mut i = heronite_minecraft::Instance::new("x", "1.21.4");
        i.loader = Loader::Fabric;
        i.loader_version = Some("0.16.9".into());
        assert_eq!(version_line(&i), "1.21.4 · Fabric 0.16.9");
        assert_eq!(validate_memory(512, 4096, 16384), Ok(()));
        assert_eq!(validate_memory(128, 4096, 16384), Err(MemoryProblem::MinTooSmall));
        assert_eq!(validate_memory(4096, 1024, 16384), Err(MemoryProblem::MaxBelowMin));
        assert_eq!(validate_memory(512, 32768, 16384), Err(MemoryProblem::MaxAboveSystem));
        assert_eq!(parse_env("A=1\nBAD\nB=x=y\n"), vec![("A".into(), "1".into()), ("B".into(), "x=y".into())]);
        assert_eq!(format_env(&[("A".into(), "1".into())]), "A=1");
    }

    #[test]
    fn argument_lines_round_trip() {
        let args = split_args("-Xmx4G -Dname=\"hello world\"");
        assert_eq!(args, vec!["-Xmx4G", "-Dname=hello world"]);
        assert_eq!(split_args(&join_args(&args)), args);
    }

    #[test]
    fn java_fallback_follows_the_version_eras() {
        assert_eq!(java_major_fallback("1.16.5"), 8);
        assert_eq!(java_major_fallback("1.17.1"), 17);
        assert_eq!(java_major_fallback("1.20.4"), 17);
        assert_eq!(java_major_fallback("1.20.5"), 21);
        assert_eq!(java_major_fallback("1.21.4"), 21);
        assert!(valid_offline_name("Rafa_2026"));
        assert!(!valid_offline_name(""));
        assert!(!valid_offline_name("with space"));
        assert!(!valid_offline_name("this_name_is_too_long"));
    }

    #[test]
    fn provider_icon_urls_are_read_from_tolerant_response_fields() {
        let cf = serde_json::json!({"logo": {"thumbnailUrl": "https://cdn.example/icon.png"}}).as_object().unwrap().clone();
        assert_eq!(curseforge_logo_url(&cf).as_deref(), Some("https://cdn.example/icon.png"));
        let technic = serde_json::json!({"iconUrl": "https://cdn.example/pack.png"}).as_object().unwrap().clone();
        assert_eq!(technic_icon_url(&technic).as_deref(), Some("https://cdn.example/pack.png"));
        assert!(technic_icon_url(&cf).is_none());
    }
}
