//! Game-library scanning and launching (ticket 03).
//!
//! Sources: Steam libraries (`libraryfolders.vdf` + `appmanifest_*.acf`),
//! the Windows Uninstall registry keys, the Start menu, user-chosen folders
//! and common install folders. Everything in this module is pure logic or
//! plain filesystem walking over injected roots, so it is unit-testable on
//! any platform; the Windows-only registry enumeration and process launch
//! glue lives in [`crate::platform`].
//!
//! Honesty rule (same as the telemetry providers): a heuristic classification
//! is labelled as such. Entries from user-chosen folders are trusted because
//! the user pointed us there; entries from the registry / common folders must
//! pass [`is_probably_game`], and Steam entries are games by definition.

use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameSource {
    Steam,
    Uninstall,
    StartMenu,
    UserFolder,
}

impl GameSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Uninstall => "Windows (Uninstall)",
            Self::StartMenu => "Start menu",
            Self::UserFolder => "Your folder",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    pub name: String,
    pub source: GameSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_appid: Option<u32>,
    /// Primary executable when one is known (standalone games, and the
    /// largest executable found in a Steam install folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut_path: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<PathBuf>,
    /// Lowercase executable file names seen in the install folder; used by
    /// play-time detection (ticket 04) to recognise the running game.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exe_names: Vec<String>,
}

impl Game {
    /// Deduplication key (R4): the Steam appid when present, otherwise the
    /// normalized executable/shortcut path.
    pub fn key(&self) -> String {
        if let Some(appid) = self.steam_appid {
            format!("steam:{appid}")
        } else if let Some(path) = self.exe_path.as_ref().or(self.shortcut_path.as_ref()) {
            format!("exe:{}", normalize_path_key(path))
        } else {
            format!("name:{}", self.name.trim().to_lowercase())
        }
    }

    /// One-line detail shown under the game name in the library list.
    pub fn detail(&self) -> String {
        let mut parts = vec![self.source.label().to_owned()];
        if let Some(appid) = self.steam_appid {
            parts.push(format!("appid {appid}"));
        }
        if let Some(dir) = self.install_dir.as_ref() {
            parts.push(dir.display().to_string());
        } else if let Some(exe) = self.exe_path.as_ref() {
            parts.push(exe.display().to_string());
        }
        parts.join(" · ")
    }
}

/// How a game is launched. Pure: [`crate::platform::execute_launch`] only
/// performs the side effect for the chosen plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchPlan {
    Steam { appid: u32 },
    Exe { path: PathBuf, cwd: PathBuf },
    Shortcut { path: PathBuf },
}

/// `steam://rungameid/<appid>` for a valid appid (R2). Appid 0 is invalid.
pub fn steam_rungame_url(appid: u32) -> Option<String> {
    if appid == 0 {
        return None;
    }
    Some(format!("steam://rungameid/{appid}"))
}

pub fn launch_plan(game: &Game) -> Option<LaunchPlan> {
    if let Some(appid) = game.steam_appid {
        // steam_rungame_url rejects appid 0; mirror that here.
        return (appid != 0).then_some(LaunchPlan::Steam { appid });
    }
    if let Some(exe) = game.exe_path.as_ref() {
        let cwd = exe
            .parent()
            .map(Path::to_path_buf)
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("."));
        return Some(LaunchPlan::Exe {
            path: exe.clone(),
            cwd,
        });
    }
    game.shortcut_path
        .as_ref()
        .map(|path| LaunchPlan::Shortcut { path: path.clone() })
}

/// Normalizes a path for deduplication: lowercase, forward slashes, no
/// duplicate separators, no `.` segments, no trailing separator. Pure
/// string work so Windows paths behave identically on any host.
pub fn normalize_path_key(path: &Path) -> String {
    normalize_path_str(&path.to_string_lossy())
}

pub fn normalize_path_str(value: &str) -> String {
    let mut segments: Vec<String> = Vec::new();
    for segment in value.replace('\\', "/").split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        segments.push(segment.to_lowercase());
    }
    segments.join("/")
}

