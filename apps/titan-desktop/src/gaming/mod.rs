#![allow(dead_code)]

pub mod detector;
pub mod integration;
pub mod library;
pub mod process;
pub mod profiles;
pub mod session;
pub mod store;

use anyhow::Result;
use detector::GameDetector;
use integration::{
    ActiveSessionSummary, GameSessionEvent, GamingStatusSnapshot, HistorySessionSink,
    PerformanceIntegrationSink, PerformanceTargetProcess, to_scheduler_sampling_mode,
};
use library::{
    GameDefinition, GameEditPatch, GameLibrary, LibraryError, NewGameInput, PathChecker,
};
use process::{ProcessDiscoveryProvider, ProcessTracker};
use session::SessionTracker;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use store::GamingStore;
use tracing::{debug, warn};

/// Coordinates process discovery, game library, detection, session tracking,
/// restart recovery, and Performance/History integration.
pub struct GamingEngine {
    provider: Box<dyn ProcessDiscoveryProvider>,
    path_checker: Box<dyn PathChecker>,
    process_tracker: ProcessTracker,
    library: GameLibrary,
    detector: GameDetector,
    session_tracker: SessionTracker,
    library_path: Option<PathBuf>,
    checkpoint_path: Option<PathBuf>,
    performance_sink: Box<dyn PerformanceIntegrationSink>,
    history_sink: Box<dyn HistorySessionSink>,
}

impl GamingEngine {
    pub fn new(
        provider: Box<dyn ProcessDiscoveryProvider>,
        path_checker: Box<dyn PathChecker>,
        library: GameLibrary,
        performance_sink: Box<dyn PerformanceIntegrationSink>,
        history_sink: Box<dyn HistorySessionSink>,
    ) -> Self {
        Self {
            provider,
            path_checker,
            process_tracker: ProcessTracker::new(),
            library,
            detector: GameDetector::new(),
            session_tracker: SessionTracker::new(),
            library_path: None,
            checkpoint_path: None,
            performance_sink,
            history_sink,
        }
    }

    pub fn with_persistence_paths(
        mut self,
        library_path: PathBuf,
        checkpoint_path: PathBuf,
    ) -> Self {
        self.library_path = Some(library_path);
        self.checkpoint_path = Some(checkpoint_path);
        self
    }

    /// Loads library and active-session checkpoint from disk, then performs an
    /// immediate startup poll to recover any still-running or orphaned sessions.
    pub fn initialize_and_recover(&mut self) -> Result<GamingStatusSnapshot> {
        let now = current_unix_secs();
        self.initialize_and_recover_at(now)
    }

    pub fn initialize_and_recover_at(
        &mut self,
        now_unix_secs: u64,
    ) -> Result<GamingStatusSnapshot> {
        if let Some(lib_path) = &self.library_path {
            self.library = GamingStore::load_library_from(lib_path)?;
            self.library
                .refresh_installation_statuses(self.path_checker.as_ref());
        }

        let checkpoint = match &self.checkpoint_path {
            Some(cp_path) => GamingStore::load_checkpoint_from(cp_path)?,
            None => Default::default(),
        };

        let snapshot = self.provider.snapshot()?;
        let diff = self.process_tracker.update(snapshot.clone());
        let detection = self.detector.detect(&self.library, &snapshot);
        let events =
            self.session_tracker
                .recover_from_checkpoint(checkpoint, &detection, now_unix_secs);

        self.emit_integrations(&events, now_unix_secs);
        self.persist_checkpoint_best_effort();

        Ok(self.build_status_snapshot(
            now_unix_secs,
            &detection,
            diff.access_denied_count,
            diff.pid_reuse_count,
        ))
    }

    /// Executes one read-only poll cycle and updates sessions + integrations.
    pub fn poll(&mut self) -> Result<GamingStatusSnapshot> {
        self.poll_at(current_unix_secs())
    }

    pub fn poll_at(&mut self, now_unix_secs: u64) -> Result<GamingStatusSnapshot> {
        let snapshot = self.provider.snapshot()?;
        let diff = self.process_tracker.update(snapshot.clone());
        let detection = self.detector.detect(&self.library, &snapshot);
        let events = self.session_tracker.sync(&detection, now_unix_secs);

        self.emit_integrations(&events, now_unix_secs);
        if !events.is_empty() {
            self.persist_checkpoint_best_effort();
        }

        Ok(self.build_status_snapshot(
            now_unix_secs,
            &detection,
            diff.access_denied_count,
            diff.pid_reuse_count,
        ))
    }

    pub fn library(&self) -> &GameLibrary {
        &self.library
    }

    pub fn add_game(
        &mut self,
        input: NewGameInput,
    ) -> std::result::Result<GameDefinition, LibraryError> {
        let added =
            self.library
                .add_game(input, self.path_checker.as_ref(), current_unix_secs())?;
        self.persist_library_best_effort();
        Ok(added)
    }

