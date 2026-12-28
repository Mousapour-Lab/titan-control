use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameSource {
    Steam { appid: String },
    UninstallRegistry,
    StartMenu,
    UserFolder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameEntry {
    pub id: String,
    pub name: String,
    pub source: GameSource,
    pub exe_path: Option<PathBuf>,
    pub working_dir: Option<PathBuf>,
    pub install_dir: Option<PathBuf>,
}

impl GameEntry {
    pub fn dedup_key(&self) -> String {
        match &self.source {
            GameSource::Steam { appid } => format!("steam:{}", appid.trim()),
            _ => self
                .exe_path
                .as_deref()
                .map(|p| format!("exe:{}", normalize_path(p)))
                .unwrap_or_else(|| format!("name:{}", self.name.trim().to_ascii_lowercase())),
        }
    }

    pub fn launch_action(&self) -> Result<LaunchAction, String> {
        match &self.source {
            GameSource::Steam { appid } => {
                let url = build_steam_launch_url(appid)?;
                Ok(LaunchAction::SteamUrl(url))
            }
            _ => {
                let exe = self
                    .exe_path
                    .clone()
                    .ok_or_else(|| format!("game '{}' has no executable path", self.name))?;
                let working_dir = self
                    .working_dir
                    .clone()
                    .or_else(|| exe.parent().map(Path::to_path_buf));
                Ok(LaunchAction::Executable { exe, working_dir })
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchAction {
    SteamUrl(String),
    Executable {
        exe: PathBuf,
        working_dir: Option<PathBuf>,
    },
}

/// Validates a Steam appid (non-empty ASCII digits only) and builds the
/// `steam://rungameid/<appid>` launch URL.
pub fn build_steam_launch_url(appid: &str) -> Result<String, String> {
    let trimmed = appid.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid Steam appid: '{appid}'"));
    }
    Ok(format!("steam://rungameid/{trimmed}"))
}

/// Normalizes a filesystem path string for reliable case-insensitive deduplication
/// across Windows and non-Windows separators.
pub fn normalize_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let replaced = raw.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for segment in replaced.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            parts.pop();
            continue;
        }
        parts.push(segment);
    }
    parts.join("/").to_ascii_lowercase()
}

/// Deduplicates game entries preserving first-seen order.
/// Steam games are keyed by `appid`; standalone games by normalized exe path.
pub fn deduplicate_games(entries: Vec<GameEntry>) -> Vec<GameEntry> {
    let mut seen = HashSet::new();
    let mut result = Vec::with_capacity(entries.len());
    for entry in entries {
        let key = entry.dedup_key();
        if seen.insert(key) {
            result.push(entry);
        }
    }
    result
}

/// Parses Steam `libraryfolders.vdf` content and returns all library root paths.
pub fn parse_library_folders_vdf(content: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in content.lines() {
        let tokens = extract_vdf_quoted_tokens(line);
        if tokens.len() >= 2 && tokens[0].eq_ignore_ascii_case("path") {
            let unescaped = tokens[1].replace("\\\\", "\\");
            if !unescaped.trim().is_empty() {
                paths.push(PathBuf::from(unescaped));
            }
        }
    }
    paths
}

/// Parses a Steam `appmanifest_<appid>.acf` file into a `GameEntry`.
pub fn parse_appmanifest_acf(content: &str, library_path: &Path) -> Option<GameEntry> {
    let mut appid: Option<String> = None;
    let mut name: Option<String> = None;
    let mut installdir: Option<String> = None;

    for line in content.lines() {
        let tokens = extract_vdf_quoted_tokens(line);
        if tokens.len() >= 2 {
            match tokens[0].to_ascii_lowercase().as_str() {
                "appid" => appid = Some(tokens[1].clone()),
                "name" => name = Some(tokens[1].clone()),
                "installdir" => installdir = Some(tokens[1].clone()),
                _ => {}
            }
        }
    }

    let appid = appid?.trim().to_owned();
    if appid.is_empty() || !appid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let name = name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| format!("Steam App {appid}"));
    let install_dir = installdir
        .filter(|d| !d.trim().is_empty())
        .map(|d| library_path.join("steamapps").join("common").join(d));

    Some(GameEntry {
        id: format!("steam:{appid}"),
        name,
        source: GameSource::Steam { appid },
        exe_path: None,
        working_dir: install_dir.clone(),
        install_dir,
    })
}

fn extract_vdf_quoted_tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            let mut value = String::new();
            while let Some(inner) = chars.next() {
                if inner == '\\' {
                    if let Some(escaped) = chars.next() {
                        value.push('\\');
                        value.push(escaped);
                    }
                } else if inner == '"' {
                    break;
                } else {
                    value.push(inner);
                }
            }
            tokens.push(value);
        }
    }
    tokens
}

