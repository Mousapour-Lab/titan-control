//! Game library scan & launch (ticket 03).
//!
//! Discovers installed games from Steam libraries (`libraryfolders.vdf` +
//! `appmanifest_*.acf`), the Windows Uninstall registry, Start Menu folders
//! and user-selected folders, deduplicates them, caches the result in memory
//! and launches them (Steam via `steam://rungameid/<appid>`, standalone
//! executables directly with the correct working directory).
//!
//! All parsers are pure functions over strings/paths so they can be unit
//! tested with fixtures on any platform. Windows-only discovery (registry
//! queries) shells out to `reg.exe` and parses its output; on other
//! platforms only user-selected folders are scanned.

use anyhow::{Context, Result, bail};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where a discovered game came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GameSource {
    Steam,
    Exe,
    Registry,
    StartMenu,
    Custom,
}

impl GameSource {
    /// Short label shown in the UI.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Exe => "EXE",
            Self::Registry => "Installed",
            Self::StartMenu => "Start Menu",
            Self::Custom => "Custom folder",
        }
    }

    /// Sort priority for deduplication: Steam entries carry launch metadata
    /// (appid) and win over duplicates; a folder the user added explicitly
    /// outranks automatically discovered duplicates.
    const fn priority(self) -> u8 {
        match self {
            Self::Steam => 0,
            Self::Custom => 1,
            Self::Exe => 2,
            Self::Registry => 3,
            Self::StartMenu => 4,
        }
    }
}

/// One discovered game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub name: String,
    pub source: GameSource,
    /// Steam appid when the game comes from a Steam library.
    pub appid: Option<u64>,
    /// Executable (or `.lnk`) to launch directly; `None` for Steam games
    /// (launched through the Steam URL instead).
    pub exe_path: Option<PathBuf>,
    /// Install directory (Steam `common/<installdir>` or the exe's folder).
    pub install_dir: Option<PathBuf>,
}

impl Game {
    /// Deduplication key: Steam appid when known, otherwise the normalized
    /// executable path.
    pub fn dedup_key(&self) -> String {
        if let Some(appid) = self.appid {
            format!("steam:{appid}")
        } else if let Some(exe) = &self.exe_path {
            format!("exe:{}", normalize_path_str(&exe.to_string_lossy()))
        } else if let Some(dir) = &self.install_dir {
            format!("dir:{}", normalize_path_str(&dir.to_string_lossy()))
        } else {
            format!("name:{}", self.name.trim().to_ascii_lowercase())
        }
    }

    /// One-line detail shown under the game name in the UI.
    pub fn display_detail(&self) -> String {
        match (self.appid, &self.exe_path, &self.install_dir) {
            (Some(appid), _, _) => format!("Steam · appid {appid}"),
            (None, Some(exe), _) => exe.to_string_lossy().into_owned(),
            (None, None, Some(dir)) => dir.to_string_lossy().into_owned(),
            (None, None, None) => self.source.label().to_owned(),
        }
    }
}

/// Normalizes a Windows path for deduplication: forward slashes become
/// backslashes, redundant separators collapse, trailing separators are
/// trimmed and the result is lowercased (Windows paths are
/// case-insensitive).
pub fn normalize_path_str(path: &str) -> String {
    let mut normalized = path.trim().replace('/', "\\");
    // Collapse runs of 3+ backslashes to 2 (preserves UNC `\\` prefix).
    while normalized.contains("\\\\\\") {
        normalized = normalized.replace("\\\\\\", "\\\\");
    }
    // Trim trailing separators, but keep a drive root like `C:\`.
    while normalized.len() > 3 && normalized.ends_with('\\') {
        normalized.pop();
    }
    normalized.to_ascii_lowercase()
}

