//! Minecraft Java Edition log findings.

use regex::Regex;

use super::{log, Finding, Problem, EVIDENCE};

const JAVA_VERSION: &log::Pattern = &[&["unsupportedclassversionerror"], &["class file version"]];
const OUT_OF_MEMORY: &log::Pattern = &[&["outofmemoryerror"]];
const LIBRARIES: &log::Pattern = &[
    &["error in opening zip file"],
    &["zip end header not found"],
    &["could not find artifact"],
    &["missing library"],
    &["failed to download file"],
    &["failed to verify"],
];
const MOD_LOADING: &log::Pattern = &[&["mod loading has failed"]];
const INCOMPATIBLE_MODS: &log::Pattern = &[&["incompatible mod set"]];
const GRAPHICS: &log::Pattern = &[&["pixel format not accepted"], &["no suitable gpu"]];
const LINUX_GRAPHICS: &log::Pattern = &[&["glfw error 65543"], &["libgl error"]];

fn push(found: &mut Vec<Finding>, problem: Problem, out: &str, pattern: &log::Pattern) {
    let evidence = log::lines(out, pattern, EVIDENCE);
    if !evidence.is_empty() && !found.iter().any(|f| f.problem == problem) {
        found.push(Finding { problem, evidence, fixes: Vec::new(), sure: true });
    }
}

/// The Minecraft problems a game output shows.
pub(crate) fn minecraft(out: &str) -> Vec<Finding> {
    let mut found = Vec::new();
    let class_file = Regex::new(r"(?i)(?:UnsupportedClassVersionError|class file version)[\s\S]{0,180}?(\d+)\.0").unwrap();
    if let Some(caps) = class_file.captures(out) {
        let class: u32 = caps.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(65);
        let evidence = log::lines(out, JAVA_VERSION, EVIDENCE);
        if !evidence.is_empty() {
            found.push(Finding {
                problem: Problem::MinecraftWrongJava { needed: class.saturating_sub(44) },
                evidence,
                fixes: Vec::new(),
                sure: true,
            });
        }
    }
    push(&mut found, Problem::MinecraftOutOfMemory, out, OUT_OF_MEMORY);
    push(&mut found, Problem::MinecraftCorruptLibraries, out, LIBRARIES);
    push(&mut found, Problem::MinecraftModLoadingFailed, out, MOD_LOADING);
    push(&mut found, Problem::MinecraftIncompatibleMods, out, INCOMPATIBLE_MODS);
    push(&mut found, Problem::MinecraftGraphics, out, GRAPHICS);
    push(&mut found, Problem::MinecraftLinuxGraphics, out, LINUX_GRAPHICS);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrong_java_reports_the_required_major() {
        let log = "Exception in thread \"main\" java.lang.UnsupportedClassVersionError: net/minecraft/client/main/Main has been compiled by a more recent version of the Java Runtime (class file version 65.0)";
        let found = minecraft(log);
        assert!(matches!(found.first().map(|f| &f.problem), Some(Problem::MinecraftWrongJava { needed: 21 })));
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn out_of_memory_is_found() {
        let log = "java.lang.OutOfMemoryError: Java heap space\n\tat net.minecraft.client.main.Main.main(Main.java:12)";
        assert!(minecraft(log).iter().any(|f| f.problem == Problem::MinecraftOutOfMemory));
    }

    #[test]
    fn corrupt_libraries_are_found() {
        assert!(minecraft("error in opening zip file: libraries/com/example/lib.jar")
            .iter()
            .any(|f| f.problem == Problem::MinecraftCorruptLibraries));
        assert!(minecraft("Failed to download file. minecraft-1.21.4-client.jar")
            .iter()
            .any(|f| f.problem == Problem::MinecraftCorruptLibraries));
        assert!(minecraft("Could not find artifact com.example:lib:jar:1.0")
            .iter()
            .any(|f| f.problem == Problem::MinecraftCorruptLibraries));
    }

    #[test]
    fn loader_failures_are_found_separately() {
        assert!(minecraft("Mod Loading has failed\nnet.fabricmc.loader.impl.FormattedException")
            .iter()
            .any(|f| f.problem == Problem::MinecraftModLoadingFailed));
        assert!(minecraft("Incompatible mod set!\nnet.fabricmc.loader.impl.FormattedException")
            .iter()
            .any(|f| f.problem == Problem::MinecraftIncompatibleMods));
    }

    #[test]
    fn graphics_failures_are_found() {
        assert!(minecraft("GLFW error 65543: GLX: Failed to create context").iter().any(|f| f.problem == Problem::MinecraftLinuxGraphics));
        assert!(minecraft("libGL error: failed to load driver: iris").iter().any(|f| f.problem == Problem::MinecraftLinuxGraphics));
        assert!(minecraft("pixel format not accepted").iter().any(|f| f.problem == Problem::MinecraftGraphics));
        assert!(minecraft("No suitable GPU found").iter().any(|f| f.problem == Problem::MinecraftGraphics));
    }

    #[test]
    fn normal_logs_have_no_findings() {
        assert!(minecraft("[12:00:00] [Render thread/INFO]: Setting user: Steve").is_empty());
    }
}