/// Removes a trailing `,<index>` suffix used by `DisplayIcon` values
/// (for example `C:\Games\game.exe,0`).
fn strip_icon_index(value: &str) -> &str {
    match value.rsplit_once(',') {
        Some((head, tail))
            if !head.is_empty()
                && (tail.is_empty()
                    || tail
                        .trim()
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == '-')) =>
        {
            head
        }
        _ => value,
    }
}

/// Heuristic for non-Steam, non-user-chosen entries: is this executable
/// probably a game? True when a path segment names a games folder, when the
/// executable matches its folder name (the common `<Game>/<Game>.exe`
/// layout), or when the binary is large enough that it is not a utility.
pub fn is_probably_game(path: &Path, size_bytes: u64) -> bool {
    const LARGE_BINARY_BYTES: u64 = 50 * 1024 * 1024;
    let segments: Vec<String> = path
        .components()
        .map(|component| component.as_os_str().to_string_lossy().to_lowercase())
        .collect();
    if segments
        .iter()
        .any(|segment| matches!(segment.as_str(), "games" | "game" | "steamapps" | "steamlibrary"))
    {
        return true;
    }
    if size_bytes >= LARGE_BINARY_BYTES {
        return true;
    }
    let exe_stem = path
        .file_stem()
        .map(|stem| squash(&stem.to_string_lossy()))
        .unwrap_or_default();
    let parent_name = path
        .parent()
        .and_then(Path::file_name)
        .map(|name| squash(&name.to_string_lossy()))
        .unwrap_or_default();
    !exe_stem.is_empty()
        && !parent_name.is_empty()
        && (exe_stem == parent_name
            || exe_stem.starts_with(&parent_name)
            || parent_name.starts_with(&exe_stem))
}

/// Lowercases and drops separators/punctuation for loose name comparison.
fn squash(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

// ---------------------------------------------------------------------------
// Steam KeyValues parsing (libraryfolders.vdf / appmanifest_*.acf)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum KvToken {
    Text(String),
    OpenBrace,
    CloseBrace,
}

fn kv_tokenize(text: &str) -> Vec<KvToken> {
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            c if c.is_whitespace() => i += 1,
            '/' if chars.get(i + 1) == Some(&'/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '{' => {
                tokens.push(KvToken::OpenBrace);
                i += 1;
            }
            '}' => {
                tokens.push(KvToken::CloseBrace);
                i += 1;
            }
            '"' => {
                i += 1;
                let mut value = String::new();
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' && chars.get(i + 1).is_some() {
                        // Valve escapes backslashes in paths ("C:\\Steam").
                        value.push(chars[i + 1]);
                        i += 2;
                    } else {
                        value.push(chars[i]);
                        i += 1;
                    }
                }
                i += 1; // closing quote (or EOF)
                tokens.push(KvToken::Text(value));
            }
            _ => {
                let mut value = String::new();
                while i < chars.len()
                    && !chars[i].is_whitespace()
                    && chars[i] != '{'
                    && chars[i] != '}'
                    && chars[i] != '"'
                {
                    value.push(chars[i]);
                    i += 1;
                }
                tokens.push(KvToken::Text(value));
            }
        }
    }
    tokens
}

/// Collects `(key, value)` text pairs in order, ignoring brace structure.
/// Both Steam file formats are flat enough for this: `path` only appears as
/// a library path in libraryfolders.vdf, and `appid`/`name`/`installdir`
/// only appear once at the top of an appmanifest.
fn kv_pairs(text: &str) -> Vec<(String, String)> {
    let tokens = kv_tokenize(text);
    let mut pairs = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        if let (KvToken::Text(key), Some(KvToken::Text(value))) = (&tokens[i], tokens.get(i + 1)) {
            pairs.push((key.clone(), value.clone()));
            i += 2;
        } else {
            i += 1;
        }
    }
    pairs
}

