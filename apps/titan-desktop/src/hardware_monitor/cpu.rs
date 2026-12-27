//! CPU hardware identification and telemetry collection.
//!
//! Collects CPU model, manufacturer, core/logical processor counts, utilization
//! (via Win32 `GetSystemTimes` counter deltas), and clock speed (where supported).
//! Temperature and package power are explicitly marked `Unsupported` unless a
//! verified read-only provider is present.

use crate::{
    hardware_monitor::{model::CpuSnapshot, validation::validate_reading},
    telemetry::{DeviceStatus, SensorReading, Unit},
};
use std::time::SystemTime;

pub const CPU_DEVICE_ID: &str = "cpu:system";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CpuStaticInfo {
    pub model: Option<String>,
    pub manufacturer: Option<String>,
    pub physical_cores: Option<u32>,
    pub logical_processors: Option<u32>,
    pub max_clock_mhz: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct CpuDynamicSample {
    /// `(idle, kernel_including_idle, user)` in 100-nanosecond ticks.
    pub system_times: Result<(u64, u64, u64), String>,
    pub current_clock_mhz: Option<u32>,
}

pub trait CpuBackend: Send {
    fn static_info(&mut self) -> CpuStaticInfo;
    fn sample_dynamic(&mut self) -> CpuDynamicSample;
}

pub struct CpuCollector<B: CpuBackend> {
    backend: B,
    static_info: CpuStaticInfo,
    previous_times: Option<(u64, u64, u64)>,
}

impl<B: CpuBackend> CpuCollector<B> {
    pub fn new(mut backend: B) -> Self {
        let mut static_info = backend.static_info();
        static_info.model = clean_opt(static_info.model);
        static_info.manufacturer = clean_opt(static_info.manufacturer);
        static_info.physical_cores = static_info.physical_cores.filter(|&c| c > 0);
        static_info.logical_processors = static_info.logical_processors.filter(|&c| c > 0);
        static_info.max_clock_mhz = static_info.max_clock_mhz.filter(|&c| c > 0);

        Self {
            backend,
            static_info,
            previous_times: None,
        }
    }

    pub fn collect(&mut self, sampled_at: SystemTime) -> CpuSnapshot {
        let dynamic = self.backend.sample_dynamic();
        let status = if self.static_info.model.is_some()
            || self.static_info.manufacturer.is_some()
            || self.static_info.logical_processors.is_some()
        {
            DeviceStatus::Available
        } else {
            DeviceStatus::Unavailable("CPU identity and topology could not be read".to_owned())
        };

        let utilization_percent =
            compute_cpu_utilization(&mut self.previous_times, dynamic.system_times, sampled_at);

        let frequency_mhz = match dynamic.current_clock_mhz.filter(|&mhz| mhz > 0) {
            Some(mhz) => validate_reading(
                CPU_DEVICE_ID,
                "cpu.frequency",
                "CPU current clock",
                f64::from(mhz),
                Unit::Megahertz,
                "Windows WMI Win32_Processor",
                sampled_at,
            ),
            None => SensorReading::unavailable(
                CPU_DEVICE_ID,
                "cpu.frequency",
                "CPU current clock",
                Unit::Megahertz,
                "Windows WMI Win32_Processor",
                sampled_at,
                "CPU current clock frequency was not exposed by the provider",
            ),
        };

        let temperature_celsius = SensorReading::unsupported(
            CPU_DEVICE_ID,
            "cpu.temperature",
            "CPU temperature",
            Unit::Celsius,
            "no verified CPU temperature provider",
            sampled_at,
            "documented Windows user-mode time counters, CPUID, and WMI Win32_Processor do not expose calibrated CPU temperature",
        );

        let power_watts = SensorReading::unsupported(
            CPU_DEVICE_ID,
            "cpu.power",
            "CPU package power",
            Unit::Watts,
            "no verified CPU power provider",
            sampled_at,
            "no supported read-only user-mode CPU package power provider is configured",
        );

        CpuSnapshot {
            device_id: CPU_DEVICE_ID.to_owned(),
            status,
            model: self.static_info.model.clone(),
            manufacturer: self.static_info.manufacturer.clone(),
            physical_cores: self.static_info.physical_cores,
            logical_processors: self.static_info.logical_processors,
            max_clock_mhz: self.static_info.max_clock_mhz,
            utilization_percent,
            frequency_mhz,
            temperature_celsius,
            power_watts,
        }
    }
}

pub fn compute_cpu_utilization(
    previous: &mut Option<(u64, u64, u64)>,
    sample: Result<(u64, u64, u64), String>,
    sampled_at: SystemTime,
) -> SensorReading {
    match sample {
        Ok(current) => {
            if let Some(prev) = previous.replace(current) {
                let d_idle = current.0.checked_sub(prev.0);
                let d_kernel = current.1.checked_sub(prev.1);
                let d_user = current.2.checked_sub(prev.2);
                match (d_idle, d_kernel, d_user) {
                    (Some(idle), Some(kernel), Some(user)) => match kernel.checked_add(user) {
                        Some(total) if total > 0 && idle <= total => {
                            let busy = total - idle;
                            let pct = (busy as f64 * 100.0) / (total as f64);
                            validate_reading(
                                CPU_DEVICE_ID,
                                "cpu.utilization",
                                "System CPU time busy",
                                pct,
                                Unit::Percent,
                                "Windows GetSystemTimes",
                                sampled_at,
                            )
                        }
                        _ => SensorReading::unavailable(
                            CPU_DEVICE_ID,
                            "cpu.utilization",
                            "System CPU time busy",
                            Unit::Percent,
                            "Windows GetSystemTimes",
                            sampled_at,
                            "invalid or zero time interval; sampling baseline reset",
                        ),
                    },
                    _ => SensorReading::unavailable(
                        CPU_DEVICE_ID,
                        "cpu.utilization",
                        "System CPU time busy",
                        Unit::Percent,
                        "Windows GetSystemTimes",
                        sampled_at,
                        "system time counter reset or moved backwards; baseline reset",
                    ),
                }
            } else {
                SensorReading::unavailable(
                    CPU_DEVICE_ID,
                    "cpu.utilization",
                    "System CPU time busy",
                    Unit::Percent,
                    "Windows GetSystemTimes",
                    sampled_at,
                    "first sample establishes a baseline",
                )
            }
        }
        Err(error) => {
            *previous = None;
            SensorReading::error(
                CPU_DEVICE_ID,
                "cpu.utilization",
                "System CPU time busy",
                Unit::Percent,
                "Windows GetSystemTimes",
                sampled_at,
                error,
            )
        }
    }
}

fn clean_opt(value: Option<String>) -> Option<String> {
    value
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

#[cfg(target_os = "windows")]
pub struct WindowsCpuBackend {
    wmi_conn: Option<wmi::WMIConnection>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProcessorStaticRow {
    name: Option<String>,
    manufacturer: Option<String>,
    number_of_cores: Option<u32>,
    number_of_logical_processors: Option<u32>,
    max_clock_speed: Option<u32>,
}

#[cfg(target_os = "windows")]
#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ProcessorClockRow {
    current_clock_speed: Option<u32>,
}

#[cfg(target_os = "windows")]
impl WindowsCpuBackend {
    pub fn new() -> Self {
        let wmi_conn = wmi::WMIConnection::new().ok();
        Self { wmi_conn }
    }
}

#[cfg(target_os = "windows")]
impl Default for WindowsCpuBackend {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "windows")]
impl CpuBackend for WindowsCpuBackend {
    fn static_info(&mut self) -> CpuStaticInfo {
        let mut info = CpuStaticInfo {
            model: cpuid_brand_string(),
            manufacturer: cpuid_vendor_string(),
            physical_cores: None,
            logical_processors: std::thread::available_parallelism()
                .ok()
                .and_then(|n| u32::try_from(n.get()).ok()),
            max_clock_mhz: None,
        };

        if info.logical_processors.is_none() {
            info.logical_processors = win32_logical_processor_count();
        }

        if let Some(conn) = &self.wmi_conn
            && let Ok(rows) = conn.raw_query::<ProcessorStaticRow>(
                "SELECT Name, Manufacturer, NumberOfCores, NumberOfLogicalProcessors, MaxClockSpeed FROM Win32_Processor",
            )
            && !rows.is_empty()
        {
            if info.model.is_none() {
                info.model = rows.iter().find_map(|r| clean_opt(r.name.clone()));
            }
            if info.manufacturer.is_none() {
                info.manufacturer = rows.iter().find_map(|r| clean_opt(r.manufacturer.clone()));
            }
            let total_cores: u32 = rows.iter().filter_map(|r| r.number_of_cores).sum();
            if total_cores > 0 {
                info.physical_cores = Some(total_cores);
            }
            let total_logical: u32 = rows
                .iter()
                .filter_map(|r| r.number_of_logical_processors)
                .sum();
            if total_logical > 0 {
                info.logical_processors = Some(total_logical);
            }
            info.max_clock_mhz = rows.iter().filter_map(|r| r.max_clock_speed).max();
        }

        info
    }

    fn sample_dynamic(&mut self) -> CpuDynamicSample {
        let system_times = read_windows_system_times();
        let current_clock_mhz = self
            .wmi_conn
            .as_ref()
            .and_then(|conn| {
                conn.raw_query::<ProcessorClockRow>(
                    "SELECT CurrentClockSpeed FROM Win32_Processor",
                )
                .ok()
            })
            .and_then(|rows| rows.into_iter().filter_map(|r| r.current_clock_speed).max());

        CpuDynamicSample {
            system_times,
            current_clock_mhz,
        }
    }
}

#[cfg(target_os = "windows")]
fn cpuid_vendor_string() -> Option<String> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let leaf0 = __cpuid(0);
        let mut bytes = Vec::with_capacity(12);
        bytes.extend_from_slice(&leaf0.ebx.to_le_bytes());
        bytes.extend_from_slice(&leaf0.edx.to_le_bytes());
        bytes.extend_from_slice(&leaf0.ecx.to_le_bytes());
        return String::from_utf8(bytes)
            .ok()
            .map(|s| s.trim_matches('\0').trim().to_owned())
            .filter(|s| !s.is_empty());
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(target_os = "windows")]
fn cpuid_brand_string() -> Option<String> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let maximum = __cpuid(0x8000_0000).eax;
        if maximum < 0x8000_0004 {
            return None;
        }
        let mut bytes = Vec::with_capacity(48);
        for leaf in 0x8000_0002..=0x8000_0004 {
            let regs = __cpuid(leaf);
            for reg in [regs.eax, regs.ebx, regs.ecx, regs.edx] {
                bytes.extend_from_slice(&reg.to_le_bytes());
            }
        }
        return String::from_utf8(bytes)
            .ok()
            .map(|s| s.trim_matches('\0').trim().to_owned())
            .filter(|s| !s.is_empty());
    }
    #[allow(unreachable_code)]
    None
}

