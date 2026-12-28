//! Gaming-mode nuisance handling (ticket 18).
//!
//! The decision core here is pure and defensive: a process can only be
//! *selected* for closing when it is on the user's enabled nuisance list
//! AND its CPU or thread count is over threshold AND it is not protected.
//! Windows system processes, security/antivirus products, TITAN Control
//! itself, selected communication apps, and anything on the user's
//! traffic-ignore list are never selected (R4). Actual termination is a
//! separate, injectable step so tests never kill anything.

use crate::processes::ProcessInfo;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// CPU percent at/above which an enabled nuisance app becomes closable.
pub const CPU_THRESHOLD_PERCENT: f64 = 15.0;
/// Thread count above which an enabled nuisance app becomes closable.
pub const THREAD_THRESHOLD: u32 = 120;

/// Default nuisance candidates (ticket 18, R1): browsers, OneDrive/Teams
/// and common sync tools. Every entry is individually toggleable.
pub const DEFAULT_NUISANCE: &[(&str, &str)] = &[
    ("chrome.exe", "Google Chrome"),
    ("msedge.exe", "Microsoft Edge"),
    ("firefox.exe", "Mozilla Firefox"),
    ("brave.exe", "Brave Browser"),
    ("opera.exe", "Opera"),
    ("OneDrive.exe", "OneDrive"),
    ("ms-teams.exe", "Microsoft Teams"),
    ("Teams.exe", "Microsoft Teams (classic)"),
    ("Dropbox.exe", "Dropbox"),
    ("GoogleDriveFS.exe", "Google Drive"),
    ("pCloud.exe", "pCloud Drive"),
    ("MEGA.exe", "MEGA"),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NuisancePref {
    pub exe_name: String,
    pub label: String,
    pub enabled: bool,
}

/// Merges persisted preferences with the defaults: known apps keep their
/// saved on/off state, new defaults start enabled, and user-added apps
/// that are no longer defaults are preserved at the end (R1).
pub fn default_prefs(saved: &[NuisancePref]) -> Vec<NuisancePref> {
    let saved_by_exe: BTreeMap<String, &NuisancePref> = saved
        .iter()
        .map(|pref| (pref.exe_name.to_ascii_lowercase(), pref))
        .collect();
    let mut prefs: Vec<NuisancePref> = DEFAULT_NUISANCE
        .iter()
        .map(|(exe_name, label)| {
            let saved_pref = saved_by_exe.get(&exe_name.to_ascii_lowercase());
            NuisancePref {
                exe_name: (*exe_name).to_owned(),
                label: saved_pref
                    .map(|pref| pref.label.clone())
                    .unwrap_or_else(|| (*label).to_owned()),
                enabled: saved_pref.is_none_or(|pref| pref.enabled),
            }
        })
        .collect();
    for pref in saved {
        let is_default = DEFAULT_NUISANCE
            .iter()
            .any(|(exe_name, _)| exe_name.eq_ignore_ascii_case(&pref.exe_name));
        if !is_default {
            prefs.push(pref.clone());
        }
    }
    prefs
}

// ---------------------------------------------------------------------------
// Protection rules (ticket 18, R4)
// ---------------------------------------------------------------------------

/// Windows shell/system process names that must never be touched.
const SYSTEM_PROCESSES: &[&str] = &[
    "system",
    "registry",
    "idle",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "dllhost.exe",
    "dwm.exe",
    "explorer.exe",
    "spoolsv.exe",
    "conhost.exe",
    "fontdrvhost.exe",
    "sihost.exe",
    "taskhostw.exe",
    "audiodg.exe",
    "wmiprvse.exe",
    "trustedinstaller.exe",
    "vssvc.exe",
    "searchindexer.exe",
    "searchprotocolhost.exe",
    "searchfilterhost.exe",
    "runtimebroker.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "textinputhost.exe",
    "ctfmon.exe",
    "winver",
];

/// Substrings identifying security/antivirus products.
const SECURITY_NAME_MARKERS: &[&str] = &[
    "msmpeng",
    "nissrv",
    "securityhealth",
    "windefend",
    "mpdefender",
    "antimalware",
    "defender",
    "avp.exe",
    "avast",
    "avgui",
    "kaspersky",
    "mcafee",
    "norton",
    "sophos",
    "esets",
    "bitdefender",
    "malwarebytes",
    "mbam.exe",
    "sense.exe",
    "crowdstrike",
    "falcon",
    "sentinelone",
    "carbonblack",
    "cb.exe",
    "cybereason",
    "trendmicro",
    "f-secure",
    "webroot",
    "comodo",
    "zonealarm",
];

/// Communication apps the user is assumed to always want alive during a
/// game. (Teams is deliberately absent: ticket 18 R1 lists it as a
/// default nuisance candidate, toggleable like everything else — turning
/// Teams off, or adding it to the ticket-15 ignore list, protects it.)
const PROTECTED_COMMUNICATION: &[&str] = &[
    "discord.exe",
    "telegram.exe",
    "whatsapp.exe",
    "signal.exe",
    "zoom.exe",
    "slack.exe",
    "skype.exe",
    "webex.exe",
];

/// True when a process must never be selected for closing.
pub fn is_protected_process(
    exe_name: &str,
    self_exe_name: &str,
    user_protected: &HashSet<String>,
) -> bool {
    let name = exe_name.trim().to_ascii_lowercase();
    if name.is_empty() {
        return true;
    }
    if SYSTEM_PROCESSES.contains(&name.as_str()) {
        return true;
    }
    if !self_exe_name.trim().is_empty() && name == self_exe_name.trim().to_ascii_lowercase() {
        return true;
    }
    if user_protected.contains(&name) {
        return true;
    }
    if PROTECTED_COMMUNICATION.contains(&name.as_str()) {
        return true;
    }
    SECURITY_NAME_MARKERS
        .iter()
        .any(|marker| name.contains(marker))
}

// ---------------------------------------------------------------------------
// Load measurement + threshold decisions (ticket 18, R2)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessLoad {
    pub pid: u32,
    pub exe_name: String,
    pub cpu_percent: f64,
    pub thread_count: u32,
}