    pub fn edit_game(
        &mut self,
        id: &str,
        patch: GameEditPatch,
    ) -> std::result::Result<GameDefinition, LibraryError> {
        let edited =
            self.library
                .edit_game(id, patch, self.path_checker.as_ref(), current_unix_secs())?;
        self.persist_library_best_effort();
        Ok(edited)
    }

    pub fn remove_game(&mut self, id: &str) -> std::result::Result<GameDefinition, LibraryError> {
        let removed = self.library.remove_game(id)?;
        self.persist_library_best_effort();
        Ok(removed)
    }

    pub fn refresh_installations(&mut self) {
        self.library
            .refresh_installation_statuses(self.path_checker.as_ref());
        self.persist_library_best_effort();
    }

    pub fn active_performance_targets(&self) -> Vec<PerformanceTargetProcess> {
        let mut targets = Vec::new();
        for session in self.session_tracker.active_sessions() {
            for att in &session.attached_processes {
                targets.push(PerformanceTargetProcess {
                    session_id: session.session_id.clone(),
                    game_id: session.game_id.clone(),
                    display_name: session.display_name.clone(),
                    process_key: att.key,
                    process: att.identity.clone(),
                    session_started_at_unix_secs: session.started_at_unix_secs,
                });
            }
        }
        targets
    }

    fn emit_integrations(&self, events: &[GameSessionEvent], _now_unix_secs: u64) {
        for event in events {
            if let Err(error) = self.history_sink.record_session_event(event) {
                warn!(%error, "History sink failed to record game session event");
            }
        }
        let targets = self.active_performance_targets();
        self.performance_sink.update_active_targets(&targets);
        debug!(target_count = targets.len(), "updated gaming integrations");
    }

    fn persist_library_best_effort(&self) {
        if let Some(path) = &self.library_path {
            if let Err(error) = GamingStore::save_library_to(path, &self.library) {
                warn!(%error, path = %path.display(), "failed to persist game library");
            }
        }
    }

    fn persist_checkpoint_best_effort(&self) {
        if let Some(path) = &self.checkpoint_path {
            let cp = self.session_tracker.export_checkpoint();
            if let Err(error) = GamingStore::save_checkpoint_to(path, &cp) {
                warn!(%error, path = %path.display(), "failed to persist active session checkpoint");
            }
        }
    }

    fn build_status_snapshot(
        &self,
        now_unix_secs: u64,
        detection: &detector::GameDetectionSnapshot,
        access_denied_process_count: usize,
        pid_reuse_count_last_poll: usize,
    ) -> GamingStatusSnapshot {
        let active_sessions: Vec<ActiveSessionSummary> = self
            .session_tracker
            .active_sessions()
            .into_iter()
            .map(|s| ActiveSessionSummary {
                session_id: s.session_id.clone(),
                game_id: s.game_id.clone(),
                display_name: s.display_name.clone(),
                primary_pid: s.primary_process.pid,
                primary_start_time_ticks: s.primary_process.start_time_ticks,
                process_count: s.attached_processes.len(),
                started_at_unix_secs: s.started_at_unix_secs,
                duration_secs: s.duration_secs(now_unix_secs),
            })
            .collect();

        let primary_session =
            self.session_tracker
                .primary_active_session()
                .map(|s| ActiveSessionSummary {
                    session_id: s.session_id.clone(),
                    game_id: s.game_id.clone(),
                    display_name: s.display_name.clone(),
                    primary_pid: s.primary_process.pid,
                    primary_start_time_ticks: s.primary_process.start_time_ticks,
                    process_count: s.attached_processes.len(),
                    started_at_unix_secs: s.started_at_unix_secs,
                    duration_secs: s.duration_secs(now_unix_secs),
                });

        let recommended_sampling_mode = primary_session
            .as_ref()
            .and_then(|s| self.library.get_game(&s.game_id))
            .map(|g| to_scheduler_sampling_mode(g.profile.sampling_mode))
            .unwrap_or(crate::scheduler::SamplingMode::Normal);

        let mut launchers: Vec<String> =
            detection.active_launcher_game_ids.iter().cloned().collect();
        launchers.sort();

        GamingStatusSnapshot {
            polled_at_unix_secs: now_unix_secs,
            library_count: self.library.list_games().len(),
            active_sessions,
            primary_session,
            active_launcher_game_ids: launchers,
            access_denied_process_count,
            pid_reuse_count_last_poll,
            recommended_sampling_mode,
        }
    }
}

