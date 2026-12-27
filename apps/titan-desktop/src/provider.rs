use crate::telemetry::TelemetrySnapshot;
#[cfg(not(target_os = "windows"))]
use crate::telemetry::{DeviceClass, DeviceInfo, DeviceStatus, SensorReading, Unit};
use std::time::SystemTime;

pub trait HardwareProvider {
    fn collect(&mut self, sampled_at: SystemTime) -> TelemetrySnapshot;
}

pub fn create_platform_provider() -> Box<dyn HardwareProvider> {
    #[cfg(target_os = "windows")]
    {
        Box::new(crate::hardware_monitor::WindowsHardwareMonitorProvider::new())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Box::new(UnsupportedPlatformProvider)
    }
}

#[cfg(not(target_os = "windows"))]
struct UnsupportedPlatformProvider;

#[cfg(not(target_os = "windows"))]
impl HardwareProvider for UnsupportedPlatformProvider {
    fn collect(&mut self, sampled_at: SystemTime) -> TelemetrySnapshot {
        let reason = "hardware adapters are implemented for Windows 11 x64; no target provider runs on this platform";
        let entries = [
            ("cpu:system", DeviceClass::Cpu, "CPU"),
            ("gpu:nvidia", DeviceClass::Gpu, "NVIDIA GPU"),
            ("memory:system", DeviceClass::Memory, "System memory"),
            (
                "motherboard:system",
                DeviceClass::Motherboard,
                "Motherboard",
            ),
            (
                "storage:inventory",
                DeviceClass::Storage,
                "Storage inventory",
            ),
        ];
        let devices = entries
            .iter()
            .map(|(id, class, name)| DeviceInfo {
                id: (*id).to_owned(),
                class: *class,
                name: (*name).to_owned(),
                status: DeviceStatus::Unavailable(reason.to_owned()),
            })
            .collect();
        let readings = [
            (
                "cpu:system",
                "cpu.utilization",
                "CPU utilization",
                Unit::Percent,
            ),
            (
                "gpu:nvidia",
                "gpu.utilization",
                "GPU utilization",
                Unit::Percent,
            ),
            (
                "memory:system",
                "memory.physical_used",
                "Physical memory used",
                Unit::Bytes,
            ),
        ]
        .into_iter()
        .map(|(device_id, sensor_id, label, unit)| {
            SensorReading::unavailable(
                device_id,
                sensor_id,
                label,
                unit,
                "platform adapter",
                sampled_at,
                reason,
            )
        })
        .collect();
        TelemetrySnapshot {
            sampled_at,
            devices,
            readings,
            summary: "Windows hardware adapters are inactive on this platform; no measurements are produced.".to_owned(),
        }
    }
}
