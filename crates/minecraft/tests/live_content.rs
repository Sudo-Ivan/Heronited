#![cfg(feature = "manual-tests")]

use std::sync::atomic::AtomicBool;

use heronite_minecraft::{curseforge, modpack, modrinth, technic, Progress};

#[test]
fn modrinth_search_versions_hash_lookup_and_modpack_plan_work() {
    let cancel = AtomicBool::new(false);
    let result =
        modrinth::search("sodium", modrinth::ProjectType::Mod, None, Some("fabric"), modrinth::SearchIndex::Relevance, 0, 5).unwrap();
    let sodium = result.hits.iter().find(|h| h.slug == "sodium").expect("Modrinth search finds Sodium");
    let versions = modrinth::versions(&sodium.project_id, None, Some("fabric")).unwrap();
    let version = versions.first().expect("Sodium has a Fabric version");
    let file = modrinth::primary_file(version).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join(&file.filename);
    let sha512 = file.hashes.get("sha512").unwrap();
    heronite_minecraft::fetch::download(&file.url, &dest, heronite_minecraft::fetch::Checksum::Sha512(sha512), &cancel, &mut |_| {})
        .unwrap();
    let bytes = std::fs::read(&dest).unwrap();
    let sha1 = sha1_smol::Sha1::from(bytes).digest().to_string();
    let found = modrinth::version_files(&[sha1.clone()], "sha1").unwrap();
    assert!(found.contains_key(&sha1), "the downloaded Sodium jar is found by sha1");
    let update = modrinth::update_for_hash(&sha1, "sha1", &version.game_versions[0], "fabric").unwrap();
    assert!(update.is_some(), "the hash update endpoint answers");
    let bulk_updates = modrinth::updates_for_hashes(&[sha1.clone()], "sha1", &version.game_versions[0], "fabric").unwrap();
    assert!(bulk_updates.contains_key(&sha1), "the bulk hash update endpoint answers");
    eprintln!("modrinth sodium {} verified; {} hits", version.version_number, result.total_hits);

    let cache = dir.path().join("cache");
    let mut progress = |_: Progress| {};
    let plan = modpack::plan_modrinth("fabulously-optimized", None, None, Some("fabric"), &cache, &cancel, &mut progress).unwrap();
    assert!(!plan.files_to_download.is_empty());
    assert!(!plan.mc_version.is_empty());
    let mut sample = plan.files_to_download.clone();
    sample.sort_by_key(|f| f.size);
    for file in sample.iter().take(2) {
        let checksum = file
            .sha512
            .as_deref()
            .map(heronite_minecraft::fetch::Checksum::Sha512)
            .or_else(|| file.sha1.as_deref().map(heronite_minecraft::fetch::Checksum::Sha1))
            .unwrap_or(heronite_minecraft::fetch::Checksum::None);
        heronite_minecraft::fetch::download(&file.url, &dir.path().join("pack-download").join(&file.path), checksum, &cancel, &mut |_| {})
            .unwrap();
    }
    eprintln!(
        "modrinth pack plan '{}' for {} with {} files; downloaded {} sample files",
        plan.name,
        plan.mc_version,
        plan.files_to_download.len(),
        sample.len().min(2)
    );
}

#[test]
fn technic_search_and_pack_fetch_work() {
    let result = technic::search("attack").unwrap();
    assert!(!result.modpacks.is_empty());
    let slug = result.modpacks[0].slug.clone();
    let pack = technic::pack(&slug).unwrap();
    assert_eq!(pack.name, slug);
    eprintln!("technic build={} search found '{}'", technic::BUILD, pack.display_name);
}

#[test]
fn curseforge_search_works_when_a_key_is_configured() {
    let Some(key) = curseforge::key_from_sources("") else {
        eprintln!("HERONITED_CURSEFORGE_KEY is not set; skipping CurseForge live test");
        return;
    };
    let result =
        curseforge::search(&key, curseforge::ClassId::Mods, "sodium", None, Some("fabric"), curseforge::SortField::Popularity, 0, 5)
            .unwrap();
    assert!(!result.data.is_empty());
    eprintln!("curseforge search returned {} mods", result.data.len());
}
