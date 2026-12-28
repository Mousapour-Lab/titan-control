//! Gaming-mode nuisance-app decisions (ticket 18).
//!
//! Pure decision logic only: the caller enumerates processes, computes
//! CPU usage between polls, and asks [`decide_close`] for each
//! candidate. Safety order is strict: Windows system processes,
//! security/antivirus tools, TITAN itself, and user-selected
//! communication apps are *never* selected for closing, no matter how
//! busy they are. Only listed nuisance apps (browsers, OneDrive,
//! Teams, sync tools) with their per-app rule enabled can be closed,
//! and only when CPU or thread count exceeds the thresholds.

use std::collections::{BTreeMap, HashSet};

/// A default nuisance-app rule: executable name plus display label.
#[derive(Debug, Clone, Copy)]
pub struct NuisanceRule {
    pub exe_name: &'static str,
    pub label: &'static str,
}

pub const DEFAULT_NUISANCE_RULES: &[NuisanceRule] = &[
    NuisanceRule {
        exe_name: "chrome.exe",
        label: "Google Chrome",
    },
    NuisanceRule {
        exe_name: "firefox.exe",
        label: "Firefox",
    },
    NuisanceRule {
        exe_name: "msedge.exe",
        label: "Microsoft Edge",
    },
    NuisanceRule {
        exe_name: "brave.exe",
        label: "Brave",
    },
    NuisanceRule {
        exe_name: "opera.exe",
        label: "Opera",
    },
    NuisanceRule {
        exe_name: "vivaldi.exe",
        label: "Vivaldi",
    },
    NuisanceRule {
        exe_name: "onedrive.exe",
        label: "OneDrive",
    },
    NuisanceRule {
        exe_name: "ms-teams.exe",
        label: "Microsoft Teams",
    },
    NuisanceRule {
        exe_name: "teams.exe",
        label: "Microsoft Teams (classic)",
    },
    NuisanceRule {
        exe_name: "dropbox.exe",
        label: "Dropbox",
    },
    NuisanceRule {
        exe_name: "googledrivefs.exe",
        label: "Google Drive",
    },
    NuisanceRule {
        exe_name: "megasync.exe",
        label: "MEGA",
    },
    NuisanceRule {
        exe_name: "pclouddrive.exe",
        label: "pCloud Drive",
    },
    NuisanceRule {
        exe_name: "boxdrive.exe",
        label: "Box Drive",
    },
    NuisanceRule {
        exe_name: "owncloud.exe",
        label: "ownCloud",
    },
    NuisanceRule {
        exe_name: "nextcloud.exe",
        label: "Nextcloud Desktop",
    },
];

/// Communication apps protected by default (exe name, label). The
/// user can toggle each one's protection in the UI; protection is
/// persisted in `settings.toml` (`gaming_mode_protected_apps`).
pub const DEFAULT_PROTECTED_COMMS: &[(&str, &str)] = &[
    ("discord.exe", "Discord"),
    ("ts3client.exe", "TeamSpeak 3"),
    ("slack.exe", "Slack"),
    ("zoom.exe", "Zoom"),
    ("skype.exe", "Skype"),
    ("telegram.exe", "Telegram Desktop"),
    ("whatsapp.exe", "WhatsApp"),
    ("signal.exe", "Signal"),
    ("element.exe", "Element"),
];

/// Windows system and security processes that must never be closed.
const HARD_PROTECTED_EXE: &[&str] = &[
    // Kernel / session infrastructure.
    "system",
    "registry",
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
    "audiodg.exe",
    "wmiprvse.exe",
    "trustedinstaller.exe",
    "tiworker.exe",
    "ctfmon.exe",
    // Windows security / Defender.
    "msmpeng.exe",
    "nissrv.exe",
    "securityhealthservice.exe",
    "securityhealthsystray.exe",
    "mpcmdrun.exe",
    // Common third-party antivirus / endpoint agents.
    "avp.exe",
    "avpui.exe",
    "avastsvc.exe",
    "aswengsrv.exe",
    "mcshield.exe",
    "mfetp.exe",
    "avgwdsvc.exe",
    "avgsvc.exe",
    "bdagent.exe",
    "vsserv.exe",
    "ekrnsvc.exe",
    "csfalconservice.exe",
    "mbamservice.exe",
    "sentinelagent.exe",
    "sense.exe",
    "mssecsvc.exe",
];

