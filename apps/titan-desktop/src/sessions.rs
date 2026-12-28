//! Play-session tracking (ticket 04).
//!
//! Pure state machine over an injected clock (`now_unix` is an argument
//! everywhere, never read from the system inside the tracker), so the
//! start/continue/end/crash-recovery transitions are unit-testable
//! without sleeping or touching the OS process list.
//!
//! Crash model (R3): the active session is persisted with `ended_at =
//! None` plus `last_seen_at`, refreshed on every poll while a game runs.
//! If the app dies, the next launch loads that file and
//! [`SessionTracker::recover_open_session`] closes the session at
//! `last_seen_at` — the last moment the game was known to be running.

use crate::{
    games::{GameEntry, exe_key, normalize_path_key_str, steam_key},
    processes::{ProcessInfo, exe_file_name},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tracing::warn;

/// Stable identity for a library entry, regardless of which source the
/// entry was discovered through: Steam appid first, then exe path.
pub fn game_identity_key(game: &GameEntry) -> String {
    if let Some(appid) = game.steam_appid {
        return steam_key(appid);
    }
    if let Some(exe) = &game.exe_path {
        return exe_key(&exe.display().to_string());
    }
    game.key.clone()
}

fn game_exe_keys(game: &GameEntry) -> Vec<String> {
    let mut keys = Vec::new();
    if let Some(exe) = &game.exe_path {
        keys.push(normalize_path_key_str(&exe.display().to_string()));
    }
    for exe in &game.exe_candidates {
        keys.push(normalize_path_key_str(&exe.display().to_string()));
    }
    keys
}

fn game_exe_file_names(game: &GameEntry) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(exe) = &game.exe_path {
        names.push(exe_file_name(&exe.display().to_string()).to_ascii_lowercase());
    }
    for exe in &game.exe_candidates {
        names.push(exe_file_name(&exe.display().to_string()).to_ascii_lowercase());
    }
    names
}