/// Removes duplicates (same appid or same normalized exe path), preferring
/// Steam entries, and sorts the result alphabetically by name.
pub fn dedup_games(games: Vec<Game>) -> Vec<Game> {
    let mut sorted = games;
    sorted.sort_by(|a, b| {
        a.source.priority().cmp(&b.source.priority()).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    let mut seen: HashSet<String> = HashSet::new();
    let mut deduped: Vec<Game> = Vec::new();
    for game in sorted {
        if seen.insert(game.dedup_key()) {
            deduped.push(game);
        }
    }
    deduped.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    deduped
}

/// Builds the Steam launch URL for an appid. Returns `None` for invalid
/// appids (0 or above the 32-bit Steam range) instead of a bogus URL.
pub fn steam_launch_url(appid: u64) -> Option<String> {
    if appid == 0 || appid > u64::from(u32::MAX) {
        return None;
    }
    Some(format!("steam://rungameid/{appid}"))
}

// ---------------------------------------------------------------------------
// VDF (Valve Data Format) parsing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum VdfToken {
    Value(String),
    OpenBrace,
    CloseBrace,
}

/// Tokenizes VDF text: quoted strings (with `\"` / `\\` escapes), braces and
/// whitespace. Unquoted bare words are accepted as values too (lenient).
fn tokenize_vdf(input: &str) -> Vec<VdfToken> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '{' {
            tokens.push(VdfToken::OpenBrace);
            i += 1;
        } else if c == '}' {
            tokens.push(VdfToken::CloseBrace);
            i += 1;
        } else if c == '"' {
            i += 1;
            let mut value = String::new();
            while i < chars.len() && chars[i] != '"' {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    // VDF escapes: `\\` -> `\`, `\"` -> `"`.
                    value.push(chars[i + 1]);
                    i += 2;
                } else {
                    value.push(chars[i]);
                    i += 1;
                }
            }
            i += 1; // closing quote (or end of input)
            tokens.push(VdfToken::Value(value));
        } else {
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
            if !value.is_empty() {
                tokens.push(VdfToken::Value(value));
            }
        }
    }
    tokens
}

/// Collects every `key -> value` pair where the value is a plain string
/// (block values are skipped). Used for the flat keys we care about.
fn vdf_string_pairs(tokens: &[VdfToken]) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    let mut i = 0;
    while i + 1 < tokens.len() {
        if let (VdfToken::Value(key), VdfToken::Value(value)) = (&tokens[i], &tokens[i + 1]) {
            pairs.push((key.clone(), value.clone()));
            i += 2;
        } else {
            i += 1;
        }
    }
    pairs
}

/// Parses `libraryfolders.vdf` contents and returns every library path
/// found under a `"path"` key. Unknown/malformed input yields an empty
/// list instead of an error (a broken Steam install must not break scan).
pub fn parse_libraryfolders_vdf(contents: &str) -> Vec<PathBuf> {
    let tokens = tokenize_vdf(contents);
    vdf_string_pairs(&tokens)
        .into_iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("path"))
        .map(|(_, value)| PathBuf::from(value))
        .collect()
}

/// Parses one `appmanifest_*.acf` and returns `(appid, name, installdir)`.
/// Returns `None` when the appid is missing or not a valid number.
pub fn parse_appmanifest(contents: &str) -> Option<(u64, String, Option<PathBuf>)> {
    let tokens = tokenize_vdf(contents);
    let pairs = vdf_string_pairs(&tokens);
    let mut appid: Option<u64> = None;
    let mut name: Option<String> = None;
    let mut installdir: Option<PathBuf> = None;
    for (key, value) in pairs {
        if key.eq_ignore_ascii_case("appid") {
            appid = value.trim().parse::<u64>().ok();
        } else if key.eq_ignore_ascii_case("name") && !value.trim().is_empty() {
            name = Some(value);
        } else if key.eq_ignore_ascii_case("installdir") && !value.trim().is_empty() {
            installdir = Some(PathBuf::from(value));
        }
    }
    let appid = appid?;
    let name = name.unwrap_or_else(|| format!("Steam app {appid}"));
    Some((appid, name, installdir))
}

