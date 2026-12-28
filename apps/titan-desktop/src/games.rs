//! Game library model and pure parsing/normalization logic (ticket 03).
//!
//! Everything in this module is platform-independent and unit-tested:
//! Steam `libraryfolders.vdf` / `appmanifest_*.acf` parsing, a minimal
//! Windows `.lnk` parser, path normalization, de-duplication, Steam launch
//! URL construction and the on-disk library cache. Platform adapters
//! (registry reads, folder walks, launching) live in `crate::platform`.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

/// Where a library entry was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameSource {
    Steam,
    UninstallRegistry,
    StartMenu,
    UserFolder,
}

impl GameSource {
    /// Short label shown in the UI source badge.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::UninstallRegistry => "Installed",
            Self::StartMenu => "Start menu",
            Self::UserFolder => "Your folder",
        }
    }
}

/// How the game is launched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameKind {
    /// Launched through the Steam client (`steam://rungameid/<appid>`).
    Steam { appid: u32 },
    /// Launched directly from its executable path.
    Exe { path: String },
    /// Launched from a Start-menu shortcut's resolved target.
    Shortcut {
        target: String,
        arguments: String,
        working_dir: String,
    },
}

impl GameKind {
    /// The executable path used for de-duplication and process matching:
    /// the exe itself for exe/shortcut games, the on-disk exe for Steam
    /// games when one is known.
    pub fn executable_path(&self) -> Option<&str> {
        match self {
            Self::Steam { .. } => None,
            Self::Exe { path } => Some(path.as_str()),
            Self::Shortcut { target, .. } => Some(target.as_str()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameEntry {
    pub title: String,
    pub kind: GameKind,
    pub source: GameSource,
    /// Lower-cased exe file names that indicate this game is running
    /// (used by the play-time tracker, ticket 04). Always populated for
    /// exe/shortcut games; for Steam games it holds the top-level exes
    /// found in the install directory.
    pub process_names: Vec<String>,
    /// Full path of the primary executable when known (Steam games may
    /// know one; used for exact process matching and de-duplication).
    pub executable_path: Option<String>,
    /// Steam install directory (`<library>/steamapps/common/<installdir>`)
    /// when known.
    pub install_dir: Option<String>,
}

impl GameEntry {
    /// Builds an exe-backed entry (uninstall registry, user folders).
    pub fn from_exe(title: impl Into<String>, path: impl Into<String>, source: GameSource) -> Self {
        let path = path.into();
        Self {
            process_names: vec![exe_file_name(&path).to_lowercase()],
            title: title.into(),
            kind: GameKind::Exe { path: path.clone() },
            source,
            executable_path: Some(path),
            install_dir: None,
        }
    }

    /// Builds a Steam entry.
    pub fn steam(
        title: impl Into<String>,
        appid: u32,
        install_dir: Option<String>,
        process_names: Vec<String>,
        executable_path: Option<String>,
    ) -> Self {
        Self {
            title: title.into(),
            kind: GameKind::Steam { appid },
            source: GameSource::Steam,
            process_names,
            executable_path,
            install_dir,
        }
    }

    /// Builds a Start-menu shortcut entry. Returns `None` when the target
    /// is not an `.exe` (shortcuts to documents/URLs are not games).
    pub fn from_shortcut(
        title: impl Into<String>,
        target: LnkTarget,
        shortcut_path: &str,
    ) -> Option<Self> {
        if !target.path.to_lowercase().ends_with(".exe") {
            return None;
        }
        let exe_name = exe_file_name(&target.path).to_lowercase();
        Some(Self {
            title: title.into(),
            kind: GameKind::Shortcut {
                target: target.path.clone(),
                arguments: target.arguments,
                working_dir: target.working_dir,
            },
            source: GameSource::StartMenu,
            process_names: vec![exe_name],
            executable_path: Some(target.path),
            install_dir: Some(parent_dir(shortcut_path).to_owned()),
        })
    }

    /// Stable de-duplication key: Steam games by appid, everything else by
    /// normalized executable path (ticket 03 R4).
    pub fn dedup_key(&self) -> String {
        match &self.kind {
            GameKind::Steam { appid } => format!("steam:{appid}"),
            GameKind::Exe { path } => format!("exe:{}", normalize_path_key(path)),
            GameKind::Shortcut { target, .. } => {
                format!("exe:{}", normalize_path_key(target))
            }
        }
    }
}

/// File-name component of a Windows-style path (text after the last `\` or `/`).
pub fn exe_file_name(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"');
    trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .to_owned()
}

/// Parent directory of a Windows-style path (text before the last separator).
pub fn parent_dir(path: &str) -> &str {
    let trimmed = path.trim().trim_matches('"');
    match trimmed.rfind(['\\', '/']) {
        Some(index) => &trimmed[..index],
        None => "",
    }
}

/// Normalizes a Windows path for comparison: unify separators to `\`,
/// lowercase, collapse duplicate separators and `.`/`..` segments, strip
/// surrounding quotes/whitespace and any trailing separator. Pure string
/// work so it behaves identically on every host OS (unit tests run on
/// Linux, the real paths are Windows paths).
pub fn normalize_path_key(path: &str) -> String {
    let trimmed = path.trim().trim_matches('"').trim();
    let unified = trimmed.replace('/', "\\");
    let is_unc = unified.starts_with("\\\\");
    let mut segments: Vec<&str> = Vec::new();
    for segment in unified.split('\\') {
        match segment {
            "" | "." => {}
            ".." => {
                // `..` pops the previous segment; a leading `..` on an
                // absolute path is dropped (it cannot escape the root).
                let _ = segments.pop();
            }
            other => segments.push(other),
        }
    }
    let joined = segments.join("\\");
    let lowered = joined.to_lowercase();
    if is_unc {
        format!("\\\\{lowered}")
    } else {
        lowered
    }
}

/// Removes duplicate games (ticket 03 R4). Steam entries win over
/// exe/shortcut entries that point at the same executable, so a Steam game
/// also found via the uninstall registry or a Start-menu shortcut is
/// listed once, as Steam.
pub fn dedupe_games(games: Vec<GameEntry>) -> Vec<GameEntry> {
    // Normalized exe locations owned by Steam games (exact exe path, plus
    // every candidate process exe inside the install directory).
    let mut steam_exe_keys: HashSet<String> = HashSet::new();
    for game in &games {
        if let GameKind::Steam { .. } = game.kind {
            if let Some(exe) = &game.executable_path {
                steam_exe_keys.insert(normalize_path_key(exe));
            }
            if let Some(dir) = &game.install_dir {
                for name in &game.process_names {
                    steam_exe_keys.insert(normalize_path_key(&format!("{dir}\\{name}")));
                }
            }
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut kept: Vec<GameEntry> = Vec::new();
    for game in games {
        if !matches!(game.kind, GameKind::Steam { .. }) {
            if let Some(exe) = game.kind.executable_path() {
                if steam_exe_keys.contains(&normalize_path_key(exe)) {
                    continue;
                }
            }
        }
        if seen.insert(game.dedup_key()) {
            kept.push(game);
        }
    }
    kept
}

/// Sorts games by title (case-insensitive) for display.
pub fn sort_games(games: &mut [GameEntry]) {
    games.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.dedup_key().cmp(&b.dedup_key()))
    });
}

// ---------------------------------------------------------------------------
// Steam helpers (ticket 03 R2)
// ---------------------------------------------------------------------------

/// Parses a Steam appid from text (ACF/VDF values, URLs). Only plain
/// non-negative decimal integers are accepted.
pub fn parse_steam_appid(text: &str) -> Option<u32> {
    let trimmed = text.trim().trim_matches('"');
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<u32>().ok().filter(|appid| *appid > 0)
}

/// Builds the `steam://rungameid/<appid>` launch URL. Appid 0 is invalid.
pub fn steam_launch_url(appid: u32) -> Option<String> {
    if appid == 0 {
        return None;
    }
    Some(format!("steam://rungameid/{appid}"))
}

// ---------------------------------------------------------------------------
// Minimal Valve KeyValues (VDF/ACF) parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum VdfToken {
    Str(String),
    Open,
    Close,
}

#[derive(Debug, Clone, PartialEq)]
enum VdfNode {
    Value(String),
    Object(Vec<(String, VdfNode)>),
}

fn tokenize_vdf(text: &str) -> Vec<VdfToken> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '/' if chars.peek() == Some(&'/') => {
                // Line comment: skip to end of line.
                for skipped in chars.by_ref() {
                    if skipped == '\n' {
                        break;
                    }
                }
            }
            '{' => tokens.push(VdfToken::Open),
            '}' => tokens.push(VdfToken::Close),
            '"' => {
                let mut value = String::new();
                while let Some(ch) = chars.next() {
                    match ch {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('"') => value.push('"'),
                            Some('\\') => value.push('\\'),
                            Some(other) => {
                                value.push('\\');
                                value.push(other);
                            }
                            None => value.push('\\'),
                        },
                        other => value.push(other),
                    }
                }
                tokens.push(VdfToken::Str(value));
            }
            _ => {
                let mut value = String::new();
                value.push(c);
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || matches!(next, '{' | '}' | '"') {
                        break;
                    }
                    value.push(chars.next().unwrap_or_default());
                }
                tokens.push(VdfToken::Str(value));
            }
        }
    }
    tokens
}

