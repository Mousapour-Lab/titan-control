//! Platform glue: Windows registry/process/network APIs and launching.
//!
//! Pure decision logic lives in the feature modules (`game_library`,
//! `playtime`, `gaming_mode`, `network_monitor`); this module only performs
//! OS calls. On non-Windows hosts every function degrades honestly (empty
//! lists, launch of a loose executable still works, everything else is an
//! error string) — mirroring the telemetry provider fallback.

use crate::game_library::{LaunchPlan, UninstallEntry, steam_rungame_url};
use std::path::{Path, PathBuf};

/// Steam install root, when it can be located on this machine.
pub fn steam_root() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows::steam_root()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        for candidate in [
            home.join(".local/share/Steam"),
            home.join(".steam/steam"),
        ] {
            if candidate.is_dir() {
                return Some(candidate);
            }
        }
        None
    }
}

/// Entries from the Windows Uninstall registry keys (empty elsewhere).
pub fn uninstall_entries() -> Vec<UninstallEntry> {
    #[cfg(target_os = "windows")]
    {
        windows::uninstall_entries()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Performs a launch plan. Steam URLs and shortcuts go through the shell
/// (`ShellExecuteW` on Windows); standalone executables are spawned
/// directly with their install folder as the working directory.
pub fn execute_launch(plan: &LaunchPlan) -> Result<(), String> {
    match plan {
        LaunchPlan::Steam { appid } => {
            let url = steam_rungame_url(*appid)
                .ok_or_else(|| format!("invalid Steam appid {appid}"))?;
            #[cfg(target_os = "windows")]
            {
                windows::shell_open(&url)
            }
            #[cfg(not(target_os = "windows"))]
            {
                Err(format!(
                    "opening {url} is only implemented on Windows; this host has no Steam protocol handler wired"
                ))
            }
        }
        LaunchPlan::Exe { path, cwd } => {
            std::process::Command::new(path)
                .current_dir(cwd)
                .spawn()
                .map(|_child| ())
                .map_err(|error| format!("could not start {}: {error}", path.display()))
        }
        LaunchPlan::Shortcut { path } => {
            #[cfg(target_os = "windows")]
            {
                windows::shell_open_path(path)
            }
            #[cfg(not(target_os = "windows"))]
            {
                Err(format!(
                    "opening shortcuts is only implemented on Windows: {}",
                    path.display()
                ))
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW,
            RegOpenKeyExW, RegQueryValueExW,
        },
        UI::Shell::ShellExecuteW,
    };

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_key(root: HKEY, subkey: &str) -> Option<HKEY> {
        let mut handle: HKEY = std::ptr::null_mut();
        let wide_key = wide(subkey);
        // SAFETY: handle/buffer pointers are valid for the call; the key is
        // closed by the caller on every path.
        let status = unsafe {
            RegOpenKeyExW(
                root,
                wide_key.as_ptr(),
                0,
                KEY_READ,
                &mut handle,
            )
        };
        (status == 0 && !handle.is_null()).then_some(handle)
    }

    fn read_string_value(key: HKEY, name: &str) -> Option<String> {
        let wide_name = wide(name);
        let mut size: u32 = 0;
        // SAFETY: with a null data pointer the API only reports the size.
        let status = unsafe {
            RegQueryValueExW(
                key,
                wide_name.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if status != 0 || size == 0 {
            return None;
        }
        let mut buffer = vec![0u16; (size as usize / 2) + 1];
        let mut read_size = (buffer.len() * 2) as u32;
        // SAFETY: buffer has room for read_size bytes; the API writes at
        // most that much and reports the size it wrote.
        let status = unsafe {
            RegQueryValueExW(
                key,
                wide_name.as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                buffer.as_mut_ptr() as *mut u8,
                &mut read_size,
            )
        };
        if status != 0 {
            return None;
        }
        let units = (read_size as usize / 2).min(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..units]);
        let text = text.trim_end_matches('\0').trim().to_owned();
        (!text.is_empty()).then_some(text)
    }

    fn close_key(key: HKEY) {
        // SAFETY: the handle came from RegOpenKeyExW and is closed once.
        unsafe {
            let _ = RegCloseKey(key);
        }
    }

    pub(super) fn steam_root() -> Option<PathBuf> {
        let well_known = [
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Valve\Steam",
                "InstallPath",
            ),
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Valve\Steam",
                "InstallPath",
            ),
            (HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath"),
        ];
        for (root, subkey, value_name) in well_known {
            if let Some(key) = open_key(root, subkey) {
                let value = read_string_value(key, value_name);
                close_key(key);
                if let Some(value) = value {
                    let path = PathBuf::from(value);
                    if path.is_dir() {
                        return Some(path);
                    }
                }
            }
        }
        for var in ["ProgramFiles(x86)", "ProgramFiles"] {
            if let Some(base) = std::env::var_os(var) {
                let candidate = PathBuf::from(base).join("Steam");
                if candidate.is_dir() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    pub(super) fn uninstall_entries() -> Vec<UninstallEntry> {
        const UNINSTALL_KEYS: &[(HKEY, &str)] = &[
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
            (
                HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion\Uninstall",
            ),
        ];
        let mut entries = Vec::new();
        for &(root, subkey) in UNINSTALL_KEYS {
            let Some(key) = open_key(root, subkey) else {
                continue;
            };
            let mut index: u32 = 0;
            loop {
                let mut name_buffer = [0u16; 512];
                let mut name_size = name_buffer.len() as u32;
                // SAFETY: buffer/size pointers are valid; the API reports
                // ERROR_NO_MORE_ITEMS (259) at the end of the enumeration.
                let status = unsafe {
                    RegEnumKeyExW(
                        key,
                        index,
                        name_buffer.as_mut_ptr(),
                        &mut name_size,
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
                let subkey_name = String::from_utf16_lossy(&name_buffer[..name_size as usize]);
                if let Some(entry_key) = open_key(key, &subkey_name) {
                    let entry = UninstallEntry {
                        display_name: read_string_value(entry_key, "DisplayName")
                            .unwrap_or_default(),
                        install_location: read_string_value(entry_key, "InstallLocation")
                            .map(PathBuf::from),
                        display_icon: read_string_value(entry_key, "DisplayIcon").map(
                            |value| {
                                PathBuf::from(
                                    value
                                        .rsplit_once(',')
                                        .map(|(head, _)| head)
                                        .unwrap_or(&value)
                                        .trim()
                                        .trim_matches('"'),
                                )
                            },
                        ),
                        uninstall_string: read_string_value(entry_key, "UninstallString"),
                    };
                    close_key(entry_key);
                    if !entry.display_name.is_empty() {
                        entries.push(entry);
                    }
                }
            }
            close_key(key);
        }
        entries
    }

    pub(super) fn shell_open(target: &str) -> Result<(), String> {
        shell_open_wide(&wide(target))
    }

    pub(super) fn shell_open_path(path: &Path) -> Result<(), String> {
        let wide_path: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        shell_open_wide(&wide_path)
    }

    fn shell_open_wide(target: &[u16]) -> Result<(), String> {
        let operation = wide("open");
        // SAFETY: all pointers refer to NUL-terminated wide strings that
        // outlive the call; ShellExecuteW with a null window handle is the
        // documented shell-open form. A return value <= 32 is an error code.
        let result = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                operation.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1, // SW_SHOWNORMAL
            )
        };
        if result as isize > 32 {
            Ok(())
        } else {
            Err(format!(
                "ShellExecuteW(open) failed with status {}",
                result as isize
            ))
        }
    }
}
