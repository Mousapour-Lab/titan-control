//! Optional NVIDIA GPU telemetry via NVML.
//!
//! Missing NVML (`nvml.dll` absent) or zero NVIDIA GPUs never crashes the
//! application; both produce clean `Unavailable` status entries.

use crate::{
    hardware_monitor::{model::GpuSnapshot, validation::validate_reading},
    telemetry::{DeviceStatus, SensorReading, Unit},
};
use std::time::SystemTime;

const NVML_SOURCE: &str = "NVIDIA NVML";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NvmlValue<T> {
    Ok(T),
    Unsupported(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct RawNvmlDeviceSample {
    pub uuid: Result<String, String>,
    pub name: Result<String, String>,
    pub gpu_utilization: NvmlValue<u32>,
    pub memory_utilization: NvmlValue<u32>,
    pub memory_used_bytes: NvmlValue<u64>,
    pub memory_total_bytes: NvmlValue<u64>,
    pub temperature_c: NvmlValue<u32>,
    pub core_clock_mhz: NvmlValue<u32>,
    pub power_milliwatts: NvmlValue<u32>,
    pub fan_speed_percent: NvmlValue<u32>,
}

pub trait NvmlBackend: Send {
    fn init_status(&self) -> Result<(), String>;
    fn driver_version(&self) -> Result<String, String>;
    fn device_count(&self) -> Result<u32, String>;
    fn query_device(&self, index: u32) -> Result<RawNvmlDeviceSample, String>;
}

pub struct GpuCollector<B: NvmlBackend> {
    backend: B,
}

impl<B: NvmlBackend> GpuCollector<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    pub fn collect(&self, sampled_at: SystemTime) -> Vec<GpuSnapshot> {
        if let Err(reason) = self.backend.init_status() {
            return vec![unavailable_gpu_snapshot(
                "gpu:nvidia",
                "NVIDIA GPU (NVML unavailable)",
                reason,
                sampled_at,
            )];
        }

        let driver_version = self
            .backend
            .driver_version()
            .ok()
            .filter(|s| !s.trim().is_empty());

        let count = match self.backend.device_count() {
            Ok(0) => {
                return vec![unavailable_gpu_snapshot(
                    "gpu:nvidia",
                    "NVIDIA GPU",
                    "NVML found no NVIDIA GPU".to_owned(),
                    sampled_at,
                )];
            }
            Ok(count) => count,
            Err(error) => {
                return vec![error_gpu_snapshot(
                    "gpu:nvidia",
                    "NVIDIA GPU (NVML enumeration error)",
                    format!("NVML device enumeration failed: {error}"),
                    driver_version,
                    sampled_at,
                )];
            }
        };

        let mut snapshots = Vec::with_capacity(count as usize);
        for index in 0..count {
            match self.backend.query_device(index) {
                Ok(raw) => {
                    let uuid = raw
                        .uuid
                        .ok()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("index-{index}"));
                    let id = format!("gpu:{uuid}");
                    let model = raw
                        .name
                        .ok()
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "NVIDIA GPU".to_owned());

                    let gpu_utilization_percent = map_nvml_value(
                        &id,
                        &format!("{id}.utilization"),
                        "GPU utilization",
                        raw.gpu_utilization,
                        |v| f64::from(v),
                        Unit::Percent,
                        sampled_at,
                    );
                    let memory_utilization_percent = map_nvml_value(
                        &id,
                        &format!("{id}.memory_utilization"),
                        "GPU memory controller utilization",
                        raw.memory_utilization,
                        |v| f64::from(v),
                        Unit::Percent,
                        sampled_at,
                    );

                    let (vram_used_bytes, vram_total_bytes) = build_vram_readings(
                        &id,
                        raw.memory_used_bytes,
                        raw.memory_total_bytes,
                        sampled_at,
                    );

                    let temperature_celsius = map_nvml_value(
                        &id,
                        &format!("{id}.temperature"),
                        "GPU core temperature",
                        raw.temperature_c,
                        |v| f64::from(v),
                        Unit::Celsius,
                        sampled_at,
                    );
                    let core_clock_mhz = map_nvml_value(
                        &id,
                        &format!("{id}.clock"),
                        "GPU core clock",
                        raw.core_clock_mhz,
                        |v| f64::from(v),
                        Unit::Megahertz,
                        sampled_at,
                    );
                    let power_watts = map_nvml_value(
                        &id,
                        &format!("{id}.power"),
                        "GPU power",
                        raw.power_milliwatts,
                        |mw| f64::from(mw) / 1000.0,
                        Unit::Watts,
                        sampled_at,
                    );
                    let fan_speed_percent = map_nvml_value(
                        &id,
                        &format!("{id}.fan_percent"),
                        "GPU fan speed (%)",
                        raw.fan_speed_percent,
                        |v| f64::from(v),
                        Unit::Percent,
                        sampled_at,
                    );
                    let fan_speed_rpm = SensorReading::unsupported(
                        &id,
                        &format!("{id}.fan_rpm"),
                        "GPU fan speed",
                        Unit::RevolutionsPerMinute,
                        NVML_SOURCE,
                        sampled_at,
                        "NVML reports fan speed as a percentage of maximum; fan RPM is not exposed by NVML",
                    );

                    snapshots.push(GpuSnapshot {
                        device_id: id,
                        status: DeviceStatus::Available,
                        model,
                        driver_version: driver_version.clone(),
                        vram_total_bytes,
                        vram_used_bytes,
                        gpu_utilization_percent,
                        memory_utilization_percent,
                        temperature_celsius,
                        core_clock_mhz,
                        power_watts,
                        fan_speed_percent,
                        fan_speed_rpm,
                    });
                }
                Err(error) => {
                    snapshots.push(error_gpu_snapshot(
                        format!("gpu:index-{index}"),
                        format!("NVIDIA GPU at index {index} (query error)"),
                        format!("NVML device query failed: {error}"),
                        driver_version.clone(),
                        sampled_at,
                    ));
                }
            }
        }
        snapshots
    }
}

