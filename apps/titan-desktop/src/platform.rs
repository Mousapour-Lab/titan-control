//! Platform glue: Windows registry/process/network APIs and launching.
//!
//! Pure decision logic lives in the feature modules (`game_library`,
//! `playtime`, `gaming_mode`, `network_monitor`); this module only performs
//! OS calls. On non-Windows hosts every function degrades honestly (empty
//! lists, launch of a loose executable still works, everything else is an
//! error string) — mirroring the telemetry provider fallback.

use crate::{
    game_library::{LaunchPlan, UninstallEntry, steam_rungame_url},
    processes::ProcessInfo,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

/// Steam install root, when it can be located on this machine.
pub fn steam_root() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        windows::steam_root()
    }
    #[cfg(not(target_os = "windows"))]
    {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        for candidate in [home.join(".local/share/Steam"), home.join(".steam/steam")] {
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
            let url =
                steam_rungame_url(*appid).ok_or_else(|| format!("invalid Steam appid {appid}"))?;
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
        LaunchPlan::Exe { path, cwd } => std::process::Command::new(path)
            .current_dir(cwd)
            .spawn()
            .map(|_child| ())
            .map_err(|error| format!("could not start {}: {error}", path.display())),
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

/// Snapshot of running processes (empty on non-Windows hosts). Best
/// effort per process: a process we cannot open still appears with its
/// executable name and thread count from the snapshot entry.
pub fn list_processes() -> Vec<ProcessInfo> {
    #[cfg(target_os = "windows")]
    {
        windows::list_processes()
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

/// Active TCP/UDP connection count per owning pid (ticket 15). Empty on
/// non-Windows hosts and when the OS tables cannot be read.
pub fn tcp_connection_counts() -> HashMap<u32, u32> {
    #[cfg(target_os = "windows")]
    {
        windows::tcp_connection_counts()
    }
    #[cfg(not(target_os = "windows"))]
    {
        HashMap::new()
    }
}

/// Terminates a process (ticket 18). Callers must apply the gaming-mode
/// safety policy first; this is the raw guarded OS call only.
pub fn terminate_process(pid: u32) -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::terminate_process(pid)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        false
    }
}

/// Total read+write bytes a process has transferred (IO counters), used
/// for approximate per-app traffic rates. `None` when unavailable.
pub fn process_io_total(pid: u32) -> Option<u64> {
    #[cfg(target_os = "windows")]
    {
        windows::process_io_total(pid)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        None
    }
}

#[cfg(target_os = "windows")]
mod windows {
    use super::*;
    use std::collections::HashMap;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE},
        NetworkManagement::IpHelper::{
            GetExtendedTcpTable, GetExtendedUdpTable, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Registry::{
                HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RegCloseKey, RegEnumKeyExW,
                RegOpenKeyExW, RegQueryValueExW,
            },
            Threading::{
                GetProcessIoCounters, GetProcessTimes, IO_COUNTERS, OpenProcess,
                PROCESS_QUERY_INFORMATION, PROCESS_TERMINATE, PROCESS_VM_READ,
                QueryFullProcessImageNameW, TerminateProcess,
            },
        },
        UI::Shell::{SHELLEXECUTEINFOW, ShellExecuteExW},
    };

    fn wide(value: &str) -> Vec<u16> {
        value.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn list_processes() -> Vec<ProcessInfo> {
        // SAFETY: the snapshot handle is closed on every path below.
        let snapshot: HANDLE = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot.is_null() || snapshot as isize == -1 {
            return Vec::new();
        }
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut processes = Vec::new();
        // SAFETY: entry is zero-initialized with dwSize set before each
        // First/Next call, and outlives the snapshot handle usage.
        let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
        while ok != 0 {
            let exe_name = String::from_utf16_lossy(&entry.szExeFile)
                .trim_end_matches('\0')
                .to_owned();
            let mut info = ProcessInfo {
                pid: entry.th32ProcessID,
                exe_name,
                exe_path: None,
                thread_count: entry.cntThreads,
                cpu_time_secs: 0.0,
            };
            enrich_process(&mut info);
            processes.push(info);
            // SAFETY: dwSize must be (re)set for each Next call.
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            ok = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        // SAFETY: snapshot came from CreateToolhelp32Snapshot above.
        unsafe {
            let _ = CloseHandle(snapshot);
        }
        processes
    }

    /// Best-effort CPU-time and full-path lookup for one process. Failures
    /// leave the defaults from the snapshot entry untouched.
    fn enrich_process(info: &mut ProcessInfo) {
        if info.pid == 0 {
            return;
        }
        // SAFETY: the handle is closed on every path in this function.
        let handle: HANDLE =
            unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, info.pid) };
        if handle.is_null() {
            return;
        }
        let mut kernel_time = FILETIME::default();
        let mut user_time = FILETIME::default();
        // SAFETY: all time pointers refer to writable FILETIME values.
        let times_ok = unsafe {
            GetProcessTimes(
                handle,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut kernel_time,
                &mut user_time,
            )
        };
        if times_ok != 0 {
            info.cpu_time_secs =
                (filetime_units(kernel_time) + filetime_units(user_time)) as f64 / 10_000_000.0;
        }
        let mut wide_path = [0u16; 1024];
        let mut path_size = wide_path.len() as u32;
        // SAFETY: the buffer is writable and path_size reports its capacity
        // in characters, as documented.
        let path_ok = unsafe {
            QueryFullProcessImageNameW(handle, 0, wide_path.as_mut_ptr(), &mut path_size)
        };
        if path_ok != 0 {
            let text = String::from_utf16_lossy(&wide_path[..path_size as usize]);
            if !text.is_empty() {
                info.exe_path = Some(text);
            }
        }
        // SAFETY: handle came from OpenProcess above and is closed once.
        unsafe {
            let _ = CloseHandle(handle);
        }
    }

    fn filetime_units(value: FILETIME) -> u64 {
        (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
    }

    /// AF_INET (IPv4) — the address family for the owner tables we read.
    const AF_INET: u32 = 2;
    /// ERROR_INSUFFICIENT_BUFFER from the IP Helper APIs.
    const INSUFFICIENT_BUFFER: u32 = 122;

    /// Two-call owner-table fetch: first call sizes the buffer, the second
    /// fills it. Returns the raw table bytes (count header + fixed rows).
    fn fetch_owner_table<F>(get_table: F, row_size: usize) -> Vec<u8>
    where
        F: Fn(*mut std::ffi::c_void, *mut u32) -> u32,
    {
        let mut size: u32 = 0;
        // SAFETY: null table with a size out-pointer is the documented
        // sizing call.
        let status = get_table(std::ptr::null_mut(), &mut size);
        if status != INSUFFICIENT_BUFFER || size == 0 {
            return Vec::new();
        }
        let mut buffer = vec![0u8; size as usize];
        // SAFETY: the buffer has `size` writable bytes.
        let status = get_table(buffer.as_mut_ptr() as *mut std::ffi::c_void, &mut size);
        if status != 0 {
            return Vec::new();
        }
        let count = read_u32_le(&buffer, 0) as usize;
        let needed = 4 + count.saturating_mul(row_size);
        buffer.truncate(needed.min(buffer.len()));
        buffer
    }

    fn read_u32_le(buffer: &[u8], offset: usize) -> u32 {
        match buffer.get(offset..offset + 4) {
            Some(bytes) => u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            None => 0,
        }
    }

    pub(super) fn tcp_connection_counts() -> HashMap<u32, u32> {
        // SAFETY: the closure only forwards the raw pointers to the API.
        let table = fetch_owner_table(
            |ptr, size| unsafe {
                GetExtendedTcpTable(ptr, size, 0, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0)
            },
            24, // MIB_TCPROW_OWNER_PID
        );
        let count = (read_u32_le(&table, 0) as usize).min(table.len().saturating_sub(4) / 24);
        let mut counts: HashMap<u32, u32> = HashMap::new();
        for index in 0..count {
            let base = 4 + index * 24;
            let state = read_u32_le(&table, base);
            let pid = read_u32_le(&table, base + 20);
            // Skip LISTEN sockets (state 2): they carry no traffic yet.
            if pid != 0 && state != 2 {
                *counts.entry(pid).or_insert(0) += 1;
            }
        }
        table_udp_into(&mut counts);
        counts
    }

    fn table_udp_into(counts: &mut HashMap<u32, u32>) {
        // SAFETY: see tcp_connection_counts.
        let table = fetch_owner_table(
            |ptr, size| unsafe {
                GetExtendedUdpTable(ptr, size, 0, AF_INET, UDP_TABLE_OWNER_PID, 0)
            },
            12, // MIB_UDPROW_OWNER_PID
        );
        let count = (read_u32_le(&table, 0) as usize).min(table.len().saturating_sub(4) / 12);
        for index in 0..count {
            let pid = read_u32_le(&table, 4 + index * 12 + 8);
            if pid != 0 {
                *counts.entry(pid).or_insert(0) += 1;
            }
        }
    }

    pub(super) fn terminate_process(pid: u32) -> bool {
        if pid <= 4 {
            return false;
        }
        // SAFETY: the handle is closed on every path below.
        let handle: HANDLE = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if handle.is_null() {
            return false;
        }
        // SAFETY: handle is a live process handle with PROCESS_TERMINATE.
        let ok = unsafe { TerminateProcess(handle, 1) };
        // SAFETY: handle came from OpenProcess above and is closed once.
        unsafe {
            let _ = CloseHandle(handle);
        }
        ok != 0
    }

    pub(super) fn process_io_total(pid: u32) -> Option<u64> {
        if pid == 0 {
            return None;
        }
        // SAFETY: the handle is closed on every path below.
        let handle: HANDLE =
            unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut counters: IO_COUNTERS = unsafe { std::mem::zeroed() };
        // SAFETY: counters points to a writable, zero-initialized struct.
        let ok = unsafe { GetProcessIoCounters(handle, &mut counters) };
        // SAFETY: handle came from OpenProcess above and is closed once.
        unsafe {
            let _ = CloseHandle(handle);
        }
        if ok == 0 {
            return None;
        }
        Some(counters.ReadTransferCount + counters.WriteTransferCount)
    }

    fn open_key(root: HKEY, subkey: &str) -> Option<HKEY> {
        let mut handle: HKEY = std::ptr::null_mut();
        let wide_key = wide(subkey);
        // SAFETY: handle/buffer pointers are valid for the call; the key is
        // closed by the caller on every path.
        let status = unsafe { RegOpenKeyExW(root, wide_key.as_ptr(), 0, KEY_READ, &mut handle) };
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
            (HKEY_LOCAL_MACHINE, r"SOFTWARE\Valve\Steam", "InstallPath"),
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
                        display_icon: read_string_value(entry_key, "DisplayIcon").map(|value| {
                            PathBuf::from(
                                value
                                    .rsplit_once(',')
                                    .map(|(head, _)| head)
                                    .unwrap_or(&value)
                                    .trim()
                                    .trim_matches('"'),
                            )
                        }),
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
        // outlive the call; cbSize is set as required and the remaining
        // fields are zero (null window handle, no parameters). A false
        // return means the shell could not open the target.
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.lpVerb = operation.as_ptr();
        info.lpFile = target.as_ptr();
        info.nShow = 1; // SW_SHOWNORMAL
        let ok = unsafe { ShellExecuteExW(&mut info) };
        if ok != 0 {
            Ok(())
        } else {
            Err("ShellExecuteExW(open) failed".to_owned())
        }
    }
}
