use super::process::{ProcessIdentity, ProcessKey};
use super::profiles::SamplingModePreference;
use super::session::SessionStatus;
use crate::scheduler::SamplingMode;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex};

/// Process identity and session context exposed to the Performance module
/// (e.g. PresentMon target selection with PID-reuse validation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerformanceTargetProcess {
    pub session_id: String,
    pub game_id: String,
    pub display_name: String,
    pub process_key: ProcessKey,
    pub process: ProcessIdentity,
    pub session_started_at_unix_secs: u64,
}

/// Sink implemented by the Performance module (or adapter) to receive
/// validated active game targets without polling internals directly.
pub trait PerformanceIntegrationSink: Send + Sync {
    fn update_active_targets(&self, targets: &[PerformanceTargetProcess]);
}

/// Canonical session record emitted to the History module (future SQLite store).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameSessionRecord {
    pub session_id: String,
    pub game_id: String,
    pub display_name: String,
    pub primary_process: ProcessIdentity,
    pub process_count: usize,
    pub launcher_observed: bool,
    pub started_at_unix_secs: u64,
    pub ended_at_unix_secs: Option<u64>,
    pub duration_secs: u64,
    pub status: SessionStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameSessionEvent {
    SessionStarted(GameSessionRecord),
    SessionEnded(GameSessionRecord),
    SessionRecoveredEnded(GameSessionRecord),
}

/// Sink implemented by the unified History module. Gaming emits events here
/// and never creates a competing SQLite store.
pub trait HistorySessionSink: Send + Sync {
    fn record_session_event(&self, event: &GameSessionEvent) -> anyhow::Result<()>;
}

#[derive(Debug, Default)]
pub struct NoopHistorySink;

impl HistorySessionSink for NoopHistorySink {
    fn record_session_event(&self, _event: &GameSessionEvent) -> anyhow::Result<()> {
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct NoopPerformanceSink;

impl PerformanceIntegrationSink for NoopPerformanceSink {
    fn update_active_targets(&self, _targets: &[PerformanceTargetProcess]) {}
}

/// Thread-safe in-memory sink useful for tests and pre-SQLite buffering.
#[derive(Debug, Default, Clone)]
pub struct InMemoryIntegrationHub {
    pub targets: Arc<Mutex<Vec<PerformanceTargetProcess>>>,
    pub history_events: Arc<Mutex<Vec<GameSessionEvent>>>,
}

impl InMemoryIntegrationHub {
    pub fn new() -> Self {
        Self::default()
    }
}

impl PerformanceIntegrationSink for InMemoryIntegrationHub {
    fn update_active_targets(&self, targets: &[PerformanceTargetProcess]) {
        if let Ok(mut guard) = self.targets.lock() {
            *guard = targets.to_vec();
        }
    }
}

impl HistorySessionSink for InMemoryIntegrationHub {
    fn record_session_event(&self, event: &GameSessionEvent) -> anyhow::Result<()> {
        if let Ok(mut guard) = self.history_events.lock() {
            guard.push(event.clone());
        }
        Ok(())
    }
}

/// Summary snapshot for UI (Overview / Gaming pages) and adaptive `SamplingWorker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSessionSummary {
    pub session_id: String,
    pub game_id: String,
    pub display_name: String,
    pub primary_pid: u32,
    pub primary_start_time_ticks: Option<u64>,
    pub process_count: usize,
    pub started_at_unix_secs: u64,
    pub duration_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamingStatusSnapshot {
    pub polled_at_unix_secs: u64,
    pub library_count: usize,
    pub active_sessions: Vec<ActiveSessionSummary>,
    pub primary_session: Option<ActiveSessionSummary>,
    pub active_launcher_game_ids: Vec<String>,
    pub access_denied_process_count: usize,
    pub pid_reuse_count_last_poll: usize,
    pub recommended_sampling_mode: SamplingMode,
}

pub fn to_scheduler_sampling_mode(pref: SamplingModePreference) -> SamplingMode {
    match pref {
        SamplingModePreference::Idle => SamplingMode::Idle,
        SamplingModePreference::Normal => SamplingMode::Normal,
        SamplingModePreference::Gaming => SamplingMode::Gaming,
    }
}
