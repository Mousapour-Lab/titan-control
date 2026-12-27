//! Adapter from the structured hardware collectors to the application's
//! [`crate::provider::HardwareProvider`] trait.
//!
//! Each collector keeps its own backend state (CPU time baselines, NVML
//! handle, WMI connections), so this provider is `&mut self` like the
//! baseline Windows provider it replaces. Collection never panics on
//! missing hardware: absent NVML, empty WMI results, and failed queries
//! surface as `Unavailable`/`Error` devices and readings.

use crate::{
    hardware_monitor::{
        board_bios::{BoardBiosBackend, BoardBiosCollector},
        cpu::{CpuBackend, CpuCollector},
        gpu::{GpuCollector, NvmlBackend},
        memory::{MemoryBackend, MemoryCollector},
        model::HardwareReport,
        storage::{StorageBackend, StorageCollector},
        validation::{SnapshotCache, StalenessPolicy},
    },
    provider::HardwareProvider,
    telemetry::TelemetrySnapshot,
};
use std::time::{Duration, SystemTime};

/// Readings older than this are marked `Stale` instead of being shown live.
const MAX_FRESH_AGE: Duration = Duration::from_secs(30);

pub struct HardwareMonitorProvider<C, G, M, B, S>
where
    C: CpuBackend,
    G: NvmlBackend,
    M: MemoryBackend,
    B: BoardBiosBackend,
    S: StorageBackend,
{
    cpu: CpuCollector<C>,
    gpu: GpuCollector<G>,
    memory: MemoryCollector<M>,
    board_bios: BoardBiosCollector<B>,
    storage: StorageCollector<S>,
    cache: SnapshotCache,
    staleness: StalenessPolicy,
}

impl<C, G, M, B, S> HardwareMonitorProvider<C, G, M, B, S>
where
    C: CpuBackend,
    G: NvmlBackend,
    M: MemoryBackend,
    B: BoardBiosBackend,
    S: StorageBackend,
{
    pub fn new(cpu: C, gpu: G, memory: M, board_bios: B, storage: S) -> Self {
        Self {
            cpu: CpuCollector::new(cpu),
            gpu: GpuCollector::new(gpu),
            memory: MemoryCollector::new(memory),
            board_bios: BoardBiosCollector::new(board_bios),
            storage: StorageCollector::new(storage),
            cache: SnapshotCache::new(),
            staleness: StalenessPolicy::new(MAX_FRESH_AGE),
        }
    }

    pub fn collect_report(&mut self, sampled_at: SystemTime) -> HardwareReport {
        let cpu = self.cpu.collect(sampled_at);
        let gpus = self.gpu.collect(sampled_at);
        let memory = self.memory.collect(sampled_at);
        let board_bios = self.board_bios.collect(sampled_at);
        let (storage_status, storage_devices, volumes_status, volumes) =
            self.storage.collect(sampled_at);

        HardwareReport {
            sampled_at,
            cpu,
            gpus,
            memory,
            board_bios,
            storage_status,
            storage_devices,
            volumes_status,
            volumes,
        }
    }
}

impl<C, G, M, B, S> HardwareProvider for HardwareMonitorProvider<C, G, M, B, S>
where
    C: CpuBackend,
    G: NvmlBackend,
    M: MemoryBackend,
    B: BoardBiosBackend,
    S: StorageBackend,
{
    fn collect(&mut self, sampled_at: SystemTime) -> TelemetrySnapshot {
        // `catch_unwind` at the provider boundary: a faulty vendor/WMI call
        // must degrade to an honest snapshot (or the explicitly-stale cache),
        // never take down the sampling thread or the UI.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.collect_report(sampled_at)
        }));

        match result {
            Ok(report) => {
                let snapshot = self.staleness.apply_to_snapshot(
                    report.into_telemetry_snapshot(),
                    sampled_at,
                    "sample delayed",
                );
                self.cache.update(snapshot.clone());
                snapshot
            }
            Err(_) => self
                .cache
                .stale_fallback("hardware collection failed; showing last good snapshot")
                .unwrap_or_else(|| TelemetrySnapshot {
                    sampled_at,
                    devices: Vec::new(),
                    readings: Vec::new(),
                    summary:
                        "Unavailable · hardware collection failed before any snapshot was produced."
                            .to_owned(),
                }),
        }
    }
}

