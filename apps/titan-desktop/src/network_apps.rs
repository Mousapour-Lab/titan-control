//! Per-app network activity during gameplay (ticket 15).
//!
//! Windows has no supported per-process byte counter to read cheaply,
//! so "traffic" here is the honest, observable proxy: the number of
//! **active connections** per app — established TCP connections plus
//! bound UDP endpoints from `GetExtendedTcpTable` /
//! `GetExtendedUdpTable` (`*_OWNER_PID_ALL`). The UI labels it exactly
//! that way ("approximate traffic"); no byte rates are invented.
//!
//! Rules from the ticket, all in pure functions:
//! * only apps with at least one active connection are listed (R1);
//! * apps the user marked "ignore" are filtered out (R2, persisted in
//!   `settings.toml` by the caller);
//! * the currently running game is excluded by default (R3);
//! * monitoring is only active while a game runs (R4) — the caller
//!   gates polling/refresh on the session tracker, and
//!   [`visible_apps`] returns nothing without a running game.

use crate::games::GameEntry;
use crate::processes::ProcessInfo;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// Aggregated network activity for one app (one exe identity).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppTraffic {
    /// [`ProcessInfo::key`] identity used by the ignore list.
    pub key: String,
    /// Display name (exe file name).
    pub name: String,
    pub exe_path: Option<PathBuf>,
    /// Established TCP connections + bound UDP endpoints.
    pub connections: u32,
}