/// Library root paths from `libraryfolders.vdf` contents.
pub fn parse_library_folders(text: &str) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut libraries = Vec::new();
    for (key, value) in kv_pairs(text) {
        if key.eq_ignore_ascii_case("path") && !value.trim().is_empty() {
            let path = PathBuf::from(value.trim());
            if seen.insert(normalize_path_key(&path)) {
                libraries.push(path);
            }
        }
    }
    libraries
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamApp {
    pub appid: u32,
    pub name: String,
    pub installdir: String,
}

/// Parses one `appmanifest_*.acf`. Returns `None` when no usable appid and
/// name are present.
pub fn parse_appmanifest(text: &str) -> Option<SteamApp> {
    let mut appid: Option<u32> = None;
    let mut name: Option<String> = None;
    let mut installdir = String::new();
    for (key, value) in kv_pairs(text) {
        if appid.is_none() && key.eq_ignore_ascii_case("appid") {
            appid = value.trim().parse::<u32>().ok().filter(|v| *v != 0);
        } else if name.is_none() && key.eq_ignore_ascii_case("name") {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                name = Some(trimmed.to_owned());
            }
        } else if installdir.is_empty() && key.eq_ignore_ascii_case("installdir") {
            installdir = value.trim().to_owned();
        }
    }
    Some(SteamApp {
        appid: appid?,
        name: name.unwrap_or_else(|| installdir.clone()),
        installdir,
    })
}

// ---------------------------------------------------------------------------
// Scanning
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct UninstallEntry {
    pub display_name: String,
    pub install_location: Option<PathBuf>,
    pub display_icon: Option<PathBuf>,
    pub uninstall_string: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ScanRoots {
    pub steam_libraries: Vec<PathBuf>,
    pub start_menu_dirs: Vec<PathBuf>,
    pub user_folders: Vec<PathBuf>,
    pub common_folders: Vec<PathBuf>,
    pub uninstall_entries: Vec<UninstallEntry>,
}

/// Steam library roots: the install root plus every library listed in its
/// `libraryfolders.vdf`, deduplicated by normalized path.
pub fn steam_library_paths(steam_root: &Path) -> Vec<PathBuf> {
    let mut libraries = vec![steam_root.to_path_buf()];
    let vdf = steam_root.join("libraryfolders.vdf");
    if let Ok(text) = fs::read_to_string(&vdf) {
        for path in parse_library_folders(&text) {
            libraries.push(path);
        }
    }
    let mut seen = HashSet::new();
    libraries.retain(|path| seen.insert(normalize_path_key(path)));
    libraries
}

/// Start-menu locations scanned on Windows (and harmless on other hosts).
pub fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(program_data) = std::env::var_os("PROGRAMDATA") {
        dirs.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        dirs.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    dirs
}

/// Usual install roots whose direct game folders are worth a shallow look.
pub fn common_game_folders() -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
        if let Some(base) = std::env::var_os(var) {
            let base = PathBuf::from(base);
            folders.push(base.join("Games"));
            folders.push(base);
        }
    }
    if let Some(system_drive) = std::env::var_os("SystemDrive") {
        folders.push(PathBuf::from(system_drive).join("Games"));
    }
    folders
}

fn exe_files_shallow(dir: &Path, max_depth: usize) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth > 0 {
                    walk(&path, depth - 1, out);
                }
            } else if path
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("exe"))
                .unwrap_or(false)
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, max_depth, &mut out);
    out
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

/// Largest executable at or below `dir` (bounded depth): the best guess at
/// a game's main binary inside an install folder.
fn find_main_exe(dir: &Path, max_depth: usize) -> Option<PathBuf> {
    exe_files_shallow(dir, max_depth)
        .into_iter()
        .max_by_key(|path| file_size(path))
}

fn exe_names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = exe_files_shallow(dir, 1)
        .iter()
        .filter_map(|path| path.file_name())
        .map(|name| name.to_string_lossy().to_lowercase())
        .collect();
    names.sort();
    names.dedup();
    names
}

fn is_junk_dir(path: &Path) -> bool {
    path.file_name()
        .map(|name| {
            let lower = name.to_string_lossy().to_lowercase();
            matches!(
                lower.as_str(),
                "$recycle.bin" | "system volume information" | ".git" | "node_modules"
            )
        })
        .unwrap_or(false)
}

