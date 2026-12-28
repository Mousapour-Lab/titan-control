//! Windows implementations of the [`crate::platform`] facade: registry
//! reads (Steam install path, uninstall entries), Start-menu shortcut
//! walks and game launching via ShellExecute / `std::process`.

use crate::games::{
    GameEntry, GameKind, normalize_path_key, parse_appmanifest, parse_libraryfolders, parse_lnk,
    steam_launch_url, title_from_exe_path,
};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use tracing::debug;
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WinHttpCloseHandle, WinHttpConnect,
    WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable, WinHttpReadData,
    WinHttpSendRequest,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY, KEY_WOW64_64KEY,
    REG_EXPAND_SZ, REG_MULTI_SZ, REG_SZ, RegCloseKey, RegEnumKeyExW, RegOpenKeyExW,
    RegQueryValueExW,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW};

// ---------------------------------------------------------------------------
// Small Win32 helpers
// ---------------------------------------------------------------------------

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Owned registry key handle; closes the key on drop.
struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: self.0 is a live key returned by RegOpenKeyExW.
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }
}

fn reg_open(root: HKEY, subkey: &str, extra_flags: u32) -> Option<RegKey> {
    let subkey_wide = wide(subkey);
    let mut handle: HKEY = std::ptr::null_mut();
    // SAFETY: handle receives the opened key; subkey_wide outlives the call.
    let result = unsafe {
        RegOpenKeyExW(
            root,
            subkey_wide.as_ptr(),
            0,
            KEY_READ | extra_flags,
            &mut handle,
        )
    };
    if result == ERROR_SUCCESS && !handle.is_null() {
        Some(RegKey(handle))
    } else {
        None
    }
}

/// Reads a REG_SZ / REG_EXPAND_SZ / REG_MULTI_SZ value as text.
/// Multi-strings yield their first string.
fn reg_read_string(key: HKEY, value_name: &str) -> Option<String> {
    let name_wide = wide(value_name);
    let mut value_type: u32 = 0;
    let mut data_len: u32 = 0;
    // SAFETY: null data pointer with length query is the documented pattern.
    let result = unsafe {
        RegQueryValueExW(
            key,
            name_wide.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            std::ptr::null_mut(),
            &mut data_len,
        )
    };
    if result != ERROR_SUCCESS || data_len == 0 {
        return None;
    }
    if value_type != REG_SZ && value_type != REG_EXPAND_SZ && value_type != REG_MULTI_SZ {
        return None;
    }
    let mut buffer = vec![0u8; data_len as usize];
    // SAFETY: buffer has exactly data_len bytes of writable storage.
    let result = unsafe {
        RegQueryValueExW(
            key,
            name_wide.as_ptr(),
            std::ptr::null_mut(),
            &mut value_type,
            buffer.as_mut_ptr(),
            &mut data_len,
        )
    };
    if result != ERROR_SUCCESS {
        return None;
    }
    buffer.truncate(data_len as usize);
    let units: Vec<u16> = buffer
        .chunks_exact(2)
        .map(|chunk| u16::from_le_bytes([chunk[0], chunk[1]]))
        .collect();
    let text = String::from_utf16_lossy(&units);
    let text = text.trim_end_matches('\0');
    Some(
        text.split('\0')
            .next()
            .unwrap_or_default()
            .trim()
            .to_owned(),
    )
}