// ---------------------------------------------------------------------------
// Registry output parsing (pure, fixture-tested)
// ---------------------------------------------------------------------------

/// Splits one `reg query` data line into `(value name, value kind, data)`.
/// The columns are separated by runs of whitespace and the data itself may
/// contain spaces, so the split is done in two steps instead of with
/// `split_whitespace`.
fn split_reg_line(line: &str) -> Option<(&str, &str, &str)> {
    let line = line.trim();
    let (name, rest) = line.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let (kind, data) = rest.split_once(char::is_whitespace)?;
    Some((name, kind, data.trim_start()))
}

/// Parses `reg query <key> /v <value>` output and returns the value data.
/// Handles the `REG_SZ` / `REG_EXPAND_SZ` lines; anything else yields
/// `None`.
pub fn parse_reg_value_output(output: &str, value_name: &str) -> Option<String> {
    for line in output.lines() {
        let Some((name, _kind, data)) = split_reg_line(line) else {
            continue;
        };
        if !name.eq_ignore_ascii_case(value_name) {
            continue;
        }
        let data = data.trim();
        if !data.is_empty() {
            return Some(data.to_owned());
        }
    }
    None
}

/// Parses `reg query HKLM\...\Uninstall /s` output into
/// `(display_name, display_icon, install_location)` triples. Only entries
/// with a non-empty display name are returned.
pub fn parse_uninstall_output(output: &str) -> Vec<(String, Option<String>, Option<String>)> {
    type Entry = (String, Option<String>, Option<String>);
    let mut entries: Vec<Entry> = Vec::new();
    let mut current: Option<Entry> = None;
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("HKEY_") {
            if let Some(entry) = current.take() {
                if !entry.0.trim().is_empty() {
                    entries.push(entry);
                }
            }
            continue;
        }
        let Some((name, _kind, data)) = split_reg_line(line) else {
            continue;
        };
        let data = data.trim().to_owned();
        if name.eq_ignore_ascii_case("DisplayName") && !data.is_empty() {
            if let Some(entry) = current.take() {
                if !entry.0.trim().is_empty() {
                    entries.push(entry);
                }
            }
            current = Some((data, None, None));
        } else if let Some(entry) = current.as_mut() {
            if name.eq_ignore_ascii_case("DisplayIcon") && !data.is_empty() {
                entry.1 = Some(data);
            } else if name.eq_ignore_ascii_case("InstallLocation") && !data.is_empty() {
                entry.2 = Some(data);
            }
        }
    }
    if let Some(entry) = current.take() {
        if !entry.0.trim().is_empty() {
            entries.push(entry);
        }
    }
    entries
}

/// Extracts an executable path from a `DisplayIcon` value such as
/// `C:\Games\Foo\foo.exe,0` or `"C:\Games\Foo\foo.exe"`.
pub fn exe_from_display_icon(display_icon: &str) -> Option<PathBuf> {
    let mut value = display_icon.trim().trim_matches('"').to_owned();
    if let Some(comma) = value.find(',') {
        value.truncate(comma);
    }
    let value = value.trim().trim_matches('"');
    if value.is_empty() {
        return None;
    }
    let path = PathBuf::from(value);
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
    {
        Some(path)
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// Options controlling a library scan.
#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    /// User-selected folders scanned recursively for executables.
    pub custom_folders: Vec<PathBuf>,
}

/// Scans every enabled source and returns the deduplicated game list.
/// Never fails: a missing Steam install, unreadable registry or absent
/// folder simply contributes nothing.
pub fn scan_games(options: &ScanOptions) -> Vec<Game> {
    let mut games = Vec::new();
    #[cfg(target_os = "windows")]
    {
        for library in discover_steam_libraries() {
            games.extend(scan_steam_library(&library));
        }
        games.extend(scan_uninstall_registry());
        games.extend(scan_start_menu());
    }
    for folder in &options.custom_folders {
        games.extend(scan_custom_folder(folder));
    }
    dedup_games(games)
}

/// Reads one Steam library folder (`steamapps/appmanifest_*.acf`).
pub fn scan_steam_library(library_path: &Path) -> Vec<Game> {
    let steamapps = library_path.join("steamapps");
    let Ok(entries) = std::fs::read_dir(&steamapps) else {
        return Vec::new();
    };
    let mut games = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_manifest = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("appmanifest_") && name.ends_with(".acf"));
        if !is_manifest {
            continue;
        }
        let Ok(contents) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some((appid, name, installdir)) = parse_appmanifest(&contents) else {
            continue;
        };
        let install_dir = installdir.map(|dir| steamapps.join("common").join(dir));
        games.push(Game {
            name,
            source: GameSource::Steam,
            appid: Some(appid),
            exe_path: None,
            install_dir,
        });
    }
    games
}

