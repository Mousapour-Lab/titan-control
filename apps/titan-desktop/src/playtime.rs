use crate::game_library::{GameEntry, normalize_path};
use crate::scheduler::SamplingMode;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A running process snapshot used for pure game detection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProcess {
    pub pid: u32,
    pub exe_name: String,
    pub exe_path: Option<PathBuf>,
}

/// A recorded play session. `ended_at == None` indicates an active or
/// crashed/incomplete session that must be recovered on the next startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaySession {
    pub game_id: String,
    pub game_name: String,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub duration_secs: u64,
    pub recovered: bool,
}

impl PlaySession {
    pub fn close_at(&mut self, ended_at: u64, recovered: bool) {
        let clamped_end = ended_at.max(self.started_at);
        self.ended_at = Some(clamped_end);
        self.duration_secs = clamped_end - self.started_at;
        self.recovered = recovered;
    }
}

/// Matches a list of running processes against the known game library.
/// Pure function: returns the first matching `GameEntry`, checking normalized
/// exe path first and falling back to exe file name inside the install dir.
pub fn detect_running_game<'a>(
    processes: &[RunningProcess],
    library: &'a [GameEntry],
) -> Option<&'a GameEntry> {
    for proc_info in processes {
        let proc_path_norm = proc_info.exe_path.as_deref().map(normalize_path);
        let proc_name_lower = proc_info.exe_name.to_ascii_lowercase();

        for game in library {
            if let (Some(p_norm), Some(g_exe)) = (&proc_path_norm, game.exe_path.as_deref()) {
                if *p_norm == normalize_path(g_exe) {
                    return Some(game);
                }
            }
            if let Some(g_exe) = game.exe_path.as_deref() {
                if let Some(g_name) = g_exe.file_name().and_then(|n| n.to_str()) {
                    if g_name.eq_ignore_ascii_case(&proc_name_lower) {
                        return Some(game);
                    }
                }
            }
            if let (Some(p_norm), Some(install_dir)) =
                (&proc_path_norm, game.install_dir.as_deref())
            {
                let dir_norm = normalize_path(install_dir);
                if !dir_norm.is_empty() && p_norm.starts_with(&dir_norm) {
                    return Some(game);
                }
            }
        }
    }
    None
}

/// Session state machine with injected unix-second timestamps.
#[derive(Debug, Default)]
pub struct PlaytimeTracker {
    sessions: Vec<PlaySession>,
    active_index: Option<usize>,
}

