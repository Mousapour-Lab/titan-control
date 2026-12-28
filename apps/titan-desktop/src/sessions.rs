//! Play-session recording (ticket 04).
//!
//! A *session* is one continuous stretch where a library game was
//! detected running. The tracker is a small pure state machine driven
//! by `(detected game, now)` observations with an **injected clock**
//! (unix seconds), which keeps every transition unit-testable:
//!
//! * same game still detected → the open session's `last_seen_at`
//!   advances (the heartbeat that crash recovery relies on);
//! * a different game (or none) → the open session closes at the
//!   moment of the transition observation, and a new session starts
//!   if a game is detected;
//! * app crash → the session file keeps `ended_at = None`; on the next
//!   startup [`SessionTracker::recover_interrupted`] closes it at its
//!   last heartbeat (`last_seen_at`), never at "now", so playtime is
//!   not invented for the time the app was dead.
//!
//! Persistence is one JSON file (`sessions.json` in the app-data
//! directory), written atomically (temp file + rename) whenever the
//! tracker changes. End-of-session timestamps can overstate a session
//! by at most one detection poll (the first poll after the process
//! exits); that bound is documented rather than hidden.

use crate::games::{GameEntry, normalize_path_key};
use crate::processes::ProcessInfo;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// One recorded play session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySession {
    /// [`GameEntry::key`] of the game this session belongs to.
    pub game_key: String,
    pub game_name: String,
    /// Unix seconds when the session was first observed.
    pub started_at: i64,
    /// Unix seconds when the session closed; `None` while open (or
    /// after a crash, until recovery runs).
    pub ended_at: Option<i64>,
    /// Last observation that still saw the game running.
    pub last_seen_at: i64,
    /// `"closed"` for a normal end, `"recovered"` when startup closed
    /// an interrupted session; `None` while open.
    pub end_reason: Option<String>,
}

impl PlaySession {
    pub fn is_open(&self) -> bool {
        self.ended_at.is_none()
    }

    /// Session length in seconds. Open sessions measure to `now`
    /// (clamped so a clock step backwards cannot go negative).
    pub fn duration_seconds(&self, now: i64) -> i64 {
        let end = self.ended_at.unwrap_or(now).max(self.started_at);
        (end - self.started_at).max(0)
    }
}

/// On-disk envelope: `{ "sessions": [ ... ] }`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct SessionStore {
    sessions: Vec<PlaySession>,
}

/// The session state machine plus the full recorded history.
#[derive(Debug, Default)]
pub struct SessionTracker {
    sessions: Vec<PlaySession>,
    active_index: Option<usize>,
}

