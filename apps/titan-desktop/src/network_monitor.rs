//! Per-app network activity while gaming (ticket 15).
//!
//! The OS exposes per-process *connection* tables (`GetExtendedTcpTable`
//! / `GetExtendedUdpTable`) but no honest per-process byte counters
//! without ETW, so "traffic" here is an approximation built from
//! established TCP connections and UDP endpoints per executable. The
//! UI labels it as approximate. Monitoring only runs while a tracked
//! game is playing (R4); the game itself is always excluded (R3) and
//! the user can ignore other apps (R2), persisted in `settings.toml`
//! (`ignored_network_apps`).

use crate::{game_library::GameEntry, processes::RunningProcess};
use std::collections::{HashMap, HashSet};

/// Connection counts for one process id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionSample {
    pub pid: u32,
    /// Lower-cased executable file name.
    pub exe_name: String,
    pub tcp_established: u32,
    pub tcp_total: u32,
    pub udp_endpoints: u32,
}

/// Aggregated activity for one executable across its pids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppTrafficRow {
    pub exe_name: String,
    pub pids: Vec<u32>,
    pub tcp_established: u32,
    pub tcp_total: u32,
    pub udp_endpoints: u32,
    /// Rough activity score for sorting: established connections
    /// weigh most, then UDP endpoints, then other TCP states.
    pub activity_score: u32,
}

/// A row ready for display: aggregated traffic plus ignore state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleApp {
    pub row: AppTrafficRow,
    pub ignored: bool,
}

/// Groups samples by executable and sorts by descending activity
/// (ties broken by name for deterministic output).
pub fn aggregate(samples: &[ConnectionSample]) -> Vec<AppTrafficRow> {
    let mut by_exe: HashMap<String, AppTrafficRow> = HashMap::new();
    for sample in samples {
        let key = sample.exe_name.to_lowercase();
        if key.is_empty() {
            continue;
        }
        let row = by_exe.entry(key.clone()).or_insert_with(|| AppTrafficRow {
            exe_name: key,
            pids: Vec::new(),
            tcp_established: 0,
            tcp_total: 0,
            udp_endpoints: 0,
            activity_score: 0,
        });
        if !row.pids.contains(&sample.pid) {
            row.pids.push(sample.pid);
        }
        row.tcp_established += sample.tcp_established;
        row.tcp_total += sample.tcp_total;
        row.udp_endpoints += sample.udp_endpoints;
    }
    let mut rows: Vec<AppTrafficRow> = by_exe.into_values().collect();
    for row in &mut rows {
        row.pids.sort_unstable();
        row.activity_score =
            row.tcp_established * 3 + row.udp_endpoints * 2 + (row.tcp_total - row.tcp_established);
    }
    rows.sort_by(|a, b| {
        b.activity_score
            .cmp(&a.activity_score)
            .then_with(|| a.exe_name.cmp(&b.exe_name))
    });
    rows
}

/// The effective ignore set (lower-cased exe names): the user's list
/// plus the running game's own executables, which are ignored by
/// default (R3).
pub fn effective_ignored_set(user_ignored: &[String], game: Option<&GameEntry>) -> HashSet<String> {
    let mut set: HashSet<String> = user_ignored
        .iter()
        .map(|name| name.trim().to_lowercase())
        .filter(|name| !name.is_empty())
        .collect();
    if let Some(game) = game {
        for name in &game.exe_names {
            set.insert(name.to_lowercase());
        }
        if let Some(exe_path) = &game.exe_path {
            if let Some(name) = crate::game_library::file_name_lower(exe_path) {
                set.insert(name);
            }
        }
    }
    set
}

/// True when an executable belongs to the running game.
pub fn is_game_app(exe_name: &str, game: Option<&GameEntry>) -> bool {
    let Some(game) = game else {
        return false;
    };
    let lower = exe_name.to_lowercase();
    if game
        .exe_names
        .iter()
        .any(|n| n.eq_ignore_ascii_case(&lower))
    {
        return true;
    }
    if let Some(exe_path) = &game.exe_path {
        if crate::game_library::file_name_lower(exe_path).as_deref() == Some(lower.as_str()) {
            return true;
        }
    }
    false
}

/// Aggregates, drops the game itself, and marks user-ignored apps.
pub fn visible_apps(
    samples: &[ConnectionSample],
    ignored_set: &HashSet<String>,
    game: Option<&GameEntry>,
) -> Vec<VisibleApp> {
    aggregate(samples)
        .into_iter()
        .filter(|row| !is_game_app(&row.exe_name, game))
        .map(|row| {
            let ignored = ignored_set.contains(&row.exe_name.to_lowercase());
            VisibleApp { row, ignored }
        })
        .collect()
}

