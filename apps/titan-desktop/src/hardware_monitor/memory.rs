//! System physical memory, commit charge, and process working-set monitoring.

use crate::{
    hardware_monitor::{model::MemorySnapshot, validation::validate_reading},
    telemetry::{DeviceStatus, SensorReading, Unit},
};
use std::time::SystemTime;

pub const MEMORY_DEVICE_ID: &str = "memory:system";
const MEMORY_SOURCE: &str = "Windows GlobalMemoryStatusEx";
const COMMIT_SOURCE: &str = "Windows GetPerformanceInfo";
const PROCESS_SOURCE: &str = "Windows GetProcessMemoryInfo";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPhysicalMemory {
    pub total_bytes: u64,
    pub available_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCommitMemory {
    pub page_size: u64,
    pub commit_total_pages: u64,
    pub commit_limit_pages: u64,
}

#[derive(Debug, Clone)]
pub struct RawMemorySample {
    pub physical: Result<RawPhysicalMemory, String>,
    pub commit: Result<RawCommitMemory, String>,
    pub process_working_set: Result<u64, String>,
}

pub trait MemoryBackend: Send {
    fn sample(&mut self) -> RawMemorySample;
}

pub struct MemoryCollector<B: MemoryBackend> {
    backend: B,
}

impl<B: MemoryBackend> MemoryCollector<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn collect(&mut self, sampled_at: SystemTime) -> MemorySnapshot {
        build_memory_snapshot(self.backend.sample(), sampled_at)
    }
}