fn collect_exes(dir: &Path, max_depth: usize, out: &mut Vec<(PathBuf, u64)>) {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<(PathBuf, u64)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth > 0 && !is_junk_dir(&path) {
                    walk(&path, depth - 1, out);
                }
            } else if path
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("exe"))
                .unwrap_or(false)
            {
                out.push((path.clone(), file_size(&path)));
            }
        }
    }
    walk(dir, max_depth, out);
}

fn under_games_folder(path: &Path) -> bool {
    path.components().any(|component| {
        let text = component.as_os_str().to_string_lossy().to_lowercase();
        text == "games" || text == "game"
    })
}

/// Scans the injected roots and returns the deduplicated, name-sorted
/// library. Steam entries come first so deduplication prefers them.
pub fn scan_library(roots: &ScanRoots) -> Vec<Game> {
    let mut games: Vec<Game> = Vec::new();

    // --- Steam ------------------------------------------------------------
    // Map normalized install-dir name -> appid, so a registry entry for the
    // same install is recognized as the Steam game (and deduplicated).
    let mut steam_by_installdir: HashMap<String, u32> = HashMap::new();
    for library in &roots.steam_libraries {
        let steamapps = library.join("steamapps");
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_acf = path
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("acf"))
                .unwrap_or(false);
            if !is_acf {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let Some(app) = parse_appmanifest(&text) else {
                continue;
            };
            let install_dir = if app.installdir.is_empty() {
                None
            } else {
                Some(steamapps.join("common").join(&app.installdir))
            };
            let (exe_path, exe_names) = match install_dir.as_ref() {
                Some(dir) => (find_main_exe(dir, 1), exe_names_in(dir)),
                None => (None, Vec::new()),
            };
            if !app.installdir.is_empty() {
                let key = normalize_path_key(Path::new(&app.installdir));
                steam_by_installdir.insert(key, app.appid);
            }
            games.push(Game {
                name: app.name,
                source: GameSource::Steam,
                steam_appid: Some(app.appid),
                exe_path,
                shortcut_path: None,
                install_dir,
                exe_names,
            });
        }
    }

    // --- Windows Uninstall registry ---------------------------------------
    for entry in &roots.uninstall_entries {
        if entry.display_name.trim().is_empty() {
            continue;
        }
        let icon_exe = entry.display_icon.as_ref().filter(|path| {
            path.extension()
                .map(|ext| ext.eq_ignore_ascii_case("exe"))
                .unwrap_or(false)
        });
        let exe_path = icon_exe.cloned().or_else(|| {
            entry
                .install_location
                .as_ref()
                .and_then(|dir| find_main_exe(dir, 2))
        });
        let Some(exe_path) = exe_path else {
            continue;
        };
        let steam_appid = entry
            .install_location
            .as_ref()
            .and_then(|dir| dir.file_name())
            .and_then(|name| steam_by_installdir.get(&normalize_path_key(Path::new(&name))))
            .copied();
        if steam_appid.is_none() && !is_probably_game(&exe_path, file_size(&exe_path)) {
            continue;
        }
        let install_dir = entry
            .install_location
            .clone()
            .or_else(|| exe_path.parent().map(Path::to_path_buf));
        let exe_names = install_dir
            .as_ref()
            .map(|dir| exe_names_in(dir))
            .unwrap_or_default();
        games.push(Game {
            name: entry.display_name.trim().to_owned(),
            source: GameSource::Uninstall,
            steam_appid,
            exe_path: Some(exe_path),
            shortcut_path: None,
            install_dir,
            exe_names,
        });
    }

    // --- Start menu ---------------------------------------------------------
    for dir in &roots.start_menu_dirs {
        collect_start_menu(dir, 4, &mut games);
    }

    // --- User-chosen folders: trusted, every exe counts -------------------
    for dir in &roots.user_folders {
        let mut found = Vec::new();
        collect_exes(dir, 4, &mut found);
        for (path, _size) in found {
            games.push(folder_game(path, GameSource::UserFolder));
        }
    }

    // --- Common folders: shallow, heuristic-filtered -----------------------
    for dir in &roots.common_folders {
        let mut found = Vec::new();
        collect_exes(dir, 3, &mut found);
        for (path, size) in found {
            if is_probably_game(&path, size) {
                games.push(folder_game(path, GameSource::UserFolder));
            }
        }
    }

    let mut games = dedup_games(games);
    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    games
}

