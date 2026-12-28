//! Game library discovery and launching (ticket 03).
//!
//! Scan sources, in priority order:
//! 1. Steam libraries (`steamapps/libraryfolders.vdf` +
//!    `steamapps/appmanifest_*.acf` in every library)`;
//! 2. user-selected folders from `settings.toml`
//!    (`game_library_folders`): a folder holding `steamapps/` is parsed as
//!    a Steam library, otherwise its top-level `.exe` files are listed;
//! 3. the Windows uninstall registry (`HKLM`/`HKCU` `...\Uninstall`,
//!    including the WOW6432Node view), when an executable can be resolved;
//! 4. Start-menu shortcuts (`.lnk`), skipping the standard Windows
//!    utility folders.
//!
//! The scan result is cached in `game-library.toml` next to
//! `settings.toml` (see [`LibraryCache`]); the UI shows the cache
//! immediately and only rescans on demand or when the cache is stale, so
//! startup never pays a full scan every time (R6).
//!
//! Parsing, path normalization, deduplication and launch-plan building
//! are pure functions operating on strings, which keeps them testable on
//! any host; only the actual filesystem/registry/Win32 launch calls are
//! platform-gated.

use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};
use tracing::warn;

pub const CACHE_FILE_NAME: &str = "game-library.toml";
/// A cached library older than this is rescanned automatically at startup.
pub const CACHE_MAX_AGE_SECS: i64 = 7 * 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameKind {
    Steam,
    Executable,
    Shortcut,
}

impl GameKind {
    pub fn source_label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Executable => "Installed app",
            Self::Shortcut => "Start menu",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    /// Stable identity: `steam:<appid>`, `exe:<normalized path>` or
    /// `lnk:<normalized path>`. Used by the UI, sessions and specs.
    pub id: String,
    pub name: String,
    pub kind: GameKind,
    pub appid: Option<u32>,
    /// Full path of the primary executable (standalone/uninstall games).
    /// Steam entries usually leave this empty and rely on
    /// `install_dir` + `exe_names`.
    pub exe_path: Option<String>,
    pub install_dir: Option<String>,
    pub shortcut_path: Option<String>,
    /// Lower-cased executable file names found at the top level of the
    /// install directory; used to recognize the running process
    /// (ticket 04). Empty when unknown.
    #[serde(default)]
    pub exe_names: Vec<String>,
    /// Human-readable scan source shown in the UI.
    pub source: String,
}

impl GameEntry {
    pub fn steam(
        appid: u32,
        name: String,
        install_dir: Option<String>,
        exe_names: Vec<String>,
    ) -> Self {
        Self {
            id: format!("steam:{appid}"),
            name,
            kind: GameKind::Steam,
            appid: Some(appid),
            exe_path: None,
            install_dir,
            shortcut_path: None,
            exe_names,
            source: GameKind::Steam.source_label().to_owned(),
        }
    }

    pub fn executable(name: String, exe_path: String, source: &str) -> Self {
        let exe_names = file_name_lower(&exe_path).into_iter().collect();
        Self {
            id: format!("exe:{}", normalize_path_key(&exe_path)),
            name,
            kind: GameKind::Executable,
            appid: None,
            install_dir: parent_dir_str(&exe_path).into(),
            exe_path: Some(exe_path),
            shortcut_path: None,
            exe_names,
            source: source.to_owned(),
        }
    }

    pub fn shortcut(name: String, shortcut_path: String) -> Self {
        Self {
            id: format!("lnk:{}", normalize_path_key(&shortcut_path)),
            name,
            kind: GameKind::Shortcut,
            appid: None,
            exe_path: None,
            install_dir: None,
            shortcut_path: Some(shortcut_path),
            exe_names: Vec::new(),
            source: GameKind::Shortcut.source_label().to_owned(),
        }
    }

    /// Deduplication key (R4): Steam appid wins, then the normalized
    /// executable path, then the normalized shortcut path.
    pub fn dedup_key(&self) -> String {
        if let Some(appid) = self.appid {
            format!("steam:{appid}")
        } else if let Some(exe) = &self.exe_path {
            format!("exe:{}", normalize_path_key(exe))
        } else if let Some(shortcut) = &self.shortcut_path {
            format!("lnk:{}", normalize_path_key(shortcut))
        } else {
            format!("name:{}", self.name.to_lowercase())
        }
    }

    /// One-line UI detail: source plus appid or folder.
    pub fn detail(&self) -> String {
        if let Some(appid) = self.appid {
            format!("{} · App {}", self.source, appid)
        } else if let Some(dir) = &self.install_dir {
            format!("{} · {}", self.source, dir)
        } else {
            self.source.clone()
        }
    }
}

