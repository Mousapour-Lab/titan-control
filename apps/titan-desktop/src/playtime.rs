//! Play-time tracking & session history (ticket 04).
//!
//! Detects running games by matching live processes against the scanned
//! library (ticket 03), records one session per continuous run (game,
//! start, end, duration), persists sessions locally as JSON and recovers
//! sessions left open by a crash on the next startup. The session state
//! machine takes an injected `now` timestamp so it is fully unit-testable
//! without a real clock.

use crate::games::Game;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One recorded play session. Timestamps are Unix seconds (UTC).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaySession {
    pub game_key: String,
    pub game_name: String,
    pub started_at_unix: i64,
    pub ended_at_unix: Option<i64>,
}

impl PlaySession {
    /// Elapsed seconds at `now_unix` (for still-running sessions the end is
    /// `now`). Never negative.
    pub fn duration_secs(&self, now_unix: i64) -> u64 {
        let end = self.ended_at_unix.unwrap_or(now_unix);
        end.saturating_sub(self.started_at_unix).max(0) as u64
    }

    pub fn is_running(&self) -> bool {
        self.ended_at_unix.is_none()
    }
}

/// A live process as seen by the detector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub name: String,
    pub path: Option<PathBuf>,
    pub pid: u32,
}

/// Session state machine. `active` holds one open session per running game;
/// `completed` holds finished (and recovered) sessions.
#[derive(Debug, Default)]
pub struct SessionTracker {
    active: HashMap<String, PlaySession>,
    completed: Vec<PlaySession>,
}

impl SessionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Seeds the tracker with previously persisted sessions. Sessions that
    /// were still open (crash recovery, R3) are closed at `now_unix`.
    pub fn load(&mut self, sessions: Vec<PlaySession>, now_unix: i64) {
        for mut session in sessions {
            if session.is_running() {
                session.ended_at_unix = Some(now_unix);
            }
            self.completed.push(session);
        }
    }

    /// Advances the state machine with the set of currently running game
    /// keys. Newly running games start a session; games that disappeared
    /// have their session ended at `now_unix`.
    pub fn poll(&mut self, running_keys: &[String], now_unix: i64) {
        let running: std::collections::HashSet<&str> =
            running_keys.iter().map(String::as_str).collect();
        // End sessions for games that are no longer running.
        let ended: Vec<String> = self
            .active
            .keys()
            .filter(|key| !running.contains(key.as_str()))
            .cloned()
            .collect();
        for key in ended {
            if let Some(mut session) = self.active.remove(&key) {
                session.ended_at_unix = Some(now_unix);
                self.completed.push(session);
            }
        }
        // Start sessions for newly running games.
        for key in running_keys {
            if !self.active.contains_key(key) {
                self.active.insert(
                    key.clone(),
                    PlaySession {
                        game_key: key.clone(),
                        game_name: key.clone(),
                        started_at_unix: now_unix,
                        ended_at_unix: None,
                    },
                );
            }
        }
    }

    /// Starts a session with a display name (used when the caller knows the
    /// game name). No-op when the game is already tracked.
    pub fn start(&mut self, game_key: &str, game_name: &str, now_unix: i64) {
        self.active
            .entry(game_key.to_owned())
            .or_insert(PlaySession {
                game_key: game_key.to_owned(),
                game_name: game_name.to_owned(),
                started_at_unix: now_unix,
                ended_at_unix: None,
            });
    }

    /// Ends the open session for a game, if any.
    pub fn end(&mut self, game_key: &str, now_unix: i64) {
        if let Some(mut session) = self.active.remove(game_key) {
            session.ended_at_unix = Some(now_unix);
            self.completed.push(session);
        }
    }

    /// All sessions (completed + still running) for one game, oldest first.
    pub fn sessions_for(&self, game_key: &str) -> Vec<&PlaySession> {
        let mut sessions: Vec<&PlaySession> = self
            .completed
            .iter()
            .filter(|session| session.game_key == game_key)
            .chain(
                self.active
                    .values()
                    .filter(|session| session.game_key == game_key),
            )
            .collect();
        sessions.sort_by_key(|session| session.started_at_unix);
        sessions
    }

    /// Total played seconds for one game (running sessions count up to
    /// `now_unix`).
    pub fn total_secs(&self, game_key: &str, now_unix: i64) -> u64 {
        self.sessions_for(game_key)
            .iter()
            .map(|session| session.duration_secs(now_unix))
            .sum()
    }

    /// The most recent session for one game, if any.
    pub fn last_session(&self, game_key: &str) -> Option<&PlaySession> {
        self.sessions_for(game_key).into_iter().last()
    }

    /// Every session (completed + running) for persistence.
    pub fn all_sessions(&self) -> Vec<PlaySession> {
        let mut all = self.completed.clone();
        all.extend(self.active.values().cloned());
        all.sort_by_key(|session| session.started_at_unix);
        all
    }

    /// Whether any game is currently running (drives Gaming sampling mode).
    pub fn any_running(&self) -> bool {
        !self.active.is_empty()
    }
}

