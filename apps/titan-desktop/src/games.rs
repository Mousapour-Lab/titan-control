use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tracing::{debug, warn};

/// Where a discovered game came from. The library merges every source and
/// dedupes by Steam appid or normalized executable path (ticket 03, R4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GameSource {
    Steam,
    UninstallRegistry,
    StartMenu,
    UserFolder,
}

impl GameSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::UninstallRegistry => "Windows uninstall registry",
            Self::StartMenu => "Start menu",
            Self::UserFolder => "User folder",
        }
    }
}

/// One launchable game in the library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameEntry {
    pub key: String,
    pub name: String,
    pub source: GameSource,
    pub steam_appid: Option<u32>,
    pub exe_path: Option<PathBuf>,
    #[serde(default)]
    pub install_dir: Option<PathBuf>,
    /// Executable candidates inside the install directory (used later for
    /// process matching). The Steam launch path stays primary for Steam
    /// games; candidates never replace it.
    #[serde(default)]
    pub exe_candidates: Vec<PathBuf>,
}

impl GameEntry {
    pub fn steam(appid: u32, name: String, install_dir: PathBuf, candidates: Vec<PathBuf>) -> Self {
        let exe_path = candidates.first().cloned();
        Self {
            key: steam_key(appid),
            name,
            source: GameSource::Steam,
            steam_appid: Some(appid),
            exe_path,
            install_dir: Some(install_dir),
            exe_candidates: candidates,
        }
    }

    pub fn from_exe(name: String, exe_path: PathBuf, source: GameSource) -> Self {
        let install_dir = exe_path.parent().map(Path::to_path_buf);
        Self {
            key: exe_key(&exe_path.display().to_string()),
            name,
            source,
            steam_appid: None,
            exe_path: Some(exe_path.clone()),
            install_dir,
            exe_candidates: vec![exe_path],
        }
    }

    /// Short human-readable detail line for the Gaming page.
    pub fn display_detail(&self) -> String {
        let location = match (&self.exe_path, &self.install_dir) {
            (Some(exe), _) => exe.display().to_string(),
            (None, Some(dir)) => dir.display().to_string(),
            (None, None) => "no local executable recorded".to_owned(),
        };
        match self.steam_appid {
            Some(appid) => format!("{} · App {appid} · {location}", self.source.as_str()),
            None => format!("{} · {location}", self.source.as_str()),
        }
    }
}

pub fn steam_key(appid: u32) -> String {
    format!("steam:{appid}")
}

pub fn exe_key(path: &str) -> String {
    format!("exe:{}", normalize_path_key_str(path))
}

/// Case-insensitive, separator-insensitive lexical path key (Windows paths
/// are case-insensitive). Pure string work so fixtures behave identically
/// on every host: backslashes become slashes, `.` segments drop, `..`
/// pops, duplicate separators collapse, everything lowercases.
pub fn normalize_path_key_str(path: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for segment in path.replace('\\', "/").split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other.trim().to_ascii_lowercase()),
        }
    }
    parts.join("/")
}

/// `steam://rungameid/<appid>` for a valid appid; appid 0 is rejected.
pub fn steam_rungame_url(appid: u32) -> Option<String> {
    if appid == 0 {
        return None;
    }
    Some(format!("steam://rungameid/{appid}"))
}

// ---------------------------------------------------------------------------
// Valve KeyValues (VDF) parsing — libraryfolders.vdf and appmanifest_*.acf
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VdfValue {
    Str(String),
    Object(Vec<(String, VdfValue)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VdfToken {
    Str(String),
    OpenBrace,
    CloseBrace,
}

fn tokenize_vdf(input: &str) -> Vec<VdfToken> {
    let chars: Vec<char> = input.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch.is_whitespace() {
            index += 1;
            continue;
        }
        // `//` comments run to end of line.
        if ch == '/' && chars.get(index + 1) == Some(&'/') {
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            continue;
        }
        match ch {
            '{' => {
                tokens.push(VdfToken::OpenBrace);
                index += 1;
            }
            '}' => {
                tokens.push(VdfToken::CloseBrace);
                index += 1;
            }
            '"' => {
                index += 1;
                let mut text = String::new();
                while index < chars.len() {
                    let c = chars[index];
                    if c == '\\' && index + 1 < chars.len() {
                        // Keep the escaped character (\" \\ etc.) literally.
                        text.push(chars[index + 1]);
                        index += 2;
                        continue;
                    }
                    if c == '"' {
                        index += 1;
                        break;
                    }
                    text.push(c);
                    index += 1;
                }
                tokens.push(VdfToken::Str(text));
            }
            _ => {
                let mut text = String::new();
                while index < chars.len() {
                    let c = chars[index];
                    if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                        break;
                    }
                    text.push(c);
                    index += 1;
                }
                if !text.is_empty() {
                    tokens.push(VdfToken::Str(text));
                }
            }
        }
    }
    tokens
}

