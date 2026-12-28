//! Gaming mode & nuisance-app closing (ticket 18).
//!
//! During gaming mode only nuisance apps that waste CPU or threads without
//! reason may be closed. Every app can be switched on/off, the closing
//! decision needs a threshold breach (CPU usage **or** thread count), the
//! list and the reason are shown before anything is closed unless the user
//! enabled auto-close, and a set of processes is *never* closed (Windows
//! system processes, security/anti-virus software, TITAN Control itself and
//! user-selected communication apps). At the end of gaming mode the closed
//! apps are listed but never re-opened automatically.
//!
//! All decision logic here is pure so it can be unit tested without any
//! process being touched.

use serde::{Deserialize, Serialize};

/// Conservative closing thresholds.
pub const CPU_PERCENT_THRESHOLD: f64 = 2.0;
pub const THREAD_COUNT_THRESHOLD: u32 = 30;

/// One entry of the default nuisance list (R1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NuisanceApp {
    /// Stable id used in `settings.toml`.
    pub id: &'static str,
    pub display_name: &'static str,
    /// Executable names matched case-insensitively.
    pub executables: &'static [&'static str],
}

impl NuisanceApp {
    /// Whether this app matches an executable name.
    pub fn matches(&self, exe: &str) -> bool {
        let exe = exe.trim().to_ascii_lowercase();
        self.executables.iter().any(|known| *known == exe)
    }
}

/// Default nuisance apps: browsers, OneDrive, Teams and sync clients (R1).
pub const DEFAULT_NUISANCE_APPS: &[NuisanceApp] = &[
    NuisanceApp {
        id: "chrome",
        display_name: "Google Chrome",
        executables: &["chrome.exe"],
    },
    NuisanceApp {
        id: "edge",
        display_name: "Microsoft Edge",
        executables: &["msedge.exe"],
    },
    NuisanceApp {
        id: "firefox",
        display_name: "Mozilla Firefox",
        executables: &["firefox.exe"],
    },
    NuisanceApp {
        id: "onedrive",
        display_name: "OneDrive",
        executables: &["onedrive.exe"],
    },
    NuisanceApp {
        id: "teams",
        display_name: "Microsoft Teams",
        executables: &["teams.exe", "ms-teams.exe"],
    },
    NuisanceApp {
        id: "dropbox",
        display_name: "Dropbox",
        executables: &["dropbox.exe"],
    },
    NuisanceApp {
        id: "google-drive",
        display_name: "Google Drive",
        executables: &["googledrivefs.exe", "googlecrashhandler.exe"],
    },
    NuisanceApp {
        id: "icloud",
        display_name: "iCloud",
        executables: &["icloudservices.exe", "iclownd.exe"],
    },
];

/// Windows system/build processes that are never closed (R4).
pub const SYSTEM_EXECUTABLES: &[&str] = &[
    "system",
    "system idle process",
    "registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "svchost.exe",
    "fontdrvhost.exe",
    "dwm.exe",
    "explorer.exe",
    "sihost.exe",
    "ctfmon.exe",
    "taskhostw.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchindexer.exe",
    "searchapp.exe",
    "runtimebroker.exe",
    "audiodg.exe",
    "spoolsv.exe",
    "wuauclt.exe",
    "trustedinstaller.exe",
];

/// Security / anti-virus executables that are never closed (R4).
pub const SECURITY_EXECUTABLES: &[&str] = &[
    // Microsoft Defender and the Windows Security app.
    "msmpeng.exe",
    "nissrv.exe",
    "mpdefendercoreservice.exe",
    "securityhealthservice.exe",
    "securityhealthsystray.exe",
    // Third-party security suites.
    "ekrn.exe",
    "egui.exe",
    "avp.exe",
    "avastui.exe",
    "avastsvc.exe",
    "avgsvc.exe",
    "avguix.exe",
    "mcshield.exe",
    "mcafeeframework.exe",
    "sophosui.exe",
    "bdagent.exe",
    "vsserv.exe",
    "kavfs.exe",
    "hipsdaemon.exe",
];

/// TITAN Control's own executable — never closed (R4).
pub const TITAN_EXECUTABLE: &str = "titan-desktop.exe";