/// Recursively scans a user-selected folder for `.exe` files (depth
/// limited to 3 to avoid walking entire drives).
pub fn scan_custom_folder(folder: &Path) -> Vec<Game> {
    let mut games = Vec::new();
    let mut stack: Vec<(PathBuf, u8)> = vec![(folder.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < 3 {
                    stack.push((path, depth + 1));
                }
            } else if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                let name = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("Game")
                    .to_owned();
                let parent = path.parent().map(Path::to_path_buf);
                games.push(Game {
                    name,
                    source: GameSource::Custom,
                    appid: None,
                    exe_path: Some(path),
                    install_dir: parent,
                });
            }
        }
    }
    games
}

#[cfg(target_os = "windows")]
fn run_reg_query(args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("reg").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(target_os = "windows")]
fn discover_steam_libraries() -> Vec<PathBuf> {
    let mut libraries: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let push = |path: PathBuf, libraries: &mut Vec<PathBuf>, seen: &mut HashSet<String>| {
        if path.join("steamapps").is_dir()
            && seen.insert(normalize_path_str(&path.to_string_lossy()))
        {
            libraries.push(path);
        }
    };

    // Steam install location from the registry (per-user, then machine).
    for (key, value) in [
        ("HKCU\\Software\\Valve\\Steam", "SteamPath"),
        ("HKLM\\Software\\WOW6432Node\\Valve\\Steam", "InstallPath"),
        ("HKLM\\Software\\Valve\\Steam", "InstallPath"),
    ] {
        if let Some(output) = run_reg_query(&["query", key, "/v", value]) {
            if let Some(path) = parse_reg_value_output(&output, value) {
                push(PathBuf::from(path), &mut libraries, &mut seen);
            }
        }
    }
    // Common default locations.
    for base in [
        std::env::var_os("ProgramFiles(x86)"),
        std::env::var_os("ProgramFiles"),
    ]
    .into_iter()
    .flatten()
    {
        push(PathBuf::from(base).join("Steam"), &mut libraries, &mut seen);
    }
    // Extra libraries declared in libraryfolders.vdf.
    let mut extra: Vec<PathBuf> = Vec::new();
    for library in &libraries {
        let vdf = library.join("steamapps").join("libraryfolders.vdf");
        if let Ok(contents) = std::fs::read_to_string(&vdf) {
            extra.extend(parse_libraryfolders_vdf(&contents));
        }
    }
    for path in extra {
        push(path, &mut libraries, &mut seen);
    }
    libraries
}

