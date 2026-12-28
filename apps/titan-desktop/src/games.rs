//! Game-library scan and launch (ticket 03).
//!
//! Scan sources, in priority order:
//! 1. Steam libraries (`libraryfolders.vdf` + `steamapps/appmanifest_*.acf`);
//! 2. the Windows Uninstall registry keys (HKLM 64-bit, HKLM WOW6432Node,
//!    HKCU) — Windows only;
//! 3. Start-menu shortcuts (`.lnk` targets parsed from the shortcut file
//!    itself) — Windows only;
//! 4. user-selected folders (from `settings.toml`, `custom_game_folders`).
//!
//! Everything that can be decided without touching the OS (VDF/ACF parsing,
//! path normalization, de-duplication, `.lnk` target extraction, uninstall
//! string handling, Steam URL building) is a pure function with unit tests.
//! The OS-facing readers are thin wrappers around those pure functions and
//! live behind `#[cfg(target_os = "windows")]` where they use Win32 APIs.
//!
//! The scan result is cached in memory ([`GameLibrary`]); a rescan only
//! happens when the user asks for one (R6), never on every page visit.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Where a library entry was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameSource {
    Steam,
    UninstallRegistry,
    StartMenu,
    UserFolder,
}

impl GameSource {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::UninstallRegistry => "Installed apps",
            Self::StartMenu => "Start menu",
            Self::UserFolder => "Folder",
        }
    }
}

/// One launchable (or at least nameable) game discovered by the scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameEntry {
    pub name: String,
    /// Steam app id; `Some` exactly for Steam-library entries.
    pub appid: Option<u32>,
    /// Primary executable when one is known. For Steam entries this is
    /// the best-guess main `.exe` inside the install folder (largest
    /// non-crash-handler executable); launching a Steam game always goes
    /// through `steam://rungameid/<appid>` regardless (R2).
    pub exe_path: Option<PathBuf>,
    /// Install folder when known (Steam `common/<installdir>` or the
    /// uninstall record's install location). Play-session matching
    /// (ticket 04) uses this to recognize a running game process even
    /// when the exe name is a generic launcher stub.
    pub install_dir: Option<PathBuf>,
    pub source: GameSource,
}

impl GameEntry {
    /// Stable identity of a game: Steam app id when available, otherwise
    /// the normalized executable path, otherwise the lowercase name.
    /// Session/requirement stores key on this string (tickets 04/05).
    pub fn key(&self) -> String {
        if let Some(appid) = self.appid {
            return format!("steam:{appid}");
        }
        if let Some(exe) = &self.exe_path {
            return format!("exe:{}", normalize_path_key(exe));
        }
        format!("name:{}", self.name.trim().to_lowercase())
    }

    pub fn is_launchable(&self) -> bool {
        self.appid.is_some() || self.exe_path.is_some()
    }

    /// Short human-readable detail line for the library list.
    pub fn detail(&self) -> String {
        let mut parts = vec![self.source.label().to_owned()];
        if let Some(appid) = self.appid {
            parts.push(format!("appid {appid}"));
        }
        if let Some(exe) = &self.exe_path {
            parts.push(exe.display().to_string());
        } else if let Some(dir) = &self.install_dir {
            parts.push(dir.display().to_string());
        }
        parts.join(" · ")
    }
}

/// Normalizes a path for identity comparisons: lowercase, forward slashes,
/// no trailing slash, no duplicate separators. Purely lexical — the path
/// does not need to exist (unlike `canonicalize`), which keeps it usable
/// for registry/start-menu strings and for unit tests on any platform.
///
/// `C:\Games\Foo\`, `c:/games/foo` and `C:\\Games//Foo\\` all normalize to
/// `c:/games/foo`.
pub fn normalize_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let lowered = raw.replace('\\', "/").to_lowercase();
    let segments: Vec<&str> = lowered
        .split('/')
        .filter(|segment| !segment.is_empty() && *segment != ".")
        .collect();
    segments.join("/")
}

/// Removes duplicates while preserving order. Two entries are duplicates
/// when they share a [`GameEntry::key`] **or** the same normalized exe
/// path (a Steam entry and its uninstall-registry twin describe one game).
pub fn dedup_games(games: Vec<GameEntry>) -> Vec<GameEntry> {
    let mut seen_keys: HashSet<String> = HashSet::new();
    let mut seen_exes: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(games.len());
    for game in games {
        let key = game.key();
        let exe_key = game
            .exe_path
            .as_ref()
            .map(|exe| normalize_path_key(exe));
        if seen_keys.contains(&key) {
            continue;
        }
        if let Some(exe_key) = &exe_key {
            if seen_exes.contains(exe_key) {
                continue;
            }
        }
        seen_keys.insert(key);
        if let Some(exe_key) = exe_key {
            seen_exes.insert(exe_key);
        }
        out.push(game);
    }
    out
}

/// Builds the `steam://rungameid/<appid>` launch URL (R2). App id 0 is
/// never valid (Steam uses it as "no app"), so it is rejected here; every
/// caller surfaces `None` as "cannot launch" instead of opening a bogus
/// URI.
pub fn steam_launch_url(appid: u32) -> Option<String> {
    if appid == 0 {
        return None;
    }
    Some(format!("steam://rungameid/{appid}"))
}

// ---------------------------------------------------------------------------
// Minimal VDF (Valve KeyValues) tokenizer/parser — shared by
// libraryfolders.vdf and appmanifest_*.acf.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum VdfToken {
    Str(String),
    Open,
    Close,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum VdfValue {
    Str(String),
    Object(Vec<(String, VdfValue)>),
}