/// Communication apps the user may protect (R4). Being in this list only
/// has an effect when the user actually selected it.
pub const COMMUNICATION_APPS: &[&str] = &[
    "discord.exe",
    "teamspeak3.exe",
    "ts3client_win64.exe",
    "zoom.exe",
    "slack.exe",
    "telegram.exe",
    "whatsapp.exe",
    "skype.exe",
    "mumble.exe",
    "steamvoice.exe",
];

/// Settings for gaming mode, derived from `AppConfig`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GamingModeSettings {
    /// Master switch (default on).
    pub enabled: bool,
    /// Close without showing the list first (R3).
    pub auto_close: bool,
    /// Nuisance ids the user switched off.
    pub disabled_ids: Vec<String>,
    /// Communication apps the user marked as protected.
    pub protected_apps: Vec<String>,
}

impl GamingModeSettings {
    /// Whether a nuisance app is enabled (on) for this user (R1).
    pub fn is_enabled(&self, app: &NuisanceApp) -> bool {
        !self
            .disabled_ids
            .iter()
            .any(|id| id.eq_ignore_ascii_case(app.id))
    }

    /// Whether the user protects this executable (R4).
    pub fn is_user_protected(&self, exe: &str) -> bool {
        let exe = exe.trim().to_ascii_lowercase();
        self.protected_apps
            .iter()
            .any(|app| app.trim().to_ascii_lowercase() == exe)
    }
}

/// Why a process must never be closed (R4), if it is protected.
pub fn protection_reason(exe: &str) -> Option<&'static str> {
    let exe = exe.trim().to_ascii_lowercase();
    if exe == TITAN_EXECUTABLE {
        return Some("TITAN Control itself is never closed");
    }
    if SECURITY_EXECUTABLES.iter().any(|name| *name == exe.as_str()) {
        return Some("security software is never closed");
    }
    if SYSTEM_EXECUTABLES.iter().any(|name| *name == exe.as_str()) {
        return Some("Windows system process");
    }
    None
}

/// Live metrics for one candidate process.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessMetrics {
    pub pid: u32,
    pub exe: String,
    pub cpu_percent: f64,
    pub threads: u32,
}

/// What to do with one candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Close the app, with the reason shown to the user (R3).
    Close { reason: String },
    /// Keep the app, with the reason shown to the user.
    Keep { reason: String },
}

/// Threshold decision for one process (R2, TDD "threshold decision").
/// A process is only a closing candidate when its CPU usage **or** its
/// thread count is above the threshold.
pub fn threshold_decision(metrics: &ProcessMetrics) -> Decision {
    let cpu = metrics.cpu_percent;
    let threads = metrics.threads;
    if cpu >= CPU_PERCENT_THRESHOLD || threads >= THREAD_COUNT_THRESHOLD {
        let mut parts = Vec::new();
        if cpu >= CPU_PERCENT_THRESHOLD {
            parts.push(format!("CPU {cpu:.1}% ≥ {CPU_PERCENT_THRESHOLD:.0}%"));
        }
        if threads >= THREAD_COUNT_THRESHOLD {
            parts.push(format!(
                "{threads} threads ≥ {THREAD_COUNT_THRESHOLD}"
            ));
        }
        Decision::Close {
            reason: parts.join(" and "),
        }
    } else {
        Decision::Keep {
            reason: format!(
                "below the threshold (CPU {cpu:.1}%, {threads} threads)"
            ),
        }
    }
}

/// One planned closing action shown to the user before anything happens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseRequest {
    pub pid: u32,
    pub app_id: String,
    pub display_name: String,
    pub exe: String,
    pub reason: String,
}

/// The full gaming-mode plan: what would be closed and why.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GamingModePlan {
    pub close: Vec<CloseRequest>,
    /// Apps that were evaluated but kept, with the reason.
    pub keep: Vec<String>,
    /// Apps skipped because of a protection rule.
    pub protected: Vec<String>,
    /// Whether closing may happen without confirmation (R3).
    pub auto_close: bool,
}

