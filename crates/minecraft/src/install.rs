//! The shared runtime files of one Minecraft version.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Deserialize;

use crate::fetch::{self, Checksum};
use crate::versions::{Artifact, Library, VersionJson};
use crate::{Progress, Root};

const ASSETS_HOST: &str = "https://resources.download.minecraft.net";
const ASSET_THREADS: usize = 4;

pub struct InstallOutcome {
    pub client_jar: PathBuf,
    pub libraries: Vec<PathBuf>,
    pub natives: PathBuf,
    pub log_config: Option<PathBuf>,
}

/// The shared library file of an artifact.
pub fn library_file(root: &Root, artifact: &Artifact) -> PathBuf {
    root.libraries_dir().join(&artifact.path)
}

/// The native artifact the current OS uses: old classifiers, or the modern
/// `:natives-<os>` artifact itself.
pub fn native_artifact(lib: &Library) -> Option<&Artifact> {
    let key = lib.natives.get(crate::rules::os_name())?;
    let classifier = key.replace("${arch}", if cfg!(target_pointer_width = "64") { "64" } else { "32" });
    lib.downloads.classifiers.get(&classifier)
}

/// Loader profiles often give only a Maven base URL and the Maven name.
pub fn maven_download(lib: &Library) -> Option<(String, String)> {
    let base = lib.url.as_ref()?;
    let path = crate::launch::maven_path(&lib.name)?;
    Some((format!("{}/{path}", base.trim_end_matches('/')), path))
}

/// A modern native jar has its files in the ordinary artifact, not in a
/// classifier.
pub fn is_modern_native(lib: &Library) -> bool {
    lib.name.contains(&format!(":natives-{}", crate::rules::os_name()))
}

fn assets_weight(index: &crate::versions::AssetIndex, objects_total: u64) -> u64 {
    index.size + if index.total_size > 0 { index.total_size } else { objects_total }
}

fn install_weight(version: &VersionJson) -> u64 {
    let mut total = version.downloads.client.as_ref().map(|c| c.size).unwrap_or(0);
    for lib in version.libraries.iter().filter(|l| l.allowed(&HashSet::new())) {
        total += native_artifact(lib).map(|a| a.size).unwrap_or(0);
        total += lib.downloads.artifact.as_ref().map(|a| a.size).unwrap_or(0);
    }
    if let Some(index) = &version.asset_index {
        total += assets_weight(index, 0);
    }
    let log = &version.logging.client.file;
    if !log.url.is_empty() && !log.id.is_empty() {
        total += log.size;
    }
    total
}

/// Sends one monotonically growing byte count for the whole install, although
/// the files are downloaded one after another (and the assets in parallel).
struct OverallProgress<'a> {
    total: u64,
    base: u64,
    inner: &'a mut (dyn FnMut(Progress) + Send),
}

impl OverallProgress<'_> {
    fn run(&mut self, weight: u64, f: impl FnOnce(&mut (dyn FnMut(Progress) + Send)) -> Result<(), String>) -> Result<(), String> {
        let (base, total) = (self.base, self.total);
        let inner = &mut *self.inner;
        let mut wrapped = |p: Progress| {
            let part = if weight == 0 { 0 } else { p.done.min(weight) };
            inner(Progress { done: base.saturating_add(part).min(total), total });
        };
        let result = f(&mut wrapped);
        if result.is_ok() {
            self.base = self.base.saturating_add(weight).min(self.total);
        }
        result
    }
}