/// Maps a process list to the library game that is running, if any
/// (ticket 04, R1; pure function).
///
/// An exact normalized exe-path match beats a file-name match. Name-only
/// matches are case-insensitive and use the snapshot exe name when the
/// full path could not be read. Returns a clone of the library entry.
pub fn detect_running_game(games: &[GameEntry], processes: &[ProcessInfo]) -> Option<GameEntry> {
    // Pass 1: exact paths.
    for game in games {
        let keys = game_exe_keys(game);
        if keys.is_empty() {
            continue;
        }
        for process in processes {
            if let Some(path) = &process.exe_path {
                let key = normalize_path_key_str(path);
                if keys.contains(&key) {
                    return Some(game.clone());
                }
            }
        }
    }
    // Pass 2: exe file names.
    for game in games {
        let names = game_exe_file_names(game);
        if names.is_empty() {
            continue;
        }
        for process in processes {
            let process_name = if process.name.is_empty() {
                process
                    .exe_path
                    .as_deref()
                    .map(exe_file_name)
                    .unwrap_or_default()
            } else {
                process.name.clone()
            };
            if !process_name.is_empty() && names.contains(&process_name.to_ascii_lowercase()) {
                return Some(game.clone());
            }
        }
    }
    None
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySession {
    pub game_key: String,
    pub game_name: String,
    pub started_at_unix: i64,
    #[serde(default)]
    pub ended_at_unix: Option<i64>,
    pub last_seen_at_unix: i64,
    /// True when the previous run ended without a clean close (crash or
    /// kill) and this session was closed during startup recovery.
    #[serde(default)]
    pub recovered: bool,
}

impl PlaySession {
    /// Observed duration: closed end, or last-seen for open/recovered
    /// sessions. Never negative (clock-skew guard).
    pub fn duration_secs(&self) -> i64 {
        let end = self.ended_at_unix.unwrap_or(self.last_seen_at_unix);
        (end - self.started_at_unix).max(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionTransition {
    None,
    Started(String),
    Ended(String),
    Switched { from: String, to: String },
}

/// Per-game playtime summary for the Gaming page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GamePlaySummary {
    pub total_secs: i64,
    pub session_count: usize,
    pub last_started_at_unix: Option<i64>,
    pub running: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionTracker {
    #[serde(default)]
    pub active: Option<PlaySession>,
    #[serde(default)]
    pub history: Vec<PlaySession>,
}

impl SessionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    fn finish_active(&mut self, ended_at_unix: i64) {
        if let Some(mut session) = self.active.take() {
            session.ended_at_unix = Some(ended_at_unix.max(session.started_at_unix));
            session.last_seen_at_unix = session
                .last_seen_at_unix
                .max(session.ended_at_unix.unwrap());
            self.history.push(session);
        }
    }

    fn start(&mut self, game: &GameEntry, now_unix: i64) {
        self.active = Some(PlaySession {
            game_key: game_identity_key(game),
            game_name: game.name.clone(),
            started_at_unix: now_unix,
            ended_at_unix: None,
            last_seen_at_unix: now_unix,
            recovered: false,
        });
    }

    /// Advances the state machine with one poll result. `detected` is the
    /// running game (from [`detect_running_game`]) or `None`.
    pub fn observe(&mut self, detected: Option<&GameEntry>, now_unix: i64) -> SessionTransition {
        match (&self.active, detected) {
            (None, None) => SessionTransition::None,
            (None, Some(game)) => {
                let key = game_identity_key(game);
                self.start(game, now_unix);
                SessionTransition::Started(key)
            }
            (Some(_), None) => {
                let finished_key = self
                    .active
                    .as_ref()
                    .map(|session| session.game_key.clone())
                    .unwrap_or_default();
                self.finish_active(now_unix);
                SessionTransition::Ended(finished_key)
            }
            (Some(active), Some(game)) => {
                let key = game_identity_key(game);
                if active.game_key == key {
                    if let Some(session) = self.active.as_mut() {
                        session.last_seen_at_unix = now_unix.max(session.started_at_unix);
                    }
                    SessionTransition::None
                } else {
                    let from = active.game_key.clone();
                    self.finish_active(now_unix);
                    self.start(game, now_unix);
                    SessionTransition::Switched { from, to: key }
                }
            }
        }
    }

    /// Startup recovery (R3): closes a leftover open session at its last
    /// seen time and flags it recovered. Returns whether anything was
    /// recovered (so the caller can persist the repaired state).
    pub fn recover_open_session(&mut self) -> bool {
        let Some(mut session) = self.active.take() else {
            return false;
        };
        session.ended_at_unix = Some(session.last_seen_at_unix.max(session.started_at_unix));
        session.recovered = true;
        self.history.push(session);
        true
    }

    pub fn active(&self) -> Option<&PlaySession> {
        self.active.as_ref()
    }

    pub fn is_running(&self, game_key: &str) -> bool {
        self.active
            .as_ref()
            .is_some_and(|session| session.game_key == game_key)
    }

    /// Total observed seconds for one game (history + open session).
    pub fn total_secs_for(&self, game_key: &str) -> i64 {
        let mut total: i64 = self
            .history
            .iter()
            .filter(|session| session.game_key == game_key)
            .map(PlaySession::duration_secs)
            .sum();
        if let Some(session) = self.active.as_ref() {
            if session.game_key == game_key {
                total += session.duration_secs();
            }
        }
        total
    }

    pub fn last_session_for(&self, game_key: &str) -> Option<&PlaySession> {
        self.history
            .iter()
            .chain(self.active.iter())
            .filter(|session| session.game_key == game_key)
            .max_by_key(|session| session.started_at_unix)
    }

    pub fn summary_for(&self, game_key: &str) -> GamePlaySummary {
        let count = self
            .history
            .iter()
            .filter(|session| session.game_key == game_key)
            .count()
            + usize::from(self.is_running(game_key));
        GamePlaySummary {
            total_secs: self.total_secs_for(game_key),
            session_count: count,
            last_started_at_unix: self
                .last_session_for(game_key)
                .map(|session| session.started_at_unix),
            running: self.is_running(game_key),
        }
    }
}

/// `2h 15m` / `45m` / `30s` / `0s` — compact UI duration.
pub fn format_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds:02}s")
    } else {
        format!("{seconds}s")
    }
}

// ---------------------------------------------------------------------------
// Persistence: sessions.json next to settings.toml (ticket 04, R2/R3)
// ---------------------------------------------------------------------------

pub fn sessions_path() -> Option<PathBuf> {
    crate::config::AppConfig::default_directory()
        .ok()
        .map(|dir| dir.join("sessions.json"))
}

