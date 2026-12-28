//! Per-app network traffic monitor during gameplay (ticket 15).
//!
//! Lists the applications that hold active TCP connections together with an
//! **approximate** traffic figure, lets the user ignore individual apps
//! (persisted in `settings.toml`), ignores the running game itself by
//! default and is only active while a game is running.
//!
//! Windows data comes from WMI: `MSFT_NetTCPConnection` (root/StandardCimv2)
//! for active connections and `Win32_PerfFormattedData_PerfProc_Process`
//! for per-process I/O counters. Network bandwidth cannot be attributed to a
//! single process with a documented Windows API, so the traffic column is an
//! **approximation** of the process I/O delta (network + disk) and is
//! labelled as such in the UI.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Normalizes an executable name for comparisons (`Discord.EXE` →
/// `discord.exe`).
pub fn normalize_app_name(name: &str) -> String {
    name.trim().to_ascii_lowercase()
}

/// One active TCP connection owned by a process (already resolved to a pid).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    pub pid: u32,
    pub remote: String,
    /// `ESTABLISHED`, `LISTEN`, ... (as reported by the provider).
    pub state: String,
}

/// Per-process I/O sample used to approximate traffic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrafficSample {
    pub pid: u32,
    pub bytes: u64,
}

/// A row shown on the Network page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppTrafficRow {
    pub app: String,
    pub display_name: String,
    pub connections: usize,
    pub bytes: u64,
    /// Human-readable approximate traffic, e.g. `1.4 MB (approx.)`.
    pub traffic: String,
    /// Whether the app is currently in the user's ignore list.
    pub ignored: bool,
}

/// Formats a byte count with binary units and an explicit *approx.* marker.
pub fn format_traffic(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let bytes_f = bytes as f64;
    if bytes_f >= GIB {
        format!("{:.2} GiB (approx.)", bytes_f / GIB)
    } else if bytes_f >= MIB {
        format!("{:.1} MiB (approx.)", bytes_f / MIB)
    } else if bytes_f >= KIB {
        format!("{:.0} KiB (approx.)", bytes_f / KIB)
    } else {
        format!("{bytes} B (approx.)")
    }
}

/// Whether an app should be hidden from the list.
///
/// The running game itself is ignored by default (R3) and stays hidden even
/// when the user's ignore list is empty; explicit user ignores (R2) are
/// matched case-insensitively on the executable name.
pub fn is_ignored(app: &str, ignored_apps: &[String], running_game_exe: Option<&str>) -> bool {
    let app = normalize_app_name(app);
    if let Some(game) = running_game_exe {
        if !game.trim().is_empty() && normalize_app_name(game) == app {
            return true;
        }
    }
    ignored_apps
        .iter()
        .any(|ignored| normalize_app_name(ignored) == app)
}

/// Builds the sorted app list (R1 + TDD "traffic samples → sorted list").
///
/// * only apps with at least one active connection are listed
/// * ignored apps and the running game are filtered out
/// * traffic is the sum of the app's per-process samples
/// * the result is sorted by approximate traffic, then connections, then name
pub fn build_app_rows(
    processes: &[(u32, String)],
    connections: &[Connection],
    samples: &[TrafficSample],
    ignored_apps: &[String],
    running_game_exe: Option<&str>,
) -> Vec<AppTrafficRow> {
    let pid_to_name: HashMap<u32, String> = processes.iter().cloned().collect();
    let mut connection_counts: HashMap<String, usize> = HashMap::new();
    for connection in connections {
        if connection.state.eq_ignore_ascii_case("LISTEN") {
            continue;
        }
        if let Some(name) = pid_to_name.get(&connection.pid) {
            *connection_counts
                .entry(normalize_app_name(name))
                .or_insert(0) += 1;
        }
    }
    let mut bytes_by_app: HashMap<String, u64> = HashMap::new();
    for sample in samples {
        if let Some(name) = pid_to_name.get(&sample.pid) {
            *bytes_by_app.entry(normalize_app_name(name)).or_insert(0) += sample.bytes;
        }
    }
    let mut rows: Vec<AppTrafficRow> = connection_counts
        .into_iter()
        .filter(|(app, _)| !is_ignored(app, ignored_apps, running_game_exe))
        .map(|(app, connections)| {
            let bytes = bytes_by_app.get(&app).copied().unwrap_or(0);
            AppTrafficRow {
                display_name: display_name(&app),
                traffic: format_traffic(bytes),
                app: app.clone(),
                connections,
                bytes,
                ignored: false,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| b.connections.cmp(&a.connections))
            .then_with(|| a.app.cmp(&b.app))
    });
    rows
}

