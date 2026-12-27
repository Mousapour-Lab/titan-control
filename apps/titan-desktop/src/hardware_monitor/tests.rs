//! Cross-collector integration tests for the hardware monitoring subsystem.

use crate::{
    hardware_monitor::model::{
        BoardBiosSnapshot, CpuSnapshot, FirmwareMode, FirmwareStatus, GpuSnapshot, HardwareReport,
        MemorySnapshot, StorageDeviceSnapshot, VolumeSnapshot,
    },
    telemetry::{DeviceStatus, ReadingStatus, SensorReading, Unit},
};
use std::time::{Duration, SystemTime};

const T0_OFFSET: u64 = 1_700_000_000;

fn t0() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(T0_OFFSET)
}

fn sample_report() -> HardwareReport {
    let at = t0();
    HardwareReport {
        sampled_at: at,
        cpu: CpuSnapshot {
            device_id: "cpu:system".to_owned(),
            status: DeviceStatus::Available,
            model: Some("Intel Core i5-13600K".to_owned()),
            manufacturer: Some("GenuineIntel".to_owned()),
            physical_cores: Some(14),
            logical_processors: Some(20),
            max_clock_mhz: Some(5100),
            utilization_percent: SensorReading::valid(
                "cpu:system",
                "cpu.utilization",
                "System CPU time busy",
                33.0,
                Unit::Percent,
                "Windows GetSystemTimes",
                at,
            ),
            frequency_mhz: SensorReading::valid(
                "cpu:system",
                "cpu.frequency",
                "CPU current clock",
                4200.0,
                Unit::Megahertz,
                "Windows WMI Win32_Processor",
                at,
            ),
            temperature_celsius: SensorReading::unsupported(
                "cpu:system",
                "cpu.temperature",
                "CPU temperature",
                Unit::Celsius,
                "no verified CPU temperature provider",
                at,
                "not exposed",
            ),
            power_watts: SensorReading::unsupported(
                "cpu:system",
                "cpu.power",
                "CPU package power",
                Unit::Watts,
                "no verified CPU power provider",
                at,
                "not exposed",
            ),
        },
        gpus: vec![GpuSnapshot {
            device_id: "gpu:GPU-TEST".to_owned(),
            status: DeviceStatus::Available,
            model: "NVIDIA GeForce RTX 4070 SUPER".to_owned(),
            driver_version: Some("566.14".to_owned()),
            vram_total_bytes: SensorReading::valid(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.memory_total",
                "GPU memory total",
                (12_u64 * 1024 * 1024 * 1024) as f64,
                Unit::Bytes,
                "NVIDIA NVML",
                at,
            ),
            vram_used_bytes: SensorReading::valid(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.memory_used",
                "GPU memory used",
                (3_u64 * 1024 * 1024 * 1024) as f64,
                Unit::Bytes,
                "NVIDIA NVML",
                at,
            ),
            gpu_utilization_percent: SensorReading::valid(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.utilization",
                "GPU utilization",
                0.0,
                Unit::Percent,
                "NVIDIA NVML",
                at,
            ),
            memory_utilization_percent: SensorReading::valid(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.memory_utilization",
                "GPU memory controller utilization",
                4.0,
                Unit::Percent,
                "NVIDIA NVML",
                at,
            ),
            temperature_celsius: SensorReading::validated(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.temperature",
                "GPU core temperature",
                0.0,
                Unit::Celsius,
                "NVIDIA NVML",
                at,
            ),
            core_clock_mhz: SensorReading::valid(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.clock",
                "GPU core clock",
                210.0,
                Unit::Megahertz,
                "NVIDIA NVML",
                at,
            ),
            power_watts: SensorReading::valid(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.power",
                "GPU power",
                18.5,
                Unit::Watts,
                "NVIDIA NVML",
                at,
            ),
            fan_speed_percent: SensorReading::valid(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.fan_percent",
                "GPU fan speed (%)",
                32.0,
                Unit::Percent,
                "NVIDIA NVML",
                at,
            ),
            fan_speed_rpm: SensorReading::unsupported(
                "gpu:GPU-TEST",
                "gpu:GPU-TEST.fan_rpm",
                "GPU fan speed",
                Unit::RevolutionsPerMinute,
                "NVIDIA NVML",
                at,
                "NVML reports fan speed as a percentage only",
            ),
        }],
        memory: MemorySnapshot {
            device_id: "memory:system".to_owned(),
            status: DeviceStatus::Available,
            total_bytes: SensorReading::valid(
                "memory:system",
                "memory.physical_total",
                "Physical memory total",
                (32_u64 * 1024 * 1024 * 1024) as f64,
                Unit::Bytes,
                "Windows GlobalMemoryStatusEx",
                at,
            ),
            used_bytes: SensorReading::valid(
                "memory:system",
                "memory.physical_used",
                "Physical memory used",
                (12_u64 * 1024 * 1024 * 1024) as f64,
                Unit::Bytes,
                "Windows GlobalMemoryStatusEx",
                at,
            ),
            available_bytes: SensorReading::valid(
                "memory:system",
                "memory.physical_available",
                "Physical memory available",
                (20_u64 * 1024 * 1024 * 1024) as f64,
                Unit::Bytes,
                "Windows GlobalMemoryStatusEx",
                at,
            ),
            used_percent: SensorReading::valid(
                "memory:system",
                "memory.physical_percent",
                "Physical memory utilization",
                37.5,
                Unit::Percent,
                "Windows GlobalMemoryStatusEx",
                at,
            ),
            commit_used_bytes: SensorReading::valid(
                "memory:system",
                "memory.commit_used",
                "System commit charge",
                1.0,
                Unit::Bytes,
                "Windows GetPerformanceInfo",
                at,
            ),
            commit_limit_bytes: SensorReading::valid(
                "memory:system",
                "memory.commit_limit",
                "System commit limit",
                2.0,
                Unit::Bytes,
                "Windows GetPerformanceInfo",
                at,
            ),
            commit_available_bytes: SensorReading::valid(
                "memory:system",
                "memory.commit_available",
                "Available system commit",
                1.0,
                Unit::Bytes,
                "Windows GetPerformanceInfo",
                at,
            ),
            process_working_set_bytes: SensorReading::valid(
                "process:titan",
                "process.working_set",
                "TITAN process working set",
                123.0,
                Unit::Bytes,
                "Windows GetProcessMemoryInfo",
                at,
            ),
        },
        board_bios: BoardBiosSnapshot {
            board_device_id: "motherboard:system".to_owned(),
            board_status: DeviceStatus::Available,
            board_manufacturer: Some("Gigabyte".to_owned()),
            board_model: Some("Z790 Aorus Elite AX".to_owned()),
            bios_device_id: "bios:system".to_owned(),
            bios_status: DeviceStatus::Available,
            bios_version: Some("F20".to_owned()),
            bios_date: Some("2024-05-01".to_owned()),
            firmware_mode: FirmwareMode::Uefi,
            secure_boot: FirmwareStatus::Enabled(None),
            tpm: FirmwareStatus::Unavailable("query failed".to_owned()),
        },
        storage_status: DeviceStatus::Available,
        storage_devices: vec![StorageDeviceSnapshot {
            device_id: "storage:0".to_owned(),
            status: DeviceStatus::Available,
            model: "WD Black SN850X".to_owned(),
            manufacturer: Some("WD".to_owned()),
            interface_type: Some("NVMe".to_owned()),
            capacity_bytes: SensorReading::valid(
                "storage:0",
                "storage:0.capacity",
                "Physical device capacity",
                2.0,
                Unit::Bytes,
                "Windows WMI Win32_DiskDrive inventory",
                at,
            ),
            temperature_celsius: SensorReading::unsupported(
                "storage:0",
                "storage:0.temperature",
                "Storage temperature",
                Unit::Celsius,
                "Windows WMI Win32_DiskDrive inventory",
                at,
                "not reported by identity query",
            ),
            health_note: "SMART not exposed".to_owned(),
        }],
        volumes_status: DeviceStatus::Available,
        volumes: vec![VolumeSnapshot {
            device_id: "volume:C:".to_owned(),
            mount_point: "C:".to_owned(),
            label: Some("System".to_owned()),
            file_system: Some("NTFS".to_owned()),
            total_bytes: SensorReading::valid(
                "volume:C:",
                "volume:C:.total",
                "Volume total capacity",
                100.0,
                Unit::Bytes,
                "Windows WMI Win32_LogicalDisk",
                at,
            ),
            free_bytes: SensorReading::valid(
                "volume:C:",
                "volume:C:.free",
                "Volume free space",
                25.0,
                Unit::Bytes,
                "Windows WMI Win32_LogicalDisk",
                at,
            ),
            used_bytes: SensorReading::valid(
                "volume:C:",
                "volume:C:.used",
                "Volume used space",
                75.0,
                Unit::Bytes,
                "Windows WMI Win32_LogicalDisk",
                at,
            ),
            used_percent: SensorReading::valid(
                "volume:C:",
                "volume:C:.used_percent",
                "Volume used (%)",
                75.0,
                Unit::Percent,
                "Windows WMI Win32_LogicalDisk",
                at,
            ),
        }],
    }
}

