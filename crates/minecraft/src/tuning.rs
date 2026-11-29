//! `options.txt`, JVM tuning presets, crash reports, screenshots and logs.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use flate2::read::GzDecoder;

use crate::{Instance, Root};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// Original order and unknown keys are preserved here.
    pub entries: Vec<(String, String)>,
}

impl Options {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        if let Some((_, old)) = self.entries.iter_mut().find(|(k, _)| k == key) {
            *old = value;
        } else {
            self.entries.push((key.into(), value));
        }
    }

    pub fn parse(text: &str) -> Self {
        Self {
            entries: text
                .lines()
                .filter(|line| !line.trim().is_empty())
                .map(|line| line.split_once(':').map(|(k, v)| (k.into(), v.into())).unwrap_or_else(|| (line.into(), String::new())))
                .collect(),
        }
    }

    pub fn render(&self) -> String {
        let mut out = self.entries.iter().map(|(k, v)| format!("{k}:{v}\n")).collect::<String>();
        if !self.entries.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        out
    }

    pub fn fov(&self) -> Option<f32> {
        self.get("fov").and_then(|v| v.parse().ok())
    }
    pub fn render_distance(&self) -> Option<u32> {
        self.get("renderDistance").and_then(|v| v.parse().ok())
    }
    pub fn max_fps(&self) -> Option<u32> {
        self.get("maxFps").and_then(|v| v.parse().ok())
    }
    pub fn gui_scale(&self) -> Option<u32> {
        self.get("guiScale").and_then(|v| v.parse().ok())
    }
    pub fn language(&self) -> Option<&str> {
        self.get("lang")
    }
    pub fn fullscreen(&self) -> Option<bool> {
        self.get("fullscreen").map(|v| v == "true")
    }
    pub fn gamma(&self) -> Option<f32> {
        self.get("gamma").and_then(|v| v.parse().ok())
    }
    pub fn master_volume(&self) -> Option<f32> {
        self.get("soundCategory_master").or(self.get("musicVolume")).and_then(|v| v.parse().ok())
    }
}

pub fn options_file(root: &Root, instance: &Instance) -> PathBuf {
    instance.game_dir(root).join("options.txt")
}

pub fn load_options(root: &Root, instance: &Instance) -> Result<Options, String> {
    let file = options_file(root, instance);
    if !file.is_file() {
        return Ok(Options::default());
    }
    Ok(Options::parse(&fs::read_to_string(&file).map_err(|e| format!("could not read {}: {e}", file.display()))?))
}

pub fn save_options(root: &Root, instance: &Instance, options: &Options) -> Result<(), String> {
    let file = options_file(root, instance);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    heronite_data::temps::write_atomic(&file, options.render().as_bytes(), None)
        .map_err(|e| format!("could not write {}: {e}", file.display()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JvmPreset {
    pub id: &'static str,
    pub name: &'static str,
    pub args: &'static [&'static str],
    pub java21: bool,
}

pub fn jvm_presets() -> Vec<JvmPreset> {
    vec![
        JvmPreset {
            id: "default",
            name: "Default G1GC",
            args: &["-XX:+UseG1GC", "-XX:+ParallelRefProcEnabled", "-XX:MaxGCPauseMillis=200"],
            java21: false,
        },
        JvmPreset {
            id: "aikar",
            name: "Aikar's flags",
            args: &[
                "-XX:+UseG1GC",
                "-XX:+ParallelRefProcEnabled",
                "-XX:MaxGCPauseMillis=200",
                "-XX:+UnlockExperimentalVMOptions",
                "-XX:+DisableExplicitGC",
                "-XX:+AlwaysPreTouch",
                "-XX:G1NewSizePercent=30",
                "-XX:G1MaxNewSizePercent=40",
                "-XX:G1HeapRegionSize=8M",
                "-XX:G1ReservePercent=20",
                "-XX:G1HeapWastePercent=5",
                "-XX:G1MixedGCCountTarget=4",
                "-XX:InitiatingHeapOccupancyPercent=15",
                "-XX:G1MixedGCLiveThresholdPercent=90",
                "-XX:G1RSetUpdatingPauseTimePercent=5",
                "-XX:SurvivorRatio=32",
            ],
            java21: false,
        },
        JvmPreset { id: "zgc", name: "Generational ZGC (Java 21+)", args: &["-XX:+UseZGC", "-XX:+ZGenerational"], java21: true },
        JvmPreset { id: "low-memory", name: "Low memory", args: &["-XX:+UseSerialGC", "-XX:MaxRAMPercentage=75"], java21: false },
    ]
}

/// Memory recommendation in MB: vanilla stays light, mods add budget, and
/// the answer never exceeds half the machine or 16 GB.
pub fn recommend_memory(system_ram_mb: u32, mod_count: usize, modded: bool) -> u32 {
    let base = if modded { 4096 } else { 2048 };
    let mods = (mod_count as u32 / 20).min(12) * 512;
    let wanted = (base + mods).clamp(if modded { 4096 } else { 2048 }, 16384);
    wanted.min((system_ram_mb / 2).max(2048))
}

#[derive(Debug, Clone, PartialEq)]
pub struct CrashReport {
    pub path: PathBuf,
    pub file_name: String,
    pub modified: u64,
    pub description: String,
    pub first_lines: String,
    pub mod_hints: Vec<String>,
    pub java_error: bool,
}

pub fn parse_crash(text: &str) -> (String, Vec<String>) {
    let mut description = String::new();
    let mut hints = Vec::new();
    let mut suspected = false;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("Description:") {
            description = value.trim().into();
        }
        if line.starts_with("Suspected Mod") || line.starts_with("Suspected Mods") {
            suspected = true;
            if let Some((_, value)) = line.split_once(':') {
                push_hint(&mut hints, value);
            }
            continue;
        }
        if suspected {
            if line.trim().is_empty() {
                suspected = false;
            } else if line.contains("Mod") || line.contains("mod") || line.contains("(") {
                push_hint(&mut hints, line);
            }
        }
    }
    (description, hints)
}

fn push_hint(hints: &mut Vec<String>, line: &str) {
    let clean = line.trim().trim_matches(|c| c == '-').trim();
    if !clean.is_empty() && !hints.iter().any(|h| h == clean) {
        hints.push(clean.chars().take(160).collect());
    }
}

fn mtime(path: &Path) -> u64 {
    fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn crash_reports(root: &Root, instance: &Instance) -> Vec<CrashReport> {
    let game = instance.game_dir(root);
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(game.join("crash-reports")) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|x| x == "txt") {
                out.push(read_crash(path, false));
            }
        }
    }
    if let Ok(entries) = fs::read_dir(&game) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("hs_err_pid"))
                && path.extension().is_some_and(|x| x == "log")
            {
                out.push(read_crash(path, true));
            }
        }
    }
    out.sort_by_key(|item| std::cmp::Reverse(item.modified));
    out
}