fn tokenize_vdf(text: &str) -> Vec<VdfToken> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(&ch) = chars.peek() {
        match ch {
            c if c.is_whitespace() => {
                chars.next();
            }
            '/' if chars.clone().nth(1) == Some('/') => {
                // `//` comment to end of line.
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '{' => {
                chars.next();
                tokens.push(VdfToken::Open);
            }
            '}' => {
                chars.next();
                tokens.push(VdfToken::Close);
            }
            '"' => {
                chars.next();
                let mut value = String::new();
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some(next) => match next {
                                'n' => value.push('\n'),
                                't' => value.push('\t'),
                                other => value.push(other),
                            },
                            None => value.push('\\'),
                        },
                        other => value.push(other),
                    }
                }
                tokens.push(VdfToken::Str(value));
            }
            _ => {
                let mut value = String::new();
                while let Some(&c) = chars.peek() {
                    if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                        break;
                    }
                    value.push(c);
                    chars.next();
                }
                if !value.is_empty() {
                    tokens.push(VdfToken::Str(value));
                }
            }
        }
    }
    tokens
}

struct VdfParser {
    tokens: Vec<VdfToken>,
    pos: usize,
}

impl VdfParser {
    fn peek(&self) -> Option<&VdfToken> {
        self.tokens.get(self.pos)
    }

    fn next(&mut self) -> Option<VdfToken> {
        let token = self.tokens.get(self.pos).cloned();
        if token.is_some() {
            self.pos += 1;
        }
        token
    }

    /// Parses `key value` / `key { ... }` pairs until `}` or EOF.
    fn parse_object(&mut self) -> Vec<(String, VdfValue)> {
        let mut pairs = Vec::new();
        loop {
            match self.next() {
                Some(VdfToken::Str(key)) => match self.next() {
                    Some(VdfToken::Str(value)) => pairs.push((key, VdfValue::Str(value))),
                    Some(VdfToken::Open) => {
                        let inner = self.parse_object();
                        pairs.push((key, VdfValue::Object(inner)));
                    }
                    Some(VdfToken::Close) | None => {
                        pairs.push((key, VdfValue::Str(String::new())));
                        if self.peek().is_none() {
                            break;
                        }
                    }
                },
                Some(VdfToken::Close) | None => break,
                Some(VdfToken::Open) => {
                    // Anonymous nested block: parse and discard its opener
                    // bookkeeping by simply consuming the object.
                    let _ = self.parse_object();
                }
            }
        }
        pairs
    }
}

/// Parses a VDF document into its root object. Handles the usual
/// `"root" { ... }` shape as well as a bare object.
fn parse_vdf(text: &str) -> Vec<(String, VdfValue)> {
    let mut parser = VdfParser {
        tokens: tokenize_vdf(text),
        pos: 0,
    };
    // `"root" { ... }`: unwrap one level when the document is exactly a
    // single key holding an object.
    let saved = parser.pos;
    if let Some(VdfToken::Str(_)) = parser.peek() {
        parser.pos += 1;
        if let Some(VdfToken::Open) = parser.peek() {
            parser.pos += 1;
            let inner = parser.parse_object();
            return inner;
        }
        parser.pos = saved;
    }
    parser.parse_object()
}

fn vdf_get<'a>(pairs: &'a [(String, VdfValue)], key: &str) -> Option<&'a VdfValue> {
    pairs
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(key))
        .map(|(_, v)| v)
}

fn vdf_get_str(pairs: &[(String, VdfValue)], key: &str) -> Option<String> {
    match vdf_get(pairs, key) {
        Some(VdfValue::Str(value)) if !value.trim().is_empty() => {
            Some(value.trim().to_owned())
        }
        _ => None,
    }
}

/// Extracts the library folder paths from a `libraryfolders.vdf` document
/// (R1). Modern format:
///
/// ```text
/// "libraryfolders"
/// {
///     "0" { "path" "C:\\Program Files (x86)\\Steam" ... }
///     "1" { "path" "D:\\SteamLibrary" ... }
/// }
/// ```
///
/// Also accepts the ancient flat format where the values under numeric
/// keys are the paths directly. Order is preserved; duplicates (by
/// normalized key) are dropped. Malformed input yields an empty list,
/// never a panic.
pub fn parse_library_folders(text: &str) -> Vec<PathBuf> {
    let root = parse_vdf(text);
    let libraries = match vdf_get(&root, "libraryfolders") {
        Some(VdfValue::Object(children)) => children.clone(),
        _ => root,
    };
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for (_, value) in &libraries {
        let candidate = match value {
            VdfValue::Object(children) => vdf_get_str(children, "path"),
            VdfValue::Str(direct) if direct.contains(":\\") || direct.contains(":/") => {
                Some(direct.clone())
            }
            _ => None,
        };
        if let Some(candidate) = candidate {
            let path = PathBuf::from(candidate.trim());
            if seen.insert(normalize_path_key(&path)) {
                paths.push(path);
            }
        }
    }
    paths
}

/// One parsed `appmanifest_<appid>.acf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamManifest {
    pub appid: u32,
    pub name: String,
    pub installdir: String,
}

/// Parses an `appmanifest_*.acf` document (R1). Returns `None` when the
/// app id is missing/unparseable; name/installdir fall back to empty
/// strings (the caller then derives the name from the folder).
pub fn parse_appmanifest(text: &str) -> Option<SteamManifest> {
    let root = parse_vdf(text);
    let pairs: &[(String, VdfValue)] = match vdf_get(&root, "AppState") {
        Some(VdfValue::Object(children)) => children,
        _ => &root,
    };
    let appid: u32 = vdf_get_str(pairs, "appid")?.trim().parse().ok()?;
    if appid == 0 {
        return None;
    }
    Some(SteamManifest {
        appid,
        name: vdf_get_str(pairs, "name").unwrap_or_default(),
        installdir: vdf_get_str(pairs, "installdir").unwrap_or_default(),
    })
}

// ---------------------------------------------------------------------------
// Start-menu `.lnk` targets (pure byte parser).
// ---------------------------------------------------------------------------

fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    bytes
        .get(offset..offset + 2)
        .map(|s| u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    bytes
        .get(offset..offset + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

/// Extracts the local target path from a Windows shortcut (`.lnk`) byte
/// stream: header (76 bytes) → target ID list → LinkInfo → the
/// LocalBasePath string. Handles both the ANSI and the Unicode-path
/// variants of LinkInfo. Returns `None` for anything that is not a
/// plausible local-path shortcut; never panics on truncated input.
pub fn parse_lnk_local_path(bytes: &[u8]) -> Option<PathBuf> {
    // Header: signature 0x0000004C, then CLSID, then LinkInfo is only
    // present when the HasLinkInfo flag (0x00000002) is set.
    if bytes.len() < 76 || read_u32_le(bytes, 0)? != 0x0000_004C {
        return None;
    }
    let header_flags = read_u32_le(bytes, 20)?;
    if header_flags & 0x0000_0002 == 0 {
        return None;
    }
    let mut offset = 76usize;
    let id_list_size = read_u16_le(bytes, offset)? as usize;
    offset += 2 + id_list_size;
    // LINKINFO: cbLinkInfo, cbHeaderSize, dwLinkInfoFlags,
    // dwVolumeIDOffset, dwLocalBasePathOffset, ...
    let link_info_flags = read_u32_le(bytes, offset + 8)?;
    if link_info_flags & 0x0000_0001 == 0 {
        return None;
    }
    let local_base_offset = read_u32_le(bytes, offset + 16)? as usize;
    let start = offset.checked_add(local_base_offset)?;
    if start >= bytes.len() {
        return None;
    }
    // EnableUnicodePaths header flag (0x80): the string is UTF-16LE.
    if header_flags & 0x0000_0080 != 0 {
        let mut units = Vec::new();
        let mut pos = start;
        loop {
            let unit = read_u16_le(bytes, pos)?;
            if unit == 0 {
                break;
            }
            units.push(unit);
            pos += 2;
        }
        let text = String::from_utf16_lossy(&units);
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        return Some(PathBuf::from(text));
    }
    let end = bytes[start..]
        .iter()
        .position(|&b| b == 0)
        .map(|p| start + p)
        .unwrap_or(bytes.len());
    let text = String::from_utf8_lossy(&bytes[start..end]);
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    Some(PathBuf::from(text))
}

// ---------------------------------------------------------------------------
// Uninstall-registry records (pure conversions).
// ---------------------------------------------------------------------------

/// Raw values read from one Uninstall subkey. Kept as strings so the
/// conversion to [`GameEntry`] is testable without a registry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UninstallRecord {
    pub display_name: String,
    pub display_icon: String,
    pub uninstall_string: String,
    pub install_location: String,
}

/// Extracts the executable path from an UninstallString / DisplayIcon
/// value: handles quoting (`"C:\path\game.exe" -flag`), a trailing
/// `,0` icon index, and bare unquoted paths.
pub fn exe_from_uninstall_string(value: &str) -> Option<PathBuf> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        let exe = rest[..end].trim();
        if exe.is_empty() {
            return None;
        }
        return Some(PathBuf::from(exe));
    }
    // Unquoted: the exe runs to the end of the first `.exe` occurrence.
    let lower = trimmed.to_lowercase();
    let pos = lower.find(".exe")?;
    let exe = trimmed[..pos + 4].trim().trim_end_matches(',');
    if exe.is_empty() {
        return None;
    }
    Some(PathBuf::from(exe))
}

/// Expands `%VAR%` segments using the supplied lookup (real environment
/// on Windows, fixture map in tests). Unknown variables are left as-is.
pub fn expand_env_vars(
    value: &str,
    lookup: impl Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(open) = rest.find('%') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('%') {
            Some(close) if close > 0 => {
                let name = &after[..close];
                match lookup(name) {
                    Some(expanded) => out.push_str(&expanded),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push_str(&rest[open..]);
                return out;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Converts one uninstall record into a game entry, or `None` when the
/// record is a runtime/component (Visual C++ redistributables, DirectX,
/// .NET, …) or carries no executable at all — only launchable games
/// belong in the library.
pub fn game_from_uninstall_record(record: &UninstallRecord) -> Option<GameEntry> {
    let name = record.display_name.trim();
    if name.is_empty() || is_runtime_component_name(name) {
        return None;
    }
    let exe = exe_from_uninstall_string(&record.uninstall_string)
        .or_else(|| exe_from_uninstall_string(&record.display_icon))?;
    let install_dir = if record.install_location.trim().is_empty() {
        exe.parent().map(Path::to_path_buf)
    } else {
        Some(PathBuf::from(record.install_location.trim()))
    };
    Some(GameEntry {
        name: name.to_owned(),
        appid: None,
        exe_path: Some(exe),
        install_dir,
        source: GameSource::UninstallRegistry,
    })
}

fn is_runtime_component_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    const MARKERS: &[&str] = &[
        "visual c++",
        "redistributable",
        "directx",
        ".net runtime",
        ".net desktop runtime",
        ".net core",
        "microsoft gameinput",
    ];
    // A genuine game title that merely mentions one of these words in
    // prose is vanishingly unlikely, and the entry stays reachable via
    // its folder/Steam source anyway.
    MARKERS.iter().any(|marker| lower.contains(marker))
}

// ---------------------------------------------------------------------------
// Filesystem scan (steam library + user folders; platform additions below).
// ---------------------------------------------------------------------------

/// Inputs to [`scan_games`]. `steam_dirs` are Steam *install* folders
/// (each may point at a library via its own `libraryfolders.vdf`);
/// `user_folders` are folders the user selected in settings.
#[derive(Debug, Clone, Default)]
pub struct ScanOptions {
    pub steam_dirs: Vec<PathBuf>,
    pub user_folders: Vec<PathBuf>,
}

/// Picks the most plausible main executable directly inside a game
/// install folder: the largest `.exe` that is not an obvious crash
/// handler / redistributable / uninstaller stub. `None` when the folder
/// holds no candidate (or cannot be read) — Steam launching does not
/// depend on this; it only feeds de-duplication and session matching.
pub fn find_main_executable(install_dir: &Path) -> Option<PathBuf> {
    let read_dir = std::fs::read_dir(install_dir).ok()?;
    let mut candidates: Vec<(PathBuf, u64)> = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let is_exe = path
            .extension()
            .map(|ext| ext.eq_ignore_ascii_case("exe"))
            .unwrap_or(false);
        if !is_exe {
            continue;
        }
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if file_name.contains("crash")
            || file_name.contains("redist")
            || file_name.contains("uninstall")
            || file_name.contains("setup")
            || file_name.starts_with("dxsetup")
        {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        candidates.push((path, size));
    }
    candidates.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.file_name().cmp(&b.0.file_name()))
    });
    candidates.into_iter().next().map(|(path, _)| path)
}

