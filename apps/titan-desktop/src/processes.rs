//! Running-process enumeration (ticket 04 feeds session detection;
//! tickets 15/18 reuse the counters collected here).
//!
//! `enumerate_processes` is best-effort: processes that exit mid-scan or
//! refuse handle access simply report empty optional fields. On
//! non-Windows hosts it returns an empty list — the pure matching and
//! session logic downstream is platform-independent and unit-tested.

use tracing::debug;

#[derive(Debug, Clone, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    /// Executable file name from the process snapshot (e.g. `cs2.exe`).
    pub name: String,
    /// Full executable path when the OS let us query it.
    pub exe_path: Option<String>,
    pub thread_count: u32,
    /// Kernel + user CPU time in 100 ns units (monotonic per process).
    pub cpu_time_100ns: u64,
    /// `OtherTransferCount` IO counter (ticket 15 uses it as an
    /// approximate traffic proxy; it is not a pure network counter).
    pub io_other_bytes: u64,
}

impl ProcessInfo {
    pub fn new(pid: u32, name: impl Into<String>) -> Self {
        Self {
            pid,
            name: name.into(),
            exe_path: None,
            thread_count: 0,
            cpu_time_100ns: 0,
            io_other_bytes: 0,
        }
    }
}

/// Filename portion of a path, `/` and `\` aware and case-preserving.
pub fn exe_file_name(path: &str) -> String {
    path.rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .trim()
        .to_owned()
}

#[cfg(target_os = "windows")]
pub fn enumerate_processes() -> Vec<ProcessInfo> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
            TH32CS_SNAPPROCESS,
        },
    };

    // SAFETY: snapshot handles are closed on every path; the entry struct
    // is fully initialized (dwSize first) before each OS call.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot.is_null() || snapshot as isize == -1 {
            debug!("process snapshot unavailable");
            return Vec::new();
        }
        let mut processes = Vec::new();
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut result = Process32FirstW(snapshot, &mut entry);
        while result != 0 {
            let name_units: Vec<u16> = entry
                .szExeFile
                .iter()
                .take_while(|unit| **unit != 0)
                .copied()
                .collect();
            let mut info =
                ProcessInfo::new(entry.th32ProcessID, String::from_utf16_lossy(&name_units));
            info.thread_count = entry.cntThreads;
            enrich_process(&mut info);
            processes.push(info);
            result = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        processes
    }
}

#[cfg(target_os = "windows")]
fn enrich_process(info: &mut ProcessInfo) {
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME},
        System::{
            ProcessStatus::{GetProcessIoCounters, IO_COUNTERS},
            Threading::{
                GetProcessTimes, OpenProcess, PROCESS_QUERY_INFORMATION,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ, QueryFullProcessImageNameW,
            },
        },
    };
    // SAFETY: handles are closed exactly once; buffers outlive their calls.
    unsafe {
        let limited = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, info.pid);
        if !limited.is_null() {
            let mut buffer = vec![0u16; 1024];
            let mut size = buffer.len() as u32;
            let ok = QueryFullProcessImageNameW(limited, 0, buffer.as_mut_ptr(), &mut size);
            if ok != 0 {
                buffer.truncate(size as usize);
                let path = String::from_utf16_lossy(&buffer);
                if !path.is_empty() {
                    // Fill the file name from the authoritative path when
                    // the snapshot name was empty.
                    if info.name.is_empty() {
                        info.name = exe_file_name(&path);
                    }
                    info.exe_path = Some(path);
                }
            }
            CloseHandle(limited);
        }
        let access = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ;
        let handle = OpenProcess(access, 0, info.pid);
        if !handle.is_null() {
            let mut creation = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let mut exit = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let mut kernel = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let mut user = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            if GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) != 0 {
                let combine =
                    |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
                info.cpu_time_100ns = combine(&kernel).saturating_add(combine(&user));
            }
            let mut counters: IO_COUNTERS = std::mem::zeroed();
            if GetProcessIoCounters(handle, &mut counters) != 0 {
                info.io_other_bytes = counters.OtherTransferCount;
            }
            CloseHandle(handle);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn enumerate_processes() -> Vec<ProcessInfo> {
    // No process provider on this host; session detection then simply
    // never fires, which the UI states honestly instead of guessing.
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exe_file_name_handles_both_separators() {
        assert_eq!(exe_file_name("C:\\Games\\FOO\\game.exe"), "game.exe");
        assert_eq!(exe_file_name("c:/games/foo/game.exe"), "game.exe");
        assert_eq!(exe_file_name("game.exe"), "game.exe");
        assert_eq!(exe_file_name(""), "");
    }
}