pub fn build_memory_snapshot(sample: RawMemorySample, sampled_at: SystemTime) -> MemorySnapshot {
    let mut status = DeviceStatus::Available;

    let (total_bytes, available_bytes, used_bytes, used_percent) = match sample.physical {
        Ok(phys) if phys.total_bytes == 0 => {
            let reason = "Windows reported zero total physical memory".to_owned();
            status = DeviceStatus::Error(reason.clone());
            (
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_total",
                    "Physical memory total",
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                    reason.clone(),
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_available",
                    "Physical memory available",
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                    reason.clone(),
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_used",
                    "Physical memory used",
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                    reason.clone(),
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_percent",
                    "Physical memory utilization",
                    Unit::Percent,
                    MEMORY_SOURCE,
                    sampled_at,
                    reason,
                ),
            )
        }
        Ok(phys) if phys.available_bytes > phys.total_bytes => {
            let reason = "invalid Windows memory counters: available physical memory exceeds total"
                .to_owned();
            status = DeviceStatus::Error(reason.clone());
            (
                validate_reading(
                    MEMORY_DEVICE_ID,
                    "memory.physical_total",
                    "Physical memory total",
                    phys.total_bytes as f64,
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_available",
                    "Physical memory available",
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                    reason.clone(),
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_used",
                    "Physical memory used",
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                    reason.clone(),
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_percent",
                    "Physical memory utilization",
                    Unit::Percent,
                    MEMORY_SOURCE,
                    sampled_at,
                    reason,
                ),
            )
        }
        Ok(phys) => {
            let used = phys.total_bytes - phys.available_bytes;
            let pct = (used as f64 * 100.0) / (phys.total_bytes as f64);
            (
                validate_reading(
                    MEMORY_DEVICE_ID,
                    "memory.physical_total",
                    "Physical memory total",
                    phys.total_bytes as f64,
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                ),
                validate_reading(
                    MEMORY_DEVICE_ID,
                    "memory.physical_available",
                    "Physical memory available",
                    phys.available_bytes as f64,
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                ),
                validate_reading(
                    MEMORY_DEVICE_ID,
                    "memory.physical_used",
                    "Physical memory used",
                    used as f64,
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                ),
                validate_reading(
                    MEMORY_DEVICE_ID,
                    "memory.physical_percent",
                    "Physical memory utilization",
                    pct,
                    Unit::Percent,
                    MEMORY_SOURCE,
                    sampled_at,
                ),
            )
        }
        Err(err) => {
            status = DeviceStatus::Error(err.clone());
            (
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_total",
                    "Physical memory total",
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                    err.clone(),
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_available",
                    "Physical memory available",
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                    err.clone(),
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_used",
                    "Physical memory used",
                    Unit::Bytes,
                    MEMORY_SOURCE,
                    sampled_at,
                    err.clone(),
                ),
                SensorReading::error(
                    MEMORY_DEVICE_ID,
                    "memory.physical_percent",
                    "Physical memory utilization",
                    Unit::Percent,
                    MEMORY_SOURCE,
                    sampled_at,
                    err,
                ),
            )
        }
    };

    let (commit_used_bytes, commit_limit_bytes, commit_available_bytes) = match sample.commit {
        Ok(c) if c.page_size == 0 || c.commit_total_pages > c.commit_limit_pages => {
            let err = "invalid page size or commit counters from Windows".to_owned();
            if status == DeviceStatus::Available {
                status = DeviceStatus::Error(err.clone());
            }
            commit_errors(&err, sampled_at)
        }
        Ok(c) => {
            let used = c.commit_total_pages.checked_mul(c.page_size);
            let limit = c.commit_limit_pages.checked_mul(c.page_size);
            let avail = (c.commit_limit_pages - c.commit_total_pages).checked_mul(c.page_size);
            match (used, limit, avail) {
                (Some(u), Some(l), Some(a)) => (
                    validate_reading(
                        MEMORY_DEVICE_ID,
                        "memory.commit_used",
                        "System commit charge",
                        u as f64,
                        Unit::Bytes,
                        COMMIT_SOURCE,
                        sampled_at,
                    ),
                    validate_reading(
                        MEMORY_DEVICE_ID,
                        "memory.commit_limit",
                        "System commit limit",
                        l as f64,
                        Unit::Bytes,
                        COMMIT_SOURCE,
                        sampled_at,
                    ),
                    validate_reading(
                        MEMORY_DEVICE_ID,
                        "memory.commit_available",
                        "Available system commit",
                        a as f64,
                        Unit::Bytes,
                        COMMIT_SOURCE,
                        sampled_at,
                    ),
                ),
                _ => {
                    let err = "commit byte calculation overflowed u64".to_owned();
                    if status == DeviceStatus::Available {
                        status = DeviceStatus::Error(err.clone());
                    }
                    commit_errors(&err, sampled_at)
                }
            }
        }
        Err(err) => {
            if status == DeviceStatus::Available {
                status = DeviceStatus::Error(err.clone());
            }
            commit_errors(&err, sampled_at)
        }
    };

    let process_working_set_bytes = match sample.process_working_set {
        Ok(ws) => validate_reading(
            "process:titan",
            "process.working_set",
            "TITAN process working set",
            ws as f64,
            Unit::Bytes,
            PROCESS_SOURCE,
            sampled_at,
        ),
        Err(err) => SensorReading::error(
            "process:titan",
            "process.working_set",
            "TITAN process working set",
            Unit::Bytes,
            PROCESS_SOURCE,
            sampled_at,
            err,
        ),
    };

    MemorySnapshot {
        device_id: MEMORY_DEVICE_ID.to_owned(),
        status,
        total_bytes,
        used_bytes,
        available_bytes,
        used_percent,
        commit_used_bytes,
        commit_limit_bytes,
        commit_available_bytes,
        process_working_set_bytes,
    }
}

fn commit_errors(
    reason: &str,
    sampled_at: SystemTime,
) -> (SensorReading, SensorReading, SensorReading) {
    (
        SensorReading::error(
            MEMORY_DEVICE_ID,
            "memory.commit_used",
            "System commit charge",
            Unit::Bytes,
            COMMIT_SOURCE,
            sampled_at,
            reason,
        ),
        SensorReading::error(
            MEMORY_DEVICE_ID,
            "memory.commit_limit",
            "System commit limit",
            Unit::Bytes,
            COMMIT_SOURCE,
            sampled_at,
            reason,
        ),
        SensorReading::error(
            MEMORY_DEVICE_ID,
            "memory.commit_available",
            "Available system commit",
            Unit::Bytes,
            COMMIT_SOURCE,
            sampled_at,
            reason,
        ),
    )
}

#[cfg(target_os = "windows")]
pub struct WindowsMemoryBackend;