fn build_vram_readings(
    device_id: &str,
    used: NvmlValue<u64>,
    total: NvmlValue<u64>,
    sampled_at: SystemTime,
) -> (SensorReading, SensorReading) {
    match (used, total) {
        (NvmlValue::Ok(u), NvmlValue::Ok(t)) if u > t => (
            SensorReading::error(
                device_id,
                format!("{device_id}.memory_used"),
                "GPU memory used",
                Unit::Bytes,
                NVML_SOURCE,
                sampled_at,
                "invalid NVML VRAM counters: used exceeds total",
            ),
            validate_reading(
                device_id,
                format!("{device_id}.memory_total"),
                "GPU memory total",
                t as f64,
                Unit::Bytes,
                NVML_SOURCE,
                sampled_at,
            ),
        ),
        (u, t) => (
            map_nvml_value(
                device_id,
                &format!("{device_id}.memory_used"),
                "GPU memory used",
                u,
                |v| v as f64,
                Unit::Bytes,
                sampled_at,
            ),
            map_nvml_value(
                device_id,
                &format!("{device_id}.memory_total"),
                "GPU memory total",
                t,
                |v| v as f64,
                Unit::Bytes,
                sampled_at,
            ),
        ),
    }
}

fn map_nvml_value<T, F>(
    device_id: &str,
    sensor_id: &str,
    display_name: &str,
    raw: NvmlValue<T>,
    convert: F,
    unit: Unit,
    sampled_at: SystemTime,
) -> SensorReading
where
    F: FnOnce(T) -> f64,
{
    match raw {
        NvmlValue::Ok(val) => validate_reading(
            device_id,
            sensor_id,
            display_name,
            convert(val),
            unit,
            NVML_SOURCE,
            sampled_at,
        ),
        NvmlValue::Unsupported(reason) => SensorReading::unsupported(
            device_id,
            sensor_id,
            display_name,
            unit,
            NVML_SOURCE,
            sampled_at,
            reason,
        ),
        NvmlValue::Error(reason) => SensorReading::error(
            device_id,
            sensor_id,
            display_name,
            unit,
            NVML_SOURCE,
            sampled_at,
            reason,
        ),
    }
}