impl PlaytimeTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_sessions(sessions: Vec<PlaySession>) -> Self {
        let active_index = sessions.iter().position(|s| s.ended_at.is_none());
        Self {
            sessions,
            active_index,
        }
    }

    pub fn sessions(&self) -> &[PlaySession] {
        &self.sessions
    }

    pub fn active_session(&self) -> Option<&PlaySession> {
        self.active_index.and_then(|i| self.sessions.get(i))
    }

    pub fn recommended_sampling_mode(&self) -> SamplingMode {
        if self.active_index.is_some() {
            SamplingMode::Gaming
        } else {
            SamplingMode::Normal
        }
    }

    /// Closes any incomplete session left behind by a previous crash.
    /// Returns the number of recovered sessions.
    pub fn recover_incomplete_sessions(&mut self, fallback_end_ts: u64) -> usize {
        let mut count = 0;
        for session in &mut self.sessions {
            if session.ended_at.is_none() {
                session.close_at(fallback_end_ts, true);
                count += 1;
            }
        }
        self.active_index = None;
        count
    }

    /// Updates the state machine based on the currently detected game (if any)
    /// and the injected current timestamp (unix seconds).
    pub fn update(&mut self, detected_game: Option<&GameEntry>, now_ts: u64) {
        match (self.active_index, detected_game) {
            (None, Some(game)) => {
                let idx = self.sessions.len();
                self.sessions.push(PlaySession {
                    game_id: game.id.clone(),
                    game_name: game.name.clone(),
                    started_at: now_ts,
                    ended_at: None,
                    duration_secs: 0,
                    recovered: false,
                });
                self.active_index = Some(idx);
            }
            (Some(idx), Some(game)) => {
                if self.sessions[idx].game_id == game.id {
                    let clamped_now = now_ts.max(self.sessions[idx].started_at);
                    self.sessions[idx].duration_secs = clamped_now - self.sessions[idx].started_at;
                } else {
                    self.sessions[idx].close_at(now_ts, false);
                    let new_idx = self.sessions.len();
                    self.sessions.push(PlaySession {
                        game_id: game.id.clone(),
                        game_name: game.name.clone(),
                        started_at: now_ts,
                        ended_at: None,
                        duration_secs: 0,
                        recovered: false,
                    });
                    self.active_index = Some(new_idx);
                }
            }
            (Some(idx), None) => {
                self.sessions[idx].close_at(now_ts, false);
                self.active_index = None;
            }
            (None, None) => {}
        }
    }

    /// Total recorded playtime in seconds per `game_id`.
    pub fn totals_by_game(&self) -> HashMap<String, u64> {
        let mut totals = HashMap::new();
        for session in &self.sessions {
            *totals.entry(session.game_id.clone()).or_insert(0) += session.duration_secs;
        }
        totals
    }

    /// Returns the most recent session for `game_id`, ordered by `started_at`.
    pub fn last_session_for(&self, game_id: &str) -> Option<&PlaySession> {
        self.sessions
            .iter()
            .filter(|s| s.game_id == game_id)
            .max_by_key(|s| s.started_at)
    }

    /// Returns all sessions ordered newest first.
    pub fn sessions_newest_first(&self) -> Vec<&PlaySession> {
        let mut ordered: Vec<&PlaySession> = self.sessions.iter().collect();
        ordered.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        ordered
    }

    /// Serializes sessions to a JSON string (no external JSON crate required).
    pub fn to_json(&self) -> String {
        let mut out = String::from("[\n");
        for (i, s) in self.sessions.iter().enumerate() {
            if i > 0 {
                out.push_str(",\n");
            }
            let ended = match s.ended_at {
                Some(ts) => ts.to_string(),
                None => "null".to_owned(),
            };
            out.push_str(&format!(
                "  {{\"game_id\":\"{}\",\"game_name\":\"{}\",\"started_at\":{},\"ended_at\":{},\"duration_secs\":{},\"recovered\":{}}}",
                escape_json(&s.game_id),
                escape_json(&s.game_name),
                s.started_at,
                ended,
                s.duration_secs,
                s.recovered
            ));
        }
        out.push_str("\n]\n");
        out
    }

    /// Saves sessions to a JSON file atomically.
    #[allow(dead_code)]
    pub fn save_json(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, self.to_json())?;
        std::fs::rename(temp, path)
    }

    /// Loads sessions from a JSON file, returning an empty tracker if missing.
    #[allow(dead_code)]
    pub fn load_json(path: &Path) -> std::io::Result<Self> {
        if !path.exists() {
            return Ok(Self::new());
        }
        let content = std::fs::read_to_string(path)?;
        Ok(Self::from_json(&content))
    }

    /// Parses the JSON array format produced by `to_json`.
    pub fn from_json(input: &str) -> Self {
        let mut sessions = Vec::new();
        for chunk in input.split('{').skip(1) {
            let Some(obj) = chunk.split('}').next() else {
                continue;
            };
            let Some(game_id) = extract_json_string(obj, "game_id") else {
                continue;
            };
            let game_name =
                extract_json_string(obj, "game_name").unwrap_or_else(|| game_id.clone());
            let started_at = extract_json_u64(obj, "started_at").unwrap_or(0);
            let ended_at = extract_json_u64(obj, "ended_at");
            let duration_secs = extract_json_u64(obj, "duration_secs").unwrap_or(0);
            let recovered = extract_json_bool(obj, "recovered").unwrap_or(false);
            sessions.push(PlaySession {
                game_id,
                game_name,
                started_at,
                ended_at,
                duration_secs,
                recovered,
            });
        }
        Self::from_sessions(sessions)
    }
}

