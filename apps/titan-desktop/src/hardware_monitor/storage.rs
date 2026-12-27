//! Physical storage inventory (WMI `Win32_DiskDrive`) and logical volume
//! capacity (WMI `Win32_LogicalDisk`).
//!
//! Preserves the baseline sensor-ID conventions (`{storage_id}.capacity`,
//! `{storage_id}.temperature`) so existing UI inventory code keeps working.
//! Drive temperature and SMART health are not exposed by these documented
//! identity queries and are reported honestly as `Unsupported`.

use crate::{
    hardware_monitor::{
        model::{StorageDeviceSnapshot, VolumeSnapshot},
        validation::validate_reading,
    },
    telemetry::{DeviceStatus, SensorReading, Unit},
};
use std::time::SystemTime;

const STORAGE_SOURCE: &str = "Windows WMI Win32_DiskDrive inventory";
const VOLUME_SOURCE: &str = "Windows WMI Win32_LogicalDisk";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawStorageDevice {
    pub device_id: Option<String>,
    pub model: Option<String>,
    pub manufacturer: Option<String>,
    pub interface_type: Option<String>,
    pub capacity_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawVolume {
    pub mount_point: String,
    pub label: Option<String>,
    pub file_system: Option<String>,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
}

pub trait StorageBackend: Send {
    fn physical_devices(&mut self) -> Result<Vec<RawStorageDevice>, String>;
    fn volumes(&mut self) -> Result<Vec<RawVolume>, String>;
}

pub struct StorageCollector<B: StorageBackend> {
    backend: B,
}

impl<B: StorageBackend> StorageCollector<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn collect(
        &mut self,
        sampled_at: SystemTime,
    ) -> (
        DeviceStatus,
        Vec<StorageDeviceSnapshot>,
        DeviceStatus,
        Vec<VolumeSnapshot>,
    ) {
        let (storage_status, devices) = match self.backend.physical_devices() {
            Ok(rows) if rows.is_empty() => (
                DeviceStatus::Unavailable(
                    "WMI query succeeded but returned no disk rows".to_owned(),
                ),
                Vec::new(),
            ),
            Ok(rows) => (
                DeviceStatus::Available,
                rows.into_iter()
                    .enumerate()
                    .map(|(index, raw)| build_storage_device(index, raw, sampled_at))
                    .collect(),
            ),
            Err(error) => (DeviceStatus::Error(error), Vec::new()),
        };

        let (volumes_status, volumes) = match self.backend.volumes() {
            Ok(rows) if rows.is_empty() => (
                DeviceStatus::Unavailable("no logical volumes were returned".to_owned()),
                Vec::new(),
            ),
            Ok(rows) => (
                DeviceStatus::Available,
                rows.into_iter()
                    .map(|raw| build_volume(raw, sampled_at))
                    .collect(),
            ),
            Err(error) => (DeviceStatus::Error(error), Vec::new()),
        };

        (storage_status, devices, volumes_status, volumes)
    }
}