fn reg_subkey_names(key: HKEY) -> Vec<String> {
    let mut names = Vec::new();
    let mut buffer = vec![0u16; 256];
    for index in 0u32.. {
        let mut name_len = buffer.len() as u32;
        // SAFETY: buffer is valid PWSTR storage; on success name_len holds
        // the number of wide characters written (without the NUL).
        let result = unsafe {
            RegEnumKeyExW(
                key,
                index,
                buffer.as_mut_ptr(),
                &mut name_len,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if result != ERROR_SUCCESS {
            break;
        }
        let len = (name_len as usize).min(buffer.len());
        names.push(String::from_utf16_lossy(&buffer[..len]));
        buffer.iter_mut().for_each(|unit| *unit = 0);
    }
    names
}

fn reg_read(root: HKEY, subkey: &str, value_name: &str, extra_flags: u32) -> Option<String> {
    let key = reg_open(root, subkey, extra_flags)?;
    reg_read_string(key.0, value_name)
}

// ---------------------------------------------------------------------------
// Steam discovery
// ---------------------------------------------------------------------------

fn steam_install_dir_candidates() -> Vec<String> {
    let mut candidates = Vec::new();
    for (root, subkey, value) in [
        (
            HKEY_LOCAL_MACHINE,
            "SOFTWARE\\WOW6432Node\\Valve\\Steam",
            "InstallPath",
        ),
        (HKEY_LOCAL_MACHINE, "SOFTWARE\\Valve\\Steam", "InstallPath"),
        (HKEY_CURRENT_USER, "SOFTWARE\\Valve\\Steam", "SteamPath"),
        (HKEY_CURRENT_USER, "SOFTWARE\\Valve\\Steam", "InstallPath"),
    ] {
        if let Some(path) = reg_read(root, subkey, value, KEY_WOW64_64KEY) {
            if !path.trim().is_empty() {
                candidates.push(path);
            }
        }
    }
    // Common default locations as a last resort.
    if let Some(program_files_x86) = env::var_os("ProgramFiles(x86)") {
        candidates.push(
            PathBuf::from(program_files_x86)
                .join("Steam")
                .to_string_lossy()
                .into_owned(),
        );
    }
    candidates
}

fn top_level_exes(dir: &Path) -> Vec<PathBuf> {
    let mut exes = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return exes;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            exes.push(path);
        }
    }
    exes.sort();
    exes
}

/// Picks the most plausible primary executable inside a Steam install
/// directory: an exe whose stem matches the install folder name or the
/// game name (spaces removed) wins; otherwise no guess is made.
fn primary_exe(dir: &Path, installdir: &str, title: &str) -> Option<String> {
    let exes = top_level_exes(dir);
    if exes.is_empty() {
        return None;
    }
    let stem_of = |path: &Path| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    };
    let installdir_lower = installdir.trim().to_lowercase();
    let title_compact = title.replace(' ', "").to_lowercase();
    let pick = exes
        .iter()
        .find(|path| stem_of(path) == installdir_lower)
        .or_else(|| exes.iter().find(|path| stem_of(path) == title_compact));
    pick.map(|path| path.to_string_lossy().into_owned())
}

pub fn scan_steam_library_root(root: &str) -> Vec<GameEntry> {
    let steamapps = Path::new(root).join("steamapps");
    let Ok(entries) = std::fs::read_dir(&steamapps) else {
        return Vec::new();
    };

    let mut games = Vec::new();
    let mut manifests: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("acf"))
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("appmanifest_"))
        })
        .collect();
    manifests.sort();

    for manifest_path in manifests {
        let Ok(text) = std::fs::read_to_string(&manifest_path) else {
            continue;
        };
        let Some(manifest) = parse_appmanifest(&text) else {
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
                    .into_owned(),
            )
        };
        let mut process_names: Vec<String> = Vec::new();
        let mut executable_path: Option<String> = None;
        if let Some(dir) = &install_dir {
            let dir_path = Path::new(dir);
            for exe in top_level_exes(dir_path) {
                if let Some(name) = exe.file_name().map(|n| n.to_string_lossy().to_lowercase()) {
                    process_names.push(name);
                }
            }
            process_names.sort();
            process_names.dedup();
            executable_path = primary_exe(dir_path, &manifest.installdir, &manifest.name);
        }
        let title = if manifest.name.trim().is_empty() {
            format!("Steam app {}", manifest.appid)
        } else {
            manifest.name.clone()
        };
        games.push(GameEntry::steam(
            title,
            manifest.appid,
            install_dir,
            process_names,
            executable_path,
        ));
    }
    games
}

