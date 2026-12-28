//! Game library discovery, deduplication, caching, and launching (Ticket 03).

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameSource {
    Steam,
    WindowsUninstall,
    StartMenu,
    CustomFolder,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: String,
    pub name: String,
    pub source: GameSource,
    pub steam_appid: Option<String>,
    pub executable_path: Option<PathBuf>,
    pub install_dir: Option<PathBuf>,
}

impl GameEntry {
    pub fn dedup_key(&self) -> String {
        if let Some(appid) = self.steam_appid.as_deref() {
            let trimmed = appid.trim();
            if !trimmed.is_empty() {
                return format!("steam:{trimmed}");
            }
        }
        if let Some(exe) = self.executable_path.as_deref() {
            return format!("exe:{}", normalize_path(exe));
        }
        format!("name:{}", self.name.trim().to_ascii_lowercase())
    }
}

/// Normalizes a path string for reliable cross-platform deduplication.
pub fn normalize_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let collapsed = raw
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    collapsed.to_ascii_lowercase()
}

/// Removes duplicate games keyed by Steam appid or normalized executable path.
pub fn deduplicate_games(entries: Vec<GameEntry>) -> Vec<GameEntry> {
    let mut seen = HashSet::new();
    let mut unique = Vec::new();
    for entry in entries {
        if seen.insert(entry.dedup_key()) {
            unique.push(entry);
        }
    }
    unique
}

/// Builds a validated `steam://rungameid/<appid>` URL.
pub fn steam_launch_url(appid: &str) -> Option<String> {
    let trimmed = appid.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!("steam://rungameid/{trimmed}"))
}

/// Extracts quoted key-value pairs from a Valve VDF/ACF line like `"name"  "Counter-Strike 2"`.
fn parse_vdf_kv_line(line: &str) -> Option<(String, String)> {
    let mut parts = Vec::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            let mut value = String::new();
            let mut escaped = false;
            for inner in chars.by_ref() {
                if escaped {
                    value.push(inner);
                    escaped = false;
                } else if inner == '\\' {
                    escaped = true;
                } else if inner == '"' {
                    break;
                } else {
                    value.push(inner);
                }
            }
            parts.push(value);
            if parts.len() == 2 {
                return Some((parts.remove(0), parts.remove(0)));
            }
        }
    }
    None
}

/// Parses Steam `libraryfolders.vdf` content into library root paths.
pub fn parse_library_folders_vdf(content: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for line in content.lines() {
        if let Some((key, value)) = parse_vdf_kv_line(line)
            && key.eq_ignore_ascii_case("path")
        {
            let cleaned = value.replace("\\\\", "\\");
            let candidate = PathBuf::from(&cleaned);
            let norm = normalize_path(&candidate);
            if !norm.is_empty() && seen.insert(norm) {
                paths.push(candidate);
            }
        }
    }
    paths
}

/// Parses a Steam `appmanifest_<appid>.acf` file into a [`GameEntry`].
pub fn parse_app_manifest_acf(content: &str, library_path: &Path) -> Option<GameEntry> {
    let mut appid = None;
    let mut name = None;
    let mut installdir = None;

    for line in content.lines() {
        if let Some((key, value)) = parse_vdf_kv_line(line) {
            match key.to_ascii_lowercase().as_str() {
                "appid" => appid = Some(value),
                "name" => name = Some(value),
                "installdir" => installdir = Some(value),
                _ => {}
            }
        }
    }

    let appid = appid?;
    let name = name?;
    if appid.trim().is_empty() || name.trim().is_empty() {
        return None;
    }

    let install_dir = installdir.map(|dir| library_path.join("steamapps").join("common").join(dir));

    Some(GameEntry {
        id: format!("steam:{appid}"),
        name,
        source: GameSource::Steam,
        steam_appid: Some(appid),
        executable_path: None,
        install_dir,
    })
}

/// Scans a Steam library root directory for `steamapps/appmanifest_*.acf` files.
pub fn scan_steam_library(library_path: &Path) -> Vec<GameEntry> {
    let steamapps = library_path.join("steamapps");
    let Ok(entries) = fs::read_dir(&steamapps) else {
        return Vec::new();
    };
    let mut games = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with("appmanifest_")
            && file_name.ends_with(".acf")
            && let Ok(content) = fs::read_to_string(&path)
            && let Some(game) = parse_app_manifest_acf(&content, library_path)
        {
            games.push(game);
        }
    }
    games
}

/// Scans a user-chosen folder for top-level executable files (`.exe` on Windows).
pub fn scan_custom_folder(folder: &Path) -> Vec<GameEntry> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut games = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_exe = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"));
        if !is_exe {
            continue;
        }
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown Game")
            .to_owned();
        let id = format!("exe:{}", normalize_path(&path));
        games.push(GameEntry {
            id,
            name,
            source: GameSource::CustomFolder,
            steam_appid: None,
            install_dir: path.parent().map(Path::to_path_buf),
            executable_path: Some(path),
        });
    }
    games
}

/// Cached in-memory game library.
#[derive(Debug, Default)]
pub struct GameLibrary {
    cached: Option<Vec<GameEntry>>,
    custom_folders: Vec<PathBuf>,
}

impl GameLibrary {
    pub fn new(custom_folders: Vec<PathBuf>) -> Self {
        Self {
            cached: None,
            custom_folders,
        }
    }