/// Windows provider composed of the documented read-only backends
/// (NVML, WMI, Win32 counters, firmware APIs). No writes, no drivers,
/// no fan/GPU/power control of any kind.
#[cfg(target_os = "windows")]
pub struct WindowsHardwareMonitorProvider {
    inner: HardwareMonitorProvider<
        crate::hardware_monitor::cpu::WindowsCpuBackend,
        crate::hardware_monitor::gpu::WindowsNvmlBackend,
        crate::hardware_monitor::memory::WindowsMemoryBackend,
        crate::hardware_monitor::board_bios::WindowsBoardBiosBackend,
        crate::hardware_monitor::storage::WindowsStorageBackend,
    >,
}

#[cfg(target_os = "windows")]
impl WindowsHardwareMonitorProvider {
    pub fn new() -> Self {
        Self {
            inner: HardwareMonitorProvider::new(
                crate::hardware_monitor::cpu::WindowsCpuBackend::new(),
                crate::hardware_monitor::gpu::WindowsNvmlBackend::new(),
                crate::hardware_monitor::memory::WindowsMemoryBackend::new(),
                crate::hardware_monitor::board_bios::WindowsBoardBiosBackend::new(),
                crate::hardware_monitor::storage::WindowsStorageBackend::new(),
            ),
        }
    }

    pub fn collect_report(&mut self, sampled_at: SystemTime) -> HardwareReport {
        self.inner.collect_report(sampled_at)
    }
}