fn escape_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn extract_json_string(obj: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":\"");
    let start = obj.find(&needle)? + needle.len();
    let rest = &obj[start..];
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(esc) = chars.next() {
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            }
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn extract_json_u64(obj: &str, key: &str) -> Option<u64> {
    let needle = format!("\"{key}\":");
    let start = obj.find(&needle)? + needle.len();
    let rest = obj[start..].trim_start();
    if rest.starts_with("null") {
        return None;
    }
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn extract_json_bool(obj: &str, key: &str) -> Option<bool> {
    let needle = format!("\"{key}\":");
    let start = obj.find(&needle)? + needle.len();
    let rest = obj[start..].trim_start();
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

/// Formats a duration in seconds as a compact human-readable label.
pub fn format_duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{seconds}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_library::GameSource;

    fn sample_game(id: &str, name: &str, exe: Option<&str>, install: Option<&str>) -> GameEntry {
        GameEntry {
            id: id.to_owned(),
            name: name.to_owned(),
            source: GameSource::UserFolder,
            exe_path: exe.map(PathBuf::from),
            working_dir: None,
            install_dir: install.map(PathBuf::from),
        }
    }

    #[test]
    fn detects_running_game_from_process_list() {
        let library = vec![
            sample_game(
                "steam:730",
                "Counter-Strike 2",
                None,
                Some(r"D:\SteamLibrary\steamapps\common\Counter-Strike Global Offensive"),
            ),
            sample_game(
                "exe:hades",
                "Hades",
                Some(r"C:\Games\Hades\Hades.exe"),
                None,
            ),
        ];

        let procs = vec![
            RunningProcess {
                pid: 100,
                exe_name: "explorer.exe".to_owned(),
                exe_path: Some(PathBuf::from(r"C:\Windows\explorer.exe")),
            },
            RunningProcess {
                pid: 200,
                exe_name: "hades.exe".to_owned(),
                exe_path: Some(PathBuf::from(r"c:\games\hades\Hades.exe")),
            },
        ];

        let found = detect_running_game(&procs, &library).expect("should detect Hades");
        assert_eq!(found.id, "exe:hades");

        let steam_procs = vec![RunningProcess {
            pid: 300,
            exe_name: "cs2.exe".to_owned(),
            exe_path: Some(PathBuf::from(
                r"D:\SteamLibrary\steamapps\common\Counter-Strike Global Offensive\game\bin\win64\cs2.exe",
            )),
        }];
        let found_steam = detect_running_game(&steam_procs, &library).expect("should detect CS2");
        assert_eq!(found_steam.id, "steam:730");

        assert!(detect_running_game(&procs[..1], &library).is_none());
    }

    #[test]
    fn session_state_machine_handles_start_continue_end_and_scheduler_mode() {
        let game = sample_game("steam:730", "CS2", None, None);
        let mut tracker = PlaytimeTracker::new();
        assert_eq!(tracker.recommended_sampling_mode(), SamplingMode::Normal);

        tracker.update(Some(&game), 1000);
        assert_eq!(tracker.recommended_sampling_mode(), SamplingMode::Gaming);
        assert_eq!(tracker.active_session().unwrap().started_at, 1000);

        tracker.update(Some(&game), 1300);
        assert_eq!(tracker.active_session().unwrap().duration_secs, 300);

        tracker.update(None, 1600);
        assert_eq!(tracker.recommended_sampling_mode(), SamplingMode::Normal);
        assert!(tracker.active_session().is_none());
        assert_eq!(tracker.sessions()[0].duration_secs, 600);
        assert_eq!(tracker.sessions()[0].ended_at, Some(1600));
        assert!(!tracker.sessions()[0].recovered);
    }

    #[test]
    fn recovers_incomplete_sessions_after_crash() {
        let game = sample_game("steam:570", "Dota 2", None, None);
        let mut tracker = PlaytimeTracker::new();
        tracker.update(Some(&game), 2000);
        assert!(tracker.active_session().is_some());

        let json = tracker.to_json();
        let mut reloaded = PlaytimeTracker::from_json(&json);
        let recovered_count = reloaded.recover_incomplete_sessions(2900);
        assert_eq!(recovered_count, 1);
        assert!(reloaded.active_session().is_none());
        assert_eq!(reloaded.sessions()[0].ended_at, Some(2900));
        assert_eq!(reloaded.sessions()[0].duration_secs, 900);
        assert!(reloaded.sessions()[0].recovered);
    }

    #[test]
    fn totals_and_ordering_across_multiple_sessions() {
        let g1 = sample_game("g1", "Alpha", None, None);
        let g2 = sample_game("g2", "Beta", None, None);
        let mut tracker = PlaytimeTracker::new();

        tracker.update(Some(&g1), 100);
        tracker.update(None, 400); // 300s
        tracker.update(Some(&g2), 500);
        tracker.update(None, 600); // 100s
        tracker.update(Some(&g1), 1000);
        tracker.update(None, 1500); // 500s

        let totals = tracker.totals_by_game();
        assert_eq!(totals.get("g1"), Some(&800));
        assert_eq!(totals.get("g2"), Some(&100));

        let last_g1 = tracker.last_session_for("g1").unwrap();
        assert_eq!(last_g1.started_at, 1000);

        let ordered = tracker.sessions_newest_first();
        assert_eq!(ordered[0].started_at, 1000);
        assert_eq!(ordered[1].started_at, 500);
        assert_eq!(ordered[2].started_at, 100);
    }
}