fn parse_vdf_pairs(tokens: &[VdfToken], pos: &mut usize) -> Vec<(String, VdfValue)> {
    let mut pairs = Vec::new();
    while *pos < tokens.len() {
        match &tokens[*pos] {
            VdfToken::CloseBrace => break,
            VdfToken::OpenBrace => {
                *pos += 1;
            }
            VdfToken::Str(key) => {
                let key = key.clone();
                *pos += 1;
                match tokens.get(*pos) {
                    Some(VdfToken::OpenBrace) => {
                        *pos += 1;
                        let children = parse_vdf_pairs(tokens, pos);
                        if tokens.get(*pos) == Some(&VdfToken::CloseBrace) {
                            *pos += 1;
                        }
                        pairs.push((key, VdfValue::Object(children)));
                    }
                    Some(VdfToken::Str(value)) => {
                        let value = value.clone();
                        *pos += 1;
                        pairs.push((key, VdfValue::Str(value)));
                    }
                    _ => break,
                }
            }
        }
    }
    pairs
}

/// Parses a VDF document into its top-level key/value pairs. Malformed
/// tails simply stop parsing (best-effort: Steam files are well-formed,
/// but a truncated cache file must never crash the scan).
pub fn parse_vdf(input: &str) -> Vec<(String, VdfValue)> {
    let tokens = tokenize_vdf(input);
    let mut pos = 0;
    parse_vdf_pairs(&tokens, &mut pos)
}

fn vdf_child<'a>(pairs: &'a [(String, VdfValue)], key: &str) -> Option<&'a VdfValue> {
    pairs
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .map(|(_, value)| value)
}

fn vdf_str_child(pairs: &[(String, VdfValue)], key: &str) -> Option<String> {
    match vdf_child(pairs, key) {
        Some(VdfValue::Str(text)) => Some(text.clone()),
        _ => None,
    }
}

/// Library folder paths from `libraryfolders.vdf` (both the current format
/// with a nested `path` per numbered library and plain string entries).
pub fn parse_library_folders(content: &str) -> Vec<String> {
    let root = parse_vdf(content);
    let libraries = match vdf_child(&root, "libraryfolders") {
        Some(VdfValue::Object(children)) => children.clone(),
        _ => root,
    };
    let mut paths = Vec::new();
    for (_, value) in &libraries {
        match value {
            VdfValue::Object(children) => {
                if let Some(path) = vdf_str_child(children, "path") {
                    paths.push(path);
                }
            }
            VdfValue::Str(path) if !path.is_empty() => paths.push(path.clone()),
            _ => {}
        }
    }
    paths
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamManifest {
    pub appid: u32,
    pub name: String,
    /// Folder name below `steamapps/common/` (the `installdir` value).
    pub install_dir_name: String,
}

/// Parses one `appmanifest_<appid>.acf`. Returns `None` when the appid is
/// missing or not numeric.
pub fn parse_app_manifest(content: &str) -> Option<SteamManifest> {
    let root = parse_vdf(content);
    let pairs = match vdf_child(&root, "AppState") {
        Some(VdfValue::Object(children)) => children.clone(),
        _ => root,
    };
    let appid: u32 = vdf_str_child(&pairs, "appid")?.trim().parse().ok()?;
    if appid == 0 {
        return None;
    }
    Some(SteamManifest {
        appid,
        name: vdf_str_child(&pairs, "name").unwrap_or_default(),
        install_dir_name: vdf_str_child(&pairs, "installdir").unwrap_or_default(),
    })
}

// ---------------------------------------------------------------------------
// Deduplication
// ---------------------------------------------------------------------------

fn same_game(a: &GameEntry, b: &GameEntry) -> bool {
    if let (Some(left), Some(right)) = (a.steam_appid, b.steam_appid) {
        if left == right {
            return true;
        }
    }
    // Compare primary exes and every recorded candidate, path-normalized.
    let mut a_keys: HashSet<String> = HashSet::new();
    if let Some(exe) = &a.exe_path {
        a_keys.insert(normalize_path_key_str(&exe.display().to_string()));
    }
    for exe in &a.exe_candidates {
        a_keys.insert(normalize_path_key_str(&exe.display().to_string()));
    }
    if a_keys.is_empty() {
        return false;
    }
    if let Some(exe) = &b.exe_path {
        if a_keys.contains(&normalize_path_key_str(&exe.display().to_string())) {
            return true;
        }
    }
    b.exe_candidates
        .iter()
        .any(|exe| a_keys.contains(&normalize_path_key_str(&exe.display().to_string())))
}

fn merge_into(target: &mut GameEntry, incoming: GameEntry) {
    // Steam wins: it carries the stable appid and the preferred launch path.
    if target.source != GameSource::Steam && incoming.source == GameSource::Steam {
        let mut merged = incoming;
        if merged.name.is_empty() {
            merged.name.clone_from(&target.name);
        }
        if merged.install_dir.is_none() {
            merged.install_dir.clone_from(&target.install_dir);
        }
        let mut old_candidates = std::mem::take(&mut target.exe_candidates);
        merged.exe_candidates.append(&mut old_candidates);
        *target = merged;
        return;
    }
    if target.name.is_empty() && !incoming.name.is_empty() {
        target.name = incoming.name.clone();
    }
    if target.steam_appid.is_none() {
        target.steam_appid = incoming.steam_appid;
    }
    if target.exe_path.is_none() {
        target.exe_path = incoming.exe_path.clone();
    }
    if target.install_dir.is_none() {
        target.install_dir = incoming.install_dir.clone();
    }
    for exe in incoming.exe_candidates {
        let key = normalize_path_key_str(&exe.display().to_string());
        let known = target
            .exe_candidates
            .iter()
            .any(|known| normalize_path_key_str(&known.display().to_string()) == key);
        if !known {
            target.exe_candidates.push(exe);
        }
    }
}

/// Dedupes by appid or normalized executable path, keeping the Steam record
/// when sources overlap, and sorts by name for a stable library view.
pub fn dedupe_games(games: Vec<GameEntry>) -> Vec<GameEntry> {
    let mut out: Vec<GameEntry> = Vec::new();
    for game in games {
        if game.name.trim().is_empty() && game.exe_path.is_none() && game.steam_appid.is_none() {
            continue;
        }
        match out.iter().position(|existing| same_game(existing, &game)) {
            Some(index) => merge_into(&mut out[index], game),
            None => out.push(game),
        }
    }
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    out
}

// ---------------------------------------------------------------------------
// Launching
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub program: String,
    pub args: Vec<String>,
    pub working_dir: Option<PathBuf>,
    /// Open through the OS shell handler (used for `steam://` URLs).
    pub via_shell_open: bool,
}