fn unavailable_gpu_snapshot(
    device_id: &str,
    model: &str,
    reason: String,
    sampled_at: SystemTime,
) -> GpuSnapshot {
    let mk = |suffix: &str, label: &str, unit: Unit| {
        SensorReading::unavailable(
            device_id,
            if device_id == "gpu:nvidia" {
                format!("gpu.{suffix}")
            } else {
                format!("{device_id}.{suffix}")
            },
            label,
            unit,
            NVML_SOURCE,
            sampled_at,
            reason.clone(),
        )
    };

    GpuSnapshot {
        device_id: device_id.to_owned(),
        status: DeviceStatus::Unavailable(reason.clone()),
        model: model.to_owned(),
        driver_version: None,
        vram_total_bytes: mk("memory_total", "GPU memory total", Unit::Bytes),
        vram_used_bytes: mk("memory_used", "GPU memory used", Unit::Bytes),
        gpu_utilization_percent: mk("utilization", "GPU utilization", Unit::Percent),
        memory_utilization_percent: mk(
            "memory_utilization",
            "GPU memory controller utilization",
            Unit::Percent,
        ),
        temperature_celsius: mk("temperature", "GPU core temperature", Unit::Celsius),
        core_clock_mhz: mk("clock", "GPU core clock", Unit::Megahertz),
        power_watts: mk("power", "GPU power", Unit::Watts),
        fan_speed_percent: mk("fan_percent", "GPU fan speed (%)", Unit::Percent),
        fan_speed_rpm: mk("fan_rpm", "GPU fan speed", Unit::RevolutionsPerMinute),
    }
}

fn error_gpu_snapshot(
    device_id: impl Into<String>,
    model: impl Into<String>,
    reason: String,
    driver_version: Option<String>,
    sampled_at: SystemTime,
) -> GpuSnapshot {
    let device_id = device_id.into();
    let mk = |suffix: &str, label: &str, unit: Unit| {
        SensorReading::error(
            &device_id,
            format!("{device_id}.{suffix}"),
            label,
            unit,
            NVML_SOURCE,
            sampled_at,
            reason.clone(),
        )
    };

    GpuSnapshot {
        device_id: device_id.clone(),
        status: DeviceStatus::Error(reason.clone()),
        model: model.into(),
        driver_version,
        vram_total_bytes: mk("memory_total", "GPU memory total", Unit::Bytes),
        vram_used_bytes: mk("memory_used", "GPU memory used", Unit::Bytes),
        gpu_utilization_percent: mk("utilization", "GPU utilization", Unit::Percent),
        memory_utilization_percent: mk(
            "memory_utilization",
            "GPU memory controller utilization",
            Unit::Percent,
        ),
        temperature_celsius: mk("temperature", "GPU core temperature", Unit::Celsius),
        core_clock_mhz: mk("clock", "GPU core clock", Unit::Megahertz),
        power_watts: mk("power", "GPU power", Unit::Watts),
        fan_speed_percent: mk("fan_percent", "GPU fan speed (%)", Unit::Percent),
        fan_speed_rpm: mk("fan_rpm", "GPU fan speed", Unit::RevolutionsPerMinute),
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsNvmlBackend {
    nvml: Result<nvml_wrapper::Nvml, String>,
}

#[cfg(target_os = "windows")]
impl WindowsNvmlBackend {
    pub fn new() -> Self {
        Self {
            nvml: initialize_nvml(),
        }
    }
}

#[cfg(target_os = "windows")]
impl Default for WindowsNvmlBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "windows")]
impl NvmlBackend for WindowsNvmlBackend {
    fn init_status(&self) -> Result<(), String> {
        self.nvml.as_ref().map(|_| ()).map_err(Clone::clone)
    }

    fn driver_version(&self) -> Result<String, String> {
        let nvml = self.nvml.as_ref().map_err(Clone::clone)?;
        nvml.sys_driver_version()
            .map_err(|e| format!("NVML driver version query failed: {e}"))
    }