/// Computes per-process CPU percent from cumulative CPU-time deltas
/// between two snapshots. New pids report 0% CPU (no baseline yet) but
/// their current thread count is still usable.
pub fn process_loads(
    previous: &[ProcessInfo],
    current: &[ProcessInfo],
    elapsed_secs: f64,
) -> Vec<ProcessLoad> {
    let previous_cpu: BTreeMap<u32, u64> = previous
        .iter()
        .map(|process| (process.pid, process.cpu_time_100ns))
        .collect();
    current
        .iter()
        .map(|process| {
            let cpu_percent = match previous_cpu.get(&process.pid) {
                Some(before) if elapsed_secs > 0.0 => {
                    let delta_units = process.cpu_time_100ns.saturating_sub(*before);
                    delta_units as f64 / (elapsed_secs * 10_000_000.0) * 100.0
                }
                _ => 0.0,
            };
            ProcessLoad {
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
                cpu_percent,
                thread_count: process.thread_count,
            }
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseDecision {
    pub pid: u32,
    pub exe_name: String,
    pub reason: String,
}

/// The pure safety decision (R2/R4): enabled nuisance app + over
/// threshold + not protected. Output is sorted by exe name then pid.
pub fn decide_closable(
    loads: &[ProcessLoad],
    prefs: &[NuisancePref],
    user_protected: &HashSet<String>,
    self_exe_name: &str,
) -> Vec<CloseDecision> {
    let enabled: HashSet<String> = prefs
        .iter()
        .filter(|pref| pref.enabled)
        .map(|pref| pref.exe_name.trim().to_ascii_lowercase())
        .collect();
    let mut decisions = Vec::new();
    for load in loads {
        let name = load.exe_name.trim().to_ascii_lowercase();
        if !enabled.contains(&name) {
            continue;
        }
        if is_protected_process(&load.exe_name, self_exe_name, user_protected) {
            continue;
        }
        let mut reasons: Vec<String> = Vec::new();
        if load.cpu_percent >= CPU_THRESHOLD_PERCENT {
            reasons.push(format!(
                "CPU {:.0}% (threshold {:.0}%)",
                load.cpu_percent, CPU_THRESHOLD_PERCENT
            ));
        }
        if load.thread_count > THREAD_THRESHOLD {
            reasons.push(format!(
                "{} threads (threshold {})",
                load.thread_count, THREAD_THRESHOLD
            ));
        }
        if reasons.is_empty() {
            continue;
        }
        decisions.push(CloseDecision {
            pid: load.pid,
            exe_name: load.exe_name.clone(),
            reason: reasons.join(" and "),
        });
    }
    decisions.sort_by(|a, b| {
        a.exe_name
            .to_ascii_lowercase()
            .cmp(&b.exe_name.to_ascii_lowercase())
            .then_with(|| a.pid.cmp(&b.pid))
    });
    decisions
}

/// Manual vs auto mode (R3): in manual mode nothing closes until the
/// user clicks; in auto mode the same decisions close immediately.
pub fn closable_now(decisions: &[CloseDecision], auto_close: bool) -> Vec<CloseDecision> {
    if auto_close {
        decisions.to_vec()
    } else {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Termination (separate from deciding) + run record (ticket 18, R5)
// ---------------------------------------------------------------------------

pub trait ProcessTerminator {
    fn terminate(&self, pid: u32) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedRecord {
    pub exe_name: String,
    pub pid: u32,
    pub reason: String,
    pub closed_at_unix: i64,
}

/// Closes every decision via the terminator, partitioning successes
/// (recorded, never relaunched — R5) from failures (kept for the UI).
pub fn close_processes<T: ProcessTerminator>(
    decisions: &[CloseDecision],
    terminator: &T,
    closed_at_unix: i64,
) -> (Vec<ClosedRecord>, Vec<(CloseDecision, String)>) {
    let mut closed = Vec::new();
    let mut failed = Vec::new();
    for decision in decisions {
        match terminator.terminate(decision.pid) {
            Ok(()) => closed.push(ClosedRecord {
                exe_name: decision.exe_name.clone(),
                pid: decision.pid,
                reason: decision.reason.clone(),
                closed_at_unix,
            }),
            Err(error) => failed.push((decision.clone(), error)),
        }
    }
    (closed, failed)
}

#[derive(Debug, Default)]
pub struct WindowsTerminator;

impl ProcessTerminator for WindowsTerminator {
    #[cfg(target_os = "windows")]
    fn terminate(&self, pid: u32) -> Result<(), String> {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess},
        };
        // SAFETY: the handle is closed exactly once on every path.
        unsafe {
            let handle = OpenProcess(PROCESS_TERMINATE, 0, pid);
            if handle.is_null() {
                return Err(format!("could not open process {pid} for termination"));
            }
            let result = TerminateProcess(handle, 1);
            CloseHandle(handle);
            if result == 0 {
                return Err(format!("could not terminate process {pid}"));
            }
        }
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    fn terminate(&self, pid: u32) -> Result<(), String> {
        Err(format!(
            "process termination is only implemented on Windows (pid {pid} untouched)"
        ))
    }
}

// ---------------------------------------------------------------------------
// Poll-time state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct GamingModeState {
    pub prefs: Vec<NuisancePref>,
    pub auto_close: bool,
    /// Latest decisions (shown with reasons in manual mode, R3).
    pub pending: Vec<CloseDecision>,
    /// Everything closed during this app run (listed, never relaunched, R5).
    pub closed: Vec<ClosedRecord>,
    previous_processes: Vec<ProcessInfo>,
    previous_at_secs: Option<f64>,
}

impl GamingModeState {
    pub fn new(prefs: Vec<NuisancePref>, auto_close: bool) -> Self {
        Self {
            prefs,
            auto_close,
            pending: Vec::new(),
            closed: Vec::new(),
            previous_processes: Vec::new(),
            previous_at_secs: None,
        }
    }

    /// One poll: measure loads against the previous snapshot, decide,
    /// remember the pending list, and return the fresh decisions.
    pub fn evaluate(
        &mut self,
        current: &[ProcessInfo],
        user_protected: &HashSet<String>,
        self_exe_name: &str,
        now_secs: f64,
    ) -> Vec<CloseDecision> {
        let elapsed = self
            .previous_at_secs
            .map(|previous| now_secs - previous)
            .unwrap_or(0.0);
        let loads = process_loads(&self.previous_processes, current, elapsed);
        self.pending = decide_closable(&loads, &self.prefs, user_protected, self_exe_name);
        self.previous_processes = current.to_vec();
        self.previous_at_secs = Some(now_secs);
        self.pending.clone()
    }

    /// Drops decisions for pids that were actually closed (successful
    /// terminations) and appends them to the run record.
    pub fn record_closed(&mut self, mut records: Vec<ClosedRecord>) {
        let closed_pids: HashSet<u32> = records.iter().map(|record| record.pid).collect();
        self.pending
            .retain(|decision| !closed_pids.contains(&decision.pid));
        self.closed.append(&mut records);
    }

    pub fn reset_baseline(&mut self) {
        self.previous_processes.clear();
        self.previous_at_secs = None;
        self.pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pref(exe: &str, enabled: bool) -> NuisancePref {
        NuisancePref {
            exe_name: exe.to_owned(),
            label: exe.trim_end_matches(".exe").to_owned(),
            enabled,
        }
    }

    fn load(pid: u32, exe: &str, cpu: f64, threads: u32) -> ProcessLoad {
        ProcessLoad {
            pid,
            exe_name: exe.to_owned(),
            cpu_percent: cpu,
            thread_count: threads,
        }
    }

    fn process(pid: u32, name: &str, cpu_units: u64, threads: u32) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.to_owned(),
            exe_path: None,
            thread_count: threads,
            cpu_time_100ns: cpu_units,
            io_other_bytes: 0,
        }
    }

    #[test]
    fn defaults_include_browsers_onedrive_teams_and_sync_tools() {
        let prefs = default_prefs(&[]);
        let names: Vec<&str> = prefs.iter().map(|p| p.exe_name.as_str()).collect();
        assert!(names.contains(&"chrome.exe"));
        assert!(names.contains(&"msedge.exe"));
        assert!(names.contains(&"OneDrive.exe"));
        assert!(names.contains(&"ms-teams.exe"));
        assert!(names.contains(&"Dropbox.exe"));
        assert!(prefs.iter().all(|p| p.enabled), "defaults start enabled");
    }

    #[test]
    fn saved_toggle_and_custom_entries_survive_the_merge() {
        let saved = vec![pref("chrome.exe", false), pref("MySyncTool.exe", true)];
        let prefs = default_prefs(&saved);
        let chrome = prefs.iter().find(|p| p.exe_name == "chrome.exe").unwrap();
        assert!(!chrome.enabled);
        let custom = prefs
            .iter()
            .find(|p| p.exe_name == "MySyncTool.exe")
            .unwrap();
        assert!(custom.enabled);
        // The custom entry comes after the defaults.
        assert_eq!(prefs.last().unwrap().exe_name, "MySyncTool.exe");
    }

    #[test]
    fn protected_processes_are_never_selected() {
        // Even with every axis over threshold and prefs force-enabled,
        // system/security/self/communication apps must survive.
        let prefs = vec![
            pref("lsass.exe", true),
            pref("svchost.exe", true),
            pref("explorer.exe", true),
            pref("MsMpEng.exe", true),
            pref("avp.exe", true),
            pref("titan-desktop.exe", true),
            pref("Discord.exe", true),
            pref("Telegram.exe", true),
        ];
        let loads: Vec<ProcessLoad> = prefs
            .iter()
            .enumerate()
            .map(|(i, p)| load(100 + i as u32, &p.exe_name, 95.0, 900))
            .collect();
        let decisions = decide_closable(&loads, &prefs, &HashSet::new(), "titan-desktop.exe");
        assert!(decisions.is_empty(), "got {decisions:?}");
    }

    #[test]
    fn user_protected_and_self_names_are_case_insensitive() {
        assert!(is_protected_process("DISCORD.EXE", "", &HashSet::new()));
        assert!(is_protected_process(
            "TITAN-DESKTOP.EXE",
            "titan-desktop.exe",
            &HashSet::new()
        ));
        let protected: HashSet<String> = ["teams.exe".to_owned()].into_iter().collect();
        assert!(is_protected_process("Teams.exe", "", &protected));
        assert!(!is_protected_process(
            "chrome.exe",
            "titan-desktop.exe",
            &HashSet::new()
        ));
    }

    #[test]
    fn threshold_decisions_cpu_threads_and_disabled() {
        let prefs = vec![
            pref("chrome.exe", true),
            pref("brave.exe", true),
            pref("firefox.exe", false),
            pref("msedge.exe", true),
        ];
        let loads = vec![
            load(1, "chrome.exe", 42.0, 10),
            load(2, "brave.exe", 1.0, 250),
            load(3, "firefox.exe", 99.0, 500),
            load(4, "msedge.exe", 5.0, 30),
            load(5, "spotify.exe", 80.0, 400),
        ];
        let decisions = decide_closable(&loads, &prefs, &HashSet::new(), "titan-desktop.exe");
        assert_eq!(decisions.len(), 2);
        let by_exe: BTreeMap<&str, &CloseDecision> =
            decisions.iter().map(|d| (d.exe_name.as_str(), d)).collect();
        assert!(by_exe["brave.exe"].reason.contains("threads"));
        assert!(by_exe["chrome.exe"].reason.contains("CPU 42%"));
    }

    #[test]
    fn manual_mode_waits_auto_mode_closes_same_decisions() {
        let decisions = vec![CloseDecision {
            pid: 7,
            exe_name: "chrome.exe".to_owned(),
            reason: "CPU 42%".to_owned(),
        }];
        assert!(closable_now(&decisions, false).is_empty());
        assert_eq!(closable_now(&decisions, true), decisions);
    }

    #[test]
    fn cpu_percent_is_delta_over_elapsed_wall_time() {
        let previous = vec![process(10, "chrome.exe", 0, 40)];
        // 25_000_000 x 100ns = 2.5s CPU over 5s wall = 50%.
        let current = vec![process(10, "chrome.exe", 25_000_000, 41)];
        let loads = process_loads(&previous, &current, 5.0);
        assert_eq!(loads[0].cpu_percent, 50.0);
        assert_eq!(loads[0].thread_count, 41);
        // Brand-new pid: no baseline -> 0% CPU, threads still counted.
        let fresh = process_loads(&[], &current, 5.0);
        assert_eq!(fresh[0].cpu_percent, 0.0);
        assert_eq!(fresh[0].thread_count, 41);
    }

    struct StubTerminator {
        failing_pids: HashSet<u32>,
    }

    impl ProcessTerminator for StubTerminator {
        fn terminate(&self, pid: u32) -> Result<(), String> {
            if self.failing_pids.contains(&pid) {
                Err("access denied".to_owned())
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn close_processes_records_successes_and_keeps_failures() {
        let decisions = vec![
            CloseDecision {
                pid: 1,
                exe_name: "chrome.exe".to_owned(),
                reason: "CPU 42%".to_owned(),
            },
            CloseDecision {
                pid: 2,
                exe_name: "brave.exe".to_owned(),
                reason: "250 threads".to_owned(),
            },
        ];
        let terminator = StubTerminator {
            failing_pids: [2].into_iter().collect(),
        };
        let (closed, failed) = close_processes(&decisions, &terminator, 1_700_000_000);
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].exe_name, "chrome.exe");
        assert_eq!(closed[0].closed_at_unix, 1_700_000_000);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0.pid, 2);
    }

    #[test]
    fn evaluate_state_tracks_pending_and_records_closed() {
        let mut state = GamingModeState::new(vec![pref("chrome.exe", true)], false);
        let go = |state: &mut GamingModeState, cpu: u64, threads: u32, at: f64| {
            state.evaluate(
                &[process(10, "chrome.exe", cpu, threads)],
                &HashSet::new(),
                "titan-desktop.exe",
                at,
            )
        };
        // First poll: thread-heavy Chrome is already decidable.
        let first = go(&mut state, 0, 300, 100.0);
        assert_eq!(first.len(), 1);
        assert!(first[0].reason.contains("threads"));
        // Second poll: CPU jumps too.
        let second = go(&mut state, 50_000_000, 300, 105.0);
        assert_eq!(second.len(), 1);
        assert!(second[0].reason.contains("CPU"));
        state.record_closed(vec![ClosedRecord {
            exe_name: "chrome.exe".to_owned(),
            pid: 10,
            reason: second[0].reason.clone(),
            closed_at_unix: 1_700_000_105,
        }]);
        assert!(state.pending.is_empty());
        assert_eq!(state.closed.len(), 1);
    }

    #[test]
    fn toggling_one_app_does_not_change_others() {
        let mut prefs = default_prefs(&[]);
        let chrome = prefs
            .iter_mut()
            .find(|p| p.exe_name == "chrome.exe")
            .unwrap();
        chrome.enabled = false;
        let loads = vec![load(1, "chrome.exe", 90.0, 900)];
        assert!(decide_closable(&loads, &prefs, &HashSet::new(), "titan-desktop.exe").is_empty());
        // Re-enabling makes the same load closable again.
        prefs
            .iter_mut()
            .find(|p| p.exe_name == "chrome.exe")
            .unwrap()
            .enabled = true;
        assert_eq!(
            decide_closable(&loads, &prefs, &HashSet::new(), "titan-desktop.exe").len(),
            1
        );
    }
}
