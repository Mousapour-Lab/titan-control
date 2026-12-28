//! Gaming-mode nuisance-app policy (ticket 18).
//!
//! Pure decision logic only: which running processes may be closed during
//! a game, and why. The actual termination is one guarded call in
//! `crate::platform`, reached from `main` either immediately (auto-close
//! opt-in) or after the user presses the close button (manual mode).
//!
//! Safety invariants enforced here (R4): Windows system processes, known
//! security/antivirus products, TITAN Control itself, the running game,
//! and user-protected communication apps are never candidates — no matter
//! their CPU or thread counts.

use crate::processes::{ProcessInfo, normalize_exe_name};
use std::collections::{HashMap, HashSet};

/// CPU usage (percent of one core) at or above which an enabled nuisance
/// app counts as wasting resources during a game.
pub const CPU_THRESHOLD_PERCENT: f64 = 5.0;
/// Thread count at or above which an enabled nuisance app counts as
/// wasting resources during a game.
pub const THREAD_THRESHOLD: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NuisanceApp {
    /// Normalized executable name.
    pub exe_name: &'static str,
    pub display_name: &'static str,
}

/// Default nuisance list (R1): browsers, OneDrive, Teams and sync tools.
pub const DEFAULT_NUISANCE: &[NuisanceApp] = &[
    NuisanceApp {
        exe_name: "chrome.exe",
        display_name: "Google Chrome",
    },
    NuisanceApp {
        exe_name: "msedge.exe",
        display_name: "Microsoft Edge",
    },
    NuisanceApp {
        exe_name: "firefox.exe",
        display_name: "Mozilla Firefox",
    },
    NuisanceApp {
        exe_name: "brave.exe",
        display_name: "Brave",
    },
    NuisanceApp {
        exe_name: "onedrive.exe",
        display_name: "OneDrive",
    },
    NuisanceApp {
        exe_name: "ms-teams.exe",
        display_name: "Microsoft Teams",
    },
    NuisanceApp {
        exe_name: "teams.exe",
        display_name: "Microsoft Teams (classic)",
    },
    NuisanceApp {
        exe_name: "dropbox.exe",
        display_name: "Dropbox",
    },
    NuisanceApp {
        exe_name: "googledrivefs.exe",
        display_name: "Google Drive",
    },
    NuisanceApp {
        exe_name: "megasync.exe",
        display_name: "MEGA sync",
    },
];

/// Communication apps protected by default (R4); users can add more in
/// `settings.toml` under `protected_comms_apps`.
pub const DEFAULT_PROTECTED_COMMS: &[&str] = &["discord.exe", "ts3client.exe", "telegram.exe"];

/// Critical Windows system executables: never closed, ever.
const SYSTEM_EXES: &[&str] = &[
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "spoolsv.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "registry",
    "memcompression",
    "idle",
];

/// Known security/antivirus executables: never closed (R4).
const SECURITY_EXES: &[&str] = &[
    "msmpeng.exe",
    "mssense.exe",
    "senseir.exe",
    "nisrv.exe",
    "securityhealthservice.exe",
    "securityhealthsystray.exe",
    "sgrmbroker.exe",
    // Kaspersky, Avira, McAfee, Malwarebytes, ESET and similar suites.
    "avp.exe",
    "avpui.exe",
    "avguard.exe",
    "avgnt.exe",
    "mcshield.exe",
    "mcagent.exe",
    "mbam.exe",
    "ekrn.exe",
    "egui.exe",
];

/// Every default nuisance app enabled (before user toggles are applied).
pub fn default_enabled() -> HashSet<String> {
    DEFAULT_NUISANCE
        .iter()
        .map(|app| app.exe_name.to_owned())
        .collect()
}

/// Enabled set after removing the user's disabled list.
pub fn effective_enabled(disabled: &HashSet<String>) -> HashSet<String> {
    default_enabled().difference(disabled).cloned().collect()
}

/// Protected comms set: built-in defaults plus user additions, normalized.
pub fn effective_protected(extra: &HashSet<String>) -> HashSet<String> {
    let mut protected: HashSet<String> = DEFAULT_PROTECTED_COMMS
        .iter()
        .map(|name| normalize_exe_name(name))
        .collect();
    protected.extend(extra.iter().map(|name| normalize_exe_name(name)));
    protected
}

pub fn display_name_for(exe_name: &str) -> String {
    let normalized = normalize_exe_name(exe_name);
    DEFAULT_NUISANCE
        .iter()
        .find(|app| app.exe_name == normalized)
        .map(|app| app.display_name.to_owned())
        .unwrap_or_else(|| normalized.clone())
}

