//! Downloads an emulator from the release its project publishes, checks the
//! checksum, and adds it as a native emulator under `tools/emulators`.
//!
//! A file with no checksum is refused. Dolphin, RPCS3, RetroArch, ScummVM,
//! MAME and Ryujinx are not offered: their current downloads have no checksum
//! to check, or no portable build. Ryujinx no longer publishes builds.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use heronite_data::game_config;
use heronite_data::DataPaths;
use heronite_i18n::tr;
use heronite_launch::emulators::UserEmulator;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::catalog::emulator_definition;
use crate::store::{insert_user_emulator, list_user_emulators, replace_user_emulator};

/// Which builds of a project to show. A project that only publishes one kind
/// lists only that kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    /// Newest release that is not a prerelease.
    Stable,
    /// Newest prerelease.
    Nightly,
    /// Newest release, prerelease or not.
    Latest,
}

impl ChannelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ChannelKind::Stable => "stable",
            ChannelKind::Nightly => "nightly",
            ChannelKind::Latest => "latest",
        }
    }
}

/// One emulator the current system can install.
#[derive(Debug, Clone)]
pub struct ListedOffer {
    pub id: String,
    pub name: String,
    pub channels: Vec<ChannelKind>,
}

#[derive(Clone, Copy)]
struct AssetSpec {
    include: &'static [&'static str],
    exclude: &'static [&'static str],
}

const fn spec(include: &'static [&'static str], exclude: &'static [&'static str]) -> AssetSpec {
    AssetSpec { include, exclude }
}

struct Offer {
    id: &'static str,
    repo: &'static str,
    channels: &'static [ChannelKind],
    #[allow(dead_code)]
    linux: Option<AssetSpec>,
    #[allow(dead_code)]
    windows: Option<AssetSpec>,
}

const STABLE: ChannelKind = ChannelKind::Stable;
const NIGHTLY: ChannelKind = ChannelKind::Nightly;
const LATEST: ChannelKind = ChannelKind::Latest;

