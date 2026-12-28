//! Play-session tracking (ticket 04): the pure state machine that turns
//! "which game process is running right now" observations into start/end
//! transitions, the JSON-backed session store (including crash recovery
//! of a half-finished session), and the pure process-to-game matcher.
//!
//! The clock is injected (`now_unix` parameters) so every transition is
//! unit-testable without sleeping.

use crate::games::{GameEntry, normalize_path_key};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

/// One play session. `ended_at_unix` is `None` while the session is open;
/// `last_seen_unix` is the heartbeat of the last observation (persisted so
/// a crashed app can close the session at a sane end time on next start).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub game_key: String,
    pub title: String,
    pub started_at_unix: i64,
    pub ended_at_unix: Option<i64>,
    pub last_seen_unix: i64,
    /// True when this record was closed during startup recovery because
    /// the previous run ended without a clean close (ticket 04 R3).
    pub recovered: bool,
}

impl SessionRecord {
    pub fn new_open(game_key: String, title: String, started_at_unix: i64) -> Self {
        Self {
            game_key,
            title,
            started_at_unix,
            ended_at_unix: None,
            last_seen_unix: started_at_unix,
            recovered: false,
        }
    }

    /// Played seconds for a closed session; `None` while still open.
    pub fn duration_secs(&self) -> Option<i64> {
        self.ended_at_unix
            .map(|end| (end - self.started_at_unix).max(0))
    }

    /// End used for display/ordering: the real end, or the last heartbeat
    /// for an open/recovered session.
    pub fn effective_end_unix(&self) -> i64 {
        self.ended_at_unix.unwrap_or(self.last_seen_unix)
    }

    fn close(&mut self, ended_at_unix: i64, recovered: bool) {
        self.ended_at_unix = Some(ended_at_unix.max(self.started_at_unix));
        self.last_seen_unix = ended_at_unix.max(self.started_at_unix);
        self.recovered = recovered;
    }
}

/// On-disk shape of the session store.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SessionStoreFile {
    version: u32,
    sessions: Vec<SessionRecord>,
    open: Option<SessionRecord>,
}

pub const SESSION_STORE_VERSION: u32 = 1;

/// Completed sessions plus at most one open (in-progress) session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionStore {
    pub sessions: Vec<SessionRecord>,
    pub open: Option<SessionRecord>,
}

impl SessionStore {
    /// Loads the store from `path`. Missing/corrupt/newer files yield an
    /// empty store (history is best-effort; losing it must never block
    /// startup).
    pub fn load(path: &Path) -> Self {
        let Ok(contents) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(file) = serde_json::from_str::<SessionStoreFile>(&contents) else {
            return Self::default();
        };
        if file.version != SESSION_STORE_VERSION {
            return Self::default();
        }
        Self {
            sessions: file.sessions,
            open: file.open,
        }
    }

    /// Persists the store (temp file + rename, parent created as needed).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let file = SessionStoreFile {
            version: SESSION_STORE_VERSION,
            sessions: self.sessions.clone(),
            open: self.open.clone(),
        };
        let contents = serde_json::to_string_pretty(&file)
            .map_err(|error| format!("could not serialize session store: {error}"))?;
        let parent = path
            .parent()
            .ok_or_else(|| "session store path has no parent directory".to_owned())?;
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create session directory {parent:?}: {error}"))?;
        let mut temp_name = path.as_os_str().to_owned();
        temp_name.push(format!(".{}.tmp", std::process::id()));
        let temp_path = std::path::PathBuf::from(temp_name);
        std::fs::write(&temp_path, contents).map_err(|error| {
            format!("could not write temporary sessions {temp_path:?}: {error}")
        })?;
        std::fs::rename(&temp_path, path)
            .map_err(|error| format!("could not replace sessions at {path:?}: {error}"))?;
        Ok(())
    }

    /// Closes a leftover open session from a previous run that ended
    /// without a clean shutdown (ticket 04 R3). The session ends at its
    /// last heartbeat and is flagged `recovered`. Returns whether a
    /// session was recovered.
    pub fn recover_open(&mut self) -> bool {
        let Some(mut open) = self.open.take() else {
            return false;
        };
        let end = open.last_seen_unix.max(open.started_at_unix);
        open.close(end, true);
        self.sessions.push(open);
        true
    }

    /// Starts tracking a new open session (replaces any stale open record;
    /// callers run [`Self::recover_open`] first at startup).
    pub fn begin(&mut self, record: SessionRecord) {
        self.open = Some(record);
    }

    /// Heartbeat for the open session (called on every observation tick
    /// while a game runs, so a crash loses at most one save interval).
    pub fn heartbeat(&mut self, now_unix: i64) {
        if let Some(open) = &mut self.open {
            open.last_seen_unix = now_unix;
        }
    }

    /// Closes the open session cleanly and moves it to the history.
    pub fn finish_open(&mut self, ended_at_unix: i64) -> Option<SessionRecord> {
        let mut open = self.open.take()?;
        open.close(ended_at_unix, false);
        self.sessions.push(open.clone());
        Some(open)
    }

    /// Total played seconds over all completed sessions of a game.
    pub fn total_secs_for(&self, game_key: &str) -> i64 {
        self.sessions
            .iter()
            .filter(|session| session.game_key == game_key)
            .filter_map(SessionRecord::duration_secs)
            .sum()
    }

    /// The most recently ended session of a game, if any.
    pub fn last_for(&self, game_key: &str) -> Option<&SessionRecord> {
        self.sessions
            .iter()
            .filter(|session| session.game_key == game_key)
            .max_by_key(|session| (session.effective_end_unix(), session.started_at_unix))
    }
}