fn parse_vdf_pairs(tokens: &[VdfToken], pos: &mut usize) -> Vec<(String, VdfNode)> {
    let mut pairs = Vec::new();
    while *pos < tokens.len() {
        match &tokens[*pos] {
            VdfToken::Close => {
                *pos += 1;
                return pairs;
            }
            VdfToken::Open => {
                *pos += 1;
            }
            VdfToken::Str(key) => {
                let key = key.clone();
                *pos += 1;
                if *pos >= tokens.len() {
                    pairs.push((key, VdfNode::Value(String::new())));
                    break;
                }
                match &tokens[*pos] {
                    VdfToken::Open => {
                        *pos += 1;
                        let children = parse_vdf_pairs(tokens, pos);
                        pairs.push((key, VdfNode::Object(children)));
                    }
                    VdfToken::Str(value) => {
                        pairs.push((key, VdfNode::Value(value.clone())));
                        *pos += 1;
                    }
                    VdfToken::Close => {
                        pairs.push((key, VdfNode::Value(String::new())));
                    }
                }
            }
        }
    }
    pairs
}

fn parse_vdf(text: &str) -> Option<VdfNode> {
    let tokens = tokenize_vdf(text);
    if tokens.is_empty() {
        return None;
    }
    let mut pos = 0;
    // A document is usually one root key wrapping an object, but tolerate
    // a bare object or bare pairs as well.
    let pairs = parse_vdf_pairs(&tokens, &mut pos);
    Some(VdfNode::Object(pairs))
}