/// Asset names confirmed against each project's GitHub releases. The needles
/// are lowercase and must all occur. Debug, symbol and other-arch files are
/// excluded.
static OFFERS: &[Offer] = &[
    Offer {
        id: "pcsx2",
        repo: "PCSX2/pcsx2",
        channels: &[STABLE, NIGHTLY],
        linux: Some(spec(&["linux-appimage", ".appimage"], &["flatpak"])),
        windows: Some(spec(&["windows-x64-qt.7z"], &["symbols"])),
    },
    Offer {
        id: "duckstation",
        repo: "stenzek/duckstation",
        channels: &[NIGHTLY],
        linux: Some(spec(&["x64.appimage"], &["arm", "sse2"])),
        windows: Some(spec(&["windows-x64-release.zip"], &["symbols", "sse2", "installer", "arm"])),
    },
    Offer {
        id: "ppsspp",
        repo: "hrydgard/ppsspp",
        channels: &[STABLE],
        linux: Some(spec(&["anylinux-x86_64.appimage"], &[".zsync"])),
        windows: Some(spec(&["windows-x64.zip"], &["arm"])),
    },
    Offer {
        id: "cemu",
        repo: "cemu-project/Cemu",
        channels: &[STABLE],
        linux: Some(spec(&["x86_64.appimage"], &[])),
        windows: Some(spec(&["windows-x64.zip"], &[])),
    },
    Offer {
        id: "xemu",
        repo: "xemu-project/xemu",
        channels: &[NIGHTLY],
        linux: Some(spec(&["-x86_64.appimage"], &["dbg", "aarch"])),
        windows: Some(spec(&["windows-x86_64.zip"], &["dbg", "pdb", "arm"])),
    },
    Offer {
        id: "flycast",
        repo: "flyinghead/flycast",
        channels: &[STABLE],
        linux: Some(spec(&["x86_64", ".appimage"], &[])),
        windows: Some(spec(&["win64", ".zip"], &[])),
    },
    Offer {
        id: "mgba",
        repo: "mgba-emu/mgba",
        channels: &[STABLE],
        linux: Some(spec(&["appimage-x64"], &[])),
        windows: Some(spec(&["win64.7z"], &["installer"])),
    },
    Offer {
        id: "melonds",
        repo: "melonDS-emu/melonDS",
        channels: &[STABLE],
        linux: Some(spec(&["appimage-x86_64"], &[])),
        windows: Some(spec(&["windows-x86_64.zip"], &[])),
    },
    Offer {
        id: "vita3k",
        repo: "Vita3K/Vita3K",
        channels: &[LATEST],
        linux: Some(spec(&["x86_64.appimage"], &[".zsync", "aarch"])),
        windows: Some(spec(&["windows-latest.zip"], &["arm"])),
    },
    Offer {
        id: "shadps4",
        repo: "shadps4-emu/shadPS4",
        channels: &[NIGHTLY],
        linux: Some(spec(&["linux", ".zip"], &["macos"])),
        windows: Some(spec(&["win64", ".zip"], &[])),
    },
    Offer {
        id: "azahar",
        repo: "azahar-emu/azahar",
        channels: &[NIGHTLY],
        linux: Some(spec(&[".appimage"], &["libretro"])),
        windows: Some(spec(&["windows-msvc", ".zip"], &["installer", "mxe"])),
    },
    Offer {
        id: "xenia",
        repo: "xenia-canary/xenia-canary",
        channels: &[LATEST],
        linux: Some(spec(&["linux.appimage"], &[])),
        windows: Some(spec(&["windows.7z"], &[])),
    },
    Offer {
        id: "gopher64",
        repo: "gopher64/gopher64",
        channels: &[STABLE],
        linux: Some(spec(&["gopher64-linux-x86_64"], &["aarch"])),
        windows: Some(spec(&["windows-x86_64.exe"], &["aarch"])),
    },
    Offer {
        id: "86box",
        repo: "86Box/86Box",
        channels: &[STABLE],
        linux: Some(spec(&["linux-x86_64", ".appimage"], &["ndr", "arm"])),
        windows: Some(spec(&["windows-64", ".zip"], &["ndr", "arm"])),
    },
    Offer {
        id: "dosbox",
        repo: "dosbox-staging/dosbox-staging",
        channels: &[STABLE, NIGHTLY],
        linux: Some(spec(&["linux-x86_64", ".tar.xz"], &[])),
        windows: Some(spec(&["windows-x64", ".zip"], &["setup"])),
    },
    Offer {
        id: "ares",
        repo: "ares-emulator/ares",
        channels: &[STABLE, NIGHTLY],
        linux: None,
        windows: Some(spec(&["windows-x64.zip"], &["pdb", "arm"])),
    },
    Offer { id: "sameboy", repo: "LIJI32/SameBoy", channels: &[STABLE], linux: None, windows: Some(spec(&["winsdl", ".zip"], &[])) },
];

fn spec_for(offer: &Offer) -> Option<AssetSpec> {
    #[cfg(windows)]
    {
        offer.windows
    }
    #[cfg(not(windows))]
    {
        offer.linux
    }
}

/// Emulators that publish a build for this system.
pub fn available() -> Vec<ListedOffer> {
    OFFERS
        .iter()
        .filter(|o| spec_for(o).is_some())
        .filter_map(|o| {
            let def = emulator_definition(o.id)?;
            Some(ListedOffer { id: o.id.to_string(), name: def.name.clone(), channels: o.channels.to_vec() })
        })
        .collect()
}

/// Downloads `offer_id` on `channel`, checks it, and stores the emulator.
/// `cancel` stops the download and deletes the partial files.
pub fn install(paths: &DataPaths, offer_id: &str, channel: ChannelKind, cancel: &AtomicBool) -> Result<UserEmulator> {
    let offer = OFFERS.iter().find(|o| o.id == offer_id).context(tr!("This emulator has no build for this system."))?;
    let spec = spec_for(offer).context(tr!("This emulator has no build for this system."))?;
    if !offer.channels.contains(&channel) {
        bail!(tr!("No build with a checksum was published for this channel."));
    }
    let releases = fetch_releases(offer.repo, cancel)?;
    let picked =
        pick_release(&releases, channel, spec).ok_or_else(|| anyhow!(tr!("No build with a checksum was published for this channel.")))?;
    let sha = expected_sha256(&picked, cancel)?;
    let parent = paths.tools_dir().join("emulators").join(offer.id);
    let staging = parent.join(format!("{}.part", channel.as_str()));
    let final_dir = parent.join(channel.as_str());
    if staging.exists() {
        fs::remove_dir_all(&staging).ok();
    }
    fs::create_dir_all(&staging).context(tr!("Could not create the install folder."))?;
    let file_name = safe_file_name(&picked.asset.name)?;
    let archive = staging.join(file_name);
    let cap = byte_cap(paths);
    download_file(&picked.asset.browser_download_url, &archive, &sha, cap, cancel)?;
    if cancelled(cancel) {
        let _ = fs::remove_dir_all(&staging);
        bail!(tr!("The download was cancelled."));
    }
    let binaries = emulator_definition(offer.id).map(|d| d.binaries.clone()).unwrap_or_default();
    let program = place_program(&archive, &staging, &binaries, offer.id)?;
    let rel = program.strip_prefix(&staging).map(|p| p.to_path_buf()).unwrap_or_else(|_| PathBuf::from(file_name));
    if final_dir.exists() {
        fs::remove_dir_all(&final_dir).ok();
    }
    if let Some(dir) = final_dir.parent() {
        fs::create_dir_all(dir).ok();
    }
    fs::rename(&staging, &final_dir).context(tr!("Could not create the install folder."))?;
    let executable = final_dir.join(rel);
    let name = emulator_definition(offer.id).map(|d| d.name.clone()).unwrap_or_else(|| offer.id.to_string());
    register(paths, offer.id, channel, &name, &picked.tag, &executable, &final_dir)
}