#[cfg(target_os = "windows")]
fn win32_logical_processor_count() -> Option<u32> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
    let mut info = unsafe { std::mem::zeroed::<SYSTEM_INFO>() };
    // SAFETY: `info` is a valid writable `SYSTEM_INFO` struct for the duration of the call.
    unsafe { GetSystemInfo(&mut info) };
    (info.dwNumberOfProcessors > 0).then_some(info.dwNumberOfProcessors)
}

#[cfg(target_os = "windows")]
fn read_windows_system_times() -> Result<(u64, u64, u64), String> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, GetLastError},
        System::Threading::GetSystemTimes,
    };

    fn ft_to_u64(ft: FILETIME) -> u64 {
        (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
    }

    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all pointers refer to writable FILETIME values for the duration of the call.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        // SAFETY: GetLastError is called immediately after the failed Win32 API call.
        return Err(format!(
            "GetSystemTimes failed with Win32 error {}",
            unsafe { GetLastError() }
        ));
    }
    Ok((ft_to_u64(idle), ft_to_u64(kernel), ft_to_u64(user)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::ReadingStatus;

    struct MockCpuBackend {
        static_info: CpuStaticInfo,
        samples: Vec<CpuDynamicSample>,
        idx: usize,
    }

    impl CpuBackend for MockCpuBackend {
        fn static_info(&mut self) -> CpuStaticInfo {
            self.static_info.clone()
        }

        fn sample_dynamic(&mut self) -> CpuDynamicSample {
            let sample = self.samples[self.idx].clone();
            if self.idx + 1 < self.samples.len() {
                self.idx += 1;
            }
            sample
        }
    }

    #[test]
    fn cpu_first_sample_establishes_baseline_and_second_computes_utilization() {
        let backend = MockCpuBackend {
            static_info: CpuStaticInfo {
                model: Some("AMD Ryzen 7 7800X3D".to_owned()),
                manufacturer: Some("AuthenticAMD".to_owned()),
                physical_cores: Some(8),
                logical_processors: Some(16),
                max_clock_mhz: Some(5000),
            },
            samples: vec![
                CpuDynamicSample {
                    system_times: Ok((1000, 1500, 500)),
                    current_clock_mhz: Some(4200),
                },
                CpuDynamicSample {
                    system_times: Ok((1500, 2500, 1000)), // delta total = 1500, delta idle = 500 => 66.666...%
                    current_clock_mhz: Some(4600),
                },
            ],
            idx: 0,
        };

        let mut collector = CpuCollector::new(backend);
        let t0 = SystemTime::UNIX_EPOCH;
        let first = collector.collect(t0);
        assert_eq!(first.status, DeviceStatus::Available);
        assert_eq!(first.physical_cores, Some(8));
        assert_eq!(first.logical_processors, Some(16));
        assert!(matches!(
            first.utilization_percent.status,
            ReadingStatus::Unavailable(_)
        ));
        assert_eq!(first.frequency_mhz.value, Some(4200.0));
        assert!(matches!(
            first.temperature_celsius.status,
            ReadingStatus::Unsupported(_)
        ));
        assert!(matches!(
            first.power_watts.status,
            ReadingStatus::Unsupported(_)
        ));

        let second = collector.collect(t0);
        let pct = second
            .utilization_percent
            .value
            .expect("second sample yields utilization");
        assert!((pct - (1000.0 * 100.0 / 1500.0)).abs() < 1e-6);
        assert_eq!(second.utilization_percent.status, ReadingStatus::Valid);
    }

    #[test]
    fn cpu_provider_error_resets_baseline_and_reports_error() {
        let backend = MockCpuBackend {
            static_info: CpuStaticInfo::default(),
            samples: vec![CpuDynamicSample {
                system_times: Err("GetSystemTimes failed with Win32 error 5".to_owned()),
                current_clock_mhz: None,
            }],
            idx: 0,
        };

        let mut collector = CpuCollector::new(backend);
        let snap = collector.collect(SystemTime::UNIX_EPOCH);
        assert!(matches!(snap.status, DeviceStatus::Unavailable(_)));
        assert!(matches!(
            snap.utilization_percent.status,
            ReadingStatus::Error(_)
        ));
        assert!(matches!(
            snap.frequency_mhz.status,
            ReadingStatus::Unavailable(_)
        ));
    }
}