fn clean(value: Option<String>) -> Option<String> {
    value.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn build_storage_device(
    index: usize,
    raw: RawStorageDevice,
    sampled_at: SystemTime,
) -> StorageDeviceSnapshot {
    let device_id = match clean(raw.device_id) {
        Some(id) => format!("storage:{id}"),
        None => format!("storage:{index}"),
    };

    let capacity_bytes = match raw.capacity_bytes.filter(|&b| b > 0) {
        Some(bytes) => validate_reading(
            &device_id,
            format!("{device_id}.capacity"),
            "Physical device capacity",
            bytes as f64,
            Unit::Bytes,
            STORAGE_SOURCE,
            sampled_at,
        ),
        None => SensorReading::unavailable(
            &device_id,
            format!("{device_id}.capacity"),
            "Physical device capacity",
            Unit::Bytes,
            STORAGE_SOURCE,
            sampled_at,
            "WMI Win32_DiskDrive did not report a usable device size",
        ),
    };

    let temperature_celsius = SensorReading::unsupported(
        &device_id,
        format!("{device_id}.temperature"),
        "Storage temperature",
        Unit::Celsius,
        STORAGE_SOURCE,
        sampled_at,
        "drive temperature is not reported by this identity query; device-specific read-only sensor support is pending",
    );

    StorageDeviceSnapshot {
        device_id,
        status: DeviceStatus::Available,
        model: clean(raw.model).unwrap_or_else(|| "Storage device".to_owned()),
        manufacturer: clean(raw.manufacturer),
        interface_type: clean(raw.interface_type),
        capacity_bytes,
        temperature_celsius,
        health_note: "SMART/health data is not exposed by Win32_DiskDrive identity queries"
            .to_owned(),
    }
}

fn build_volume(raw: RawVolume, sampled_at: SystemTime) -> VolumeSnapshot {
    let mount = raw.mount_point.trim().to_owned();
    let device_id = format!("volume:{mount}");
    let label = clean(raw.label);
    let file_system = clean(raw.file_system);

    let total = raw.total_bytes.filter(|&b| b > 0);
    // Free space of exactly 0 bytes is a real measurement (full volume), so
    // it is not filtered out the way a zero total/size is.
    let free = raw.free_bytes;

    let total_bytes = match total {
        Some(bytes) => validate_reading(
            &device_id,
            format!("{device_id}.total"),
            "Volume total capacity",
            bytes as f64,
            Unit::Bytes,
            VOLUME_SOURCE,
            sampled_at,
        ),
        None => SensorReading::unavailable(
            &device_id,
            format!("{device_id}.total"),
            "Volume total capacity",
            Unit::Bytes,
            VOLUME_SOURCE,
            sampled_at,
            "WMI Win32_LogicalDisk did not report a volume size",
        ),
    };

    let free_bytes = match free {
        Some(bytes) => validate_reading(
            &device_id,
            format!("{device_id}.free"),
            "Volume free space",
            bytes as f64,
            Unit::Bytes,
            VOLUME_SOURCE,
            sampled_at,
        ),
        None => SensorReading::unavailable(
            &device_id,
            format!("{device_id}.free"),
            "Volume free space",
            Unit::Bytes,
            VOLUME_SOURCE,
            sampled_at,
            "WMI Win32_LogicalDisk did not report free space",
        ),
    };

    let (used_bytes, used_percent) = match (total, free) {
        (Some(t), Some(f)) if f <= t => {
            let used = t - f;
            let pct = (used as f64 * 100.0) / (t as f64);
            (
                validate_reading(
                    &device_id,
                    format!("{device_id}.used"),
                    "Volume used space",
                    used as f64,
                    Unit::Bytes,
                    VOLUME_SOURCE,
                    sampled_at,
                ),
                validate_reading(
                    &device_id,
                    format!("{device_id}.used_percent"),
                    "Volume used (%)",
                    pct,
                    Unit::Percent,
                    VOLUME_SOURCE,
                    sampled_at,
                ),
            )
        }
        (Some(_), Some(_)) => (
            SensorReading::error(
                &device_id,
                format!("{device_id}.used"),
                "Volume used space",
                Unit::Bytes,
                VOLUME_SOURCE,
                sampled_at,
                "invalid WMI counters: free space exceeds total volume size",
            ),
            SensorReading::error(
                &device_id,
                format!("{device_id}.used_percent"),
                "Volume used (%)",
                Unit::Percent,
                VOLUME_SOURCE,
                sampled_at,
                "invalid WMI counters: free space exceeds total volume size",
            ),
        ),
        _ => (
            SensorReading::unavailable(
                &device_id,
                format!("{device_id}.used"),
                "Volume used space",
                Unit::Bytes,
                VOLUME_SOURCE,
                sampled_at,
                "used space cannot be derived without both total and free space",
            ),
            SensorReading::unavailable(
                &device_id,
                format!("{device_id}.used_percent"),
                "Volume used (%)",
                Unit::Percent,
                VOLUME_SOURCE,
                sampled_at,
                "used percentage cannot be derived without both total and free space",
            ),
        ),
    };

    VolumeSnapshot {
        device_id,
        mount_point: mount,
        label,
        file_system,
        total_bytes,
        free_bytes,
        used_bytes,
        used_percent,
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsStorageBackend {
    wmi_conn: Option<wmi::WMIConnection>,
}

#[cfg(target_os = "windows")]
impl WindowsStorageBackend {
    pub fn new() -> Self {
        let wmi_conn = wmi::WMIConnection::new().ok();
        Self { wmi_conn }
    }
}

#[cfg(target_os = "windows")]
impl Default for WindowsStorageBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DiskDriveRow {
    manufacturer: Option<String>,
    model: Option<String>,
    interface_type: Option<String>,
    size: Option<u64>,
    device_id: Option<String>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct LogicalDiskRow {
    device_id: Option<String>,
    volume_name: Option<String>,
    file_system: Option<String>,
    size: Option<u64>,
    free_space: Option<u64>,
    drive_type: Option<u32>,
}

#[cfg(target_os = "windows")]
impl StorageBackend for WindowsStorageBackend {
    fn physical_devices(&mut self) -> Result<Vec<RawStorageDevice>, String> {
        let conn = self
            .wmi_conn
            .as_ref()
            .ok_or_else(|| "WMI connection is unavailable".to_owned())?;
        let rows = conn
            .raw_query::<DiskDriveRow>(
                "SELECT Manufacturer, Model, InterfaceType, Size, DeviceID FROM Win32_DiskDrive",
            )
            .map_err(|error| format!("Win32_DiskDrive query failed: {error}"))?;
        Ok(rows
            .into_iter()
            .map(|row| RawStorageDevice {
                device_id: row.device_id,
                model: row.model,
                manufacturer: row.manufacturer,
                interface_type: row.interface_type,
                capacity_bytes: row.size,
            })
            .collect())
    }

    fn volumes(&mut self) -> Result<Vec<RawVolume>, String> {
        let conn = self
            .wmi_conn
            .as_ref()
            .ok_or_else(|| "WMI connection is unavailable".to_owned())?;
        // DriveType 3 = fixed local disk; floppy/optical/network volumes are
        // excluded so the inventory stays about this machine's storage.
        let rows = conn
            .raw_query::<LogicalDiskRow>(
                "SELECT DeviceID, VolumeName, FileSystem, Size, FreeSpace, DriveType FROM Win32_LogicalDisk WHERE DriveType = 3",
            )
            .map_err(|error| format!("Win32_LogicalDisk query failed: {error}"))?;
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let mount_point = clean(row.device_id)?;
                Some(RawVolume {
                    mount_point,
                    label: row.volume_name,
                    file_system: row.file_system,
                    total_bytes: row.size,
                    free_bytes: row.free_space,
                })
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::ReadingStatus;

    struct MockStorageBackend {
        devices: Result<Vec<RawStorageDevice>, String>,
        volumes: Result<Vec<RawVolume>, String>,
    }

    impl StorageBackend for MockStorageBackend {
        fn physical_devices(&mut self) -> Result<Vec<RawStorageDevice>, String> {
            self.devices.clone()
        }

        fn volumes(&mut self) -> Result<Vec<RawVolume>, String> {
            self.volumes.clone()
        }
    }

    #[test]
    fn volume_used_and_percent_are_derived_and_drive_temp_is_unsupported() {
        let mut collector = StorageCollector::new(MockStorageBackend {
            devices: Ok(vec![RawStorageDevice {
                device_id: Some("\\\\.\\PHYSICALDRIVE0".to_owned()),
                model: Some("WD Black SN850X".to_owned()),
                manufacturer: Some("WD".to_owned()),
                interface_type: Some("NVMe".to_owned()),
                capacity_bytes: Some(2_000_000_000_000),
            }]),
            volumes: Ok(vec![RawVolume {
                mount_point: "C:".to_owned(),
                label: Some("System".to_owned()),
                file_system: Some("NTFS".to_owned()),
                total_bytes: Some(1_000_000_000_000),
                free_bytes: Some(250_000_000_000),
            }]),
        });

        let (storage_status, devices, volumes_status, volumes) =
            collector.collect(SystemTime::UNIX_EPOCH);

        assert_eq!(storage_status, DeviceStatus::Available);
        assert_eq!(volumes_status, DeviceStatus::Available);
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].capacity_bytes.value, Some(2_000_000_000_000.0));
        assert!(matches!(
            devices[0].temperature_celsius.status,
            ReadingStatus::Unsupported(_)
        ));

        assert_eq!(volumes.len(), 1);
        assert_eq!(volumes[0].used_bytes.value, Some(750_000_000_000.0));
        assert!((volumes[0].used_percent.value.unwrap() - 75.0).abs() < 1e-9);
    }

    #[test]
    fn free_space_above_total_is_an_error_not_a_negative_used_value() {
        let mut collector = StorageCollector::new(MockStorageBackend {
            devices: Ok(vec![]),
            volumes: Ok(vec![RawVolume {
                mount_point: "D:".to_owned(),
                label: None,
                file_system: None,
                total_bytes: Some(100),
                free_bytes: Some(200),
            }]),
        });

        let (_, _, _, volumes) = collector.collect(SystemTime::UNIX_EPOCH);
        assert!(matches!(
            volumes[0].used_bytes.status,
            ReadingStatus::Error(_)
        ));
        assert_eq!(volumes[0].used_bytes.value, None);
    }
}