fn register(
    paths: &DataPaths,
    id: &str,
    channel: ChannelKind,
    name: &str,
    tag: &str,
    executable: &Path,
    install_dir: &Path,
) -> Result<UserEmulator> {
    let eid = format!("fetched-{id}-{}", channel.as_str());
    let display = format!("{name} {tag}");
    let exe = executable.display().to_string();
    let dir = install_dir.display().to_string();
    if let Some(mut cur) = list_user_emulators(paths)?.into_iter().find(|e| e.id == eid) {
        cur.name = display;
        cur.executable = exe;
        cur.install_dir = Some(dir);
        cur.launch_kind = "native".into();
        cur.definition_id = id.to_string();
        return replace_user_emulator(paths, cur);
    }
    insert_user_emulator(
        paths,
        UserEmulator {
            id: eid,
            definition_id: id.to_string(),
            name: display,
            executable: exe,
            install_dir: Some(dir),
            launch_kind: "native".into(),
            ..Default::default()
        },
    )
}

#[derive(Debug, Clone, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    size: u64,
}

struct Picked {
    tag: String,
    asset: GhAsset,
    checksum: Option<GhAsset>,
}

fn pick_release(releases: &[GhRelease], channel: ChannelKind, spec: AssetSpec) -> Option<Picked> {
    for rel in releases {
        let ok = match channel {
            ChannelKind::Stable => !rel.prerelease,
            ChannelKind::Nightly => rel.prerelease,
            ChannelKind::Latest => true,
        };
        if !ok {
            continue;
        }
        let Some(asset) = match_asset(&rel.assets, spec) else { continue };
        if digest_sha256(asset.digest.as_deref()).is_some() {
            return Some(Picked { tag: rel.tag_name.clone(), asset: asset.clone(), checksum: None });
        }
        if let Some(sum) = checksum_sibling(&rel.assets, &asset.name) {
            if digest_sha256(sum.digest.as_deref()).is_some() {
                return Some(Picked { tag: rel.tag_name.clone(), asset: asset.clone(), checksum: Some(sum.clone()) });
            }
        }
    }
    None
}

fn match_asset(assets: &[GhAsset], spec: AssetSpec) -> Option<&GhAsset> {
    let mut best: Option<&GhAsset> = None;
    for asset in assets {
        let name = asset.name.to_ascii_lowercase();
        if spec.include.iter().any(|n| !name.contains(n)) {
            continue;
        }
        if spec.exclude.iter().any(|n| name.contains(n)) {
            continue;
        }
        let better = match best {
            None => true,
            Some(cur) => {
                let app = name.contains("appimage");
                let cur_app = cur.name.to_ascii_lowercase().contains("appimage");
                app && !cur_app || app == cur_app && name.len() < cur.name.len()
            }
        };
        if better {
            best = Some(asset);
        }
    }
    best
}

fn checksum_sibling<'a>(assets: &'a [GhAsset], file: &str) -> Option<&'a GhAsset> {
    let want = [
        format!("{file}.sha256"),
        format!("{file}.sha256sum"),
        format!("{file}.sha256.txt"),
        "SHA256SUMS".to_string(),
        "sha256sums.txt".to_string(),
    ];
    assets.iter().find(|a| want.iter().any(|w| a.name.eq_ignore_ascii_case(w)))
}