pub fn scan_steam_games() -> Vec<GameEntry> {
    let mut library_roots: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    let mut push_root = |root: String| {
        let key = normalize_path_key(&root);
        if !seen.contains(&key) {
            seen.push(key);
            library_roots.push(root);
        }
    };

    for install_dir in steam_install_dir_candidates() {
        push_root(install_dir.clone());
        // Library folders listed by the main install (additional drives).
        let vdf_path = Path::new(&install_dir)
            .join("steamapps")
            .join("libraryfolders.vdf");
        if let Ok(text) = std::fs::read_to_string(&vdf_path) {
            for folder in parse_libraryfolders(&text) {
                push_root(folder.path);
            }
        }
    }

    let mut games = Vec::new();
    for root in library_roots {
        let found = scan_steam_library_root(&root);
        debug!(
            library = %root,
            games = found.len(),
            "steam library scanned"
        );
        games.extend(found);
    }
    games
}

// ---------------------------------------------------------------------------
// Uninstall registry discovery
// ---------------------------------------------------------------------------

struct UninstallCandidate {
    title: String,
    publisher: String,
    display_icon: String,
    install_location: String,
}

fn strip_icon_index(value: &str) -> String {
    let trimmed = value.trim().trim_matches('"');
    if let Some(comma) = trimmed.rfind(',') {
        let suffix = &trimmed[comma + 1..];
        if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
            return trimmed[..comma].to_owned();
        }
    }
    trimmed.to_owned()
}