/// Scans one Steam library folder (`<library>/steamapps/*.acf`) into
/// game entries. Unreadable libraries yield no entries.
pub fn scan_steam_library(library_dir: &Path) -> Vec<GameEntry> {
    let apps_dir = library_dir.join("steamapps");
    let read_dir = match std::fs::read_dir(&apps_dir) {
        Ok(read_dir) => read_dir,
        Err(_) => return Vec::new(),
    };
    let mut games = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let is_acf = path
            .extension()
            .map(|ext| ext.eq_ignore_ascii_case("acf"))
            .unwrap_or(false);
        if !is_acf {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Some(manifest) = parse_appmanifest(&text) else {
            continue;
        };
        let install_dir = if manifest.installdir.is_empty() {
            None
        } else {
            Some(
                apps_dir
                    .join("common")
                    .join(&manifest.installdir),
            )
        };
        let exe_path = install_dir.as_deref().and_then(find_main_executable);
        let name = if manifest.name.trim().is_empty() {
            manifest.installdir.clone()
        } else {
            manifest.name.clone()
        };
        if name.trim().is_empty() {
            continue;
        }
        games.push(GameEntry {
            name,
            appid: Some(manifest.appid),
            exe_path,
            install_dir,
            source: GameSource::Steam,
        });
    }
    games.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    games
}

/// All libraries reachable from one Steam install dir: the libraries
/// listed in its `libraryfolders.vdf`, plus the install dir itself as a
/// fallback (older layouts / missing file).
fn steam_libraries_for(steam_dir: &Path) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    let vdf_path = steam_dir.join("libraryfolders.vdf");
    if let Ok(text) = std::fs::read_to_string(&vdf_path) {
        libraries.extend(parse_library_folders(&text));
    }
    if libraries.iter().all(|lib| lib != steam_dir) {
        libraries.push(steam_dir.to_path_buf());
    }
    libraries
}

/// Recursively collects executables under a user-selected folder,
/// two levels deep (the folder itself plus one nesting level, which is
/// how game folders are usually laid out). Directory symlinks/junctions
/// are not followed, and obviously non-game containers are skipped to
/// keep the scan bounded.
pub fn scan_user_folder(folder: &Path) -> Vec<GameEntry> {
    let mut games = Vec::new();
    collect_user_executables(folder, 2, &mut games);
    games
}

fn collect_user_executables(dir: &Path, depth_left: u8, out: &mut Vec<GameEntry>) {
    let read_dir = match std::fs::read_dir(dir) {
        Ok(read_dir) => read_dir,
        Err(_) => return,
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        let file_type = entry.file_type().ok();
        let is_dir = file_type.map(|t| t.is_dir()).unwrap_or(false);
        if is_dir {
            if depth_left > 0 {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if !name.starts_with('.') && name != "node_modules" {
                    collect_user_executables(&path, depth_left - 1, out);
                }
            }
            continue;
        }
        let is_exe = path
            .extension()
            .map(|ext| ext.eq_ignore_ascii_case("exe"))
            .unwrap_or(false);
        if !is_exe {
            continue;
        }
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if file_name.contains("uninstall") || file_name.contains("crash") {
            continue;
        }
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Game".to_owned());
        out.push(GameEntry {
            name,
            appid: None,
            exe_path: Some(path),
            install_dir: dir.to_path_buf(),
            source: GameSource::UserFolder,
        });
    }
}

/// Runs the full scan for the given options and de-duplicates the
/// result (R1 + R4). Platform sources (registry, Start menu) contribute
/// on Windows; on other platforms they are empty and only Steam/user
/// folders are scanned.
pub fn scan_games(options: &ScanOptions) -> Vec<GameEntry> {
    let mut games = Vec::new();

    let mut seen_libraries: HashSet<String> = HashSet::new();
    for steam_dir in &options.steam_dirs {
        for library in steam_libraries_for(steam_dir) {
            if seen_libraries.insert(normalize_path_key(&library)) {
                games.extend(scan_steam_library(&library));
            }
        }
    }

    games.extend(scan_platform_games());

    for folder in &options.user_folders {
        games.extend(scan_user_folder(folder));
    }

    let mut deduped = dedup_games(games);
    deduped.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.key().cmp(&b.key()))
    });
    deduped
}

/// Default Steam install locations worth probing when the platform
/// registry probe has nothing to say. Kept tiny and honest: these are
/// existence-checked by the caller scan, so a missing folder costs one
/// failed `read_dir`.
pub fn default_steam_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "windows")]
    {
        dirs.extend(crate::games::platform::steam_install_dirs());
        for candidate in [
            r"C:\Program Files (x86)\Steam",
            r"C:\Program Files\Steam",
        ] {
            let path = PathBuf::from(candidate);
            if !dirs.contains(&path) {
                dirs.push(path);
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join(".local/share/Steam"));
            dirs.push(home.join(".steam/steam"));
        }
    }
    dirs
}