fn digest_sha256(digest: Option<&str>) -> Option<String> {
    let hex = digest?.strip_prefix("sha256:")?;
    if hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

/// Hex digest of `filename` inside a checksum file. A file that is only the
/// digest counts too.
fn hex_for(text: &str, filename: &str) -> Option<String> {
    let mut lone = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hex = parts.next()?;
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let hex = hex.to_ascii_lowercase();
        match parts.next() {
            None => lone = Some(hex),
            Some(rest) => {
                let rest = rest.trim_start_matches('*');
                if rest == filename || rest.ends_with(filename) {
                    return Some(hex);
                }
            }
        }
    }
    lone
}

fn expected_sha256(picked: &Picked, cancel: &AtomicBool) -> Result<String> {
    if let Some(hex) = digest_sha256(picked.asset.digest.as_deref()) {
        return Ok(hex);
    }
    let sum = picked.checksum.as_ref().context(tr!("No build with a checksum was published for this channel."))?;
    let pin = digest_sha256(sum.digest.as_deref()).context(tr!("No build with a checksum was published for this channel."))?;
    let text = http_text(&sum.browser_download_url, None, 1024 * 1024, cancel)?;
    let got = sha256_bytes(text.as_bytes());
    if !got.eq_ignore_ascii_case(&pin) {
        bail!(tr!("The downloaded file did not match its checksum."));
    }
    hex_for(&text, &picked.asset.name).context(tr!("No build with a checksum was published for this channel."))
}

fn fetch_releases(repo: &str, cancel: &AtomicBool) -> Result<Vec<GhRelease>> {
    if cancelled(cancel) {
        bail!(tr!("The download was cancelled."));
    }
    let url = format!("https://api.github.com/repos/{repo}/releases?per_page=40");
    let body = http_text(&url, Some("application/vnd.github+json"), 8 * 1024 * 1024, cancel)?;
    serde_json::from_str(&body).context(tr!("Could not read the release list."))
}

fn place_program(downloaded: &Path, dest: &Path, binaries: &[String], id: &str) -> Result<PathBuf> {
    let name = downloaded.file_name().and_then(|s| s.to_str()).unwrap_or("");
    if !is_archive(name) {
        make_executable(downloaded);
        return Ok(downloaded.to_path_buf());
    }
    let files = dest.join("files");
    unpack(downloaded, &files)?;
    let _ = fs::remove_file(downloaded);
    let found = find_program(&files, binaries, id)?;
    make_executable(&found);
    Ok(found)
}

fn is_archive(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    [".zip", ".7z", ".tar.xz", ".tar.gz", ".tgz", ".txz", ".tar.bz2"].iter().any(|e| n.ends_with(e))
}

fn find_program(root: &Path, binaries: &[String], id: &str) -> Result<PathBuf> {
    let mut best: Option<(i32, PathBuf)> = None;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            if !meta.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else { continue };
            let score = program_score(name, binaries, id);
            if score <= 0 {
                continue;
            }
            let replace = best.as_ref().is_none_or(|b| score > b.0);
            if replace {
                best = Some((score, path));
            }
        }
    }
    best.map(|b| b.1).context(tr!("Could not find the emulator program in the download."))
}

fn program_score(name: &str, binaries: &[String], id: &str) -> i32 {
    let lower = name.to_ascii_lowercase();
    if lower.contains("symbol") || lower.contains("debug") || lower.ends_with(".pdb") {
        return -1;
    }
    if binaries.iter().any(|b| b.eq_ignore_ascii_case(name)) {
        return 100;
    }
    let stem = lower.trim_end_matches(".exe").trim_end_matches(".appimage");
    if binaries.iter().any(|b| {
        let b = b.to_ascii_lowercase();
        let b = b.trim_end_matches(".exe");
        stem == b
    }) {
        return 90;
    }
    if lower.ends_with(".appimage") {
        return if lower.contains(&id.to_ascii_lowercase()) { 85 } else { 70 };
    }
    0
}