fn resolve_uninstall_exe(candidate: &UninstallCandidate) -> Option<String> {
    let icon_path = strip_icon_index(&candidate.display_icon);
    if icon_path.to_lowercase().ends_with(".exe") && Path::new(&icon_path).is_file() {
        return Some(icon_path);
    }
    let location = candidate.install_location.trim().trim_matches('"');
    if !location.is_empty() {
        let dir = Path::new(location);
        if dir.is_dir() {
            let exes: Vec<PathBuf> = top_level_exes(dir)
                .into_iter()
                .filter(|path| {
                    path.file_name().is_some_and(|name| {
                        !crate::games::is_helper_executable(&name.to_string_lossy())
                    })
                })
                .collect();
            if let Some(preferred) = exes.iter().find(|path| {
                path.file_stem()
                    .is_some_and(|stem| stem.eq_ignore_ascii_case(candidate.title.trim()))
            }) {
                return Some(preferred.to_string_lossy().into_owned());
            }
            if let Some(first) = exes.first() {
                return Some(first.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn scan_uninstall_root(root: HKEY, subkey: &str, extra_flags: u32) -> Vec<GameEntry> {
    let Some(key) = reg_open(root, subkey, extra_flags) else {
        return Vec::new();
    };
    let current_exe_key = env::current_exe()
        .map(|path| normalize_path_key(&path.to_string_lossy()))
        .unwrap_or_default();

    let mut games = Vec::new();
    for entry_name in reg_subkey_names(key.0) {
        let Some(entry_key) = reg_open(key.0, &entry_name, 0) else {
            continue;
        };
        let title = reg_read_string(entry_key.0, "DisplayName").unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let candidate = UninstallCandidate {
            title: title.trim().to_owned(),
            publisher: reg_read_string(entry_key.0, "DisplayPublisher").unwrap_or_default(),
            display_icon: reg_read_string(entry_key.0, "DisplayIcon").unwrap_or_default(),
            install_location: reg_read_string(entry_key.0, "InstallLocation").unwrap_or_default(),
        };
        let Some(exe_path) = resolve_uninstall_exe(&candidate) else {
            continue;
        };
        // Never list TITAN Control itself as a discovered game.
        if !current_exe_key.is_empty() && normalize_path_key(&exe_path) == current_exe_key {
            continue;
        }
        if !crate::games::is_probable_game(
            &candidate.title,
            Some(&candidate.publisher),
            &exe_path,
            false,
        ) {
            continue;
        }
        games.push(GameEntry::from_exe(
            candidate.title,
            exe_path,
            crate::games::GameSource::UninstallRegistry,
        ));
    }
    games
}

pub fn scan_uninstall_games() -> Vec<GameEntry> {
    let mut games = Vec::new();
    games.extend(scan_uninstall_root(
        HKEY_LOCAL_MACHINE,
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        KEY_WOW64_64KEY,
    ));
    games.extend(scan_uninstall_root(
        HKEY_LOCAL_MACHINE,
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        KEY_WOW64_32KEY,
    ));
    games.extend(scan_uninstall_root(
        HKEY_CURRENT_USER,
        "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
        0,
    ));
    games
}

// ---------------------------------------------------------------------------
// Start-menu discovery
// ---------------------------------------------------------------------------

fn start_menu_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(appdata) = env::var_os("APPDATA") {
        dirs.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(program_data) = env::var_os("ProgramData") {
        dirs.push(
            PathBuf::from(program_data)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    dirs
}

fn collect_lnks(dir: &Path, depth: u32, in_games_folder: bool, out: &mut Vec<(PathBuf, bool)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth > 0 {
                let is_games = path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("Games"));
                collect_lnks(&path, depth - 1, in_games_folder || is_games, out);
            }
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            out.push((path, in_games_folder));
        }
    }
}

pub fn scan_start_menu_games() -> Vec<GameEntry> {
    let mut shortcuts: Vec<(PathBuf, bool)> = Vec::new();
    for dir in start_menu_dirs() {
        collect_lnks(&dir, 3, false, &mut shortcuts);
    }
    shortcuts.sort();

    let mut games = Vec::new();
    for (shortcut_path, in_games_folder) in shortcuts {
        let Ok(bytes) = std::fs::read(&shortcut_path) else {
            continue;
        };
        let Some(target) = parse_lnk(&bytes) else {
            continue;
        };
        if !Path::new(&target.path).is_file() {
            continue;
        }
        let title = shortcut_path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| title_from_exe_path(&target.path));
        if !crate::games::is_probable_game(&title, None, &target.path, in_games_folder) {
            continue;
        }
        if let Some(entry) = GameEntry::from_shortcut(title, target) {
            games.push(entry);
        }
    }
    games
}

// ---------------------------------------------------------------------------
// Launching
// ---------------------------------------------------------------------------

fn shell_execute_open(
    file: &str,
    parameters: Option<&str>,
    directory: Option<&str>,
) -> Result<(), String> {
    let operation = wide("open");
    let file_wide = wide(file);
    let parameters_wide = parameters.map(wide);
    let directory_wide = directory.map(wide);
    let parameters_ptr = parameters_wide
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    let directory_ptr = directory_wide
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.lpVerb = operation.as_ptr();
    info.lpFile = file_wide.as_ptr();
    info.lpParameters = parameters_ptr;
    info.lpDirectory = directory_ptr;
    info.nShow = 1; // SW_SHOWNORMAL
    // SAFETY: every string buffer outlives the call; the struct is
    // zero-initialized except for the fields set above.
    let result = unsafe { ShellExecuteExW(&mut info) };
    if result != 0 {
        Ok(())
    } else {
        Err(format!("ShellExecuteEx failed for {file}"))
    }
}

pub fn launch_game(game: &GameEntry) -> Result<(), String> {
    match &game.kind {
        GameKind::Steam { appid } => {
            let url =
                steam_launch_url(*appid).ok_or_else(|| format!("invalid Steam appid {appid}"))?;
            debug!(appid, url = %url, "launching steam game");
            shell_execute_open(&url, None, None)
        }
        GameKind::Exe { path } => {
            let exe = Path::new(path);
            let mut command = Command::new(exe);
            if let Some(dir) = exe.parent() {
                if !dir.as_os_str().is_empty() {
                    command.current_dir(dir);
                }
            }
            command
                .spawn()
                .map(|_| ())
                .map_err(|error| format!("could not launch {path}: {error}"))
        }
        GameKind::Shortcut {
            target,
            arguments,
            working_dir,
        } => {
            use std::os::windows::process::CommandExt;
            let mut command = Command::new(target);
            if !working_dir.is_empty() {
                command.current_dir(working_dir);
            }
            if !arguments.is_empty() {
                // raw_arg preserves the shortcut's original quoting.
                command.raw_arg(arguments);
            }
            command
                .spawn()
                .map(|_| ())
                .map_err(|error| format!("could not launch {target}: {error}"))
        }
    }
}

// ---------------------------------------------------------------------------
// Process snapshot (ticket 04)
// ---------------------------------------------------------------------------

fn process_full_path(pid: u32) -> Option<String> {
    // SAFETY: PROCESS_QUERY_LIMITED_INFORMATION is sufficient for
    // QueryFullProcessImageNameW and does not require elevation.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return None;
    }
    let mut buffer = vec![0u16; 1024];
    let mut size = buffer.len() as u32;
    // SAFETY: buffer has room for `size` wide chars; the API reports the
    // written length (without a NUL terminator guarantee we slice by it).
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size) };
    // SAFETY: handle came from OpenProcess above and is closed exactly once.
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        return None;
    }
    let len = (size as usize).min(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..len]))
}