/// Matches one live process to a library game (pure function, R1).
/// A process matches when its executable name equals the game's executable
/// name, or when its path lives under the game's install directory.
/// Returns the game's deduplication key.
pub fn match_process_to_game(process: &ProcessInfo, games: &[Game]) -> Option<String> {
    let process_exe = process.name.trim().to_ascii_lowercase();
    let process_path_norm = process
        .path
        .as_ref()
        .map(|path| crate::games::normalize_path_str(&path.to_string_lossy()));
    for game in games {
        if let Some(exe) = &game.exe_path {
            if let Some(exe_name) = exe.file_name().and_then(|name| name.to_str()) {
                if exe_name.eq_ignore_ascii_case(&process_exe) {
                    return Some(game.dedup_key());
                }
            }
            if let Some(path_norm) = &process_path_norm {
                if path_norm == &crate::games::normalize_path_str(&exe.to_string_lossy()) {
                    return Some(game.dedup_key());
                }
            }
        }
        if let Some(dir) = &game.install_dir {
            if let Some(path_norm) = &process_path_norm {
                let dir_norm = crate::games::normalize_path_str(&dir.to_string_lossy());
                if path_norm.starts_with(&dir_norm) {
                    return Some(game.dedup_key());
                }
            }
        }
    }
    None
}

/// Returns the deduplication keys of all library games that are currently
/// running, given the live process list.
pub fn running_game_keys(processes: &[ProcessInfo], games: &[Game]) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for process in processes {
        if let Some(key) = match_process_to_game(process, games) {
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    keys
}

/// Formats a duration as `2h 15m`, `45m` or `3h` (no fake precision).
pub fn format_duration(secs: u64) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{}s", secs % 60)
    }
}

/// One-line play-time summary for the Gaming page (R4).
pub fn playtime_summary(tracker: &SessionTracker, games: &[Game], now_unix: i64) -> String {
    if games.is_empty() {
        return "No games in the library yet.".to_owned();
    }
    let mut lines: Vec<String> = Vec::new();
    for game in games {
        let key = game.dedup_key();
        let total = tracker.total_secs(&key, now_unix);
        let last = tracker.last_session(&key);
        let running = tracker
            .sessions_for(&key)
            .iter()
            .any(|session| session.is_running());
        let last_text = match last {
            Some(session) => format!(
                "last session {}",
                format_duration(session.duration_secs(now_unix))
            ),
            None => "never played".to_owned(),
        };
        let state = if running { " · running" } else { "" };
        lines.push(format!(
            "{}: total {} · {}{}",
            game.name,
            format_duration(total),
            last_text,
            state
        ));
    }
    lines.join("\n")
}

// ---------------------------------------------------------------------------
// Persistence (R2: local file in the app data directory)
// ---------------------------------------------------------------------------

