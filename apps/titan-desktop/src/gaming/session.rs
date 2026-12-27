use super::detector::{DetectedProcessMatch, GameDetectionSnapshot};
use super::integration::{GameSessionEvent, GameSessionRecord};
use super::process::{ProcessIdentity, ProcessKey};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionStatus {
    Active,
    Ended,
    /// Game exited or its PID was reused while TITAN was offline; finalized at
    /// `last_seen_at_unix_secs` rather than inventing an end timestamp.
    RecoveredEnded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionProcessAttachment {
    pub key: ProcessKey,
    pub identity: ProcessIdentity,
    pub attached_at_unix_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameSession {
    pub session_id: String,
    pub game_id: String,
    pub display_name: String,
    pub primary_process: ProcessIdentity,
    pub attached_processes: Vec<SessionProcessAttachment>,
    pub launcher_observed: bool,
    pub started_at_unix_secs: u64,
    pub last_seen_at_unix_secs: u64,
    pub ended_at_unix_secs: Option<u64>,
    pub status: SessionStatus,
}

impl GameSession {
    pub fn duration_secs(&self, now_unix_secs: u64) -> u64 {
        let end = self.ended_at_unix_secs.unwrap_or(now_unix_secs);
        end.saturating_sub(self.started_at_unix_secs)
    }

    pub fn to_record(&self, now_unix_secs: u64) -> GameSessionRecord {
        GameSessionRecord {
            session_id: self.session_id.clone(),
            game_id: self.game_id.clone(),
            display_name: self.display_name.clone(),
            primary_process: self.primary_process.clone(),
            process_count: self.attached_processes.len(),
            launcher_observed: self.launcher_observed,
            started_at_unix_secs: self.started_at_unix_secs,
            ended_at_unix_secs: self.ended_at_unix_secs,
            duration_secs: self.duration_secs(now_unix_secs),
            status: self.status,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PersistedActiveSessions {
    pub schema_version: u32,
    pub sessions: Vec<GameSession>,
}

/// Manages active and completed game sessions with duplicate prevention and
/// restart recovery.
#[derive(Debug, Default)]
pub struct SessionTracker {
    active_by_game: HashMap<String, GameSession>,
    completed: Vec<GameSession>,
    session_counter: u64,
}

impl SessionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_sessions(&self) -> Vec<&GameSession> {
        let mut list: Vec<&GameSession> = self.active_by_game.values().collect();
        list.sort_by_key(|s| (s.started_at_unix_secs, s.session_id.clone()));
        list
    }

    pub fn primary_active_session(&self) -> Option<&GameSession> {
        self.active_by_game
            .values()
            .max_by_key(|s| (s.started_at_unix_secs, s.session_id.clone()))
    }

    pub fn completed_sessions(&self) -> &[GameSession] {
        &self.completed
    }

    pub fn export_checkpoint(&self) -> PersistedActiveSessions {
        PersistedActiveSessions {
            schema_version: 1,
            sessions: self.active_sessions().into_iter().cloned().collect(),
        }
    }

    /// Reconciles a previous checkpoint against the current validated detection
    /// snapshot on startup:
    /// - If at least one previously attached `ProcessKey` (`pid` + `start_time_ticks`)
    ///   for that `game_id` is still running, the session resumes seamlessly.
    /// - Otherwise, the orphaned session is finalized as `RecoveredEnded` at its
    ///   last-seen checkpoint timestamp (honest recovery; never fabricates `now`).
    pub fn recover_from_checkpoint(
        &mut self,
        checkpoint: PersistedActiveSessions,
        detection: &GameDetectionSnapshot,
        now_unix_secs: u64,
    ) -> Vec<GameSessionEvent> {
        let mut events = Vec::new();
        let mut live_keys_by_game: HashMap<&str, HashMap<ProcessKey, &DetectedProcessMatch>> =
            HashMap::new();

        for m in &detection.matches {
            if m.role.is_gameplay() {
                live_keys_by_game
                    .entry(m.game_id.as_str())
                    .or_default()
                    .insert(m.process_key, m);
            }
        }

        for mut prev in checkpoint.sessions {
            if prev.status != SessionStatus::Active {
                continue;
            }
            if self.active_by_game.contains_key(&prev.game_id) {
                continue;
            }

            let live_for_game = live_keys_by_game.get(prev.game_id.as_str());
            let mut surviving: Vec<SessionProcessAttachment> = Vec::new();
            if let Some(live_map) = live_for_game {
                for old_att in &prev.attached_processes {
                    if let Some(matched) = live_map.get(&old_att.key) {
                        surviving.push(SessionProcessAttachment {
                            key: matched.process_key,
                            identity: matched.process.clone(),
                            attached_at_unix_secs: old_att.attached_at_unix_secs,
                        });
                    }
                }
            }

            if !surviving.is_empty() {
                // Game is genuinely still running across TITAN's restart.
                prev.attached_processes = surviving;
                prev.last_seen_at_unix_secs = prev.last_seen_at_unix_secs.max(now_unix_secs);
                if detection.active_launcher_game_ids.contains(&prev.game_id) {
                    prev.launcher_observed = true;
                }
                self.active_by_game.insert(prev.game_id.clone(), prev);
            } else {
                // Game exited (or PID was reused) while TITAN was closed.
                let end_ts = prev.last_seen_at_unix_secs.max(prev.started_at_unix_secs);
                prev.ended_at_unix_secs = Some(end_ts);
                prev.status = SessionStatus::RecoveredEnded;
                let record = prev.to_record(end_ts);
                self.completed.push(prev);
                events.push(GameSessionEvent::SessionRecoveredEnded(record));
            }
        }

        // Apply current detection so any additional processes or newly started
        // games are immediately captured.
        events.extend(self.sync(detection, now_unix_secs));
        events
    }

    /// Reconciles active sessions with the latest `GameDetectionSnapshot`.
    /// Prevents duplicate sessions per `game_id` and keeps a session alive as
    /// long as at least one non-launcher gameplay process remains running.
    pub fn sync(
        &mut self,
        detection: &GameDetectionSnapshot,
        now_unix_secs: u64,
    ) -> Vec<GameSessionEvent> {
        let mut events = Vec::new();

        // Group currently detected gameplay processes by game_id.
        let mut live_by_game: HashMap<String, Vec<&DetectedProcessMatch>> = HashMap::new();
        for m in &detection.matches {
            if m.role.is_gameplay() {
                live_by_game.entry(m.game_id.clone()).or_default().push(m);
            }
        }

        // 1. End active sessions whose last gameplay process has exited.
        let ended_ids: Vec<String> = self
            .active_by_game
            .keys()
            .filter(|game_id| !live_by_game.contains_key(*game_id))
            .cloned()
            .collect();

        for game_id in ended_ids {
            if let Some(mut session) = self.active_by_game.remove(&game_id) {
                let end_ts = now_unix_secs.max(session.started_at_unix_secs);
                session.attached_processes.clear();
                session.last_seen_at_unix_secs = end_ts;
                session.ended_at_unix_secs = Some(end_ts);
                session.status = SessionStatus::Ended;
                let record = session.to_record(end_ts);
                self.completed.push(session);
                events.push(GameSessionEvent::SessionEnded(record));
            }
        }

        // 2. Update continuing sessions and start new ones (1 active session per game_id).
        for (game_id, matches) in live_by_game {
            let live_keys: HashSet<ProcessKey> = matches.iter().map(|m| m.process_key).collect();

            if let Some(existing) = self.active_by_game.get_mut(&game_id) {
                existing
                    .attached_processes
                    .retain(|att| live_keys.contains(&att.key));

                let existing_keys: HashSet<ProcessKey> =
                    existing.attached_processes.iter().map(|a| a.key).collect();
                for m in &matches {
                    if !existing_keys.contains(&m.process_key) {
                        existing.attached_processes.push(SessionProcessAttachment {
                            key: m.process_key,
                            identity: m.process.clone(),
                            attached_at_unix_secs: now_unix_secs,
                        });
                    }
                }

                if detection.active_launcher_game_ids.contains(&game_id) {
                    existing.launcher_observed = true;
                }
                existing.last_seen_at_unix_secs =
                    existing.last_seen_at_unix_secs.max(now_unix_secs);
            } else if let Some(first) = matches.first() {
                self.session_counter += 1;
                let session_id = format!("sess-{now_unix_secs}-{}", self.session_counter);
                let attached = matches
                    .iter()
                    .map(|m| SessionProcessAttachment {
                        key: m.process_key,
                        identity: m.process.clone(),
                        attached_at_unix_secs: now_unix_secs,
                    })
                    .collect();

                let session = GameSession {
                    session_id,
                    game_id: game_id.clone(),
                    display_name: first.display_name.clone(),
                    primary_process: first.process.clone(),
                    attached_processes: attached,
                    launcher_observed: detection.active_launcher_game_ids.contains(&game_id),
                    started_at_unix_secs: now_unix_secs,
                    last_seen_at_unix_secs: now_unix_secs,
                    ended_at_unix_secs: None,
                    status: SessionStatus::Active,
                };
                let record = session.to_record(now_unix_secs);
                self.active_by_game.insert(game_id, session);
                events.push(GameSessionEvent::SessionStarted(record));
            }
        }

        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gaming::detector::{GameDetector, MatchedProcessRole};
    use crate::gaming::library::{GameLibrary, MockPathChecker, NewGameInput};
    use crate::gaming::process::MockProcessProvider;
    use crate::gaming::profiles::GameProfile;
    use std::path::PathBuf;

    fn test_library() -> GameLibrary {
        let checker = MockPathChecker::with_paths([
            r"C:\Games\Apex\Game.exe",
            r"C:\Games\Apex\Game-Win64-Shipping.exe",
        ]);
        let mut lib = GameLibrary::new();
        lib.add_game(
            NewGameInput {
                id: Some("apex-custom".to_owned()),
                display_name: "Apex Custom".to_owned(),
                primary_executable: PathBuf::from(r"C:\Games\Apex\Game.exe"),
                related_executables: vec![PathBuf::from(r"C:\Games\Apex\Game-Win64-Shipping.exe")],
                launcher_executables: vec![PathBuf::from(r"C:\Games\Apex\Launcher.exe")],
                aliases: vec![],
                install_dir: None,
                allow_filename_fallback: false,
                profile: GameProfile::default(),
            },
            &checker,
            100,
        )
        .expect("add test game");
        lib
    }

    #[test]
    fn prevents_duplicates_across_multiple_processes_and_tracks_duration() {
        let lib = test_library();
        let detector = GameDetector::new();
        let mut tracker = SessionTracker::new();
        let t1 = 133_800_000_000_000_000;

        // 1. Primary + related executable both spawn -> 1 session, 2 attached processes.
        let det1 = detector.detect(
            &lib,
            &[
                MockProcessProvider::accessible(101, t1, r"C:\Games\Apex\Launcher.exe"),
                MockProcessProvider::accessible(102, t1 + 10, r"C:\Games\Apex\Game.exe"),
                MockProcessProvider::accessible(
                    103,
                    t1 + 20,
                    r"C:\Games\Apex\Game-Win64-Shipping.exe",
                ),
            ],
        );
        let events1 = tracker.sync(&det1, 1_000);
        assert_eq!(events1.len(), 1);
        assert!(matches!(events1[0], GameSessionEvent::SessionStarted(_)));
        assert_eq!(tracker.active_sessions().len(), 1);
        assert_eq!(tracker.active_sessions()[0].attached_processes.len(), 2);
        assert!(tracker.active_sessions()[0].launcher_observed);

        // 2. Bootstrapper (PID 102) and launcher (PID 101) exit; shipping binary (PID 103) stays.
        let det2 = detector.detect(
            &lib,
            &[MockProcessProvider::accessible(
                103,
                t1 + 20,
                r"C:\Games\Apex\Game-Win64-Shipping.exe",
            )],
        );
        let events2 = tracker.sync(&det2, 1_120);
        assert!(events2.is_empty());
        assert_eq!(tracker.active_sessions().len(), 1);
        assert_eq!(tracker.active_sessions()[0].duration_secs(1_120), 120);

        // 3. Last game process exits -> session ends with exact duration.
        let det3 = detector.detect(&lib, &[]);
        let events3 = tracker.sync(&det3, 1_300);
        assert_eq!(events3.len(), 1);
        match &events3[0] {
            GameSessionEvent::SessionEnded(rec) => {
                assert_eq!(rec.duration_secs, 300);
                assert_eq!(rec.ended_at_unix_secs, Some(1_300));
            }
            other => panic!("expected SessionEnded, got {other:?}"),
        }
        assert!(tracker.active_sessions().is_empty());
    }

    #[test]
    fn restart_recovery_resumes_running_game_and_finalizes_exited_or_reused_games() {
        let lib = test_library();
        let detector = GameDetector::new();
        let t_live = 133_800_000_000_000_000;
        let t_reused = 133_800_050_000_000_000;

        // Build checkpoint with an active session for PID 500 @ t_live.
        let mut initial_tracker = SessionTracker::new();
        let det_start = detector.detect(
            &lib,
            &[MockProcessProvider::accessible(
                500,
                t_live,
                r"C:\Games\Apex\Game.exe",
            )],
        );
        initial_tracker.sync(&det_start, 2_000);
        // Heartbeat at t=2_250
        initial_tracker.sync(&det_start, 2_250);
        let checkpoint = initial_tracker.export_checkpoint();

        // Case A: TITAN restarts at 2_300 and PID 500 @ t_live is STILL running -> resume!
        let mut resumed_tracker = SessionTracker::new();
        let events_resumed =
            resumed_tracker.recover_from_checkpoint(checkpoint.clone(), &det_start, 2_300);
        assert!(events_resumed.is_empty());
        assert_eq!(resumed_tracker.active_sessions().len(), 1);
        assert_eq!(
            resumed_tracker.active_sessions()[0].started_at_unix_secs,
            2_000
        );
        assert_eq!(
            resumed_tracker.active_sessions()[0].duration_secs(2_300),
            300
        );

        // Case B: TITAN restarts at 3_000, and PID 500 was REUSED by notepad.exe @ t_reused!
        let det_reused = detector.detect(
            &lib,
            &[MockProcessProvider::accessible(
                500,
                t_reused,
                r"C:\Windows\System32\notepad.exe",
            )],
        );
        let mut recovered_tracker = SessionTracker::new();
        let events_recovered =
            recovered_tracker.recover_from_checkpoint(checkpoint, &det_reused, 3_000);
        assert_eq!(events_recovered.len(), 1);
        match &events_recovered[0] {
            GameSessionEvent::SessionRecoveredEnded(rec) => {
                // Ended at last_seen (2_250), NOT fabricated as 3_000!
                assert_eq!(rec.ended_at_unix_secs, Some(2_250));
                assert_eq!(rec.duration_secs, 250);
                assert_eq!(rec.status, SessionStatus::RecoveredEnded);
            }
            other => panic!("expected SessionRecoveredEnded, got {other:?}"),
        }
        assert!(recovered_tracker.active_sessions().is_empty());
    }

    #[test]
    fn pid_reuse_during_live_monitoring_ends_old_session_and_starts_new_only_if_game() {
        let lib = test_library();
        let detector = GameDetector::new();
        let mut tracker = SessionTracker::new();
        let t1 = 133_800_000_000_000_000;
        let t2 = t1 + 100_000_000;

        let det1 = detector.detect(
            &lib,
            &[MockProcessProvider::accessible(
                777,
                t1,
                r"C:\Games\Apex\Game.exe",
            )],
        );
        let started = tracker.sync(&det1, 500);
        assert_eq!(started.len(), 1);

        // PID 777 is reused by an unrelated process -> session must end.
        let det2 = detector.detect(
            &lib,
            &[MockProcessProvider::accessible(
                777,
                t2,
                r"C:\Windows\System32\calc.exe",
            )],
        );
        let ended = tracker.sync(&det2, 560);
        assert_eq!(ended.len(), 1);
        assert!(matches!(ended[0], GameSessionEvent::SessionEnded(_)));
        assert!(tracker.active_sessions().is_empty());
        let _ = MatchedProcessRole::GamePrimary;
    }
}