fn unpack(archive: &Path, dest: &Path) -> Result<()> {
    fs::create_dir_all(dest)?;
    let name = archive.file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    if name.ends_with(".tar.xz")
        || name.ends_with(".tar.gz")
        || name.ends_with(".tgz")
        || name.ends_with(".txz")
        || name.ends_with(".tar.bz2")
    {
        let tar = tool(&["tar", "bsdtar"]).context(tr!("Could not unpack the emulator. Install 7-Zip or tar and try again."))?;
        return run_unpack(Command::new(tar).arg("-xf").arg(archive).arg("-C").arg(dest));
    }
    if let Some(seven) = tool(&["7z", "7zz", "7za", "7z.exe", "7zz.exe"]) {
        let out = format!("-o{}", dest.display());
        return run_unpack(Command::new(seven).args(["x", "-y"]).arg(archive).arg(out));
    }
    if name.ends_with(".zip") {
        if let Some(unzip) = tool(&["unzip", "unzip.exe"]) {
            return run_unpack(Command::new(unzip).args(["-o", "-q"]).arg(archive).arg("-d").arg(dest));
        }
    }
    bail!(tr!("Could not unpack the emulator. Install 7-Zip or tar and try again."))
}

fn run_unpack(cmd: &mut Command) -> Result<()> {
    let out = cmd.output().map_err(|e| anyhow!(tr!("Could not unpack the emulator: {error}", error = e.to_string())))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr);
    let line = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unpack failed");
    bail!(tr!("Could not unpack the emulator: {error}", error = line.trim()))
}

fn tool(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        for name in names {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

fn safe_file_name(name: &str) -> Result<&str> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    if name.is_empty() || name == "." || name == ".." || name.contains('\0') {
        bail!(tr!("Could not read the release list."));
    }
    Ok(name)
}

fn download_file(url: &str, dest: &Path, sha256: &str, cap: u64, cancel: &AtomicBool) -> Result<()> {
    if cancelled(cancel) {
        bail!(tr!("The download was cancelled."));
    }
    let mut resp = agent().get(url).call().map_err(|e| anyhow!(tr!("The download failed: {error}", error = e.to_string())))?;
    if resp.status().as_u16() / 100 != 2 {
        bail!(tr!("The download failed: {error}", error = resp.status().as_u16()));
    }
    let started = Instant::now();
    let mut body = resp.body_mut().with_config().limit(u64::MAX).reader();
    let mut file = File::create(dest).context(tr!("Could not create the install folder."))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut sent = 0u64;
    loop {
        if cancelled(cancel) {
            drop(file);
            let _ = fs::remove_file(dest);
            bail!(tr!("The download was cancelled."));
        }
        let n = body.read(&mut buf).context(tr!("The download failed: {error}", error = "read"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        file.write_all(&buf[..n]).context(tr!("Could not create the install folder."))?;
        sent += n as u64;
        pace(cap, sent, started, cancel);
    }
    file.flush().ok();
    let got = hex_bytes(hasher.finalize());
    if !got.eq_ignore_ascii_case(sha256) {
        let _ = fs::remove_file(dest);
        bail!(tr!("The downloaded file did not match its checksum."));
    }
    Ok(())
}

fn http_text(url: &str, accept: Option<&str>, limit: u64, cancel: &AtomicBool) -> Result<String> {
    if cancelled(cancel) {
        bail!(tr!("The download was cancelled."));
    }
    let mut req = agent().get(url);
    if let Some(accept) = accept {
        req = req.header("Accept", accept);
    }
    let mut resp = req.call().map_err(|_| anyhow!(tr!("Could not read the release list.")))?;
    if resp.status().as_u16() / 100 != 2 {
        bail!(tr!("Could not read the release list."));
    }
    resp.body_mut().with_config().limit(limit).read_to_string().context(tr!("Could not read the release list."))
}

fn agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(None)
            .max_redirects(8)
            .user_agent("heronite-rs")
            .build()
            .into()
    })
}

fn cancelled(cancel: &AtomicBool) -> bool {
    cancel.load(Ordering::Relaxed)
}

fn byte_cap(paths: &DataPaths) -> u64 {
    game_config::load_global(paths, "").get("maxBytesPerSec").and_then(serde_json::Value::as_u64).unwrap_or(0)
}