/// Pure launch plan: Steam games go through the `steam://` protocol, exe
/// games run directly with their install folder as working dir (ticket 03,
/// R2/R3).
pub fn launch_plan(game: &GameEntry) -> Option<LaunchPlan> {
    if let Some(appid) = game.steam_appid {
        return steam_rungame_url(appid).map(|url| LaunchPlan {
            program: url,
            args: Vec::new(),
            working_dir: None,
            via_shell_open: true,
        });
    }
    let exe = game.exe_path.as_ref()?;
    if exe.as_os_str().is_empty() {
        return None;
    }
    Some(LaunchPlan {
        program: exe.display().to_string(),
        args: Vec::new(),
        working_dir: exe.parent().map(Path::to_path_buf),
        via_shell_open: false,
    })
}

/// Executes a game's launch plan. Errors are returned as text for the UI;
/// launching never panics and never blocks waiting for the game.
pub fn launch_game(game: &GameEntry) -> Result<(), String> {
    let plan = launch_plan(game).ok_or_else(|| "no launch target for this entry".to_owned())?;
    execute_launch_plan(&plan)
}

fn execute_launch_plan(plan: &LaunchPlan) -> Result<(), String> {
    if plan.via_shell_open {
        return shell_open(&plan.program);
    }
    let mut command = std::process::Command::new(&plan.program);
    command.args(&plan.args);
    if let Some(dir) = &plan.working_dir {
        command.current_dir(dir);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not start {}: {error}", plan.program))
}

#[cfg(target_os = "windows")]
fn shell_open(target: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW};
    let operation: Vec<u16> = "open".encode_utf16().chain([0]).collect();
    let file: Vec<u16> = target.encode_utf16().chain([0]).collect();
    // SAFETY: the info struct is zero-initialized first; every pointer we
    // set stays valid for the duration of the call.
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.lpVerb = operation.as_ptr();
    info.lpFile = file.as_ptr();
    // SW_SHOWNORMAL = 1.
    info.nShow = 1;
    let result = unsafe { ShellExecuteExW(&mut info) };
    if result != 0 {
        Ok(())
    } else {
        Err(format!(
            "shell could not open {target} (ShellExecuteExW failed)"
        ))
    }
}

#[cfg(not(target_os = "windows"))]
fn shell_open(target: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not open {target}: {error}"))
}

// ---------------------------------------------------------------------------
// Executable candidate selection inside an install directory
// ---------------------------------------------------------------------------

const IGNORED_EXE_STEMS: &[&str] = &[
    "unins000",
    "unins001",
    "uninstall",
    "crashpad_handler",
    "crashhandler",
    "unitycrashhandler",
    "ueprereqsetup",
    "vcredist",
    "vcredist_x64",
    "vcredist_x86",
    "dxsetup",
    "oalinst",
    "setup",
    "install",
];

pub fn executable_stem_ignored(stem: &str) -> bool {
    let stem = stem.trim().to_ascii_lowercase();
    IGNORED_EXE_STEMS.contains(&stem.as_str()) || stem.contains("uninstall")
}

/// Ranks `(file_name, size_bytes)` executable candidates: ignored helpers
/// (uninstallers, crash handlers, redistributables) drop out, the rest sort
/// by size descending (the main game exe is normally the largest). Pure so
/// the heuristic is unit-testable without a filesystem.
pub fn rank_executable_candidates(entries: &[(String, u64)]) -> Vec<String> {
    let mut ranked: Vec<(String, u64)> = entries
        .iter()
        .filter(|(name, _)| {
            let stem = Path::new(name)
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("");
            name.to_ascii_lowercase().ends_with(".exe") && !executable_stem_ignored(stem)
        })
        .cloned()
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.into_iter().map(|(name, _)| name).collect()
}

fn executable_candidates_in(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<(String, u64)> = Vec::new();
    if let Ok(read_dir) = fs::read_dir(dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            {
                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                entries.push((path.display().to_string(), size));
            }
        }
    }
    rank_executable_candidates(&entries)
        .into_iter()
        .map(PathBuf::from)
        .collect()
}

