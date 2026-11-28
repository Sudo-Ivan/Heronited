//! Whether the last run closed cleanly. The running instance carries a token
//! in `cache/crashmark`; a graceful quit removes it (only while it is still
//! its own, so a restart's new instance never loses its mark to the old one's
//! exit). A mark left behind means a crash, a kill or power loss, and the
//! next start says so: the recovery itself is automatic (the download queue,
//! interrupted moves and the sync outbox all resume on their own), the note
//! is so the user knows why the app vanished.

use std::fs;
use std::path::Path;
use std::sync::Mutex;

use heronite_i18n::tr;

/// This run's token in the mark, so [`clear`] removes only its own.
static TOKEN: Mutex<Option<String>> = Mutex::new(None);

fn file(cache: &Path) -> std::path::PathBuf {
    cache.join("crashmark")
}

/// What the last run left behind.
pub struct Dirty {
    pub contents: String,
}

/// Writes this run's mark. The mark already there (and not a live process's,
/// though the single instance makes that rare) is a run that did not close
/// cleanly.
pub fn mark(cache: &Path) -> Option<Dirty> {
    let dirty = fs::read_to_string(file(cache)).ok().filter(|s| !s.trim().is_empty()).map(|contents| Dirty { contents });
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let token = format!("{}-{nanos}", std::process::id());
    *TOKEN.lock().unwrap() = Some(token.clone());
    let line = format!("{token} {}", env!("CARGO_PKG_VERSION"));
    if let Err(e) = fs::write(file(cache), &line) {
        log::warn!("crashmark: could not write {}: {e}", file(cache).display());
    }
    dirty
}

/// A graceful quit removes this run's own mark. Another instance's (the new
/// process of a restart, started before this one finished quitting) stays.
pub fn clear(cache: &Path) {
    let own = TOKEN.lock().unwrap().clone();
    let Some(own) = own else { return };
    let there = fs::read_to_string(file(cache)).unwrap_or_default();
    if there.starts_with(&own) {
        let _ = fs::remove_file(file(cache));
    }
}

/// Tells the user once, at startup, what the dirty mark means.
pub fn report(dirty: &Dirty) {
    log::warn!("the last run did not close cleanly (mark: {})", dirty.contents.trim());
    crate::system::notify::send(
        tr!("Heronited did not close cleanly"),
        tr!("The last run ended in a crash or was killed. Interrupted downloads and moves continue where they stopped. Details are in the logs."),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    // One test for the whole flow: the token is a process-wide static, so
    // parallel tests would race over it.
    #[test]
    fn dirty_marks_are_reported_and_clear_is_token_checked() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        // Nothing yet: the first start is clean.
        assert!(mark(cache).is_none());
        // A start over a mark reports it; the content is the previous token.
        let dirty = mark(cache).expect("the first mark is still there");
        assert!(dirty.contents.contains('-'));
        // A restart's new instance writes its own mark over this one's: the
        // clear of the old one must not remove it.
        fs::write(file(cache), "999999-1 test").unwrap();
        clear(cache);
        assert!(file(cache).exists());
        // Its own mark is removed.
        let own = TOKEN.lock().unwrap().clone().unwrap();
        fs::write(file(cache), format!("{own} x")).unwrap();
        clear(cache);
        assert!(!file(cache).exists());
    }
}
