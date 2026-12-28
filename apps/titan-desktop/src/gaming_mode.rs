//! Gaming Mode nuisance-app evaluation and protection policy (Ticket 18).

use serde::{Deserialize, Serialize};

const PROTECTED_SYSTEM_PROCESSES: &[&str] = &[
    "system",
    "idle",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "smss.exe",
    "svchost.exe",
    "dwm.exe",
    "explorer.exe",
];

const PROTECTED_SECURITY_KEYWORDS: &[&str] = &[
    "msmpeng",
    "windefend",
    "securityhealth",
    "avast",
    "avg",
    "bitdefender",
    "kaspersky",
    "norton",
    "malwarebytes",
    "defender",
];

const SELF_PROCESS_NAMES: &[&str] = &["titan-desktop.exe", "titan-desktop"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NuisanceAppRule {
    pub id: String,
    pub display_name: String,
    pub process_names: Vec<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GamingModeConfig {
    pub auto_close: bool,
    pub cpu_threshold_percent: f32,
    pub thread_threshold: u32,
    pub rules: Vec<NuisanceAppRule>,
    pub protected_comm_apps: Vec<String>,
}

impl Default for GamingModeConfig {
    fn default() -> Self {
        Self {
            auto_close: false,
            cpu_threshold_percent: 5.0,
            thread_threshold: 25,
            rules: vec![
                NuisanceAppRule {
                    id: "browsers".into(),
                    display_name: "Web Browsers".into(),
                    process_names: vec!["chrome.exe".into(), "msedge.exe".into(), "firefox.exe".into()],
                    enabled: true,
                },
                NuisanceAppRule {
                    id: "onedrive".into(),
                    display_name: "OneDrive".into(),
                    process_names: vec!["onedrive.exe".into()],
                    enabled: true,
                },
                NuisanceAppRule {
                    id: "teams".into(),
                    display_name: "Microsoft Teams".into(),
                    process_names: vec!["teams.exe".into(), "ms-teams.exe".into()],
                    enabled: true,
                },
                NuisanceAppRule {
                    id: "sync".into(),
                    display_name: "Cloud Sync Apps".into(),
                    process_names: vec!["dropbox.exe".into(), "googledrivesync.exe".into()],
                    enabled: true,
                },
            ],
            protected_comm_apps: vec!["discord.exe".into(), "teamspeak.exe".into()],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessCandidate {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: f32,
    pub thread_count: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CloseRecommendation {
    pub pid: u32,
    pub name: String,
    pub reason: String,
    pub auto_close: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedAppRecord {
    pub pid: u32,
    pub name: String,
    pub reason: String,
}

/// Returns true if a process is protected and must NEVER be closed.
pub fn is_protected_process(name: &str, protected_comm_apps: &[String]) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    if PROTECTED_SYSTEM_PROCESSES.iter().any(|p| *p == lower) {
        return true;
    }
    if SELF_PROCESS_NAMES.iter().any(|p| *p == lower) {
        return true;
    }
    if PROTECTED_SECURITY_KEYWORDS
        .iter()
        .any(|kw| lower.contains(kw))
    {
        return true;
    }
    protected_comm_apps
        .iter()
        .any(|comm| comm.trim().eq_ignore_ascii_case(&lower))
}

/// Evaluates running processes against enabled rules, protection policy, and CPU/thread thresholds.
pub fn evaluate_nuisance_candidates(
    candidates: &[ProcessCandidate],
    config: &GamingModeConfig,
) -> Vec<CloseRecommendation> {
    let mut results = Vec::new();
    for proc_info in candidates {
        if is_protected_process(&proc_info.name, &config.protected_comm_apps) {
            continue;
        }
        let lower = proc_info.name.to_ascii_lowercase();
        let matched_rule = config
            .rules
            .iter()
            .find(|r| r.enabled && r.process_names.iter().any(|n| n.eq_ignore_ascii_case(&lower)));
        let Some(rule) = matched_rule else {
            continue;
        };

        let over_cpu = proc_info.cpu_percent >= config.cpu_threshold_percent;
        let over_threads = proc_info.thread_count >= config.thread_threshold;
        if !over_cpu && !over_threads {
            continue;
        }

        let reason = format!(
            "{}: CPU {:.1}% (threshold {:.1}%), threads {} (threshold {})",
            rule.display_name,
            proc_info.cpu_percent,
            config.cpu_threshold_percent,
            proc_info.thread_count,
            config.thread_threshold
        );
        results.push(CloseRecommendation {
            pid: proc_info.pid,
            name: proc_info.name.clone(),
            reason,
            auto_close: config.auto_close,
        });
    }
    results
}

/// Tracks apps closed during gaming mode so they can be listed on exit without auto-relaunching.
#[derive(Debug, Default)]
pub struct GamingModeSession {
    pub active: bool,
    pub closed_apps: Vec<ClosedAppRecord>,
}

impl GamingModeSession {
    pub fn enter(&mut self) {
        self.active = true;
        self.closed_apps.clear();
    }

    pub fn record_closed(&mut self, rec: &CloseRecommendation) {
        self.closed_apps.push(ClosedAppRecord {
            pid: rec.pid,
            name: rec.name.clone(),
            reason: rec.reason.clone(),
        });
    }

    /// Ends gaming mode and returns the list of closed apps (no auto-relaunch).
    pub fn exit(&mut self) -> Vec<ClosedAppRecord> {
        self.active = false;
        std::mem::take(&mut self.closed_apps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_closes_system_security_self_or_comm_apps() {
        let cfg = GamingModeConfig::default();
        assert!(is_protected_process("csrss.exe", &cfg.protected_comm_apps));
        assert!(is_protected_process("MsMpEng.exe", &cfg.protected_comm_apps));
        assert!(is_protected_process(
            "titan-desktop.exe",
            &cfg.protected_comm_apps
        ));
        assert!(is_protected_process("Discord.exe", &cfg.protected_comm_apps));
        assert!(!is_protected_process("chrome.exe", &cfg.protected_comm_apps));
    }

    #[test]
    fn decides_based_on_thresholds_and_rule_toggle() {
        let mut cfg = GamingModeConfig::default();
        let candidates = vec![
            ProcessCandidate {
                pid: 1,
                name: "chrome.exe".into(),
                cpu_percent: 12.0,
                thread_count: 10,
            },
            ProcessCandidate {
                pid: 2,
                name: "OneDrive.exe".into(),
                cpu_percent: 0.5,
                thread_count: 4,
            },
            ProcessCandidate {
                pid: 3,
                name: "MsMpEng.exe".into(),
                cpu_percent: 50.0,
                thread_count: 100,
            },
        ];

        let recs = evaluate_nuisance_candidates(&candidates, &cfg);
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].name, "chrome.exe");
        assert!(!recs[0].auto_close);

        cfg.rules[0].enabled = false;
        assert!(evaluate_nuisance_candidates(&candidates, &cfg).is_empty());
    }

    #[test]
    fn records_closed_apps_and_returns_them_on_exit() {
        let mut session = GamingModeSession::default();
        session.enter();
        session.record_closed(&CloseRecommendation {
            pid: 99,
            name: "OneDrive.exe".into(),
            reason: "high CPU".into(),
            auto_close: false,
        });
        let closed = session.exit();
        assert!(!session.active);
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].name, "OneDrive.exe");
    }
}
