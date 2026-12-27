//! Structured, UI-independent hardware telemetry domain models and
//! translation to [`crate::telemetry::TelemetrySnapshot`].

use crate::telemetry::{
    DeviceClass, DeviceInfo, DeviceStatus, SensorReading, TelemetrySnapshot,
    Unit,
};
use std::time::SystemTime;

/// Firmware boot mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirmwareMode {
    Uefi,
    LegacyBios,
    Unknown(String),
}

impl FirmwareMode {
    pub fn label(&self) -> String {
        match self {
            Self::Uefi => "UEFI".to_owned(),
            Self::LegacyBios => "Legacy BIOS".to_owned(),
            Self::Unknown(reason) => format!("Unknown ({reason})"),
        }
    }
}

/// Availability state for discrete firmware security capabilities (Secure Boot, TPM).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirmwareStatus {
    Enabled(Option<String>),
    Disabled(Option<String>),
    Unavailable(String),
    Unsupported(String),
    Error(String),
}

impl FirmwareStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Enabled(Some(detail)) => format!("Enabled ({detail})"),
            Self::Enabled(None) => "Enabled".to_owned(),
            Self::Disabled(Some(detail)) => format!("Disabled ({detail})"),
            Self::Disabled(None) => "Disabled".to_owned(),
            Self::Unavailable(reason) => format!("Unavailable ({reason})"),
            Self::Unsupported(reason) => format!("Unsupported ({reason})"),
            Self::Error(reason) => format!("Error ({reason})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CpuSnapshot {
    pub device_id: String,
    pub status: DeviceStatus,
    pub model: Option<String>,
    pub manufacturer: Option<String>,
    pub physical_cores: Option<u32>,
    pub logical_processors: Option<u32>,
    pub max_clock_mhz: Option<u32>,
    pub utilization_percent: SensorReading,
    pub frequency_mhz: SensorReading,
    pub temperature_celsius: SensorReading,
    pub power_watts: SensorReading,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GpuSnapshot {
    pub device_id: String,
    pub status: DeviceStatus,
    pub model: String,
    pub driver_version: Option<String>,
    pub vram_total_bytes: SensorReading,
    pub vram_used_bytes: SensorReading,
    pub gpu_utilization_percent: SensorReading,
    pub memory_utilization_percent: SensorReading,
    pub temperature_celsius: SensorReading,
    pub core_clock_mhz: SensorReading,
    pub power_watts: SensorReading,
    pub fan_speed_percent: SensorReading,
    pub fan_speed_rpm: SensorReading,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MemorySnapshot {
    pub device_id: String,
    pub status: DeviceStatus,
    pub total_bytes: SensorReading,
    pub used_bytes: SensorReading,
    pub available_bytes: SensorReading,
    pub used_percent: SensorReading,
    pub commit_used_bytes: SensorReading,
    pub commit_limit_bytes: SensorReading,
    pub commit_available_bytes: SensorReading,
    pub process_working_set_bytes: SensorReading,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoardBiosSnapshot {
    pub board_device_id: String,
    pub board_status: DeviceStatus,
    pub board_manufacturer: Option<String>,
    pub board_model: Option<String>,
    pub bios_device_id: String,
    pub bios_status: DeviceStatus,
    pub bios_version: Option<String>,
    pub bios_date: Option<String>,
    pub firmware_mode: FirmwareMode,
    pub secure_boot: FirmwareStatus,
    pub tpm: FirmwareStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StorageDeviceSnapshot {
    pub device_id: String,
    pub status: DeviceStatus,
    pub model: String,
    pub manufacturer: Option<String>,
    pub interface_type: Option<String>,
    pub capacity_bytes: SensorReading,
    pub temperature_celsius: SensorReading,
    pub health_note: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VolumeSnapshot {
    pub device_id: String,
    pub mount_point: String,
    pub label: Option<String>,
    pub file_system: Option<String>,
    pub total_bytes: SensorReading,
    pub free_bytes: SensorReading,
    pub used_bytes: SensorReading,
    pub used_percent: SensorReading,
}

/// Complete structured snapshot produced by the Hardware Monitoring subsystem.
#[derive(Debug, Clone, PartialEq)]
pub struct HardwareReport {
    pub sampled_at: SystemTime,
    pub cpu: CpuSnapshot,
    pub gpus: Vec<GpuSnapshot>,
    pub memory: MemorySnapshot,
    pub board_bios: BoardBiosSnapshot,
    pub storage_status: DeviceStatus,
    pub storage_devices: Vec<StorageDeviceSnapshot>,
    pub volumes_status: DeviceStatus,
    pub volumes: Vec<VolumeSnapshot>,
}

impl HardwareReport {
    /// Converts the structured [`HardwareReport`] into a flat [`TelemetrySnapshot`]
    /// compatible with [`crate::scheduler::SamplingWorker`].
    pub fn into_telemetry_snapshot(&self) -> TelemetrySnapshot {
        let mut devices = Vec::new();
        let mut readings = Vec::new();

        // CPU
        let cpu_name = match (&self.cpu.manufacturer, &self.cpu.model) {
            (Some(mfg), Some(model)) if !model.contains(mfg) => format!("{mfg} {model}"),
            (_, Some(model)) => model.clone(),
            (Some(mfg), None) => format!("{mfg} CPU"),
            (None, None) => "CPU identity unavailable".to_owned(),
        };
        devices.push(DeviceInfo {
            id: self.cpu.device_id.clone(),
            class: DeviceClass::Cpu,
            name: cpu_name,
            status: self.cpu.status.clone(),
        });
        readings.push(self.cpu.utilization_percent.clone());
        readings.push(self.cpu.frequency_mhz.clone());
        readings.push(self.cpu.temperature_celsius.clone());
        readings.push(self.cpu.power_watts.clone());

        // Memory
        devices.push(DeviceInfo {
            id: self.memory.device_id.clone(),
            class: DeviceClass::Memory,
            name: "System physical memory".to_owned(),
            status: self.memory.status.clone(),
        });
        readings.push(self.memory.total_bytes.clone());
        readings.push(self.memory.available_bytes.clone());
        readings.push(self.memory.used_bytes.clone());
        readings.push(self.memory.used_percent.clone());
        readings.push(self.memory.commit_used_bytes.clone());
        readings.push(self.memory.commit_limit_bytes.clone());
        readings.push(self.memory.commit_available_bytes.clone());
        readings.push(self.memory.process_working_set_bytes.clone());
        readings.push(SensorReading::unsupported(
            &self.memory.device_id,
            "memory.temperature",
            "Memory temperature",
            Unit::Celsius,
            "Windows documented APIs",
            self.sampled_at,
            "DIMM temperature is not exposed by the documented system memory counters",
        ));

        // GPUs
        for gpu in &self.gpus {
            let gpu_name = match &gpu.driver_version {
                Some(driver) => format!("{} (Driver {driver})", gpu.model),
                None => gpu.model.clone(),
            };
            devices.push(DeviceInfo {
                id: gpu.device_id.clone(),
                class: DeviceClass::Gpu,
                name: gpu_name,
                status: gpu.status.clone(),
            });
            readings.push(gpu.gpu_utilization_percent.clone());
            readings.push(gpu.memory_utilization_percent.clone());
            readings.push(gpu.vram_used_bytes.clone());
            readings.push(gpu.vram_total_bytes.clone());
            readings.push(gpu.temperature_celsius.clone());
            readings.push(gpu.core_clock_mhz.clone());
            readings.push(gpu.power_watts.clone());
            readings.push(gpu.fan_speed_percent.clone());
            readings.push(gpu.fan_speed_rpm.clone());
        }

        // Motherboard & BIOS
        let board_name = match (
            &self.board_bios.board_manufacturer,
            &self.board_bios.board_model,
        ) {
            (Some(mfg), Some(model)) => format!("{mfg} · {model}"),
            (Some(mfg), None) => mfg.clone(),
            (None, Some(model)) => model.clone(),
            (None, None) => "Motherboard identity unavailable".to_owned(),
        };
        devices.push(DeviceInfo {
            id: self.board_bios.board_device_id.clone(),
            class: DeviceClass::Motherboard,
            name: board_name,
            status: self.board_bios.board_status.clone(),
        });
        readings.push(SensorReading::unsupported(
            &self.board_bios.board_device_id,
            "motherboard.temperature",
            "Motherboard temperature",
            Unit::Celsius,
            "Windows WMI identity provider",
            self.sampled_at,
            "WMI identity classes do not expose a verified motherboard sensor reading",
        ));
        readings.push(SensorReading::unsupported(
            &self.board_bios.board_device_id,
            "motherboard.fan_rpm",
            "Motherboard fan speed",
            Unit::RevolutionsPerMinute,
            "no board-specific sensor provider",
            self.sampled_at,
            "fan sensors and control depend on the exact board, firmware, and provider",
        ));

        let mut bios_parts = Vec::new();
        if let Some(version) = &self.board_bios.bios_version {
            bios_parts.push(version.clone());
        }
        if let Some(date) = &self.board_bios.bios_date {
            bios_parts.push(date.clone());
        }
        bios_parts.push(self.board_bios.firmware_mode.label());
        bios_parts.push(format!(
            "Secure Boot: {}",
            self.board_bios.secure_boot.label()
        ));
        bios_parts.push(format!("TPM: {}", self.board_bios.tpm.label()));
        devices.push(DeviceInfo {
            id: self.board_bios.bios_device_id.clone(),
            class: DeviceClass::Motherboard,
            name: bios_parts.join(" · "),
            status: self.board_bios.bios_status.clone(),
        });

        // Physical Storage
        if self.storage_devices.is_empty() {
            devices.push(DeviceInfo {
                id: "storage:inventory".to_owned(),
                class: DeviceClass::Storage,
                name: "Physical storage inventory".to_owned(),
                status: self.storage_status.clone(),
            });
        } else {
            for disk in &self.storage_devices {
                let name = match (&disk.manufacturer, &disk.interface_type) {
                    (Some(mfg), Some(bus)) if !disk.model.contains(mfg) => {
                        format!("{mfg} {} ({bus})", disk.model)
                    }
                    (_, Some(bus)) => format!("{} ({bus})", disk.model),
                    (Some(mfg), None) if !disk.model.contains(mfg) => {
                        format!("{mfg} {}", disk.model)
                    }
                    _ => disk.model.clone(),
                };
                devices.push(DeviceInfo {
                    id: disk.device_id.clone(),
                    class: DeviceClass::Storage,
                    name,
                    status: disk.status.clone(),
                });
                readings.push(disk.capacity_bytes.clone());
                readings.push(disk.temperature_celsius.clone());
            }
        }

        // Logical Volumes
        if self.volumes.is_empty() && self.volumes_status != DeviceStatus::Available {
            devices.push(DeviceInfo {
                id: "volume:inventory".to_owned(),
                class: DeviceClass::Storage,
                name: "Logical volume inventory".to_owned(),
                status: self.volumes_status.clone(),
            });
        } else {
            for volume in &self.volumes {
                let label = match (&volume.label, &volume.file_system) {
                    (Some(lbl), Some(fs)) => format!("{} ({lbl}, {fs})", volume.mount_point),
                    (Some(lbl), None) => format!("{} ({lbl})", volume.mount_point),
                    (None, Some(fs)) => format!("{} ({fs})", volume.mount_point),
                    (None, None) => volume.mount_point.clone(),
                };
                devices.push(DeviceInfo {
                    id: volume.device_id.clone(),
                    class: DeviceClass::Storage,
                    name: label,
                    status: DeviceStatus::Available,
                });
                readings.push(volume.total_bytes.clone());
                readings.push(volume.free_bytes.clone());
                readings.push(volume.used_bytes.clone());
                readings.push(volume.used_percent.clone());
            }
        }

        let available_devices = devices
            .iter()
            .filter(|device| device.status == DeviceStatus::Available)
            .count();
        let summary = format!(
            "Read-only hardware snapshot: {available_devices}/{} devices available; unverified sensors remain marked Unsupported or Unavailable.",
            devices.len()
        );

        TelemetrySnapshot {
            sampled_at: self.sampled_at,
            devices,
            readings,
            summary,
        }
    }
}