#[test]
fn report_conversion_preserves_baseline_sensor_ids_and_devices() {
    let snapshot = sample_report().into_telemetry_snapshot();

    // IDs the existing UI reads directly must survive conversion.
    for sensor_id in [
        "cpu.utilization",
        "cpu.temperature",
        "cpu.power",
        "memory.physical_total",
        "memory.physical_used",
        "memory.physical_available",
        "memory.commit_used",
        "process.working_set",
        "gpu:GPU-TEST.utilization",
        "gpu:GPU-TEST.temperature",
        "gpu:GPU-TEST.memory_used",
        "gpu:GPU-TEST.memory_total",
        "gpu:GPU-TEST.power",
        "gpu:GPU-TEST.clock",
        "gpu:GPU-TEST.fan_rpm",
        "storage:0.capacity",
        "storage:0.temperature",
        "volume:C:.used_percent",
    ] {
        assert!(
            snapshot.reading(sensor_id).is_some(),
            "missing baseline sensor {sensor_id}"
        );
    }

    // Baseline-preserved Unsupported readings added by the adapter.
    for sensor_id in [
        "memory.temperature",
        "motherboard.temperature",
        "motherboard.fan_rpm",
    ] {
        let reading = snapshot
            .reading(sensor_id)
            .unwrap_or_else(|| panic!("missing {sensor_id}"));
        assert!(matches!(reading.status, ReadingStatus::Unsupported(_)));
    }

    assert!(
        snapshot
            .devices
            .iter()
            .any(|d| d.id == "motherboard:system")
    );
    assert!(snapshot.devices.iter().any(|d| d.id == "bios:system"));
    assert!(snapshot.devices.iter().any(|d| d.id == "volume:C:"));

    // BIOS device name carries firmware mode + security states, and an
    // unavailable TPM is labelled Unavailable rather than guessed Enabled.
    let bios = snapshot
        .devices
        .iter()
        .find(|d| d.id == "bios:system")
        .expect("bios device");
    assert!(bios.name.contains("UEFI"), "{}", bios.name);
    assert!(bios.name.contains("Secure Boot: Enabled"), "{}", bios.name);
    assert!(bios.name.contains("TPM: Unavailable"), "{}", bios.name);

    // The 0.0 °C NVML sentinel built via `validated` must not be Valid.
    let temp = snapshot
        .reading("gpu:GPU-TEST.temperature")
        .expect("gpu temperature");
    assert_eq!(temp.value, None);
    assert!(matches!(temp.status, ReadingStatus::Unavailable(_)));

    // Real 0% GPU utilization stays Valid.
    let util = snapshot
        .reading("gpu:GPU-TEST.utilization")
        .expect("gpu utilization");
    assert_eq!(util.value, Some(0.0));
    assert_eq!(util.status, ReadingStatus::Valid);
}

#[test]
fn empty_storage_and_volume_inventories_still_produce_placeholder_devices() {
    let mut report = sample_report();
    report.storage_devices.clear();
    report.volumes.clear();
    report.storage_status = DeviceStatus::Unavailable("no rows".to_owned());
    report.volumes_status = DeviceStatus::Error("query failed".to_owned());

    let snapshot = report.into_telemetry_snapshot();
    assert!(snapshot.devices.iter().any(|d| d.id == "storage:inventory"));
    assert!(snapshot.devices.iter().any(|d| d.id == "volume:inventory"));
}