/// A game observed as currently running (output of the matcher).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningGame {
    pub key: String,
    pub title: String,
}

/// The tracker's in-progress session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveSession {
    pub key: String,
    pub title: String,
    pub started_at_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    Started(ActiveSession),
    Ended(SessionRecord),
}

/// Pure session state machine (ticket 04 TDD): feed it the currently
/// running game (or `None`) plus the current time; it reports the
/// transitions. The caller mirrors starts/ends into the [`SessionStore`].
#[derive(Debug, Clone, Default)]
pub struct SessionTracker {
    active: Option<ActiveSession>,
}

impl SessionTracker {
    pub fn new() -> Self {
        Self { active: None }
    }

    pub fn active(&self) -> Option<&ActiveSession> {
        self.active.as_ref()
    }

    pub fn is_active(&self) -> bool {
        self.active.is_some()
    }

    /// Applies one observation. Same-game observations are continuations
    /// and produce no events.
    pub fn observe(&mut self, running: Option<RunningGame>, now_unix: i64) -> Vec<SessionEvent> {
        let mut events = Vec::new();
        let running_key = running.as_ref().map(|game| game.key.clone());

        let previous_key = self.active.as_ref().map(|active| active.key.clone());
        if previous_key.is_some() && previous_key != running_key {
            let finished = self.active.take().expect("active checked above");
            let mut record =
                SessionRecord::new_open(finished.key, finished.title, finished.started_at_unix);
            record.close(now_unix, false);
            events.push(SessionEvent::Ended(record));
        }

        if self.active.is_none() {
            if let Some(game) = running {
                let started = ActiveSession {
                    key: game.key,
                    title: game.title,
                    started_at_unix: now_unix,
                };
                self.active = Some(started.clone());
                events.push(SessionEvent::Started(started));
            }
        }

        events
    }
}

/// Minimal process view needed for matching (built by the platform layer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSnapshotInfo {
    /// Lower-cased exe file name (e.g. `coolgame.exe`).
    pub exe_name_lower: String,
    /// Lower-cased normalized full path when the platform could read it.
    pub exe_path_key: Option<String>,
}

/// Matches the running processes against the library (ticket 04 R1).
/// Strongest match wins: exact exe path (3) > exe under the game's
/// install directory (2) > exe file name only (1). Returns the best
/// candidate; ties keep library order so results are deterministic.
pub fn match_running_game(
    processes: &[ProcessSnapshotInfo],
    library: &[GameEntry],
) -> Option<RunningGame> {
    let mut best: Option<(u8, usize)> = None;
    for (index, game) in library.iter().enumerate() {
        let score = game_match_score(game, processes);
        if score == 0 {
            continue;
        }
        let better = match best {
            None => true,
            Some((best_score, _)) => score > best_score,
        };
        if better {
            best = Some((score, index));
        }
    }
    best.map(|(_, index)| {
        let game = &library[index];
        RunningGame {
            key: game.dedup_key(),
            title: game.title.clone(),
        }
    })
}

