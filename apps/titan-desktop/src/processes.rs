//! Process enumeration shared by play-session detection (ticket 04),
//! the in-game traffic monitor (15) and gaming-mode nuisance handling
//! (18).
//!
//! On Windows the snapshot comes from the documented ToolHelp APIs
//! (`CreateToolhelp32Snapshot` for processes and threads) plus
//! `QueryFullProcessImageNameW` / `GetProcessTimes` per process for the
//! exe path and CPU-time counter. CPU percent is derived from the
//! delta between two polls, normalized by the logical-core count
//! (Task Manager convention), and clamped to `0..=100`.
//!
//! On non-Windows platforms the list is empty: the fallback provider
//! already reports hardware data as unavailable there, and inventing
//! process rows would violate the same honesty rule.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

/// One running operating-system process at poll time.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessInfo {
    pub pid: u32,
    /// Executable file name, e.g. `dota2.exe` (ToolHelp `szExeFile`).
    pub name: String,
    /// Full exe path when the OS let us read it (denied for protected
    /// or other-user processes); `None` otherwise.
    pub exe_path: Option<PathBuf>,
    /// Number of threads owned by this process (ToolHelp thread scan).
    pub thread_count: u32,
    /// CPU use since the previous poll, percent of total machine CPU
    /// (all cores). `0.0` on the first poll — there is no baseline yet,
    /// and the value is documented as such rather than fabricated.
    pub cpu_percent: f64,
    /// exe name lowercased — the identity key used by tickets 15/18
    /// when no full path is available.
    pub exe_key: String,
}

impl ProcessInfo {
    /// Identity used for ignore lists: normalized full path when known,
    /// otherwise the lowercase exe name.
    pub fn key(&self) -> String {
        match &self.exe_path {
            Some(path) => format!("exe:{}", crate::games::normalize_path_key(path)),
            None => format!("name:{}", self.exe_key),
        }
    }
}

/// Pure CPU-percent math: `(busy delta in 100 ns ticks) / (elapsed) /
/// cores * 100`, clamped to `0..=100`. Non-positive elapsed or a
/// backwards-moving counter yields `0.0` (no usable baseline).
pub fn cpu_percent_between(
    previous_busy_100ns: u64,
    current_busy_100ns: u64,
    elapsed: std::time::Duration,
    logical_cores: u32,
) -> f64 {
    if logical_cores == 0 || elapsed.as_secs_f64() <= 0.0 {
        return 0.0;
    }
    let Some(delta_busy) = current_busy_100ns.checked_sub(previous_busy_100ns) else {
        return 0.0;
    };
    let busy_seconds = delta_busy as f64 / 10_000_000.0;
    let percent = busy_seconds / elapsed.as_secs_f64() / logical_cores as f64 * 100.0;
    percent.clamp(0.0, 100.0)
}

/// Stateful poller: remembers the previous per-pid CPU-time sample so
/// each poll can report a real CPU percent.
#[derive(Debug, Default)]
pub struct ProcessPoller {
    previous: HashMap<u32, (u64, SystemTime)>,
    logical_cores: u32,
}

impl ProcessPoller {
    pub fn new() -> Self {
        Self {
            previous: HashMap::new(),
            logical_cores: logical_core_count(),
        }
    }

    /// Test constructor with a fixed core count.
    fn with_cores(logical_cores: u32) -> Self {
        Self {
            previous: HashMap::new(),
            logical_cores,
        }
    }

    /// Enumerates processes now and fills `cpu_percent` from the delta
    /// to the previous poll. Dead pids are pruned from the baseline map.
    pub fn poll(&mut self) -> Vec<ProcessInfo> {
        let now = SystemTime::now();
        let samples = enumerate_process_samples();
        let mut next_previous: HashMap<u32, (u64, SystemTime)> = HashMap::with_capacity(samples.len());
        let mut processes = Vec::with_capacity(samples.len());
        for sample in samples {
            let cpu_percent = match self.previous.get(&sample.info.pid) {
                Some(&(previous_busy, previous_at)) => {
                    let elapsed = now.duration_since(previous_at).unwrap_or_default();
                    cpu_percent_between(
                        previous_busy,
                        sample.cpu_time_100ns,
                        elapsed,
                        self.logical_cores,
                    )
                }
                None => 0.0,
            };
            next_previous.insert(sample.info.pid, (sample.cpu_time_100ns, now));
            processes.push(ProcessInfo {
                cpu_percent,
                ..sample.info
            });
        }
        self.previous = next_previous;
        processes
    }
}