#[cfg(target_os = "windows")]
fn scan_uninstall_registry() -> Vec<Game> {
    let mut games = Vec::new();
    for key in [
        "HKLM\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        "HKLM\\Software\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
    ] {
        let Some(output) = run_reg_query(&["query", key, "/s"]) else {
            continue;
        };
        for (name, icon, location) in parse_uninstall_output(&output) {
            let exe = icon
                .as_deref()
                .and_then(exe_from_display_icon)
                .filter(|path| path.is_file());
            if let Some(exe) = exe {
                let install_dir = location
                    .map(PathBuf::from)
                    .or_else(|| exe.parent().map(Path::to_path_buf));
                games.push(Game {
                    name,
                    source: GameSource::Registry,
                    appid: None,
                    exe_path: Some(exe),
                    install_dir,
                });
            }
        }
    }
    games
}

#[cfg(target_os = "windows")]
fn scan_start_menu() -> Vec<Game> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(program_data) = std::env::var_os("ProgramData") {
        roots.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    let mut games = Vec::new();
    for root in roots {
        let mut stack: Vec<(PathBuf, u8)> = vec![(root, 0)];
        while let Some((dir, depth)) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth < 2 {
                        stack.push((path, depth + 1));
                    }
                } else if path.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("exe")
                }) {
                    let name = path
                        .file_stem()
                        .and_then(|stem| stem.to_str())
                        .unwrap_or("Game")
                        .to_owned();
                    games.push(Game {
                        name,
                        source: GameSource::StartMenu,
                        appid: None,
                        exe_path: Some(path.clone()),
                        install_dir: path.parent().map(Path::to_path_buf),
                    });
                }
            }
        }
    }
    games
}

// ---------------------------------------------------------------------------
// Launching
// ---------------------------------------------------------------------------

/// Launches a game: Steam games through their `steam://` URL, standalone
/// executables directly with the executable's folder as working directory,
/// and `.lnk` shortcuts through the shell.
pub fn launch_game(game: &Game) -> Result<()> {
    if let Some(appid) = game.appid {
        let url = steam_launch_url(appid)
            .with_context(|| format!("invalid Steam appid {appid} for {:?}", game.name))?;
        return launch_url(&url);
    }
    let Some(exe) = &game.exe_path else {
        bail!("game {:?} has no launch target", game.name);
    };
    if !exe.is_file() {
        bail!("executable not found: {}", exe.display());
    }
    if exe
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
    {
        return launch_url(&exe.to_string_lossy());
    }
    let working_dir = exe.parent().map(Path::to_path_buf);
    let mut command = std::process::Command::new(exe);
    if let Some(dir) = working_dir {
        command.current_dir(dir);
    }
    command
        .spawn()
        .with_context(|| format!("could not start {}", exe.display()))?;
    Ok(())
}

#[cfg(target_os = "windows")]
fn launch_url(url: &str) -> Result<()> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn()
        .with_context(|| format!("could not open {url}"))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn launch_url(url: &str) -> Result<()> {
    bail!("URL launching is only supported on Windows (tried {url})")
}

// ---------------------------------------------------------------------------
// In-memory scan cache (R6: never rescan on every access)
// ---------------------------------------------------------------------------

/// Caches the last scan result. The cache is considered fresh for `ttl`
/// after a scan; callers must call [`LibraryCache::invalidate`] (e.g. from
/// the Rescan button) to force a fresh scan.
pub struct LibraryCache {
    games: Vec<Game>,
    scanned_at: Option<Instant>,
    ttl: Duration,
}