/// Downloads the client jar, the rule-matching libraries, the asset index
/// and objects and the logging config, then extracts this version's natives.
pub fn install(
    root: &Root,
    version: &VersionJson,
    cancel: &AtomicBool,
    progress: &mut (dyn FnMut(Progress) + Send),
) -> Result<InstallOutcome, String> {
    let mut libraries = Vec::new();
    let mut native_jars = Vec::new();
    let mut overall = OverallProgress { total: install_weight(version), base: 0, inner: progress };
    for lib in version.libraries.iter().filter(|l| l.allowed(&HashSet::new())) {
        if let Some(artifact) = native_artifact(lib) {
            let path = library_file(root, artifact);
            overall.run(artifact.size, |p| fetch::download(&artifact.url, &path, Checksum::Sha1(&artifact.sha1), cancel, p).map(|_| ()))?;
            native_jars.push(path);
        }
        if let Some(artifact) = lib.downloads.artifact.as_ref() {
            let path = library_file(root, artifact);
            overall.run(artifact.size, |p| fetch::download(&artifact.url, &path, Checksum::Sha1(&artifact.sha1), cancel, p).map(|_| ()))?;
            if is_modern_native(lib) {
                native_jars.push(path);
            } else {
                libraries.push(path);
            }
        } else if let Some((url, path)) = maven_download(lib) {
            let sha1 =
                crate::http::get_text(&format!("{url}.sha1"), 1024).map_err(|e| format!("could not read the checksum of {url}: {e}"))?;
            let sha1 = sha1.split_whitespace().next().unwrap_or("").to_string();
            if sha1.len() != 40 {
                return Err(format!("{url}.sha1 did not hold a sha1"));
            }
            let dest = root.libraries_dir().join(path);
            overall.run(0, |p| fetch::download(&url, &dest, Checksum::Sha1(&sha1), cancel, p).map(|_| ()))?;
            libraries.push(dest);
        }
    }

    let version_dir = root.versions_dir().join(&version.id);
    std::fs::create_dir_all(&version_dir).map_err(|e| format!("could not write {}: {e}", version_dir.display()))?;
    let version_json = serde_json::to_vec_pretty(version).map_err(|e| e.to_string())?;
    heronite_data::temps::write_atomic(&version_dir.join(format!("{}.json", version.id)), &version_json, None)
        .map_err(|e| format!("could not write {}: {e}", version_dir.display()))?;

    let client = version.downloads.client.as_ref().ok_or("the version JSON has no client download")?;
    let client_jar = version_dir.join(format!("{}.jar", version.id));
    overall.run(client.size, |p| fetch::download(&client.url, &client_jar, Checksum::Sha1(&client.sha1), cancel, p).map(|_| ()))?;

    if let Some(index) = &version.asset_index {
        let weight = assets_weight(index, 0);
        overall.run(weight, |p| install_assets(root, index, cancel, p))?;
    }

    let log_config = match &version.logging.client.file {
        file if !file.url.is_empty() && !file.id.is_empty() => {
            let path = root.assets_dir().join("log_configs").join(&file.id);
            overall.run(file.size, |p| fetch::download(&file.url, &path, Checksum::Sha1(&file.sha1), cancel, p).map(|_| ()))?;
            Some(path)
        }
        _ => None,
    };

    let natives = root.natives_dir(&version.id);
    extract_natives(&native_jars, &version.libraries, &natives, cancel)?;
    Ok(InstallOutcome { client_jar, libraries, natives, log_config })
}

#[derive(Debug, Deserialize)]
struct AssetIndexFile {
    #[serde(default)]
    objects: std::collections::HashMap<String, AssetObject>,
}

#[derive(Debug, Deserialize)]
struct AssetObject {
    hash: String,
    #[serde(default)]
    size: u64,
}