/// Scans a single Steam library directory for `appmanifest_*.acf` files.
pub fn scan_steam_library(library_path: &Path) -> Vec<GameEntry> {
    let steamapps = library_path.join("steamapps");
    let Ok(read_dir) = std::fs::read_dir(&steamapps) else {
        return Vec::new();
    };
    let mut games = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with("appmanifest_") && file_name.ends_with(".acf") {
            if let Ok(content) = std::fs::read_to_string(&path) {
                if let Some(game) = parse_appmanifest_acf(&content, library_path) {
                    games.push(game);
                }
            }
        }
    }
    games
}

/// Scans a user-selected folder for standalone `.exe` files (non-recursive depth 2).
pub fn scan_user_folder(folder: &Path) -> Vec<GameEntry> {
    let mut games = Vec::new();
    scan_folder_depth(folder, 0, 2, &mut games);
    games
}

fn scan_folder_depth(folder: &Path, depth: usize, max_depth: usize, out: &mut Vec<GameEntry>) {
    if depth > max_depth {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_folder_depth(&path, depth + 1, max_depth, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            let name = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Unknown Game")
                .to_owned();
            let working_dir = path.parent().map(Path::to_path_buf);
            out.push(GameEntry {
                id: format!("exe:{}", normalize_path(&path)),
                name,
                source: GameSource::UserFolder,
                exe_path: Some(path),
                working_dir: working_dir.clone(),
                install_dir: working_dir,
            });
        }
    }
}

/// Scans the Start Menu directory for `.lnk` and `.url` entries.
pub fn scan_start_menu(start_menu_dir: &Path) -> Vec<GameEntry> {
    let Ok(read_dir) = std::fs::read_dir(start_menu_dir) else {
        return Vec::new();
    };
    let mut games = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        if path.is_file() {
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if ext == "url" || ext == "lnk" {
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Shortcut")
                    .to_owned();
                games.push(GameEntry {
                    id: format!("menu:{}", normalize_path(&path)),
                    name,
                    source: GameSource::StartMenu,
                    exe_path: Some(path.clone()),
                    working_dir: path.parent().map(Path::to_path_buf),
                    install_dir: None,
                });
            }
        }
    }
    games
}

/// In-memory cache for the scanned game library so repeated UI views do not
/// trigger a full disk rescan.
#[derive(Debug, Default)]
pub struct GameLibraryCache {
    cached: Option<Vec<GameEntry>>,
}

impl GameLibraryCache {
    pub fn new() -> Self {
        Self { cached: None }
    }

    pub fn is_cached(&self) -> bool {
        self.cached.is_some()
    }

    pub fn invalidate(&mut self) {
        self.cached = None;
    }

    /// Returns cached entries if available, otherwise executes `scanner`,
    /// deduplicates the result, caches it, and returns a slice.
    pub fn get_or_scan<F>(&mut self, scanner: F) -> &[GameEntry]
    where
        F: FnOnce() -> Vec<GameEntry>,
    {
        if self.cached.is_none() {
            let mut entries = deduplicate_games(scanner());
            entries.sort_by(|a, b| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()));
            self.cached = Some(entries);
        }
        self.cached.as_deref().unwrap_or(&[])
    }
}

