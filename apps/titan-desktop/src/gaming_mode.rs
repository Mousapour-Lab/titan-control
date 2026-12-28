//! Gaming mode: nuisance-app handling (ticket 18).
//!
//! While a game runs (ticket 04 detection), gaming mode watches the
//! default nuisance list — browsers, OneDrive/Teams and other sync
//! tools (R1) — each individually switchable. A nuisance app only
//! becomes a *candidate* for closing when its CPU use or thread count
//! is at/above the threshold (R2). Candidates are always shown with
//! their reason first (R3); automatic closing happens only when the
//! user explicitly enabled it in settings.
//!
//! Protection is absolute (R4) and checked before thresholds:
//! Windows system processes, security/anti-virus processes, TITAN
//! Control itself, and apps the user selected as protected
//! (communication apps they told the traffic monitor to ignore) are
//! **never** candidates, in manual or automatic mode. Closed apps are
//! listed after the session with their reason and are never relaunched
//! automatically (R5).

use crate::processes::ProcessInfo;
use std::collections::HashSet;

/// CPU percent (of total machine CPU) at/above which an enabled
/// nuisance app becomes a close candidate.
pub const CPU_THRESHOLD_PERCENT: f64 = 20.0;
/// Thread count at/above which an enabled nuisance app becomes a
/// close candidate.
pub const THREAD_THRESHOLD: u32 = 64;

/// One default nuisance rule (R1): a named group of processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NuisanceRule {
    /// Stable key used by the persisted toggles.
    pub key: &'static str,
    pub display_name: &'static str,
    /// Lowercase exe file names belonging to this group.
    pub process_names: &'static [&'static str],
    pub default_enabled: bool,
}

/// The default nuisance list: browsers, OneDrive, Teams and other
/// sync tools. Every rule ships enabled; the user can switch each
/// one off (`nuisance_toggles` in settings.toml).
pub const NUISANCE_RULES: &[NuisanceRule] = &[
    NuisanceRule {
        key: "browsers",
        display_name: "Web browsers",
        process_names: &[
            "chrome.exe",
            "msedge.exe",
            "firefox.exe",
            "brave.exe",
            "opera.exe",
            "vivaldi.exe",
        ],
        default_enabled: true,
    },
    NuisanceRule {
        key: "onedrive",
        display_name: "OneDrive",
        process_names: &["onedrive.exe"],
        default_enabled: true,
    },
    NuisanceRule {
        key: "teams",
        display_name: "Microsoft Teams",
        process_names: &["ms-teams.exe", "teams.exe"],
        default_enabled: true,
    },
    NuisanceRule {
        key: "dropbox",
        display_name: "Dropbox sync",
        process_names: &["dropbox.exe"],
        default_enabled: true,
    },
    NuisanceRule {
        key: "google-drive",
        display_name: "Google Drive sync",
        process_names: &["googledrivefs.exe", "drivefs.exe"],
        default_enabled: true,
    },
    NuisanceRule {
        key: "creative-cloud",
        display_name: "Adobe Creative Cloud",
        process_names: &["creative cloud.exe", "ccxprocess.exe"],
        default_enabled: true,
    },
];

/// Windows system processes that must never be touched, by lowercase
/// exe name. Pid ≤ 4 is guarded separately by the caller-side rule
/// in [`protection_reason`].
const SYSTEM_PROCESS_NAMES: &[&str] = &[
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
    "dwm.exe",
    "fontdrvhost.exe",
    "audiodg.exe",
    "memcompression",
    "secure system",
    "idle",
];

/// Security / anti-virus processes that must never be touched.
const SECURITY_PROCESS_NAMES: &[&str] = &[
    "msmpeng.exe",                    // Microsoft Defender always-on
    "nissrv.exe",                     // Defender network inspection
    "securityhealthservice.exe",      // Defender health service
    "securityhealthsystray.exe",      // Defender tray
    "sense.exe",                      // Defender for Endpoint
    "mssecsvc.exe",
    "avp.exe",                        // Kaspersky
    "ekrn.exe",                       // ESET
    "avgnt.exe",                      // Avira
    "mcshield.exe",                   // McAfee
    "mfefirek.exe",                   // McAfee firewall core
    "mbam.exe",                       // Malwarebytes
    "mbamtray.exe",
    "nortonsecurity.exe",
    "smc.exe",                        // Symantec/Norton
    "hipsdaemon.exe",
    "superantispyware.exe",
];