pub const SELF_EXE_NAME: &str = "titan-desktop.exe";

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessUsage {
    pub pid: u32,
    /// Lower-cased executable file name.
    pub exe_name: String,
    pub thread_count: u32,
    /// CPU usage as a percentage of total system capacity, when known.
    pub cpu_percent: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Thresholds {
    /// Percent of total CPU capacity (all logical cores).
    pub cpu_percent: f64,
    pub thread_count: u32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            cpu_percent: 8.0,
            thread_count: 80,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum CloseDecision {
    Close { reason: String },
    Keep { reason: String },
}

/// A process the pure layer selected for closing, with the reason.
#[derive(Debug, Clone, PartialEq)]
pub struct CloseCandidate {
    pub usage: ProcessUsage,
    pub reason: String,
}

/// True for Windows system/security/TITAN processes that can never be
/// closed by gaming mode (R4).
pub fn is_hard_protected(exe_name: &str, pid: u32, self_pid: u32) -> bool {
    if pid == 0 || pid == 4 || pid == self_pid {
        return true;
    }
    let lower = exe_name.to_lowercase();
    lower == SELF_EXE_NAME || HARD_PROTECTED_EXE.contains(&lower.as_str())
}

/// Whether an executable is on the default nuisance list.
pub fn is_nuisance_exe(exe_name: &str) -> bool {
    let lower = exe_name.to_lowercase();
    DEFAULT_NUISANCE_RULES
        .iter()
        .any(|rule| rule.exe_name == lower)
}

/// Per-app enable state; listed rules default to enabled.
pub fn rule_enabled(enabled: &BTreeMap<String, bool>, exe_name: &str) -> bool {
    enabled
        .get(&exe_name.to_lowercase())
        .copied()
        .unwrap_or(true)
}

/// The safety-first close decision for one process (R2, R4).
pub fn decide_close(
    usage: &ProcessUsage,
    enabled: &BTreeMap<String, bool>,
    protected_comms: &HashSet<String>,
    self_pid: u32,
    thresholds: &Thresholds,
) -> CloseDecision {
    let exe = usage.exe_name.to_lowercase();
    if is_hard_protected(&exe, usage.pid, self_pid) {
        return CloseDecision::Keep {
            reason: "protected system, security, or TITAN Control process".to_owned(),
        };
    }
    if protected_comms.contains(&exe) {
        return CloseDecision::Keep {
            reason: "selected communication app is protected".to_owned(),
        };
    }
    if !is_nuisance_exe(&exe) {
        return CloseDecision::Keep {
            reason: "not on the nuisance list".to_owned(),
        };
    }
    if !rule_enabled(enabled, &exe) {
        return CloseDecision::Keep {
            reason: "disabled for this app in gaming-mode settings".to_owned(),
        };
    }
    if let Some(cpu) = usage.cpu_percent {
        if cpu.is_finite() && cpu > thresholds.cpu_percent {
            return CloseDecision::Close {
                reason: format!(
                    "CPU {cpu:.1}% is above the {:.0}% threshold",
                    thresholds.cpu_percent
                ),
            };
        }
    }
    if usage.thread_count > thresholds.thread_count {
        return CloseDecision::Close {
            reason: format!(
                "{} threads is above the {} thread threshold",
                usage.thread_count, thresholds.thread_count
            ),
        };
    }
    CloseDecision::Keep {
        reason: "below CPU and thread thresholds".to_owned(),
    }
}

/// Derives CPU usage (percent of total capacity) from two cumulative
/// kernel+user tick samples (100 ns units) taken `elapsed_secs` apart.
pub fn cpu_percent_between(
    previous_ticks: u64,
    now_ticks: u64,
    elapsed_secs: f64,
    logical_cores: u32,
) -> Option<f64> {
    if now_ticks < previous_ticks || elapsed_secs <= 0.0 || logical_cores == 0 {
        return None;
    }
    let delta = (now_ticks - previous_ticks) as f64;
    let capacity = elapsed_secs * 10_000_000.0 * f64::from(logical_cores);
    if capacity <= 0.0 {
        return None;
    }
    Some(delta / capacity * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(pid: u32, exe: &str, threads: u32, cpu: Option<f64>) -> ProcessUsage {
        ProcessUsage {
            pid,
            exe_name: exe.to_lowercase(),
            thread_count: threads,
            cpu_percent: cpu,
        }
    }

    fn no_protection() -> HashSet<String> {
        HashSet::new()
    }

    const SELF_PID: u32 = 4242;

    #[test]
    fn system_processes_are_never_selected() {
        for proc in [
            usage(0, "System", 500, Some(99.0)),
            usage(4, "System", 500, Some(99.0)),
            usage(100, "svchost.exe", 900, Some(95.0)),
            usage(101, "lsass.exe", 300, Some(90.0)),
            usage(102, "csrss.exe", 300, Some(90.0)),
        ] {
            assert!(
                matches!(
                    decide_close(
                        &proc,
                        &BTreeMap::new(),
                        &no_protection(),
                        SELF_PID,
                        &Thresholds::default()
                    ),
                    CloseDecision::Keep { .. }
                ),
                "{} must never close",
                proc.exe_name
            );
        }
    }

    #[test]
    fn antivirus_and_security_agents_are_never_selected() {
        for exe in [
            "MsMpEng.exe",
            "avp.exe",
            "avastsvc.exe",
            "ekrnsvc.exe",
            "mbamservice.exe",
        ] {
            let proc = usage(200, exe, 999, Some(99.0));
            assert!(
                matches!(
                    decide_close(
                        &proc,
                        &BTreeMap::new(),
                        &no_protection(),
                        SELF_PID,
                        &Thresholds::default()
                    ),
                    CloseDecision::Keep { .. }
                ),
                "{exe} must never close"
            );
        }
    }

    #[test]
    fn titan_itself_is_never_selected_by_pid_or_name() {
        let by_pid = usage(SELF_PID, "chrome.exe", 999, Some(99.0));
        assert!(matches!(
            decide_close(
                &by_pid,
                &BTreeMap::new(),
                &no_protection(),
                SELF_PID,
                &Thresholds::default()
            ),
            CloseDecision::Keep { .. }
        ));
        let by_name = usage(777, "titan-desktop.exe", 999, Some(99.0));
        assert!(matches!(
            decide_close(
                &by_name,
                &BTreeMap::new(),
                &no_protection(),
                SELF_PID,
                &Thresholds::default()
            ),
            CloseDecision::Keep { .. }
        ));
    }

    #[test]
    fn protected_communication_apps_are_never_selected() {
        let mut protected = HashSet::new();
        protected.insert("discord.exe".to_owned());
        // Even a normally-listed browser name is kept when the user
        // marked it protected.
        protected.insert("chrome.exe".to_owned());
        let discord = usage(300, "Discord.exe", 999, Some(99.0));
        assert!(matches!(
            decide_close(
                &discord,
                &BTreeMap::new(),
                &protected,
                SELF_PID,
                &Thresholds::default()
            ),
            CloseDecision::Keep { .. }
        ));
        let chrome = usage(301, "chrome.exe", 999, Some(99.0));
        assert!(matches!(
            decide_close(
                &chrome,
                &BTreeMap::new(),
                &protected,
                SELF_PID,
                &Thresholds::default()
            ),
            CloseDecision::Keep { .. }
        ));
    }

    #[test]
    fn thresholds_gate_cpu_and_threads() {
        let busy_cpu = usage(400, "chrome.exe", 40, Some(25.0));
        match decide_close(
            &busy_cpu,
            &BTreeMap::new(),
            &no_protection(),
            SELF_PID,
            &Thresholds::default(),
        ) {
            CloseDecision::Close { reason } => assert!(reason.contains("CPU")),
            other => panic!("expected close for busy CPU, got {other:?}"),
        }
        let many_threads = usage(401, "firefox.exe", 240, Some(2.0));
        match decide_close(
            &many_threads,
            &BTreeMap::new(),
            &no_protection(),
            SELF_PID,
            &Thresholds::default(),
        ) {
            CloseDecision::Close { reason } => assert!(reason.contains("threads")),
            other => panic!("expected close for thread flood, got {other:?}"),
        }
        let calm = usage(402, "chrome.exe", 40, Some(3.0));
        assert!(matches!(
            decide_close(
                &calm,
                &BTreeMap::new(),
                &no_protection(),
                SELF_PID,
                &Thresholds::default()
            ),
            CloseDecision::Keep { .. }
        ));
        // Unknown CPU falls back to the thread threshold only.
        let unknown_cpu_calm = usage(403, "chrome.exe", 40, None);
        assert!(matches!(
            decide_close(
                &unknown_cpu_calm,
                &BTreeMap::new(),
                &no_protection(),
                SELF_PID,
                &Thresholds::default()
            ),
            CloseDecision::Keep { .. }
        ));
    }

    #[test]
    fn disabled_rules_and_unlisted_apps_are_kept() {
        let mut enabled = BTreeMap::new();
        enabled.insert("chrome.exe".to_owned(), false);
        let chrome = usage(500, "chrome.exe", 999, Some(99.0));
        assert!(matches!(
            decide_close(
                &chrome,
                &enabled,
                &no_protection(),
                SELF_PID,
                &Thresholds::default()
            ),
            CloseDecision::Keep { .. }
        ));
        let notepad = usage(501, "notepad.exe", 999, Some(99.0));
        assert!(matches!(
            decide_close(
                &notepad,
                &BTreeMap::new(),
                &no_protection(),
                SELF_PID,
                &Thresholds::default()
            ),
            CloseDecision::Keep { .. }
        ));
        // Other rules stay enabled by default.
        assert!(rule_enabled(&enabled, "firefox.exe"));
        assert!(!rule_enabled(&enabled, "CHROME.EXE"));
    }

    #[test]
    fn every_default_nuisance_rule_is_recognized() {
        for rule in DEFAULT_NUISANCE_RULES {
            assert!(is_nuisance_exe(rule.exe_name), "{}", rule.exe_name);
            assert!(!rule.exe_name.is_empty());
        }
        assert!(is_nuisance_exe("OneDrive.EXE"));
        assert!(!is_nuisance_exe("steam.exe"));
    }

    #[test]
    fn cpu_percent_math_uses_total_capacity() {
        // 1 core-second of CPU over 5 s on an 8-core machine = 2.5%.
        let delta = 50_000_000u64; // 5 s * 10_000_000 ticks/s
        let pct = cpu_percent_between(0, delta, 5.0, 8).expect("valid samples");
        assert!((pct - 12.5).abs() < 0.001, "got {pct}");
        let quarter = cpu_percent_between(0, delta / 4, 5.0, 8).expect("valid");
        assert!((quarter - 3.125).abs() < 0.001);
        assert_eq!(cpu_percent_between(100, 50, 5.0, 8), None);
        assert_eq!(cpu_percent_between(0, 100, 0.0, 8), None);
        assert_eq!(cpu_percent_between(0, 100, 5.0, 0), None);
    }
}