/// Platform scan sources (Windows: Uninstall registry + Start menu).
/// On non-Windows platforms this is empty by design.
pub fn scan_platform_games() -> Vec<GameEntry> {
    #[cfg(target_os = "windows")]
    {
        crate::games::platform::scan_platform_games()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Launches one game (R2/R3).
///
/// * Steam games go through `steam://rungameid/<appid>` via the OS URL
///   handler — never by guessing the exe inside the install folder.
/// * Standalone games execute their `.exe` directly with the exe's own
///   folder as the working directory.
///
/// Returns a human-readable error instead of panicking; the UI surfaces
/// it next to the library list.
pub fn launch_game(game: &GameEntry) -> Result<(), String> {
    if let Some(appid) = game.appid {
        let url = steam_launch_url(appid)
            .ok_or_else(|| format!("invalid Steam app id {appid} for {:?}", game.name))?;
        return launch_url(&url);
    }
    let Some(exe) = &game.exe_path else {
        return Err(format!(
            "no executable is known for {:?}; it cannot be launched from here",
            game.name
        ));
    };
    launch_executable(exe)
}

#[cfg(target_os = "windows")]
fn launch_url(url: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;

    let wide = |text: &str| -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    };
    // SAFETY: all strings are NUL-terminated wide strings that outlive
    // the call; hwnd is null (no owner window needed for an open verb).
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            wide("open").as_ptr(),
            wide(url).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            5, // SW_SHOWNORMAL
        )
    };
    // ShellExecuteW returns an HINSTANCE; values <= 32 are errors
    // (SE_ERR_* codes). The handle is isize-sized in windows-sys 0.101.
    let code = result as isize;
    if code <= 32 {
        return Err(format!(
            "ShellExecute failed to open {url} (error {code}); is Steam installed and signed in?"
        ));
    }
    let _ = CString::new(""); // silence unused-import style lints on some targets
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn launch_url(url: &str) -> Result<(), String> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not run {opener} for {url}: {error}"))
}

fn launch_executable(exe: &Path) -> Result<(), String> {
    if !exe.is_file() {
        return Err(format!("executable not found: {}", exe.display()));
    }
    let working_dir = exe.parent().map(Path::to_path_buf);
    let mut command = std::process::Command::new(exe);
    if let Some(dir) = working_dir {
        command.current_dir(dir);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("could not launch {}: {error}", exe.display()))
}

/// In-memory scan cache (R6): the library is scanned once and reused
/// until [`Self::rescan`] is called explicitly.
#[derive(Debug, Default)]
pub struct GameLibrary {
    games: Vec<GameEntry>,
    scanned: bool,
}

impl GameLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_scanned(&self) -> bool {
        self.scanned
    }

    pub fn games(&self) -> &[GameEntry] {
        &self.games
    }

    /// Returns the cached list, scanning first when necessary.
    pub fn get_or_scan(&mut self, options: &ScanOptions) -> &[GameEntry] {
        if !self.scanned {
            self.rescan(options);
        }
        &self.games
    }

    /// Forces a fresh scan and replaces the cache.
    pub fn rescan(&mut self, options: &ScanOptions) -> &[GameEntry] {
        self.games = scan_games(options);
        self.scanned = true;
        &self.games
    }

    pub fn get(&self, index: usize) -> Option<&GameEntry> {
        self.games.get(index)
    }
}

// ---------------------------------------------------------------------------
// Windows platform sources: Steam install dirs from the registry,
// Uninstall keys, and Start-menu shortcut targets.
// ---------------------------------------------------------------------------

#[cfg(target_os = "windows")]
pub mod platform {
    use super::{
        GameEntry, GameSource, UninstallRecord, expand_env_vars, game_from_uninstall_record,
        parse_lnk_local_path,
    };
    use std::path::{Path, PathBuf};

    const KEY_READ_FLAGS: u32 = 0x0002_0019; // KEY_READ (standard rights | KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS)
    const ERROR_NO_MORE_ITEMS: u32 = 259;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Reads a string value from an already-open key. `None` when the
    /// value is missing, not a string type, or unreadable.
    fn read_string_value(hkey: isize, name: &str) -> Option<String> {
        use windows_sys::Win32::System::Registry::RegQueryValueExW;

        let value_name = wide(name);
        let mut value_type: u32 = 0;
        let mut size_bytes: u32 = 0;
        // SAFETY: value_name is NUL-terminated; size probe with null data.
        let status = unsafe {
            RegQueryValueExW(
                hkey as *mut core::ffi::c_void,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut value_type,
                std::ptr::null_mut(),
                &mut size_bytes,
            )
        };
        if status != 0 || size_bytes == 0 || (value_type != REG_SZ && value_type != REG_EXPAND_SZ)
        {
            return None;
        }
        let mut buffer = vec![0u8; size_bytes as usize];
        let mut written = size_bytes;
        // SAFETY: buffer is writable and `written` matches its length.
        let status = unsafe {
            RegQueryValueExW(
                hkey as *mut core::ffi::c_void,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut value_type,
                buffer.as_mut_ptr(),
                &mut written,
            )
        };
        if status != 0 {
            return None;
        }
        buffer.truncate(written as usize);
        let units: Vec<u16> = buffer
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        let text = String::from_utf16_lossy(&units);
        Some(text.trim_matches('\0').trim().to_owned())
    }