/// Groups processes by exe identity, attaches connection counts per
/// pid, drops zero-connection apps, and sorts busiest-first (R1).
pub fn aggregate_traffic(
    processes: &[ProcessInfo],
    connections_by_pid: &HashMap<u32, u32>,
) -> Vec<AppTraffic> {
    let mut by_key: HashMap<String, AppTraffic> = HashMap::new();
    for process in processes {
        let count = connections_by_pid.get(&process.pid).copied().unwrap_or(0);
        if count == 0 {
            continue;
        }
        let key = process.key();
        let entry = by_key.entry(key.clone()).or_insert_with(|| AppTraffic {
            key: key.clone(),
            name: process.name.clone(),
            exe_path: process.exe_path.clone(),
            connections: 0,
        });
        entry.connections += count;
    }
    let mut apps: Vec<AppTraffic> = by_key.into_values().collect();
    apps.sort_by(|a, b| {
        b.connections
            .cmp(&a.connections)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    apps
}

/// True when a process belongs to the given game (same rules as
/// session matching in `crate::sessions`).
pub fn process_belongs_to_game(process: &ProcessInfo, game: &GameEntry) -> bool {
    crate::sessions::process_matches_game(process, game)
}

/// Identity keys of every process belonging to `game` (R3 helper).
pub fn game_process_keys(processes: &[ProcessInfo], game: &GameEntry) -> HashSet<String> {
    processes
        .iter()
        .filter(|process| process_belongs_to_game(process, game))
        .map(ProcessInfo::key)
        .collect()
}

/// The visible traffic list (R2 + R3 + R4):
/// * nothing while no game is running (`game` is `None`);
/// * the running game itself is always excluded;
/// * user-ignored apps are excluded.
pub fn visible_apps(
    apps: &[AppTraffic],
    ignored_keys: &HashSet<String>,
    game: Option<&GameEntry>,
    processes: &[ProcessInfo],
) -> Vec<AppTraffic> {
    let Some(game) = game else {
        return Vec::new();
    };
    let game_keys = game_process_keys(processes, game);
    apps.iter()
        .filter(|app| !ignored_keys.contains(&app.key) && !game_keys.contains(&app.key))
        .cloned()
        .collect()
}

/// Rows for the Gaming-page traffic list: the running game is
/// excluded (R3), user-ignored apps stay listed but flagged and
/// sorted last so they can be un-ignored from the same switch (R2);
/// active apps sort busiest-first.
pub fn ui_traffic_rows(
    apps: &[AppTraffic],
    ignored_keys: &HashSet<String>,
    game: &GameEntry,
    processes: &[ProcessInfo],
) -> Vec<(AppTraffic, bool)> {
    let game_keys = game_process_keys(processes, game);
    let mut rows: Vec<(AppTraffic, bool)> = apps
        .iter()
        .filter(|app| !game_keys.contains(&app.key))
        .map(|app| (app.clone(), ignored_keys.contains(&app.key)))
        .collect();
    rows.sort_by(|a, b| {
        a.1.cmp(&b.1)
            .then_with(|| b.0.connections.cmp(&a.0.connections))
            .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
    });
    rows
}

/// Per-pid active-connection counts. Empty on non-Windows platforms
/// (no provider), which correctly yields an empty traffic list.
pub fn connection_counts_by_pid() -> HashMap<u32, u32> {
    #[cfg(target_os = "windows")]
    {
        crate::network_apps::platform::connection_counts_by_pid()
    }
    #[cfg(not(target_os = "windows"))]
    {
        HashMap::new()
    }
}

#[cfg(target_os = "windows")]
pub mod platform {
    use std::collections::HashMap;

    const AF_INET: u32 = 2;
    const TCP_TABLE_OWNER_PID_ALL: i32 = 5;
    const UDP_TABLE_OWNER_PID: i32 = 1;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    /// MIB_TCP_STATE_ESTABLISHED.
    const TCP_STATE_ESTABLISHED: u32 = 5;

    fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
        bytes
            .get(offset..offset + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    /// Fetches one owner-pid table (TCP or UDP) into a byte buffer,
    /// growing it once when the API asks for a bigger size.
    fn fetch_table(udp: bool) -> Option<Vec<u8>> {
        use windows_sys::Win32::NetworkManagement::IpHelper::{
            GetExtendedTcpTable, GetExtendedUdpTable,
        };

        let mut size: u32 = 0;
        // SAFETY: null buffer + size out-param is the documented
        // size-probe form of both APIs.
        let status = unsafe {
            if udp {
                GetExtendedUdpTable(
                    std::ptr::null_mut(),
                    &mut size,
                    0,
                    AF_INET,
                    UDP_TABLE_OWNER_PID,
                    0,
                )
            } else {
                GetExtendedTcpTable(
                    std::ptr::null_mut(),
                    &mut size,
                    0,
                    AF_INET,
                    TCP_TABLE_OWNER_PID_ALL,
                    0,
                )
            }
        };
        if status != ERROR_INSUFFICIENT_BUFFER || size == 0 {
            return None;
        }
        let mut buffer = vec![0u8; size as usize];
        // SAFETY: buffer is sized by the probe and outlives the call.
        let status = unsafe {
            if udp {
                GetExtendedUdpTable(
                    buffer.as_mut_ptr() as *mut std::ffi::c_void,
                    &mut size,
                    0,
                    AF_INET,
                    UDP_TABLE_OWNER_PID,
                    0,
                )
            } else {
                GetExtendedTcpTable(
                    buffer.as_mut_ptr() as *mut std::ffi::c_void,
                    &mut size,
                    0,
                    AF_INET,
                    TCP_TABLE_OWNER_PID_ALL,
                    0,
                )
            }
        };
        if status != 0 {
            return None;
        }
        Some(buffer)
    }

    pub fn connection_counts_by_pid() -> HashMap<u32, u32> {
        let mut counts: HashMap<u32, u32> = HashMap::new();

        // MIB_TCPTABLE_OWNER_PID: u32 count, then 24-byte rows
        // {state, localAddr, localPort, remoteAddr, remotePort, pid}.
        if let Some(table) = fetch_table(false) {
            if let Some(entries) = read_u32(&table, 0) {
                for index in 0..entries as usize {
                    let row = 4 + index * 24;
                    let Some(state) = read_u32(&table, row) else {
                        break;
                    };
                    let Some(pid) = read_u32(&table, row + 20) else {
                        break;
                    };
                    if state == TCP_STATE_ESTABLISHED {
                        *counts.entry(pid).or_insert(0) += 1;
                    }
                }
            }
        }

        // MIB_UDPTABLE_OWNER_PID: u32 count, then 12-byte rows
        // {localAddr, localPort, pid}.
        if let Some(table) = fetch_table(true) {
            if let Some(entries) = read_u32(&table, 0) {
                for index in 0..entries as usize {
                    let row = 4 + index * 12;
                    let Some(pid) = read_u32(&table, row + 8) else {
                        break;
                    };
                    *counts.entry(pid).or_insert(0) += 1;
                }
            }
        }

        counts
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::GameSource;
    use std::path::PathBuf;

    fn proc(pid: u32, name: &str, path: Option<&str>) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.to_owned(),
            exe_path: path.map(PathBuf::from),
            thread_count: 5,
            cpu_percent: 0.0,
            exe_key: name.to_lowercase(),
        }
    }

    fn game() -> GameEntry {
        GameEntry {
            name: "Dota 2".to_owned(),
            appid: Some(570),
            exe_path: Some(PathBuf::from(
                r"D:\Steam\steamapps\common\dota 2 beta\game\bin\win64\dota2.exe",
            )),
            install_dir: Some(PathBuf::from(r"D:\Steam\steamapps\common\dota 2 beta")),
            source: GameSource::Steam,
        }
    }

    #[test]
    fn aggregates_by_app_and_sorts_busiest_first() {
        let processes = vec![
            proc(
                11,
                "Discord.exe",
                Some(r"C:\Users\x\AppData\Discord\Discord.exe"),
            ),
            proc(
                12,
                "discord.exe",
                Some(r"C:\Users\x\AppData\Discord\Discord.exe"),
            ),
            proc(13, "TeamSpeak3.exe", Some(r"C:\TS\TeamSpeak3.exe")),
            proc(14, "idle.exe", Some(r"C:\Idle\idle.exe")),
        ];
        let mut counts = HashMap::new();
        counts.insert(11, 3);
        counts.insert(12, 2);
        counts.insert(13, 9);
        // pid 14 has no entry at all -> zero -> excluded.
        let apps = aggregate_traffic(&processes, &counts);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "TeamSpeak3.exe");
        assert_eq!(apps[0].connections, 9);
        // Both Discord pids merged into one app row.
        assert_eq!(apps[1].connections, 5);
        assert!(apps[1].key.starts_with("exe:"));
    }

    #[test]
    fn visible_apps_exclude_game_and_ignored() {
        let game = game();
        let processes = vec![
            proc(
                20,
                "dota2.exe",
                Some(r"D:\Steam\steamapps\common\dota 2 beta\game\bin\win64\dota2.exe"),
            ),
            proc(21, "Discord.exe", Some(r"C:\Discord\Discord.exe")),
            proc(22, "TeamSpeak3.exe", Some(r"C:\TS\TeamSpeak3.exe")),
        ];
        let mut counts = HashMap::new();
        counts.insert(20, 40);
        counts.insert(21, 6);
        counts.insert(22, 3);
        let apps = aggregate_traffic(&processes, &counts);

        // Nobody ignored yet: game hidden, the two chat apps visible.
        let visible = visible_apps(&apps, &HashSet::new(), Some(&game), &processes);
        let names: Vec<&str> = visible.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["Discord.exe", "TeamSpeak3.exe"]);

        // User ignores Discord (R2): only TeamSpeak remains.
        let ignored: HashSet<String> = visible
            .iter()
            .filter(|a| a.name == "Discord.exe")
            .map(|a| a.key.clone())
            .collect();
        let visible = visible_apps(&apps, &ignored, Some(&game), &processes);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].name, "TeamSpeak3.exe");
    }

    #[test]
    fn ui_rows_flag_ignored_and_sort_them_last() {
        let game = game();
        let processes = vec![
            proc(
                20,
                "dota2.exe",
                Some(r"D:\Steam\steamapps\common\dota 2 beta\game\bin\win64\dota2.exe"),
            ),
            proc(21, "Discord.exe", Some(r"C:\Discord\Discord.exe")),
            proc(22, "TeamSpeak3.exe", Some(r"C:\TS\TeamSpeak3.exe")),
        ];
        let mut counts = HashMap::new();
        counts.insert(20, 40);
        counts.insert(21, 30); // busiest, but ignored -> sorts last
        counts.insert(22, 3);
        let apps = aggregate_traffic(&processes, &counts);
        let ignored: HashSet<String> = apps
            .iter()
            .filter(|a| a.name == "Discord.exe")
            .map(|a| a.key.clone())
            .collect();
        let rows = ui_traffic_rows(&apps, &ignored, &game, &processes);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0.name, "TeamSpeak3.exe");
        assert!(!rows[0].1);
        assert_eq!(rows[1].0.name, "Discord.exe");
        assert!(rows[1].1, "ignored flag set so the switch can undo it");
    }

    #[test]
    fn inactive_without_a_running_game() {
        // R4: no game -> no traffic monitoring output at all.
        let processes = vec![proc(21, "Discord.exe", Some(r"C:\Discord\Discord.exe"))];
        let mut counts = HashMap::new();
        counts.insert(21, 6);
        let apps = aggregate_traffic(&processes, &counts);
        assert!(visible_apps(&apps, &HashSet::new(), None, &processes).is_empty());
    }

    #[test]
    fn game_process_keys_match_by_install_folder() {
        let game = game();
        let processes = vec![
            proc(
                20,
                "dota2.exe",
                Some(r"D:\Steam\steamapps\common\dota 2 beta\game\bin\win64\dota2.exe"),
            ),
            proc(21, "Discord.exe", Some(r"C:\Discord\Discord.exe")),
        ];
        let keys = game_process_keys(&processes, &game);
        assert_eq!(keys.len(), 1);
        assert!(keys.iter().next().unwrap().contains("dota2.exe"));
    }
}