fn folder_game(path: PathBuf, source: GameSource) -> Game {
    let name = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Game".to_owned());
    let install_dir = path.parent().map(Path::to_path_buf);
    let exe_names = install_dir
        .as_ref()
        .map(|dir| exe_names_in(dir))
        .unwrap_or_default();
    Game {
        name,
        source,
        steam_appid: None,
        exe_path: Some(path),
        shortcut_path: None,
        install_dir,
        exe_names,
    }
}

fn collect_start_menu(dir: &Path, depth: usize, games: &mut Vec<Game>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 && !is_junk_dir(&path) {
                collect_start_menu(&path, depth - 1, games);
            }
            continue;
        }
        let lower_name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if lower_name.ends_with(".lnk") {
            // Shortcut targets are not parsed in this build; entries under a
            // "Games" Start-menu folder are games by placement. Launching
            // goes through the shell, which resolves the shortcut.
            if under_games_folder(&path) {
                let name = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Game shortcut".to_owned());
                games.push(Game {
                    name,
                    source: GameSource::StartMenu,
                    steam_appid: None,
                    exe_path: None,
                    shortcut_path: Some(path),
                    install_dir: None,
                    exe_names: Vec::new(),
                });
            }
        } else if path
            .extension()
            .map(|ext| ext.eq_ignore_ascii_case("exe"))
            .unwrap_or(false)
            && (under_games_folder(&path) || is_probably_game(&path, file_size(&path)))
        {
            games.push(folder_game(path, GameSource::StartMenu));
        }
    }
}

/// Removes duplicates (R4): by Steam appid when present, else by normalized
/// executable/shortcut path. First occurrence wins.
pub fn dedup_games(games: Vec<Game>) -> Vec<Game> {
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut unique = Vec::new();
    for game in games {
        if !seen_keys.insert(game.key()) {
            continue;
        }
        if let Some(exe) = game.exe_path.as_ref() {
            if !seen_paths.insert(normalize_path_key(exe)) {
                continue;
            }
        }
        unique.push(game);
    }
    unique
}

// ---------------------------------------------------------------------------
// Persisted scan cache (R6: not a full rescan on every start)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibrarySnapshot {
    pub games: Vec<Game>,
    /// Seconds since the Unix epoch when the scan ran.
    pub scanned_at_epoch_secs: u64,
}

impl LibrarySnapshot {
    pub fn new(games: Vec<Game>) -> Self {
        Self {
            games,
            scanned_at_epoch_secs: epoch_secs(SystemTime::now()),
        }
    }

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

pub fn epoch_secs(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARYFOLDERS_VDF: &str = r#""libraryfolders"
{
    "0"
    {
        "path"		"C:\\Program Files (x86)\\Steam"
        "label"		""
        "contentid"		"12345"
    }
    "1"
    {
        "path"		"D:\\SteamLibrary"
        "label"		"games"
    }
}
"#;

    const APPMANIFEST_SAMPLE: &str = r#""AppState"
{
    "appid"		"730"
    "Universe"		"1"
    "name"		"Counter-Strike 2"
    "StateFlags"		"4"
    "installdir"		"Counter-Strike Global Offensive"
    "LastUpdated"		"1700000000"
}
"#;

    #[test]
    fn parses_library_folders_vdf_fixture() {
        let libraries = parse_library_folders(LIBRARYFOLDERS_VDF);
        assert_eq!(
            libraries,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary"),
            ]
        );
    }