impl GamingModePlan {
    /// Whether anything would be closed.
    pub fn has_actions(&self) -> bool {
        !self.close.is_empty()
    }

    /// Text shown before closing (R3). Empty when nothing would be closed.
    pub fn summary(&self) -> String {
        if self.close.is_empty() {
            return "No nuisance app is above the threshold; nothing will be closed.".to_owned();
        }
        let mut lines = vec![format!(
            "{} app(s) would be closed:",
            self.close.len()
        )];
        for request in &self.close {
            lines.push(format!("• {} — {}", request.display_name, request.reason));
        }
        if self.auto_close {
            lines.push("Auto-close is enabled, so no confirmation is required.".to_owned());
        } else {
            lines.push("Confirmation is required before anything is closed.".to_owned());
        }
        lines.join("\n")
    }
}

/// Builds the gaming-mode plan (pure, TDD "safe close filter", "auto and
/// manual mode", "per-app on/off").
///
/// Order of precedence: R4 protection → per-app on/off → threshold.
pub fn plan_gaming_mode(
    metrics: &[ProcessMetrics],
    settings: &GamingModeSettings,
    running_game_exe: Option<&str>,
) -> GamingModePlan {
    let mut plan = GamingModePlan {
        auto_close: settings.auto_close,
        ..Default::default()
    };
    if !settings.enabled {
        plan.keep
            .push("Gaming mode is switched off; nothing is closed.".to_owned());
        return plan;
    }
    for process in metrics {
        // Never touch the game itself.
        if let Some(game) = running_game_exe {
            if process.exe.trim().eq_ignore_ascii_case(game.trim()) {
                continue;
            }
        }
        // R4: hard protection.
        if let Some(reason) = protection_reason(&process.exe) {
            plan.protected
                .push(format!("{} (pid {}): {reason}", process.exe, process.pid));
            continue;
        }
        // R4: user-selected communication apps.
        if settings.is_user_protected(&process.exe) {
            plan.protected.push(format!(
                "{} (pid {}): protected by the user",
                process.exe, process.pid
            ));
            continue;
        }
        let Some(app) = DEFAULT_NUISANCE_APPS
            .iter()
            .find(|app| app.matches(&process.exe))
        else {
            // Not a known nuisance app: never closed by TITAN.
            continue;
        };
        // R1: per-app on/off.
        if !settings.is_enabled(app) {
            plan.keep
                .push(format!("{}: switched off by the user", app.display_name));
            continue;
        }
        // R2: threshold.
        match threshold_decision(process) {
            Decision::Close { reason } => plan.close.push(CloseRequest {
                pid: process.pid,
                app_id: app.id.to_owned(),
                display_name: app.display_name.to_owned(),
                exe: process.exe.clone(),
                reason,
            }),
            Decision::Keep { reason } => plan
                .keep
                .push(format!("{}: {reason}", app.display_name)),
        }
    }
    plan.close
        .sort_by(|a, b| a.display_name.cmp(&b.display_name));
    plan
}

/// One app that was actually closed during a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedApp {
    pub app_id: String,
    pub display_name: String,
    pub exe: String,
}

/// End-of-gaming-mode report (R5): lists what was closed and states
/// explicitly that nothing is re-opened automatically.
pub fn end_of_gaming_mode_report(closed: &[ClosedApp]) -> String {
    if closed.is_empty() {
        return "Gaming mode ended. No application was closed.".to_owned();
    }
    let mut lines = vec![format!(
        "Gaming mode ended. {} application(s) were closed during the session:",
        closed.len()
    )];
    for app in closed {
        lines.push(format!("• {} ({})", app.display_name, app.exe));
    }
    lines.push(
        "Closed apps are listed only — TITAN does not re-open them automatically."
            .to_owned(),
    );
    lines.join("\n")
}