fn install_assets(
    root: &Root,
    index: &crate::versions::AssetIndex,
    cancel: &AtomicBool,
    progress: &mut (dyn FnMut(Progress) + Send),
) -> Result<(), String> {
    let index_file = root.assets_dir().join("indexes").join(format!("{}.json", index.id));
    // The total is not known until the index is read, but it is tiny next to
    // the objects: its own progress is the start of the same count.
    let mut index_progress = |p: Progress| progress(Progress { done: p.done.min(index.size), total: index.size.max(1) });
    fetch::download(&index.url, &index_file, Checksum::Sha1(&index.sha1), cancel, &mut index_progress)?;
    let text = fs::read_to_string(&index_file).map_err(|e| format!("could not read {}: {e}", index_file.display()))?;
    let parsed: AssetIndexFile = serde_json::from_str(&text).map_err(|e| format!("the Minecraft asset index is corrupt: {e}"))?;
    let objects: Vec<(String, u64)> = parsed.objects.into_values().filter(|o| o.hash.len() >= 2).map(|o| (o.hash, o.size)).collect();
    let objects_total = objects.iter().map(|(_, size)| *size).sum();
    let total = assets_weight(index, objects_total);
    progress(Progress { done: index.size.min(total), total });
    let done = Arc::new(AtomicU64::new(0));
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let progress = Mutex::new(progress);
    let objects = Arc::new(objects);
    let root_path = root.assets_dir();
    std::thread::scope(|scope| {
        for worker in 0..ASSET_THREADS {
            let objects = objects.clone();
            let done = done.clone();
            let errors = errors.clone();
            let progress = &progress;
            let root_path = root_path.clone();
            scope.spawn(move || {
                let mut i = worker;
                while i < objects.len() {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    let (hash, _) = &objects[i];
                    let dest = root_path.join("objects").join(&hash[..2]).join(hash);
                    let url = format!("{ASSETS_HOST}/{}/{}", &hash[..2], hash);
                    let result = fetch::download(&url, &dest, Checksum::Sha1(hash), cancel, &mut |_| {});
                    match result {
                        Ok(_) => {
                            let now = done.fetch_add(objects[i].1, Ordering::Relaxed) + objects[i].1;
                            if let Ok(mut p) = progress.lock() {
                                p(Progress { done: index.size.saturating_add(now).min(total), total });
                            }
                        }
                        Err(e) => errors.lock().unwrap().push(format!("{hash}: {e}")),
                    }
                    i += ASSET_THREADS;
                }
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Err("the download was cancelled".into());
    }
    let errors = errors.lock().unwrap();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

/// Extracts native jars into `dest`. Classifier jars use their library's
/// `extract.exclude`; modern native jars skip `META-INF`.
pub fn extract_natives(jars: &[PathBuf], libraries: &[Library], dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
    if dest.exists() {
        fs::remove_dir_all(dest).map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    }
    fs::create_dir_all(dest).map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    for jar in jars {
        if cancel.load(Ordering::Relaxed) {
            return Err("the install was cancelled".into());
        }
        let default_exclude = vec!["META-INF/".to_string()];
        let exclude = libraries
            .iter()
            .find(|l| {
                native_artifact(l).is_some_and(|a| jar.ends_with(&a.path))
                    || l.downloads.artifact.as_ref().is_some_and(|a| jar.ends_with(&a.path))
            })
            .and_then(|l| l.extract.as_ref())
            .map(|e| e.exclude.as_slice())
            .unwrap_or(&default_exclude);
        extract_jar(jar, dest, exclude)?;
    }
    Ok(())
}

fn extract_jar(jar: &Path, dest: &Path, exclude: &[String]) -> Result<(), String> {
    let file = fs::File::open(jar).map_err(|e| format!("could not read {}: {e}", jar.display()))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file)).map_err(|e| format!("{} is not a valid jar: {e}", jar.display()))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = file.enclosed_name() else { continue };
        let text = name.to_string_lossy().replace('\\', "/");
        if file.is_dir() || exclude.iter().any(|x| text.starts_with(x.as_str())) {
            continue;
        }
        let out = dest.join(&name);
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
        }
        let mut w = fs::File::create(&out).map_err(|e| format!("could not write {}: {e}", out.display()))?;
        io::copy(&mut file, &mut w).map_err(|e| format!("could not write {}: {e}", out.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::VersionJson;

    #[test]
    fn classifiers_follow_the_os_and_arch() {
        let v = VersionJson::parse(&std::fs::read_to_string("tests/fixtures/natives.json").unwrap()).unwrap();
        let lib = &v.libraries[0];
        let artifact = native_artifact(lib).unwrap();
        #[cfg(target_os = "linux")]
        assert!(artifact.path.ends_with("natives-linux.jar"));
        #[cfg(target_os = "windows")]
        assert!(artifact.path.ends_with("natives-windows.jar"));
    }

    #[test]
    fn overall_progress_offsets_the_files_into_one_count() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        {
            let write = seen.clone();
            let mut inner = move |p: Progress| write.lock().unwrap().push(p);
            let mut overall = OverallProgress { total: 20, base: 0, inner: &mut inner };
            overall
                .run(10, |p| {
                    p(Progress { done: 4, total: 10 });
                    p(Progress { done: 10, total: 10 });
                    Ok(())
                })
                .unwrap();
            overall
                .run(10, |p| {
                    p(Progress { done: 4, total: 10 });
                    p(Progress { done: 10, total: 10 });
                    Ok(())
                })
                .unwrap();
        }
        let got: Vec<u64> = seen.lock().unwrap().iter().map(|p| p.done).collect();
        assert_eq!(got, vec![4, 10, 14, 20]);
    }

    #[test]
    fn extraction_skips_meta_inf() {
        let mut out = Vec::new();
        {
            let mut w = zip::ZipWriter::new(io::Cursor::new(&mut out));
            let options = zip::write::SimpleFileOptions::default();
            w.start_file("META-INF/x", options).unwrap();
            use std::io::Write;
            w.write_all(b"bad").unwrap();
            w.start_file("native.so", options).unwrap();
            w.write_all(b"good").unwrap();
            w.finish().unwrap();
        }
        let t = tempfile::tempdir().unwrap();
        let jar = t.path().join("n.jar");
        fs::write(&jar, out).unwrap();
        extract_jar(&jar, t.path(), &["META-INF/".to_string()]).unwrap();
        assert_eq!(fs::read(t.path().join("native.so")).unwrap(), b"good");
        assert!(!t.path().join("META-INF/x").exists());
    }
}