/// One-line approximate-traffic detail for the UI.
pub fn detail_text(app: &VisibleApp) -> String {
    let row = &app.row;
    let pid_text = if row.pids.len() <= 3 {
        row.pids
            .iter()
            .map(|pid| pid.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    } else {
        format!(
            "{}, {} +{} more",
            row.pids[0],
            row.pids[1],
            row.pids.len() - 2
        )
    };
    format!(
        "PID {pid_text} · {} established · {} TCP · {} UDP · approx.",
        row.tcp_established, row.tcp_total, row.udp_endpoints
    )
}

// ---------------------------------------------------------------------------
// OS connection enumeration
// ---------------------------------------------------------------------------

/// Samples active connections per process. `processes` supplies the
/// pid -> exe-name mapping (from the play-time snapshot). Empty on
/// unsupported platforms (never fabricated).
pub fn list_connection_samples(processes: &[RunningProcess]) -> Vec<ConnectionSample> {
    #[cfg(windows)]
    {
        windows::list_connection_samples(processes)
    }
    #[cfg(not(windows))]
    {
        let _ = processes;
        Vec::new()
    }
}

#[cfg(windows)]
mod windows {
    use super::ConnectionSample;
    use crate::processes::RunningProcess;
    use std::collections::HashMap;
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable,
    };

    const AF_INET: u32 = 2;
    // TCP_TABLE_OWNER_PID_ALL / UDP_TABLE_OWNER_PID (both value 1 in
    // their respective table-class enums).
    const TABLE_OWNER_PID: u32 = 1;
    const TCP_STATE_ESTABLISHED: u32 = 5;
    const TCP_ROW_BYTES: usize = 24;
    const UDP_ROW_BYTES: usize = 12;

    fn read_table(tcp: bool) -> Vec<u8> {
        let mut size: u32 = 0;
        let status = unsafe {
            if tcp {
                GetExtendedTcpTable(
                    std::ptr::null_mut(),
                    &mut size,
                    0,
                    AF_INET,
                    TABLE_OWNER_PID,
                    0,
                )
            } else {
                GetExtendedUdpTable(
                    std::ptr::null_mut(),
                    &mut size,
                    0,
                    AF_INET,
                    TABLE_OWNER_PID,
                    0,
                )
            }
        };
        // ERROR_INSUFFICIENT_BUFFER (122) is the documented sizing call.
        if status != 122 || size == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u8; size as usize];
        let status = unsafe {
            if tcp {
                GetExtendedTcpTable(
                    buffer.as_mut_ptr() as *mut std::ffi::c_void,
                    &mut size,
                    0,
                    AF_INET,
                    TABLE_OWNER_PID,
                    0,
                )
            } else {
                GetExtendedUdpTable(
                    buffer.as_mut_ptr() as *mut std::ffi::c_void,
                    &mut size,
                    0,
                    AF_INET,
                    TABLE_OWNER_PID,
                    0,
                )
            }
        };
        if status != 0 {
            return Vec::new();
        }
        buffer.truncate(size as usize);
        buffer
    }

    fn u32_at(buffer: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes([
            buffer[offset],
            buffer[offset + 1],
            buffer[offset + 2],
            buffer[offset + 3],
        ])
    }

    pub(super) fn list_connection_samples(processes: &[RunningProcess]) -> Vec<ConnectionSample> {
        let exe_by_pid: HashMap<u32, String> = processes
            .iter()
            .map(|p| (p.pid, p.exe_name.clone()))
            .collect();
        let mut by_pid: HashMap<u32, ConnectionSample> = HashMap::new();

        let tcp_table = read_table(true);
        if tcp_table.len() >= 4 {
            let count = u32_at(&tcp_table, 0) as usize;
            for row in 0..count {
                let offset = 4 + row * TCP_ROW_BYTES;
                if offset + TCP_ROW_BYTES > tcp_table.len() {
                    break;
                }
                let state = u32_at(&tcp_table, offset);
                let pid = u32_at(&tcp_table, offset + 20);
                let Some(exe_name) = exe_by_pid.get(&pid) else {
                    continue;
                };
                let sample = by_pid.entry(pid).or_insert_with(|| ConnectionSample {
                    pid,
                    exe_name: exe_name.clone(),
                    tcp_established: 0,
                    tcp_total: 0,
                    udp_endpoints: 0,
                });
                sample.tcp_total += 1;
                if state == TCP_STATE_ESTABLISHED {
                    sample.tcp_established += 1;
                }
            }
        }

        let udp_table = read_table(false);
        if udp_table.len() >= 4 {
            let count = u32_at(&udp_table, 0) as usize;
            for row in 0..count {
                let offset = 4 + row * UDP_ROW_BYTES;
                if offset + UDP_ROW_BYTES > udp_table.len() {
                    break;
                }
                let pid = u32_at(&udp_table, offset + 8);
                let Some(exe_name) = exe_by_pid.get(&pid) else {
                    continue;
                };
                let sample = by_pid.entry(pid).or_insert_with(|| ConnectionSample {
                    pid,
                    exe_name: exe_name.clone(),
                    tcp_established: 0,
                    tcp_total: 0,
                    udp_endpoints: 0,
                });
                sample.udp_endpoints += 1;
            }
        }

        let mut samples: Vec<ConnectionSample> = by_pid.into_values().collect();
        samples.sort_by_key(|s| s.pid);
        samples
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_library::GameEntry;

    fn sample(pid: u32, exe: &str, est: u32, total: u32, udp: u32) -> ConnectionSample {
        ConnectionSample {
            pid,
            exe_name: exe.to_lowercase(),
            tcp_established: est,
            tcp_total: total,
            udp_endpoints: udp,
        }
    }

    fn game() -> GameEntry {
        GameEntry::steam(
            730,
            "CS2".to_owned(),
            Some(r"C:\Steam\cs2".to_owned()),
            vec!["cs2.exe".to_owned()],
        )
    }

    #[test]
    fn aggregate_groups_by_exe_and_sorts_by_activity() {
        let samples = vec![
            sample(10, "chrome.exe", 2, 5, 1),
            sample(11, "chrome.exe", 1, 2, 0),
            sample(12, "discord.exe", 4, 4, 2),
            sample(13, "cs2.exe", 3, 6, 0),
        ];
        let rows = aggregate(&samples);
        assert_eq!(rows.len(), 3);
        // discord: 4*3 + 2*2 + 0 = 16; chrome: 3*3 + 1*2 + 4 = 15.
        assert_eq!(rows[0].exe_name, "discord.exe");
        assert_eq!(rows[0].activity_score, 16);
        let chrome = rows.iter().find(|r| r.exe_name == "chrome.exe").unwrap();
        assert_eq!(chrome.pids, vec![10, 11]);
        assert_eq!(chrome.tcp_established, 3);
        assert_eq!(chrome.tcp_total, 7);
        assert_eq!(chrome.udp_endpoints, 1);
    }

    #[test]
    fn game_itself_is_excluded_and_ignored_apps_are_marked() {
        let samples = vec![
            sample(10, "cs2.exe", 3, 6, 0),
            sample(11, "discord.exe", 2, 2, 1),
            sample(12, "chrome.exe", 1, 3, 0),
        ];
        let ignored = effective_ignored_set(&["Discord.EXE".to_owned()], Some(&game()));
        assert!(ignored.contains("discord.exe"));
        assert!(
            ignored.contains("cs2.exe"),
            "game exe ignored by default (R3)"
        );

        let visible = visible_apps(&samples, &ignored, Some(&game()));
        assert_eq!(visible.len(), 2);
        assert!(visible.iter().all(|v| v.row.exe_name != "cs2.exe"));
        let discord = visible
            .iter()
            .find(|v| v.row.exe_name == "discord.exe")
            .unwrap();
        assert!(discord.ignored);
        let chrome = visible
            .iter()
            .find(|v| v.row.exe_name == "chrome.exe")
            .unwrap();
        assert!(!chrome.ignored);
        assert!(detail_text(chrome).contains("approx."));
        assert!(detail_text(discord).contains("PID 11"));
    }

    #[test]
    fn standalone_game_exe_ignored_by_name() {
        let standalone = GameEntry::executable(
            "Indie".to_owned(),
            r"E:\Games\Indie\indie.exe".to_owned(),
            "Folder",
        );
        let ignored = effective_ignored_set(&[], Some(&standalone));
        assert!(ignored.contains("indie.exe"));
        assert!(is_game_app("INDIE.EXE", Some(&standalone)));
        assert!(!is_game_app("chrome.exe", Some(&standalone)));
        assert!(effective_ignored_set(&[], None).is_empty());
    }
}