/// One raw enumeration row before CPU-percent computation.
struct ProcessSample {
    info: ProcessInfo,
    cpu_time_100ns: u64,
}

#[cfg(target_os = "windows")]
fn logical_core_count() -> u32 {
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};

    let mut info = unsafe { std::mem::zeroed::<SYSTEM_INFO>() };
    // SAFETY: SYSTEM_INFO is plain writable storage for the API call.
    unsafe { GetSystemInfo(&mut info) };
    info.dwNumberOfProcessors.max(1)
}

#[cfg(not(target_os = "windows"))]
fn logical_core_count() -> u32 {
    std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1)
}

#[cfg(target_os = "windows")]
fn enumerate_process_samples() -> Vec<ProcessSample> {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, Thread32First, Thread32Next,
        PROCESSENTRY32W, THREADENTRY32, TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD,
    };

    const INVALID_HANDLE_VALUE: isize = -1;

    // Thread counts per owning pid.
    let mut thread_counts: HashMap<u32, u32> = HashMap::new();
    // SAFETY: snapshot handles are used only with the documented calls
    // below and closed before use-after-close can occur.
    unsafe {
        let thread_snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if thread_snapshot as isize != INVALID_HANDLE_VALUE
            && !thread_snapshot.is_null()
        {
            let mut entry = std::mem::zeroed::<THREADENTRY32>();
            entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            if Thread32First(thread_snapshot, &mut entry) != 0 {
                loop {
                    *thread_counts.entry(entry.th32OwnerProcessID).or_insert(0) += 1;
                    if Thread32Next(thread_snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            close_handle(thread_snapshot);
        }
    }

    let mut samples = Vec::new();
    // SAFETY: see thread snapshot note above.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot as isize == INVALID_HANDLE_VALUE || snapshot.is_null() {
            return samples;
        }
        let mut entry = std::mem::zeroed::<PROCESSENTRY32W>();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32First(snapshot, &mut entry) != 0 {
            loop {
                let pid = entry.th32ProcessID;
                let name = wide_to_string(&entry.szExeFile);
                let (exe_path, cpu_time_100ns) = query_process_details(pid);
                let exe_key = name.to_lowercase();
                samples.push(ProcessSample {
                    info: ProcessInfo {
                        pid,
                        name,
                        exe_path,
                        thread_count: thread_counts.get(&pid).copied().unwrap_or(0),
                        cpu_percent: 0.0,
                        exe_key,
                    },
                    cpu_time_100ns,
                });
                if Process32Next(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        close_handle(snapshot);
    }
    samples
}

#[cfg(target_os = "windows")]
fn wide_to_string(wide: &[u16]) -> String {
    let end = wide.iter().position(|&unit| unit == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

#[cfg(target_os = "windows")]
fn close_handle(handle: *mut core::ffi::c_void) {
    use windows_sys::Win32::Foundation::CloseHandle;

    if !handle.is_null() {
        // SAFETY: handle came from a successful snapshot/open call.
        unsafe {
            CloseHandle(handle);
        }
    }
}

/// Opens one process for its image path and CPU times. Elevation-less
/// reads work for the current user's processes; protected/other-user
/// processes yield `None`/0 rather than an error row — an unreadable
/// process is still a real process in the list.
#[cfg(target_os = "windows")]
fn query_process_details(pid: u32) -> (Option<PathBuf>, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_INFORMATION,
    };

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    // SAFETY: OpenProcess with a pid from the ToolHelp snapshot; the
    // returned handle (when non-null) is closed on every path below.
    unsafe {
        let handle = OpenProcess(
            PROCESS_QUERY_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if handle.is_null() {
            return (None, 0);
        }

        let mut buffer = vec![0u16; 1024];
        let mut buffer_len = buffer.len() as u32;
        let path_ok = QueryFullProcessImageNameW(
            handle,
            0,
            buffer.as_mut_ptr(),
            &mut buffer_len,
        );
        let exe_path = if path_ok != 0 && buffer_len > 0 {
            let text = wide_to_string(&buffer[..buffer_len as usize]);
            if text.is_empty() {
                None
            } else {
                Some(PathBuf::from(text))
            }
        } else {
            None
        };

        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let times_ok = GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user);
        let cpu_time_100ns = if times_ok != 0 {
            filetime_to_u64(kernel).saturating_add(filetime_to_u64(user))
        } else {
            0
        };

        close_handle(handle);
        (exe_path, cpu_time_100ns)
    }
}

#[cfg(target_os = "windows")]
fn filetime_to_u64(value: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

#[cfg(not(target_os = "windows"))]
fn enumerate_process_samples() -> Vec<ProcessSample> {
    // No process provider on this platform (see module docs).
    Vec::new()
}

/// Terminates one process by pid (ticket 18). Windows only; elsewhere
/// this always errors so callers can never silently "succeed" at
/// closing nothing. The caller is responsible for the protection
/// checks in `crate::gaming_mode` — this function only performs the
/// OS call.
pub fn terminate_process(pid: u32) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Foundation::GetLastError;
        use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess};

        const PROCESS_TERMINATE: u32 = 0x0001;
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

        // SAFETY: pid comes from the caller's process enumeration;
        // the handle is closed on both paths.
        unsafe {
            let handle = OpenProcess(
                PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            );
            if handle.is_null() {
                return Err(format!(
                    "OpenProcess({pid}) failed with Win32 error {}",
                    GetLastError()
                ));
            }
            let ok = TerminateProcess(handle, 0);
            let error = GetLastError();
            close_handle(handle);
            if ok == 0 {
                return Err(format!(
                    "TerminateProcess({pid}) failed with Win32 error {error}"
                ));
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = pid;
        Err("process termination is only implemented on Windows".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_percent_math_matches_task_manager_convention() {
        // 2 s busy over 4 s elapsed on 4 cores = 12.5% of total CPU.
        let percent = cpu_percent_between(
            1_000_000,
            1_000_000 + 20_000_000, // +2.0 s of kernel+user time (100 ns ticks)
            std::time::Duration::from_secs(4),
            4,
        );
        assert!((percent - 12.5).abs() < 1e-9, "{percent}");
    }

    #[test]
    fn cpu_percent_clamps_and_tolerates_bad_baselines() {
        // Counter going backwards (pid reuse / reset) -> 0, never negative.
        assert_eq!(
            cpu_percent_between(500, 100, std::time::Duration::from_secs(1), 1),
            0.0
        );
        // Zero elapsed -> 0.
        assert_eq!(
            cpu_percent_between(0, 10_000_000, std::time::Duration::ZERO, 1),
            0.0
        );
        // Saturating busy time clamps at 100.
        assert_eq!(
            cpu_percent_between(0, u64::MAX, std::time::Duration::from_secs(1), 1),
            100.0
        );
        assert_eq!(
            cpu_percent_between(0, 10_000_000, std::time::Duration::from_secs(1), 0),
            0.0
        );
    }

    #[test]
    fn poller_first_poll_has_no_baseline_but_still_lists() {
        let mut poller = ProcessPoller::with_cores(4);
        // Not asserted non-empty: CI/dev hosts vary. The invariant is
        // that every reported row has a finite, in-range cpu percent.
        for process in poller.poll() {
            assert!(process.cpu_percent.is_finite());
            assert!((0.0..=100.0).contains(&process.cpu_percent));
            assert_eq!(process.exe_key, process.name.to_lowercase());
        }
    }

    #[test]
    fn process_key_prefers_full_path() {
        let process = ProcessInfo {
            pid: 42,
            name: "Foo.EXE".to_owned(),
            exe_path: Some(PathBuf::from(r"C:\Games\Foo\foo.exe")),
            thread_count: 3,
            cpu_percent: 0.0,
            exe_key: "foo.exe".to_owned(),
        };
        assert_eq!(process.key(), r"exe:c:/games/foo/foo.exe");
        let pathless = ProcessInfo {
            exe_path: None,
            ..process
        };
        assert_eq!(pathless.key(), "name:foo.exe");
    }
}