fn current_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gaming::integration::InMemoryIntegrationHub;
    use crate::gaming::library::MockPathChecker;
    use crate::gaming::process::MockProcessProvider;
    use crate::gaming::profiles::{GameProfile, SamplingModePreference};
    use crate::gaming::session::SessionStatus;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct SharedMockProvider(Arc<Mutex<MockProcessProvider>>);

    impl ProcessDiscoveryProvider for SharedMockProvider {
        fn snapshot(&mut self) -> Result<Vec<process::DiscoveredProcess>> {
            self.0.lock().expect("mock lock").snapshot()
        }

        fn probe_liveness(&mut self, key: &process::ProcessKey) -> process::ProcessLiveness {
            self.0.lock().expect("mock lock").probe_liveness(key)
        }
    }

    #[test]
    fn full_lifecycle_integration_with_performance_history_and_restart_recovery() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let test_dir =
            std::env::temp_dir().join(format!("titan-gaming-e2e-{}-{nonce}", std::process::id()));
        let lib_path = test_dir.join("gaming_library.toml");
        let cp_path = test_dir.join("gaming_sessions_checkpoint.toml");

        let checker = MockPathChecker::with_paths([r"D:\Games\Horizon\Horizon.exe"]);
        let mut initial_lib = GameLibrary::new();
        initial_lib
            .add_game(
                NewGameInput {
                    id: Some("horizon".to_owned()),
                    display_name: "Horizon Custom".to_owned(),
                    primary_executable: PathBuf::from(r"D:\Games\Horizon\Horizon.exe"),
                    related_executables: vec![],
                    launcher_executables: vec![PathBuf::from(r"D:\Games\Horizon\Launcher.exe")],
                    aliases: vec!["HRZ".to_owned()],
                    install_dir: None,
                    allow_filename_fallback: false,
                    profile: GameProfile {
                        sampling_mode: SamplingModePreference::Gaming,
                        ..Default::default()
                    },
                },
                &checker,
                10,
            )
            .expect("add");
        GamingStore::save_library_to(&lib_path, &initial_lib).expect("save lib");

        let mock = Arc::new(Mutex::new(MockProcessProvider::new()));
        let hub = InMemoryIntegrationHub::new();

        let t_game = 133_800_000_000_000_000;
        {
            let mut m = mock.lock().unwrap();
            m.push_snapshot(vec![MockProcessProvider::access_denied(4)]);
            m.push_snapshot(vec![
                MockProcessProvider::access_denied(4),
                MockProcessProvider::accessible(900, t_game, r"D:\Games\Horizon\Horizon.exe"),
            ]);
        }

        let mut engine = GamingEngine::new(
            Box::new(SharedMockProvider(Arc::clone(&mock))),
            Box::new(MockPathChecker::with_paths([
                r"D:\Games\Horizon\Horizon.exe",
            ])),
            GameLibrary::new(),
            Box::new(hub.clone()),
            Box::new(hub.clone()),
        )
        .with_persistence_paths(lib_path.clone(), cp_path.clone());

        let snap0 = engine.initialize_and_recover_at(1_000).expect("init");
        assert!(snap0.active_sessions.is_empty());
        assert_eq!(snap0.access_denied_process_count, 1);

        let snap1 = engine.poll_at(1_010).expect("poll 1");
        assert_eq!(snap1.active_sessions.len(), 1);
        assert_eq!(
            snap1.recommended_sampling_mode,
            crate::scheduler::SamplingMode::Gaming
        );
        assert_eq!(hub.targets.lock().unwrap().len(), 1);
        assert_eq!(hub.targets.lock().unwrap()[0].process_key.pid, 900);

        // Simulate TITAN restart while Horizon.exe (PID 900 @ t_game) is still running.
        let hub_restarted = InMemoryIntegrationHub::new();
        let mut engine2 = GamingEngine::new(
            Box::new(SharedMockProvider(Arc::clone(&mock))),
            Box::new(MockPathChecker::with_paths([
                r"D:\Games\Horizon\Horizon.exe",
            ])),
            GameLibrary::new(),
            Box::new(hub_restarted.clone()),
            Box::new(hub_restarted.clone()),
        )
        .with_persistence_paths(lib_path.clone(), cp_path.clone());

        let resumed = engine2.initialize_and_recover_at(1_060).expect("recover");
        assert_eq!(resumed.active_sessions.len(), 1);
        assert_eq!(resumed.active_sessions[0].started_at_unix_secs, 1_010);
        assert_eq!(resumed.active_sessions[0].duration_secs, 50);

        // Now game exits while TITAN runs.
        mock.lock().unwrap().push_snapshot(vec![]);
        let ended = engine2.poll_at(1_110).expect("poll exit");
        assert!(ended.active_sessions.is_empty());
        assert_eq!(
            ended.recommended_sampling_mode,
            crate::scheduler::SamplingMode::Normal
        );
        assert!(hub_restarted.targets.lock().unwrap().is_empty());
        let hist = hub_restarted.history_events.lock().unwrap();
        assert_eq!(hist.len(), 1);
        match &hist[0] {
            GameSessionEvent::SessionEnded(rec) => {
                assert_eq!(rec.duration_secs, 100);
                assert_eq!(rec.status, SessionStatus::Ended);
            }
            other => panic!("unexpected event: {other:?}"),
        }

        let _ = std::fs::remove_dir_all(&test_dir);
    }
}