pub fn save_sessions(path: &Path, tracker: &SessionTracker) -> Result<(), String> {
    let content =
        serde_json::to_string_pretty(tracker).map_err(|e| format!("serialize sessions: {e}"))?;
    let parent = path.parent().ok_or("sessions path has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("create sessions dir: {e}"))?;
    let temp_path = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&temp_path, content).map_err(|e| format!("write sessions: {e}"))?;
    fs::rename(&temp_path, path).map_err(|e| {
        let _ = fs::remove_file(&temp_path);
        format!("replace sessions: {e}")
    })
}

pub fn load_sessions(path: &Path) -> Option<SessionTracker> {
    let content = fs::read_to_string(path).ok()?;
    match serde_json::from_str(&content) {
        Ok(tracker) => Some(tracker),
        Err(error) => {
            warn!(%error, "sessions file unreadable; starting with an empty history");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::GameSource;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn steam_game() -> GameEntry {
        GameEntry::steam(
            730,
            "Counter-Strike 2".to_owned(),
            PathBuf::from("D:\\SteamLibrary\\cs2"),
            vec![PathBuf::from("D:\\SteamLibrary\\cs2\\cs2.exe")],
        )
    }

    fn indie_game() -> GameEntry {
        GameEntry::from_exe(
            "Indie".to_owned(),
            PathBuf::from("E:\\Indie\\indie.exe"),
            GameSource::UserFolder,
        )
    }

    fn process(pid: u32, name: &str, path: Option<&str>) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.to_owned(),
            exe_path: path.map(str::to_owned),
            thread_count: 0,
            cpu_time_100ns: 0,
            io_other_bytes: 0,
        }
    }

    #[test]
    fn detects_running_game_by_exact_path_and_by_file_name() {
        let games = vec![steam_game(), indie_game()];
        let by_path = detect_running_game(
            &games,
            &[process(10, "CS2.EXE", Some("d:/steamlibrary/CS2/cs2.exe"))],
        );
        assert_eq!(by_path.map(|g| g.name), Some("Counter-Strike 2".to_owned()));

        let by_name = detect_running_game(&games, &[process(11, "indie.exe", None)]);
        assert_eq!(by_name.map(|g| g.name), Some("Indie".to_owned()));

        let none = detect_running_game(
            &games,
            &[process(12, "chrome.exe", Some("C:\\Chrome\\chrome.exe"))],
        );
        assert!(none.is_none());
    }

    #[test]
    fn exact_path_match_beats_another_games_file_name_match() {
        // Game A's file name collides with game B's actual exe name; the
        // exact-path owner must win regardless of library order.
        let mut a = indie_game();
        a.exe_candidates = vec![PathBuf::from("E:\\Other\\shared.exe")];
        let b = GameEntry::from_exe(
            "Shared".to_owned(),
            PathBuf::from("E:\\Shared\\shared.exe"),
            GameSource::UserFolder,
        );
        let games = vec![a, b];
        let detected = detect_running_game(
            &games,
            &[process(20, "shared.exe", Some("E:\\Shared\\shared.exe"))],
        );
        assert_eq!(detected.map(|g| g.name), Some("Shared".to_owned()));
    }

    #[test]
    fn session_state_machine_start_continue_end() {
        let mut tracker = SessionTracker::new();
        let game = steam_game();
        assert_eq!(tracker.observe(None, 1_000), SessionTransition::None);
        assert_eq!(
            tracker.observe(Some(&game), 1_000),
            SessionTransition::Started("steam:730".to_owned())
        );
        assert_eq!(tracker.observe(Some(&game), 1_600), SessionTransition::None);
        assert_eq!(tracker.active().unwrap().last_seen_at_unix, 1_600);
        assert!(tracker.is_running("steam:730"));
        assert_eq!(
            tracker.observe(None, 2_000),
            SessionTransition::Ended("steam:730".to_owned())
        );
        assert!(tracker.active().is_none());
        assert_eq!(tracker.history.len(), 1);
        assert_eq!(tracker.history[0].duration_secs(), 1_000);
        assert_eq!(tracker.total_secs_for("steam:730"), 1_000);
    }

    #[test]
    fn session_switch_closes_previous_and_starts_next() {
        let mut tracker = SessionTracker::new();
        let cs = steam_game();
        let indie = indie_game();
        tracker.observe(Some(&cs), 100);
        tracker.observe(Some(&cs), 400);
        assert_eq!(
            tracker.observe(Some(&indie), 500),
            SessionTransition::Switched {
                from: "steam:730".to_owned(),
                to: "exe:e:/indie/indie.exe".to_owned(),
            }
        );
        assert_eq!(tracker.history.len(), 1);
        assert_eq!(tracker.history[0].game_key, "steam:730");
        assert_eq!(tracker.history[0].duration_secs(), 400);
        assert_eq!(tracker.active().unwrap().game_key, "exe:e:/indie/indie.exe");
        tracker.observe(None, 800);
        assert_eq!(tracker.total_secs_for("steam:730"), 400);
        assert_eq!(tracker.total_secs_for("exe:e:/indie/indie.exe"), 300);
    }

    #[test]
    fn totals_and_session_order_across_history() {
        let mut tracker = SessionTracker::new();
        let cs = steam_game();
        tracker.observe(Some(&cs), 0);
        tracker.observe(None, 600);
        tracker.observe(Some(&cs), 1_000);
        tracker.observe(None, 1_300);
        let summary = tracker.summary_for("steam:730");
        assert_eq!(summary.total_secs, 900);
        assert_eq!(summary.session_count, 2);
        assert_eq!(summary.last_started_at_unix, Some(1_000));
        assert!(!summary.running);
        assert_eq!(
            tracker
                .last_session_for("steam:730")
                .unwrap()
                .duration_secs(),
            300
        );
    }

    #[test]
    fn crash_recovery_closes_open_session_at_last_seen() {
        let mut tracker = SessionTracker::new();
        let cs = steam_game();
        tracker.observe(Some(&cs), 5_000);
        tracker.observe(Some(&cs), 6_200);
        // Simulate process death: the next launch loads this tracker.
        assert!(tracker.recover_open_session());
        assert!(tracker.active().is_none());
        assert_eq!(tracker.history.len(), 1);
        let recovered = &tracker.history[0];
        assert!(recovered.recovered);
        assert_eq!(recovered.ended_at_unix, Some(6_200));
        assert_eq!(recovered.duration_secs(), 1_200);
        // Recovering again is a no-op.
        assert!(!tracker.recover_open_session());
    }

    #[test]
    fn clock_skew_never_produces_negative_durations() {
        let mut tracker = SessionTracker::new();
        let cs = steam_game();
        tracker.observe(Some(&cs), 2_000);
        tracker.observe(None, 1_000);
        assert_eq!(tracker.history[0].duration_secs(), 0);
        assert_eq!(format_duration(-5), "0s");
    }

    #[test]
    fn open_session_counts_until_last_seen_in_totals() {
        let mut tracker = SessionTracker::new();
        let cs = steam_game();
        tracker.observe(Some(&cs), 100);
        tracker.observe(Some(&cs), 460);
        assert_eq!(tracker.total_secs_for("steam:730"), 360);
        assert!(tracker.summary_for("steam:730").running);
    }

    #[test]
    fn format_duration_table() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(60), "1m 00s");
        assert_eq!(format_duration(3_600), "1h 00m");
        assert_eq!(format_duration(8_100), "2h 15m");
    }

    #[test]
    fn sessions_persist_round_trip_and_recover_after_reload() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-sessions-test-{}-{nonce}",
            std::process::id()
        ));
        let path = dir.join("sessions.json");
        let cs = steam_game();

        let mut tracker = SessionTracker::new();
        tracker.observe(Some(&cs), 100);
        tracker.observe(None, 700);
        tracker.observe(Some(&cs), 1_000);
        tracker.observe(Some(&cs), 1_900);
        save_sessions(&path, &tracker).expect("sessions save");

        let mut loaded = load_sessions(&path).expect("sessions load");
        assert!(
            loaded.active().is_some(),
            "open session survives the reload"
        );
        assert!(loaded.recover_open_session());
        assert_eq!(loaded.total_secs_for("steam:730"), 600 + 900);
        assert!(loaded.history.iter().any(|s| s.recovered));
        let _ = fs::remove_dir_all(&dir);
    }
}
