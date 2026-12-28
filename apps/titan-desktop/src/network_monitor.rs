use std::collections::HashSet;

/// Represents an application with active network connections and approximate traffic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppTrafficSample {
    pub app_name: String,
    pub exe_name: String,
    pub active_connections: usize,
    pub approx_bytes_per_sec: u64,
}

/// Configuration for the in-game network traffic monitor.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NetworkMonitorFilter {
    /// Apps the user explicitly marked as ignored (case-insensitive exe or app name).
    ignored_apps: HashSet<String>,
}

impl NetworkMonitorFilter {
    pub fn new(ignored: impl IntoIterator<Item = String>) -> Self {
        Self {
            ignored_apps: ignored
                .into_iter()
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    pub fn set_ignored(&mut self, app_or_exe: &str, ignored: bool) {
        let key = app_or_exe.trim().to_ascii_lowercase();
        if key.is_empty() {
            return;
        }
        if ignored {
            self.ignored_apps.insert(key);
        } else {
            self.ignored_apps.remove(&key);
        }
    }

    pub fn is_ignored(&self, app_or_exe: &str) -> bool {
        self.ignored_apps
            .contains(&app_or_exe.trim().to_ascii_lowercase())
    }

    pub fn ignored_list(&self) -> Vec<String> {
        let mut list: Vec<String> = self.ignored_apps.iter().cloned().collect();
        list.sort();
        list
    }

    /// Converts raw traffic samples into a sorted list (highest traffic first).
    /// - R3: The active game itself is ignored by default.
    /// - R4: Returns empty when no game is running (`active_game_exe == None`).
    pub fn filter_and_sort(
        &self,
        samples: &[AppTrafficSample],
        active_game_exe: Option<&str>,
    ) -> Vec<AppTrafficSample> {
        let Some(game_exe) = active_game_exe else {
            return Vec::new();
        };
        let game_exe_lower = game_exe.trim().to_ascii_lowercase();

        let mut filtered: Vec<AppTrafficSample> = samples
            .iter()
            .filter(|s| s.active_connections > 0 || s.approx_bytes_per_sec > 0)
            .filter(|s| !s.exe_name.eq_ignore_ascii_case(&game_exe_lower))
            .filter(|s| !self.is_ignored(&s.exe_name) && !self.is_ignored(&s.app_name))
            .cloned()
            .collect();

        filtered.sort_by(|a, b| {
            b.approx_bytes_per_sec
                .cmp(&a.approx_bytes_per_sec)
                .then_with(|| b.active_connections.cmp(&a.active_connections))
                .then_with(|| {
                    a.app_name
                        .to_ascii_lowercase()
                        .cmp(&b.app_name.to_ascii_lowercase())
                })
        });
        filtered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str, exe: &str, conns: usize, bps: u64) -> AppTrafficSample {
        AppTrafficSample {
            app_name: name.to_owned(),
            exe_name: exe.to_owned(),
            active_connections: conns,
            approx_bytes_per_sec: bps,
        }
    }

    #[test]
    fn filters_ignored_apps_and_active_game_by_default() {
        let samples = vec![
            sample("Counter-Strike 2", "cs2.exe", 4, 500_000),
            sample("Discord", "discord.exe", 3, 120_000),
            sample("TeamSpeak", "ts3client.exe", 1, 60_000),
            sample("Chrome", "chrome.exe", 12, 900_000),
            sample("Windows Update", "svchost.exe", 2, 1_500_000),
        ];

        let mut filter = NetworkMonitorFilter::new(vec!["discord.exe".to_owned()]);
        filter.set_ignored("TeamSpeak", true);

        let result = filter.filter_and_sort(&samples, Some("cs2.exe"));
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].exe_name, "svchost.exe");
        assert_eq!(result[1].exe_name, "chrome.exe");

        // Inactive when no game is running (R4).
        let inactive = filter.filter_and_sort(&samples, None);
        assert!(inactive.is_empty());
    }

    #[test]
    fn sorts_traffic_samples_descending_by_bytes_per_sec() {
        let samples = vec![
            sample("Low", "low.exe", 1, 100),
            sample("High", "high.exe", 5, 50_000),
            sample("Mid", "mid.exe", 2, 10_000),
            sample("Idle", "idle.exe", 0, 0),
        ];

        let filter = NetworkMonitorFilter::default();
        let sorted = filter.filter_and_sort(&samples, Some("game.exe"));
        assert_eq!(sorted.len(), 3);
        assert_eq!(sorted[0].exe_name, "high.exe");
        assert_eq!(sorted[1].exe_name, "mid.exe");
        assert_eq!(sorted[2].exe_name, "low.exe");
    }
}