// ---------------------------------------------------------------------------
// Shell `.lnk` target extraction (LocalBasePath subset of MS-SHLLINK)
// ---------------------------------------------------------------------------

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|slice| u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|slice| u16::from_le_bytes([slice[0], slice[1]]))
}

/// Extracts the local target path from a `.lnk` file. Handles the common
/// ANSI and Unicode LocalBasePath forms; anything unexpected yields `None`
/// instead of guessing.
pub fn parse_lnk_local_base_path(bytes: &[u8]) -> Option<String> {
    // Fixed header is 76 bytes; LinkFlags lives at offset 20.
    let flags = read_u32_le(bytes, 20)?;
    const HAS_LINK_TARGET_ID_LIST: u32 = 0x0000_0001;
    const HAS_LINK_INFO: u32 = 0x0000_0002;
    if flags & HAS_LINK_INFO == 0 {
        return None;
    }
    let mut link_info_start = 76usize;
    if flags & HAS_LINK_TARGET_ID_LIST != 0 {
        let id_list_size = usize::from(read_u16_le(bytes, link_info_start)?);
        link_info_start += 2 + id_list_size;
    }
    // LinkInfoHeader: Size(0) HeaderSize(4) LinkInfoFlags(8)
    // VolumeIDOffset(12) LocalBasePathOffset(16) ...
    let link_info_flags = read_u32_le(bytes, link_info_start + 8)?;
    let local_base_offset = usize::try_from(read_u32_le(bytes, link_info_start + 16)?).ok()?;
    let start = link_info_start.checked_add(local_base_offset)?;
    const LINK_INFO_UNICODE: u32 = 0x0000_0001;
    if link_info_flags & LINK_INFO_UNICODE != 0 {
        let mut units: Vec<u16> = Vec::new();
        let mut offset = start;
        loop {
            let unit = read_u16_le(bytes, offset)?;
            if unit == 0 {
                break;
            }
            units.push(unit);
            offset += 2;
        }
        let text = String::from_utf16_lossy(&units);
        return (!text.is_empty()).then_some(text);
    }
    let mut text_bytes: Vec<u8> = Vec::new();
    let mut offset = start;
    loop {
        let byte = *bytes.get(offset)?;
        if byte == 0 {
            break;
        }
        text_bytes.push(byte);
        offset += 1;
    }
    if text_bytes.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&text_bytes).into_owned())
}

// ---------------------------------------------------------------------------
// Uninstall-registry acceptance (pure part)
// ---------------------------------------------------------------------------

const RUNTIME_NAME_MARKERS: &[&str] = &[
    "redistributable",
    "visual c++",
    "directx",
    ".net runtime",
    "microsoft .net",
    "windows driver",
    "driver package",
    "update for",
    "security update",
];

/// Decides whether an uninstall-registry entry may join the game library:
/// a real display name, an `.exe` hint, and no runtime/driver markers.
pub fn acceptable_uninstall_entry(display_name: &str, exe_hint: &str) -> bool {
    let name = display_name.trim().to_ascii_lowercase();
    if name.is_empty() {
        return false;
    }
    if RUNTIME_NAME_MARKERS
        .iter()
        .any(|marker| name.contains(marker))
    {
        return false;
    }
    let hint = exe_hint.trim().trim_matches('"').to_ascii_lowercase();
    hint.ends_with(".exe")
}

/// Strips quotes and the `,index` suffix commonly found in DisplayIcon.
pub fn clean_exe_hint(raw: &str) -> String {
    let trimmed = raw.trim();
    let without_index = match trimmed.rfind(',') {
        Some(index)
            if trimmed[index + 1..]
                .chars()
                .all(|c| c.is_ascii_digit() || c == '-') =>
        {
            &trimmed[..index]
        }
        _ => trimmed,
    };
    without_index.trim().trim_matches('"').to_owned()
}

// ---------------------------------------------------------------------------
// Scanning
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct ScanRoots {
    pub steam_installs: Vec<PathBuf>,
    pub user_folders: Vec<PathBuf>,
    pub start_menu_dirs: Vec<PathBuf>,
    pub scan_uninstall_registry: bool,
}

pub fn default_scan_roots(user_folders: &[String]) -> ScanRoots {
    let mut roots = ScanRoots {
        user_folders: user_folders
            .iter()
            .map(|folder| folder.trim())
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from)
            .collect(),
        scan_uninstall_registry: cfg!(target_os = "windows"),
        ..ScanRoots::default()
    };
    #[cfg(target_os = "windows")]
    {
        if let Some(steam_path) = windows_steam_path() {
            roots.steam_installs.push(PathBuf::from(steam_path));
        }
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(var) {
                roots.steam_installs.push(PathBuf::from(base).join("Steam"));
            }
        }
        if let Some(appdata) = std::env::var_os("APPDATA") {
            roots
                .start_menu_dirs
                .push(PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
        }
        if let Some(program_data) = std::env::var_os("ProgramData") {
            roots
                .start_menu_dirs
                .push(PathBuf::from(program_data).join("Microsoft\\Windows\\Start Menu\\Programs"));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            roots.steam_installs.push(home.join(".local/share/Steam"));
            roots.steam_installs.push(home.join(".steam/steam"));
        }
    }
    roots
}

