use std::collections::HashSet;

/// Protected Windows system processes that must NEVER be closed.
const PROTECTED_SYSTEM_PROCESSES: &[&str] = &[
    "system",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "dwm.exe",
    "explorer.exe",
    "conhost.exe",
    "taskhostw.exe",
    "sihost.exe",
    "fontdrvhost.exe",
    "ctfmon.exe",
    "audiodg.exe",
];

/// Protected security / antivirus processes that must NEVER be closed.
const PROTECTED_SECURITY_PROCESSES: &[&str] = &[
    "msmpeng.exe",
    "nissrv.exe",
    "securityhealthservice.exe",
    "securityhealthsystray.exe",
    "smartscreen.exe",
    "avp.exe",
    "avgui.exe",
    "avastui.exe",
    "mbamservice.exe",
    "bdagent.exe",
    "ekrn.exe",
    "mcshield.exe",
];

/// Self process names that must NEVER be closed.
const PROTECTED_SELF_PROCESSES: &[&str] = &["titan-desktop.exe", "titan-desktop", "titan-control"];

/// A configurable nuisance app entry (R1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NuisanceAppRule {
    pub display_name: String,
    pub exe_name: String,
    pub enabled: bool,
}

/// Default list of nuisance apps (browsers, OneDrive, Teams, sync clients).
pub fn default_nuisance_rules() -> Vec<NuisanceAppRule> {
    vec![
        NuisanceAppRule {
            display_name: "Google Chrome".to_owned(),
            exe_name: "chrome.exe".to_owned(),
            enabled: true,
        },
        NuisanceAppRule {
            display_name: "Microsoft Edge".to_owned(),
            exe_name: "msedge.exe".to_owned(),
            enabled: false,
        },
        NuisanceAppRule {
            display_name: "OneDrive".to_owned(),
            exe_name: "onedrive.exe".to_owned(),
            enabled: true,
        },
        NuisanceAppRule {
            display_name: "Microsoft Teams".to_owned(),
            exe_name: "ms-teams.exe".to_owned(),
            enabled: true,
        },
        NuisanceAppRule {
            display_name: "Dropbox".to_owned(),
            exe_name: "dropbox.exe".to_owned(),
            enabled: false,
        },
    ]
}

/// Runtime process metrics used to decide whether a nuisance app should be closed.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessMetrics {
    pub pid: u32,
    pub exe_name: String,
    pub cpu_percent: f64,
    pub thread_count: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Thresholds {
    pub cpu_percent: f64,
    pub thread_count: u32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            cpu_percent: 5.0,
            thread_count: 20,
        }
    }
}

/// Candidate process selected for closing, with the human-readable reason (R3).
#[derive(Debug, Clone, PartialEq)]
pub struct CloseCandidate {
    pub pid: u32,
    pub exe_name: String,
    pub display_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CloseDecision {
    /// Auto-close is enabled: close these candidates immediately.
    AutoClose(Vec<CloseCandidate>),
    /// Manual mode: show these candidates and reasons for user confirmation.
    PromptUser(Vec<CloseCandidate>),
    /// Nothing exceeded thresholds or was eligible to close.
    None,
}

/// Returns `true` if the given executable is protected and must NEVER be closed (R4).
pub fn is_protected_process(exe_name: &str, communication_apps: &HashSet<String>) -> bool {
    let lower = exe_name.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return true;
    }
    if PROTECTED_SYSTEM_PROCESSES.contains(&lower.as_str()) {
        return true;
    }
    if PROTECTED_SECURITY_PROCESSES.contains(&lower.as_str()) {
        return true;
    }
    if PROTECTED_SELF_PROCESSES.contains(&lower.as_str()) {
        return true;
    }
    if communication_apps.contains(&lower) {
        return true;
    }
    false
}

