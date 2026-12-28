//! Per-application traffic while a game runs (ticket 15).
//!
//! Pure filtering/sorting over traffic samples. The platform layer
//! (`crate::platform`) supplies active-connection counts (TCP/UDP owner
//! tables) and per-process IO totals; this module turns counter deltas into
//! approximate bytes/second and applies the ignore rules: user-ignored
//! apps are hidden, and the running game itself is always excluded.

use crate::processes::normalize_exe_name;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq)]
pub struct AppTrafficSample {
    /// Normalized executable name, e.g. `discord.exe` (also the ignore key).
    pub app_key: String,
    pub display_name: String,
    pub pid: u32,
    /// Approximate transferred bytes per second (read + write IO delta).
    pub bytes_per_sec: f64,
    /// Active TCP/UDP connections owned by the process.
    pub connections: u32,
}

impl AppTrafficSample {
    pub fn new(exe_name: &str, pid: u32, bytes_per_sec: f64, connections: u32) -> Self {
        Self {
            app_key: normalize_exe_name(exe_name),
            display_name: exe_name.to_owned(),
            pid,
            bytes_per_sec: bytes_per_sec.max(0.0),
            connections,
        }
    }
}

/// Approximate rate from two cumulative IO totals. A backwards counter
/// (process restart/pid reuse) yields 0 rather than a fabricated spike.
pub fn io_delta_per_sec(previous_total: u64, current_total: u64, elapsed_secs: f64) -> f64 {
    if elapsed_secs <= 0.0 || current_total < previous_total {
        return 0.0;
    }
    (current_total - previous_total) as f64 / elapsed_secs
}

/// The effective ignore set: the user's list plus the running game's own
/// executables, which are always ignored by default (R3).
pub fn effective_ignored(
    user_ignored: &HashSet<String>,
    game_app_keys: &HashSet<String>,
) -> HashSet<String> {
    let mut effective = user_ignored.clone();
    effective.extend(game_app_keys.iter().cloned());
    effective
}

/// Visible traffic rows for the Network page (R1/R4): empty while no game
/// is running, otherwise the non-ignored samples sorted by traffic
/// (descending), then connections, then name.
pub fn visible_rows(
    samples: &[AppTrafficSample],
    user_ignored: &HashSet<String>,
    game_app_keys: &HashSet<String>,
    gaming_active: bool,
) -> Vec<AppTrafficSample> {
    if !gaming_active {
        return Vec::new();
    }
    let ignored = effective_ignored(user_ignored, game_app_keys);
    let mut rows: Vec<AppTrafficSample> = samples
        .iter()
        .filter(|sample| !ignored.contains(&sample.app_key))
        .cloned()
        .collect();
    rows.sort_by(|a, b| {
        b.bytes_per_sec
            .partial_cmp(&a.bytes_per_sec)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.connections.cmp(&a.connections))
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    rows
}

/// Samples the user has explicitly ignored (shown separately so they can
/// be restored from the UI).
pub fn ignored_rows(
    samples: &[AppTrafficSample],
    user_ignored: &HashSet<String>,
    gaming_active: bool,
) -> Vec<AppTrafficSample> {
    if !gaming_active {
        return Vec::new();
    }
    let mut rows: Vec<AppTrafficSample> = samples
        .iter()
        .filter(|sample| user_ignored.contains(&sample.app_key))
        .cloned()
        .collect();
    rows.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    rows
}

/// Compact approximate rate: `850 B/s`, `12.0 KB/s`, `1.5 MB/s`.
pub fn format_rate(bytes_per_sec: f64) -> String {
    let value = if bytes_per_sec.is_finite() && bytes_per_sec > 0.0 {
        bytes_per_sec
    } else {
        0.0
    };
    if value < 1024.0 {
        format!("{value:.0} B/s")
    } else if value < 1024.0 * 1024.0 {
        format!("{:.1} KB/s", value / 1024.0)
    } else if value < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB/s", value / (1024.0 * 1024.0))
    } else {
        format!("{:.1} GB/s", value / (1024.0 * 1024.0 * 1024.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(exe: &str, pid: u32, rate: f64, connections: u32) -> AppTrafficSample {
        AppTrafficSample::new(exe, pid, rate, connections)
    }

    fn keys(values: &[&str]) -> HashSet<String> {
        values
            .iter()
            .map(|value| normalize_exe_name(value))
            .collect()
    }

    #[test]
    fn ignored_apps_and_the_game_itself_are_filtered_out() {
        let samples = vec![
            sample("game.exe", 100, 5_000_000.0, 12),
            sample("Discord.exe", 101, 40_000.0, 3),
            sample("chrome.exe", 102, 300_000.0, 8),
            sample("ts3client.exe", 103, 20_000.0, 1),
        ];
        let user_ignored = keys(&["discord.exe"]);
        let game_keys = keys(&["game.exe"]);
        let rows = visible_rows(&samples, &user_ignored, &game_keys, true);
        let names: Vec<&str> = rows.iter().map(|row| row.display_name.as_str()).collect();
        assert_eq!(names, vec!["chrome.exe", "ts3client.exe"]);
    }

    #[test]
    fn monitor_is_only_active_while_gaming() {
        let samples = vec![sample("chrome.exe", 1, 1000.0, 2)];
        assert!(visible_rows(&samples, &HashSet::new(), &HashSet::new(), false).is_empty());
        assert!(ignored_rows(&samples, &keys(&["chrome.exe"]), false).is_empty());
    }

    #[test]
    fn rows_sort_by_traffic_then_connections_then_name() {
        let samples = vec![
            sample("bravo.exe", 2, 100.0, 9),
            sample("alpha.exe", 1, 100.0, 9),
            sample("charlie.exe", 3, 100.0, 1),
            sample("delta.exe", 4, 900.0, 0),
        ];
        let rows = visible_rows(&samples, &HashSet::new(), &HashSet::new(), true);
        let names: Vec<&str> = rows.iter().map(|row| row.display_name.as_str()).collect();
        assert_eq!(
            names,
            vec!["delta.exe", "alpha.exe", "bravo.exe", "charlie.exe"]
        );
    }

    #[test]
    fn effective_ignored_always_includes_the_game() {
        let effective = effective_ignored(&keys(&["discord.exe"]), &keys(&["cs2.exe"]));
        assert!(effective.contains("discord.exe"));
        assert!(effective.contains("cs2.exe"));
    }

    #[test]
    fn io_delta_handles_counter_resets_without_spikes() {
        assert_eq!(io_delta_per_sec(1000, 3000, 2.0), 1000.0);
        assert_eq!(io_delta_per_sec(3000, 1000, 2.0), 0.0);
        assert_eq!(io_delta_per_sec(1000, 3000, 0.0), 0.0);
    }

    #[test]
    fn rate_formatting_scales_honestly() {
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(512.0), "512 B/s");
        assert_eq!(format_rate(12_288.0), "12.0 KB/s");
        assert_eq!(format_rate(1_572_864.0), "1.5 MB/s");
    }
}