    #[test]
    fn parses_appmanifest_fixture_to_appid_and_name() {
        let app = parse_appmanifest(APPMANIFEST_SAMPLE).expect("sample manifest parses");
        assert_eq!(app.appid, 730);
        assert_eq!(app.name, "Counter-Strike 2");
        assert_eq!(app.installdir, "Counter-Strike Global Offensive");
    }

    #[test]
    fn appmanifest_with_non_numeric_or_zero_appid_is_rejected() {
        assert!(parse_appmanifest(r#""AppState" { "appid" "abc" "name" "X" }"#).is_none());
        assert!(parse_appmanifest(r#""AppState" { "appid" "0" "name" "X" }"#).is_none());
        assert!(parse_appmanifest("").is_none());
    }

    #[test]
    fn path_normalization_unifies_separators_case_and_dots() {
        assert_eq!(
            normalize_path_str(r"C:\Games\My Game\.\GAME.EXE"),
            normalize_path_str("c:/games/my game/game.exe")
        );
        assert_eq!(
            normalize_path_str("D:\\SteamLibrary\\"),
            normalize_path_str("d:/steamlibrary")
        );
        assert_eq!(normalize_path_key(Path::new("a//b/./c.exe")), "a/b/c.exe");
    }

    #[test]
    fn duplicate_games_are_removed_by_appid_and_by_path() {
        let steam = |name: &str| Game {
            name: name.to_owned(),
            source: GameSource::Steam,
            steam_appid: Some(730),
            exe_path: None,
            shortcut_path: None,
            install_dir: None,
            exe_names: Vec::new(),
        };
        let exe = |path: &str| Game {
            name: "Local".to_owned(),
            source: GameSource::UserFolder,
            steam_appid: None,
            exe_path: Some(PathBuf::from(path)),
            shortcut_path: None,
            install_dir: None,
            exe_names: Vec::new(),
        };
        // Same appid twice, and the same exe via different spellings.
        let games = dedup_games(vec![
            steam("Counter-Strike 2"),
            steam("CS2 duplicate"),
            exe(r"C:\Games\Indie\indie.exe"),
            exe("c:/games/indie/indie.exe"),
        ]);
        assert_eq!(games.len(), 2);
        assert_eq!(games[0].name, "Counter-Strike 2");
    }

    #[test]
    fn steam_launch_url_is_built_for_valid_appids_only() {
        assert_eq!(
            steam_rungame_url(730).as_deref(),
            Some("steam://rungameid/730")
        );
        assert_eq!(steam_rungame_url(0), None);
    }

    #[test]
    fn launch_plan_prefers_steam_then_exe_with_working_dir() {
        let steam_game = Game {
            name: "CS2".to_owned(),
            source: GameSource::Steam,
            steam_appid: Some(730),
            exe_path: Some(PathBuf::from(r"D:\SteamLibrary\steamapps\common\cs2\cs2.exe")),
            shortcut_path: None,
            install_dir: None,
            exe_names: Vec::new(),
        };
        assert_eq!(
            launch_plan(&steam_game),
            Some(LaunchPlan::Steam { appid: 730 })
        );

        let exe_game = Game {
            name: "Indie".to_owned(),
            source: GameSource::UserFolder,
            steam_appid: None,
            exe_path: Some(PathBuf::from(r"E:\Games\Indie\indie.exe")),
            shortcut_path: None,
            install_dir: None,
            exe_names: Vec::new(),
        };
        assert_eq!(
            launch_plan(&exe_game),
            Some(LaunchPlan::Exe {
                path: PathBuf::from(r"E:\Games\Indie\indie.exe"),
                cwd: PathBuf::from(r"E:\Games\Indie"),
            })
        );
    }

    #[test]
    fn probably_game_heuristic_catches_layouts_and_rejects_utilities() {
        // <Game>/<Game>.exe layout.
        assert!(is_probably_game(
            Path::new(r"C:\Tools\Widgets\Widgets.exe"),
            1024
        ));
        // A known games location.
        assert!(is_probably_game(
            Path::new(r"D:\Games\Somewhere\runner.exe"),
            1024
        ));
        // A large standalone binary.
        assert!(is_probably_game(
            Path::new(r"C:\Apps\big-binary.exe"),
            80 * 1024 * 1024
        ));
        // A small utility is not a game.
        assert!(!is_probably_game(
            Path::new(r"C:\Apps\wrench\hammer.exe"),
            4096
        ));
    }

    #[test]
    fn icon_index_suffix_is_stripped() {
        assert_eq!(strip_icon_index(r"C:\Games\g.exe,0"), r"C:\Games\g.exe");
        assert_eq!(strip_icon_index(r"C:\Games\g.exe"), r"C:\Games\g.exe");
    }

    fn temp_root(tag: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-game-library-test-{tag}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp root");
        dir
    }

    #[test]
    fn scan_discovers_steam_user_folder_and_registry_games_without_duplicates() {
        let root = temp_root("scan");
        // Steam library with one installed game.
        let library = root.join("SteamLibrary");
        let manifest_dir = library.join("steamapps").join("common").join("TestShooter");
        fs::create_dir_all(&manifest_dir).expect("create install dir");
        fs::create_dir_all(library.join("steamapps")).expect("create steamapps");
        fs::write(manifest_dir.join("shooter.exe"), b"not a real binary").expect("write exe");
        fs::write(
            library.join("steamapps").join("appmanifest_42.acf"),
            "\"AppState\"\n{\n \"appid\" \"42\"\n \"name\" \"Test Shooter\"\n \"installdir\" \"TestShooter\"\n}\n",
        )
        .expect("write manifest");

        // User folder with a standalone exe.
        let user_games = root.join("MyGames");
        fs::create_dir_all(user_games.join("IndieQuest")).expect("create user game dir");
        fs::write(user_games.join("IndieQuest").join("quest.exe"), b"x").expect("write quest exe");

        // Registry entry pointing at the same Steam install (duplicate) and
        // a utility that must be filtered out.
        let roots = ScanRoots {
            steam_libraries: vec![library.clone()],
            start_menu_dirs: Vec::new(),
            user_folders: vec![user_games],
            common_folders: Vec::new(),
            uninstall_entries: vec![
                UninstallEntry {
                    display_name: "Test Shooter (registry duplicate)".to_owned(),
                    install_location: Some(manifest_dir),
                    display_icon: None,
                    uninstall_string: None,
                },
                UninstallEntry {
                    display_name: "Tiny Utility".to_owned(),
                    install_location: Some(root.join("utility")),
                    display_icon: None,
                    uninstall_string: None,
                },
            ],
        };
        fs::create_dir_all(root.join("utility")).expect("create utility dir");
        fs::write(root.join("utility").join("hammer.exe"), b"x").expect("write utility exe");

        let games = scan_library(&roots);
        let names: Vec<&str> = games.iter().map(|game| game.name.as_str()).collect();
        assert!(names.contains(&"Test Shooter"), "steam game found: {names:?}");
        assert!(names.contains(&"quest"), "user folder exe found: {names:?}");
        assert_eq!(
            names
                .iter()
                .filter(|name| **name == "Test Shooter")
                .count(),
            1,
            "steam game must not be duplicated by the registry entry"
        );
        assert!(
            !names.contains(&"Tiny Utility"),
            "small utility filtered out: {names:?}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn library_snapshot_round_trips_through_json() {
        let root = temp_root("snapshot");
        let path = root.join("game-library.json");
        let snapshot = LibrarySnapshot::new(vec![Game {
            name: "Counter-Strike 2".to_owned(),
            source: GameSource::Steam,
            steam_appid: Some(730),
            exe_path: None,
            shortcut_path: None,
            install_dir: Some(PathBuf::from("D:/SteamLibrary/steamapps/common/cs2")),
            exe_names: vec!["cs2.exe".to_owned()],
        }]);
        snapshot.save_to(&path).expect("snapshot saves");
        let loaded = LibrarySnapshot::load_from(&path).expect("snapshot loads");
        assert_eq!(loaded.games.len(), 1);
        assert_eq!(loaded.games[0].steam_appid, Some(730));
        assert!(path.is_file());
        let _ = fs::remove_dir_all(&root);
    }
}