/// Turns `discord.exe` into `Discord` for display.
fn display_name(app: &str) -> String {
    let stem = app.strip_suffix(".exe").unwrap_or(app);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => stem.to_owned(),
    }
}

/// Adds or removes an app from the persisted ignore list (R2). Returns the
/// updated list; entries are stored normalized and without duplicates.
pub fn toggle_ignored(ignored_apps: &[String], app: &str, ignored: bool) -> Vec<String> {
    let app = normalize_app_name(app);
    let mut list: Vec<String> = ignored_apps
        .iter()
        .map(|entry| normalize_app_name(entry))
        .filter(|entry| entry != &app)
        .collect();
    if ignored {
        list.push(app);
    }
    list.sort();
    list.dedup();
    list
}

/// The monitor is only active while a game is running (R4). `running_game`
/// is the executable name of the detected game, if any.
pub fn monitor_active(running_game_exe: Option<&str>) -> bool {
    running_game_exe.is_some_and(|exe| !exe.trim().is_empty())
}

/// UI hint shown when the monitor is inactive.
pub fn inactive_notice() -> &'static str {
    "Not sampling: the per-app network monitor only runs while a game from the library is running."
}

// ---------------------------------------------------------------------------
// Windows providers
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
pub(crate) fn wmi_connection() -> Option<wmi::WMIConnection> {
    wmi::WMIConnection::new().ok()
}

