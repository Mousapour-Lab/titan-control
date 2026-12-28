//! Per-app network traffic while gaming (ticket 15).
//!
//! Windows IP Helper exposes *which* processes own TCP/UDP endpoints
//! (`GetExtendedTcpTable`/`GetExtendedUdpTable` with owner-PID classes)
//! but no per-process byte counters. The traffic figure here is therefore
//! an explicitly approximate proxy: the delta of each process's
//! `IO_COUNTERS.OtherTransferCount` between polls (collected in
//! [`crate::processes`]), grouped by app and divided by elapsed seconds.
//! It ranks apps by activity; it is not a packet-accurate meter.
//!
//! Sampling only happens while a tracked game runs (R4); the running
//! game itself (R3) and user-ignored apps (R2) are filtered out before
//! anything reaches the UI.

use crate::processes::ProcessInfo;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub struct TrafficSample {
    pub pid: u32,
    pub exe_name: String,
    pub exe_path: Option<String>,
    pub io_other_bytes: u64,
    pub connections: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrafficRate {
    /// Lowercased exe file name (stable key used for ignore matching).
    pub exe_name: String,
    /// Human-readable app label (exe stem, or name without `.exe`).
    pub display_name: String,
    pub bytes_per_sec: f64,
    pub connections: u32,
    pub pid_count: usize,
}

fn app_key(sample: &TrafficSample) -> String {
    if let Some(path) = &sample.exe_path {
        let path = path.trim();
        if !path.is_empty() {
            return crate::games::normalize_path_key_str(path);
        }
    }
    sample.exe_name.trim().to_ascii_lowercase()
}

fn display_name_for(exe_name: &str, exe_path: &Option<String>) -> String {
    let source = exe_path
        .as_deref()
        .filter(|path| !path.trim().is_empty())
        .map_or(exe_name, crate::processes::exe_file_name);
    let file = crate::processes::exe_file_name(source);
    let stem = file
        .strip_suffix(".exe")
        .or_else(|| file.strip_suffix(".EXE"))
        .unwrap_or(&file);
    if stem.is_empty() {
        "unknown app".to_owned()
    } else {
        stem.to_owned()
    }
}

/// Pure join of process infos with owner-PID connection counts. Only
/// processes that actually own endpoints become samples (R1).
pub fn samples_from_processes(
    processes: &[ProcessInfo],
    connection_counts: &BTreeMap<u32, u32>,
) -> Vec<TrafficSample> {
    processes
        .iter()
        .filter_map(|process| {
            let connections = connection_counts.get(&process.pid).copied()?;
            if connections == 0 {
                return None;
            }
            Some(TrafficSample {
                pid: process.pid,
                exe_name: if process.name.is_empty() {
                    process
                        .exe_path
                        .as_deref()
                        .map(crate::processes::exe_file_name)
                        .unwrap_or_default()
                } else {
                    process.name.clone()
                },
                exe_path: process.exe_path.clone(),
                io_other_bytes: process.io_other_bytes,
                connections,
            })
        })
        .collect()
}

/// Turns two sample sets into per-app rates sorted by activity.
/// Same-PID counter deltas only: a pid unseen in `previous` (or whose
/// counter went backwards, e.g. pid reuse) contributes zero this round.
pub fn compute_rates(
    previous: &[TrafficSample],
    current: &[TrafficSample],
    elapsed_secs: f64,
) -> Vec<TrafficRate> {
    let previous_by_pid: BTreeMap<u32, u64> = previous
        .iter()
        .map(|sample| (sample.pid, sample.io_other_bytes))
        .collect();
    let mut grouped: BTreeMap<String, TrafficRate> = BTreeMap::new();
    let mut delta_by_key: BTreeMap<String, u64> = BTreeMap::new();
    for sample in current {
        let key = app_key(sample);
        let delta = previous_by_pid
            .get(&sample.pid)
            .map(|before| sample.io_other_bytes.saturating_sub(*before))
            .unwrap_or(0);
        *delta_by_key.entry(key.clone()).or_default() += delta;
        let entry = grouped.entry(key).or_insert_with(|| TrafficRate {
            exe_name: sample.exe_name.trim().to_ascii_lowercase(),
            display_name: display_name_for(&sample.exe_name, &sample.exe_path),
            bytes_per_sec: 0.0,
            connections: 0,
            pid_count: 0,
        });
        entry.connections += sample.connections;
        entry.pid_count += 1;
        if entry.display_name == "unknown app" {
            entry.display_name = display_name_for(&sample.exe_name, &sample.exe_path);
        }
    }
    let mut rates: Vec<TrafficRate> = grouped
        .into_iter()
        .map(|(key, mut rate)| {
            let delta = delta_by_key.get(&key).copied().unwrap_or(0);
            rate.bytes_per_sec = if elapsed_secs > 0.0 {
                delta as f64 / elapsed_secs
            } else {
                0.0
            };
            rate
        })
        .collect();
    rates.sort_by(|a, b| {
        b.bytes_per_sec
            .partial_cmp(&a.bytes_per_sec)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.connections.cmp(&a.connections))
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    rates
}

/// Applies the visibility rules (R2/R3/R4): outside a game nothing is
/// shown; ignored apps and the running game's own processes (matched by
/// exe file name) are hidden.
pub fn visible_traffic(
    rates: &[TrafficRate],
    ignored_exe_names: &HashSet<String>,
    game_exe_names: &HashSet<String>,
    in_game: bool,
) -> Vec<TrafficRate> {
    if !in_game {
        return Vec::new();
    }
    rates
        .iter()
        .filter(|rate| {
            !ignored_exe_names.contains(&rate.exe_name) && !game_exe_names.contains(&rate.exe_name)
        })
        .cloned()
        .collect()
}

/// Stateful sampler: first sample is the baseline, later samples produce
/// rates. `reset` is called when the game session ends (R4).
#[derive(Debug, Default)]
pub struct TrafficSampler {
    previous: Vec<TrafficSample>,
    previous_at_secs: Option<f64>,
}

impl TrafficSampler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        self.previous.clear();
        self.previous_at_secs = None;
    }

    pub fn sample(&mut self, current: Vec<TrafficSample>, now_secs: f64) -> Vec<TrafficRate> {
        let rates = match self.previous_at_secs {
            Some(previous_at) => compute_rates(&self.previous, &current, now_secs - previous_at),
            None => Vec::new(),
        };
        self.previous = current;
        self.previous_at_secs = Some(now_secs);
        rates
    }
}