/// Lower-cased final path component of a Windows- or Unix-style path
/// string, without any extension stripping.
pub fn file_name_lower(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let name = trimmed.rsplit(['\\', '/']).next()?;
    let name = name.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_lowercase())
    }
}

/// Parent directory of a path string (either separator), or `"."` when
/// there is none. Used as the working directory for direct exe launches.
pub fn parent_dir_str(path: &str) -> String {
    match path.rfind(['\\', '/']) {
        Some(index) if index > 0 => path[..index].to_owned(),
        _ => ".".to_owned(),
    }
}

/// Lexically normalized identity form of a path string (R4): unified
/// separators, lower case, no duplicate or trailing slashes, `.`/`..`
/// segments resolved lexically. Pure string work so Windows paths can be
/// tested on any host.
pub fn normalize_path_key(raw: &str) -> String {
    let unified = raw.trim().replace('\\', "/");
    let mut segments: Vec<&str> = Vec::new();
    for segment in unified.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                let above_drive = matches!(segments.last(), Some(last) if last.ends_with(':'));
                if !segments.is_empty() && !above_drive {
                    segments.pop();
                }
            }
            other => segments.push(other),
        }
    }
    segments.join("/").to_lowercase()
}

/// Removes duplicates (R4) keeping the first occurrence, so earlier
/// (higher-priority) scan sources win. An executable entry that lives
/// inside a kept Steam game's install directory is also dropped: Steam
/// already lists that game by appid.
pub fn dedupe_games(games: Vec<GameEntry>) -> Vec<GameEntry> {
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut steam_dirs: Vec<String> = Vec::new();
    let mut out: Vec<GameEntry> = Vec::new();
    for game in games {
        if game.kind == GameKind::Steam {
            if let Some(dir) = &game.install_dir {
                let key = normalize_path_key(dir);
                if !key.is_empty() && !steam_dirs.contains(&key) {
                    steam_dirs.push(key);
                }
            }
        } else if let Some(exe) = &game.exe_path {
            let normalized = normalize_path_key(exe);
            let shadowed = steam_dirs
                .iter()
                .any(|dir| normalized == *dir || normalized.starts_with(&format!("{dir}/")));
            if shadowed {
                continue;
            }
        }
        if seen_keys.insert(game.dedup_key()) {
            out.push(game);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Valve KeyValues (VDF) parsing — libraryfolders.vdf and appmanifest_*.acf
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum VdfValue {
    Str(String),
    Object(Vec<(String, VdfValue)>),
}

impl VdfValue {
    fn get<'a>(&'a self, key: &str) -> Option<&'a VdfValue> {
        match self {
            Self::Object(entries) => entries
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v),
            Self::Str(_) => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            Self::Object(_) => None,
        }
    }
}

struct VdfParser<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
}

impl<'a> VdfParser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            chars: text.chars().peekable(),
        }
    }

    fn skip_trivia(&mut self) {
        loop {
            match self.chars.peek() {
                Some(c) if c.is_whitespace() => {
                    self.chars.next();
                }
                Some('/') => {
                    // Line comment: consume through end of line.
                    let mut clone = self.chars.clone();
                    clone.next();
                    if clone.peek() == Some(&'/') {
                        self.chars.next();
                        while let Some(c) = self.chars.next() {
                            if c == '\n' {
                                break;
                            }
                        }
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_trivia();
        self.chars.peek().copied()
    }

    fn token(&mut self) -> Option<String> {
        self.skip_trivia();
        match self.chars.peek().copied()? {
            '"' => {
                self.chars.next();
                let mut out = String::new();
                while let Some(c) = self.chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match self.chars.next() {
                            Some(escaped) => {
                                out.push(match escaped {
                                    'n' => '\n',
                                    't' => '\t',
                                    other => other,
                                });
                            }
                            None => out.push('\\'),
                        },
                        other => out.push(other),
                    }
                }
                Some(out)
            }
            '{' | '}' => {
                let brace = self.chars.next()?;
                Some(brace.to_string())
            }
            _ => {
                let mut out = String::new();
                while let Some(c) = self.chars.peek().copied() {
                    if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                        break;
                    }
                    out.push(c);
                    self.chars.next();
                }
                if out.is_empty() { None } else { Some(out) }
            }
        }
    }

    /// Parses `key value` / `key { ... }` pairs until `}` or EOF.
    /// Returns `None` only when no pair was read at all.
    fn object_body(&mut self) -> Option<VdfValue> {
        let mut entries: Vec<(String, VdfValue)> = Vec::new();
        loop {
            let Some(key) = self.token() else { break };
            if key == "}" {
                break;
            }
            if key == "{" {
                continue;
            }
            match self.peek() {
                Some('{') => {
                    self.token();
                    match self.object_body() {
                        Some(child) => entries.push((key, child)),
                        None => entries.push((key, VdfValue::Object(Vec::new()))),
                    }
                }
                Some(_) => match self.token() {
                    Some(value) => entries.push((key, VdfValue::Str(value))),
                    None => break,
                },
                None => break,
            }
        }
        if entries.is_empty() {
            None
        } else {
            Some(VdfValue::Object(entries))
        }
    }
}