/// Closes a process by pid through `taskkill` (Windows). Returns `Ok(())`
/// when the process was closed or had already exited.
pub fn close_process(pid: u32) -> anyhow::Result<()> {
    #[cfg(target_os = "windows")]
    {
        use anyhow::Context as _;
        // `taskkill /PID <pid> /T` also closes child processes of the app.
        let output = std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .output()
            .with_context(|| format!("could not run taskkill for pid {pid}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            // Exit code 128 means "no such process": it is already gone.
            if !stderr.contains("not found") && !stderr.contains("NOT FOUND") {
                anyhow::bail!("taskkill failed for pid {pid}: {}", stderr.trim());
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        anyhow::bail!("closing processes is only supported on Windows")
    }
}

/// Collects CPU usage and thread counts for the given executables
/// (Windows WMI; empty elsewhere).
pub fn process_metrics() -> Vec<ProcessMetrics> {
    #[cfg(target_os = "windows")]
    {
        #[derive(Debug, Deserialize)]
        struct Row {
            #[serde(rename = "IDProcess")]
            id_process: Option<u32>,
            #[serde(rename = "Name")]
            name: Option<String>,
            #[serde(rename = "PercentProcessorTime")]
            percent_processor_time: Option<u64>,
            #[serde(rename = "ThreadCount")]
            thread_count: Option<u32>,
        }
        let Some(connection) = crate::netmon::wmi_connection() else {
            return Vec::new();
        };
        let query = "SELECT IDProcess, Name, PercentProcessorTime, ThreadCount FROM Win32_PerfFormattedData_PerfProc_Process";
        let Ok(rows) = connection.raw_query::<Row>(query) else {
            return Vec::new();
        };
        rows.into_iter()
            .filter_map(|row| {
                let exe = row.name.filter(|name| !name.trim().is_empty())?;
                // `_Total` and `Idle` aggregate rows are not processes.
                if exe.starts_with('_') || exe.eq_ignore_ascii_case("Idle") {
                    return None;
                }
                Some(ProcessMetrics {
                    pid: row.id_process?,
                    cpu_percent: row.percent_processor_time.unwrap_or(0) as f64,
                    threads: row.thread_count.unwrap_or(0),
                    exe,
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

    fn metrics(pid: u32, exe: &str, cpu: f64, threads: u32) -> ProcessMetrics {
        ProcessMetrics {
            pid,
            exe: exe.to_owned(),
            cpu_percent: cpu,
            threads,
        }
    }

    fn enabled_settings() -> GamingModeSettings {
        GamingModeSettings {
            enabled: true,
            auto_close: false,
            disabled_ids: Vec::new(),
            protected_apps: Vec::new(),
        }
    }

    #[test]
    fn system_security_and_titan_are_never_selected() {
        // TDD: safe-close filter — system process, anti-virus and TITAN
        // itself are never candidates, even above the threshold.
        let processes = vec![
            metrics(1, "explorer.exe", 9.0, 120),
            metrics(2, "svchost.exe", 8.0, 90),
            metrics(3, "MsMpEng.exe", 11.0, 60),
            metrics(4, "titan-desktop.exe", 5.0, 45),
            metrics(5, "chrome.exe", 9.0, 80),
        ];
        let plan = plan_gaming_mode(&processes, &enabled_settings(), None);
        assert_eq!(plan.close.len(), 1);
        assert_eq!(plan.close[0].exe, "chrome.exe");
        assert_eq!(plan.protected.len(), 4);
        assert!(protection_reason("explorer.exe").is_some());
        assert!(protection_reason("MsMpEng.exe").is_some());
        assert!(protection_reason("titan-desktop.exe").is_some());
        assert!(protection_reason("chrome.exe").is_none());
    }

    #[test]
    fn user_selected_communication_apps_are_protected() {
        let processes = vec![
            metrics(10, "discord.exe", 12.0, 70),
            metrics(11, "zoom.exe", 12.0, 70),
        ];
        let mut settings = enabled_settings();
        settings.protected_apps = vec!["Discord.EXE".to_owned()];
        let plan = plan_gaming_mode(&processes, &settings, None);
        assert!(plan.close.is_empty());
        // Discord is protected by the user; Zoom is not a default nuisance
        // app at all, so it is skipped rather than closed.
        assert_eq!(plan.protected.len(), 1);
        assert!(plan.protected[0].contains("discord.exe"));
        assert!(settings.is_user_protected("discord.exe"));
    }

    #[test]
    fn threshold_requires_cpu_or_threads_above_the_limit() {
        let low = metrics(1, "chrome.exe", 1.0, 10);
        assert!(matches!(threshold_decision(&low), Decision::Keep { .. }));
        let busy_cpu = metrics(2, "chrome.exe", CPU_PERCENT_THRESHOLD, 8);
        assert!(matches!(
            threshold_decision(&busy_cpu),
            Decision::Close { .. }
        ));
        let many_threads = metrics(3, "chrome.exe", 0.5, THREAD_COUNT_THRESHOLD);
        assert!(matches!(
            threshold_decision(&many_threads),
            Decision::Close { .. }
        ));
        // Just below both limits stays untouched.
        let near = metrics(4, "chrome.exe", 1.9, 29);
        assert!(matches!(threshold_decision(&near), Decision::Keep { .. }));
    }

    #[test]
    fn manual_mode_requires_confirmation_and_auto_mode_does_not() {
        let processes = vec![metrics(1, "chrome.exe", 5.0, 60)];
        let manual = plan_gaming_mode(&processes, &enabled_settings(), None);
        assert!(!manual.auto_close);
        assert!(manual.summary().contains("Confirmation is required"));
        assert!(manual.summary().contains("Google Chrome"));

        let mut settings = enabled_settings();
        settings.auto_close = true;
        let automatic = plan_gaming_mode(&processes, &settings, None);
        assert!(automatic.auto_close);
        assert!(automatic.summary().contains("Auto-close is enabled"));
    }

    #[test]
    fn per_app_switch_off_never_closes_the_app() {
        let processes = vec![
            metrics(1, "chrome.exe", 5.0, 60),
            metrics(2, "onedrive.exe", 5.0, 60),
        ];
        let mut settings = enabled_settings();
        settings.disabled_ids = vec!["chrome".to_owned()];
        let plan = plan_gaming_mode(&processes, &settings, None);
        assert_eq!(plan.close.len(), 1);
        assert_eq!(plan.close[0].app_id, "onedrive");
        assert!(plan
            .keep
            .iter()
            .any(|line| line.contains("Google Chrome")));
    }

    #[test]
    fn gaming_mode_switch_off_produces_an_empty_plan() {
        let processes = vec![metrics(1, "chrome.exe", 50.0, 200)];
        let settings = GamingModeSettings::default();
        let plan = plan_gaming_mode(&processes, &settings, None);
        assert!(plan.close.is_empty());
        assert!(!plan.has_actions());
        assert!(!plan.keep.is_empty());
    }

    #[test]
    fn the_running_game_and_unknown_apps_are_never_closed() {
        let processes = vec![
            metrics(1, "chrome.exe", 5.0, 60),
            metrics(2, "mygame.exe", 40.0, 200),
            metrics(3, "some-random-tool.exe", 40.0, 200),
        ];
        let plan = plan_gaming_mode(&processes, &enabled_settings(), Some("mygame.exe"));
        assert_eq!(plan.close.len(), 1);
        assert_eq!(plan.close[0].exe, "chrome.exe");
    }

    #[test]
    fn default_list_covers_browsers_onedrive_teams_and_syncers() {
        let ids: Vec<&str> = DEFAULT_NUISANCE_APPS.iter().map(|app| app.id).collect();
        for expected in ["chrome", "edge", "firefox", "onedrive", "teams", "dropbox"] {
            assert!(ids.contains(&expected), "missing default entry {expected}");
        }
        assert!(DEFAULT_NUISANCE_APPS
            .iter()
            .find(|app| app.id == "teams")
            .is_some_and(|app| app.matches("MS-Teams.exe")));
    }

    #[test]
    fn end_of_session_report_lists_apps_and_never_reopens_them() {
        let closed = vec![ClosedApp {
            app_id: "chrome".to_owned(),
            display_name: "Google Chrome".to_owned(),
            exe: "chrome.exe".to_owned(),
        }];
        let report = end_of_gaming_mode_report(&closed);
        assert!(report.contains("Google Chrome"));
        assert!(report.contains("does not re-open"));
        assert!(end_of_gaming_mode_report(&[]).contains("No application was closed"));
    }
}