fn sorted_read_dir(dir: &Path) -> Vec<PathBuf> {
    let entries: Vec<PathBuf> = match fs::read_dir(dir) {
        Ok(read_dir) => read_dir.flatten().map(|entry| entry.path()).collect(),
        Err(_) => Vec::new(),
    };
    let mut entries = entries;
    entries.sort();
    entries
}

fn scan_steam_install(install: &Path, games: &mut Vec<GameEntry>) {
    let steamapps = install.join("steamapps");
    let mut libraries: Vec<PathBuf> = vec![install.to_path_buf()];
    let library_file = steamapps.join("libraryfolders.vdf");
    if let Ok(content) = fs::read_to_string(&library_file) {
        for path in parse_library_folders(&content) {
            libraries.push(PathBuf::from(path));
        }
    }
    libraries.dedup();
    for library in libraries {
        let apps_dir = library.join("steamapps");
        for manifest_path in sorted_read_dir(&apps_dir) {
            let is_manifest = manifest_path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("appmanifest_") && name.ends_with(".acf"));
            if !is_manifest {
                continue;
            }
            let Ok(content) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            let Some(manifest) = parse_app_manifest(&content) else {
                debug!(manifest = %manifest_path.display(), "skipping unparsable appmanifest");
                continue;
            };
            let install_dir =
                apps_dir
                    .join("common")
                    .join(if manifest.install_dir_name.is_empty() {
                        manifest.name.clone()
                    } else {
                        manifest.install_dir_name
                    });
            let candidates = executable_candidates_in(&install_dir);
            let name = if manifest.name.is_empty() {
                install_dir
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Steam game")
                    .to_owned()
            } else {
                manifest.name
            };
            games.push(GameEntry::steam(
                manifest.appid,
                name,
                install_dir,
                candidates,
            ));
        }
    }
}

fn scan_start_menu_dir(dir: &Path, depth: usize, games: &mut Vec<GameEntry>) {
    if depth > 4 {
        return;
    }
    for path in sorted_read_dir(dir) {
        if path.is_dir() {
            scan_start_menu_dir(&path, depth + 1, games);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let Some(target) = parse_lnk_local_base_path(&bytes) else {
                continue;
            };
            if !target.to_ascii_lowercase().ends_with(".exe") {
                continue;
            }
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("Start menu entry")
                .to_owned();
            games.push(GameEntry::from_exe(
                name,
                PathBuf::from(target),
                GameSource::StartMenu,
            ));
        }
    }
}

fn scan_user_folder(folder: &Path, depth: usize, games: &mut Vec<GameEntry>) {
    if depth > 2 {
        return;
    }
    for path in sorted_read_dir(folder) {
        if path.is_dir() {
            scan_user_folder(&path, depth + 1, games);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
            && !path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(executable_stem_ignored)
        {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("Game")
                .to_owned();
            games.push(GameEntry::from_exe(name, path, GameSource::UserFolder));
        }
    }
}

/// Scans every configured source (ticket 03, R1) and returns the deduped,
/// sorted library. All filesystem failures are soft: a missing Steam or a
/// locked folder yields fewer games, never an error.
pub fn scan_library(roots: &ScanRoots) -> Vec<GameEntry> {
    let mut games: Vec<GameEntry> = Vec::new();
    for install in &roots.steam_installs {
        scan_steam_install(install, &mut games);
    }
    for dir in &roots.start_menu_dirs {
        scan_start_menu_dir(dir, 0, &mut games);
    }
    for folder in &roots.user_folders {
        scan_user_folder(folder, 0, &mut games);
    }
    #[cfg(target_os = "windows")]
    if roots.scan_uninstall_registry {
        games.extend(scan_uninstall_registry());
    }
    #[cfg(not(target_os = "windows"))]
    let _ = roots.scan_uninstall_registry;
    dedupe_games(games)
}

// ---------------------------------------------------------------------------
// Windows registry: Steam path + uninstall entries
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
fn wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(target_os = "windows")]
fn reg_open(
    root: windows_sys::Win32::System::Registry::HKEY,
    subkey: &str,
) -> Option<windows_sys::Win32::Foundation::HANDLE> {
    use windows_sys::Win32::System::Registry::{KEY_READ, RegOpenKeyExW};
    let mut handle: windows_sys::Win32::Foundation::HANDLE = std::ptr::null_mut();
    let subkey_wide = wide_null(subkey);
    // SAFETY: all pointers are valid for the call duration; handle is only
    // used while open and always closed by the caller helpers below.
    let status = unsafe {
        RegOpenKeyExW(
            root,
            subkey_wide.as_ptr(),
            0,
            KEY_READ,
            &mut handle,
        )
    };
    (status == 0).then_some(handle)
}