    fn device_count(&self) -> Result<u32, String> {
        let nvml = self.nvml.as_ref().map_err(Clone::clone)?;
        nvml.device_count().map_err(|e| e.to_string())
    }

    fn query_device(&self, index: u32) -> Result<RawNvmlDeviceSample, String> {
        use nvml_wrapper::{
            enum_wrappers::device::{Clock, TemperatureSensor},
            error::NvmlError,
        };

        fn map_err<T>(res: Result<T, NvmlError>, ctx: &str) -> NvmlValue<T> {
            match res {
                Ok(v) => NvmlValue::Ok(v),
                Err(NvmlError::NotSupported) => {
                    NvmlValue::Unsupported(format!("{ctx}: not supported by this GPU/driver"))
                }
                Err(e) => NvmlValue::Error(format!("{ctx} failed: {e}")),
            }
        }

        let nvml = self.nvml.as_ref().map_err(Clone::clone)?;
        let device = nvml
            .device_by_index(index)
            .map_err(|e| format!("device_by_index({index}) failed: {e}"))?;

        let (gpu_utilization, memory_utilization) = match device.utilization_rates() {
            Ok(u) => (NvmlValue::Ok(u.gpu), NvmlValue::Ok(u.memory)),
            Err(NvmlError::NotSupported) => {
                let msg = "NVML utilization query: not supported by this GPU/driver".to_owned();
                (
                    NvmlValue::Unsupported(msg.clone()),
                    NvmlValue::Unsupported(msg),
                )
            }
            Err(e) => {
                let msg = format!("NVML utilization query failed: {e}");
                (NvmlValue::Error(msg.clone()), NvmlValue::Error(msg))
            }
        };

        let (memory_used_bytes, memory_total_bytes) = match device.memory_info() {
            Ok(mem) => (NvmlValue::Ok(mem.used), NvmlValue::Ok(mem.total)),
            Err(NvmlError::NotSupported) => {
                let msg = "NVML memory query: not supported by this GPU/driver".to_owned();
                (
                    NvmlValue::Unsupported(msg.clone()),
                    NvmlValue::Unsupported(msg),
                )
            }
            Err(e) => {
                let msg = format!("NVML memory query failed: {e}");
                (NvmlValue::Error(msg.clone()), NvmlValue::Error(msg))
            }
        };

        Ok(RawNvmlDeviceSample {
            uuid: device.uuid().map_err(|e| e.to_string()),
            name: device.name().map_err(|e| e.to_string()),
            gpu_utilization,
            memory_utilization,
            memory_used_bytes,
            memory_total_bytes,
            temperature_c: map_err(
                device.temperature(TemperatureSensor::Gpu),
                "NVML temperature query",
            ),
            core_clock_mhz: map_err(
                device.clock_info(Clock::Graphics),
                "NVML graphics clock query",
            ),
            power_milliwatts: map_err(device.power_usage(), "NVML power query"),
            fan_speed_percent: map_err(device.fan_speed(0), "NVML fan speed query"),
        })
    }
}

#[cfg(target_os = "windows")]
fn initialize_nvml() -> Result<nvml_wrapper::Nvml, String> {
    let path = nvml_library_path().ok_or_else(|| {
        "nvml.dll was not found in NVIDIA's documented Windows locations".to_owned()
    })?;
    nvml_wrapper::Nvml::builder()
        .lib_path(path.as_os_str())
        .init()
        .map_err(|error| format!("NVML initialization failed: {error}"))
}

