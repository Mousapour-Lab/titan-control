use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const WINDOWS_TO_UNIX_EPOCH_100NS: u64 = 116_444_736_000_000_000;

pub(crate) mod serde_u64_str {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(val: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&val.to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let raw = String::deserialize(deserializer)?;
        raw.parse::<u64>().map_err(D::Error::custom)
    }
}

pub(crate) mod serde_opt_u64_str {
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    pub fn serialize<S: Serializer>(val: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        match val {
            Some(v) => serializer.serialize_some(&v.to_string()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        let opt = Option::<String>::deserialize(deserializer)?;
        match opt {
            Some(raw) => raw.parse::<u64>().map(Some).map_err(D::Error::custom),
            None => Ok(None),
        }
    }
}

/// Unique process instance identity protected against Windows PID reuse.
/// A recycled PID has a strictly newer `start_time_ticks`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessKey {
    pub pid: u32,
    #[serde(with = "serde_u64_str")]
    pub start_time_ticks: u64,
}

/// Read-only process identity exposed to Detection, Performance, and History.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    #[serde(with = "serde_opt_u64_str")]
    pub start_time_ticks: Option<u64>,
    pub start_time_unix_secs: Option<u64>,
    pub executable_name: Option<String>,
    pub executable_path: Option<PathBuf>,
}