/// Active TCP connections with their owning pid (Windows only).
pub fn list_connections() -> Vec<Connection> {
    #[cfg(target_os = "windows")]
    {
        #[derive(Debug, Deserialize)]
        struct TcpRow {
            #[serde(rename = "RemoteAddress")]
            remote_address: Option<String>,
            #[serde(rename = "RemotePort")]
            remote_port: Option<u32>,
            #[serde(rename = "OwningProcess")]
            owning_process: Option<u32>,
            #[serde(rename = "State")]
            state: Option<u32>,
        }
        let Some(connection) = wmi_connection() else {
            return Vec::new();
        };
        let query =
            "SELECT RemoteAddress, RemotePort, OwningProcess, State FROM MSFT_NetTCPConnection";
        let Ok(rows) = connection.raw_query::<TcpRow>(query) else {
            return Vec::new();
        };
        rows.into_iter()
            .filter_map(|row| {
                let pid = row.owning_process?;
                let state = match row.state.unwrap_or(0) {
                    // MSFT_NetTCPConnection State: 2 = Listen, 5 = Established, 6/7/8/9 = wait states.
                    2 => "LISTEN".to_owned(),
                    5 => "ESTABLISHED".to_owned(),
                    other => format!("STATE {other}"),
                };
                Some(Connection {
                    pid,
                    remote: format!(
                        "{}:{}",
                        row.remote_address.unwrap_or_else(|| "?".to_owned()),
                        row.remote_port.unwrap_or(0)
                    ),
                    state,
                })
            })
            .collect()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Per-process I/O counters (approximate traffic source, Windows only).
pub fn traffic_samples() -> Vec<TrafficSample> {
    #[cfg(target_os = "windows")]
    {
        #[derive(Debug, Deserialize)]
        struct PerfRow {
            #[serde(rename = "IDProcess")]
            id_process: Option<u32>,
            #[serde(rename = "IODataBytesPersec")]
            io_data_bytes_per_sec: Option<u64>,
            #[serde(rename = "IOOtherBytesPersec")]
            io_other_bytes_per_sec: Option<u64>,
        }
        let Some(connection) = wmi_connection() else {
            return Vec::new();
        };
        let query = "SELECT IDProcess, IODataBytesPersec, IOOtherBytesPersec FROM Win32_PerfFormattedData_PerfProc_Process";
        let Ok(rows) = connection.raw_query::<PerfRow>(query) else {
            return Vec::new();
        };
        rows.into_iter()
            .filter_map(|row| {
                Some(TrafficSample {
                    pid: row.id_process?,
                    bytes: row.io_data_bytes_per_sec.unwrap_or(0)
                        + row.io_other_bytes_per_sec.unwrap_or(0),
                })
            })
            .collect()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_filter_includes_the_running_game() {
        let processes = vec![
            (1, "game.exe".to_owned()),
            (2, "discord.exe".to_owned()),
            (3, "chrome.exe".to_owned()),
        ];
        let connections = vec![
            Connection {
                pid: 1,
                remote: "1.1.1.1:443".to_owned(),
                state: "ESTABLISHED".to_owned(),
            },
            Connection {
                pid: 2,
                remote: "2.2.2.2:443".to_owned(),
                state: "ESTABLISHED".to_owned(),
            },
            Connection {
                pid: 3,
                remote: "3.3.3.3:443".to_owned(),
                state: "ESTABLISHED".to_owned(),
            },
        ];
        // Without user ignore entries the game itself is already hidden.
        let rows = build_app_rows(&processes, &connections, &[], &[], Some("game.exe"));
        let names: Vec<&str> = rows.iter().map(|row| row.app.as_str()).collect();
        assert!(!names.contains(&"game.exe"));
        assert!(names.contains(&"discord.exe"));
        assert!(names.contains(&"chrome.exe"));

        // Explicit user ignore for Discord (case-insensitive).
        let rows = build_app_rows(
            &processes,
            &connections,
            &[],
            &["Discord.EXE".to_owned()],
            Some("game.exe"),
        );
        let names: Vec<&str> = rows.iter().map(|row| row.app.as_str()).collect();
        assert_eq!(names, vec!["chrome.exe"]);
    }

    #[test]
    fn listening_sockets_are_not_counted() {
        let processes = vec![(1, "svc.exe".to_owned())];
        let connections = vec![Connection {
            pid: 1,
            remote: "0.0.0.0:8080".to_owned(),
            state: "LISTEN".to_owned(),
        }];
        assert!(build_app_rows(&processes, &connections, &[], &[], None).is_empty());
    }

    #[test]
    fn traffic_samples_produce_a_sorted_list() {
        let processes = vec![
            (10, "chrome.exe".to_owned()),
            (11, "steam.exe".to_owned()),
            (12, "discord.exe".to_owned()),
        ];
        let connections: Vec<Connection> = processes
            .iter()
            .map(|(pid, _)| Connection {
                pid: *pid,
                remote: "8.8.8.8:443".to_owned(),
                state: "ESTABLISHED".to_owned(),
            })
            .collect();
        let samples = vec![
            TrafficSample {
                pid: 10,
                bytes: 5_000,
            },
            TrafficSample {
                pid: 11,
                bytes: 900_000,
            },
            TrafficSample {
                pid: 12,
                bytes: 120_000,
            },
            // Another process of the same app is summed.
            TrafficSample {
                pid: 11,
                bytes: 100_000,
            },
        ];
        let rows = build_app_rows(&processes, &connections, &samples, &[], None);
        let names: Vec<&str> = rows.iter().map(|row| row.app.as_str()).collect();
        assert_eq!(names, vec!["steam.exe", "discord.exe", "chrome.exe"]);
        assert_eq!(rows[0].bytes, 1_000_000);
        assert_eq!(rows[0].connections, 1);
        assert_eq!(rows[0].display_name, "Steam");
        assert!(rows[0].traffic.contains("KiB"));
    }

    #[test]
    fn traffic_formatting_is_explicit_about_being_approximate() {
        assert_eq!(format_traffic(512), "512 B (approx.)");
        assert_eq!(format_traffic(2048), "2 KiB (approx.)");
        assert_eq!(format_traffic(5 * 1024 * 1024), "5.0 MiB (approx.)");
        assert!(format_traffic(3 * 1024 * 1024 * 1024).starts_with("3.00 GiB"));
    }

    #[test]
    fn toggling_an_app_persists_it_once_and_normalized() {
        let list = toggle_ignored(&[], "Discord.exe", true);
        assert_eq!(list, vec!["discord.exe"]);
        let list = toggle_ignored(&list, "DISCORD.EXE", true);
        assert_eq!(list, vec!["discord.exe"]);
        let list = toggle_ignored(&list, "discord.exe", false);
        assert!(list.is_empty());
    }

    #[test]
    fn monitor_is_active_only_while_a_game_runs() {
        assert!(!monitor_active(None));
        assert!(!monitor_active(Some(" ")));
        assert!(monitor_active(Some("dota2.exe")));
        assert!(!inactive_notice().is_empty());
    }
}