#[cfg(target_os = "windows")]
fn nvml_library_path() -> Option<std::path::PathBuf> {
    let mut candidates = Vec::new();
    if let Some(program_files) =
        std::env::var_os("ProgramW6432").or_else(|| std::env::var_os("ProgramFiles"))
    {
        candidates.push(
            std::path::PathBuf::from(program_files)
                .join("NVIDIA Corporation")
                .join("NVSMI")
                .join("nvml.dll"),
        );
    }
    if let Some(system_root) = std::env::var_os("SystemRoot") {
        candidates.push(
            std::path::PathBuf::from(system_root)
                .join("System32")
                .join("nvml.dll"),
        );
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::ReadingStatus;

    struct MockNvmlBackend {
        init: Result<(), String>,
        driver: Result<String, String>,
        count: Result<u32, String>,
        devices: Vec<Result<RawNvmlDeviceSample, String>>,
    }

    impl NvmlBackend for MockNvmlBackend {
        fn init_status(&self) -> Result<(), String> {
            self.init.clone()
        }

        fn driver_version(&self) -> Result<String, String> {
            self.driver.clone()
        }

        fn device_count(&self) -> Result<u32, String> {
            self.count.clone()
        }

        fn query_device(&self, index: u32) -> Result<RawNvmlDeviceSample, String> {
            self.devices[index as usize].clone()
        }
    }

    #[test]
    fn missing_nvml_reports_unavailable_without_crashing() {
        let collector = GpuCollector::new(MockNvmlBackend {
            init: Err("nvml.dll was not found".to_owned()),
            driver: Err("not initialized".to_owned()),
            count: Ok(0),
            devices: vec![],
        });
        let gpus = collector.collect(SystemTime::UNIX_EPOCH);
        assert_eq!(gpus.len(), 1);
        assert!(matches!(gpus[0].status, DeviceStatus::Unavailable(_)));
        assert!(matches!(
            gpus[0].temperature_celsius.status,
            ReadingStatus::Unavailable(_)
        ));
    }

    #[test]
    fn no_nvidia_gpu_reports_unavailable_without_crashing() {
        let collector = GpuCollector::new(MockNvmlBackend {
            init: Ok(()),
            driver: Ok("560.94".to_owned()),
            count: Ok(0),
            devices: vec![],
        });
        let gpus = collector.collect(SystemTime::UNIX_EPOCH);
        assert_eq!(gpus.len(), 1);
        assert!(matches!(
            &gpus[0].status,
            DeviceStatus::Unavailable(msg) if msg.contains("no NVIDIA GPU")
        ));
    }

    #[test]
    fn zero_celsius_nvml_sentinel_is_marked_unavailable_and_real_sensors_remain_valid() {
        let collector = GpuCollector::new(MockNvmlBackend {
            init: Ok(()),
            driver: Ok("566.14".to_owned()),
            count: Ok(1),
            devices: vec![Ok(RawNvmlDeviceSample {
                uuid: Ok("GPU-1234".to_owned()),
                name: Ok("NVIDIA GeForce RTX 4070 Laptop GPU".to_owned()),
                gpu_utilization: NvmlValue::Ok(0),
                memory_utilization: NvmlValue::Ok(5),
                memory_used_bytes: NvmlValue::Ok(512 * 1024 * 1024),
                memory_total_bytes: NvmlValue::Ok(8 * 1024 * 1024 * 1024),
                temperature_c: NvmlValue::Ok(0),
                core_clock_mhz: NvmlValue::Ok(210),
                power_milliwatts: NvmlValue::Ok(14_500),
                fan_speed_percent: NvmlValue::Unsupported("fanless/Optimus sleep".to_owned()),
            })],
        });
        let gpus = collector.collect(SystemTime::UNIX_EPOCH);
        assert_eq!(gpus.len(), 1);
        let gpu = &gpus[0];
        assert_eq!(gpu.status, DeviceStatus::Available);
        assert_eq!(gpu.driver_version.as_deref(), Some("566.14"));
        assert_eq!(gpu.gpu_utilization_percent.value, Some(0.0));
        assert_eq!(gpu.gpu_utilization_percent.status, ReadingStatus::Valid);
        assert_eq!(gpu.memory_utilization_percent.value, Some(5.0));
        assert_eq!(gpu.power_watts.value, Some(14.5));
        assert_eq!(gpu.temperature_celsius.value, None);
        assert!(matches!(
            gpu.temperature_celsius.status,
            ReadingStatus::Unavailable(_)
        ));
        assert!(matches!(
            gpu.fan_speed_percent.status,
            ReadingStatus::Unsupported(_)
        ));
        assert!(matches!(
            gpu.fan_speed_rpm.status,
            ReadingStatus::Unsupported(_)
        ));
    }
}