impl ProcessIdentity {
    pub fn key(&self) -> Option<ProcessKey> {
        self.start_time_ticks.map(|start_time_ticks| ProcessKey {
            pid: self.pid,
            start_time_ticks,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessAccessStatus {
    Accessible,
    AccessDenied { error_code: u32, detail: String },
    Exited,
    Error { error_code: u32, detail: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredProcess {
    pub identity: ProcessIdentity,
    pub access: ProcessAccessStatus,
}

impl DiscoveredProcess {
    pub fn key(&self) -> Option<ProcessKey> {
        self.identity.key()
    }

    pub fn is_accessible(&self) -> bool {
        self.access == ProcessAccessStatus::Accessible
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessLiveness {
    Alive,
    ExitedOrReused,
    AccessDenied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessEvent {
    Created(DiscoveredProcess),
    Exited(DiscoveredProcess),
}

#[derive(Debug, Clone, Default)]
pub struct ProcessDiff {
    pub created: Vec<DiscoveredProcess>,
    pub exited: Vec<DiscoveredProcess>,
    pub continuing: Vec<DiscoveredProcess>,
    pub access_denied_count: usize,
    pub pid_reuse_count: usize,
}

/// Read-only platform abstraction for process enumeration and liveness verification.
pub trait ProcessDiscoveryProvider: Send {
    fn snapshot(&mut self) -> anyhow::Result<Vec<DiscoveredProcess>>;

    fn probe_liveness(&mut self, key: &ProcessKey) -> ProcessLiveness;
}

/// Tracks active processes across snapshots and guards against PID reuse.
#[derive(Debug, Default)]
pub struct ProcessTracker {
    active: HashMap<ProcessKey, DiscoveredProcess>,
    by_pid: HashMap<u32, ProcessKey>,
    last_access_denied: Vec<DiscoveredProcess>,
}

impl ProcessTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_processes(&self) -> Vec<&DiscoveredProcess> {
        self.active.values().collect()
    }

    pub fn access_denied_processes(&self) -> &[DiscoveredProcess] {
        &self.last_access_denied
    }

    pub fn update(&mut self, snapshot: Vec<DiscoveredProcess>) -> ProcessDiff {
        let mut diff = ProcessDiff::default();
        let mut next_active: HashMap<ProcessKey, DiscoveredProcess> = HashMap::new();
        let mut next_by_pid: HashMap<u32, ProcessKey> = HashMap::new();
        let mut next_denied: Vec<DiscoveredProcess> = Vec::new();
        let mut seen_pids: HashSet<u32> = HashSet::new();

        for proc_info in snapshot {
            if !seen_pids.insert(proc_info.identity.pid) {
                continue;
            }
            match &proc_info.access {
                ProcessAccessStatus::Exited => continue,
                ProcessAccessStatus::AccessDenied { .. } => {
                    diff.access_denied_count += 1;
                    next_denied.push(proc_info.clone());
                    // An already-tracked process should not drop silently without
                    // checking if it lost access; however if it has no validated
                    // start time we cannot confirm identity, so do not fabricate one.
                    if let Some(key) = proc_info.key() {
                        self.record_validated(
                            key,
                            proc_info,
                            &mut next_active,
                            &mut next_by_pid,
                            &mut diff,
                        );
                    }
                    continue;
                }
                ProcessAccessStatus::Error { .. } => {
                    if let Some(key) = proc_info.key() {
                        self.record_validated(
                            key,
                            proc_info,
                            &mut next_active,
                            &mut next_by_pid,
                            &mut diff,
                        );
                    }
                    continue;
                }
                ProcessAccessStatus::Accessible => {
                    if let Some(key) = proc_info.key() {
                        self.record_validated(
                            key,
                            proc_info,
                            &mut next_active,
                            &mut next_by_pid,
                            &mut diff,
                        );
                    }
                }
            }
        }

        // Any previously tracked key absent from `next_active` has exited
        // (unless already emitted above during PID reuse detection).
        let already_exited: HashSet<ProcessKey> =
            diff.exited.iter().filter_map(|p| p.key()).collect();
        for (old_key, old_proc) in self.active.drain() {
            if !next_active.contains_key(&old_key) && !already_exited.contains(&old_key) {
                diff.exited.push(old_proc);
            }
        }

        self.active = next_active;
        self.by_pid = next_by_pid;
        self.last_access_denied = next_denied;
        diff
    }

    fn record_validated(
        &mut self,
        key: ProcessKey,
        proc_info: DiscoveredProcess,
        next_active: &mut HashMap<ProcessKey, DiscoveredProcess>,
        next_by_pid: &mut HashMap<u32, ProcessKey>,
        diff: &mut ProcessDiff,
    ) {
        if let Some(&prev_key) = self.by_pid.get(&key.pid) {
            if prev_key != key {
                // PID reuse: emit exit for the old process identity first, then creation for new.
                diff.pid_reuse_count += 1;
                if let Some(old_proc) = self.active.get(&prev_key) {
                    diff.exited.push(old_proc.clone());
                }
                diff.created.push(proc_info.clone());
            } else {
                diff.continuing.push(proc_info.clone());
            }
        } else {
            diff.created.push(proc_info.clone());
        }

        next_by_pid.insert(key.pid, key);
        next_active.insert(key, proc_info);
    }
}

/// Converts Windows FILETIME ticks (100ns intervals since 1601-01-01 UTC)
/// into a `SystemTime` and Unix timestamp in seconds.
pub fn filetime_ticks_to_system_time(ticks: u64) -> Option<SystemTime> {
    if ticks < WINDOWS_TO_UNIX_EPOCH_100NS {
        return None;
    }
    let unix_100ns = ticks - WINDOWS_TO_UNIX_EPOCH_100NS;
    let secs = unix_100ns / 10_000_000;
    let nanos = ((unix_100ns % 10_000_000) * 100) as u32;
    Some(UNIX_EPOCH + Duration::new(secs, nanos))
}

pub fn filetime_ticks_to_unix_secs(ticks: u64) -> Option<u64> {
    if ticks < WINDOWS_TO_UNIX_EPOCH_100NS {
        return None;
    }
    Some((ticks - WINDOWS_TO_UNIX_EPOCH_100NS) / 10_000_000)
}

/// Extracts the executable filename from either Windows (`\`) or POSIX (`/`) paths.
pub fn extract_executable_name(path: &Path) -> Option<String> {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    trimmed
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(target_os = "windows")]
pub use win32::WindowsProcessProvider;

#[cfg(target_os = "windows")]
mod win32 {
    use super::*;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER,
        FALSE, FILETIME, GetLastError, HANDLE,
    };
    use windows_sys::Win32::System::ProcessStatus::EnumProcesses;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    const STILL_ACTIVE_CODE: u32 = 259;

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is a valid non-null handle returned by `OpenProcess`.
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    /// Read-only Windows process discovery provider using `EnumProcesses`,
    /// `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)`, `QueryFullProcessImageNameW`,
    /// `GetProcessTimes`, and `GetExitCodeProcess`.
    #[derive(Debug, Default)]
    pub struct WindowsProcessProvider;

    impl WindowsProcessProvider {
        pub fn new() -> Self {
            Self
        }

        fn enumerate_pids() -> anyhow::Result<Vec<u32>> {
            let mut capacity = 1024usize;
            loop {
                let mut pids = vec![0u32; capacity];
                let byte_cap =
                    u32::try_from(pids.len() * std::mem::size_of::<u32>()).unwrap_or(u32::MAX);
                let mut bytes_returned = 0u32;
                // SAFETY: `pids` is writable for `byte_cap` bytes and `bytes_returned` is valid.
                let ok = unsafe { EnumProcesses(pids.as_mut_ptr(), byte_cap, &mut bytes_returned) };
                if ok == FALSE {
                    // SAFETY: `GetLastError` reads the calling thread's last-error code.
                    let err = unsafe { GetLastError() };
                    anyhow::bail!("EnumProcesses failed with Win32 error {err}");
                }
                let count = (bytes_returned as usize) / std::mem::size_of::<u32>();
                if count < capacity || capacity >= 65_536 {
                    pids.truncate(count);
                    return Ok(pids);
                }
                capacity *= 2;
            }
        }

        fn open_query_limited(pid: u32) -> Result<OwnedHandle, u32> {
            // SAFETY: `OpenProcess` is called with read-only `PROCESS_QUERY_LIMITED_INFORMATION`.
            let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
            if handle.is_null() {
                // SAFETY: `GetLastError` reads the calling thread's last-error code.
                Err(unsafe { GetLastError() })
            } else {
                Ok(OwnedHandle(handle))
            }
        }

        fn query_image_path(handle: HANDLE) -> Result<PathBuf, u32> {
            let mut capacity = 512usize;
            loop {
                let mut buf = vec![0u16; capacity];
                let mut size = u32::try_from(buf.len()).unwrap_or(u32::MAX);
                // SAFETY: `handle` is valid and `buf` has `size` UTF-16 code units.
                let ok =
                    unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
                if ok != FALSE {
                    let len = size as usize;
                    return Ok(PathBuf::from(OsString::from_wide(&buf[..len])));
                }
                // SAFETY: `GetLastError` reads the calling thread's last-error code.
                let err = unsafe { GetLastError() };
                if err == ERROR_INSUFFICIENT_BUFFER && capacity < 32_768 {
                    capacity *= 2;
                    continue;
                }
                return Err(err);
            }
        }

        fn query_start_time_ticks(handle: HANDLE) -> Result<u64, u32> {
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
            // SAFETY: `handle` is valid and all four FILETIME out-pointers are valid.
            let ok = unsafe {
                GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
            };
            if ok == FALSE {
                // SAFETY: `GetLastError` reads the calling thread's last-error code.
                return Err(unsafe { GetLastError() });
            }
            let ticks = ((creation.dwHighDateTime as u64) << 32) | (creation.dwLowDateTime as u64);
            Ok(ticks)
        }

        fn is_still_active(handle: HANDLE) -> Result<bool, u32> {
            let mut code = 0u32;
            // SAFETY: `handle` is valid and `code` is writable.
            let ok = unsafe { GetExitCodeProcess(handle, &mut code) };
            if ok == FALSE {
                // SAFETY: `GetLastError` reads the calling thread's last-error code.
                return Err(unsafe { GetLastError() });
            }
            Ok(code == STILL_ACTIVE_CODE)
        }

        fn inspect_pid(pid: u32) -> DiscoveredProcess {
            if pid == 0 {
                return DiscoveredProcess {
                    identity: ProcessIdentity {
                        pid,
                        start_time_ticks: None,
                        start_time_unix_secs: None,
                        executable_name: None,
                        executable_path: None,
                    },
                    access: ProcessAccessStatus::AccessDenied {
                        error_code: ERROR_ACCESS_DENIED,
                        detail: "System Idle Process (PID 0) cannot be opened".to_owned(),
                    },
                };
            }

            let handle = match Self::open_query_limited(pid) {
                Ok(h) => h,
                Err(code) if code == ERROR_ACCESS_DENIED => {
                    return DiscoveredProcess {
                        identity: ProcessIdentity {
                            pid,
                            start_time_ticks: None,
                            start_time_unix_secs: None,
                            executable_name: None,
                            executable_path: None,
                        },
                        access: ProcessAccessStatus::AccessDenied {
                            error_code: code,
                            detail: format!("OpenProcess denied for PID {pid}"),
                        },
                    };
                }
                Err(code) if code == ERROR_INVALID_PARAMETER => {
                    return DiscoveredProcess {
                        identity: ProcessIdentity {
                            pid,
                            start_time_ticks: None,
                            start_time_unix_secs: None,
                            executable_name: None,
                            executable_path: None,
                        },
                        access: ProcessAccessStatus::Exited,
                    };
                }
                Err(code) => {
                    return DiscoveredProcess {
                        identity: ProcessIdentity {
                            pid,
                            start_time_ticks: None,
                            start_time_unix_secs: None,
                            executable_name: None,
                            executable_path: None,
                        },
                        access: ProcessAccessStatus::Error {
                            error_code: code,
                            detail: format!("OpenProcess failed for PID {pid} with code {code}"),
                        },
                    };
                }
            };

            if let Ok(false) = Self::is_still_active(handle.0) {
                return DiscoveredProcess {
                    identity: ProcessIdentity {
                        pid,
                        start_time_ticks: None,
                        start_time_unix_secs: None,
                        executable_name: None,
                        executable_path: None,
                    },
                    access: ProcessAccessStatus::Exited,
                };
            }

            let start_time_ticks = Self::query_start_time_ticks(handle.0)
                .ok()
                .filter(|&t| t > 0);
            let start_time_unix_secs = start_time_ticks.and_then(filetime_ticks_to_unix_secs);

            match Self::query_image_path(handle.0) {
                Ok(path) => {
                    let executable_name = extract_executable_name(&path);
                    DiscoveredProcess {
                        identity: ProcessIdentity {
                            pid,
                            start_time_ticks,
                            start_time_unix_secs,
                            executable_name,
                            executable_path: Some(path),
                        },
                        access: ProcessAccessStatus::Accessible,
                    }
                }
                Err(code) if code == ERROR_ACCESS_DENIED => DiscoveredProcess {
                    identity: ProcessIdentity {
                        pid,
                        start_time_ticks,
                        start_time_unix_secs,
                        executable_name: None,
                        executable_path: None,
                    },
                    access: ProcessAccessStatus::AccessDenied {
                        error_code: code,
                        detail: format!("QueryFullProcessImageNameW denied for PID {pid}"),
                    },
                },
                Err(code) => DiscoveredProcess {
                    identity: ProcessIdentity {
                        pid,
                        start_time_ticks,
                        start_time_unix_secs,
                        executable_name: None,
                        executable_path: None,
                    },
                    access: ProcessAccessStatus::Error {
                        error_code: code,
                        detail: format!(
                            "QueryFullProcessImageNameW failed for PID {pid} with code {code}"
                        ),
                    },
                },
            }
        }
    }

    impl ProcessDiscoveryProvider for WindowsProcessProvider {
        fn snapshot(&mut self) -> anyhow::Result<Vec<DiscoveredProcess>> {
            let pids = Self::enumerate_pids()?;
            let mut seen = HashSet::with_capacity(pids.len());
            let mut results = Vec::with_capacity(pids.len());
            for pid in pids {
                if seen.insert(pid) {
                    results.push(Self::inspect_pid(pid));
                }
            }
            Ok(results)
        }

        fn probe_liveness(&mut self, key: &ProcessKey) -> ProcessLiveness {
            if key.pid == 0 {
                return ProcessLiveness::AccessDenied;
            }
            let handle = match Self::open_query_limited(key.pid) {
                Ok(h) => h,
                Err(code) if code == ERROR_ACCESS_DENIED => return ProcessLiveness::AccessDenied,
                Err(_) => return ProcessLiveness::ExitedOrReused,
            };
            match Self::is_still_active(handle.0) {
                Ok(true) => {}
                Ok(false) => return ProcessLiveness::ExitedOrReused,
                Err(code) if code == ERROR_ACCESS_DENIED => return ProcessLiveness::AccessDenied,
                Err(_) => return ProcessLiveness::ExitedOrReused,
            }
            match Self::query_start_time_ticks(handle.0) {
                Ok(ticks) if ticks == key.start_time_ticks => ProcessLiveness::Alive,
                Ok(_) => ProcessLiveness::ExitedOrReused,
                Err(code) if code == ERROR_ACCESS_DENIED => ProcessLiveness::AccessDenied,
                Err(_) => ProcessLiveness::ExitedOrReused,
            }
        }
    }
}

/// Deterministic mock provider for unit and integration tests.
#[cfg(test)]
#[derive(Debug, Default)]
pub struct MockProcessProvider {
    snapshots: std::collections::VecDeque<Vec<DiscoveredProcess>>,
    current: Vec<DiscoveredProcess>,
}

#[cfg(test)]
impl MockProcessProvider {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push_snapshot(&mut self, processes: Vec<DiscoveredProcess>) {
        self.snapshots.push_back(processes);
    }

    pub fn set_current(&mut self, processes: Vec<DiscoveredProcess>) {
        self.current = processes;
    }

    pub fn accessible(
        pid: u32,
        start_time_ticks: u64,
        path: impl AsRef<Path>,
    ) -> DiscoveredProcess {
        let path_buf = path.as_ref().to_path_buf();
        let executable_name = extract_executable_name(&path_buf);
        DiscoveredProcess {
            identity: ProcessIdentity {
                pid,
                start_time_ticks: Some(start_time_ticks),
                start_time_unix_secs: filetime_ticks_to_unix_secs(start_time_ticks),
                executable_name,
                executable_path: Some(path_buf),
            },
            access: ProcessAccessStatus::Accessible,
        }
    }

    pub fn access_denied(pid: u32) -> DiscoveredProcess {
        DiscoveredProcess {
            identity: ProcessIdentity {
                pid,
                start_time_ticks: None,
                start_time_unix_secs: None,
                executable_name: None,
                executable_path: None,
            },
            access: ProcessAccessStatus::AccessDenied {
                error_code: 5,
                detail: format!("mock access denied for PID {pid}"),
            },
        }
    }
}

#[cfg(test)]
impl ProcessDiscoveryProvider for MockProcessProvider {
    fn snapshot(&mut self) -> anyhow::Result<Vec<DiscoveredProcess>> {
        if let Some(next) = self.snapshots.pop_front() {
            self.current = next;
        }
        Ok(self.current.clone())
    }

    fn probe_liveness(&mut self, key: &ProcessKey) -> ProcessLiveness {
        for proc_info in &self.current {
            if proc_info.identity.pid == key.pid {
                if let ProcessAccessStatus::AccessDenied { .. } = proc_info.access {
                    return ProcessLiveness::AccessDenied;
                }
                if proc_info.identity.start_time_ticks == Some(key.start_time_ticks) {
                    return ProcessLiveness::Alive;
                }
                return ProcessLiveness::ExitedOrReused;
            }
        }
        ProcessLiveness::ExitedOrReused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_process_creation_exit_and_pid_reuse() {
        let mut tracker = ProcessTracker::new();
        let t1 = 133_800_000_000_000_000u64;
        let t2 = t1 + 50_000_000;

        // 1. Creation
        let diff1 = tracker.update(vec![MockProcessProvider::accessible(
            4200,
            t1,
            r"C:\Games\Sample\Game.exe",
        )]);
        assert_eq!(diff1.created.len(), 1);
        assert_eq!(diff1.exited.len(), 0);
        assert_eq!(diff1.pid_reuse_count, 0);

        // 2. PID reuse: same PID 4200, different start_time_ticks
        let diff2 = tracker.update(vec![MockProcessProvider::accessible(
            4200,
            t2,
            r"C:\Windows\System32\notepad.exe",
        )]);
        assert_eq!(diff2.pid_reuse_count, 1);
        assert_eq!(diff2.exited.len(), 1);
        assert_eq!(diff2.exited[0].identity.start_time_ticks, Some(t1));
        assert_eq!(diff2.created.len(), 1);
        assert_eq!(diff2.created[0].identity.start_time_ticks, Some(t2));

        // 3. Process exit
        let diff3 = tracker.update(vec![]);
        assert_eq!(diff3.exited.len(), 1);
        assert_eq!(diff3.exited[0].identity.pid, 4200);
        assert!(tracker.active_processes().is_empty());
    }

    #[test]
    fn handles_access_denied_processes_without_fabricating_identity() {
        let mut tracker = ProcessTracker::new();
        let diff = tracker.update(vec![
            MockProcessProvider::access_denied(4),
            MockProcessProvider::accessible(
                9001,
                133_800_000_000_000_000,
                r"C:\Games\Alpha\Alpha.exe",
            ),
        ]);
        assert_eq!(diff.access_denied_count, 1);
        assert_eq!(diff.created.len(), 1);
        assert_eq!(tracker.access_denied_processes().len(), 1);
        assert_eq!(
            tracker.access_denied_processes()[0]
                .identity
                .executable_path,
            None
        );
        assert_eq!(
            tracker.access_denied_processes()[0]
                .identity
                .executable_name,
            None
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_provider_discovers_current_process_and_guards_pid_reuse() {
        let mut provider = WindowsProcessProvider::new();
        let snapshot = provider
            .snapshot()
            .expect("Windows process snapshot should succeed");
        let self_pid = std::process::id();
        let self_proc = snapshot
            .iter()
            .find(|p| p.identity.pid == self_pid)
            .expect("current test process must be present in snapshot");

        assert_eq!(self_proc.access, ProcessAccessStatus::Accessible);
        let exe = std::env::current_exe().expect("current_exe");
        assert!(self_proc.identity.executable_path.is_some());
        assert_eq!(
            self_proc.identity.executable_name.as_deref(),
            exe.file_name().and_then(|n| n.to_str())
        );

        let key = self_proc
            .key()
            .expect("current process must have a valid start_time_ticks");
        assert_eq!(provider.probe_liveness(&key), ProcessLiveness::Alive);

        let reused_key = ProcessKey {
            pid: key.pid,
            start_time_ticks: key.start_time_ticks.saturating_add(1),
        };
        assert_eq!(
            provider.probe_liveness(&reused_key),
            ProcessLiveness::ExitedOrReused
        );
    }
}
