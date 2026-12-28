//! Running-process snapshots used by play-time detection (ticket 04)
//! and later by the network/gaming-mode monitors (tickets 15/18).
//!
//! The enumeration itself is platform-gated (ToolHelp32 on Windows);
//! on other platforms it honestly returns an empty snapshot. The pure
//! consumers in `playtime` (matching) and `gaming_mode` (decisions)
//! operate on [`RunningProcess`] values and are unit-tested directly.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningProcess {
    pub pid: u32,
    /// Lower-cased executable file name, e.g. `cs2.exe`.
    pub exe_name: String,
    /// Full executable path when the OS let us read it (may be `None`
    /// for protected processes owned by other users/elevated).
    pub exe_path: Option<String>,
    pub thread_count: u32,
}

/// Snapshot of the current process table. Empty on unsupported
/// platforms (never fabricated).
pub fn list_running_processes() -> Vec<RunningProcess> {
    #[cfg(windows)]
    {
        windows::list_running_processes()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Total CPU time (kernel + user) of a process in 100 ns ticks, used to
/// derive per-process CPU usage between polls. `None` when the process
/// is gone or not queryable.
pub fn process_total_cpu_ticks(pid: u32) -> Option<u64> {
    #[cfg(windows)]
    {
        windows::process_total_cpu_ticks(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        None
    }
}

/// Terminates a process by pid. Callers must apply every safety check
/// (protected/system exclusions) before calling; this only refuses the
/// idle/system pids as a last resort.
pub fn terminate_process(pid: u32) -> bool {
    #[cfg(windows)]
    {
        windows::terminate_process(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        false
    }
}

#[cfg(windows)]
mod windows {
    use super::RunningProcess;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, FILETIME, HANDLE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            Threading::{
                GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
                PROCESS_QUERY_INFORMATION, PROCESS_TERMINATE,
            },
        },
    };

    const INVALID_HANDLE: isize = -1;

    fn handle_is_invalid(handle: HANDLE) -> bool {
        handle.is_null() || handle as isize == INVALID_HANDLE
    }

    pub(super) fn list_running_processes() -> Vec<RunningProcess> {
        // SAFETY: snapshot creation with the documented flags; the
        // returned handle is closed before returning.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if handle_is_invalid(snapshot) {
            return Vec::new();
        }
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut processes = Vec::new();
        // SAFETY: `entry` is a valid PROCESSENTRY32W with dwSize set;
        // the ABI fills it for the duration of each call.
        let mut ok = unsafe { Process32FirstW(snapshot, &mut entry) };
        while ok != 0 {
            let exe_name = utf16_until_nul(&entry.szExeFile).to_lowercase();
            if !exe_name.is_empty() {
                processes.push(RunningProcess {
                    pid: entry.th32ProcessID,
                    exe_name,
                    exe_path: query_exe_path(entry.th32ProcessID),
                    thread_count: entry.cntThreads,
                });
            }
            // SAFETY: same contract as Process32FirstW.
            ok = unsafe { Process32NextW(snapshot, &mut entry) };
        }
        // SAFETY: `snapshot` is the handle created above.
        unsafe {
            CloseHandle(snapshot);
        }
        processes
    }

    fn utf16_until_nul(units: &[u16]) -> String {
        let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..end])
    }

    fn query_exe_path(pid: u32) -> Option<String> {
        // SAFETY: OpenProcess with query-limited access; handle closed
        // on every path below.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid) };
        if handle_is_invalid(handle) {
            return None;
        }
        let mut buffer = vec![0u16; 1024];
        let mut len = buffer.len() as u32;
        // SAFETY: buffer/len describe writable storage for the call.
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut len) };
        // SAFETY: handle from OpenProcess above.
        unsafe {
            CloseHandle(handle);
        }
        if ok == 0 {
            None
        } else {
            Some(String::from_utf16_lossy(&buffer[..len as usize]))
        }
    }

    pub(super) fn process_total_cpu_ticks(pid: u32) -> Option<u64> {
        // SAFETY: query access only; handle closed on every path.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid) };
        if handle_is_invalid(handle) {
            return None;
        }
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        // SAFETY: all out-pointers reference writable FILETIME values.
        let ok = unsafe {
            GetProcessTimes(
                handle,
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        // SAFETY: handle from OpenProcess above.
        unsafe {
            CloseHandle(handle);
        }
        if ok == 0 {
            None
        } else {
            Some(filetime_to_u64(kernel) + filetime_to_u64(user))
        }
    }

    fn filetime_to_u64(value: FILETIME) -> u64 {
        (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
    }

    pub(super) fn terminate_process(pid: u32) -> bool {
        if pid == 0 || pid == 4 {
            return false;
        }
        // SAFETY: terminate+query access; handle closed on every path.
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_INFORMATION, 0, pid) };
        if handle_is_invalid(handle) {
            return false;
        }
        // SAFETY: handle refers to the target process; exit code 1.
        let ok = unsafe { TerminateProcess(handle, 1) };
        // SAFETY: handle from OpenProcess above.
        unsafe {
            CloseHandle(handle);
        }
        ok != 0
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::list_running_processes;

    #[test]
    fn windows_snapshot_includes_the_current_process() {
        let processes = list_running_processes();
        assert!(
            processes.iter().any(|p| p.pid == std::process::id()),
            "the ToolHelp snapshot should contain TITAN itself"
        );
        assert!(processes
            .iter()
            .all(|p| p.exe_name.ends_with(".exe") && !p.exe_name.contains('\\')));
    }
}