fn game_match_score(game: &GameEntry, processes: &[ProcessSnapshotInfo]) -> u8 {
    let known_names: HashSet<String> = game
        .process_names
        .iter()
        .map(|name| name.to_lowercase())
        .collect();
    if known_names.is_empty() {
        return 0;
    }
    let exe_key = game.executable_path.as_deref().map(normalize_path_key);
    let install_dir_key = game.install_dir.as_deref().map(normalize_path_key);

    let mut best = 0u8;
    for process in processes {
        if !known_names.contains(&process.exe_name_lower) {
            continue;
        }
        let score = match (&process.exe_path_key, &exe_key) {
            (Some(process_path), Some(game_exe)) if process_path == game_exe => 3,
            (Some(process_path), _) => match &install_dir_key {
                Some(dir) if process_path.starts_with(&format!("{dir}\\")) => 2,
                _ => 1,
            },
            _ => 1,
        };
        best = best.max(score);
        if best == 3 {
            break;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::{GameKind, GameSource};

    fn running(key: &str, title: &str) -> Option<RunningGame> {
        Some(RunningGame {
            key: key.to_owned(),
            title: title.to_owned(),
        })
    }

    // -- State machine --------------------------------------------------------

    #[test]
    fn tracker_starts_on_first_observation_and_ignores_continuations() {
        let mut tracker = SessionTracker::new();
        assert!(tracker.observe(None, 100).is_empty());
        assert!(!tracker.is_active());

        let events = tracker.observe(running("steam:570", "Cool Game"), 200);
        assert_eq!(events.len(), 1);
        match &events[0] {
            SessionEvent::Started(started) => {
                assert_eq!(started.key, "steam:570");
                assert_eq!(started.started_at_unix, 200);
            }
            other => panic!("expected Started, got {other:?}"),
        }

        // Continuation: same game still running at later ticks -> no events.
        assert!(
            tracker
                .observe(running("steam:570", "Cool Game"), 260)
                .is_empty()
        );
        assert!(
            tracker
                .observe(running("steam:570", "Cool Game"), 320)
                .is_empty()
        );
        assert_eq!(
            tracker.active().expect("session active").started_at_unix,
            200
        );
    }

    #[test]
    fn tracker_ends_session_when_the_game_disappears() {
        let mut tracker = SessionTracker::new();
        tracker.observe(running("steam:570", "Cool Game"), 1000);
        let events = tracker.observe(None, 4600);
        assert_eq!(events.len(), 1);
        match &events[0] {
            SessionEvent::Ended(record) => {
                assert_eq!(record.game_key, "steam:570");
                assert_eq!(record.started_at_unix, 1000);
                assert_eq!(record.ended_at_unix, Some(4600));
                assert_eq!(record.duration_secs(), Some(3600));
                assert!(!record.recovered);
            }
            other => panic!("expected Ended, got {other:?}"),
        }
        assert!(!tracker.is_active());
        // Ending again is a no-op.
        assert!(tracker.observe(None, 4700).is_empty());
    }

    #[test]
    fn tracker_switches_directly_between_games() {
        let mut tracker = SessionTracker::new();
        tracker.observe(running("steam:570", "Cool Game"), 100);
        let events = tracker.observe(running("exe:c:\\games\\other\\other.exe", "Other"), 400);
        assert_eq!(events.len(), 2);
        match (&events[0], &events[1]) {
            (SessionEvent::Ended(record), SessionEvent::Started(started)) => {
                assert_eq!(record.game_key, "steam:570");
                assert_eq!(record.duration_secs(), Some(300));
                assert_eq!(started.key, "exe:c:\\games\\other\\other.exe");
                assert_eq!(started.started_at_unix, 400);
            }
            other => panic!("expected Ended+Started, got {other:?}"),
        }
    }

    // -- Store: totals, ordering, crash recovery -------------------------------

    fn closed(key: &str, title: &str, start: i64, end: i64) -> SessionRecord {
        let mut record = SessionRecord::new_open(key.to_owned(), title.to_owned(), start);
        record.close(end, false);
        record
    }

    #[test]
    fn store_totals_sum_completed_sessions_per_game() {
        let mut store = SessionStore::default();
        store
            .sessions
            .push(closed("steam:570", "Cool Game", 0, 3600));
        store
            .sessions
            .push(closed("steam:570", "Cool Game", 10_000, 10_600));
        store.sessions.push(closed("steam:730", "Other", 0, 900));
        assert_eq!(store.total_secs_for("steam:570"), 4200);
        assert_eq!(store.total_secs_for("steam:730"), 900);
        assert_eq!(store.total_secs_for("steam:999"), 0);
    }

    #[test]
    fn store_last_for_picks_the_most_recently_ended_session() {
        let mut store = SessionStore::default();
        // Inserted out of chronological order on purpose.
        store
            .sessions
            .push(closed("steam:570", "Cool Game", 5_000, 5_600));
        store
            .sessions
            .push(closed("steam:570", "Cool Game", 1_000, 4_600));
        store.sessions.push(closed("steam:730", "Other", 0, 99_999));
        let last = store.last_for("steam:570").expect("a session exists");
        assert_eq!(last.started_at_unix, 5_000);
        assert_eq!(last.duration_secs(), Some(600));
        assert!(store.last_for("steam:404").is_none());
    }

    #[test]
    fn recover_open_closes_a_crashed_session_at_its_last_heartbeat() {
        let mut store = SessionStore::default();
        store.begin(SessionRecord::new_open(
            "steam:570".to_owned(),
            "Cool Game".to_owned(),
            10_000,
        ));
        store.heartbeat(13_600);
        // Simulated crash: a brand-new store loaded from the same data
        // recovers the still-open record on the next startup.
        let mut recovered_store = store.clone();
        assert!(recovered_store.recover_open());
        assert!(recovered_store.open.is_none());
        assert_eq!(recovered_store.sessions.len(), 1);
        let record = &recovered_store.sessions[0];
        assert_eq!(record.ended_at_unix, Some(13_600));
        assert_eq!(record.duration_secs(), Some(3600));
        assert!(record.recovered);
        // Recovering again is a harmless no-op.
        assert!(!recovered_store.recover_open());
    }

    #[test]
    fn finish_open_records_a_clean_end() {
        let mut store = SessionStore::default();
        store.begin(SessionRecord::new_open(
            "steam:570".to_owned(),
            "Cool Game".to_owned(),
            500,
        ));
        let finished = store.finish_open(800).expect("open session existed");
        assert!(!finished.recovered);
        assert_eq!(finished.duration_secs(), Some(300));
        assert!(store.open.is_none());
        assert_eq!(store.sessions.len(), 1);
        assert!(store.finish_open(900).is_none());
    }

    #[test]
    fn store_round_trips_through_json() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-sessions-test-{}-{nonce}",
            std::process::id()
        ));
        let path = dir.join("sessions.json");

        let mut store = SessionStore::default();
        store
            .sessions
            .push(closed("steam:570", "Cool Game", 100, 4600));
        store.begin(SessionRecord::new_open(
            "exe:c:\\games\\other\\other.exe".to_owned(),
            "Other".to_owned(),
            50_000,
        ));
        store.heartbeat(50_120);

        assert_eq!(
            SessionStore::load(&path),
            SessionStore::default(),
            "missing -> empty"
        );
        store.save(&path).expect("store saves");
        let loaded = SessionStore::load(&path);
        assert_eq!(loaded, store);

        // Corrupt content degrades to an empty store instead of failing.
        std::fs::write(&path, "{not json").expect("write corrupt store");
        assert_eq!(SessionStore::load(&path), SessionStore::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    // -- Process -> game matching ----------------------------------------------

    fn steam_game() -> GameEntry {
        GameEntry::steam(
            "Cool Game",
            570,
            Some("D:\\SteamLibrary\\steamapps\\common\\Cool Game".to_owned()),
            vec!["coolgame.exe".to_owned(), "coolgame_dx.exe".to_owned()],
            Some("D:\\SteamLibrary\\steamapps\\common\\Cool Game\\coolgame.exe".to_owned()),
        )
    }

    fn exe_game() -> GameEntry {
        GameEntry::from_exe(
            "Other",
            "C:\\Games\\Other\\other.exe",
            GameSource::UserFolder,
        )
    }

    fn process(exe_path: &str) -> ProcessSnapshotInfo {
        ProcessSnapshotInfo {
            exe_name_lower: crate::games::exe_file_name(exe_path).to_lowercase(),
            exe_path_key: Some(normalize_path_key(exe_path)),
        }
    }

    #[test]
    fn matcher_finds_a_running_steam_game_by_exe_name() {
        let library = vec![steam_game(), exe_game()];
        let processes = vec![
            process("C:\\Windows\\System32\\svchost.exe"),
            ProcessSnapshotInfo {
                exe_name_lower: "coolgame.exe".to_owned(),
                exe_path_key: None,
            },
        ];
        let matched = match_running_game(&processes, &library).expect("game matched");
        assert_eq!(matched.key, "steam:570");
        assert_eq!(matched.title, "Cool Game");
    }

    #[test]
    fn matcher_prefers_an_exact_path_match_over_a_name_only_match() {
        // Two games could share a helper exe name; the one whose install
        // folder actually contains the process must win.
        let mut other = exe_game();
        other.process_names = vec!["coolgame.exe".to_owned()];
        let library = vec![other, steam_game()];
        let processes = vec![process(
            "D:\\SteamLibrary\\steamapps\\common\\Cool Game\\coolgame.exe",
        )];
        let matched = match_running_game(&processes, &library).expect("game matched");
        assert_eq!(matched.key, "steam:570");
    }

    #[test]
    fn matcher_returns_none_when_no_library_game_runs() {
        let library = vec![steam_game(), exe_game()];
        let processes = vec![
            process("C:\\Windows\\explorer.exe"),
            process("C:\\Program Files\\7-Zip\\7z.exe"),
        ];
        assert!(match_running_game(&processes, &library).is_none());
        assert!(match_running_game(&[], &library).is_none());
        assert!(
            GameKind::Exe {
                path: "C:\\Games\\Other\\other.exe".to_owned()
            }
            .executable_path()
            .is_some()
        );
    }
}