pub fn format_rate(bytes_per_sec: f64) -> String {
    if !bytes_per_sec.is_finite() || bytes_per_sec < 0.0 {
        return "0 B/s".to_owned();
    }
    if bytes_per_sec >= 1_048_576.0 {
        format!("{:.1} MiB/s", bytes_per_sec / 1_048_576.0)
    } else if bytes_per_sec >= 1_024.0 {
        format!("{:.0} KiB/s", bytes_per_sec / 1_024.0)
    } else {
        format!("{bytes_per_sec:.0} B/s")
    }
}

// ---------------------------------------------------------------------------
// Windows owner-PID tables (IPv4 + IPv6)
// ---------------------------------------------------------------------------

/// Parses owner pids out of a `MIB_*TABLE_OWNER_PID` buffer: a u32 entry
/// count followed by fixed-stride rows; the pid sits at a fixed offset in
/// each row. Pure so the layouts are testable with synthetic buffers.
pub fn parse_owner_pids(buffer: &[u8], stride: usize, pid_offset: usize) -> Vec<u32> {
    let read_u32 = |offset: usize| -> Option<u32> {
        buffer
            .get(offset..offset + 4)
            .map(|slice| u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    let Some(count) = read_u32(0) else {
        return Vec::new();
    };
    let mut pids = Vec::new();
    for index in 0..usize::try_from(count).unwrap_or(usize::MAX) {
        let Some(offset) = 4usize
            .checked_add(index.saturating_mul(stride))
            .and_then(|start| start.checked_add(pid_offset))
        else {
            break;
        };
        let Some(pid) = read_u32(offset) else {
            break;
        };
        pids.push(pid);
    }
    pids
}

#[cfg(target_os = "windows")]
fn fetch_owner_table(
    get_table: unsafe extern "system" fn(
        *mut std::ffi::c_void,
        *mut u32,
        i32,
        u32,
        i32,
        u32,
    ) -> u32,
    table_class: i32,
    family: u32,
) -> Vec<u8> {
    // SAFETY: two-pass sizing per the IP Helper contract (ERROR_INSUFFICIENT_BUFFER = 122).
    unsafe {
        let mut size: u32 = 0;
        let first = get_table(std::ptr::null_mut(), &mut size, 0, family, table_class, 0);
        if first != 122 || size == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u8; size as usize];
        let second = get_table(
            buffer.as_mut_ptr().cast::<std::ffi::c_void>(),
            &mut size,
            0,
            family,
            table_class,
            0,
        );
        if second != 0 {
            return Vec::new();
        }
        buffer.truncate(size as usize);
        buffer
    }
}

/// Counts TCP+UDP endpoints per owning pid (IPv4 and IPv6).
#[cfg(target_os = "windows")]
pub fn connection_counts_by_pid() -> BTreeMap<u32, u32> {
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
    };
    // AF_INET = 2, AF_INET6 = 23 (Winsock address families).
    let mut counts: BTreeMap<u32, u32> = BTreeMap::new();
    let mut add = |pids: Vec<u32>| {
        for pid in pids {
            *counts.entry(pid).or_default() += 1;
        }
    };
    // SAFETY: buffers are owned locals for the duration of each parse.
    unsafe {
        // MIB_TCPROW_OWNER_PID: 6 x u32, dwOwningPid at offset 20, stride 24.
        add(parse_owner_pids(
            &fetch_owner_table(GetExtendedTcpTable, TCP_TABLE_OWNER_PID_ALL, 2),
            24,
            20,
        ));
        // MIB_TCP6ROW_OWNER_PID: pid at offset 52, stride 56.
        add(parse_owner_pids(
            &fetch_owner_table(GetExtendedTcpTable, TCP_TABLE_OWNER_PID_ALL, 23),
            56,
            52,
        ));
        // MIB_UDPROW_OWNER_PID: pid at offset 8, stride 12.
        add(parse_owner_pids(
            &fetch_owner_table(GetExtendedUdpTable, UDP_TABLE_OWNER_PID, 2),
            12,
            8,
        ));
        // MIB_UDP6ROW_OWNER_PID: pid at offset 24, stride 28.
        add(parse_owner_pids(
            &fetch_owner_table(GetExtendedUdpTable, UDP_TABLE_OWNER_PID, 23),
            28,
            24,
        ));
    }
    counts
}