/// Pure safety filter & threshold evaluator for Gaming Mode (R1–R4).
pub fn evaluate_nuisance_processes(
    processes: &[ProcessMetrics],
    rules: &[NuisanceAppRule],
    thresholds: &Thresholds,
    communication_apps: &HashSet<String>,
    auto_close: bool,
) -> CloseDecision {
    let mut candidates = Vec::new();

    for proc_info in processes {
        if is_protected_process(&proc_info.exe_name, communication_apps) {
            continue;
        }

        let Some(rule) = rules
            .iter()
            .find(|r| r.enabled && r.exe_name.eq_ignore_ascii_case(&proc_info.exe_name))
        else {
            continue;
        };

        let cpu_over = proc_info.cpu_percent > thresholds.cpu_percent;
        let threads_over = proc_info.thread_count > thresholds.thread_count;
        if !cpu_over && !threads_over {
            continue;
        }

        let reason = match (cpu_over, threads_over) {
            (true, true) => format!(
                "CPU {:.1}% > {:.1}% and threads {} > {}",
                proc_info.cpu_percent,
                thresholds.cpu_percent,
                proc_info.thread_count,
                thresholds.thread_count
            ),
            (true, false) => format!(
                "CPU {:.1}% > {:.1}%",
                proc_info.cpu_percent, thresholds.cpu_percent
            ),
            (false, true) => format!(
                "threads {} > {}",
                proc_info.thread_count, thresholds.thread_count
            ),
            (false, false) => unreachable!(),
        };

        candidates.push(CloseCandidate {
            pid: proc_info.pid,
            exe_name: proc_info.exe_name.clone(),
            display_name: rule.display_name.clone(),
            reason,
        });
    }

    if candidates.is_empty() {
        CloseDecision::None
    } else if auto_close {
        CloseDecision::AutoClose(candidates)
    } else {
        CloseDecision::PromptUser(candidates)
    }
}

/// Tracks apps closed during the current Gaming Mode session (R5).
/// Closed apps are reported when Gaming Mode ends and are NOT reopened automatically.
#[derive(Debug, Default)]
pub struct GamingModeSession {
    active: bool,
    closed_apps: Vec<CloseCandidate>,
}

impl GamingModeSession {
    pub fn enter(&mut self) {
        self.active = true;
        self.closed_apps.clear();
    }

    pub fn record_closed(&mut self, candidate: CloseCandidate) {
        if self.active {
            self.closed_apps.push(candidate);
        }
    }

