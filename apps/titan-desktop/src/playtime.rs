//! Play-time tracking (ticket 04).
//!
//! A pure session state machine fed by an injected clock (epoch seconds):
//! each poll reports which library games are currently running, the tracker
//! opens/closes sessions accordingly, and an open session left behind by a
//! crash is closed on the next start. Persistence is a small JSON file in
//! the application data directory.

use crate::{
    game_library::{Game, normalize_path_key},
    processes::{ProcessInfo, normalize_exe_name},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// Library key (see [`Game::key`]).
    pub game_key: String,
    pub game_name: String,
    pub started_at: u64,
    /// `None` while the session is open.
    #[serde(default)]
    pub ended_at: Option<u64>,
    /// Last poll that still saw the game running (also the close time used
    /// when a crash-interrupted session is recovered).
    #[serde(default)]
    pub last_seen_at: u64,
    /// True when this session was closed by crash recovery, not by seeing
    /// the process exit.
    #[serde(default)]
    pub recovered: bool,
}

impl Session {
    pub fn is_open(&self) -> bool {
        self.ended_at.is_none()
    }

    /// Played seconds: until the recorded end, or until the last sighting
    /// for an open/recovered session. Never negative.
    pub fn duration_secs(&self) -> u64 {
        let end = self.ended_at.unwrap_or(self.last_seen_at);
        end.saturating_sub(self.started_at)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PlaytimeStore {
    #[serde(default)]
    pub sessions: Vec<Session>,
}

impl PlaytimeStore {
    pub fn load_from(path: &Path) -> Option<Self> {
        let text = fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let temp = {
            let mut name = path.as_os_str().to_owned();
            name.push(format!(".{}.tmp", std::process::id()));
            PathBuf::from(name)
        };
        fs::write(&temp, text)?;
        fs::rename(&temp, path)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlaySummary {
    pub total_secs: u64,
    pub last_end: Option<u64>,
    pub session_count: usize,
}

/// Tracks open sessions for the games seen in the latest poll.
#[derive(Debug, Clone, Default)]
pub struct SessionTracker {
    sessions: Vec<Session>,
    active_keys: HashSet<String>,
    dirty: bool,
}

impl SessionTracker {
    pub fn new(sessions: Vec<Session>) -> Self {
        Self {
            sessions,
            active_keys: HashSet::new(),
            dirty: false,
        }
    }

    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_saved(&mut self) {
        self.dirty = false;
    }

    /// Closes sessions left open by a previous run (R3). Their end is the
    /// last poll that saw the game, flagged via `recovered`. Returns how
    /// many sessions were closed.
    pub fn recover_incomplete(&mut self) -> usize {
        let mut recovered = 0;
        for session in &mut self.sessions {
            if session.is_open() {
                if session.last_seen_at < session.started_at {
                    session.last_seen_at = session.started_at;
                }
                session.ended_at = Some(session.last_seen_at);
                session.recovered = true;
                recovered += 1;
            }
        }
        self.active_keys.clear();
        if recovered > 0 {
            self.dirty = true;
        }
        recovered
    }

    /// Feeds one poll: `running` holds `(game_key, game_name)` pairs for
    /// the library games seen this poll. Returns true when a session was
    /// opened or closed. The clock is injected so tests are deterministic.
    pub fn observe(&mut self, running: &[(String, String)], now: u64) -> bool {
        let mut changed = false;
        let running_keys: HashSet<String> = running.iter().map(|(key, _)| key.clone()).collect();

        // Close sessions whose game disappeared in this poll. The end is
        // the last poll that still saw it (see Session::duration_secs).
        for session in &mut self.sessions {
            if session.is_open()
                && self.active_keys.contains(&session.game_key)
                && !running_keys.contains(&session.game_key)
            {
                session.ended_at = Some(session.last_seen_at.max(session.started_at));
                changed = true;
            }
        }

        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for (key, name) in running {
            names.insert(key.clone(), name.clone());
        }
        for (key, name) in &names {
            if !self.active_keys.contains(key) {
                self.sessions.push(Session {
                    game_key: key.clone(),
                    game_name: name.clone(),
                    started_at: now,
                    ended_at: None,
                    last_seen_at: now,
                    recovered: false,
                });
                changed = true;
            }
        }
        for session in &mut self.sessions {
            if session.is_open() && running_keys.contains(&session.game_key) {
                if session.last_seen_at != now {
                    session.last_seen_at = now;
                    // Heartbeat: persisted sessions must reflect progress
                    // so crash recovery keeps the played time.
                    self.dirty = true;
                }
            }
        }

        self.active_keys = running_keys;
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// Per-game totals over closed sessions plus the elapsed part of any
    /// open session (up to its last sighting).
    pub fn summaries(&self) -> HashMap<String, PlaySummary> {
        let mut summaries: HashMap<String, PlaySummary> = HashMap::new();
        for session in &self.sessions {
            let entry = summaries.entry(session.game_key.clone()).or_default();
            entry.total_secs += session.duration_secs();
            entry.session_count += 1;
            if let Some(end) = session.ended_at {
                entry.last_end = Some(entry.last_end.map_or(end, |current| current.max(end)));
            }
        }
        summaries
    }

    /// Game currently running (first key wins when several are open), with
    /// the open session start for display.
    pub fn active_session(&self) -> Option<&Session> {
        self.sessions
            .iter()
            .filter(|session| session.is_open())
            .min_by_key(|session| session.started_at)
    }

    pub fn is_running(&self, game_key: &str) -> bool {
        self.active_keys.contains(game_key)
    }
}

/// Summaries sorted by total play time (descending), then by most recent
/// end (descending) — the order a "most played" list wants.
pub fn sorted_summaries(summaries: &HashMap<String, PlaySummary>) -> Vec<(String, PlaySummary)> {
    let mut sorted: Vec<(String, PlaySummary)> = summaries
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    sorted.sort_by(|a, b| {
        b.1.total_secs
            .cmp(&a.1.total_secs)
            .then_with(|| b.1.last_end.cmp(&a.1.last_end))
            .then_with(|| a.0.cmp(&b.0))
    });
    sorted
}

/// Matches running processes against the library (pure). A game matches
/// when a process's path equals the game's executable path, or its file
/// name is one of the executable names found in the game's install folder,
/// or — for shortcut-only entries — its file stem matches the game name.
pub fn match_running_games(processes: &[ProcessInfo], games: &[Game]) -> Vec<(String, String)> {
    let mut matched: Vec<(String, String)> = Vec::new();
    for game in games {
        let game_exe_key = game.exe_path.as_ref().map(|path| normalize_path_key(path));
        let game_exe_name = game
            .exe_path
            .as_ref()
            .and_then(|path| path.file_name())
            .map(|name| name.to_string_lossy().to_lowercase());
        let stem_matches = game.exe_path.is_none() && game.exe_names.is_empty();
        let hit = processes.iter().any(|process| {
            if let (Some(game_key), Some(process_path)) = (&game_exe_key, &process.exe_path) {
                if normalize_path_key(Path::new(process_path)) == *game_key {
                    return true;
                }
            }
            let name = process.normalized_name();
            if game.exe_names.contains(&name) {
                return true;
            }
            if let Some(exe_name) = &game_exe_name {
                if &name == exe_name {
                    return true;
                }
            }
            if stem_matches {
                let process_stem = name.trim_end_matches(".exe");
                let game_stem = squash(&game.name);
                if !game_stem.is_empty()
                    && (process_stem == game_stem || process_stem.starts_with(&game_stem))
                {
                    return true;
                }
            }
            false
        });
        if hit {
            matched.push((game.key(), game.name.clone()));
        }
    }
    matched.sort_by(|a, b| a.1.cmp(&b.1));
    matched.dedup();
    matched
}

fn squash(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// `0s`, `45s`, `10m`, `1h 05m`, `2d 3h` — compact, locale-neutral.
pub fn format_duration(total_secs: u64) -> String {
    if total_secs < 60 {
        return format!("{total_secs}s");
    }
    if total_secs < 3_600 {
        return format!("{}m", total_secs / 60);
    }
    if total_secs < 86_400 {
        return format!("{}h {:02}m", total_secs / 3_600, (total_secs % 3_600) / 60);
    }
    format!(
        "{}d {}h",
        total_secs / 86_400,
        (total_secs % 86_400) / 3_600
    )
}

/// `YYYY-MM-DD HH:MM` in UTC for an epoch-seconds timestamp (no chrono
/// dependency). Dates before the epoch clamp to the epoch itself.
pub fn format_clock(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let within_day = epoch_secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}",
        within_day / 3_600,
        (within_day % 3_600) / 60
    )
}

/// Days-since-epoch to a civil date (Howard Hinnant's algorithm).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

pub fn now_epoch_secs() -> u64 {
    crate::game_library::epoch_secs(SystemTime::now())
}

/// File name used for the sessions store next to `settings.toml`.
pub fn sessions_file_name() -> &'static str {
    "sessions.json"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_library::GameSource;

    fn test_game(name: &str, exe_names: &[&str]) -> Game {
        Game {
            name: name.to_owned(),
            source: GameSource::Steam,
            steam_appid: None,
            exe_path: None,
            shortcut_path: None,
            install_dir: None,
            exe_names: exe_names.iter().map(|name| (*name).to_owned()).collect(),
        }
    }

    #[test]
    fn session_state_machine_starts_continues_and_ends() {
        let mut tracker = SessionTracker::default();
        // Poll 1: game appears.
        assert!(tracker.observe(&[("steam:1".into(), "Game One".into())], 100));
        let open = tracker.active_session().expect("session open");
        assert_eq!(open.started_at, 100);
        assert!(tracker.is_running("steam:1"));

        // Poll 2: still running, heartbeat advances last_seen, no new session.
        assert!(!tracker.observe(&[("steam:1".into(), "Game One".into())], 160));
        assert_eq!(tracker.sessions().len(), 1);
        assert_eq!(tracker.sessions()[0].last_seen_at, 160);

        // Poll 3: gone — closed at the last sighting (160), duration 60s.
        assert!(tracker.observe(&[], 200));
        assert!(tracker.active_session().is_none());
        let closed = &tracker.sessions()[0];
        assert_eq!(closed.ended_at, Some(160));
        assert_eq!(closed.duration_secs(), 60);
        assert!(!closed.recovered);
    }

    #[test]
    fn summaries_add_up_and_sort_by_total_then_recency() {
        let mut tracker = SessionTracker::default();
        // beta: one 300s session ending at 1000.
        let _ = tracker.observe(&[("beta".into(), "Beta".into())], 700);
        let _ = tracker.observe(&[("beta".into(), "Beta".into())], 1000);
        let _ = tracker.observe(&[], 1010);
        // alpha: 120s + 240s across two sessions, last end 2000.
        let _ = tracker.observe(&[("alpha".into(), "Alpha".into())], 1200);
        let _ = tracker.observe(&[("alpha".into(), "Alpha".into())], 1320);
        let _ = tracker.observe(&[], 1330);
        let _ = tracker.observe(&[("alpha".into(), "Alpha".into())], 1760);
        let _ = tracker.observe(&[("alpha".into(), "Alpha".into())], 2000);
        let _ = tracker.observe(&[], 2010);

        let summaries = tracker.summaries();
        assert_eq!(summaries["alpha"].total_secs, 360);
        assert_eq!(summaries["alpha"].session_count, 2);
        assert_eq!(summaries["alpha"].last_end, Some(2000));
        assert_eq!(summaries["beta"].total_secs, 300);

        let sorted = sorted_summaries(&summaries);
        assert_eq!(sorted[0].0, "alpha");
        assert_eq!(sorted[1].0, "beta");
    }

    #[test]
    fn incomplete_session_is_recovered_on_next_start() {
        // Previous run crashed: session still open, last seen at 500.
        let crashed = Session {
            game_key: "steam:9".into(),
            game_name: "Crashed Game".into(),
            started_at: 200,
            ended_at: None,
            last_seen_at: 500,
            recovered: false,
        };
        let mut tracker = SessionTracker::new(vec![crashed]);
        assert_eq!(tracker.recover_incomplete(), 1);
        let session = &tracker.sessions()[0];
        assert_eq!(session.ended_at, Some(500));
        assert!(session.recovered);
        assert_eq!(session.duration_secs(), 300);
        // Recovery is idempotent.
        assert_eq!(tracker.recover_incomplete(), 0);
    }

    #[test]
    fn running_processes_match_library_games_purely() {
        let steam_game = test_game("Shooter", &["shooter.exe"]);
        let local_game = Game {
            name: "quest".to_owned(),
            source: GameSource::UserFolder,
            steam_appid: None,
            exe_path: Some(PathBuf::from(r"E:\Games\quest.exe")),
            shortcut_path: None,
            install_dir: None,
            exe_names: vec!["quest.exe".to_owned()],
        };
        let games = vec![steam_game, local_game];
        let processes = vec![
            ProcessInfo::new(10, "shooter.exe"),
            ProcessInfo {
                pid: 11,
                exe_name: "QUEST.EXE".to_owned(),
                exe_path: Some(r"e:\games\.\quest.exe".to_owned()),
                thread_count: 4,
                cpu_time_secs: 1.0,
            },
            ProcessInfo::new(12, "chrome.exe"),
        ];
        let matched = match_running_games(&processes, &games);
        let names: Vec<&str> = matched.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(names, vec!["Shooter", "quest"]);
        assert!(match_running_games(&processes[2..], &games).is_empty());
        let _ = normalize_exe_name("x.exe");
    }

    #[test]
    fn duration_formatting_table() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(600), "10m");
        assert_eq!(format_duration(3_661), "1h 01m");
        assert_eq!(format_duration(90_061), "1d 1h");
    }

    #[test]
    fn clock_formatting_uses_utc_epoch_math() {
        assert_eq!(format_clock(0), "1970-01-01 00:00");
        assert_eq!(format_clock(1_700_000_000), "2023-11-14 22:13");
        assert_eq!(format_clock(86_400), "1970-01-02 00:00");
    }

    #[test]
    fn store_round_trips_through_json() {
        let nonce = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-playtime-test-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create test dir");
        let path = dir.join(sessions_file_name());
        let store = PlaytimeStore {
            sessions: vec![Session {
                game_key: "steam:730".into(),
                game_name: "Counter-Strike 2".into(),
                started_at: 100,
                ended_at: Some(4600),
                last_seen_at: 4600,
                recovered: false,
            }],
        };
        store.save_to(&path).expect("store saves");
        let loaded = PlaytimeStore::load_from(&path).expect("store loads");
        assert_eq!(loaded.sessions.len(), 1);
        assert_eq!(loaded.sessions[0].duration_secs(), 4500);
        assert!(PlaytimeStore::load_from(&dir.join("missing.json")).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