pub fn list_processes() -> Vec<crate::platform::ProcessInfo> {
    // SAFETY: pid 0 with TH32CS_SNAPPROCESS snapshots all processes.
    let snapshot: HANDLE = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE || snapshot.is_null() {
        debug!("process snapshot unavailable");
        return Vec::new();
    }

    let mut processes = Vec::new();
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
    // SAFETY: entry is valid, zeroed storage sized via dwSize for the call.
    let mut result = unsafe { Process32FirstW(snapshot, &mut entry) };
    while result != 0 {
        let exe_name = {
            let end = entry
                .szExeFile
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(entry.szExeFile.len());
            String::from_utf16_lossy(&entry.szExeFile[..end])
        };
        processes.push(crate::platform::ProcessInfo {
            pid: entry.th32ProcessID,
            parent_pid: entry.th32ParentProcessID,
            exe_name,
            exe_path: process_full_path(entry.th32ProcessID),
        });
        // SAFETY: the snapshot handle stays valid until CloseHandle below.
        result = unsafe { Process32NextW(snapshot, &mut entry) };
    }
    // SAFETY: snapshot is the handle from CreateToolhelp32Snapshot.
    unsafe {
        CloseHandle(snapshot);
    }
    processes
}

// ---------------------------------------------------------------------------
// HTTPS fetch via WinHTTP (ticket 05)
// ---------------------------------------------------------------------------

pub fn fetch_text_https(url: &str, timeout_ms: u32) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(slash) => (&rest[..slash], &rest[slash..]),
        None => (rest, "/"),
    };
    if host.is_empty() {
        return None;
    }
    let host_wide: Vec<u16> = host.encode_utf16().chain(std::iter::once(0)).collect();
    let path_wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    let agent_wide: Vec<u16> = "TITAN Control".encode_utf16().chain(std::iter::once(0)).collect();

    // SAFETY: every pointer below references NUL-terminated storage owned
    // by this function for the whole call; handles are closed exactly once.
    unsafe {
        let session = WinHttpOpen(
            agent_wide.as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        );
        if session == INVALID_HANDLE_VALUE || session.is_null() {
            return None;
        }
        let body = (|| {
            let connect = WinHttpConnect(session, host_wide.as_ptr(), 443, 0);
            if connect == INVALID_HANDLE_VALUE || connect.is_null() {
                return None;
            }
            let request = WinHttpOpenRequest(
                connect,
                std::ptr::null(),
                path_wide.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            if request == INVALID_HANDLE_VALUE || request.is_null() {
                WinHttpCloseHandle(connect);
                return None;
            }
            let sent = WinHttpSendRequest(
                request,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                0,
                0,
            );
            if sent == 0 {
                WinHttpCloseHandle(request);
                WinHttpCloseHandle(connect);
                return None;
            }
            // Bound the body so a hostile/slow server cannot balloon memory.
            let mut bytes: Vec<u8> = Vec::new();
            let mut total: u32 = 0;
            loop {
                let mut available: u32 = 0;
                if WinHttpQueryDataAvailable(request, &mut available) == 0 {
                    break;
                }
                if available == 0 {
                    break;
                }
                let mut chunk = vec![0u8; available as usize];
                let mut read: u32 = 0;
                if WinHttpReadData(request, chunk.as_mut_ptr() as *mut _, &mut read) == 0 {
                    break;
                }
                chunk.truncate(read as usize);
                total += read;
                if total > 1_048_576 {
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            WinHttpCloseHandle(request);
            WinHttpCloseHandle(connect);
            Some(bytes)
        })();
        WinHttpCloseHandle(session);
        let raw = body?;
        // The Store API answers UTF-8 JSON; lossy decoding keeps parsing
        // total (a corrupt payload simply yields an Unknown suggestion).
        Some(String::from_utf8_lossy(&raw).into_owned())
    }
}