impl SessionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sessions(&self) -> &[PlaySession] {
        &self.sessions
    }

    pub fn active_session(&self) -> Option<&PlaySession> {
        self.active_index.map(|index| &self.sessions[index])
    }

    pub fn active_key(&self) -> Option<&str> {
        self.active_session()
            .map(|session| session.game_key.as_str())
    }

    /// Loads history from `path`. A missing file is a fresh install
    /// (empty history, no error). A malformed file yields `Err` with a
    /// readable message — the caller logs it and starts empty rather
    /// than overwriting user history blindly.
    pub fn load_from(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::new());
        }
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("could not read {}: {error}", path.display()))?;
        if text.trim().is_empty() {
            return Ok(Self::new());
        }
        let store: SessionStore = serde_json::from_str(&text)
            .map_err(|error| format!("could not parse {}: {error}", path.display()))?;
        let mut tracker = Self {
            sessions: store.sessions,
            active_index: None,
        };
        // Re-attach to a still-open session (normal restart mid-game,
        // e.g. app updated): recovery runs separately at startup and
        // decides whether the open session is interrupted or live.
        tracker.active_index = tracker
            .sessions
            .iter()
            .position(|session| session.is_open());
        Ok(tracker)
    }

    /// Atomically writes the whole history to `path` (temp + rename,
    /// same pattern as `settings.toml`).
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let parent = path
            .parent()
            .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
        let store = SessionStore {
            sessions: self.sessions.clone(),
        };
        let text = serde_json::to_string_pretty(&store)
            .map_err(|error| format!("could not serialize sessions: {error}"))?;
        let temp_path = {
            let mut name = path.as_os_str().to_owned();
            name.push(format!(".{}.tmp", std::process::id()));
            std::path::PathBuf::from(name)
        };
        std::fs::write(&temp_path, text)
            .map_err(|error| format!("could not write {}: {error}", temp_path.display()))?;
        std::fs::rename(&temp_path, path)
            .map_err(|error| format!("could not replace {}: {error}", path.display()))?;
        Ok(())
    }

    /// Startup recovery (R3): closes every still-open session at its
    /// last heartbeat and marks it `"recovered"`. Returns how many
    /// sessions were closed. Sessions already ended are untouched.
    pub fn recover_interrupted(&mut self) -> usize {
        let mut recovered = 0;
        for session in &mut self.sessions {
            if session.is_open() {
                session.ended_at = Some(session.last_seen_at.max(session.started_at));
                session.end_reason = Some("recovered".to_owned());
                recovered += 1;
            }
        }
        if recovered > 0 {
            self.active_index = None;
        }
        recovered
    }

    /// Feeds one detection observation into the state machine.
    /// `detected` is `(game_key, game_name)` of the currently running
    /// game, or `None`. Returns `true` when the tracker changed (the
    /// caller should persist).
    pub fn observe(&mut self, detected: Option<&(String, String)>, now: i64) -> bool {
        let active_key = self.active_key().map(str::to_owned);
        match (active_key.as_deref(), detected) {
            (Some(active), Some((key, _))) if active == key => {
                // Same game still running: heartbeat only.
                let index = self.active_index.expect("active key implies index");
                let session = &mut self.sessions[index];
                if session.last_seen_at == now {
                    false
                } else {
                    session.last_seen_at = now.max(session.started_at);
                    true
                }
            }
            (Some(_), _) | (None, Some(_)) => {
                // Transition: close the old session at `now` (first
                // observation after exit — at most one poll late),
                // then open a new one for the detected game, if any.
                if let Some(index) = self.active_index.take() {
                    let session = &mut self.sessions[index];
                    session.ended_at = Some(now.max(session.started_at));
                    session.end_reason = Some("closed".to_owned());
                }
                if let Some((key, name)) = detected {
                    self.sessions.push(PlaySession {
                        game_key: key.clone(),
                        game_name: name.clone(),
                        started_at: now,
                        ended_at: None,
                        last_seen_at: now,
                        end_reason: None,
                    });
                    self.active_index = Some(self.sessions.len() - 1);
                }
                true
            }
            (None, None) => false,
        }
    }

    /// Total recorded seconds for one game, including the open session
    /// measured to its last heartbeat. `now` is only used as an upper
    /// clamp for ended sessions' sanity; open sessions never count
    /// beyond `last_seen_at` here (the UI adds live elapsed time for
    /// the *current* session separately via [`Self::active_session`]).
    pub fn total_seconds_for(&self, game_key: &str) -> i64 {
        self.sessions
            .iter()
            .filter(|session| session.game_key == game_key)
            .map(|session| {
                let end = session
                    .ended_at
                    .unwrap_or(session.last_seen_at)
                    .max(session.started_at);
                (end - session.started_at).max(0)
            })
            .sum()
    }

    /// The most recent session for a game (by start time), if any.
    pub fn last_session_for(&self, game_key: &str) -> Option<&PlaySession> {
        self.sessions
            .iter()
            .filter(|session| session.game_key == game_key)
            .max_by_key(|session| session.started_at)
    }

    /// All sessions for one game, oldest first.
    pub fn sessions_for(&self, game_key: &str) -> Vec<&PlaySession> {
        let mut mine: Vec<&PlaySession> = self
            .sessions
            .iter()
            .filter(|session| session.game_key == game_key)
            .collect();
        mine.sort_by_key(|session| session.started_at);
        mine
    }
}

/// Maps the running process list onto the library: returns the library
/// index of the game that is currently running, if any (R1). Matching
/// is case-insensitive and tries, per library entry, in order:
///
/// 1. the process path lives inside the game's install folder
///    (robust for Steam games whose launcher exe name varies);
/// 2. the process path equals the game's known exe;
/// 3. the process exe file name equals the game's exe file name.
/// True when one process belongs to one library game (install-folder
/// containment, exact exe path, or exe file-name equality — see
/// [`match_running_game`]).
pub fn process_matches_game(process: &ProcessInfo, game: &GameEntry) -> bool {
    if let (Some(process_path), Some(install_dir)) = (&process.exe_path, &game.install_dir) {
        let install = normalize_path_key(install_dir);
        let process_key = normalize_path_key(process_path);
        if process_key == install || process_key.starts_with(&format!("{install}/")) {
            return true;
        }
    }
    if let (Some(process_path), Some(exe)) = (&process.exe_path, &game.exe_path) {
        if normalize_path_key(process_path) == normalize_path_key(exe) {
            return true;
        }
    }
    if let Some(exe_file_name) = game.exe_path.as_ref().and_then(|exe| {
        exe.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    }) {
        if process.name.to_lowercase() == exe_file_name {
            return true;
        }
    }
    false
}