impl LibraryCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            games: Vec::new(),
            scanned_at: None,
            ttl,
        }
    }

    /// Returns the cached games, scanning first when the cache is empty or
    /// older than the TTL.
    pub fn get_or_scan(&mut self, options: &ScanOptions) -> &[Game] {
        let fresh = self.scanned_at.is_some_and(|at| at.elapsed() < self.ttl);
        if !fresh {
            self.games = scan_games(options);
            self.scanned_at = Some(Instant::now());
        }
        &self.games
    }

    /// Drops the cached result so the next access rescans.
    pub fn invalidate(&mut self) {
        self.scanned_at = None;
    }

    /// The cached games without triggering a scan (empty before first scan).
    pub fn cached(&self) -> &[Game] {
        &self.games
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    const LIBRARYFOLDERS_FIXTURE: &str = r#""libraryfolders"
{
    "0"
    {
        "path"    "C:\\Program Files (x86)\\Steam"
    }
    "1"
    {
        "path"    "D:\\SteamLibrary"
    }
    "2"
    {
        "path"    "E:\\Games\\Steam"
    }
}
"#;

    const APPMANIFEST_FIXTURE: &str = r#""AppState"
{
    "appid"         "570"
    "name"          "Dota 2"
    "installdir"    "dota 2"
    "stateflags"    "4"
}
"#;

    #[test]
    fn parses_libraryfolders_vdf_to_library_paths() {
        let paths = parse_libraryfolders_vdf(LIBRARYFOLDERS_FIXTURE);
        assert_eq!(
            paths,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary"),
                PathBuf::from(r"E:\Games\Steam"),
            ]
        );
    }

    #[test]
    fn parses_appmanifest_to_appid_name_and_installdir() {
        let parsed = parse_appmanifest(APPMANIFEST_FIXTURE);
        assert_eq!(
            parsed,
            Some((570, "Dota 2".to_owned(), Some(PathBuf::from("dota 2"))))
        );
    }

    #[test]
    fn appmanifest_without_a_numeric_appid_is_rejected() {
        assert_eq!(parse_appmanifest(r#""AppState" { "name" "No Id" }"#), None);
        assert_eq!(
            parse_appmanifest(r#""AppState" { "appid" "not-a-number" "name" "X" }"#),
            None
        );
    }

    #[test]
    fn vdf_escapes_are_unescaped() {
        let parsed = parse_appmanifest(
            r#""AppState" { "appid" "42" "name" "C:\\Games\\Foo" "installdir" "foo" }"#,
        );
        assert_eq!(parsed.unwrap().1, r"C:\Games\Foo");
    }

    #[test]
    fn malformed_vdf_yields_no_libraries_instead_of_panicking() {
        assert!(parse_libraryfolders_vdf("").is_empty());
        assert!(parse_libraryfolders_vdf("{{{").is_empty());
        assert_eq!(parse_appmanifest(""), None);
    }

    #[test]
    fn path_normalization_unifies_separators_case_and_trailing_slashes() {
        assert_eq!(
            normalize_path_str(r"C:\Games\Foo\"),
            normalize_path_str("c:/games/foo")
        );
        assert_eq!(normalize_path_str(r"C:\Games\Foo"), r"c:\games\foo");
        // Drive root keeps its separator.
        assert_eq!(normalize_path_str(r"C:\"), r"c:\");
    }

    #[test]
    fn duplicates_are_removed_by_appid_and_by_exe_path() {
        let steam = Game {
            name: "Dota 2".to_owned(),
            source: GameSource::Steam,
            appid: Some(570),
            exe_path: None,
            install_dir: Some(PathBuf::from(r"D:\SteamLibrary\steamapps\common\dota 2")),
        };
        let steam_again = Game {
            name: "Dota 2 (copy)".to_owned(),
            source: GameSource::Steam,
            appid: Some(570),
            exe_path: None,
            install_dir: None,
        };
        let exe = Game {
            name: "Indie".to_owned(),
            source: GameSource::Custom,
            appid: None,
            exe_path: Some(PathBuf::from(r"C:\Games\Indie\indie.exe")),
            install_dir: None,
        };
        let exe_same_path = Game {
            name: "Indie dup".to_owned(),
            source: GameSource::Registry,
            appid: None,
            exe_path: Some(PathBuf::from("c:/games/indie/indie.exe")),
            install_dir: None,
        };
        let deduped = dedup_games(vec![steam, steam_again, exe, exe_same_path]);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].name, "Dota 2");
        assert_eq!(deduped[1].name, "Indie");
        // The user-selected folder wins over the registry duplicate of the
        // same executable path.
        assert_eq!(deduped[1].source, GameSource::Custom);
    }

    #[test]
    fn steam_url_is_built_for_valid_appids_and_rejected_otherwise() {
        assert_eq!(
            steam_launch_url(570).as_deref(),
            Some("steam://rungameid/570")
        );
        assert_eq!(steam_launch_url(0), None);
        assert_eq!(steam_launch_url(u64::from(u32::MAX) + 1), None);
    }

    #[test]
    fn reg_value_output_parses_the_requested_value() {
        let output = "\r\nHKEY_CURRENT_USER\\Software\\Valve\\Steam\r\n    SteamPath    REG_SZ    C:\\Program Files (x86)\\Steam\r\n";
        assert_eq!(
            parse_reg_value_output(output, "SteamPath").as_deref(),
            Some(r"C:\Program Files (x86)\Steam")
        );
        assert_eq!(parse_reg_value_output(output, "Missing"), None);
        assert_eq!(parse_reg_value_output("", "SteamPath"), None);
    }

    #[test]
    fn uninstall_output_parses_display_entries() {
        let output = "\
HKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Foo\r\n    DisplayName    REG_SZ    Foo Game\r\n    DisplayIcon    REG_SZ    C:\\Games\\Foo\\foo.exe,0\r\n    InstallLocation    REG_SZ    C:\\Games\\Foo\r\n\r\nHKEY_LOCAL_MACHINE\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Bar\r\n    DisplayName    REG_SZ    Bar Tool\r\n";
        let entries = parse_uninstall_output(output);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "Foo Game");
        assert_eq!(entries[0].1.as_deref(), Some(r"C:\Games\Foo\foo.exe,0"));
        assert_eq!(entries[0].2.as_deref(), Some(r"C:\Games\Foo"));
        assert_eq!(entries[1].0, "Bar Tool");
        assert_eq!(entries[1].1, None);
    }

    #[test]
    fn display_icon_yields_only_executable_paths() {
        assert_eq!(
            exe_from_display_icon(r"C:\Games\Foo\foo.exe,0"),
            Some(PathBuf::from(r"C:\Games\Foo\foo.exe"))
        );
        assert_eq!(
            exe_from_display_icon(r#""C:\Games\Foo\foo.exe""#),
            Some(PathBuf::from(r"C:\Games\Foo\foo.exe"))
        );
        assert_eq!(exe_from_display_icon(r"C:\Games\Foo\foo.dll"), None);
        assert_eq!(exe_from_display_icon(""), None);
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-games-{tag}-{}-{nonce}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn cache_serves_the_same_scan_until_invalidated() {
        let dir = temp_dir("cache");
        std::fs::write(dir.join("first.exe"), b"x").expect("write fake exe");
        let options = ScanOptions {
            custom_folders: vec![dir.clone()],
        };
        let count_custom = |cache: &mut LibraryCache| {
            cache
                .get_or_scan(&options)
                .iter()
                .filter(|game| game.source == GameSource::Custom)
                .count()
        };
        let mut cache = LibraryCache::new(Duration::from_secs(300));
        assert_eq!(count_custom(&mut cache), 1);
        // A new file appears, but the fresh cache still returns one game.
        std::fs::write(dir.join("second.exe"), b"x").expect("write fake exe");
        assert_eq!(count_custom(&mut cache), 1);
        cache.invalidate();
        assert_eq!(count_custom(&mut cache), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_of_a_missing_custom_folder_is_empty_not_an_error() {
        assert!(scan_custom_folder(Path::new("/nonexistent-titan-test-folder")).is_empty());
    }

    #[test]
    fn launching_a_game_without_a_target_fails_cleanly() {
        let game = Game {
            name: "Ghost".to_owned(),
            source: GameSource::Custom,
            appid: None,
            exe_path: None,
            install_dir: None,
        };
        assert!(launch_game(&game).is_err());
    }
}