/// True when a process must never be closed (R4): system processes
/// (including pid 0/4), security/antivirus software, TITAN Control itself,
/// and protected communication apps.
pub fn is_protected(
    exe_name: &str,
    pid: u32,
    self_pid: u32,
    self_exe: &str,
    protected_comms: &HashSet<String>,
) -> bool {
    if pid <= 4 {
        return true;
    }
    if self_pid != 0 && pid == self_pid {
        return true;
    }
    let normalized = normalize_exe_name(exe_name);
    if !self_exe.is_empty() && normalized == normalize_exe_name(self_exe) {
        return true;
    }
    if SYSTEM_EXES.contains(&normalized.as_str()) || SECURITY_EXES.contains(&normalized.as_str()) {
        return true;
    }
    protected_comms.contains(&normalized)
}

/// The threshold rule (R2): over the CPU bar OR over the thread bar.
pub fn thresholds_exceeded(cpu_percent: f64, thread_count: u32) -> bool {
    cpu_percent >= CPU_THRESHOLD_PERCENT || thread_count >= THREAD_THRESHOLD
}

/// Close permission (R3): automatic only when the user opted in; manual
/// only after an explicit user confirmation (the close button).
pub const fn close_decision(auto_close: bool, manually_confirmed: bool) -> bool {
    auto_close || manually_confirmed
}

#[derive(Debug, Clone, PartialEq)]
pub struct CloseCandidate {
    pub exe_name: String,
    pub display_name: String,
    pub pid: u32,
    pub cpu_percent: f64,
    pub thread_count: u32,
    pub reasons: Vec<String>,
}