/// Loads persisted sessions from a JSON file. A missing or corrupt file
/// yields an empty list (history is best-effort, never a startup failure).
pub fn load_sessions(path: &Path) -> Vec<PlaySession> {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str(&contents).unwrap_or_default()
}

/// Saves sessions as pretty JSON (atomic-ish via a temp file + rename).
pub fn save_sessions(path: &Path, sessions: &[PlaySession]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create {}", parent.display()))?;
    }
    let contents =
        serde_json::to_string_pretty(sessions).context("could not serialize sessions")?;
    let temp = {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{}.tmp", std::process::id()));
        PathBuf::from(name)
    };
    std::fs::write(&temp, contents)
        .with_context(|| format!("could not write {}", temp.display()))?;
    std::fs::rename(&temp, path)
        .with_context(|| format!("could not replace {}", path.display()))?;
    Ok(())
}

/// Default location: `<app data dir>/sessions.json`.
pub fn default_sessions_path() -> Result<PathBuf> {
    Ok(crate::config::AppConfig::default_directory()?.join("sessions.json"))
}

// ---------------------------------------------------------------------------
// Process enumeration (Windows WMI; empty elsewhere)
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
struct ProcessRow {
    #[serde(rename = "Name")]
    name: Option<String>,
    #[serde(rename = "ExecutablePath")]
    executable_path: Option<String>,
    #[serde(rename = "ProcessId")]
    process_id: Option<u32>,
}

