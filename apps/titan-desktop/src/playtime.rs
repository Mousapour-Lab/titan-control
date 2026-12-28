//! Play-time tracking and sessions (ticket 04).
//!
//! A pure session state machine driven by an injected clock: the UI
//! polls the process table every few seconds, maps the processes to a
//! library game with [`match_running_game`], and feeds
//! [`SessionTracker::observe`]. Sessions persist in
//! `play-sessions.toml`; a session still open at startup (the previous
//! run crashed or was killed) is closed at its last-seen timestamp by
//! [`SessionTracker::recover_open_sessions`] (R3).

use crate::{
    game_library::{GameEntry, GameKind, normalize_path_key},
    processes::RunningProcess,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub const SESSIONS_FILE_NAME: &str = "play-sessions.toml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub game_id: String,
    pub game_name: String,
    /// Unix epoch seconds.
    pub started_at: i64,
    /// `None` while the session is open.
    pub ended_at: Option<i64>,
    /// Last poll that still saw the game; also the close time used for
    /// crash recovery and normal closes.
    pub last_seen_at: i64,
    /// True when this session was closed during startup recovery
    /// instead of a clean observation.
    #[serde(default)]
    pub recovered: bool,
}

impl SessionRecord {
    pub fn new(game_id: &str, game_name: &str, now: i64) -> Self {
        Self {
            game_id: game_id.to_owned(),
            game_name: game_name.to_owned(),
            started_at: now,
            ended_at: None,
            last_seen_at: now,
            recovered: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.ended_at.is_none()
    }

    /// Whole-session duration; for an open session, up to last-seen.
    pub fn duration_secs(&self) -> i64 {
        let end = self.ended_at.unwrap_or(self.last_seen_at);
        (end - self.started_at).max(0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SessionStoreData {
    #[serde(default)]
    sessions: Vec<SessionRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObserveOutcome {
    /// Nothing changed (still no game, or heartbeat handled by caller
    /// throttling). Persisting is only needed after transitions.
    Unchanged,
    /// The same game is still running; last-seen was refreshed.
    Heartbeat,
    Started {
        game_id: String,
    },
    Ended {
        game_id: String,
    },
    Switched {
        from: String,
        to: String,
    },
}

#[derive(Debug, Default)]
pub struct SessionTracker {
    sessions: Vec<SessionRecord>,
    open_index: Option<usize>,
}

impl SessionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Loads persisted sessions (empty tracker when missing/corrupt).
    pub fn load() -> Self {
        let data = sessions_path()
            .and_then(|path| crate::store::load_toml::<SessionStoreData>(&path))
            .unwrap_or_default();
        let open_index = data.sessions.iter().rposition(|session| session.is_open());
        Self {
            sessions: data.sessions,
            open_index,
        }
    }

    /// Persists all sessions. Errors are returned as text; callers log
    /// and keep running with the in-memory state.
    pub fn save(&self) -> Result<(), String> {
        let path = sessions_path()
            .ok_or_else(|| "could not determine the application data directory".to_owned())?;
        self.save_to(&path)
    }

    pub fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        let data = SessionStoreData {
            sessions: self.sessions.clone(),
        };
        crate::store::save_toml_atomic(path, &data)
    }

    /// Closes any session left open by a previous run at its
    /// last-seen time and marks it recovered (R3). Returns whether
    /// anything changed (so the caller persists the repair).
    pub fn recover_open_sessions(&mut self) -> bool {
        let mut changed = false;
        for session in &mut self.sessions {
            if session.is_open() {
                session.ended_at = Some(session.last_seen_at.max(session.started_at));
                session.recovered = true;
                changed = true;
            }
        }
        self.open_index = None;
        changed
    }

    /// Feeds one poll observation. `playing` is `(game_id, game_name)`
    /// of the detected game, or `None` when no library game runs.
    pub fn observe(&mut self, now: i64, playing: Option<(&str, &str)>) -> ObserveOutcome {
        match (self.open_index, playing) {
            (Some(index), Some((game_id, _))) if self.sessions[index].game_id == game_id => {
                self.sessions[index].last_seen_at = now;
                ObserveOutcome::Heartbeat
            }
            (Some(index), Some((game_id, game_name))) => {
                let from = self.close_open_at(index);
                self.sessions
                    .push(SessionRecord::new(game_id, game_name, now));
                self.open_index = Some(self.sessions.len() - 1);
                ObserveOutcome::Switched {
                    from,
                    to: game_id.to_owned(),
                }
            }
            (Some(index), None) => {
                let ended = self.close_open_at(index);
                ObserveOutcome::Ended { game_id: ended }
            }
            (None, Some((game_id, game_name))) => {
                self.sessions
                    .push(SessionRecord::new(game_id, game_name, now));
                self.open_index = Some(self.sessions.len() - 1);
                ObserveOutcome::Started {
                    game_id: game_id.to_owned(),
                }
            }
            (None, None) => ObserveOutcome::Unchanged,
        }
    }

    fn close_open_at(&mut self, index: usize) -> String {
        let session = &mut self.sessions[index];
        session.ended_at = Some(session.last_seen_at.max(session.started_at));
        self.open_index = None;
        session.game_id.clone()
    }

    pub fn currently_playing(&self) -> Option<&SessionRecord> {
        self.open_index.map(|index| &self.sessions[index])
    }

    pub fn sessions(&self) -> &[SessionRecord] {
        &self.sessions
    }

    /// Total seconds played per game id (open sessions count up to
    /// their last-seen time).
    pub fn totals(&self) -> BTreeMap<String, i64> {
        let mut totals: BTreeMap<String, i64> = BTreeMap::new();
        for session in &self.sessions {
            *totals.entry(session.game_id.clone()).or_insert(0) += session.duration_secs();
        }
        totals
    }

    pub fn total_secs_for(&self, game_id: &str) -> i64 {
        self.sessions
            .iter()
            .filter(|session| session.game_id == game_id)
            .map(|session| session.duration_secs())
            .sum()
    }

    /// Most recently started session for a game (open or closed).
    pub fn last_session_for(&self, game_id: &str) -> Option<&SessionRecord> {
        self.sessions
            .iter()
            .filter(|session| session.game_id == game_id)
            .max_by_key(|session| session.started_at)
    }
}

pub fn sessions_path() -> Option<PathBuf> {
    crate::store::app_data_file(SESSIONS_FILE_NAME)
}

/// One-line play-time summary for a library row, e.g.
/// `"12h 05m played · last 1h 20m"` or `"Playing now · 0h 12m this session"`.
/// Empty string when the game was never tracked.
pub fn playtime_summary(tracker: &SessionTracker, game: &GameEntry) -> String {
    let total = tracker.total_secs_for(&game.id);
    let Some(last) = tracker.last_session_for(&game.id) else {
        return String::new();
    };
    if last.is_open() {
        format!(
            "Playing now · {} this session · {} total",
            format_duration(last.duration_secs()),
            format_duration(total)
        )
    } else if total > 0 {
        format!(
            "{} played · last {}",
            format_duration(total),
            format_duration(last.duration_secs())
        )
    } else {
        format!("last session {}", format_duration(last.duration_secs()))
    }
}

/// Human-readable duration: `45s`, `12m`, `1h 05m`, `2d 3h`.
pub fn format_duration(total_secs: i64) -> String {
    let secs = total_secs.max(0);
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3_600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h {:02}m", secs / 3_600, (secs % 3_600) / 60)
    } else {
        format!("{}d {}h", secs / 86_400, (secs % 86_400) / 3_600)
    }
}

// ---------------------------------------------------------------------------
// Process -> library mapping (pure)
// ---------------------------------------------------------------------------

/// Maps the running processes to a library game (R1). Matching runs in
/// precision order: exact executable path, then known exe file name
/// (Steam install-dir candidates / standalone exe name), then any
/// executable inside the game's install directory. TITAN itself and
/// the idle/system processes are skipped.
pub fn match_running_game<'a>(
    processes: &[RunningProcess],
    library: &'a [GameEntry],
    self_exe_name: &str,
) -> Option<&'a GameEntry> {
    let self_name = self_exe_name.to_lowercase();
    let is_candidate = |process: &RunningProcess| {
        process.pid > 4 && process.exe_name != self_name && !process.exe_name.is_empty()
    };