    /// Opens `subkey` under `hkey` with KEY_READ plus an explicit view
    /// (`view`: 0x0100 = 64-bit view, 0x0200 = 32-bit view, 0 = default).
    /// Returns the raw HKEY as isize (the windows-sys HKEY alias is a
    /// pointer type; isize keeps this helper free of alias imports).
    fn open_key(hkey: isize, subkey: &str, view: u32) -> Option<isize> {
        use windows_sys::Win32::System::Registry::RegOpenKeyExW;

        let subkey_wide = wide(subkey);
        let mut opened: isize = 0;
        // SAFETY: subkey_wide outlives the call; `opened` receives the key.
        let status = unsafe {
            RegOpenKeyExW(
                hkey as *mut core::ffi::c_void,
                subkey_wide.as_ptr(),
                0,
                KEY_READ_FLAGS | view,
                &mut opened as *mut isize as *mut core::ffi::c_void,
            )
        };
        if status != 0 {
            return None;
        }
        Some(opened)
    }

    fn close_key(hkey: isize) {
        use windows_sys::Win32::System::Registry::RegCloseKey;

        // SAFETY: `hkey` came from a successful RegOpenKeyExW above.
        unsafe {
            RegCloseKey(hkey as *mut core::ffi::c_void);
        }
    }

    const HKEY_LOCAL_MACHINE: isize = 0x8000_0002usize as isize;
    const HKEY_CURRENT_USER: isize = 0x8000_0001usize as isize;

    fn registry_string(hkey: isize, subkey: &str, view: u32, value: &str) -> Option<String> {
        let key = open_key(hkey, subkey, view)?;
        let result = read_string_value(key, value);
        close_key(key);
        result
    }

