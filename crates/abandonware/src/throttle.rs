//! Download pacing from the global `maxBytesPerSec` setting.

use std::time::{Duration, Instant};

use heronite_data::game_config;
use heronite_data::paths::DataPaths;

/// `0` means unlimited.
pub fn max_bytes_per_sec(paths: &DataPaths, home: &str) -> u64 {
    game_config::load_global(paths, home)
        .get("maxBytesPerSec")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
}

/// Sleeps so the average rate does not exceed `cap_bytes_per_sec` when it is
/// not zero.
pub fn pace(cap_bytes_per_sec: u64, sent: u64, started: Instant) {
    if cap_bytes_per_sec == 0 || sent == 0 {
        return;
    }
    let elapsed = started.elapsed().as_secs_f64();
    if elapsed <= 0. {
        return;
    }
    let allowed = elapsed * cap_bytes_per_sec as f64;
    if sent as f64 <= allowed {
        return;
    }
    let need = (sent as f64 - allowed) / cap_bytes_per_sec as f64;
    if need > 0. {
        std::thread::sleep(Duration::from_secs_f64(need));
    }
}