//! Platform adapters for the game library and process features.
//!
//! The facade functions dispatch to the Windows implementation on the
//! target platform and return empty/unavailable results elsewhere (the
//! non-Windows fallback never invents host data, mirroring the telemetry
//! provider contract in `crate::provider`).

#[cfg(target_os = "windows")]
pub mod windows;

use crate::games::GameEntry;

/// Discovers installed Steam games (`libraryfolders.vdf` +
/// `appmanifest_*.acf`). Empty on non-Windows hosts.
pub fn scan_steam_games() -> Vec<GameEntry> {
    #[cfg(target_os = "windows")]
    {
        windows::scan_steam_games()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Discovers probable games from the Windows uninstall registry.
pub fn scan_uninstall_games() -> Vec<GameEntry> {
    #[cfg(target_os = "windows")]
    {
        windows::scan_uninstall_games()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Discovers probable games from Start-menu shortcuts.
pub fn scan_start_menu_games() -> Vec<GameEntry> {
    #[cfg(target_os = "windows")]
    {
        windows::scan_start_menu_games()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Lists non-helper `.exe` files directly under the given user folders
/// (and one subdirectory level), as exe-backed games. Cross-platform:
/// it only walks directories the user explicitly selected.
pub fn scan_user_folder_games(folders: &[String]) -> Vec<GameEntry> {
    use crate::games::{GameSource, is_helper_executable, title_from_exe_path};

    let mut games = Vec::new();
    for folder in folders {
        let trimmed = folder.trim().trim_matches('"');
        if trimmed.is_empty() {
            continue;
        }
        let root = std::path::Path::new(trimmed);
        let mut exe_paths = Vec::new();
        collect_exes(root, 1, &mut exe_paths);
        exe_paths.sort();
        for path in exe_paths {
            let Some(file_name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            if is_helper_executable(&file_name) {
                continue;
            }
            let path_string = path.to_string_lossy().into_owned();
            let title = title_from_exe_path(&path_string);
            games.push(GameEntry::from_exe(
                title,
                path_string,
                GameSource::UserFolder,
            ));
        }
    }
    games
}

fn collect_exes(dir: &std::path::Path, depth: u32, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let is_exe = path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
            if is_exe {
                out.push(path);
            }
        } else if path.is_dir() && depth > 0 {
            collect_exes(&path, depth - 1, out);
        }
    }
}

/// One running process as seen by the game watcher (ticket 04) and the
/// gaming-mode features (tickets 15/18).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub parent_pid: u32,
    /// Exe file name (e.g. `coolgame.exe`).
    pub exe_name: String,
    /// Full exe path when the platform could read it.
    pub exe_path: Option<String>,
}

/// Snapshots the running processes. Empty on non-Windows hosts.
pub fn list_processes() -> Vec<ProcessInfo> {
    #[cfg(target_os = "windows")]
    {
        windows::list_processes()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Fetches a small text resource over HTTPS with a short timeout
/// (ticket 05). Returns `None` on any network/TLS failure — callers
/// degrade to cached data or an honest "unknown". Empty on non-Windows.
pub fn fetch_text_https(url: &str, timeout_ms: u32) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        windows::fetch_text_https(url, timeout_ms)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (url, timeout_ms);
        None
    }
}

/// Launches a library entry. Steam games go through the
/// `steam://rungameid/<appid>` URL, exe/shortcut games run directly with
/// the correct working directory.
pub fn launch_game(game: &GameEntry) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::launch_game(game)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = game;
        Err("launching games is only supported on Windows".to_owned())
    }
}