fn parse_vdf(text: &str) -> Option<VdfValue> {
    VdfParser::new(text).object_body()
}

/// Extracts library folder paths from `libraryfolders.vdf` contents.
/// Supports both the current format (numeric keys holding objects with a
/// `path` entry) and the legacy format (numeric keys holding the path
/// directly).
pub fn library_paths_from_vdf(text: &str) -> Vec<String> {
    let Some(root) = parse_vdf(text) else {
        return Vec::new();
    };
    let Some(folders) = root.get("libraryfolders").or(Some(&root)) else {
        return Vec::new();
    };
    let VdfValue::Object(entries) = folders else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for (_, value) in entries {
        let path = value
            .get("path")
            .and_then(VdfValue::as_str)
            .or_else(|| value.as_str());
        if let Some(path) = path {
            let path = path.trim();
            if !path.is_empty() {
                paths.push(path.to_owned());
            }
        }
    }
    paths
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestGame {
    pub appid: u32,
    pub name: String,
    pub installdir: String,
}

/// Parses one `appmanifest_<appid>.acf` file.
pub fn parse_appmanifest(text: &str) -> Option<ManifestGame> {
    let root = parse_vdf(text)?;
    let app_state = root.get("AppState").unwrap_or(&root);
    let appid: u32 = app_state.get("appid")?.as_str()?.trim().parse().ok()?;
    if appid == 0 {
        return None;
    }
    let name = app_state.get("name")?.as_str()?.trim().to_owned();
    if name.is_empty() {
        return None;
    }
    let installdir = app_state
        .get("installdir")
        .and_then(VdfValue::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    Some(ManifestGame {
        appid,
        name,
        installdir,
    })
}

// ---------------------------------------------------------------------------
// Launching
// ---------------------------------------------------------------------------

/// `steam://rungameid/<appid>` for a valid appid (R2); `None` for 0.
pub fn steam_launch_url(appid: u32) -> Option<String> {
    if appid == 0 {
        return None;
    }
    Some(format!("steam://rungameid/{appid}"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchPlan {
    SteamUrl(String),
    Executable {
        program: String,
        working_dir: String,
    },
    Shortcut {
        path: String,
    },
}

/// Builds the launch plan for a library entry (pure; no process started).
pub fn launch_plan(game: &GameEntry) -> Option<LaunchPlan> {
    if let Some(appid) = game.appid {
        return steam_launch_url(appid).map(LaunchPlan::SteamUrl);
    }
    if let Some(exe) = &game.exe_path {
        if exe.trim().is_empty() {
            return None;
        }
        let working_dir = game
            .install_dir
            .clone()
            .filter(|dir| !dir.trim().is_empty())
            .unwrap_or_else(|| parent_dir_str(exe));
        return Some(LaunchPlan::Executable {
            program: exe.clone(),
            working_dir,
        });
    }
    if let Some(shortcut) = &game.shortcut_path {
        if shortcut.trim().is_empty() {
            return None;
        }
        return Some(LaunchPlan::Shortcut {
            path: shortcut.clone(),
        });
    }
    None
}

/// Executes a launch plan. Steam URLs and shortcuts go through the
/// shell; standalone executables are spawned directly with their
/// install folder as the working directory (R3).
pub fn execute_launch(plan: &LaunchPlan) -> Result<(), String> {
    match plan {
        LaunchPlan::SteamUrl(url) => shell_open(url, None),
        LaunchPlan::Shortcut { path } => shell_open(path, None),
        LaunchPlan::Executable {
            program,
            working_dir,
        } => std::process::Command::new(program)
            .current_dir(working_dir)
            .spawn()
            .map(|_| ())
            .map_err(|error| format!("could not start {program}: {error}")),
    }
}

#[cfg(windows)]
fn shell_open(file: &str, _working_dir: Option<&str>) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let operation = wide("open");
    let target = wide(file);
    let empty = wide("");
    // SAFETY: all pointers reference live, NUL-terminated UTF-16 buffers
    // for the duration of the call; the window handle is null.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            operation.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            empty.as_ptr(),
            1, // SW_SHOWNORMAL
        )
    };
    // ShellExecuteW returns a value > 32 on success.
    if (result as isize) > 32 {
        Ok(())
    } else {
        Err(format!(
            "ShellExecute failed for {file} (code {})",
            result as isize
        ))
    }
}

#[cfg(not(windows))]
fn shell_open(file: &str, _working_dir: Option<&str>) -> Result<(), String> {
    Err(format!(
        "opening {file} through the desktop shell is only implemented on Windows"
    ))
}

// ---------------------------------------------------------------------------
// Small pure helpers for registry-style values
// ---------------------------------------------------------------------------

/// Expands `%VAR%` environment references when the lookup knows the
/// variable; unknown references are left untouched.
pub fn expand_env_vars(input: &str, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                match lookup(name) {
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push_str(&rest[start..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Strips quotes and the trailing `,<index>` from a `DisplayIcon` value,
/// keeping the executable path.
pub fn exe_from_display_icon(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    let candidate = match trimmed.rfind(",") {
        Some(comma)
            if trimmed[comma + 1..]
                .trim()
                .chars()
                .all(|c| c.is_ascii_digit() || c == '-') =>
        {
            trimmed[..comma].trim()
        }
        _ => trimmed,
    };
    if candidate.to_lowercase().ends_with(".exe") && !candidate.is_empty() {
        Some(candidate.to_owned())
    } else {
        None
    }
}

/// Extracts the executable path from an uninstall command when it is
/// quoted, or up to the first `.exe` for unquoted commands. MSI-style
/// commands (`MsiExec.exe /I{...}`) yield `None` because that is the
/// installer, not the game.
pub fn exe_from_uninstall_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = trimmed.strip_prefix('"') {
        match rest.find('"') {
            Some(end) => &rest[..end],
            None => rest,
        }
    } else {
        let lower = trimmed.to_lowercase();
        let Some(end) = lower.find(".exe") else {
            return None;
        };
        &trimmed[..end + 4]
    };
    let lower = candidate.to_lowercase();
    if !lower.ends_with(".exe") || lower.ends_with("msiexec.exe") {
        return None;
    }
    Some(candidate.to_owned())
}

// ---------------------------------------------------------------------------
// Cache
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryCache {
    pub version: u32,
    pub scanned_at_epoch: i64,
    pub games: Vec<GameEntry>,
}

impl LibraryCache {
    pub fn new(games: Vec<GameEntry>, scanned_at_epoch: i64) -> Self {
        Self {
            version: 1,
            scanned_at_epoch,
            games,
        }
    }

    pub fn is_fresh(&self, now_epoch: i64, max_age_secs: i64) -> bool {
        now_epoch.saturating_sub(self.scanned_at_epoch) < max_age_secs
            && self.scanned_at_epoch <= now_epoch
    }
}

pub fn cache_path() -> Option<PathBuf> {
    crate::store::app_data_file(CACHE_FILE_NAME)
}

pub fn load_cache() -> Option<LibraryCache> {
    let path = cache_path()?;
    crate::store::load_toml(&path)
}

/// Persists the library cache. Failures are soft (logged by caller);
/// the in-memory library stays usable without a cache file.
pub fn save_cache(cache: &LibraryCache) -> Result<(), String> {
    let path = cache_path()
        .ok_or_else(|| "could not determine the application data directory".to_owned())?;
    crate::store::save_toml_atomic(&path, cache)
}

// ---------------------------------------------------------------------------
// Scanning (filesystem / registry). Order = dedupe priority.
// ---------------------------------------------------------------------------

pub fn scan_library(user_folders: &[String]) -> Vec<GameEntry> {
    let mut games: Vec<GameEntry> = Vec::new();
    games.extend(scan_steam_libraries());
    games.extend(scan_user_folders(user_folders));
    games.extend(scan_uninstall_registry());
    games.extend(scan_start_menu());
    let mut games = dedupe_games(games);
    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    games
}

/// Parses every `appmanifest_*.acf` under `<library>/steamapps`.
fn parse_steamapps_dir(steamapps: &Path) -> Vec<GameEntry> {
    let Ok(entries) = fs::read_dir(steamapps) else {
        return Vec::new();
    };
    let mut games = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_lowercase();
        if !lower.starts_with("appmanifest_") || !lower.ends_with(".acf") {
            continue;
        }
        let Ok(text) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let Some(manifest) = parse_appmanifest(&text) else {
            warn!(file = %name, "skipping unparseable Steam manifest");
            continue;
        };
        let install_dir = if manifest.installdir.is_empty() {
            None
        } else {
            Some(
                steamapps
                    .join("common")
                    .join(&manifest.installdir)
                    .to_string_lossy()
                    .to_string(),
            )
        };
        let exe_names = install_dir
            .as_deref()
            .map(|dir| top_level_exe_names(Path::new(dir)))
            .unwrap_or_default();
        games.push(GameEntry::steam(
            manifest.appid,
            manifest.name,
            install_dir,
            exe_names,
        ));
    }
    games
}

/// Lower-cased `.exe` file names directly inside `dir` (capped), used
/// later to recognize the running game process.
fn top_level_exe_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("exe"))
                .unwrap_or(false)
        {
            if let Some(name) = file_name_lower(&path.to_string_lossy()) {
                names.push(name);
            }
        }
        if names.len() >= 32 {
            break;
        }
    }
    names.sort();
    names
}

fn scan_steam_libraries() -> Vec<GameEntry> {
    let mut libraries: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut add_library =
        |path: PathBuf, seen: &mut HashSet<String>, libraries: &mut Vec<PathBuf>| {
            if seen.insert(normalize_path_key(&path.to_string_lossy())) {
                libraries.push(path);
            }
        };
    for root in steam_root_candidates() {
        if !root.join("steamapps").is_dir() {
            continue;
        }
        add_library(root.clone(), &mut seen, &mut libraries);
        let vdf = root.join("steamapps").join("libraryfolders.vdf");
        if let Ok(text) = fs::read_to_string(&vdf) {
            for path in library_paths_from_vdf(&text) {
                add_library(PathBuf::from(path), &mut seen, &mut libraries);
            }
        }
    }
    let mut games = Vec::new();
    for library in libraries {
        games.extend(parse_steamapps_dir(&library.join("steamapps")));
    }
    games
}

fn steam_root_candidates() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        for (hive_name, subkey, value) in [
            ("HKCU", "Software\\Valve\\Steam", "SteamPath"),
            ("HKLM", "SOFTWARE\\WOW6432Node\\Valve\\Steam", "InstallPath"),
            ("HKLM", "SOFTWARE\\Valve\\Steam", "InstallPath"),
        ] {
            if let Some(path) = registry_string(hive_name, subkey, value) {
                roots.push(PathBuf::from(path));
            }
        }
    }
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Ok(base) = std::env::var(var) {
            roots.push(PathBuf::from(base).join("Steam"));
        }
    }
    roots
}

