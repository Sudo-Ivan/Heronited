//! Network tests against Mojang and Adoptium. Built only with `manual-tests`.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use heronite_minecraft::account::Account;
use heronite_minecraft::instance::Instance;
use heronite_minecraft::versions::VersionKind;
use heronite_minecraft::{install, java, launch, loaders, versions, Progress, Root};

#[test]
fn installs_a_release_java_and_a_fabric_profile() {
    let t = tempfile::tempdir().unwrap();
    let root = Root::at(t.path());
    let cancel = AtomicBool::new(false);
    let mut progress = |p: Progress| {
        if p.done == p.total && p.total > 0 {
            eprintln!("downloaded {} bytes", p.total);
        }
    };

    let manifest = versions::manifest(&root.cache_dir(), Duration::ZERO).unwrap();
    let reference = manifest
        .versions
        .iter()
        .find(|v| v.kind == VersionKind::Release && v.id.starts_with("1.21."))
        .expect("the manifest has a 1.21 release")
        .clone();
    eprintln!("resolving Minecraft {}", reference.id);
    let version = versions::fetch_version(&reference).unwrap();
    assert_eq!(version.id, reference.id);

    eprintln!("installing Minecraft files");
    let outcome = install::install(&root, &version, &cancel, &mut progress).unwrap();
    assert!(outcome.client_jar.is_file());
    assert!(root.versions_dir().join(&version.id).join(format!("{}.json", version.id)).is_file());
    assert!(!outcome.libraries.is_empty());
    assert!(root.assets_dir().join("indexes").is_dir());

    let required = java::required_major(&version);
    eprintln!("installing Temurin {required}");
    let java_install = java::install_temurin(&root, required, &cancel, &mut progress).unwrap();
    assert_eq!(java_install.major, required);
    assert!(java_install.binary.is_file());
    eprintln!("java: {}", java_install.binary.display());

    let mut instance = Instance::new("Live", &version.id);
    instance.id = "live".into();
    let account = Account::offline("LiveTest").unwrap();
    let spec = launch::build(&root, &instance, &version, &account, Path::new(&java_install.binary), &launch::QuickPlay::None).unwrap();
    assert!(spec.args.iter().any(|a| a == &version.main_class));
    assert!(!spec.args.iter().any(|a| a.contains("${")), "unsubstituted arguments: {:?}", spec.args);
    assert!(launch::classpath(&root, &version).iter().all(|p| p.is_file()), "missing classpath files");
    let out = Command::new(&java_install.binary).arg("-version").output().unwrap();
    assert!(out.status.success());
    eprintln!("java -version: {}", String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or_default());

    eprintln!("installing Fabric for {}", reference.id);
    let fabric_versions = loaders::fabric_versions(&reference.id).unwrap();
    let fabric_version = fabric_versions.first().expect("Fabric has a loader for this version").clone();
    let fabric = loaders::fabric_profile(&reference.id, &fabric_version).unwrap();
    let merged = loaders::merge_inherited(&fabric, &version);
    assert!(merged.main_class.contains("fabricmc"));
    let fabric_outcome = install::install(&root, &merged, &cancel, &mut progress).unwrap();
    assert!(!fabric_outcome.libraries.is_empty());
    let fabric_spec =
        launch::build(&root, &instance, &merged, &account, Path::new(&java_install.binary), &launch::QuickPlay::None).unwrap();
    assert!(fabric_spec.args.iter().any(|a| a.contains("fabricmc") || a.contains("KnotClient")));
    assert!(!fabric_spec.args.iter().any(|a| a.contains("${")), "unsubstituted fabric arguments: {:?}", fabric_spec);
    eprintln!("fabric {fabric_version} installed");
}

#[test]
fn microsoft_device_codes_and_authlib_metadata_are_reachable() {
    let http = heronite_minecraft::msa::NetAuthHttp;
    let client = heronite_minecraft::msa::client_id("");
    let code = heronite_minecraft::msa::request_device_code(&http, &client).unwrap();
    assert!(!code.user_code.is_empty());
    assert!(code.verification_uri.starts_with("https://"));
    eprintln!("device code endpoint answered for {}", code.verification_uri);

    let latest: serde_json::Value = serde_json::from_str(
        &ureq::get("https://authlib-injector.yushi.moe/artifact/latest.json").call().unwrap().body_mut().read_to_string().unwrap(),
    )
    .unwrap();
    let artifact = heronite_minecraft::yggdrasil::parse_authlib_latest(&latest).unwrap();
    assert!(artifact.download_url.starts_with("https://"));
    assert_eq!(artifact.sha256.len(), 64);
    eprintln!("authlib artifact {}", artifact.download_url);

    let metadata: serde_json::Value =
        serde_json::from_str(&ureq::get(heronite_minecraft::yggdrasil::ELY_API).call().unwrap().body_mut().read_to_string().unwrap())
            .unwrap();
    assert!(metadata.is_object());
    eprintln!("Ely.by authlib metadata is reachable");
}