fn vdf_get<'a>(node: &'a VdfNode, key: &str) -> Option<&'a VdfNode> {
    match node {
        VdfNode::Object(pairs) => pairs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v),
        VdfNode::Value(_) => None,
    }
}

fn vdf_as_str(node: &VdfNode) -> Option<&str> {
    match node {
        VdfNode::Value(value) => Some(value.as_str()),
        VdfNode::Object(_) => None,
    }
}

fn vdf_as_object(node: &VdfNode) -> Option<&Vec<(String, VdfNode)>> {
    match node {
        VdfNode::Object(pairs) => Some(pairs),
        VdfNode::Value(_) => None,
    }
}

/// One Steam library folder from `libraryfolders.vdf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamLibraryFolder {
    /// Library root as written in the file (e.g. `D:\SteamLibrary`).
    pub path: String,
    /// Appids listed under the modern `apps` table (may be empty for
    /// legacy files).
    pub appids: Vec<u32>,
}

/// Parses `steamapps/libraryfolders.vdf` (both the modern table format and
/// the legacy flat format) into library folder paths.
pub fn parse_libraryfolders(text: &str) -> Vec<SteamLibraryFolder> {
    let Some(root) = parse_vdf(text) else {
        return Vec::new();
    };
    let Some(folders_node) = vdf_get(&root, "libraryfolders") else {
        return Vec::new();
    };
    let Some(entries) = vdf_as_object(folders_node) else {
        return Vec::new();
    };

    let mut folders: Vec<SteamLibraryFolder> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (key, node) in entries {
        // Legacy entries are plain numeric keys mapping to a path string,
        // mixed with metadata keys (TimeNextStatsReport, ContentStatsID).
        if key.parse::<usize>().is_err() && vdf_as_str(node).is_some() {
            continue;
        }
        let (path, appids) = match node {
            VdfNode::Object(_) => {
                let Some(path) = vdf_get(node, "path").and_then(vdf_as_str) else {
                    continue;
                };
                let mut appids = Vec::new();
                if let Some(apps) = vdf_get(node, "apps").and_then(vdf_as_object) {
                    for (appid_key, _) in apps {
                        if let Some(appid) = parse_steam_appid(appid_key) {
                            appids.push(appid);
                        }
                    }
                }
                (path.to_owned(), appids)
            }
            VdfNode::Value(path) => {
                if key.parse::<usize>().is_err() {
                    continue;
                }
                (path.clone(), Vec::new())
            }
        };
        let path = path.trim().trim_matches('"').to_owned();
        if path.is_empty() || !seen.insert(normalize_path_key(&path)) {
            continue;
        }
        folders.push(SteamLibraryFolder { path, appids });
    }
    folders
}

/// A parsed `steamapps/appmanifest_<appid>.acf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppManifest {
    pub appid: u32,
    pub name: String,
    /// Folder name under `steamapps/common/` (may be empty when absent).
    pub installdir: String,
}