    /// Ends Gaming Mode and returns the list of closed apps for reporting.
    /// Does not reopen any application.
    pub fn exit(&mut self) -> Vec<CloseCandidate> {
        self.active = false;
        std::mem::take(&mut self.closed_apps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comm_apps() -> HashSet<String> {
        ["discord.exe", "ts3client.exe"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn safety_filter_never_selects_system_antivirus_self_or_comm_apps() {
        let comm = comm_apps();
        assert!(is_protected_process("svchost.exe", &comm));
        assert!(is_protected_process("explorer.exe", &comm));
        assert!(is_protected_process("MsMpEng.exe", &comm));
        assert!(is_protected_process("titan-desktop.exe", &comm));
        assert!(is_protected_process("discord.exe", &comm));
        assert!(!is_protected_process("chrome.exe", &comm));

        let rules = vec![
            NuisanceAppRule {
                display_name: "Defender".to_owned(),
                exe_name: "msmpeng.exe".to_owned(),
                enabled: true,
            },
            NuisanceAppRule {
                display_name: "TITAN".to_owned(),
                exe_name: "titan-desktop.exe".to_owned(),
                enabled: true,
            },
            NuisanceAppRule {
                display_name: "Discord".to_owned(),
                exe_name: "discord.exe".to_owned(),
                enabled: true,
            },
            NuisanceAppRule {
                display_name: "System".to_owned(),
                exe_name: "svchost.exe".to_owned(),
                enabled: true,
            },
        ];

        let procs = vec![
            ProcessMetrics {
                pid: 1,
                exe_name: "msmpeng.exe".to_owned(),
                cpu_percent: 50.0,
                thread_count: 100,
            },
            ProcessMetrics {
                pid: 2,
                exe_name: "titan-desktop.exe".to_owned(),
                cpu_percent: 50.0,
                thread_count: 100,
            },
            ProcessMetrics {
                pid: 3,
                exe_name: "discord.exe".to_owned(),
                cpu_percent: 50.0,
                thread_count: 100,
            },
            ProcessMetrics {
                pid: 4,
                exe_name: "svchost.exe".to_owned(),
                cpu_percent: 50.0,
                thread_count: 100,
            },
        ];

        assert_eq!(
            evaluate_nuisance_processes(&procs, &rules, &Thresholds::default(), &comm, true),
            CloseDecision::None
        );
    }

    #[test]
    fn threshold_decision_respects_cpu_and_thread_limits() {
        let rules = default_nuisance_rules();
        let comm = comm_apps();
        let thresholds = Thresholds {
            cpu_percent: 5.0,
            thread_count: 20,
        };

        let procs = vec![
            // Below both thresholds -> ignored
            ProcessMetrics {
                pid: 10,
                exe_name: "chrome.exe".to_owned(),
                cpu_percent: 2.0,
                thread_count: 10,
            },
            // Above CPU threshold -> selected
            ProcessMetrics {
                pid: 11,
                exe_name: "onedrive.exe".to_owned(),
                cpu_percent: 8.5,
                thread_count: 12,
            },
            // Above thread threshold -> selected
            ProcessMetrics {
                pid: 12,
                exe_name: "ms-teams.exe".to_owned(),
                cpu_percent: 1.0,
                thread_count: 35,
            },
        ];

        match evaluate_nuisance_processes(&procs, &rules, &thresholds, &comm, false) {
            CloseDecision::PromptUser(list) => {
                assert_eq!(list.len(), 2);
                assert_eq!(list[0].exe_name, "onedrive.exe");
                assert!(list[0].reason.contains("CPU"));
                assert_eq!(list[1].exe_name, "ms-teams.exe");
                assert!(list[1].reason.contains("threads"));
            }
            other => panic!("expected PromptUser, got {other:?}"),
        }
    }

    #[test]
    fn auto_vs_manual_mode_and_per_app_enabled_flag() {
        let rules = vec![
            NuisanceAppRule {
                display_name: "Chrome".to_owned(),
                exe_name: "chrome.exe".to_owned(),
                enabled: true,
            },
            NuisanceAppRule {
                display_name: "Edge".to_owned(),
                exe_name: "msedge.exe".to_owned(),
                enabled: false,
            },
        ];
        let procs = vec![
            ProcessMetrics {
                pid: 20,
                exe_name: "chrome.exe".to_owned(),
                cpu_percent: 12.0,
                thread_count: 5,
            },
            ProcessMetrics {
                pid: 21,
                exe_name: "msedge.exe".to_owned(),
                cpu_percent: 20.0,
                thread_count: 50,
            },
        ];

        match evaluate_nuisance_processes(&procs, &rules, &Thresholds::default(), &comm_apps(), true)
        {
            CloseDecision::AutoClose(list) => {
                assert_eq!(list.len(), 1);
                assert_eq!(list[0].exe_name, "chrome.exe");
            }
            other => panic!("expected AutoClose, got {other:?}"),
        }
    }

    #[test]
    fn exiting_gaming_mode_reports_closed_apps_without_reopening() {
        let mut session = GamingModeSession::default();
        session.enter();
        session.record_closed(CloseCandidate {
            pid: 42,
            exe_name: "chrome.exe".to_owned(),
            display_name: "Google Chrome".to_owned(),
            reason: "CPU 12.0% > 5.0%".to_owned(),
        });
        let report = session.exit();
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].exe_name, "chrome.exe");
        assert!(session.exit().is_empty());
    }
}