#[cfg(target_os = "windows")]
impl Default for WindowsHardwareMonitorProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "windows")]
impl HardwareProvider for WindowsHardwareMonitorProvider {
    fn collect(&mut self, sampled_at: SystemTime) -> TelemetrySnapshot {
        self.inner.collect(sampled_at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        hardware_monitor::{
            board_bios::RawBoardBiosSample,
            cpu::{CpuDynamicSample, CpuStaticInfo},
            gpu::{NvmlValue, RawNvmlDeviceSample},
            memory::{RawCommitMemory, RawMemorySample, RawPhysicalMemory},
            model::{FirmwareMode, FirmwareStatus},
            storage::{RawStorageDevice, RawVolume},
        },
        telemetry::{DeviceStatus, ReadingStatus},
    };

    struct StubCpu;
    impl CpuBackend for StubCpu {
        fn static_info(&mut self) -> CpuStaticInfo {
            CpuStaticInfo {
                model: Some("Test CPU".to_owned()),
                manufacturer: Some("TestVendor".to_owned()),
                physical_cores: Some(8),
                logical_processors: Some(16),
                max_clock_mhz: Some(5000),
            }
        }
        fn sample_dynamic(&mut self) -> CpuDynamicSample {
            CpuDynamicSample {
                system_times: Ok((100, 200, 100)),
                current_clock_mhz: Some(4000),
            }
        }
    }

    struct StubNvml;
    impl NvmlBackend for StubNvml {
        fn init_status(&self) -> Result<(), String> {
            Err("nvml.dll was not found".to_owned())
        }
        fn driver_version(&self) -> Result<String, String> {
            Err("not initialized".to_owned())
        }
        fn device_count(&self) -> Result<u32, String> {
            Ok(0)
        }
        fn query_device(&self, _index: u32) -> Result<RawNvmlDeviceSample, String> {
            unreachable!("device_count is 0 when NVML is unavailable")
        }
    }

    struct StubMemory;
    impl MemoryBackend for StubMemory {
        fn sample(&mut self) -> RawMemorySample {
            RawMemorySample {
                physical: Ok(RawPhysicalMemory {
                    total_bytes: 16 * 1024 * 1024 * 1024,
                    available_bytes: 8 * 1024 * 1024 * 1024,
                }),
                commit: Ok(RawCommitMemory {
                    page_size: 4096,
                    commit_total_pages: 1000,
                    commit_limit_pages: 2000,
                }),
                process_working_set: Ok(50 * 1024 * 1024),
            }
        }
    }

    struct StubBoard;
    impl BoardBiosBackend for StubBoard {
        fn sample(&mut self) -> RawBoardBiosSample {
            RawBoardBiosSample {
                board_manufacturer: Some("Gigabyte".to_owned()),
                board_model: Some("Z790 Aorus Elite".to_owned()),
                bios_version: Some("F20".to_owned()),
                bios_date: Some("2024-05-01".to_owned()),
                firmware_mode: FirmwareMode::Uefi,
                secure_boot: FirmwareStatus::Enabled(None),
                tpm: FirmwareStatus::Unavailable("query failed".to_owned()),
            }
        }
    }

    struct StubStorage;
    impl StorageBackend for StubStorage {
        fn physical_devices(&mut self) -> Result<Vec<RawStorageDevice>, String> {
            Ok(vec![RawStorageDevice {
                device_id: None,
                model: Some("Test NVMe".to_owned()),
                manufacturer: None,
                interface_type: Some("NVMe".to_owned()),
                capacity_bytes: Some(1_000_000_000_000),
            }])
        }
        fn volumes(&mut self) -> Result<Vec<RawVolume>, String> {
            Ok(vec![RawVolume {
                mount_point: "C:".to_owned(),
                label: None,
                file_system: Some("NTFS".to_owned()),
                total_bytes: Some(1_000_000_000_000),
                free_bytes: Some(500_000_000_000),
            }])
        }
    }

    #[test]
    fn composed_provider_produces_baseline_compatible_snapshot_without_nvml() {
        let mut provider =
            HardwareMonitorProvider::new(StubCpu, StubNvml, StubMemory, StubBoard, StubStorage);
        let snapshot = provider.collect(SystemTime::UNIX_EPOCH);

        // Baseline sensor IDs the UI looks up directly.
        let cpu = snapshot.reading("cpu.utilization").expect("cpu reading");
        assert!(matches!(cpu.status, ReadingStatus::Unavailable(_))); // first sample = baseline
        let mem = snapshot
            .reading("memory.physical_used")
            .expect("memory reading");
        assert_eq!(mem.value, Some((8_u64 * 1024 * 1024 * 1024) as f64));
        assert_eq!(mem.status, ReadingStatus::Valid);

        // NVML absent -> honest Unavailable GPU, never a crash or fake live date.
        let gpu = snapshot
            .readings
            .iter()
            .find(|r| r.display_name == "GPU core temperature")
            .expect("gpu temperature reading");
        assert_eq!(gpu.value, None);
        assert!(matches!(gpu.status, ReadingStatus::Unavailable(_)));

        // Baseline-preserved Unsupported readings.
        for sensor_id in [
            "cpu.temperature",
            "memory.temperature",
            "motherboard.temperature",
        ] {
            let reading = snapshot
                .reading(sensor_id)
                .unwrap_or_else(|| panic!("missing {sensor_id}"));
            assert!(
                matches!(reading.status, ReadingStatus::Unsupported(_)),
                "{sensor_id} must be Unsupported, got {:?}",
                reading.status
            );
        }

        // Board identity uses the baseline device ID.
        assert!(
            snapshot
                .devices
                .iter()
                .any(|d| d.id == "motherboard:system")
        );
        assert!(snapshot.devices.iter().any(|d| d.id == "bios:system"));

        // Volume appears as its own storage-class device.
        assert!(
            snapshot
                .devices
                .iter()
                .any(|d| d.id == "volume:C:" && d.status == DeviceStatus::Available)
        );

        let _ = NvmlValue::<u32>::Ok(0); // keep import exercised on all targets
    }
}
