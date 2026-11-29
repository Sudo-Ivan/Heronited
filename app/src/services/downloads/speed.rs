//! Global download speed unit and bandwidth cap from `config.json`.

use gpui_kit::{App, AppContext};
use heronite_data::{game_config, DataPaths};
use heronite_epic::ops::DownloadSettings;
use heronite_epic::throttle::{speed_value_from_mib, SpeedUnit};
use heronite_i18n::tr;
use serde_json::Value;

const MIB_BYTES: u64 = 1_048_576;

/// Preset caps in MiB/s shown in selects (stored as bytes per second).
pub const CAP_PRESETS_MIB: &[u64] = &[0, 1, 2, 5, 10, 20, 50, 100];

pub fn load(paths: &DataPaths) -> DownloadSettings {
    DownloadSettings::load(paths)
}

pub fn persist(paths: &DataPaths, home: &str, key: &str, value: Value, cx: &mut App) {
    if game_config::load_global(paths, home).get(key) == Some(&value) {
        return;
    }
    let paths = paths.clone();
    let home = home.to_string();
    let key = key.to_string();
    cx.background_spawn(async move {
        let _ = game_config::set_global_setting(&paths, &home, &key, value);
    })
    .detach();
}

/// Formats a [`heronite_epic::progress::Progress`] download speed (MiB/s).
pub fn format_mib_speed(mib_per_sec: f64, unit: SpeedUnit) -> String {
    let value = heronite_i18n::decimal(speed_value_from_mib(mib_per_sec, unit), if mib_per_sec < 10. { 1 } else { 0 });
    match unit {
        SpeedUnit::Bytes => tr!("{speed} MiB/s", speed = value),
        SpeedUnit::Bits => tr!("{speed} Mbit/s", speed = value),
    }
}

/// Describes an active cap for labels (`max_bytes_per_sec` from settings).
pub fn cap_label(max_bytes_per_sec: u64, unit: SpeedUnit) -> Option<String> {
    if max_bytes_per_sec == 0 {
        return None;
    }
    let mib = max_bytes_per_sec as f64 / MIB_BYTES as f64;
    let shown = heronite_i18n::decimal(speed_value_from_mib(mib, unit), 1);
    Some(match unit {
        SpeedUnit::Bytes => tr!("capped at {speed} MiB/s", speed = shown),
        SpeedUnit::Bits => tr!("capped at {speed} Mbit/s", speed = shown),
    })
}

pub fn cap_option_label(mib: u64, unit: SpeedUnit) -> String {
    if mib == 0 {
        return tr!("Off").to_string();
    }
    let places = if mib < 10 { 1 } else { 0 };
    let shown = heronite_i18n::decimal(speed_value_from_mib(mib as f64, unit), places);
    match unit {
        SpeedUnit::Bytes => tr!("{speed} MiB/s", speed = shown),
        SpeedUnit::Bits => tr!("{speed} Mbit/s", speed = shown),
    }
}

pub fn cap_stored_bytes(mib: u64) -> u64 {
    mib * MIB_BYTES
}

pub fn cap_stored_mib(bytes_per_sec: u64) -> u64 {
    if bytes_per_sec == 0 {
        0
    } else {
        (bytes_per_sec as f64 / MIB_BYTES as f64).round() as u64
    }
}