/// Lists live processes via WMI `Win32_Process`. On non-Windows platforms
/// (or when WMI is unavailable) this returns an empty list instead of
/// failing — detection simply reports "no game running".
pub fn list_processes() -> Vec<ProcessInfo> {
    #[cfg(target_os = "windows")]
    {
        let connection = match wmi::WMIConnection::new() {
            Ok(connection) => connection,
            Err(_) => return Vec::new(),
        };
        let rows: Vec<ProcessRow> = match connection
            .raw_query::<ProcessRow>("SELECT Name, ExecutablePath, ProcessId FROM Win32_Process")
        {
            Ok(rows) => rows,
            Err(_) => return Vec::new(),
        };
        rows.into_iter()
            .filter_map(|row| {
                let name = row.name.filter(|name| !name.trim().is_empty())?;
                Some(ProcessInfo {
                    name,
                    path: row.executable_path.map(PathBuf::from),
                    pid: row.process_id.unwrap_or(0),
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

    fn game(key_appid: Option<u64>, exe: Option<&str>, dir: Option<&str>) -> Game {
        Game {
            name: "Test Game".to_owned(),
            source: crate::games::GameSource::Steam,
            appid: key_appid,
            exe_path: exe.map(PathBuf::from),
            install_dir: dir.map(PathBuf::from),
        }
    }

    #[test]
    fn session_state_machine_starts_continues_and_ends() {
        let mut tracker = SessionTracker::new();
        tracker.poll(&["steam:570".to_owned()], 1000);
        assert!(tracker.any_running());
        // Still running: no new session, duration grows with `now`.
        tracker.poll(&["steam:570".to_owned()], 1600);
        assert_eq!(tracker.total_secs("steam:570", 1600), 600);
        // Game exits: session ends at 2000.
        tracker.poll(&[], 2000);
        assert!(!tracker.any_running());
        assert_eq!(tracker.total_secs("steam:570", 2000), 1000);
        let sessions = tracker.sessions_for("steam:570");
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].started_at_unix, 1000);
        assert_eq!(sessions[0].ended_at_unix, Some(2000));
    }

    #[test]
    fn totals_and_ordering_accumulate_across_sessions() {
        let mut tracker = SessionTracker::new();
        tracker.start("k", "Game", 100);
        tracker.end("k", 400);
        tracker.start("k", "Game", 1000);
        tracker.end("k", 1300);
        assert_eq!(tracker.total_secs("k", 2000), 600);
        let sessions = tracker.sessions_for("k");
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions[0].started_at_unix, 100);
        assert_eq!(sessions[1].started_at_unix, 1000);
        assert_eq!(
            tracker.last_session("k").expect("last").started_at_unix,
            1000
        );
    }

    #[test]
    fn incomplete_sessions_are_recovered_on_load() {
        let mut tracker = SessionTracker::new();
        tracker.load(
            vec![
                PlaySession {
                    game_key: "k".to_owned(),
                    game_name: "Game".to_owned(),
                    started_at_unix: 100,
                    ended_at_unix: None, // crash left this open
                },
                PlaySession {
                    game_key: "k".to_owned(),
                    game_name: "Game".to_owned(),
                    started_at_unix: 500,
                    ended_at_unix: Some(800),
                },
            ],
            2000,
        );
        let sessions = tracker.sessions_for("k");
        assert_eq!(sessions.len(), 2);
        assert!(sessions.iter().all(|session| !session.is_running()));
        // Recovered session is closed at load time.
        assert_eq!(sessions[0].ended_at_unix, Some(2000));
        assert_eq!(tracker.total_secs("k", 2000), 1900 + 300);
    }

    #[test]
    fn process_matching_uses_exe_name_and_install_dir() {
        let games = vec![
            game(Some(570), None, Some(r"D:\Steam\steamapps\common\dota 2")),
            game(None, Some(r"C:\Games\Indie\indie.exe"), None),
        ];
        // By exe name.
        let by_name = ProcessInfo {
            name: "indie.exe".to_owned(),
            path: Some(PathBuf::from(r"C:\Games\Indie\indie.exe")),
            pid: 1,
        };
        assert_eq!(
            match_process_to_game(&by_name, &games).as_deref(),
            Some("exe:c:\\games\\indie\\indie.exe")
        );
        // By install-dir prefix (Steam games have no exe path).
        let by_dir = ProcessInfo {
            name: "dota2.exe".to_owned(),
            path: Some(PathBuf::from(
                r"D:\Steam\steamapps\common\dota 2\bin\dota2.exe",
            )),
            pid: 2,
        };
        assert_eq!(
            match_process_to_game(&by_dir, &games).as_deref(),
            Some("steam:570")
        );
        // Unrelated process matches nothing.
        let other = ProcessInfo {
            name: "notepad.exe".to_owned(),
            path: Some(PathBuf::from(r"C:\Windows\notepad.exe")),
            pid: 3,
        };
        assert_eq!(match_process_to_game(&other, &games), None);
    }

    #[test]
    fn running_keys_are_deduplicated() {
        let games = vec![game(None, Some(r"C:\Games\Indie\indie.exe"), None)];
        let processes = vec![
            ProcessInfo {
                name: "indie.exe".to_owned(),
                path: Some(PathBuf::from(r"C:\Games\Indie\indie.exe")),
                pid: 1,
            },
            ProcessInfo {
                name: "indie.exe".to_owned(),
                path: Some(PathBuf::from(r"C:\Games\Indie\indie.exe")),
                pid: 2,
            },
        ];
        assert_eq!(running_game_keys(&processes, &games).len(), 1);
    }

    #[test]
    fn duration_formatting_has_no_fake_precision() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(2700), "45m");
        assert_eq!(format_duration(8100), "2h 15m");
        assert_eq!(format_duration(10800), "3h 0m");
    }

    #[test]
    fn sessions_round_trip_through_json() {
        let sessions = vec![PlaySession {
            game_key: "steam:570".to_owned(),
            game_name: "Dota 2".to_owned(),
            started_at_unix: 1000,
            ended_at_unix: Some(4600),
        }];
        let json = serde_json::to_string(&sessions).expect("serialize");
        let parsed: Vec<PlaySession> = serde_json::from_str(&json).expect("parse");
        assert_eq!(parsed, sessions);
    }
}