#[cfg(target_os = "windows")]
fn reg_read_string_value(
    root: windows_sys::Win32::System::Registry::HKEY,
    subkey: &str,
    value_name: &str,
) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegCloseKey, RegQueryValueExW};
    let handle = reg_open(root, subkey)?;
    let result = (|| {
        let name_wide = wide_null(value_name);
        let mut buffer = vec![0u8; 2048];
        let mut size = buffer.len() as u32;
        let mut value_type: u32 = 0;
        // SAFETY: buffer outlives the call; size is updated by the OS.
        let status = unsafe {
            RegQueryValueExW(
                handle,
                name_wide.as_ptr(),
                std::ptr::null_mut(),
                &mut value_type,
                buffer.as_mut_ptr(),
                &mut size,
            )
        };
        if status != 0 {
            return None;
        }
        buffer.truncate(size as usize);
        // REG_SZ (1) / REG_EXPAND_SZ (2) are NUL-terminated UTF-16.
        let units: Vec<u16> = buffer
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|unit| *unit != 0)
            .collect();
        let text = String::from_utf16_lossy(&units);
        (!text.is_empty()).then_some(text)
    })();
    // SAFETY: handle came from RegOpenKeyExW above and is closed once here.
    unsafe {
        RegCloseKey(handle);
    }
    result
}

#[cfg(target_os = "windows")]
fn windows_steam_path() -> Option<String> {
    use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;
    reg_read_string_value(HKEY_CURRENT_USER, "Software\\Valve\\Steam", "SteamPath")
}

