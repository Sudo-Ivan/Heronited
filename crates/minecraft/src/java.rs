//! Installed Java runtimes and Eclipse Temurin downloads.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;

use serde::Deserialize;
use sha2::Digest;

use crate::fetch::{self, Checksum};
use crate::versions::VersionJson;
use crate::{Progress, Root};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaInstall {
    pub binary: PathBuf,
    pub major: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JavaSource {
    Override,
    Detected,
    Installed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaChoice {
    pub binary: PathBuf,
    pub major: u32,
    pub source: JavaSource,
}

/// `java` / `java.exe` of a JDK or JRE home.
fn java_binary(home: &Path) -> PathBuf {
    home.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" })
}

/// Reads the `release` file of a Java home.
fn release_major(binary: &Path) -> Option<u32> {
    let home = binary.parent()?.parent()?;
    let text = fs::read_to_string(home.join("release")).ok()?;
    let version = text.lines().find_map(|l| l.strip_prefix("JAVA_VERSION="))?.trim_matches('"');
    parse_major(version)
}

/// `1.8.0_442`, `17.0.13`, `21` as a major version.
pub fn parse_major(version: &str) -> Option<u32> {
    let mut parts = version.split(['.', '_', '-']);
    let first = parts.next()?.parse::<u32>().ok()?;
    if first == 1 {
        return parts.next()?.parse().ok();
    }
    Some(first)
}

/// The major version in `java -version` output.
pub fn parse_version_output(text: &str) -> Option<u32> {
    let quoted = text.split('"').nth(1)?;
    parse_major(quoted)
}

fn run_major(binary: &Path) -> Option<u32> {
    let out = Command::new(binary).arg("-version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).output().ok()?;
    parse_version_output(&format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// The major version of one java binary, from its `release` file or the binary itself.
pub fn inspect(binary: &Path) -> Option<JavaInstall> {
    if !binary.is_file() {
        return None;
    }
    let major = release_major(binary).or_else(|| run_major(binary))?;
    Some(JavaInstall { binary: binary.to_path_buf(), major })
}

/// Java installations visible on this machine plus the ones under `root`.
pub fn detect(root: &Root) -> Vec<JavaInstall> {
    let mut candidates = Vec::new();
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        candidates.push(java_binary(Path::new(&home)));
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join(if cfg!(windows) { "java.exe" } else { "java" }));
        }
    }
    candidates.push(PathBuf::from(if cfg!(windows) { r"C:\Program Files\Java" } else { "/usr/bin/java" }));
    for base in [PathBuf::from("/usr/lib/jvm"), root.java_dir()] {
        if let Ok(entries) = fs::read_dir(base) {
            for entry in entries.flatten() {
                candidates.push(java_binary(&entry.path()));
            }
        }
    }
    if cfg!(windows) {
        for base in [r"C:\Program Files\Java", r"C:\Program Files\Eclipse Adoptium"] {
            if let Ok(entries) = fs::read_dir(base) {
                for entry in entries.flatten() {
                    candidates.push(java_binary(&entry.path()));
                }
            }
        }
    }
    let mut out = Vec::new();
    for candidate in candidates {
        if let Some(java) = inspect(&candidate) {
            if !out.iter().any(|j: &JavaInstall| j.binary == java.binary) {
                out.push(java);
            }
        }
    }
    out.sort_by_key(|j| j.major);
    out
}

/// The Java major Minecraft needs. Old versions fall back by era.
pub fn required_major(version: &VersionJson) -> u32 {
    if version.java_version.major_version > 0 {
        return version.java_version.major_version;
    }
    let number = |part: Option<&str>| {
        part.map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().unwrap_or(0)).unwrap_or(0)
    };
    let mut parts = version.id.split('.');
    let first = number(parts.next());
    let minor = number(parts.next());
    let patch = number(parts.next());
    if first != 1 {
        return if first >= 20 { 21 } else { 8 };
    }
    if minor < 17 {
        8
    } else if minor < 20 || (minor == 20 && patch < 5) {
        17
    } else {
        21
    }
}

/// The runtime to use for `required`: only the exact major. Newer Java is not
/// treated as compatible because old Minecraft versions often are not.
pub(crate) fn choose_install(installs: &[JavaInstall], required: u32) -> Option<&JavaInstall> {
    installs.iter().find(|j| j.major == required)
}

/// Picks the user's override, else an existing compatible Java, else installs Temurin.
pub fn resolve(
    root: &Root,
    version: &VersionJson,
    user_override: Option<&Path>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<JavaChoice, String> {
    if let Some(path) = user_override {
        let binary = if path.is_dir() { java_binary(path) } else { path.to_path_buf() };
        let java = inspect(&binary).ok_or_else(|| format!("{} is not a working java", path.display()))?;
        return Ok(JavaChoice { binary: java.binary, major: java.major, source: JavaSource::Override });
    }
    let required = required_major(version);
    if let Some(java) = choose_install(&detect(root), required) {
        return Ok(JavaChoice { binary: java.binary.clone(), major: java.major, source: JavaSource::Detected });
    }
    let java = install_temurin(root, required, cancel, progress)?;
    Ok(JavaChoice { binary: java.binary, major: java.major, source: JavaSource::Installed })
}

#[derive(Debug, Deserialize)]
struct Asset {
    binary: Binary,
}

#[derive(Debug, Deserialize)]
struct Binary {
    package: Package,
    os: String,
    architecture: String,
    image_type: String,
}

#[derive(Debug, Deserialize)]
struct Package {
    checksum: String,
}

fn adoptium_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

fn adoptium_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x64"
    }
}