    /// Returns cached results if already scanned, otherwise performs a scan.
    pub fn games(&mut self) -> &[GameEntry] {
        if self.cached.is_none() {
            self.refresh();
        }
        self.cached.as_deref().unwrap_or(&[])
    }

    /// Forces a fresh scan across all configured sources and updates the cache.
    pub fn refresh(&mut self) -> &[GameEntry] {
        let mut found = Vec::new();
        for folder in &self.custom_folders {
            found.extend(scan_custom_folder(folder));
        }
        #[cfg(target_os = "windows")]
        {
            found.extend(scan_default_steam_libraries());
            found.extend(scan_start_menu_shortcuts());
        }
        let mut unique = deduplicate_games(found);
        unique.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
        self.cached = Some(unique);
        self.cached.as_deref().unwrap_or(&[])
    }

    pub fn is_cached(&self) -> bool {
        self.cached.is_some()
    }
}

#[cfg(target_os = "windows")]
fn scan_default_steam_libraries() -> Vec<GameEntry> {
    let mut games = Vec::new();
    for root in [
        PathBuf::from(r"C:\Program Files (x86)\Steam"),
        PathBuf::from(r"C:\Program Files\Steam"),
    ] {
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(content) = fs::read_to_string(&vdf) {
            for lib in parse_library_folders_vdf(&content) {
                games.extend(scan_steam_library(&lib));
            }
        }
        games.extend(scan_steam_library(&root));
    }
    games
}

#[cfg(target_os = "windows")]
fn scan_start_menu_shortcuts() -> Vec<GameEntry> {
    // Placeholder for Start Menu `.lnk` parsing on target Windows hosts.
    Vec::new()
}

/// Launches a game: Steam games via `steam://rungameid/<appid>`, standalone executables directly.
pub fn launch_game(entry: &GameEntry) -> Result<()> {
    if entry.source == GameSource::Steam
        && let Some(appid) = entry.steam_appid.as_deref()
    {
        let url = steam_launch_url(appid)
            .with_context(|| format!("invalid Steam appid for {}", entry.name))?;
        #[cfg(target_os = "windows")]
        {
            Command::new("cmd")
                .args(["/C", "start", "", &url])
                .spawn()
                .with_context(|| format!("failed to launch Steam URL {url}"))?;
            return Ok(());
        }
        #[cfg(not(target_os = "windows"))]
        {
            Command::new("xdg-open")
                .arg(&url)
                .spawn()
                .with_context(|| format!("failed to launch Steam URL {url}"))?;
            return Ok(());
        }
    }

    let Some(exe) = entry.executable_path.as_deref() else {
        bail!("no executable path configured for {}", entry.name);
    };
    let mut cmd = Command::new(exe);
    if let Some(dir) = entry.install_dir.as_deref().or_else(|| exe.parent()) {
        cmd.current_dir(dir);
    }
    cmd.spawn()
        .with_context(|| format!("failed to launch {}", exe.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_VDF: &str = r#"
"libraryfolders"
{
    "0"
    {
        "path"      "C:\\Program Files (x86)\\Steam"
    }
    "1"
    {
        "path"      "D:\\SteamLibrary"
    }
    "2"
    {
        "path"      "d:/SteamLibrary/"
    }
}
"#;

    const SAMPLE_ACF: &str = r#"
"AppState"
{
    "appid"     "730"
    "name"      "Counter-Strike 2"
    "installdir" "Counter-Strike Global Offensive"
}
"#;

    #[test]
    fn parses_library_folders_and_deduplicates_paths() {
        let libs = parse_library_folders_vdf(SAMPLE_VDF);
        assert_eq!(libs.len(), 2);
        assert_eq!(normalize_path(&libs[0]), "c:/program files (x86)/steam");
        assert_eq!(normalize_path(&libs[1]), "d:/steamlibrary");
    }

    #[test]
    fn parses_app_manifest_acf_into_game_entry() {
        let lib = PathBuf::from("D:/SteamLibrary");
        let entry = parse_app_manifest_acf(SAMPLE_ACF, &lib).expect("valid acf");
        assert_eq!(entry.steam_appid.as_deref(), Some("730"));
        assert_eq!(entry.name, "Counter-Strike 2");
        assert_eq!(entry.source, GameSource::Steam);
        assert_eq!(
            entry.install_dir,
            Some(lib.join("steamapps/common/Counter-Strike Global Offensive"))
        );
    }

    #[test]
    fn normalizes_paths_and_deduplicates_games() {
        let g1 = GameEntry {
            id: "1".into(),
            name: "Example Game".into(),
            source: GameSource::CustomFolder,
            steam_appid: None,
            executable_path: Some(PathBuf::from(r"C:\Games\Example\Game.exe")),
            install_dir: None,
        };
        let g2 = GameEntry {
            id: "2".into(),
            name: "Example Game Duplicate".into(),
            source: GameSource::StartMenu,
            steam_appid: None,
            executable_path: Some(PathBuf::from("c:/games/example/game.exe")),
            install_dir: None,
        };
        let deduped = deduplicate_games(vec![g1, g2]);
        assert_eq!(deduped.len(), 1);
    }

    #[test]
    fn builds_valid_steam_launch_urls_and_rejects_invalid_appids() {
        assert_eq!(
            steam_launch_url("730").as_deref(),
            Some("steam://rungameid/730")
        );
        assert_eq!(steam_launch_url(""), None);
        assert_eq!(steam_launch_url("730;rm"), None);
        assert_eq!(steam_launch_url("abc"), None);
    }
}