/// Parses an appmanifest into appid, display name and install directory.
pub fn parse_appmanifest(text: &str) -> Option<AppManifest> {
    let root = parse_vdf(text)?;
    let state = vdf_get(&root, "AppState").unwrap_or(&root);
    let appid = parse_steam_appid(vdf_get(state, "appid").and_then(vdf_as_str)?)?;
    let name = vdf_get(state, "name")
        .and_then(vdf_as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    let installdir = vdf_get(state, "installdir")
        .and_then(vdf_as_str)
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some(AppManifest {
        appid,
        name,
        installdir,
    })
}

// ---------------------------------------------------------------------------
// Windows shortcut (.lnk) parsing
// ---------------------------------------------------------------------------

/// Resolved target of a Start-menu shortcut.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LnkTarget {
    pub path: String,
    pub arguments: String,
    pub working_dir: String,
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Reads a NUL-terminated ANSI string starting at `offset`.
fn read_ansi_cstr(bytes: &[u8], offset: usize) -> Option<(String, usize)> {
    let slice = bytes.get(offset..)?;
    let end = slice.iter().position(|&b| b == 0)?;
    // `end` is relative to offset; next position is just past the NUL.
    Some((
        String::from_utf8_lossy(&slice[..end]).into_owned(),
        offset + end + 1,
    ))
}

/// Reads a NUL-terminated UTF-16LE string starting at `offset`.
fn read_utf16_cstr(bytes: &[u8], offset: usize) -> Option<(String, usize)> {
    let mut units: Vec<u16> = Vec::new();
    let mut pos = offset;
    loop {
        let unit = read_u16(bytes, pos)?;
        pos += 2;
        if unit == 0 {
            break;
        }
        units.push(unit);
    }
    Some((String::from_utf16_lossy(&units), pos))
}

fn read_cstr(bytes: &[u8], offset: usize, unicode: bool) -> Option<(String, usize)> {
    if unicode {
        read_utf16_cstr(bytes, offset)
    } else {
        read_ansi_cstr(bytes, offset)
    }
}

const SHELL_LINK_CLSID: [u8; 16] = [
    0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const LNK_HAS_LINK_TARGET_ID_LIST: u32 = 0x0000_0001;
const LNK_HAS_LINK_INFO: u32 = 0x0000_0002;
const LNK_HAS_NAME: u32 = 0x0000_0004;
const LNK_HAS_RELATIVE_PATH: u32 = 0x0000_0008;
const LNK_HAS_WORKING_DIR: u32 = 0x0000_0010;
const LNK_HAS_ARGUMENTS: u32 = 0x0000_0020;
const LNK_IS_UNICODE: u32 = 0x0000_0080;

/// Parses a `.lnk` file image (MS-SHLLINK) far enough to recover the local
/// target path, working directory and arguments. Returns `None` for
/// malformed or non-local shortcut data — callers skip those entries.
pub fn parse_lnk(bytes: &[u8]) -> Option<LnkTarget> {
    if bytes.len() < 76 || read_u32(bytes, 0)? != 0x0000_004C {
        return None;
    }
    if bytes.get(4..20)? != SHELL_LINK_CLSID {
        return None;
    }
    let flags = read_u32(bytes, 20)?;
    let unicode = flags & LNK_IS_UNICODE != 0;
    let mut offset = 76usize;

    if flags & LNK_HAS_LINK_TARGET_ID_LIST != 0 {
        let id_list_size = usize::from(read_u16(bytes, offset)?);
        offset += 2 + id_list_size;
    }

    let mut target = LnkTarget::default();
    if flags & LNK_HAS_LINK_INFO != 0 {
        let info_start = offset;
        let header_size = read_u32(bytes, info_start + 4)? as usize;
        let local_base_path_offset = read_u32(bytes, info_start + 16)? as usize;
        let common_suffix_offset = read_u32(bytes, info_start + 24)? as usize;
        let unicode_offset = if header_size >= 32 {
            read_u32(bytes, info_start + 28)?
        } else {
            0
        };
        let unicode_suffix_offset = if header_size >= 36 {
            read_u32(bytes, info_start + 32)?
        } else {
            0
        };

        // Prefer the Unicode local base path when the header carries one.
        let path = if unicode_offset != 0 {
            read_utf16_cstr(bytes, info_start + unicode_offset as usize).map(|(value, _)| value)
        } else if local_base_path_offset != 0 {
            read_ansi_cstr(bytes, info_start + local_base_path_offset).map(|(value, _)| value)
        } else {
            None
        };
        if let Some(path) = path.filter(|value| !value.is_empty()) {
            target.path = path;
        } else if unicode_suffix_offset != 0 {
            if let Some((value, _)) =
                read_utf16_cstr(bytes, info_start + unicode_suffix_offset as usize)
            {
                target.path = value;
            }
        } else if common_suffix_offset != 0 {
            if let Some((value, _)) = read_ansi_cstr(bytes, info_start + common_suffix_offset) {
                target.path = value;
            }
        }

        let link_info_size = read_u32(bytes, info_start)? as usize;
        if link_info_size == 0 {
            return None;
        }
        offset = info_start + link_info_size;
    }

    // StringData sections follow in a fixed order; navigate to the ones we
    // need (working directory, arguments) and stop there.
    let read_section = |offset: &mut usize| -> Option<String> {
        let (value, next) = read_cstr(bytes, *offset, unicode)?;
        *offset = next;
        Some(value)
    };
    if flags & LNK_HAS_NAME != 0 {
        read_section(&mut offset)?;
    }
    if flags & LNK_HAS_RELATIVE_PATH != 0 {
        read_section(&mut offset)?;
    }
    if flags & LNK_HAS_WORKING_DIR != 0 {
        target.working_dir = read_section(&mut offset).unwrap_or_default();
    }
    if flags & LNK_HAS_ARGUMENTS != 0 {
        target.arguments = read_section(&mut offset).unwrap_or_default();
    }

    if target.path.is_empty() {
        return None;
    }
    Some(target)
}

// ---------------------------------------------------------------------------
// Heuristics for generic scan sources (uninstall registry, Start menu)
// ---------------------------------------------------------------------------

/// Publishers whose installed programs are treated as probable games when
/// found through the Windows uninstall registry (ticket 03 R1). Matching
/// is case-insensitive; short tokens are matched as whole words so e.g.
/// "EA" inside "TeamViewer" never matches.
const KNOWN_GAME_PUBLISHERS: &[&str] = &[
    "valve",
    "electronic arts",
    "ubisoft",
    "epic games",
    "gog sp. z o.o.",
    "gog",
    "riot games",
    "blizzard",
    "rockstar",
    "bethesda",
    "activision",
    "square enix",
    "capcom",
    "bandai namco",
    "sega",
    "warner bros",
    "paradox",
    "frontier",
    "deep silver",
    "thq",
    "cd projekt",
    "id software",
    "krafton",
    "hoyoverse",
    "mihoyo",
];

/// Path segments (lower-cased) that strongly suggest a game install.
const KNOWN_GAME_PATH_SEGMENTS: &[&str] = &[
    "steamapps",
    "epic games",
    "gog games",
    "good old games",
    "riot games",
    "battle.net",
    "ea games",
    "origin games",
    "xboxgames",
];

fn publisher_looks_like_game(publisher: &str) -> bool {
    let normalized = publisher.trim().to_lowercase();
    if normalized.is_empty() {
        return false;
    }
    if normalized == "ea" || normalized == "2k" {
        return true;
    }
    KNOWN_GAME_PUBLISHERS
        .iter()
        .any(|known| normalized.contains(known))
}

fn path_looks_like_game(exe_path: &str) -> bool {
    let normalized = normalize_path_key(exe_path);
    normalized.split('\\').any(|segment| {
        KNOWN_GAME_PATH_SEGMENTS.contains(&segment)
            || segment == "games"
            || segment.ends_with(" games")
            || segment == "xboxgames"
    })
}

/// Decides whether an entry found via a generic source (uninstaller
/// registry, Start menu) is probably a game. Steam-library and
/// user-folder entries never pass through this filter — those sources are
/// already explicit. Windows OS components (Microsoft-published) are
/// excluded first so "Microsoft Game Bar" style entries never qualify.
pub fn is_probable_game(
    title: &str,
    publisher: Option<&str>,
    exe_path: &str,
    from_games_folder: bool,
) -> bool {
    let _ = title;
    if let Some(publisher) = publisher {
        let normalized = publisher.trim().to_lowercase();
        if normalized.starts_with("microsoft") {
            return false;
        }
        if publisher_looks_like_game(publisher) {
            return true;
        }
    }
    from_games_folder || path_looks_like_game(exe_path)
}

/// Known non-game helper executables that sit next to real games
/// (un/installers, crash handlers, redistributables). Used to keep
/// user-folder scans from listing them as games. Prefixes only count at
/// a word boundary, so a game literally named e.g. `SetupTycoon.exe`
/// is not mistaken for an installer.
pub fn is_helper_executable(file_name: &str) -> bool {
    let lower = exe_file_name(file_name).to_lowercase();
    const PREFIXES: &[&str] = &[
        "unins",
        "setup",
        "install",
        "crash",
        "vcredist",
        "vc_redist",
        "dxsetup",
        "dotnet",
        "oalinst",
        "redist",
    ];
    let has_helper_prefix = |prefix: &str| {
        lower.starts_with(prefix)
            && lower[prefix.len()..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphabetic())
    };
    PREFIXES.iter().any(|prefix| has_helper_prefix(prefix))
        || lower.contains("prereq")
        || lower.contains("crashhandler")
        || lower.contains("crashpad")
}

/// Derives a display title from an executable path: file stem with
/// separators turned into spaces (`Cool_Game-2.exe` → `Cool Game 2`).
pub fn title_from_exe_path(path: &str) -> String {
    let name = exe_file_name(path);
    let stem = name
        .strip_suffix(".exe")
        .or_else(|| name.strip_suffix(".EXE"))
        .unwrap_or(&name);
    let cleaned: String = stem
        .chars()
        .map(|c| if c == '_' || c == '-' { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        "Unknown game".to_owned()
    } else {
        collapsed
    }
}

// ---------------------------------------------------------------------------
// On-disk library cache (ticket 03 R6)
// ---------------------------------------------------------------------------

/// Cache format version. Bump when the serialized shape changes.
pub const LIBRARY_CACHE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct GameLibraryCache {
    version: u32,
    games: Vec<GameEntry>,
}

/// Loads the cached library from `path`. Any failure (missing file, newer
/// format, corrupt JSON) yields `None`, meaning "scan again".
pub fn load_library_cache(path: &Path) -> Option<Vec<GameEntry>> {
    let contents = std::fs::read_to_string(path).ok()?;
    let cache: GameLibraryCache = serde_json::from_str(&contents).ok()?;
    if cache.version != LIBRARY_CACHE_VERSION {
        return None;
    }
    Some(cache.games)
}

/// Persists the library scan result to `path` (temp file + rename, like
/// the config writer). Failures are reported to the caller for logging;
/// the in-memory library stays usable either way.
pub fn save_library_cache(path: &Path, games: &[GameEntry]) -> Result<(), String> {
    let cache = GameLibraryCache {
        version: LIBRARY_CACHE_VERSION,
        games: games.to_vec(),
    };
    let contents = serde_json::to_string_pretty(&cache)
        .map_err(|error| format!("could not serialize game library cache: {error}"))?;
    let parent = path
        .parent()
        .ok_or_else(|| "library cache path has no parent directory".to_owned())?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("could not create cache directory {parent:?}: {error}"))?;
    let mut temp_name = path.as_os_str().to_owned();
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp_path = std::path::PathBuf::from(temp_name);
    std::fs::write(&temp_path, contents)
        .map_err(|error| format!("could not write temporary cache {temp_path:?}: {error}"))?;
    std::fs::rename(&temp_path, path)
        .map_err(|error| format!("could not replace cache at {path:?}: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- Steam appid / URL -------------------------------------------------

    #[test]
    fn steam_launch_url_is_built_for_valid_appids() {
        assert_eq!(
            steam_launch_url(570).as_deref(),
            Some("steam://rungameid/570")
        );
        assert_eq!(
            steam_launch_url(228980).as_deref(),
            Some("steam://rungameid/228980")
        );
    }

    #[test]
    fn steam_launch_url_rejects_invalid_appids() {
        assert_eq!(steam_launch_url(0), None);
    }

    #[test]
    fn steam_appid_parsing_accepts_only_plain_positive_integers() {
        assert_eq!(parse_steam_appid("570"), Some(570));
        assert_eq!(parse_steam_appid("\"228980\""), Some(228980));
        assert_eq!(parse_steam_appid(" 730 "), Some(730));
        assert_eq!(parse_steam_appid("0"), None);
        assert_eq!(parse_steam_appid(""), None);
        assert_eq!(parse_steam_appid("abc"), None);
        assert_eq!(parse_steam_appid("57a"), None);
        assert_eq!(parse_steam_appid("-5"), None);
        assert_eq!(parse_steam_appid("99999999999999999999"), None);
    }

    // -- Path normalization -------------------------------------------------

    #[test]
    fn path_normalization_unifies_separators_and_case() {
        assert_eq!(
            normalize_path_key("C:\\Games\\CoolGame\\GAME.EXE"),
            "c:\\games\\coolgame\\game.exe"
        );
        assert_eq!(
            normalize_path_key("C:/Games//CoolGame/./game.exe"),
            "c:\\games\\coolgame\\game.exe"
        );
        assert_eq!(
            normalize_path_key("  \"C:\\Games\\Sub\\..\\game.exe\"  "),
            "c:\\games\\game.exe"
        );
        assert_eq!(
            normalize_path_key("C:\\Games\\game.exe\\"),
            "c:\\games\\game.exe"
        );
        assert_eq!(
            normalize_path_key("\\\\Server\\Share\\game.exe"),
            "\\\\server\\share\\game.exe"
        );
    }

    // -- De-duplication -----------------------------------------------------

    const STEAM_EXE: &str = "D:\\SteamLibrary\\steamapps\\common\\Cool Game\\coolgame.exe";

    fn steam_entry(appid: u32, title: &str, exe: &str) -> GameEntry {
        GameEntry::steam(
            title,
            appid,
            Some("D:\\SteamLibrary\\steamapps\\common\\Cool Game".to_owned()),
            vec!["coolgame.exe".to_owned()],
            Some(exe.to_owned()),
        )
    }

    #[test]
    fn dedupe_removes_repeated_steam_and_exe_entries() {
        let games = vec![
            steam_entry(570, "Cool Game", STEAM_EXE),
            steam_entry(570, "Cool Game (copy)", STEAM_EXE),
            GameEntry::from_exe(
                "Other",
                "C:\\Games\\Other\\other.exe",
                GameSource::UserFolder,
            ),
            GameEntry::from_exe(
                "Other again",
                "c:/games/other/OTHER.EXE",
                GameSource::UserFolder,
            ),
        ];
        let deduped = dedupe_games(games);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].title, "Cool Game");
        assert_eq!(deduped[1].title, "Other");
    }

    #[test]
    fn dedupe_prefers_the_steam_entry_over_an_exe_entry_for_the_same_game() {
        let mut shortcut = GameEntry::from_exe(
            "Cool Game shortcut",
            "d:\\steamlibrary\\steamapps\\common\\cool game\\COOLGAME.EXE",
            GameSource::StartMenu,
        );
        shortcut.kind = GameKind::Shortcut {
            target: "d:\\steamlibrary\\steamapps\\common\\cool game\\COOLGAME.EXE".to_owned(),
            arguments: String::new(),
            working_dir: "D:\\SteamLibrary\\steamapps\\common\\Cool Game".to_owned(),
        };
        let games = vec![
            GameEntry::from_exe(
                "Cool Game",
                "D:\\SteamLibrary\\steamapps\\common\\Cool Game\\coolgame.exe",
                GameSource::UninstallRegistry,
            ),
            steam_entry(570, "Cool Game", STEAM_EXE),
            shortcut,
        ];
        let deduped = dedupe_games(games);
        assert_eq!(deduped.len(), 1);
        assert_eq!(deduped[0].source, GameSource::Steam);
        assert_eq!(deduped[0].dedup_key(), "steam:570");
    }

    #[test]
    fn dedup_keys_use_appid_or_normalized_exe_path() {
        let steam = steam_entry(570, "Cool Game", "C:\\x\\y.exe");
        assert_eq!(steam.dedup_key(), "steam:570");
        let exe = GameEntry::from_exe("T", "C:\\Games\\T\\T.EXE", GameSource::UserFolder);
        assert_eq!(exe.dedup_key(), "exe:c:\\games\\t\\t.exe");
    }

    // -- libraryfolders.vdf -------------------------------------------------

    const MODERN_LIBRARYFOLDERS: &str = r#""libraryfolders"
{
    "0"
    {
        "path"    "C:\\Program Files (x86)\\Steam"
        "label"   ""
        "contentid" "123456"
        "totalsize" "0"
        "apps"
        {
            "228980"  "52428800"
            "570"     "123456789"
        }
    }
    "1"
    {
        "path"    "D:\\SteamLibrary"
        "apps"
        {
            "730"     "987654"
        }
    }
}
"#;

    const LEGACY_LIBRARYFOLDERS: &str = r#""LibraryFolders"
{
    "TimeNextStatsReport" "1700000000"
    "ContentStatsID" "42"
    "1" "E:\\SteamLibrary"
}
"#;

    #[test]
    fn parses_modern_libraryfolders_vdf() {
        let folders = parse_libraryfolders(MODERN_LIBRARYFOLDERS);
        assert_eq!(folders.len(), 2);
        assert_eq!(folders[0].path, "C:\\Program Files (x86)\\Steam");
        assert_eq!(folders[0].appids, vec![228980, 570]);
        assert_eq!(folders[1].path, "D:\\SteamLibrary");
        assert_eq!(folders[1].appids, vec![730]);
    }

    #[test]
    fn parses_legacy_libraryfolders_vdf() {
        let folders = parse_libraryfolders(LEGACY_LIBRARYFOLDERS);
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].path, "E:\\SteamLibrary");
        assert!(folders[0].appids.is_empty());
    }

    #[test]
    fn libraryfolders_garbage_yields_no_folders() {
        assert!(parse_libraryfolders("").is_empty());
        assert!(parse_libraryfolders("not a vdf file at all {{{").is_empty());
        assert!(parse_libraryfolders("\"libraryfolders\" { }").is_empty());
    }

    // -- appmanifest_*.acf ---------------------------------------------------

    const SAMPLE_APPMANIFEST: &str = r#""AppState"
{
    "appid" "570"
    "universe" "1"
    "name" "Cool Game"
    "StateFlags" "4"
    "installdir" "cool game"
    "LastUpdated" "1700000000"
    "UserConfig"
    {
        "language" "english"
    }
}
"#;

    #[test]
    fn parses_appmanifest_into_appid_name_and_installdir() {
        let manifest = parse_appmanifest(SAMPLE_APPMANIFEST).expect("fixture parses");
        assert_eq!(manifest.appid, 570);
        assert_eq!(manifest.name, "Cool Game");
        assert_eq!(manifest.installdir, "cool game");
        let url = steam_launch_url(manifest.appid).expect("valid appid");
        assert_eq!(url, "steam://rungameid/570");
    }

    #[test]
    fn appmanifest_without_a_valid_appid_is_rejected() {
        assert!(parse_appmanifest("\"AppState\" { \"name\" \"No Id\" }").is_none());
        assert!(parse_appmanifest("\"AppState\" { \"appid\" \"abc\" }").is_none());
        assert!(parse_appmanifest("").is_none());
    }

    // -- .lnk parsing --------------------------------------------------------

    fn push_u16(bytes: &mut Vec<u8>, value: u16) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(bytes: &mut Vec<u8>, value: u32) {
        bytes.extend_from_slice(&value.to_le_bytes());
    }

    fn push_utf16_cstr(bytes: &mut Vec<u8>, value: &str) {
        for unit in value.encode_utf16() {
            push_u16(bytes, unit);
        }
        push_u16(bytes, 0);
    }

    /// Builds a minimal but well-formed .lnk: LinkInfo with a Unicode local
    /// base path, plus WorkingDir and Arguments string data (Unicode).
    fn sample_lnk() -> Vec<u8> {
        let mut bytes = Vec::new();
        push_u32(&mut bytes, 0x4C);
        bytes.extend_from_slice(&SHELL_LINK_CLSID);
        // LinkFlags: HasLinkInfo | HasWorkingDir | HasArguments | IsUnicode
        push_u32(
            &mut bytes,
            LNK_HAS_LINK_INFO | LNK_HAS_WORKING_DIR | LNK_HAS_ARGUMENTS | LNK_IS_UNICODE,
        );
        bytes.resize(76, 0);

        let info_start = bytes.len();
        // LinkInfo placeholder, filled after we know the layout.
        bytes.resize(info_start + 36, 0);
        // VolumeID: minimal 16-byte stub (parser does not read it).
        bytes.extend_from_slice(&[4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        let ansi_local_base_offset = (bytes.len() - info_start) as u32;
        bytes.push(0); // empty ANSI local base path
        let unicode_local_base_offset = (bytes.len() - info_start) as u32;
        push_utf16_cstr(&mut bytes, "C:\\Games\\Cool Game\\cool.exe");
        let link_info_size = (bytes.len() - info_start) as u32;

        let put_u32 = |bytes: &mut Vec<u8>, offset: usize, value: u32| {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        };
        put_u32(&mut bytes, info_start, link_info_size);
        put_u32(&mut bytes, info_start + 4, 36); // header size
        put_u32(&mut bytes, info_start + 8, 1); // VolumeIDAndLocalBasePath
        put_u32(&mut bytes, info_start + 12, 36); // VolumeIDOffset
        put_u32(&mut bytes, info_start + 16, ansi_local_base_offset);
        put_u32(&mut bytes, info_start + 20, 0); // CommonNetworkRelativePathOffset
        put_u32(&mut bytes, info_start + 24, 0); // CommonPathSuffixOffset
        put_u32(&mut bytes, info_start + 28, unicode_local_base_offset);
        put_u32(&mut bytes, info_start + 32, 0); // CommonPathSuffixOffsetUnicode

        push_utf16_cstr(&mut bytes, "C:\\Games\\Cool Game"); // WorkingDir
        push_utf16_cstr(&mut bytes, "-windowed -fullscreen"); // Arguments
        bytes
    }

    #[test]
    fn parses_lnk_target_working_dir_and_arguments() {
        let target = parse_lnk(&sample_lnk()).expect("fixture lnk parses");
        assert_eq!(target.path, "C:\\Games\\Cool Game\\cool.exe");
        assert_eq!(target.working_dir, "C:\\Games\\Cool Game");
        assert_eq!(target.arguments, "-windowed -fullscreen");
    }

    #[test]
    fn lnk_parser_rejects_garbage() {
        assert!(parse_lnk(&[]).is_none());
        assert!(parse_lnk(b"this is not a shortcut").is_none());
        let mut truncated = sample_lnk();
        truncated.truncate(40);
        assert!(parse_lnk(&truncated).is_none());
        let mut wrong_clsid = sample_lnk();
        wrong_clsid[4] = 0xFF;
        assert!(parse_lnk(&wrong_clsid).is_none());
    }

    #[test]
    fn shortcut_entries_require_an_exe_target() {
        let target = LnkTarget {
            path: "C:\\Games\\Cool Game\\readme.txt".to_owned(),
            arguments: String::new(),
            working_dir: "C:\\Games\\Cool Game".to_owned(),
        };
        assert!(GameEntry::from_shortcut("Readme", target).is_none());

        let exe_target = LnkTarget {
            path: "C:\\Games\\Cool Game\\cool.exe".to_owned(),
            arguments: "-windowed".to_owned(),
            working_dir: "C:\\Games\\Cool Game".to_owned(),
        };
        let entry = GameEntry::from_shortcut("Cool Game", exe_target)
            .expect("exe shortcut becomes an entry");
        assert_eq!(entry.process_names, vec!["cool.exe".to_owned()]);
        assert_eq!(entry.install_dir.as_deref(), Some("C:\\Games\\Cool Game"));
    }

    // -- Probable-game heuristic ----------------------------------------------

    #[test]
    fn probable_game_accepts_known_publishers_and_game_paths() {
        assert!(is_probable_game(
            "Cool Game",
            Some("Valve"),
            "C:\\Program Files\\7-Zip\\7z.exe",
            false
        ));
        assert!(is_probable_game(
            "Whatever",
            Some("Electronic Arts"),
            "C:\\Games\\x\\x.exe",
            false
        ));
        assert!(is_probable_game(
            "X",
            None,
            "D:\\SteamLibrary\\steamapps\\common\\X\\x.exe",
            false
        ));
        assert!(is_probable_game(
            "Forza",
            Some("Xbox Game Studios"),
            "C:\\XboxGames\\Forza\\forza.exe",
            false
        ));
        assert!(is_probable_game(
            "Indie",
            None,
            "E:\\Games\\Indie\\indie.exe",
            false
        ));
        assert!(is_probable_game(
            "Folder Game",
            None,
            "C:\\Tools\\tool.exe",
            true
        ));
    }

    #[test]
    fn probable_game_rejects_utilities_and_microsoft_components() {
        assert!(!is_probable_game(
            "7-Zip",
            Some("Igor Pavlov"),
            "C:\\Program Files\\7-Zip\\7z.exe",
            false
        ));
        assert!(!is_probable_game(
            "Microsoft Game Bar",
            Some("Microsoft Corporation"),
            "C:\\Program Files\\WindowsApps\\GameBar\\gamebar.exe",
            false
        ));
        // "EA" as a substring of an unrelated publisher must not match.
        assert!(!is_probable_game(
            "Remote Tool",
            Some("TeamViewer GmbH"),
            "C:\\Program Files\\TeamViewer\\TeamViewer_Service.exe",
            false
        ));
    }

    #[test]
    fn helper_executables_are_not_games() {
        assert!(is_helper_executable("unins000.exe"));
        assert!(is_helper_executable("UE4PrereqSetup_x64.exe"));
        assert!(is_helper_executable("VC_redist.x64.exe"));
        assert!(is_helper_executable("UnityCrashHandler64.exe"));
        assert!(!is_helper_executable("coolgame.exe"));
        assert!(!is_helper_executable("SetupTycoon.exe"));
    }

    #[test]
    fn titles_are_derived_from_exe_paths() {
        assert_eq!(
            title_from_exe_path("C:\\Games\\Cool_Game-2.exe"),
            "Cool Game 2"
        );
        assert_eq!(title_from_exe_path("D:\\x\\game.EXE"), "game");
        assert_eq!(title_from_exe_path("C:\\Games\\.exe"), "Unknown game");
    }

    // -- Cache -----------------------------------------------------------------

    #[test]
    fn library_cache_round_trips_and_rejects_stale_formats() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-games-cache-test-{}-{nonce}",
            std::process::id()
        ));
        let path = dir.join("games-cache.json");
        let games = vec![
            steam_entry(570, "Cool Game", STEAM_EXE),
            GameEntry::from_exe(
                "Other",
                "C:\\Games\\Other\\other.exe",
                GameSource::UserFolder,
            ),
        ];

        assert!(load_library_cache(&path).is_none(), "missing cache -> scan");
        save_library_cache(&path, &games).expect("cache should save");
        let loaded = load_library_cache(&path).expect("cache should load");
        assert_eq!(loaded, games);

        // A cache from an unknown newer format must be ignored, not crash.
        std::fs::write(&path, "{\"version\":999,\"games\":[]}").expect("write future cache");
        assert!(load_library_cache(&path).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