/// Our own executable names (the running binary's file name can vary
/// between dev/release builds; `own_pid` is the primary guard).
const SELF_PROCESS_NAMES: &[&str] = &["titan-desktop.exe", "titan_control.exe"];

/// Why a process is untouchable, or `None` when it may be considered.
/// This is the R4 safety filter — evaluated before any threshold.
pub fn protection_reason(
    process: &ProcessInfo,
    own_pid: u32,
    protected_keys: &HashSet<String>,
) -> Option<&'static str> {
    if process.pid <= 4 {
        return Some("Windows system process");
    }
    if process.pid == own_pid || SELF_PROCESS_NAMES.contains(&process.exe_key.as_str()) {
        return Some("TITAN Control itself");
    }
    if SYSTEM_PROCESS_NAMES.contains(&process.exe_key.as_str()) {
        return Some("Windows system process");
    }
    if SECURITY_PROCESS_NAMES.contains(&process.exe_key.as_str()) {
        return Some("security / anti-virus process");
    }
    if protected_keys.contains(&process.key()) {
        return Some("protected by you (selected communication app)");
    }
    None
}

/// Threshold decision (R2): at-or-above either threshold counts.
/// Returns the human-readable reason for the UI list (R3).
pub fn threshold_reason(cpu_percent: f64, thread_count: u32) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if cpu_percent >= CPU_THRESHOLD_PERCENT {
        parts.push(format!(
            "{cpu_percent:.1}% CPU (threshold {CPU_THRESHOLD_PERCENT:.0}%)"
        ));
    }
    if thread_count >= THREAD_THRESHOLD {
        parts.push(format!(
            "{thread_count} threads (threshold {THREAD_THRESHOLD})"
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

/// One process that gaming mode wants closed: identity + why.
#[derive(Debug, Clone, PartialEq)]
pub struct NuisanceCandidate {
    pub rule_key: String,
    pub display_name: String,
    pub pid: u32,
    pub process_name: String,
    pub cpu_percent: f64,
    pub thread_count: u32,
    pub reason: String,
}

/// Finds close candidates (R1+R2+R4): enabled nuisance rules only,
/// protected processes never, threshold exceeded required.
pub fn find_candidates(
    processes: &[ProcessInfo],
    enabled_rules: &HashSet<String>,
    own_pid: u32,
    protected_keys: &HashSet<String>,
) -> Vec<NuisanceCandidate> {
    let mut candidates = Vec::new();
    for process in processes {
        let Some(rule) = NUISANCE_RULES
            .iter()
            .find(|rule| rule.process_names.contains(&process.exe_key.as_str()))
        else {
            continue;
        };
        if !enabled_rules.contains(rule.key) {
            continue;
        }
        if protection_reason(process, own_pid, protected_keys).is_some() {
            continue;
        }
        let Some(reason) = threshold_reason(process.cpu_percent, process.thread_count) else {
            continue;
        };
        candidates.push(NuisanceCandidate {
            rule_key: rule.key.to_owned(),
            display_name: rule.display_name.to_owned(),
            pid: process.pid,
            process_name: process.name.clone(),
            cpu_percent: process.cpu_percent,
            thread_count: process.thread_count,
            reason,
        });
    }
    candidates.sort_by(|a, b| {
        b.cpu_percent
            .partial_cmp(&a.cpu_percent)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.process_name.to_lowercase().cmp(&b.process_name.to_lowercase()))
    });
    candidates
}

/// What gaming mode may do with the current candidate list (R3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GamingAction {
    /// Manual mode (default): list candidates with reasons; the user
    /// closes them explicitly.
    ListOnly,
    /// The user enabled automatic closing in settings.
    AutoClose,
}

pub fn decide_action(auto_close_enabled: bool, candidates: &[NuisanceCandidate]) -> GamingAction {
    if auto_close_enabled && !candidates.is_empty() {
        GamingAction::AutoClose
    } else {
        GamingAction::ListOnly
    }
}

/// Resolves the enabled rule keys from defaults plus the persisted
/// per-rule toggles (`key=false` / `key=true` strings).
pub fn enabled_rule_keys(toggles: &[String]) -> HashSet<String> {
    let mut enabled: HashSet<String> = NUISANCE_RULES
        .iter()
        .filter(|rule| rule.default_enabled)
        .map(|rule| rule.key.to_owned())
        .collect();
    for toggle in toggles {
        let Some((key, value)) = toggle.split_once('=') else {
            continue;
        };
        match value.trim() {
            "true" => {
                enabled.insert(key.trim().to_owned());
            }
            "false" => {
                enabled.remove(key.trim());
            }
            _ => {}
        }
    }
    enabled
}

/// Serializes one toggle change into the persisted string form,
/// replacing any earlier entry for the same rule.
pub fn apply_toggle(toggles: &[String], rule_key: &str, enabled: bool) -> Vec<String> {
    let mut next: Vec<String> = toggles
        .iter()
        .filter(|entry| entry.split('=').next().map(str::trim) != Some(rule_key))
        .cloned()
        .collect();
    next.push(format!("{rule_key}={enabled}"));
    next
}

/// Record of one closed nuisance app (R5): shown after gaming mode
/// ends, never relaunched automatically.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedRecord {
    pub display_name: String,
    pub process_name: String,
    pub pid: u32,
    pub reason: String,
    pub closed_at_unix: i64,
}