fn scan_user_folders(folders: &[String]) -> Vec<GameEntry> {
    let mut games = Vec::new();
    for folder in folders {
        let path = PathBuf::from(folder.trim());
        if !path.is_dir() {
            continue;
        }
        let steamapps = path.join("steamapps");
        if steamapps.is_dir() {
            games.extend(parse_steamapps_dir(&steamapps));
            continue;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let exe = entry.path();
            if !exe.is_file()
                || !exe
                    .extension()
                    .map(|ext| ext.eq_ignore_ascii_case("exe"))
                    .unwrap_or(false)
            {
                continue;
            }
            let name = exe
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
                .unwrap_or_else(|| "Game".to_owned());
            games.push(GameEntry::executable(
                name,
                exe.to_string_lossy().to_string(),
                "Folder",
            ));
        }
    }
    games
}

/// Start-menu folders whose contents are Windows utilities, not games.
const START_MENU_DENYLIST: &[&str] = &[
    "accessories",
    "administrative tools",
    "maintenance",
    "startup",
    "windows accessories",
];

fn scan_start_menu() -> Vec<GameEntry> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        roots.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    let program_data =
        std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".to_owned());
    roots.push(
        PathBuf::from(program_data)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs"),
    );

    let mut games = Vec::new();
    for root in roots {
        let mut stack = vec![root];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let dir_name = entry.file_name().to_string_lossy().to_lowercase();
                    if !START_MENU_DENYLIST.contains(&dir_name.as_str()) {
                        stack.push(path);
                    }
                } else if path
                    .extension()
                    .map(|ext| ext.eq_ignore_ascii_case("lnk"))
                    .unwrap_or(false)
                {
                    let name = path
                        .file_stem()
                        .map(|stem| stem.to_string_lossy().to_string())
                        .unwrap_or_else(|| "Game".to_owned());
                    games.push(GameEntry::shortcut(
                        name,
                        path.to_string_lossy().to_string(),
                    ));
                }
                if games.len() >= 1000 {
                    return games;
                }
            }
        }
    }
    games
}