#[cfg(target_os = "windows")]
fn scan_uninstall_registry() -> Vec<GameEntry> {
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RegCloseKey, RegEnumKeyExW,
    };
    // Built at runtime (not const): HKEY values are pointers and cannot be
    // cast to integers in const contexts.
    let uninstall_paths: [(windows_sys::Win32::System::Registry::HKEY, &str); 3] = [
        (
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        ),
        (
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        ),
        (
            HKEY_CURRENT_USER,
            "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        ),
    ];
    let mut games = Vec::new();
    for &(root, subkey) in &uninstall_paths {
        let Some(handle) = reg_open(root, subkey) else {
            continue;
        };
        let mut index: u32 = 0;
        loop {
            let mut name_buffer = vec![0u16; 512];
            let mut name_len = name_buffer.len() as u32;
            // SAFETY: name_buffer is valid writable storage for the call.
            let status = unsafe {
                RegEnumKeyExW(
                    handle,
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
            name_buffer.truncate(name_len as usize);
            let key_name = String::from_utf16_lossy(&name_buffer);
            let full_path = format!("{subkey}\\{key_name}");
            let Some(display_name) = reg_read_string_value(root, &full_path, "DisplayName") else {
                continue;
            };
            // SystemComponent == 1 marks OS components, not games.
            if reg_read_string_value(root, &full_path, "SystemComponent")
                .is_some_and(|v| v.chars().next().is_some_and(|c| c == '\x01'))
            {
                continue;
            }
            let display_icon =
                reg_read_string_value(root, &full_path, "DisplayIcon").unwrap_or_default();
            let install_location =
                reg_read_string_value(root, &full_path, "InstallLocation").unwrap_or_default();
            let mut exe_hint = clean_exe_hint(&display_icon);
            if !exe_hint.to_ascii_lowercase().ends_with(".exe") && !install_location.is_empty() {
                if let Some(candidate) =
                    executable_candidates_in(Path::new(install_location.trim())).first()
                {
                    exe_hint = candidate.display().to_string();
                }
            }
            if !acceptable_uninstall_entry(&display_name, &exe_hint) {
                continue;
            }
            let steam_appid = key_name
                .strip_prefix("SteamApp_")
                .and_then(|suffix| suffix.parse::<u32>().ok());
            let mut entry = GameEntry::from_exe(
                display_name,
                PathBuf::from(exe_hint),
                GameSource::UninstallRegistry,
            );
            if let Some(appid) = steam_appid {
                entry.steam_appid = Some(appid);
                entry.key = steam_key(appid);
            }
            games.push(entry);
        }
        // SAFETY: handle came from RegOpenKeyExW above and is closed once here.
        unsafe {
            RegCloseKey(handle);
        }
    }
    games
}

// ---------------------------------------------------------------------------
// On-disk cache (ticket 03, R6): a full scan happens once; later launches
// load the cache and only an explicit rescan refreshes it.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryCache {
    pub scanned_at_unix: i64,
    pub games: Vec<GameEntry>,
}

pub fn now_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

pub fn load_library_cache(path: &Path) -> Option<LibraryCache> {
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

pub fn save_library_cache(
    path: &Path,
    games: &[GameEntry],
    scanned_at_unix: i64,
) -> Result<(), String> {
    let cache = LibraryCache {
        scanned_at_unix,
        games: games.to_vec(),
    };
    let content =
        serde_json::to_string_pretty(&cache).map_err(|e| format!("serialize cache: {e}"))?;
    let parent = path.parent().ok_or("cache path has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("create cache dir: {e}"))?;
    let temp_path = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&temp_path, content).map_err(|e| format!("write cache: {e}"))?;
    fs::rename(&temp_path, path).map_err(|e| {
        let _ = fs::remove_file(&temp_path);
        format!("replace cache: {e}")
    })
}

pub fn library_cache_path() -> Option<PathBuf> {
    crate::config::AppConfig::default_directory()
        .ok()
        .map(|dir| dir.join("game-library.json"))
}

/// Loads the cached library when present; otherwise scans, caches, and
/// returns the fresh result. Returns `(games, from_cache)`.
pub fn library_or_cache(cache_path: Option<&Path>, roots: &ScanRoots) -> (Vec<GameEntry>, bool) {
    if let Some(path) = cache_path {
        if let Some(cache) = load_library_cache(path) {
            debug!(
                count = cache.games.len(),
                scanned_at_unix = cache.scanned_at_unix,
                "loaded game library from cache"
            );
            return (cache.games, true);
        }
    }
    let games = scan_library(roots);
    if let Some(path) = cache_path {
        if let Err(error) = save_library_cache(path, &games, now_unix_seconds()) {
            warn!(%error, "could not persist game library cache");
        }
    }
    (games, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIBRARY_FOLDERS: &str = r#""libraryfolders"
{
    "0"
    {
        "path" "C:\\Program Files (x86)\\Steam"
        "apps"
        {
            "730" "12345"
        }
    }
    "1"
    {
        "path" "D:\\SteamLibrary"
    }
}
"#;

    const APP_MANIFEST: &str = r#""AppState"
{
    "appid" "730"
    "name" "Counter-Strike 2"
    "installdir" "Counter-Strike Global Offensive"
    "StateFlags" "4"
}
"#;

    #[test]
    fn parses_library_folders_vdf_fixture() {
        let paths = parse_library_folders(LIBRARY_FOLDERS);
        assert_eq!(
            paths,
            vec![
                "C:\\Program Files (x86)\\Steam".to_owned(),
                "D:\\SteamLibrary".to_owned()
            ]
        );
    }

    #[test]
    fn parses_app_manifest_fixture_to_appid_and_name() {
        let manifest = parse_app_manifest(APP_MANIFEST).expect("fixture must parse");
        assert_eq!(manifest.appid, 730);
        assert_eq!(manifest.name, "Counter-Strike 2");
        assert_eq!(manifest.install_dir_name, "Counter-Strike Global Offensive");
    }

    #[test]
    fn app_manifest_without_numeric_appid_is_rejected() {
        assert!(parse_app_manifest("\"AppState\" { \"name\" \"X\" }").is_none());
        assert!(parse_app_manifest("\"AppState\" { \"appid\" \"abc\" }").is_none());
        assert!(parse_app_manifest("\"AppState\" { \"appid\" \"0\" }").is_none());
        assert!(parse_app_manifest("").is_none());
    }

    #[test]
    fn path_normalization_is_case_and_separator_insensitive() {
        assert_eq!(
            normalize_path_key_str("C:\\Games\\FOO\\.\\game.exe"),
            "c:/games/foo/game.exe"
        );
        assert_eq!(
            normalize_path_key_str("c:/games/foo//game.exe"),
            "c:/games/foo/game.exe"
        );
        assert_eq!(
            normalize_path_key_str("C:\\Games\\Other\\..\\FOO\\game.exe"),
            "c:/games/foo/game.exe"
        );
        assert_eq!(exe_key("D:\\Lib\\Game.EXE"), "exe:d:/lib/game.exe");
    }

    #[test]
    fn dedupe_merges_steam_and_start_menu_on_same_exe() {
        let steam = GameEntry::steam(
            730,
            "Counter-Strike 2".to_owned(),
            PathBuf::from("D:\\SteamLibrary\\steamapps\\common\\cs2"),
            vec![PathBuf::from(
                "D:\\SteamLibrary\\steamapps\\common\\cs2\\game.exe",
            )],
        );
        let start_menu = GameEntry::from_exe(
            "Counter-Strike 2".to_owned(),
            PathBuf::from("d:/steamlibrary/steamapps/common/cs2/GAME.EXE"),
            GameSource::StartMenu,
        );
        let deduped = dedupe_games(vec![start_menu, steam]);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].source, GameSource::Steam);
        assert_eq!(deduped[0].steam_appid, Some(730));
        assert_eq!(deduped[0].key, "steam:730");
    }

    #[test]
    fn dedupe_by_appid_and_keeps_distinct_games() {
        let a = GameEntry::steam(
            570,
            "Dota 2".to_owned(),
            PathBuf::from("C:\\Steam\\common\\dota"),
            vec![],
        );
        let b = GameEntry::steam(
            570,
            "Dota 2".to_owned(),
            PathBuf::from("C:\\Steam\\common\\dota"),
            vec![],
        );
        let c = GameEntry::from_exe(
            "Indie".to_owned(),
            PathBuf::from("E:\\Indie\\indie.exe"),
            GameSource::UserFolder,
        );
        let deduped = dedupe_games(vec![a, b, c]);
        assert_eq!(deduped.len(), 2);
        // Sorted by name.
        assert_eq!(deduped[0].name, "Dota 2");
        assert_eq!(deduped[1].name, "Indie");
    }

    #[test]
    fn steam_url_requires_a_valid_appid() {
        assert_eq!(
            steam_rungame_url(730).as_deref(),
            Some("steam://rungameid/730")
        );
        assert_eq!(steam_rungame_url(0), None);
    }

    #[test]
    fn launch_plan_prefers_steam_url_and_uses_exe_working_dir() {
        let steam = GameEntry::steam(
            730,
            "CS2".to_owned(),
            PathBuf::from("C:\\Steam\\cs2"),
            vec![PathBuf::from("C:\\Steam\\cs2\\cs2.exe")],
        );
        let plan = launch_plan(&steam).expect("steam plan");
        assert_eq!(plan.program, "steam://rungameid/730");
        assert!(plan.via_shell_open);

        let exe = GameEntry::from_exe(
            "Indie".to_owned(),
            PathBuf::from("E:\\Indie\\indie.exe"),
            GameSource::UserFolder,
        );
        let plan = launch_plan(&exe).expect("exe plan");
        assert!(plan.program.ends_with("indie.exe"));
        assert_eq!(
            plan.working_dir,
            exe.exe_path
                .as_ref()
                .unwrap()
                .parent()
                .map(Path::to_path_buf)
        );
        assert!(!plan.via_shell_open);

        let orphan = GameEntry {
            key: "steam:0".to_owned(),
            name: "Broken".to_owned(),
            source: GameSource::Steam,
            steam_appid: Some(0),
            exe_path: None,
            install_dir: None,
            exe_candidates: vec![],
        };
        assert!(launch_plan(&orphan).is_none());
        assert!(launch_game(&orphan).is_err());
    }

    #[test]
    fn executable_ranking_filters_helpers_and_prefers_largest() {
        let entries = vec![
            ("unins000.exe".to_owned(), 900_000),
            ("crashpad_handler.exe".to_owned(), 500_000),
            ("redist.exe".to_owned(), 100_000),
            ("game.exe".to_owned(), 50_000_000),
            ("helper.exe".to_owned(), 200_000),
            ("notes.txt".to_owned(), 999_999_999),
        ];
        assert_eq!(
            rank_executable_candidates(&entries),
            vec![
                "game.exe".to_owned(),
                "redist.exe".to_owned(),
                "helper.exe".to_owned()
            ]
        );
        assert!(executable_stem_ignored("Uninstall"));
        assert!(!executable_stem_ignored("game"));
    }

    fn lnk_fixture_ansi(target: &str) -> Vec<u8> {
        // Header (76 bytes) with HasLinkInfo (0x2), then a LinkInfo block
        // whose LocalBasePathOffset points at the ANSI target string.
        let mut bytes = vec![0u8; 76];
        let flags: u32 = 0x2;
        bytes[20..24].copy_from_slice(&flags.to_le_bytes());
        let path_bytes = target.as_bytes();
        let link_info_size: u32 = 28 + path_bytes.len() as u32 + 1;
        let mut link_info = Vec::new();
        link_info.extend_from_slice(&link_info_size.to_le_bytes());
        link_info.extend_from_slice(&28u32.to_le_bytes()); // header size
        link_info.extend_from_slice(&0u32.to_le_bytes()); // flags: ANSI
        link_info.extend_from_slice(&28u32.to_le_bytes()); // volume offset
        link_info.extend_from_slice(&28u32.to_le_bytes()); // local base offset
        link_info.extend_from_slice(&0u32.to_le_bytes());
        link_info.extend_from_slice(&0u32.to_le_bytes());
        link_info.extend_from_slice(path_bytes);
        link_info.push(0);
        bytes.extend_from_slice(&link_info);
        bytes
    }

    #[test]
    fn parses_lnk_local_base_path() {
        let bytes = lnk_fixture_ansi("C:\\Games\\Indie\\indie.exe");
        assert_eq!(
            parse_lnk_local_base_path(&bytes).as_deref(),
            Some("C:\\Games\\Indie\\indie.exe")
        );
        assert_eq!(parse_lnk_local_base_path(&[0u8; 8]), None);
        let no_link_info = vec![0u8; 128];
        assert_eq!(parse_lnk_local_base_path(&no_link_info), None);
    }

    #[test]
    fn uninstall_acceptance_rejects_runtimes_and_non_exe_hints() {
        assert!(!acceptable_uninstall_entry(
            "Some Indie Game",
            "\"E:\\Games\\indie.exe\",0"
        ));
        assert!(acceptable_uninstall_entry(
            "Some Indie Game",
            "E:\\Games\\indie.exe"
        ));
        assert!(!acceptable_uninstall_entry(
            "Microsoft Visual C++ 2015-2022 Redistributable (x64)",
            "C:\\Windows\\System32\\vcredist.exe"
        ));
        assert!(!acceptable_uninstall_entry("", "E:\\Games\\indie.exe"));
        assert_eq!(
            clean_exe_hint("\"E:\\Games\\indie.exe\",0"),
            "E:\\Games\\indie.exe"
        );
    }

    #[test]
    fn library_cache_round_trips_through_disk() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-games-cache-test-{}-{nonce}",
            std::process::id()
        ));
        let path = dir.join("game-library.json");
        let games = vec![GameEntry::steam(
            730,
            "Counter-Strike 2".to_owned(),
            PathBuf::from("D:\\SteamLibrary\\cs2"),
            vec![PathBuf::from("D:\\SteamLibrary\\cs2\\cs2.exe")],
        )];
        save_library_cache(&path, &games, 1_700_000_000).expect("cache saves");
        let loaded = load_library_cache(&path).expect("cache loads");
        assert_eq!(loaded.scanned_at_unix, 1_700_000_000);
        assert_eq!(loaded.games, games);
        let _ = fs::remove_dir_all(&dir);
    }
}