#[cfg(not(target_os = "windows"))]
pub fn connection_counts_by_pid() -> BTreeMap<u32, u32> {
    BTreeMap::new()
}

/// Platform entry point used by the poll loop: current samples for all
/// processes that own network endpoints.
pub fn collect_samples(processes: &[ProcessInfo]) -> Vec<TrafficSample> {
    samples_from_processes(processes, &connection_counts_by_pid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::processes::ProcessInfo;

    fn info(pid: u32, name: &str, io: u64, thread_count: u32) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.to_owned(),
            exe_path: Some(format!("C:\\Apps\\{name}")),
            thread_count,
            cpu_time_100ns: 0,
            io_other_bytes: io,
        }
    }

    fn sample(pid: u32, name: &str, io: u64, conns: u32) -> TrafficSample {
        TrafficSample {
            pid,
            exe_name: name.to_owned(),
            exe_path: Some(format!("C:\\Apps\\{name}")),
            io_other_bytes: io,
            connections: conns,
        }
    }

    #[test]
    fn rates_group_by_app_sort_and_divide_by_elapsed() {
        let previous = vec![
            sample(10, "discord.exe", 1_000, 2),
            sample(11, "discord.exe", 2_000, 1),
            sample(20, "chrome.exe", 5_000, 4),
        ];
        let current = vec![
            sample(10, "discord.exe", 11_000, 3),
            sample(11, "discord.exe", 4_000, 1),
            sample(20, "chrome.exe", 6_000, 2),
            sample(30, "newapp.exe", 9_999, 1),
        ];
        let rates = compute_rates(&previous, &current, 10.0);
        assert_eq!(rates.len(), 3);
        // discord: (10000 + 2000) / 10 = 1200 B/s, summed over both pids.
        assert_eq!(rates[0].exe_name, "discord.exe");
        assert_eq!(rates[0].bytes_per_sec, 1200.0);
        assert_eq!(rates[0].connections, 4);
        assert_eq!(rates[0].pid_count, 2);
        assert_eq!(rates[0].display_name, "discord");
        // chrome: 1000/10.
        assert_eq!(rates[1].exe_name, "chrome.exe");
        assert_eq!(rates[1].bytes_per_sec, 100.0);
        // Unseen pid contributes zero this round but still lists.
        assert_eq!(rates[2].exe_name, "newapp.exe");
        assert_eq!(rates[2].bytes_per_sec, 0.0);
    }

    #[test]
    fn counter_reset_and_zero_elapsed_never_go_negative() {
        let previous = vec![sample(10, "a.exe", 5_000, 1)];
        let current = vec![sample(10, "a.exe", 100, 1)];
        let rates = compute_rates(&previous, &current, 5.0);
        assert_eq!(rates[0].bytes_per_sec, 0.0);
        let rates = compute_rates(&previous, &current, 0.0);
        assert_eq!(rates[0].bytes_per_sec, 0.0);
    }

    #[test]
    fn visible_traffic_hides_ignored_and_the_game_itself() {
        let rates = vec![
            TrafficRate {
                exe_name: "discord.exe".to_owned(),
                display_name: "discord".to_owned(),
                bytes_per_sec: 900.0,
                connections: 2,
                pid_count: 1,
            },
            TrafficRate {
                exe_name: "cs2.exe".to_owned(),
                display_name: "cs2".to_owned(),
                bytes_per_sec: 500.0,
                connections: 1,
                pid_count: 1,
            },
            TrafficRate {
                exe_name: "chrome.exe".to_owned(),
                display_name: "chrome".to_owned(),
                bytes_per_sec: 100.0,
                connections: 3,
                pid_count: 1,
            },
        ];
        let ignored: HashSet<String> = ["discord.exe".to_owned()].into_iter().collect();
        let game: HashSet<String> = ["cs2.exe".to_owned()].into_iter().collect();
        let visible = visible_traffic(&rates, &ignored, &game, true);
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].exe_name, "chrome.exe");
        // Outside a game, nothing is shown at all (R4).
        assert!(visible_traffic(&rates, &ignored, &game, false).is_empty());
    }

    #[test]
    fn samples_only_include_processes_with_connections() {
        let processes = vec![
            info(10, "discord.exe", 1_000, 20),
            info(11, "idle.exe", 0, 1),
            info(12, "chrome.exe", 5_000, 30),
        ];
        let mut counts = BTreeMap::new();
        counts.insert(10, 2);
        counts.insert(12, 5);
        let samples = samples_from_processes(&processes, &counts);
        assert_eq!(samples.len(), 2);
        assert_eq!(samples[0].pid, 10);
        assert_eq!(samples[0].connections, 2);
        assert_eq!(samples[1].connections, 5);
    }

    #[test]
    fn sampler_baseline_then_rates_then_reset() {
        let mut sampler = TrafficSampler::new();
        let first = sampler.sample(vec![sample(10, "discord.exe", 1_000, 1)], 100.0);
        assert!(
            first.is_empty(),
            "first sample only establishes the baseline"
        );
        let second = sampler.sample(vec![sample(10, "discord.exe", 11_000, 1)], 110.0);
        assert_eq!(second[0].bytes_per_sec, 1_000.0);
        sampler.reset();
        let after_reset = sampler.sample(vec![sample(10, "discord.exe", 21_000, 1)], 120.0);
        assert!(after_reset.is_empty());
    }

    #[test]
    fn owner_pid_table_parsing_uses_stride_and_offset() {
        // Two rows, stride 12, pid at offset 8 (UDP owner layout).
        let mut buffer = vec![0u8; 4 + 24];
        buffer[0..4].copy_from_slice(&2u32.to_le_bytes());
        buffer[12..16].copy_from_slice(&4242u32.to_le_bytes());
        buffer[24..28].copy_from_slice(&777u32.to_le_bytes());
        assert_eq!(parse_owner_pids(&buffer, 12, 8), vec![4242, 777]);
        // Truncated buffer stops cleanly.
        assert_eq!(parse_owner_pids(&buffer[..10], 12, 8), Vec::<u32>::new());
        assert!(parse_owner_pids(&[], 12, 8).is_empty());
    }

    #[test]
    fn format_rate_table() {
        assert_eq!(format_rate(0.0), "0 B/s");
        assert_eq!(format_rate(512.0), "512 B/s");
        assert_eq!(format_rate(2_048.0), "2 KiB/s");
        assert_eq!(format_rate(1_572_864.0), "1.5 MiB/s");
    }
}