#[cfg(not(windows))]
fn scan_uninstall_registry() -> Vec<GameEntry> {
    Vec::new()
}

#[cfg(not(windows))]
fn registry_string(_hive_name: &str, _subkey: &str, _value: &str) -> Option<String> {
    None
}

#[cfg(windows)]
fn registry_string(hive_name: &str, subkey: &str, value: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    let hive: HKEY = match hive_name {
        "HKCU" => HKEY_CURRENT_USER,
        _ => HKEY_LOCAL_MACHINE,
    };
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    let subkey_w = wide(subkey);
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: buffers outlive the call; `key` receives the opened handle.
    let opened = unsafe { RegOpenKeyExW(hive, subkey_w.as_ptr(), 0, KEY_READ, &mut key) };
    if opened != 0 {
        return None;
    }
    let value_w = wide(value);
    let result = read_registry_value(key, &value_w);
    // SAFETY: `key` was returned by RegOpenKeyExW above.
    unsafe {
        RegCloseKey(key);
    }
    result
}

/// Reads a REG_SZ/REG_EXPAND_SZ value as a string.
#[cfg(windows)]
fn read_registry_value(
    key: windows_sys::Win32::System::Registry::HKEY,
    value_w: &[u16],
) -> Option<String> {
    use windows_sys::Win32::System::Registry::RegQueryValueExW;
    let mut value_type: u32 = 0;
    let mut size: u32 = 0;
    // SAFETY: query size first with null data pointer, per Win32 contract.
    let status = unsafe {
        RegQueryValueExW(
            key,
            value_w.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            std::ptr::null_mut(),
            &mut size,
        )
    };
    if status != 0 || size == 0 || (value_type != 1 && value_type != 2) {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    let status = unsafe {
        RegQueryValueExW(
            key,
            value_w.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            buffer.as_mut_ptr(),
            &mut size,
        )
    };
    if status != 0 {
        return None;
    }
    let units: Vec<u16> = buffer
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16_lossy(&units);
    let text = text.trim_end_matches('\0').trim().to_owned();
    if text.is_empty() { None } else { Some(text) }
}

#[cfg(windows)]
fn read_registry_dword(
    key: windows_sys::Win32::System::Registry::HKEY,
    value_w: &[u16],
) -> Option<u32> {
    use windows_sys::Win32::System::Registry::RegQueryValueExW;
    let mut value_type: u32 = 0;
    let mut size: u32 = 4;
    let mut buffer = [0u8; 4];
    let status = unsafe {
        RegQueryValueExW(
            key,
            value_w.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            buffer.as_mut_ptr(),
            &mut size,
        )
    };
    if status != 0 || value_type != 4 {
        return None;
    }
    Some(u32::from_le_bytes(buffer))
}

#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
fn scan_uninstall_registry() -> Vec<GameEntry> {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW,
        RegOpenKeyExW,
    };
    const SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    const WOW_SUBKEY: &str = "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
    let roots: [(HKEY, &str); 3] = [
        (HKEY_LOCAL_MACHINE, SUBKEY),
        (HKEY_LOCAL_MACHINE, WOW_SUBKEY),
        (HKEY_CURRENT_USER, SUBKEY),
    ];
    let mut out = Vec::new();
    for (hive, subkey) in roots {
        let subkey_w = wide(subkey);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: buffer outlives the call; `key` receives the handle.
        let opened = unsafe { RegOpenKeyExW(hive, subkey_w.as_ptr(), 0, KEY_READ, &mut key) };
        if opened != 0 {
            continue;
        }
        let mut index: u32 = 0;
        loop {
            let mut name_buffer = vec![0u16; 512];
            let mut name_len: u32 = 512;
            // SAFETY: buffer is valid for name_len UTF-16 units.
            let status = unsafe {
                RegEnumKeyExW(
                    key,
                    index,
                    name_buffer.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != 0 {
                break;
            }
            index += 1;
            let entry_name = String::from_utf16_lossy(&name_buffer[..name_len as usize]);
            // SAFETY: `key` is open for the whole enumeration.
            let (display_name, display_icon, install_location, uninstall, system_component) = unsafe {
                (
                    read_registry_value(key, &wide("DisplayName")),
                    read_registry_value(key, &wide("DisplayIcon")),
                    read_registry_value(key, &wide("InstallLocation")),
                    read_registry_value(key, &wide("UninstallString")),
                    read_registry_dword(key, &wide("SystemComponent")),
                )
            };
            if system_component == Some(1) {
                continue;
            }
            let Some(display_name) = display_name else {
                continue;
            };
            let expand = |text: &str| expand_env_vars(text, &|name: &str| std::env::var(name).ok());
            let exe = display_icon
                .as_deref()
                .and_then(exe_from_display_icon)
                .map(|icon| expand(&icon))
                .filter(|candidate| Path::new(candidate).is_file())
                .or_else(|| {
                    uninstall
                        .as_deref()
                        .and_then(exe_from_uninstall_string)
                        .map(|exe| expand(&exe))
                        .filter(|candidate| Path::new(candidate).is_file())
                })
                .or_else(|| {
                    install_location
                        .as_deref()
                        .map(|dir| {
                            let dir = expand(dir);
                            PathBuf::from(dir.trim_end_matches(['\\', '/']))
                        })
                        .filter(|dir| dir.is_dir())
                        .and_then(|dir| {
                            // No trustworthy exe name: only keep the entry
                            // when the folder holds exactly one top-level exe.
                            let mut exes = top_level_exe_paths(&dir);
                            if exes.len() == 1 { exes.pop() } else { None }
                        })
                        .map(|path| path.to_string_lossy().to_string())
                });
            let _ = entry_name;
            if let Some(exe) = exe {
                out.push(GameEntry::executable(
                    display_name,
                    exe,
                    GameKind::Executable.source_label(),
                ));
            }
        }
        // SAFETY: `key` was returned by RegOpenKeyExW above.
        unsafe {
            RegCloseKey(key);
        }
    }
    out
}

#[cfg(windows)]
fn top_level_exe_paths(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .map(|ext| ext.eq_ignore_ascii_case("exe"))
                    .unwrap_or(false)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARYFOLDERS_NEW: &str = r#""libraryfolders"
{
    "0"
    {
        "path"        "C:\\Program Files (x86)\\Steam"
        "label"        ""
        "contentid"        "123456"
        "totalsize"        "0"
    }
    "1"
    {
        "path"        "D:\\SteamLibrary"
        "label"        ""
        "contentid"        "789"
        "totalsize"        "0"
        "apps"
        {
            "730"        "12345"
        }
    }
}
"#;

    const LIBRARYFOLDERS_OLD: &str = r#""libraryfolders"
{
    "0"        "C:\\Program Files (x86)\\Steam"
    "1"        "E:\\Games"
}
"#;

    const APPMANIFEST: &str = r#""AppState"
{
    "appid"        "730"
    "Universe"        "1"
    "name"        "Counter-Strike 2"
    "StateFlags"        "4"
    "installdir"        "Counter-Strike Global Offensive"
    "LastUpdated"        "1700000000"
}
"#;

    #[test]
    fn parses_new_format_libraryfolders() {
        assert_eq!(
            library_paths_from_vdf(LIBRARYFOLDERS_NEW),
            vec![
                "C:\\Program Files (x86)\\Steam".to_owned(),
                "D:\\SteamLibrary".to_owned()
            ]
        );
    }

    #[test]
    fn parses_legacy_format_libraryfolders() {
        assert_eq!(
            library_paths_from_vdf(LIBRARYFOLDERS_OLD),
            vec![
                "C:\\Program Files (x86)\\Steam".to_owned(),
                "E:\\Games".to_owned()
            ]
        );
    }

    #[test]
    fn parses_appmanifest_fixture() {
        let manifest = parse_appmanifest(APPMANIFEST).expect("manifest parses");
        assert_eq!(manifest.appid, 730);
        assert_eq!(manifest.name, "Counter-Strike 2");
        assert_eq!(manifest.installdir, "Counter-Strike Global Offensive");
    }

    #[test]
    fn rejects_manifest_without_valid_appid_or_name() {
        assert!(parse_appmanifest("\"AppState\" { \"appid\" \"0\" \"name\" \"X\" }").is_none());
        assert!(parse_appmanifest("\"AppState\" { \"appid\" \"abc\" \"name\" \"X\" }").is_none());
        assert!(parse_appmanifest("\"AppState\" { \"appid\" \"5\" \"name\" \"\" }").is_none());
        assert!(parse_appmanifest("not vdf at all {{{").is_none());
    }

    #[test]
    fn path_normalization_unifies_separators_case_and_dot_segments() {
        assert_eq!(
            normalize_path_key(r"C:\Games\FOO\..\Game\Game.EXE"),
            "c:/games/game/game.exe"
        );
        assert_eq!(normalize_path_key("c:/games//game/"), "c:/games/game");
        assert_eq!(
            normalize_path_key(r"d:\SteamLibrary\steamapps\common"),
            "d:/steamlibrary/steamapps/common"
        );
        assert_eq!(normalize_path_key(""), "");
        assert_eq!(normalize_path_key(r"C:\Game\.\bin"), "c:/game/bin");
    }

    #[test]
    fn dedupe_keeps_first_and_drops_exe_twins_and_duplicates() {
        let steam = GameEntry::steam(
            730,
            "Counter-Strike 2".to_owned(),
            Some(r"C:\Steam\steamapps\common\CS2".to_owned()),
            vec!["cs2.exe".to_owned()],
        );
        let steam_dup = GameEntry::steam(
            730,
            "Counter-Strike 2 (copy)".to_owned(),
            Some(r"D:\other".to_owned()),
            vec![],
        );
        let twin_exe = GameEntry::executable(
            "Counter-Strike 2".to_owned(),
            r"C:\Steam\steamapps\common\CS2\cs2.exe".to_owned(),
            "Installed app",
        );
        let standalone = GameEntry::executable(
            "My Game".to_owned(),
            r"E:\Games\MyGame\mygame.exe".to_owned(),
            "Folder",
        );
        let standalone_dup = GameEntry::executable(
            "My Game".to_owned(),
            "e:/games/mygame/MyGame.EXE".to_owned(),
            "Folder",
        );
        let kept = dedupe_games(vec![steam, steam_dup, twin_exe, standalone, standalone_dup]);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0].appid, Some(730));
        assert_eq!(kept[1].name, "My Game");
    }

    #[test]
    fn steam_url_requires_a_valid_appid() {
        assert_eq!(
            steam_launch_url(730).as_deref(),
            Some("steam://rungameid/730")
        );
        assert_eq!(steam_launch_url(0), None);
    }

    #[test]
    fn launch_plans_cover_steam_exe_and_shortcut() {
        let steam = GameEntry::steam(730, "CS2".to_owned(), None, vec![]);
        assert_eq!(
            launch_plan(&steam),
            Some(LaunchPlan::SteamUrl("steam://rungameid/730".to_owned()))
        );

        let exe = GameEntry::executable(
            "My Game".to_owned(),
            r"E:\Games\MyGame\mygame.exe".to_owned(),
            "Folder",
        );
        assert_eq!(
            launch_plan(&exe),
            Some(LaunchPlan::Executable {
                program: r"E:\Games\MyGame\mygame.exe".to_owned(),
                working_dir: r"E:\Games\MyGame".to_owned(),
            })
        );

        let shortcut =
            GameEntry::shortcut("Cool Game".to_owned(), r"C:\Menu\Cool Game.lnk".to_owned());
        assert_eq!(
            launch_plan(&shortcut),
            Some(LaunchPlan::Shortcut {
                path: r"C:\Menu\Cool Game.lnk".to_owned(),
            })
        );
    }

    #[test]
    fn registry_value_helpers_extract_executables() {
        assert_eq!(
            exe_from_display_icon(r"C:\Games\Cool\cool.exe,0").as_deref(),
            Some(r"C:\Games\Cool\cool.exe")
        );
        assert_eq!(
            exe_from_display_icon("\"C:\\Games\\Cool\\cool.exe\"").as_deref(),
            Some(r"C:\Games\Cool\cool.exe")
        );
        assert_eq!(exe_from_display_icon(r"C:\Games\Cool\cool.dll"), None);

        assert_eq!(
            exe_from_uninstall_string(r#""C:\Games\Cool\uninstall.exe" /S"#).as_deref(),
            Some(r"C:\Games\Cool\uninstall.exe")
        );
        assert_eq!(
            exe_from_uninstall_string(r"C:\Games\Cool\setup.exe /uninstall").as_deref(),
            Some(r"C:\Games\Cool\setup.exe")
        );
        assert_eq!(
            exe_from_uninstall_string("MsiExec.exe /I{90120000-0011-0000-0000-0000000FF1CE}"),
            None
        );
    }

    #[test]
    fn env_expansion_replaces_known_variables_only() {
        let lookup = |name: &str| match name {
            "ProgramFiles" => Some(r"C:\Program Files".to_owned()),
            _ => None,
        };
        assert_eq!(
            expand_env_vars(r"%ProgramFiles%\Cool\cool.exe", &lookup),
            r"C:\Program Files\Cool\cool.exe"
        );
        assert_eq!(
            expand_env_vars(r"%UNKNOWN%\cool.exe", &lookup),
            r"%UNKNOWN%\cool.exe"
        );
    }

    #[test]
    fn cache_freshness_uses_age_window() {
        let cache = LibraryCache::new(vec![], 1_000);
        assert!(cache.is_fresh(1_500, 1_000));
        assert!(!cache.is_fresh(2_500, 1_000));
        assert!(!cache.is_fresh(500, 1_000));
    }

    #[test]
    fn cache_round_trips_through_toml() {
        let dir = std::env::temp_dir().join(format!(
            "titan-library-cache-test-{}-{}",
            std::process::id(),
            crate::store::now_epoch_secs()
        ));
        let path = dir.join(CACHE_FILE_NAME);
        let games = vec![
            GameEntry::steam(
                730,
                "Counter-Strike 2".to_owned(),
                Some(r"C:\Steam\cs2".to_owned()),
                vec!["cs2.exe".to_owned()],
            ),
            GameEntry::executable(
                "My Game".to_owned(),
                r"E:\Games\my.exe".to_owned(),
                "Folder",
            ),
        ];
        let cache = LibraryCache::new(games, 42);
        crate::store::save_toml_atomic(&path, &cache).expect("cache saves");
        let loaded: LibraryCache = crate::store::load_toml(&path).expect("cache loads");
        assert_eq!(loaded.scanned_at_epoch, 42);
        assert_eq!(loaded.games.len(), 2);
        assert_eq!(loaded.games[0].appid, Some(730));
        assert_eq!(loaded.games[0].exe_names, vec!["cs2.exe".to_string()]);
        assert_eq!(loaded.games[1].dedup_key(), "exe:e:/games/my.exe");
        let _ = fs::remove_dir_all(&dir);
    }
}
