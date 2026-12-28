//! Per-app network traffic monitor active only during gaming (Ticket 15).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppTrafficSample {
    pub app_name: String,
    pub pid: u32,
    pub bytes_per_sec: u64,
    pub active_connections: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkMonitorConfig {
    /// Apps the user has checked "Ignore" for (case-insensitive substring match).
    pub ignored_apps: Vec<String>,
}

impl Default for NetworkMonitorConfig {
    fn default() -> Self {
        Self {
            ignored_apps: vec!["discord".to_owned(), "teamspeak".to_owned()],
        }
    }
}

/// Filters out ignored apps and the active game itself, then sorts by traffic descending.
pub fn filter_and_sort_traffic(
    samples: &[AppTrafficSample],
    active_game_exe: Option<&str>,
    ignored_apps: &[String],
) -> Vec<AppTrafficSample> {
    let active_lower = active_game_exe.map(|s| s.to_ascii_lowercase());
    let mut filtered: Vec<AppTrafficSample> = samples
        .iter()
        .filter(|sample| {
            let name_lower = sample.app_name.to_ascii_lowercase();
            if let Some(ref game) = active_lower
                && !game.is_empty()
                && name_lower.contains(game)
            {
                return false;
            }
            !ignored_apps.iter().any(|ignored| {
                let pat = ignored.trim().to_ascii_lowercase();
                !pat.is_empty() && name_lower.contains(&pat)
            })
        })
        .cloned()
        .collect();

    filtered.sort_by(|a, b| {
        b.bytes_per_sec
            .cmp(&a.bytes_per_sec)
            .then_with(|| a.app_name.cmp(&b.app_name))
    });
    filtered
}

/// Runtime state ensuring the monitor only collects/exposes data while a game is running.
#[derive(Debug, Default)]
pub struct NetworkMonitorState {
    pub active: bool,
    pub config: NetworkMonitorConfig,
}

impl NetworkMonitorState {
    pub fn set_gaming_active(&mut self, active: bool) {
        self.active = active;
    }

    pub fn visible_traffic(
        &self,
        samples: &[AppTrafficSample],
        active_game_exe: Option<&str>,
    ) -> Vec<AppTrafficSample> {
        if !self.active {
            return Vec::new();
        }
        filter_and_sort_traffic(samples, active_game_exe, &self.config.ignored_apps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_ignored_apps_and_active_game_then_sorts_by_traffic() {
        let samples = vec![
            AppTrafficSample {
                app_name: "Discord.exe".into(),
                pid: 1,
                bytes_per_sec: 5000,
                active_connections: 2,
            },
            AppTrafficSample {
                app_name: "cs2.exe".into(),
                pid: 2,
                bytes_per_sec: 9000,
                active_connections: 1,
            },
            AppTrafficSample {
                app_name: "OneDrive.exe".into(),
                pid: 3,
                bytes_per_sec: 1200,
                active_connections: 3,
            },
            AppTrafficSample {
                app_name: "Chrome.exe".into(),
                pid: 4,
                bytes_per_sec: 3400,
                active_connections: 5,
            },
        ];

        let ignored = vec!["discord".to_owned(), "teamspeak".to_owned()];
        let out = filter_and_sort_traffic(&samples, Some("cs2.exe"), &ignored);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].app_name, "Chrome.exe");
        assert_eq!(out[1].app_name, "OneDrive.exe");
    }

    #[test]
    fn monitor_returns_empty_when_not_gaming() {
        let mut state = NetworkMonitorState::default();
        let samples = vec![AppTrafficSample {
            app_name: "Chrome.exe".into(),
            pid: 4,
            bytes_per_sec: 3400,
            active_connections: 5,
        }];
        assert!(state.visible_traffic(&samples, Some("cs2.exe")).is_empty());
        state.set_gaming_active(true);
        assert_eq!(state.visible_traffic(&samples, Some("cs2.exe")).len(), 1);
    }
}