    // Pass 1: exact normalized exe path.
    for game in library {
        let Some(exe_path) = &game.exe_path else {
            continue;
        };
        let wanted = normalize_path_key(exe_path);
        if wanted.is_empty() {
            continue;
        }
        for process in processes.iter().filter(|p| is_candidate(p)) {
            if let Some(path) = &process.exe_path {
                if normalize_path_key(path) == wanted {
                    return Some(game);
                }
            }
        }
    }

    // Pass 2: exe file name among the game's known candidates.
    for game in library {
        if game.exe_names.is_empty() {
            continue;
        }
        for process in processes.iter().filter(|p| is_candidate(p)) {
            if game
                .exe_names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&process.exe_name))
            {
                return Some(game);
            }
        }
    }

    // Pass 3: executable anywhere inside the install directory.
    for game in library {
        let Some(install_dir) = &game.install_dir else {
            continue;
        };
        if game.kind == GameKind::Shortcut {
            continue;
        }
        let dir = normalize_path_key(install_dir);
        if dir.is_empty() {
            continue;
        }
        let prefix = format!("{dir}/");
        for process in processes.iter().filter(|p| is_candidate(p)) {
            if let Some(path) = &process.exe_path {
                if normalize_path_key(path).starts_with(&prefix) {
                    return Some(game);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_library::GameEntry;

    fn steam_game(appid: u32, name: &str, install_dir: &str, exe_names: &[&str]) -> GameEntry {
        GameEntry::steam(
            appid,
            name.to_owned(),
            Some(install_dir.to_owned()),
            exe_names.iter().map(|n| n.to_string()).collect(),
        )
    }

    fn process(pid: u32, exe_name: &str, exe_path: Option<&str>) -> RunningProcess {
        RunningProcess {
            pid,
            exe_name: exe_name.to_lowercase(),
            exe_path: exe_path.map(str::to_owned),
            thread_count: 10,
        }
    }

    #[test]
    fn session_lifecycle_start_continue_end() {
        let mut tracker = SessionTracker::new();
        assert_eq!(
            tracker.observe(100, Some(("steam:730", "CS2"))),
            ObserveOutcome::Started {
                game_id: "steam:730".to_owned()
            }
        );
        assert_eq!(
            tracker.observe(160, Some(("steam:730", "CS2"))),
            ObserveOutcome::Heartbeat
        );
        let open = tracker.currently_playing().expect("session open");
        assert_eq!(open.duration_secs(), 60);
        assert_eq!(
            tracker.observe(200, None),
            ObserveOutcome::Ended {
                game_id: "steam:730".to_owned()
            }
        );
        assert!(tracker.currently_playing().is_none());
        let record = &tracker.sessions()[0];
        // Closed at last-seen (160), not at the discovery poll (200).
        assert_eq!(record.ended_at, Some(160));
        assert_eq!(record.duration_secs(), 60);
        assert!(!record.recovered);
    }

    #[test]
    fn switching_games_closes_the_previous_session() {
        let mut tracker = SessionTracker::new();
        tracker.observe(0, Some(("steam:1", "Alpha")));
        tracker.observe(300, Some(("steam:1", "Alpha")));
        assert_eq!(
            tracker.observe(310, Some(("steam:2", "Beta"))),
            ObserveOutcome::Switched {
                from: "steam:1".to_owned(),
                to: "steam:2".to_owned()
            }
        );
        assert_eq!(tracker.sessions()[0].duration_secs(), 300);
        assert_eq!(tracker.currently_playing().unwrap().game_id, "steam:2");
    }

    #[test]
    fn open_session_recovers_at_last_seen_after_a_crash() {
        let mut tracker = SessionTracker::new();
        tracker.observe(1_000, Some(("steam:730", "CS2")));
        tracker.observe(1_600, Some(("steam:730", "CS2")));
        // App dies here; the next launch recovers at last-seen, not now.
        assert!(tracker.recover_open_sessions());
        let record = &tracker.sessions()[0];
        assert_eq!(record.ended_at, Some(1_600));
        assert!(record.recovered);
        assert_eq!(record.duration_secs(), 600);
        assert!(tracker.currently_playing().is_none());
        // Recovery is idempotent.
        assert!(!tracker.recover_open_sessions());
    }

    #[test]
    fn totals_and_last_session_ordering() {
        let mut tracker = SessionTracker::new();
        for (start, end) in [(0, 100), (500, 800)] {
            tracker.observe(start, Some(("steam:1", "Alpha")));
            tracker.observe(end, Some(("steam:1", "Alpha")));
            tracker.observe(end, None);
        }
        tracker.observe(1_000, Some(("steam:2", "Beta")));
        tracker.observe(1_030, Some(("steam:2", "Beta")));
        tracker.observe(1_030, None);

        assert_eq!(tracker.total_secs_for("steam:1"), 400);
        assert_eq!(tracker.total_secs_for("steam:2"), 30);
        assert_eq!(tracker.total_secs_for("steam:missing"), 0);
        let last = tracker.last_session_for("steam:1").expect("last session");
        assert_eq!(last.started_at, 500);
        assert_eq!(last.duration_secs(), 300);
        let totals = tracker.totals();
        assert_eq!(totals["steam:1"], 400);
        assert_eq!(totals["steam:2"], 30);
    }

    #[test]
    fn summary_text_reports_totals_and_live_sessions() {
        let mut tracker = SessionTracker::new();
        let game = steam_game(730, "CS2", r"C:\Steam\cs2", &["cs2.exe"]);
        assert_eq!(playtime_summary(&tracker, &game), "");

        tracker.observe(0, Some(("steam:730", "CS2")));
        tracker.observe(3_600, Some(("steam:730", "CS2")));
        tracker.observe(3_600, None);
        assert_eq!(
            playtime_summary(&tracker, &game),
            "1h 00m played · last 1h 00m"
        );

        tracker.observe(10_000, Some(("steam:730", "CS2")));
        tracker.observe(10_600, Some(("steam:730", "CS2")));
        assert_eq!(
            playtime_summary(&tracker, &game),
            "Playing now · 10m this session · 1h 10m total"
        );
    }

    #[test]
    fn duration_formatting_table() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(60), "1m");
        assert_eq!(format_duration(754), "12m");
        assert_eq!(format_duration(3_600), "1h 00m");
        assert_eq!(format_duration(3_900), "1h 05m");
        assert_eq!(format_duration(90_000), "1d 1h");
        assert_eq!(format_duration(-10), "0s");
    }

    #[test]
    fn matches_by_exact_exe_path_first() {
        let library = vec![
            steam_game(730, "CS2", r"C:\Steam\cs2", &["cs2.exe"]),
            GameEntry::executable(
                "Indie".to_owned(),
                r"E:\Games\Indie\indie.exe".to_owned(),
                "Folder",
            ),
        ];
        let processes = vec![
            process(50, "cs2.exe", Some(r"C:\Steam\cs2\bin\cs2.exe")),
            process(51, "indie.exe", Some("e:/games/indie/INDIE.EXE")),
        ];
        // Indie matches exactly (pass 1) even though CS2's exe name also
        // appears (pass 2 would find CS2 first).
        let matched =
            match_running_game(&processes, &library, "titan-desktop.exe").expect("a game matches");
        assert_eq!(matched.id, "exe:e:/games/indie/indie.exe");
    }

    #[test]
    fn matches_steam_by_candidate_exe_name_and_by_install_dir() {
        let library = vec![steam_game(
            730,
            "CS2",
            r"C:\Steam\steamapps\common\Counter-Strike Global Offensive",
            &["cs2.exe"],
        )];
        // Known exe name, unknown path (protected process).
        let by_name = vec![process(50, "CS2.EXE", None)];
        assert_eq!(
            match_running_game(&by_name, &library, "titan-desktop.exe").map(|g| g.appid),
            Some(Some(730))
        );
        // Unknown exe name but inside the install directory.
        let by_dir = vec![process(
            51,
            "gameoverlayui64.exe",
            Some(r"C:\Steam\steamapps\common\Counter-Strike Global Offensive\gameoverlayui64.exe"),
        )];
        assert_eq!(
            match_running_game(&by_dir, &library, "titan-desktop.exe").map(|g| g.appid),
            Some(Some(730))
        );
        let unrelated = vec![process(52, "chrome.exe", Some(r"C:\Browser\chrome.exe"))];
        assert!(match_running_game(&unrelated, &library, "titan-desktop.exe").is_none());
    }

    #[test]
    fn self_and_system_processes_never_match() {
        let library = vec![GameEntry::executable(
            "Indie".to_owned(),
            r"E:\Games\Indie\titan-desktop.exe".to_owned(),
            "Folder",
        )];
        let processes = vec![
            process(
                4,
                "titan-desktop.exe",
                Some(r"E:\Games\Indie\titan-desktop.exe"),
            ),
            process(0, "indie.exe", Some(r"E:\Games\Indie\indie.exe")),
        ];
        assert!(match_running_game(&processes, &library, "titan-desktop.exe").is_none());
    }

    #[test]
    fn sessions_round_trip_through_toml() {
        let dir = std::env::temp_dir().join(format!(
            "titan-playtime-test-{}-{}",
            std::process::id(),
            crate::store::now_epoch_secs()
        ));
        let path = dir.join(SESSIONS_FILE_NAME);
        let mut tracker = SessionTracker::new();
        tracker.observe(100, Some(("steam:730", "CS2")));
        tracker.observe(460, Some(("steam:730", "CS2")));
        tracker.save_to(&path).expect("sessions save");

        let loaded: SessionStoreData = crate::store::load_toml(&path).expect("sessions load");
        assert_eq!(loaded.sessions.len(), 1);
        assert_eq!(loaded.sessions[0].ended_at, None);
        assert_eq!(loaded.sessions[0].last_seen_at, 460);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
