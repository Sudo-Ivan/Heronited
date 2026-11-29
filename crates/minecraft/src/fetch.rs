//! Verified streaming downloads to atomic destinations.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::Digest;

use crate::http;
use crate::Progress;

const TICK: Duration = Duration::from_millis(100);

/// The checksum a downloaded file must have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checksum<'a> {
    None,
    Sha1(&'a str),
    Sha256(&'a str),
    Sha512(&'a str),
}

pub(crate) fn sha1_file(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    Ok(sha1_smol::Sha1::from(bytes).digest().to_string())
}

pub(crate) fn sha512_file(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    Ok(hex(&sha2::Sha512::digest(&bytes)))
}

pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    Ok(hex(&sha2::Sha256::digest(&bytes)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn valid(path: &Path, checksum: Checksum<'_>) -> bool {
    if !path.is_file() {
        return false;
    }
    match checksum {
        Checksum::None => true,
        Checksum::Sha1(sum) => sha1_file(path).is_ok_and(|s| s.eq_ignore_ascii_case(sum)),
        Checksum::Sha256(sum) => sha256_file(path).is_ok_and(|s| s.eq_ignore_ascii_case(sum)),
        Checksum::Sha512(sum) => sha512_file(path).is_ok_and(|s| s.eq_ignore_ascii_case(sum)),
    }
}

/// Downloads `url` to `dest`, verifies it and renames it into place. A valid
/// existing file is reused; partial files are removed on error or cancel.
pub fn download(
    url: &str,
    dest: &Path,
    checksum: Checksum<'_>,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<PathBuf, String> {
    if valid(dest, checksum) {
        if let Ok(size) = fs::metadata(dest).map(|m| m.len()) {
            progress(Progress { done: size, total: size });
        }
        return Ok(dest.to_path_buf());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("the download was cancelled".into());
    }
    let mut resp = http::get_stream(url)?;
    let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0);
    let parent = dest.parent().ok_or_else(|| format!("{} has no parent", dest.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
    let part = part_path(dest);
    if part.exists() {
        let _ = fs::remove_file(&part);
    }
    let mut file = fs::File::create(&part).map_err(|e| format!("could not write {}: {e}", part.display()))?;
    let result = copy(resp.body_mut().with_config().limit(u64::MAX).reader(), &mut file, total, cancel, progress);
    drop(file);
    let result = result.and_then(|()| verify_and_move(&part, dest, checksum));
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result.map(|()| dest.to_path_buf())
}

fn copy(
    mut body: impl Read,
    file: &mut fs::File,
    total: u64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(Progress),
) -> Result<(), String> {
    use std::io::Write;
    let mut buf = vec![0u8; 128 * 1024];
    let mut done = 0u64;
    let mut last = Instant::now();
    progress(Progress { done, total });
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("the download was cancelled".into());
        }
        let n = body.read(&mut buf).map_err(|e| format!("the download stopped: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("could not write the download: {e}"))?;
        done += n as u64;
        if last.elapsed() >= TICK {
            last = Instant::now();
            progress(Progress { done, total });
        }
    }
    file.flush().map_err(|e| format!("could not write the download: {e}"))?;
    if total > 0 && done < total {
        return Err("the download stopped before the end".into());
    }
    progress(Progress { done, total: total.max(done) });
    Ok(())
}

fn verify_and_move(part: &Path, dest: &Path, checksum: Checksum<'_>) -> Result<(), String> {
    let bad = match checksum {
        Checksum::None => None,
        Checksum::Sha1(sum) if !sha1_file(part)?.eq_ignore_ascii_case(sum) => Some("sha1"),
        Checksum::Sha256(sum) if !sha256_file(part)?.eq_ignore_ascii_case(sum) => Some("sha256"),
        Checksum::Sha512(sum) if !sha512_file(part)?.eq_ignore_ascii_case(sum) => Some("sha512"),
        _ => None,
    };
    if let Some(kind) = bad {
        return Err(format!("the downloaded file's {kind} did not match"));
    }
    heronite_platform::fs::rename_replacing(part, dest).map_err(|e| format!("could not write {}: {e}", dest.display()))
}

fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".part");
    dest.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_sha512_before_moving() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("file.part");
        fs::write(&part, "abc").unwrap();
        let good: String = sha2::Sha512::digest(b"abc").iter().map(|b| format!("{b:02x}")).collect();
        verify_and_move(&part, &dir.path().join("file"), Checksum::Sha512(&good)).unwrap();
        fs::write(&part, "abc").unwrap();
        assert!(verify_and_move(&part, &dir.path().join("other"), Checksum::Sha512(&"0".repeat(128))).is_err());
    }
}