fn read_crash(path: PathBuf, java_error: bool) -> CrashReport {
    let text = fs::read_to_string(&path).unwrap_or_default();
    let (description, mod_hints) = parse_crash(&text);
    CrashReport {
        file_name: path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        modified: mtime(&path),
        description,
        first_lines: text.lines().take(8).collect::<Vec<_>>().join("\n"),
        mod_hints,
        java_error,
        path,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub path: PathBuf,
    pub file_name: String,
    pub modified: u64,
    pub bytes: u64,
}

pub fn screenshots(root: &Root, instance: &Instance) -> Vec<Screenshot> {
    let dir = instance.game_dir(root).join("screenshots");
    let mut out: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
            if !matches!(ext.as_str(), "png" | "jpg" | "jpeg") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some(Screenshot {
                file_name: entry.file_name().to_string_lossy().into_owned(),
                modified: mtime(&path),
                bytes: meta.len(),
                path,
            })
        })
        .collect();
    out.sort_by_key(|item| std::cmp::Reverse(item.modified));
    out
}

pub fn delete_screenshot(path: &Path) -> Result<(), String> {
    fs::remove_file(path).map_err(|e| format!("could not delete {}: {e}", path.display()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    pub path: PathBuf,
    pub file_name: String,
    pub modified: u64,
    pub bytes: u64,
}

pub fn logs(root: &Root, instance: &Instance) -> Vec<LogFile> {
    let dir = instance.game_dir(root).join("logs");
    let mut out: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if !(name.ends_with(".log") || name.ends_with(".log.gz")) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some(LogFile { file_name: name, modified: mtime(&path), bytes: meta.len(), path })
        })
        .collect();
    out.sort_by_key(|item| std::cmp::Reverse(item.modified));
    out
}

pub fn read_log_tail(path: &Path, max_bytes: usize) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    let text = if path.extension().is_some_and(|x| x == "gz") {
        let mut out = Vec::new();
        GzDecoder::new(bytes.as_slice()).read_to_end(&mut out).map_err(|e| format!("the compressed log is corrupt: {e}"))?;
        String::from_utf8_lossy(&out).into_owned()
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let start = text.len().saturating_sub(max_bytes);
    Ok(text[start..].into())
}

pub fn search_log(text: &str, needle: &str) -> Vec<String> {
    if needle.trim().is_empty() {
        return text.lines().map(str::to_string).collect();
    }
    let needle = needle.to_lowercase();
    text.lines().filter(|line| line.to_lowercase().contains(&needle)).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_preserve_unknown_order() {
        let mut o = Options::parse("custom:x\nfov:0.5\nrenderDistance:12\n");
        o.set("renderDistance", "16");
        o.set("lang", "en_us");
        assert_eq!(o.render(), "custom:x\nfov:0.5\nrenderDistance:16\nlang:en_us\n");
        assert_eq!(o.render_distance(), Some(16));
    }

    #[test]
    fn memory_recommendation_is_bounded() {
        assert_eq!(recommend_memory(8192, 0, false), 2048);
        assert_eq!(recommend_memory(32768, 120, true), 7168);
        assert!(recommend_memory(4096, 500, true) <= 4096);
    }

    #[test]
    fn compressed_log_tail_decodes() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("old.log.gz");
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(b"first\nsecond\n").unwrap();
        fs::write(&path, encoder.finish().unwrap()).unwrap();
        assert_eq!(read_log_tail(&path, 1024).unwrap(), "first\nsecond\n");
        assert_eq!(search_log("alpha\nbeta\n", "bet"), vec!["beta"]);
    }

    #[test]
    fn parses_crash_mod_hints() {
        let sample = "---- Minecraft Crash Report ----\nDescription: Ticking block entity\n\nSuspected Mods: \n\tBroken Mod (brokenmod), Version: 1.0\n\nDetails:\n";
        let (description, hints) = parse_crash(sample);
        assert_eq!(description, "Ticking block entity");
        assert!(hints.iter().any(|h| h.contains("Broken Mod")));
    }
}