pub fn match_running_game(processes: &[ProcessInfo], library: &[GameEntry]) -> Option<usize> {
    library
        .iter()
        .position(|game| processes.iter().any(|p| process_matches_game(p, game)))
}

/// Human duration: `45m`, `2h 05m`, `3d 04h`. Zero is `0m`.
pub fn format_duration(total_seconds: i64) -> String {
    let total = total_seconds.max(0);
    let days = total / 86_400;
    let hours = (total % 86_400) / 3_600;
    let minutes = (total % 3_600) / 60;
    if days > 0 {
        format!("{days}d {hours:02}h")
    } else if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else {
        format!("{minutes}m")
    }
}

/// Formats unix seconds as `YYYY-MM-DD HH:MM` (UTC) without a date
/// crate — Howard Hinnant's civil-from-days algorithm. Used only for
/// display (ticket 04 R4 "last session"); storage stays unix seconds.
pub fn format_unix_datetime(unix_seconds: i64) -> String {
    let days = unix_seconds.div_euclid(86_400);
    let secs_of_day = unix_seconds.rem_euclid(86_400);
    let (hour, minute) = (secs_of_day / 3_600, (secs_of_day % 3_600) / 60);

    // Civil from days (epoch 1970-01-01), algorithm per H. Hinnant.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::GameSource;
    use std::path::PathBuf;

    fn proc(pid: u32, name: &str, path: Option<&str>) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.to_owned(),
            exe_path: path.map(PathBuf::from),
            thread_count: 10,
            cpu_percent: 0.0,
            exe_key: name.to_lowercase(),
        }
    }

    fn game(name: &str, exe: Option<&str>, install: Option<&str>) -> GameEntry {
        GameEntry {
            name: name.to_owned(),
            appid: None,
            exe_path: exe.map(PathBuf::from),
            install_dir: install.map(PathBuf::from),
            source: GameSource::UserFolder,
        }
    }

    #[test]
    fn state_machine_starts_continues_and_ends() {
        let mut tracker = SessionTracker::new();
        let dota = ("steam:570".to_owned(), "Dota 2".to_owned());

        // Idle, nothing detected: no change.
        assert!(!tracker.observe(None, 1_000));
        // Game appears.
        assert!(tracker.observe(Some(&dota), 1_000));
        assert_eq!(tracker.active_key(), Some("steam:570"));
        assert_eq!(tracker.sessions().len(), 1);
        // Still running: heartbeat advances last_seen only.
        assert!(tracker.observe(Some(&dota), 1_060));
        let active = tracker.active_session().expect("open session");
        assert_eq!(active.started_at, 1_000);
        assert_eq!(active.last_seen_at, 1_060);
        assert!(active.is_open());
        // Same timestamp again: no change.
        assert!(!tracker.observe(Some(&dota), 1_060));
        // Game exits: session closes at the transition observation.
        assert!(tracker.observe(None, 1_120));
        assert!(tracker.active_session().is_none());
        let closed = &tracker.sessions()[0];
        assert_eq!(closed.ended_at, Some(1_120));
        assert_eq!(closed.end_reason.as_deref(), Some("closed"));
        assert_eq!(closed.duration_seconds(9_999), 120);
    }

    #[test]
    fn switching_games_closes_old_and_opens_new() {
        let mut tracker = SessionTracker::new();
        let a = ("exe:c:/games/a.exe".to_owned(), "A".to_owned());
        let b = ("exe:c:/games/b.exe".to_owned(), "B".to_owned());
        tracker.observe(Some(&a), 100);
        tracker.observe(Some(&b), 250);
        assert_eq!(tracker.sessions().len(), 2);
        assert_eq!(tracker.sessions()[0].ended_at, Some(250));
        assert_eq!(tracker.active_key(), Some("exe:c:/games/b.exe"));
        assert_eq!(tracker.total_seconds_for("exe:c:/games/a.exe"), 150);
    }

    #[test]
    fn interrupted_session_recovers_at_last_heartbeat_not_now() {
        let mut tracker = SessionTracker::new();
        let a = ("steam:570".to_owned(), "Dota 2".to_owned());
        tracker.observe(Some(&a), 1_000);
        tracker.observe(Some(&a), 1_900);
        // Simulated crash: startup happens much later; recovery must
        // close at 1_900 (last heartbeat), documenting 900 s played —
        // never crediting the dead time.
        assert_eq!(tracker.recover_interrupted(), 1);
        let session = &tracker.sessions()[0];
        assert_eq!(session.ended_at, Some(1_900));
        assert_eq!(session.end_reason.as_deref(), Some("recovered"));
        assert_eq!(session.duration_seconds(500_000), 900);
        // Second recovery is a no-op.
        assert_eq!(tracker.recover_interrupted(), 0);
    }

    #[test]
    fn totals_sum_and_last_session_wins_by_start_time() {
        let mut tracker = SessionTracker::new();
        let a = ("steam:570".to_owned(), "Dota 2".to_owned());
        tracker.observe(Some(&a), 0);
        tracker.observe(None, 600); // 10 min
        tracker.observe(Some(&a), 10_000);
        tracker.observe(None, 10_300); // 5 min
        assert_eq!(tracker.total_seconds_for("steam:570"), 900);
        let last = tracker.last_session_for("steam:570").expect("sessions");
        assert_eq!(last.started_at, 10_000);
        assert_eq!(tracker.sessions_for("steam:570").len(), 2);
        assert_eq!(tracker.total_seconds_for("steam:730"), 0);
        assert!(tracker.last_session_for("steam:730").is_none());
    }

    #[test]
    fn sessions_round_trip_through_json_file() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-sessions-test-{}-{nonce}",
            std::process::id()
        ));
        let path = dir.join("sessions.json");

        let mut tracker = SessionTracker::new();
        let a = ("steam:570".to_owned(), "Dota 2".to_owned());
        tracker.observe(Some(&a), 1_000);
        tracker.observe(None, 1_600);
        tracker.save_to(&path).expect("save sessions");

        let loaded = SessionTracker::load_from(&path).expect("load sessions");
        assert_eq!(loaded.sessions(), tracker.sessions());
        assert_eq!(loaded.total_seconds_for("steam:570"), 600);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_session_file_loads_as_empty_history() {
        let path = std::env::temp_dir().join("titan-definitely-not-there-42.json");
        let tracker = SessionTracker::load_from(&path).expect("missing file is fresh history");
        assert!(tracker.sessions().is_empty());
    }

    #[test]
    fn matching_by_exe_name_and_full_path() {
        let library = vec![
            game(
                "Dota 2",
                Some(r"D:\Steam\common\dota 2 beta\dota2.exe"),
                Some(r"D:\Steam\common\dota 2 beta"),
            ),
            game(
                "Cool Game",
                Some(r"C:\Games\Cool\coolgame.exe"),
                Some(r"C:\Games\Cool"),
            ),
        ];
        // By exe file name (path unreadable e.g. protected process).
        let processes = vec![proc(7, "DOTA2.EXE", None)];
        assert_eq!(match_running_game(&processes, &library), Some(0));
        // By install-folder containment (generic launcher stub exe name).
        let processes = vec![proc(
            8,
            "launcher.exe",
            Some(r"D:\Steam\common\dota 2 beta\bin\launcher.exe"),
        )];
        assert_eq!(match_running_game(&processes, &library), Some(0));
        // By exact exe path for the second game.
        let processes = vec![proc(9, "coolgame.exe", Some(r"C:\Games\Cool\coolgame.exe"))];
        assert_eq!(match_running_game(&processes, &library), Some(1));
        // Unrelated processes only.
        let processes = vec![proc(10, "chrome.exe", Some(r"C:\Browser\chrome.exe"))];
        assert_eq!(match_running_game(&processes, &library), None);
        assert_eq!(match_running_game(&[], &library), None);
        assert_eq!(match_running_game(&processes, &[]), None);
    }

    #[test]
    fn duration_and_datetime_formatting() {
        assert_eq!(format_duration(0), "0m");
        assert_eq!(format_duration(45 * 60), "45m");
        assert_eq!(format_duration(2 * 3_600 + 5 * 60), "2h 05m");
        assert_eq!(format_duration(3 * 86_400 + 4 * 3_600), "3d 04h");
        assert_eq!(format_duration(-90), "0m");

        assert_eq!(format_unix_datetime(0), "1970-01-01 00:00");
        // 2026-01-01 00:00 UTC = 1767225600; + 90 minutes.
        assert_eq!(
            format_unix_datetime(1_767_225_600 + 5_400),
            "2026-01-01 01:30"
        );
        // Leap day: 2024-02-29 12:00 UTC = 1709208000.
        assert_eq!(format_unix_datetime(1_709_208_000), "2024-02-29 12:00");
    }
}