#[cfg(target_os = "windows")]
impl WindowsMemoryBackend {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(target_os = "windows")]
impl Default for WindowsMemoryBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "windows")]
impl MemoryBackend for WindowsMemoryBackend {
    fn sample(&mut self) -> RawMemorySample {
        use windows_sys::Win32::{
            Foundation::GetLastError,
            System::{
                ProcessStatus::{
                    GetPerformanceInfo, GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
                    PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
                },
                SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
                Threading::GetCurrentProcess,
            },
        };

        let mut mem = unsafe { std::mem::zeroed::<MEMORYSTATUSEX>() };
        mem.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: `mem` is zeroed and `dwLength` is initialized as required by Win32.
        let physical = if unsafe { GlobalMemoryStatusEx(&mut mem) } == 0 {
            Err(format!(
                "GlobalMemoryStatusEx failed with Win32 error {}",
                unsafe { GetLastError() }
            ))
        } else {
            Ok(RawPhysicalMemory {
                total_bytes: mem.ullTotalPhys,
                available_bytes: mem.ullAvailPhys,
            })
        };

        let mut perf = unsafe { std::mem::zeroed::<PERFORMANCE_INFORMATION>() };
        perf.cb = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
        let perf_size = perf.cb;
        // SAFETY: `perf` is zeroed and `cb` is set as required by Win32.
        let commit = if unsafe { GetPerformanceInfo(&mut perf, perf_size) } == 0 {
            Err(format!(
                "GetPerformanceInfo failed with Win32 error {}",
                unsafe { GetLastError() }
            ))
        } else {
            Ok(RawCommitMemory {
                page_size: perf.PageSize as u64,
                commit_total_pages: perf.CommitTotal as u64,
                commit_limit_pages: perf.CommitLimit as u64,
            })
        };

        // SAFETY: `GetCurrentProcess` returns the pseudo-handle for the current process.
        let process = unsafe { GetCurrentProcess() };
        let mut proc_mem = unsafe { std::mem::zeroed::<PROCESS_MEMORY_COUNTERS_EX>() };
        proc_mem.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        let proc_mem_size = proc_mem.cb;
        // SAFETY: `PROCESS_MEMORY_COUNTERS_EX` begins with `PROCESS_MEMORY_COUNTERS`.
        let proc_ok = unsafe {
            GetProcessMemoryInfo(
                process,
                &mut proc_mem as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
                proc_mem_size,
            )
        };
        let process_working_set = if proc_ok == 0 {
            Err(format!(
                "GetProcessMemoryInfo failed with Win32 error {}",
                unsafe { GetLastError() }
            ))
        } else {
            Ok(proc_mem.WorkingSetSize as u64)
        };

        RawMemorySample {
            physical,
            commit,
            process_working_set,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::ReadingStatus;

    #[test]
    fn computes_ram_used_and_percentage_accurately() {
        let gib = 1024_u64 * 1024 * 1024;
        let snap = build_memory_snapshot(
            RawMemorySample {
                physical: Ok(RawPhysicalMemory {
                    total_bytes: 32 * gib,
                    available_bytes: 20 * gib,
                }),
                commit: Ok(RawCommitMemory {
                    page_size: 4096,
                    commit_total_pages: 4_000_000,
                    commit_limit_pages: 10_000_000,
                }),
                process_working_set: Ok(64 * 1024 * 1024),
            },
            SystemTime::UNIX_EPOCH,
        );

        assert_eq!(snap.status, DeviceStatus::Available);
        assert_eq!(snap.total_bytes.value, Some((32 * gib) as f64));
        assert_eq!(snap.available_bytes.value, Some((20 * gib) as f64));
        assert_eq!(snap.used_bytes.value, Some((12 * gib) as f64));
        assert!((snap.used_percent.value.unwrap() - 37.5).abs() < 1e-6);
        assert_eq!(
            snap.commit_available_bytes.value,
            Some((6_000_000_u64 * 4096) as f64)
        );
    }

    #[test]
    fn rejects_available_greater_than_total_ram() {
        let snap = build_memory_snapshot(
            RawMemorySample {
                physical: Ok(RawPhysicalMemory {
                    total_bytes: 1000,
                    available_bytes: 2000,
                }),
                commit: Ok(RawCommitMemory {
                    page_size: 4096,
                    commit_total_pages: 10,
                    commit_limit_pages: 20,
                }),
                process_working_set: Ok(100),
            },
            SystemTime::UNIX_EPOCH,
        );
        assert!(matches!(snap.status, DeviceStatus::Error(_)));
        assert!(matches!(snap.used_bytes.status, ReadingStatus::Error(_)));
        assert!(matches!(snap.used_percent.status, ReadingStatus::Error(_)));
    }
}