/// Evaluates running processes into close candidates. An app is a
/// candidate only when: it is on the enabled nuisance list, it is not
/// protected, it is not the running game, and it crosses a threshold.
pub fn evaluate_candidates(
    processes: &[ProcessInfo],
    cpu_percents: &HashMap<u32, f64>,
    enabled: &HashSet<String>,
    protected_comms: &HashSet<String>,
    self_pid: u32,
    self_exe: &str,
    game_app_keys: &HashSet<String>,
) -> Vec<CloseCandidate> {
    let mut candidates = Vec::new();
    for process in processes {
        let normalized = process.normalized_name();
        if !enabled.contains(&normalized) {
            continue;
        }
        if game_app_keys.contains(&normalized) {
            continue;
        }
        if is_protected(
            &process.exe_name,
            process.pid,
            self_pid,
            self_exe,
            protected_comms,
        ) {
            continue;
        }
        let cpu_percent = cpu_percents.get(&process.pid).copied().unwrap_or(0.0);
        if !thresholds_exceeded(cpu_percent, process.thread_count) {
            continue;
        }
        let mut reasons = Vec::new();
        if cpu_percent >= CPU_THRESHOLD_PERCENT {
            reasons.push(format!(
                "CPU {cpu_percent:.1}% (threshold {CPU_THRESHOLD_PERCENT:.0}%)"
            ));
        }
        if process.thread_count >= THREAD_THRESHOLD {
            reasons.push(format!(
                "{} threads (threshold {THREAD_THRESHOLD})",
                process.thread_count
            ));
        }
        candidates.push(CloseCandidate {
            exe_name: normalized.clone(),
            display_name: display_name_for(&normalized),
            pid: process.pid,
            cpu_percent,
            thread_count: process.thread_count,
            reasons,
        });
    }
    candidates.sort_by(|a, b| {
        b.cpu_percent
            .partial_cmp(&a.cpu_percent)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.thread_count.cmp(&a.thread_count))
            .then_with(|| a.display_name.cmp(&b.display_name))
    });
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(exe: &str, pid: u32, threads: u32) -> ProcessInfo {
        ProcessInfo {
            pid,
            exe_name: exe.to_owned(),
            exe_path: None,
            thread_count: threads,
            cpu_time_secs: 0.0,
        }
    }

    fn cpu_map(samples: &[(u32, f64)]) -> HashMap<u32, f64> {
        samples.iter().copied().collect()
    }

    fn evaluate(
        processes: &[ProcessInfo],
        cpu: &HashMap<u32, f64>,
        enabled: &HashSet<String>,
    ) -> Vec<CloseCandidate> {
        evaluate_candidates(
            processes,
            cpu,
            enabled,
            &effective_protected(&HashSet::new()),
            4242,
            "titan-desktop.exe",
            &HashSet::new(),
        )
    }

    #[test]
    fn system_security_self_and_comms_are_never_candidates() {
        // Even when enabled and far over every threshold, protected
        // processes must never be selected (R4).
        let enabled: HashSet<String> = [
            "chrome.exe",
            "svchost.exe",
            "msmpeng.exe",
            "titan-desktop.exe",
            "discord.exe",
            "onedrive.exe",
        ]
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
        let processes = vec![
            process("svchost.exe", 800, 500),
            process("MsMpEng.exe", 801, 500),
            process("titan-desktop.exe", 4242, 500),
            process("titan-desktop.exe", 999, 500), // same exe, other pid
            process("Discord.exe", 802, 500),
            process("System", 4, 500),
            process("chrome.exe", 803, 500), // the only eligible one
        ];
        let cpu = cpu_map(&[
            (800, 90.0),
            (801, 90.0),
            (4242, 90.0),
            (999, 90.0),
            (802, 90.0),
            (4, 90.0),
            (803, 90.0),
        ]);
        let candidates = evaluate(&processes, &cpu, &enabled);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].exe_name, "chrome.exe");
        assert_eq!(candidates[0].display_name, "Google Chrome");
    }

    #[test]
    fn threshold_boundaries_are_inclusive() {
        assert!(thresholds_exceeded(CPU_THRESHOLD_PERCENT, 0));
        assert!(!thresholds_exceeded(CPU_THRESHOLD_PERCENT - 0.1, 0));
        assert!(thresholds_exceeded(0.0, THREAD_THRESHOLD));
        assert!(!thresholds_exceeded(0.0, THREAD_THRESHOLD - 1));
        assert!(!thresholds_exceeded(1.0, 10));
    }

    #[test]
    fn busy_enabled_nuisance_app_becomes_candidate_with_reasons() {
        let processes = vec![process("OneDrive.exe", 50, 80)];
        let mut cpu = HashMap::new();
        cpu.insert(50, 12.3);
        let candidates = evaluate(&processes, &cpu, &default_enabled());
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].display_name, "OneDrive");
        assert_eq!(candidates[0].reasons.len(), 2);
        assert!(candidates[0].reasons[0].contains("12.3%"));
        assert!(candidates[0].reasons[1].contains("80 threads"));
    }

    #[test]
    fn idle_or_disabled_nuisance_apps_are_left_alone() {
        let processes = vec![
            process("chrome.exe", 60, 10),
            process("onedrive.exe", 61, 90),
        ];
        let cpu = cpu_map(&[(60, 0.5), (61, 40.0)]);
        // Chrome is idle; OneDrive is busy but disabled by the user.
        let mut enabled = default_enabled();
        enabled.remove("onedrive.exe");
        assert!(evaluate(&processes, &cpu, &enabled).is_empty());
        // Re-enabling OneDrive makes it a candidate again (per-app toggle).
        enabled.insert("onedrive.exe".to_owned());
        let candidates = evaluate(&processes, &cpu, &enabled);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].exe_name, "onedrive.exe");
    }

    #[test]
    fn running_game_is_never_a_candidate() {
        let processes = vec![process("cs2.exe", 70, 200)];
        let cpu = cpu_map(&[(70, 95.0)]);
        let mut enabled = default_enabled();
        enabled.insert("cs2.exe".to_owned());
        let no_game: HashSet<String> = HashSet::new();
        let with_game: HashSet<String> = ["cs2.exe".to_owned()].into_iter().collect();
        assert_eq!(
            evaluate_candidates(
                &processes,
                &cpu,
                &enabled,
                &effective_protected(&HashSet::new()),
                4242,
                "titan-desktop.exe",
                &no_game,
            )
            .len(),
            1
        );
        assert!(
            evaluate_candidates(
                &processes,
                &cpu,
                &enabled,
                &effective_protected(&HashSet::new()),
                4242,
                "titan-desktop.exe",
                &with_game,
            )
            .is_empty()
        );
    }

    #[test]
    fn manual_mode_waits_for_confirmation_auto_mode_does_not() {
        assert!(!close_decision(false, false));
        assert!(close_decision(false, true));
        assert!(close_decision(true, false));
        assert!(close_decision(true, true));
    }

    #[test]
    fn defaults_cover_browsers_onedrive_teams_and_sync_tools() {
        let enabled = default_enabled();
        for exe in [
            "chrome.exe",
            "msedge.exe",
            "firefox.exe",
            "onedrive.exe",
            "ms-teams.exe",
            "dropbox.exe",
            "googledrivefs.exe",
        ] {
            assert!(enabled.contains(exe), "default list misses {exe}");
        }
        let protected = effective_protected(&HashSet::new());
        assert!(protected.contains("discord.exe"));
        assert!(protected.contains("ts3client.exe"));
    }
}