/// Downloads and extracts Temurin JRE `major` under `<root>/java/temurin-<major>`.
pub fn install_temurin(root: &Root, major: u32, cancel: &AtomicBool, progress: &mut dyn FnMut(Progress)) -> Result<JavaInstall, String> {
    let home = root.java_dir().join(format!("temurin-{major}"));
    let binary = java_binary(&home);
    if let Some(java) = inspect(&binary) {
        if java.major == major {
            return Ok(java);
        }
    }
    let os = adoptium_os();
    let arch = adoptium_arch();
    let assets_url =
        format!("https://api.adoptium.net/v3/assets/latest/{major}/hotspot?architecture={arch}&image_type=jre&os={os}&vendor=eclipse");
    let assets: Vec<Asset> = crate::http::get_json(&assets_url)?;
    let checksum = assets
        .iter()
        .find(|a| a.binary.os == os && a.binary.architecture == arch && a.binary.image_type == "jre")
        .map(|a| a.binary.package.checksum.clone())
        .ok_or("Adoptium did not offer a matching Temurin JRE")?;
    let url = format!("https://api.adoptium.net/v3/binary/latest/{major}/ga/{os}/{arch}/jre/hotspot/normal/eclipse");
    let ext = if cfg!(windows) { "zip" } else { "tar.gz" };
    let archive = root.java_dir().join(format!("temurin-{major}.{ext}"));
    fetch::download(&url, &archive, Checksum::Sha256(&checksum), cancel, progress)?;
    let staging = root.java_dir().join(format!(".temurin-{major}-extract"));
    if staging.exists() {
        fs::remove_dir_all(&staging).map_err(|e| format!("could not write {}: {e}", staging.display()))?;
    }
    fs::create_dir_all(&staging).map_err(|e| format!("could not write {}: {e}", staging.display()))?;
    if cfg!(windows) {
        extract_zip(&archive, &staging)?;
    } else {
        extract_tar_gz(&archive, &staging)?;
    }
    let extracted = fs::read_dir(&staging)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .find(|p| java_binary(p).is_file())
        .ok_or("the Temurin archive did not hold a java binary")?;
    if home.exists() {
        fs::remove_dir_all(&home).map_err(|e| format!("could not write {}: {e}", home.display()))?;
    }
    fs::rename(&extracted, &home).map_err(|e| format!("could not write {}: {e}", home.display()))?;
    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_file(&archive);
    inspect(&binary).ok_or_else(|| format!("{} is not a working java", binary.display()))
}

fn extract_tar_gz(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|e| format!("could not read {}: {e}", archive.display()))?;
    let gz = flate2::read::GzDecoder::new(file);
    tar::Archive::new(gz).unpack(dest).map_err(|e| format!("could not extract {}: {e}", archive.display()))
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<(), String> {
    let file = fs::File::open(archive).map_err(|e| format!("could not read {}: {e}", archive.display()))?;
    let mut zip =
        zip::ZipArchive::new(std::io::BufReader::new(file)).map_err(|e| format!("{} is not a zip file: {e}", archive.display()))?;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = f.enclosed_name() else { continue };
        let out = dest.join(name);
        if f.is_dir() {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut w = fs::File::create(&out).map_err(|e| e.to_string())?;
            std::io::copy(&mut f, &mut w).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn sha256(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::versions::VersionJson;

    #[test]
    fn java_versions_parse() {
        assert_eq!(parse_major("1.8.0_442"), Some(8));
        assert_eq!(parse_major("17.0.13"), Some(17));
        assert_eq!(parse_major("21"), Some(21));
        assert_eq!(parse_version_output("openjdk version \"21.0.5\" 2024-10-15\nOpenJDK Runtime"), Some(21));
    }

    #[test]
    fn required_major_follows_the_version_json_and_eras() {
        let mut v = VersionJson { id: "1.20.4".into(), ..Default::default() };
        assert_eq!(required_major(&v), 17);
        v.id = "1.20.5".into();
        assert_eq!(required_major(&v), 21);
        v.id = "1.16.5".into();
        assert_eq!(required_major(&v), 8);
        v.java_version.major_version = 25;
        assert_eq!(required_major(&v), 25);
    }

    #[test]
    fn required_major_handles_versions_without_the_leading_one() {
        let mut v = VersionJson { id: "26.3".into(), ..Default::default() };
        assert_eq!(required_major(&v), 21);
        v.id = "26.3-fabric".into();
        assert_eq!(required_major(&v), 21);
        v.id = "1.20.5-pre1".into();
        assert_eq!(required_major(&v), 21);
    }

    #[test]
    fn only_the_exact_java_major_is_chosen() {
        let make = |major| JavaInstall { binary: PathBuf::from(format!("/java{major}")), major };
        let installs = vec![make(8), make(17), make(21), make(25)];
        assert_eq!(choose_install(&installs, 8).unwrap().major, 8);
        assert_eq!(choose_install(&installs, 17).unwrap().major, 17);
        assert_eq!(choose_install(&installs, 20), None);
    }
}