    /// Steam install folder from `HKLM\SOFTWARE\Valve\Steam` (`InstallPath`)
    /// or `HKCU\SOFTWARE\Valve\Steam` (`SteamPath`), both views.
    pub fn steam_install_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let mut push = |candidate: Option<String>| {
            if let Some(candidate) = candidate {
                let path = PathBuf::from(candidate);
                if !path.as_os_str().is_empty() && !dirs.contains(&path) {
                    dirs.push(path);
                }
            }
        };
        for view in [0x0100u32, 0x0200u32] {
            push(registry_string(
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Valve\Steam",
                view,
                "InstallPath",
            ));
            push(registry_string(
                HKEY_CURRENT_USER,
                r"SOFTWARE\Valve\Steam",
                view,
                "SteamPath",
            ));
        }
        dirs
    }

    fn read_uninstall_records_at(hkey: isize, root: &str, view: u32, out: &mut Vec<GameEntry>) {
        use windows_sys::Win32::System::Registry::RegEnumKeyExW;

        let Some(root_key) = open_key(hkey, root, view) else {
            return;
        };
        let mut index: u32 = 0;
        loop {
            let mut name_buffer = vec![0u16; 1024];
            let mut name_len = name_buffer.len() as u32;
            // SAFETY: buffer/length describe writable storage sized above.
            let status = unsafe {
                RegEnumKeyExW(
                    root_key as *mut core::ffi::c_void,
                    index,
                    name_buffer.as_mut_ptr(),
                    &mut name_len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status != 0 {
                break;
            }
            index += 1;
            let subkey_name =
                String::from_utf16_lossy(&name_buffer[..name_len as usize]);
            let Some(sub_key) = open_key(root_key, &subkey_name, view) else {
                continue;
            };
            let expand = |text: &str| {
                expand_env_vars(text, |name| std::env::var(name).ok())
            };
            let record = UninstallRecord {
                display_name: read_string_value(sub_key, "DisplayName")
                    .unwrap_or_default(),
                display_icon: expand(
                    &read_string_value(sub_key, "DisplayIcon").unwrap_or_default(),
                ),
                uninstall_string: expand(
                    &read_string_value(sub_key, "UninstallString").unwrap_or_default(),
                ),
                install_location: expand(
                    &read_string_value(sub_key, "InstallLocation").unwrap_or_default(),
                ),
            };
            close_key(sub_key);
            if let Some(game) = game_from_uninstall_record(&record) {
                out.push(game);
            }
        }
        close_key(root_key);
    }

    fn scan_uninstall_registry() -> Vec<GameEntry> {
        let mut games = Vec::new();
        let uninstall = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
        let uninstall_wow = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
        read_uninstall_records_at(HKEY_LOCAL_MACHINE, uninstall, 0x0100, &mut games);
        read_uninstall_records_at(HKEY_LOCAL_MACHINE, uninstall_wow, 0, &mut games);
        read_uninstall_records_at(HKEY_CURRENT_USER, uninstall, 0, &mut games);
        games
    }

    /// Environment variable with the casing Windows uses.
    fn env_dir(name: &str) -> Option<PathBuf> {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }

    fn collect_start_menu_links(dir: &Path, depth_left: u8, out: &mut Vec<PathBuf>) {
        let read_dir = match std::fs::read_dir(dir) {
            Ok(read_dir) => read_dir,
            Err(_) => return,
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir {
                if depth_left > 0 {
                    collect_start_menu_links(&path, depth_left - 1, out);
                }
            } else if path
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("lnk"))
                .unwrap_or(false)
            {
                out.push(path);
            }
        }
    }

    fn scan_start_menu() -> Vec<GameEntry> {
        let mut roots = Vec::new();
        if let Some(program_data) = env_dir("ProgramData") {
            roots.push(
                program_data
                    .join(r"Microsoft\Windows\Start Menu\Programs"),
            );
        }
        if let Some(app_data) = env_dir("APPDATA") {
            roots.push(
                app_data.join(r"Microsoft\Windows\Start Menu\Programs"),
            );
        }
        let mut links = Vec::new();
        for root in &roots {
            collect_start_menu_links(root, 4, &mut links);
        }
        let mut games = Vec::new();
        for link in links {
            let Ok(bytes) = std::fs::read(&link) else {
                continue;
            };
            let Some(target) = parse_lnk_local_path(&bytes) else {
                continue;
            };
            let is_exe = target
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("exe"))
                .unwrap_or(false);
            if !is_exe {
                continue;
            }
            let name = link
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Game".to_owned());
            games.push(GameEntry {
                name,
                appid: None,
                exe_path: Some(target.clone()),
                install_dir: target.parent().map(Path::to_path_buf),
                source: GameSource::StartMenu,
            });
        }
        games
    }

    pub fn scan_platform_games() -> Vec<GameEntry> {
        let mut games = scan_uninstall_registry();
        games.extend(scan_start_menu());
        games
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Page;

    #[test]
    fn gaming_page_is_no_longer_a_placeholder() {
        // Ticket 03 R5: the Gaming page shows the real library now.
        assert!(!Page::Gaming.is_placeholder());
        assert!(Page::Overlay.is_placeholder());
    }

    #[test]
    fn parses_libraryfolders_fixture() {
        let text = r#"
"libraryfolders"
{
    "0"
    {
        "path"    "C:\\Program Files (x86)\\Steam"
        "label"   ""
    }
    "1"
    {
        "path"    "D:\\SteamLibrary"
    }
    "2"
    {
        "path"    "D:\\SteamLibrary"
    }
}
"#;
        let libraries = parse_library_folders(text);
        assert_eq!(
            libraries,
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary"),
            ]
        );
    }

    #[test]
    fn malformed_libraryfolders_yields_no_paths() {
        assert!(parse_library_folders("").is_empty());
        assert!(parse_library_folders("not vdf at all {{{").is_empty());
    }

    #[test]
    fn parses_appmanifest_fixture() {
        let text = r#"
"AppState"
{
    "appid"     "570"
    "universe"  "1"
    "name"      "Dota 2"
    "StateFlags"    "4"
    "installdir"    "dota 2 beta"
}
"#;
        let manifest = parse_appmanifest(text).expect("fixture parses");
        assert_eq!(manifest.appid, 570);
        assert_eq!(manifest.name, "Dota 2");
        assert_eq!(manifest.installdir, "dota 2 beta");
    }

    #[test]
    fn appmanifest_with_bad_appid_is_rejected() {
        assert!(parse_appmanifest(r#""AppState" { "appid" "0" "name" "X" }"#).is_none());
        assert!(parse_appmanifest(r#""AppState" { "name" "X" }"#).is_none());
        assert!(parse_appmanifest("garbage").is_none());
    }

    #[test]
    fn path_normalization_makes_spellings_equal() {
        let expected = normalize_path_key(Path::new(r"C:\Games\Foo"));
        assert_eq!(expected, normalize_path_key(Path::new("c:/games/foo/")));
        assert_eq!(expected, normalize_path_key(Path::new(r"C:\\Games//Foo\\")));
        assert_ne!(expected, normalize_path_key(Path::new(r"C:\Games\Bar")));
    }

    fn entry(name: &str, appid: Option<u32>, exe: Option<&str>) -> GameEntry {
        GameEntry {
            name: name.to_owned(),
            appid,
            exe_path: exe.map(PathBuf::from),
            install_dir: None,
            source: if appid.is_some() {
                GameSource::Steam
            } else {
                GameSource::UninstallRegistry
            },
        }
    }

    #[test]
    fn dedup_removes_appid_and_exe_duplicates() {
        let games = vec![
            entry("Game A", Some(570), Some(r"D:\Steam\gamea.exe")),
            // Same appid, different exe guess -> duplicate by key.
            entry("Game A", Some(570), None),
            // Same normalized exe as the Steam entry -> duplicate by exe.
            entry("Game A (installed)", None, Some("d:/steam/GAMEA.EXE")),
            entry("Game B", None, Some(r"C:\Games\gameb.exe")),
            entry("Game B", None, Some(r"C:\Games\gameb.exe")),
            entry("Game C", None, None),
        ];
        let deduped = dedup_games(games);
        let names: Vec<&str> = deduped.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, vec!["Game A", "Game B", "Game C"]);
        // Steam entry wins for the duplicated game (it launched first).
        assert_eq!(deduped[0].appid, Some(570));
    }

    #[test]
    fn game_keys_are_stable_and_distinct() {
        assert_eq!(entry("A", Some(570), None).key(), "steam:570");
        assert_eq!(
            entry("A", None, Some(r"C:\Games\A.exe")).key(),
            r"exe:c:/games/a.exe"
        );
        assert_eq!(entry("Some Game", None, None).key(), "name:some game");
    }

    #[test]
    fn steam_url_is_built_only_for_valid_appids() {
        assert_eq!(
            steam_launch_url(570).as_deref(),
            Some("steam://rungameid/570")
        );
        assert_eq!(steam_launch_url(0), None);
    }

    #[test]
    fn steam_launch_with_zero_appid_fails_cleanly() {
        let game = entry("Broken", Some(0), None);
        let error = launch_game(&game).expect_err("0 appid must not launch");
        assert!(error.contains("invalid Steam app id"), "{error}");
    }

    #[test]
    fn exe_extraction_handles_quotes_flags_and_icon_index() {
        assert_eq!(
            exe_from_uninstall_string(r#""C:\Games\Foo\foo.exe" /uninstall"#),
            Some(PathBuf::from(r"C:\Games\Foo\foo.exe"))
        );
        assert_eq!(
            exe_from_uninstall_string(r"C:\Games\Foo\foo.exe,0"),
            Some(PathBuf::from(r"C:\Games\Foo\foo.exe"))
        );
        assert_eq!(
            exe_from_uninstall_string(r"C:\Games\Foo\foo.exe -silent"),
            Some(PathBuf::from(r"C:\Games\Foo\foo.exe"))
        );
        assert_eq!(exe_from_uninstall_string(""), None);
        assert_eq!(exe_from_uninstall_string("msiexec /x {GUID}"), None);
    }

    #[test]
    fn uninstall_record_becomes_a_game_and_runtimes_are_skipped() {
        let record = UninstallRecord {
            display_name: "Cool Adventure".to_owned(),
            display_icon: String::new(),
            uninstall_string: r#""C:\Games\Cool\cool.exe" --uninstall"#.to_owned(),
            install_location: r"C:\Games\Cool".to_owned(),
        };
        let game = game_from_uninstall_record(&record).expect("real game");
        assert_eq!(game.name, "Cool Adventure");
        assert_eq!(game.exe_path, Some(PathBuf::from(r"C:\Games\Cool\cool.exe")));
        assert_eq!(game.source, GameSource::UninstallRegistry);

        let runtime = UninstallRecord {
            display_name: "Microsoft Visual C++ 2015-2022 Redistributable (x64)"
                .to_owned(),
            display_icon: String::new(),
            uninstall_string: r"C:\Windows\SysWOW64\vc_redist.exe".to_owned(),
            install_location: String::new(),
        };
        assert!(game_from_uninstall_record(&runtime).is_none());

        let no_exe = UninstallRecord {
            display_name: "Mystery App".to_owned(),
            ..Default::default()
        };
        assert!(game_from_uninstall_record(&no_exe).is_none());
    }

    #[test]
    fn env_expansion_uses_lookup_and_keeps_unknown_vars() {
        let expanded = expand_env_vars(r"%ProgramFiles%\Foo\%MISSING%\bar", |name| {
            (name == "ProgramFiles").then(|| r"C:\Program Files".to_owned())
        });
        assert_eq!(expanded, r"C:\Program Files\Foo\%MISSING%\bar");
    }

    /// Builds a synthetic `.lnk`: 76-byte header, empty ID list, then a
    /// LinkInfo block whose LocalBasePath is `target`.
    fn synthetic_lnk(target: &str, unicode: bool) -> Vec<u8> {
        let mut bytes = vec![0u8; 76];
        bytes[0..4].copy_from_slice(&0x0000_004Cu32.to_le_bytes());
        let mut flags = 0x0000_0002u32; // HasLinkInfo
        if unicode {
            flags |= 0x0000_0080;
        }
        bytes[20..24].copy_from_slice(&flags.to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes()); // empty ID list
        let link_info_start = bytes.len();
        // LINKINFO header is 28 bytes; LocalBasePathOffset field at +16.
        let mut link_info = vec![0u8; 28];
        let string_bytes: Vec<u8> = if unicode {
            target
                .encode_utf16()
                .flat_map(|unit| unit.to_le_bytes())
                .chain([0, 0])
                .collect()
        } else {
            target.bytes().chain([0]).collect()
        };
        let total_len = 28 + string_bytes.len();
        link_info[0..4].copy_from_slice(&(total_len as u32).to_le_bytes());
        link_info[4..8].copy_from_slice(&28u32.to_le_bytes());
        link_info[8..12].copy_from_slice(&1u32.to_le_bytes()); // VolumeIDAndLocalBasePath
        link_info[16..20].copy_from_slice(&28u32.to_le_bytes());
        assert_eq!(bytes.len(), link_info_start);
        bytes.extend_from_slice(&link_info);
        bytes.extend_from_slice(&string_bytes);
        bytes
    }

    #[test]
    fn parses_ansi_and_unicode_lnk_targets() {
        let ansi = synthetic_lnk(r"C:\Games\Foo\foo.exe", false);
        assert_eq!(
            parse_lnk_local_path(&ansi),
            Some(PathBuf::from(r"C:\Games\Foo\foo.exe"))
        );
        let unicode = synthetic_lnk(r"D:\Steam\steam.exe", true);
        assert_eq!(
            parse_lnk_local_path(&unicode),
            Some(PathBuf::from(r"D:\Steam\steam.exe"))
        );
    }

    #[test]
    fn truncated_or_foreign_lnk_bytes_are_rejected_without_panicking() {
        assert_eq!(parse_lnk_local_path(&[]), None);
        assert_eq!(parse_lnk_local_path(&[0x4C, 0, 0]), None);
        assert_eq!(parse_lnk_local_path(&vec![0u8; 128]), None);
        let mut junk = synthetic_lnk(r"C:\Games\Foo\foo.exe", false);
        junk.truncate(90); // cut inside LinkInfo
        assert_eq!(parse_lnk_local_path(&junk), None);
    }

    #[test]
    fn library_cache_scans_once_until_rescan() {
        // An options set with no real folders scans to an empty (but
        // cached) library on every platform.
        let options = ScanOptions::default();
        let mut library = GameLibrary::new();
        assert!(!library.is_scanned());
        let first_len = library.get_or_scan(&options).len();
        assert!(library.is_scanned());
        assert_eq!(library.get_or_scan(&options).len(), first_len);
        library.rescan(&options);
        assert_eq!(library.games().len(), first_len);
    }

    #[test]
    fn steam_library_scan_reads_fixture_tree() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let root = std::env::temp_dir()
            .join(format!("titan-games-test-{}-{nonce}", std::process::id()));
        let steamapps = root.join("steamapps");
        let common = steamapps.join("common").join("coolgame");
        std::fs::create_dir_all(&common).expect("create fixture dirs");
        // Main exe = largest non-crash candidate; crash handler must lose.
        std::fs::write(common.join("coolgame.exe"), b"x".repeat(2048))
            .expect("write exe");
        std::fs::write(common.join("UnityCrashHandler64.exe"), b"x".repeat(4096))
            .expect("write crash handler");
        std::fs::write(
            steamapps.join("appmanifest_570.acf"),
            "\"AppState\"\n{\n \"appid\" \"570\"\n \"name\" \"Cool Game\"\n \
             \"installdir\" \"coolgame\"\n}\n",
        )
        .expect("write acf");

        let games = scan_steam_library(&root);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].name, "Cool Game");
        assert_eq!(games[0].appid, Some(570));
        assert_eq!(
            games[0].exe_path,
            Some(common.join("coolgame.exe"))
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