/// Launches a game according to its `LaunchAction`.
#[allow(dead_code)]
pub fn execute_launch(action: &LaunchAction) -> std::io::Result<()> {
    match action {
        LaunchAction::SteamUrl(url) => {
            #[cfg(target_os = "windows")]
            {
                std::process::Command::new("cmd")
                    .args(["/C", "start", "", url])
                    .spawn()?;
                Ok(())
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = url;
                Err(std::io::Error::new(
                    std::io::ErrorKind::Unsupported,
                    "Steam URL launch is only supported on Windows in this build",
                ))
            }
        }
        LaunchAction::Executable { exe, working_dir } => {
            let mut cmd = std::process::Command::new(exe);
            if let Some(dir) = working_dir {
                cmd.current_dir(dir);
            }
            cmd.spawn()?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_VDF: &str = r#"
"libraryfolders"
{
    "0"
    {
        "path"        "C:\\Program Files (x86)\\Steam"
        "label"       ""
    }
    "1"
    {
        "path"        "D:\\SteamLibrary"
        "label"       "Games SSD"
    }
}
"#;

    const SAMPLE_ACF: &str = r#"
"AppState"
{
    "appid"       "730"
    "Universe"    "1"
    "name"        "Counter-Strike 2"
    "installdir"  "Counter-Strike Global Offensive"
}
"#;

    #[test]
    fn parses_libraryfolders_vdf_into_paths() {
        let paths = parse_library_folders_vdf(SAMPLE_VDF);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0], PathBuf::from(r"C:\Program Files (x86)\Steam"));
        assert_eq!(paths[1], PathBuf::from(r"D:\SteamLibrary"));
    }

    #[test]
    fn parses_appmanifest_acf_into_game_entry() {
        let lib = Path::new("D:\\SteamLibrary");
        let entry = parse_appmanifest_acf(SAMPLE_ACF, lib).expect("valid acf");
        assert_eq!(entry.name, "Counter-Strike 2");
        assert_eq!(
            entry.source,
            GameSource::Steam {
                appid: "730".to_owned()
            }
        );
        assert_eq!(entry.id, "steam:730");
    }

    #[test]
    fn builds_steam_url_for_valid_appid_and_rejects_invalid() {
        assert_eq!(
            build_steam_launch_url("730"),
            Ok("steam://rungameid/730".to_owned())
        );
        assert_eq!(
            build_steam_launch_url("  1091500 "),
            Ok("steam://rungameid/1091500".to_owned())
        );
        assert!(build_steam_launch_url("").is_err());
        assert!(build_steam_launch_url("abc").is_err());
        assert!(build_steam_launch_url("730;calc").is_err());
        assert!(build_steam_launch_url("-1").is_err());
    }

    #[test]
    fn normalizes_paths_and_deduplicates_games() {
        let p1 = Path::new(r"D:\Games\MyGame\game.exe");
        let p2 = Path::new("d:/games/sub/../MyGame/GAME.EXE");
        assert_eq!(normalize_path(p1), normalize_path(p2));

        let games = vec![
            GameEntry {
                id: "steam:730".to_owned(),
                name: "Counter-Strike 2".to_owned(),
                source: GameSource::Steam {
                    appid: "730".to_owned(),
                },
                exe_path: None,
                working_dir: None,
                install_dir: None,
            },
            GameEntry {
                id: "steam:730-dup".to_owned(),
                name: "CS2 Duplicate".to_owned(),
                source: GameSource::Steam {
                    appid: "730".to_owned(),
                },
                exe_path: None,
                working_dir: None,
                install_dir: None,
            },
            GameEntry {
                id: "exe:1".to_owned(),
                name: "MyGame".to_owned(),
                source: GameSource::UserFolder,
                exe_path: Some(p1.to_path_buf()),
                working_dir: Some(PathBuf::from(r"D:\Games\MyGame")),
                install_dir: None,
            },
            GameEntry {
                id: "exe:2".to_owned(),
                name: "MyGame Dup".to_owned(),
                source: GameSource::UninstallRegistry,
                exe_path: Some(p2.to_path_buf()),
                working_dir: None,
                install_dir: None,
            },
        ];

        let deduped = deduplicate_games(games);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].name, "Counter-Strike 2");
        assert_eq!(deduped[1].name, "MyGame");
    }

    #[test]
    fn cache_avoids_rescanning_until_invalidated() {
        let mut cache = GameLibraryCache::new();
        let mut calls = 0;

        let first = cache.get_or_scan(|| {
            calls += 1;
            vec![GameEntry {
                id: "steam:570".to_owned(),
                name: "Dota 2".to_owned(),
                source: GameSource::Steam {
                    appid: "570".to_owned(),
                },
                exe_path: None,
                working_dir: None,
                install_dir: None,
            }]
        });
        assert_eq!(first.len(), 1);
        assert_eq!(calls, 1);
        assert!(cache.is_cached());

        let second = cache.get_or_scan(|| {
            calls += 1;
            vec![]
        });
        assert_eq!(second.len(), 1);
        assert_eq!(calls, 1);

        cache.invalidate();
        assert!(!cache.is_cached());
        let third = cache.get_or_scan(|| {
            calls += 1;
            vec![]
        });
        assert_eq!(third.len(), 0);
        assert_eq!(calls, 2);
    }

    #[test]
    fn standalone_launch_action_uses_parent_as_working_dir() {
        let game = GameEntry {
            id: "exe:test".to_owned(),
            name: "IndieGame".to_owned(),
            source: GameSource::UserFolder,
            exe_path: Some(PathBuf::from(r"C:\Games\Indie\indie.exe")),
            working_dir: None,
            install_dir: None,
        };
        let action = game.launch_action().expect("valid launch action");
        match action {
            LaunchAction::Executable { exe, working_dir } => {
                assert_eq!(exe, PathBuf::from(r"C:\Games\Indie\indie.exe"));
                assert!(working_dir.is_some());
            }
            LaunchAction::SteamUrl(_) => panic!("expected Executable action"),
        }
    }
}