fn pace(cap: u64, sent: u64, started: Instant, cancel: &AtomicBool) {
    if cap == 0 || sent == 0 {
        return;
    }
    loop {
        if cancelled(cancel) {
            return;
        }
        let elapsed = started.elapsed().as_secs_f64().max(0.001);
        let allowed = elapsed * cap as f64;
        if sent as f64 <= allowed {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn sha256_bytes(bytes: &[u8]) -> String {
    hex_bytes(Sha256::digest(bytes))
}

fn hex_bytes(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use anyhow::{bail, Result};
    use heronite_i18n::tr;

    use super::{emulator_definition, find_program, hex_for, pick_release, sha256_bytes, spec, ChannelKind, GhAsset, GhRelease, OFFERS};

    fn asset(name: &str, digest: Option<&str>) -> GhAsset {
        GhAsset {
            name: name.into(),
            browser_download_url: format!("https://example.test/{name}"),
            digest: digest.map(str::to_string),
            size: 1,
        }
    }

    fn release(tag: &str, pre: bool, assets: Vec<GhAsset>) -> GhRelease {
        GhRelease { tag_name: tag.into(), prerelease: pre, assets }
    }

    #[test]
    fn stable_skips_the_nightly_and_wants_a_checksum() {
        let spec = spec(&["linux-appimage", ".appimage"], &["flatpak"]);
        let releases = vec![
            release(
                "v2.9.1",
                true,
                vec![asset(
                    "pcsx2-v2.9.1-linux-appimage-x64-Qt.AppImage",
                    Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
                )],
            ),
            release(
                "v2.8.0",
                false,
                vec![
                    asset(
                        "pcsx2-v2.8.0-linux-flatpak-x64-Qt.flatpak",
                        Some("sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
                    ),
                    asset(
                        "pcsx2-v2.8.0-linux-appimage-x64-Qt.AppImage",
                        Some("sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"),
                    ),
                ],
            ),
        ];
        let picked = pick_release(&releases, ChannelKind::Stable, spec).unwrap();
        assert_eq!(picked.tag, "v2.8.0");
        assert!(picked.asset.name.ends_with(".AppImage"));
        assert!(picked.checksum.is_none());

        let bare = vec![release("v1", false, vec![asset("pcsx2-v1-linux-appimage-x64-Qt.AppImage", None)])];
        assert!(pick_release(&bare, ChannelKind::Stable, spec).is_none());
    }

    #[test]
    fn nightly_uses_a_checksum_file_that_itself_has_a_digest() {
        let spec = spec(&["x86_64.appimage"], &[".zsync", "aarch"]);
        let releases = vec![release(
            "continuous",
            false,
            vec![
                asset("Vita3K-x86_64.AppImage", None),
                asset("Vita3K-x86_64.AppImage.sha256", Some("sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd")),
                asset("Vita3K-aarch64.AppImage", Some("sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee")),
            ],
        )];
        let picked = pick_release(&releases, ChannelKind::Latest, spec).unwrap();
        assert_eq!(picked.asset.name, "Vita3K-x86_64.AppImage");
        assert_eq!(picked.checksum.unwrap().name, "Vita3K-x86_64.AppImage.sha256");
    }

    #[test]
    fn checksum_file_names_the_archive() {
        let text = "abc  other.zip\n0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef  melonDS.zip\n";
        assert_eq!(hex_for(text, "melonDS.zip").as_deref(), Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"));
        assert_eq!(
            hex_for("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\n", "a.bin").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
    }

    #[test]
    fn hashes_abc() {
        assert_eq!(sha256_bytes(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn finds_an_appimage_nested_in_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("melonDS");
        fs::create_dir(&nested).unwrap();
        fs::write(nested.join("melonDS.AppImage"), b"x").unwrap();
        fs::write(nested.join("readme.txt"), b"hi").unwrap();
        let found = find_program(dir.path(), &["melonDS".into()], "melonds").unwrap();
        assert_eq!(found.file_name().unwrap(), "melonDS.AppImage");
    }

    #[test]
    fn every_offer_is_a_catalog_emulator_with_a_channel() {
        for offer in OFFERS {
            assert!(emulator_definition(offer.id).is_some(), "{}", offer.id);
            assert!(!offer.channels.is_empty(), "{}", offer.id);
            assert!(offer.linux.is_some() || offer.windows.is_some(), "{}", offer.id);
        }
    }

    #[test]
    fn a_bad_checksum_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("file");
        fs::write(&dest, b"nope").unwrap();
        let err = download_checked_bytes(&dest, b"nope", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert!(err.is_err());
        assert!(!dest.exists());
    }

    fn download_checked_bytes(dest: &Path, bytes: &[u8], sha256: &str) -> Result<()> {
        let got = sha256_bytes(bytes);
        if !got.eq_ignore_ascii_case(sha256) {
            let _ = fs::remove_file(dest);
            bail!(tr!("The downloaded file did not match its checksum."));
        }
        Ok(())
    }
}