/// Closes one candidate through the OS and records it (R5). The
/// protection filter has already run in [`find_candidates`]; this
/// performs exactly one `TerminateProcess`.
pub fn close_candidate(
    candidate: &NuisanceCandidate,
    now_unix: i64,
) -> Result<ClosedRecord, String> {
    crate::processes::terminate_process(candidate.pid)?;
    Ok(ClosedRecord {
        display_name: candidate.display_name.clone(),
        process_name: candidate.process_name.clone(),
        pid: candidate.pid,
        reason: candidate.reason.clone(),
        closed_at_unix: now_unix,
    })
}

/// Formats the closed-this-session list for the Gaming page (R5).
pub fn format_closed_list(records: &[ClosedRecord]) -> String {
    if records.is_empty() {
        return "No nuisance apps have been closed in gaming mode.".to_owned();
    }
    let mut lines = vec![format!(
        "Closed in gaming mode ({}): listed here after the session; TITAN does not reopen them automatically.",
        records.len()
    )];
    for record in records {
        lines.push(format!(
            "• {} ({}) — {}",
            record.display_name, record.process_name, record.reason
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn proc(pid: u32, name: &str, cpu: f64, threads: u32) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.to_owned(),
            exe_path: Some(PathBuf::from(format!(r"C:\Apps\{name}"))),
            thread_count: threads,
            cpu_percent: cpu,
            exe_key: name.to_lowercase(),
        }
    }

    fn all_enabled() -> HashSet<String> {
        NUISANCE_RULES.iter().map(|r| r.key.to_owned()).collect()
    }

    #[test]
    fn protected_processes_are_never_candidates() {
        let own_pid = std::process::id();
        let protected_keys: HashSet<String> = HashSet::new();
        let processes = vec![
            // System pid even with a churny browser name.
            proc(4, "chrome.exe", 90.0, 900),
            // System binaries by name.
            proc(500, "svchost.exe", 90.0, 900),
            proc(501, "lsass.exe", 50.0, 300),
            // Anti-virus by name.
            proc(502, "MsMpEng.exe", 80.0, 500),
            proc(503, "avp.exe", 80.0, 500),
            // TITAN itself, by pid and by name.
            proc(own_pid, "chrome.exe", 99.0, 999),
            proc(504, "titan-desktop.exe", 99.0, 999),
            // A genuine hot browser: the only legal candidate.
            proc(505, "chrome.exe", 55.0, 120),
        ];
        let candidates = find_candidates(&processes, &all_enabled(), own_pid, &protected_keys);
        assert_eq!(candidates.len(), 1, "{candidates:?}");
        assert_eq!(candidates[0].pid, 505);

        // Protection reasons are specific and present for each class.
        assert_eq!(
            protection_reason(&processes[0], own_pid, &protected_keys),
            Some("Windows system process")
        );
        assert_eq!(
            protection_reason(&processes[3], own_pid, &protected_keys),
            Some("security / anti-virus process")
        );
        assert_eq!(
            protection_reason(&processes[5], own_pid, &protected_keys),
            Some("TITAN Control itself")
        );
    }

    #[test]
    fn user_selected_communication_apps_are_protected() {
        // R4: an app the user selected (e.g. in the traffic monitor's
        // ignore list) is never closed, however hot it runs.
        let mut discord = proc(777, "Discord.exe", 95.0, 800);
        discord.exe_path = Some(PathBuf::from(r"C:\Discord\Discord.exe"));
        let protected_keys: HashSet<String> = [discord.key()].into_iter().collect();
        assert_eq!(
            protection_reason(&discord, 1, &protected_keys),
            Some("protected by you (selected communication app)")
        );
        // Even if a future nuisance rule matched discord.exe, the
        // protection filter runs before candidacy.
        assert!(find_candidates(
            std::slice::from_ref(&discord),
            &all_enabled(),
            1,
            &protected_keys
        )
        .is_empty());
    }

    #[test]
    fn threshold_decision_at_boundaries() {
        // CPU at threshold -> candidate; just below -> not, unless
        // threads carry it over their threshold.
        assert!(threshold_reason(CPU_THRESHOLD_PERCENT, 3).is_some());
        assert!(threshold_reason(CPU_THRESHOLD_PERCENT - 0.1, THREAD_THRESHOLD).is_some());
        assert!(threshold_reason(CPU_THRESHOLD_PERCENT - 0.1, THREAD_THRESHOLD - 1).is_none());
        assert!(threshold_reason(0.0, 1).is_none());
        let reason = threshold_reason(42.5, 200).expect("both over");
        assert!(reason.contains("42.5% CPU"), "{reason}");
        assert!(reason.contains("200 threads"), "{reason}");
    }

    #[test]
    fn only_enabled_rules_produce_candidates() {
        let processes = vec![proc(42, "chrome.exe", 80.0, 200)];
        let mut enabled = all_enabled();
        enabled.remove("browsers");
        assert!(find_candidates(&processes, &enabled, 1, &HashSet::new()).is_empty());
        enabled.insert("browsers".to_owned());
        assert_eq!(
            find_candidates(&processes, &enabled, 1, &HashSet::new()).len(),
            1
        );
        // Non-nuisance apps never become candidates, however hot.
        let processes = vec![proc(43, "steam.exe", 99.0, 999)];
        assert!(find_candidates(&processes, &all_enabled(), 1, &HashSet::new()).is_empty());
    }

    #[test]
    fn toggles_override_defaults_per_rule() {
        // Defaults: everything on.
        let enabled = enabled_rule_keys(&[]);
        assert!(enabled.contains("browsers"));
        assert!(enabled.contains("onedrive"));

        // Browser off, teams explicitly on (already on): respected.
        let toggles = vec!["browsers=false".to_owned(), "teams=true".to_owned()];
        let enabled = enabled_rule_keys(&toggles);
        assert!(!enabled.contains("browsers"));
        assert!(enabled.contains("teams"));

        // apply_toggle replaces the previous entry for the rule.
        let toggles = apply_toggle(&toggles, "browsers", true);
        assert_eq!(
            toggles
                .iter()
                .filter(|entry| entry.starts_with("browsers="))
                .count(),
            1
        );
        assert!(enabled_rule_keys(&toggles).contains("browsers"));
    }

    #[test]
    fn manual_mode_lists_auto_mode_closes() {
        let processes = vec![proc(42, "chrome.exe", 80.0, 200)];
        let candidates = find_candidates(&processes, &all_enabled(), 1, &HashSet::new());
        assert_eq!(decide_action(false, &candidates), GamingAction::ListOnly);
        assert_eq!(decide_action(true, &candidates), GamingAction::AutoClose);
        assert_eq!(decide_action(true, &[]), GamingAction::ListOnly);
    }

    #[test]
    fn closed_list_is_reported_not_reopened() {
        let records = vec![ClosedRecord {
            display_name: "Web browsers".to_owned(),
            process_name: "chrome.exe".to_owned(),
            pid: 42,
            reason: "42.5% CPU (threshold 20%)".to_owned(),
            closed_at_unix: 1_767_225_600,
        }];
        let text = format_closed_list(&records);
        assert!(text.contains("Web browsers (chrome.exe)"), "{text}");
        assert!(text.contains("does not reopen"), "{text}");
        assert!(format_closed_list(&[]).contains("No nuisance apps"));
    }
}
