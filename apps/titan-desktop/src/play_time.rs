//! Play-time tracking and session persistence (Ticket 04).

use crate::{
    game_library::{GameEntry, normalize_path},
    scheduler::SamplingMode,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProcess {
    pub pid: u32,
    pub name: String,
    pub exe_path: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaySession {
    pub game_id: String,
    pub game_name: String,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub duration_secs: u64,
    pub recovered: bool,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct PlayTimeStore {
    pub sessions: Vec<PlaySession>,
}

impl PlayTimeStore {
    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("could not read play time store at {}", path.display()))?;
        toml::from_str(&raw)
            .with_context(|| format!("could not parse play time store at {}", path.display()))
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let contents = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, contents)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Closes any unfinished session left behind by an unexpected crash.
    pub fn recover_unfinished(&mut self, now_secs: u64) -> usize {
        let mut recovered_count = 0;
        for session in &mut self.sessions {
            if session.ended_at.is_none() {
                let end = now_secs.max(session.started_at + session.duration_secs);
                session.ended_at = Some(end);
                session.duration_secs = end.saturating_sub(session.started_at);
                session.recovered = true;
                recovered_count += 1;
            }
        }
        recovered_count
    }

    pub fn total_play_time_secs(&self, game_id: &str) -> u64 {
        self.sessions
            .iter()
            .filter(|s| s.game_id == game_id)
            .map(|s| s.duration_secs)
            .sum()
    }

    pub fn last_session(&self, game_id: &str) -> Option<&PlaySession> {
        self.sessions
            .iter()
            .filter(|s| s.game_id == game_id)
            .max_by_key(|s| s.started_at)
    }
}

/// Pure function matching running OS processes against known library games.
pub fn match_running_game<'a>(
    processes: &[RunningProcess],
    games: &'a [GameEntry],
) -> Option<&'a GameEntry> {
    for proc_info in processes {
        let proc_name_lower = proc_info.name.to_ascii_lowercase();
        let proc_exe_norm = proc_info.exe_path.as_deref().map(normalize_path);

        for game in games {
            if let (Some(game_exe), Some(running_exe)) =
                (game.executable_path.as_deref(), proc_exe_norm.as_deref())
                && normalize_path(game_exe) == running_exe
            {
                return Some(game);
            }
            if let Some(game_exe) = game.executable_path.as_deref()
                && let Some(file_name) = game_exe.file_name().and_then(|n| n.to_str())
                && file_name.eq_ignore_ascii_case(&proc_name_lower)
            {
                return Some(game);
            }
        }
    }
    None
}

/// Scheduler sampling mode helper: switch to `Gaming` while a game is running.
pub fn desired_sampling_mode(active_game: Option<&GameEntry>) -> SamplingMode {
    if active_game.is_some() {
        SamplingMode::Gaming
    } else {
        SamplingMode::Normal
    }
}

/// Session state machine driven by an injectable clock (`now_secs`).
#[derive(Debug, Default)]
pub struct SessionTracker {
    pub store: PlayTimeStore,
    active_index: Option<usize>,
}

impl SessionTracker {
    pub fn new(mut store: PlayTimeStore, startup_now_secs: u64) -> Self {
        store.recover_unfinished(startup_now_secs);
        Self {
            store,
            active_index: None,
        }
    }

    pub fn active_game_id(&self) -> Option<&str> {
        self.active_index
            .and_then(|idx| self.store.sessions.get(idx))
            .map(|s| s.game_id.as_str())
    }

    /// Updates session state for the current tick.
    pub fn tick(&mut self, running_game: Option<&GameEntry>, now_secs: u64) {
        match (self.active_index, running_game) {
            (None, Some(game)) => {
                self.store.sessions.push(PlaySession {
                    game_id: game.id.clone(),
                    game_name: game.name.clone(),
                    started_at: now_secs,
                    ended_at: None,
                    duration_secs: 0,
                    recovered: false,
                });
                self.active_index = Some(self.store.sessions.len() - 1);
            }
            (Some(idx), Some(game)) => {
                if self.store.sessions[idx].game_id == game.id {
                    let started = self.store.sessions[idx].started_at;
                    self.store.sessions[idx].duration_secs = now_secs.saturating_sub(started);
                } else {
                    self.close_active(now_secs);
                    self.tick(Some(game), now_secs);
                }
            }
            (Some(_), None) => {
                self.close_active(now_secs);
            }
            (None, None) => {}
        }
    }

    fn close_active(&mut self, now_secs: u64) {
        if let Some(idx) = self.active_index.take()
            && let Some(session) = self.store.sessions.get_mut(idx)
        {
            session.ended_at = Some(now_secs);
            session.duration_secs = now_secs.saturating_sub(session.started_at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_library::GameSource;
    use std::path::PathBuf;

    fn sample_game(id: &str, exe: &str) -> GameEntry {
        GameEntry {
            id: id.into(),
            name: format!("Game {id}"),
            source: GameSource::CustomFolder,
            steam_appid: None,
            executable_path: Some(PathBuf::from(exe)),
            install_dir: None,
        }
    }

    #[test]
    fn session_state_machine_tracks_start_continue_and_end() {
        let game = sample_game("g1", r"C:\Games\g1.exe");
        let mut tracker = SessionTracker::new(PlayTimeStore::default(), 100);

        tracker.tick(Some(&game), 100);
        assert_eq!(tracker.active_game_id(), Some("g1"));

        tracker.tick(Some(&game), 160);
        assert_eq!(tracker.store.total_play_time_secs("g1"), 60);

        tracker.tick(None, 220);
        assert_eq!(tracker.active_game_id(), None);
        assert_eq!(tracker.store.total_play_time_secs("g1"), 120);
        assert_eq!(tracker.store.last_session("g1").unwrap().ended_at, Some(220));
    }

    #[test]
    fn recovers_unfinished_sessions_after_crash() {
        let mut store = PlayTimeStore::default();
        store.sessions.push(PlaySession {
            game_id: "g1".into(),
            game_name: "Game 1".into(),
            started_at: 100,
            ended_at: None,
            duration_secs: 30,
            recovered: false,
        });

        let tracker = SessionTracker::new(store, 200);
        let session = tracker.store.last_session("g1").unwrap();
        assert_eq!(session.ended_at, Some(200));
        assert_eq!(session.duration_secs, 100);
        assert!(session.recovered);
    }

    #[test]
    fn matches_running_processes_to_known_games() {
        let games = vec![sample_game("cs2", r"C:\Games\cs2.exe")];
        let procs = vec![RunningProcess {
            pid: 42,
            name: "CS2.EXE".into(),
            exe_path: None,
        }];
        let matched = match_running_game(&procs, &games);
        assert_eq!(matched.map(|g| g.id.as_str()), Some("cs2"));
        assert_eq!(desired_sampling_mode(matched), SamplingMode::Gaming);
        assert_eq!(desired_sampling_mode(None), SamplingMode::Normal);
    }
}
