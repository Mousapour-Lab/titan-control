use crate::{
    provider::HardwareProvider,
    telemetry::{DeviceClass, DeviceInfo, DeviceStatus, SensorReading, TelemetrySnapshot, Unit},
};
use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor};
use serde::Deserialize;
use std::{env, path::PathBuf, time::SystemTime};
use tracing::debug;
use windows_sys::Win32::{
    Foundation::{FILETIME, GetLastError},
    System::{
        ProcessStatus::{
            GetPerformanceInfo, GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
            PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        },
        SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        Threading::{GetCurrentProcess, GetSystemTimes},
    },
};
use wmi::WMIConnection;

const CPU_ID: &str = "cpu:system";
const MEMORY_ID: &str = "memory:system";
const BOARD_ID: &str = "motherboard:system";
const WINDOWS_SOURCE: &str = "Windows documented APIs";

pub struct WindowsProvider {
    cpu_name: Option<String>,
    previous_cpu_times: Option<(u64, u64, u64)>,
    board_result: Result<String, String>,
    bios_result: Result<String, String>,
    storage_result: Result<Vec<StorageRecord>, String>,
    nvml: Result<Nvml, String>,
}

impl WindowsProvider {
    pub fn new() -> Self {
        let cpu_name = cpu_brand_string().filter(|name| !name.is_empty());
        let (board_result, bios_result, storage_result) = discover_wmi_inventory();
        let nvml = initialize_nvml();
        Self {
            cpu_name,
            previous_cpu_times: None,
            board_result,
            bios_result,
            storage_result,
            nvml,
        }
    }
}

impl HardwareProvider for WindowsProvider {
    fn collect(&mut self, sampled_at: SystemTime) -> TelemetrySnapshot {
        let mut devices = Vec::new();
        let mut readings = Vec::new();

        match self.cpu_name.as_deref() {
            Some(name) => devices.push(DeviceInfo {
                id: CPU_ID.to_owned(),
                class: DeviceClass::Cpu,
                name: name.to_owned(),
                status: DeviceStatus::Available,
            }),
            None => devices.push(DeviceInfo {
                id: CPU_ID.to_owned(),
                class: DeviceClass::Cpu,
                name: "CPU identity unavailable".to_owned(),
                status: DeviceStatus::Unavailable(
                    "processor brand string was not exposed".to_owned(),
                ),
            }),
        }
        collect_cpu_utilization(&mut self.previous_cpu_times, &mut readings, sampled_at);
        readings.push(SensorReading::unsupported(
            CPU_ID,
            "cpu.temperature",
            "CPU temperature",
            Unit::Celsius,
            "no verified CPU temperature provider",
            sampled_at,
            "Windows time counters and CPUID do not expose CPU temperature",
        ));
        readings.push(SensorReading::unsupported(
            CPU_ID,
            "cpu.power",
            "CPU package power",
            Unit::Watts,
            "no verified CPU power provider",
            sampled_at,
            "no supported read-only CPU power provider is configured",
        ));

        let memory_status = collect_memory(&mut readings, sampled_at);
        devices.push(DeviceInfo {
            id: MEMORY_ID.to_owned(),
            class: DeviceClass::Memory,
            name: "System physical memory".to_owned(),
            status: memory_status,
        });
        readings.push(SensorReading::unsupported(
            MEMORY_ID,
            "memory.temperature",
            "Memory temperature",
            Unit::Celsius,
            WINDOWS_SOURCE,
            sampled_at,
            "DIMM temperature is not exposed by the documented system memory counters",
        ));

        self.collect_gpu(&mut devices, &mut readings, sampled_at);
        self.append_wmi_inventory(&mut devices, &mut readings, sampled_at);

        let available_devices = devices
            .iter()
            .filter(|device| device.status == DeviceStatus::Available)
            .count();
        let summary = format!(
            "Read-only snapshot: {available_devices}/{} devices reported available; sensor support varies by driver and firmware. Target-PC comparison is still required.",
            devices.len()
        );
        TelemetrySnapshot {
            sampled_at,
            devices,
            readings,
            summary,
        }
    }
}

impl WindowsProvider {
    fn collect_gpu(
        &self,
        devices: &mut Vec<DeviceInfo>,
        readings: &mut Vec<SensorReading>,
        sampled_at: SystemTime,
    ) {
        match &self.nvml {
            Ok(nvml) => match nvml.device_count() {
                Ok(count) if count > 0 => {
                    for index in 0..count {
                        match nvml.device_by_index(index) {
                            Ok(device) => {
                                let uuid =
                                    device.uuid().unwrap_or_else(|_| format!("index-{index}"));
                                let id = format!("gpu:{uuid}");
                                let name =
                                    device.name().unwrap_or_else(|_| "NVIDIA GPU".to_owned());
                                devices.push(DeviceInfo {
                                    id: id.clone(),
                                    class: DeviceClass::Gpu,
                                    name,
                                    status: DeviceStatus::Available,
                                });
                                match device.utilization_rates() {
                                    Ok(utilization) => readings.push(SensorReading::valid(
                                        &id,
                                        format!("{id}.utilization"),
                                        "GPU utilization",
                                        f64::from(utilization.gpu),
                                        Unit::Percent,
                                        "NVIDIA NVML",
                                        sampled_at,
                                    )),
                                    Err(error) => readings.push(SensorReading::error(
                                        &id,
                                        format!("{id}.utilization"),
                                        "GPU utilization",
                                        Unit::Percent,
                                        "NVIDIA NVML",
                                        sampled_at,
                                        format!("NVML utilization query failed: {error}"),
                                    )),
                                }
                                match device.memory_info() {
                                    Ok(memory) => {
                                        readings.push(SensorReading::valid(
                                            &id,
                                            format!("{id}.memory_used"),
                                            "GPU memory used",
                                            memory.used as f64,
                                            Unit::Bytes,
                                            "NVIDIA NVML",
                                            sampled_at,
                                        ));
                                        readings.push(SensorReading::valid(
                                            &id,
                                            format!("{id}.memory_total"),
                                            "GPU memory total",
                                            memory.total as f64,
                                            Unit::Bytes,
                                            "NVIDIA NVML",
                                            sampled_at,
                                        ));
                                    }
                                    Err(error) => {
                                        for (sensor, label) in [
                                            ("memory_used", "GPU memory used"),
                                            ("memory_total", "GPU memory total"),
                                        ] {
                                            readings.push(SensorReading::error(
                                                &id,
                                                format!("{id}.{sensor}"),
                                                label,
                                                Unit::Bytes,
                                                "NVIDIA NVML",
                                                sampled_at,
                                                format!("NVML memory query failed: {error}"),
                                            ));
                                        }
                                    }
                                }
                                match device.temperature(TemperatureSensor::Gpu) {
                                    // `validated` maps a reported 0 °C to
                                    // Unavailable: on the test laptop NVML
                                    // succeeded with 0 while no live sensor
                                    // value existed, and a powered GPU cannot
                                    // be at 0 °C. The zero is never displayed
                                    // as a temperature (see telemetry tests).
                                    Ok(temperature) => readings.push(SensorReading::validated(
                                        &id,
                                        format!("{id}.temperature"),
                                        "GPU core temperature",
                                        f64::from(temperature),
                                        Unit::Celsius,
                                        "NVIDIA NVML",
                                        sampled_at,
                                    )),
                                    Err(error) => readings.push(SensorReading::error(
                                        &id,
                                        format!("{id}.temperature"),
                                        "GPU core temperature",
                                        Unit::Celsius,
                                        "NVIDIA NVML",
                                        sampled_at,
                                        format!("NVML temperature query failed: {error}"),
                                    )),
                                }
                                readings.push(SensorReading::unsupported(
                                    &id,
                                    format!("{id}.vram_temperature"),
                                    "GPU memory temperature",
                                    Unit::Celsius,
                                    "NVIDIA NVML",
                                    sampled_at,
                                    "GeForce memory-temperature support is not assumed",
                                ));
                                // Fan, power and clock are not queried yet in
                                // this milestone. They are reported as
                                // Unsupported instead of being guessed, so
                                // the Cooling & GPU page can distinguish
                                // "no provider" from a real zero reading.
                                for (suffix, label, unit) in [
                                    ("fan_rpm", "GPU fan speed", Unit::RevolutionsPerMinute),
                                    ("power", "GPU power", Unit::Watts),
                                    ("clock", "GPU core clock", Unit::Megahertz),
                                ] {
                                    readings.push(SensorReading::unsupported(
                                        &id,
                                        format!("{id}.{suffix}"),
                                        label,
                                        unit,
                                        "NVIDIA NVML",
                                        sampled_at,
                                        "not queried by this provider version; no value assumed",
                                    ));
                                }
                            }
                            Err(error) => self.push_gpu_error(
                                devices,
                                readings,
                                sampled_at,
                                format!("gpu:index-{index}"),
                                format!("NVIDIA GPU at index {index} (enumeration error)"),
                                format!("NVML device enumeration failed: {error}"),
                            ),
                        }
                    }
                }
                Ok(_) => {
                    devices.push(DeviceInfo {
                        id: "gpu:nvidia".to_owned(),
                        class: DeviceClass::Gpu,
                        name: "NVIDIA GPU".to_owned(),
                        status: DeviceStatus::Unavailable("NVML found no NVIDIA GPU".to_owned()),
                    });
                    readings.push(SensorReading::unavailable(
                        "gpu:nvidia",
                        "gpu.utilization",
                        "GPU utilization",
                        Unit::Percent,
                        "NVIDIA NVML",
                        sampled_at,
                        "NVML found no NVIDIA GPU",
                    ));
                }
                Err(error) => self.push_gpu_error(
                    devices,
                    readings,
                    sampled_at,
                    "gpu:nvidia".to_owned(),
                    "NVIDIA GPU (NVML enumeration error)".to_owned(),
                    format!("NVML device enumeration failed: {error}"),
                ),
            },
            Err(reason) => self.push_gpu_unavailable(devices, readings, sampled_at, reason.clone()),
        }
    }

    fn push_gpu_unavailable(
        &self,
        devices: &mut Vec<DeviceInfo>,
        readings: &mut Vec<SensorReading>,
        sampled_at: SystemTime,
        reason: String,
    ) {
        devices.push(DeviceInfo {
            id: "gpu:nvidia".to_owned(),
            class: DeviceClass::Gpu,
            name: "NVIDIA GPU (NVML unavailable)".to_owned(),
            status: DeviceStatus::Unavailable(reason.clone()),
        });
        for (sensor_id, name, unit) in [
            ("gpu.utilization", "GPU utilization", Unit::Percent),
            ("gpu.memory_used", "GPU memory used", Unit::Bytes),
            ("gpu.memory_total", "GPU memory total", Unit::Bytes),
            ("gpu.temperature", "GPU core temperature", Unit::Celsius),
        ] {
            readings.push(SensorReading::unavailable(
                "gpu:nvidia",
                sensor_id,
                name,
                unit,
                "NVIDIA NVML",
                sampled_at,
                reason.clone(),
            ));
        }
    }

    fn push_gpu_error(
        &self,
        devices: &mut Vec<DeviceInfo>,
        readings: &mut Vec<SensorReading>,
        sampled_at: SystemTime,
        device_id: String,
        name: String,
        reason: String,
    ) {
        devices.push(DeviceInfo {
            id: device_id.clone(),
            class: DeviceClass::Gpu,
            name,
            status: DeviceStatus::Error(reason.clone()),
        });
        for (sensor, label, unit) in [
            ("utilization", "GPU utilization", Unit::Percent),
            ("memory_used", "GPU memory used", Unit::Bytes),
            ("memory_total", "GPU memory total", Unit::Bytes),
            ("temperature", "GPU core temperature", Unit::Celsius),
        ] {
            readings.push(SensorReading::error(
                &device_id,
                format!("{device_id}.{sensor}"),
                label,
                unit,
                "NVIDIA NVML",
                sampled_at,
                reason.clone(),
            ));
        }
    }

    fn append_wmi_inventory(
        &self,
        devices: &mut Vec<DeviceInfo>,
        readings: &mut Vec<SensorReading>,
        sampled_at: SystemTime,
    ) {
        match &self.board_result {
            Ok(board) => {
                devices.push(DeviceInfo {
                    id: BOARD_ID.to_owned(),
                    class: DeviceClass::Motherboard,
                    name: board.clone(),
                    status: DeviceStatus::Available,
                });
                readings.push(SensorReading::unsupported(
                    BOARD_ID,
                    "motherboard.temperature",
                    "Motherboard temperature",
                    Unit::Celsius,
                    "Windows WMI identity provider",
                    sampled_at,
                    "WMI identity classes do not expose a verified motherboard sensor reading",
                ));
                readings.push(SensorReading::unsupported(
                    BOARD_ID,
                    "motherboard.fan_rpm",
                    "Motherboard fan speed",
                    Unit::RevolutionsPerMinute,
                    "no board-specific sensor provider",
                    sampled_at,
                    "fan sensors and control depend on the exact board, firmware, and provider",
                ));
            }
            Err(error) => devices.push(DeviceInfo {
                id: BOARD_ID.to_owned(),
                class: DeviceClass::Motherboard,
                name: "Motherboard identity unavailable".to_owned(),
                status: DeviceStatus::Error(error.clone()),
            }),
        }

        match &self.bios_result {
            Ok(bios) => devices.push(DeviceInfo {
                id: "bios:system".to_owned(),
                class: DeviceClass::Motherboard,
                name: bios.clone(),
                status: DeviceStatus::Available,
            }),
            Err(error) => devices.push(DeviceInfo {
                id: "bios:system".to_owned(),
                class: DeviceClass::Motherboard,
                name: "BIOS identity unavailable".to_owned(),
                status: DeviceStatus::Error(error.clone()),
            }),
        }

        match &self.storage_result {
            Ok(storage) if !storage.is_empty() => {
                for (index, disk) in storage.iter().enumerate() {
                    let id = match disk
                        .device_id
                        .as_deref()
                        .filter(|value| !value.trim().is_empty())
                    {
                        Some(device_id) => format!("storage:{device_id}"),
                        None => format!("storage:{index}"),
                    };
                    let display_name = [disk.manufacturer.as_deref(), disk.model.as_deref()]
                        .into_iter()
                        .flatten()
                        .filter(|part| !part.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join(" ");
                    let display_name = if display_name.is_empty() {
                        "Storage device".to_owned()
                    } else {
                        display_name
                    };
                    devices.push(DeviceInfo {
                        id: id.clone(),
                        class: DeviceClass::Storage,
                        name: display_name,
                        status: DeviceStatus::Available,
                    });
                    if let Some(size) = disk.size_bytes {
                        readings.push(SensorReading::valid(
                            &id,
                            format!("{id}.capacity"),
                            "Physical device capacity",
                            size as f64,
                            Unit::Bytes,
                            "Windows WMI Win32_DiskDrive",
                            sampled_at,
                        ));
                    }
                    if let Some(bus) = disk
                        .interface_type
                        .as_deref()
                        .filter(|value| !value.is_empty())
                    {
                        debug!(device = %id, interface = %bus, "storage interface discovered");
                    }
                    readings.push(SensorReading::unsupported(
                        &id,
                        format!("{id}.temperature"),
                        "Storage temperature",
                        Unit::Celsius,
                        "Windows WMI Win32_DiskDrive inventory",
                        sampled_at,
                        "drive temperature is not reported by this identity query; device-specific read-only sensor support is pending",
                    ));
                }
            }
            Ok(_) => devices.push(DeviceInfo {
                id: "storage:inventory".to_owned(),
                class: DeviceClass::Storage,
                name: "No physical storage devices returned by WMI".to_owned(),
                status: DeviceStatus::Unavailable(
                    "WMI query succeeded but returned no disk rows".to_owned(),
                ),
            }),
            Err(error) => devices.push(DeviceInfo {
                id: "storage:inventory".to_owned(),
                class: DeviceClass::Storage,
                name: "Storage inventory unavailable".to_owned(),
                status: DeviceStatus::Error(error.clone()),
            }),
        }
    }
}

fn collect_cpu_utilization(
    previous: &mut Option<(u64, u64, u64)>,
    readings: &mut Vec<SensorReading>,
    sampled_at: SystemTime,
) {
    match read_system_times() {
        Ok(current) => {
            let reading = if let Some(previous) = previous.replace(current) {
                let delta_idle = current.0.checked_sub(previous.0);
                let delta_kernel = current.1.checked_sub(previous.1);
                let delta_user = current.2.checked_sub(previous.2);
                match (delta_idle, delta_kernel, delta_user) {
                    (Some(idle), Some(kernel), Some(user)) => match kernel.checked_add(user) {
                        Some(total) if total > 0 && idle <= total => {
                            let busy = total - idle;
                            SensorReading::valid(
                                CPU_ID,
                                "cpu.utilization",
                                "System CPU time busy",
                                busy as f64 * 100.0 / total as f64,
                                Unit::Percent,
                                "Windows GetSystemTimes",
                                sampled_at,
                            )
                        }
                        _ => SensorReading::unavailable(
                            CPU_ID,
                            "cpu.utilization",
                            "System CPU time busy",
                            Unit::Percent,
                            "Windows GetSystemTimes",
                            sampled_at,
                            "invalid or zero time interval; sampling baseline reset",
                        ),
                    },
                    _ => SensorReading::unavailable(
                        CPU_ID,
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
                    CPU_ID,
                    "cpu.utilization",
                    "System CPU time busy",
                    Unit::Percent,
                    "Windows GetSystemTimes",
                    sampled_at,
                    "first sample establishes a baseline",
                )
            };
            readings.push(reading);
        }
        Err(error) => {
            *previous = None;
            readings.push(SensorReading::error(
                CPU_ID,
                "cpu.utilization",
                "System CPU time busy",
                Unit::Percent,
                "Windows GetSystemTimes",
                sampled_at,
                error,
            ));
        }
    }
}

fn read_system_times() -> Result<(u64, u64, u64), String> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: all pointers refer to writable FILETIME values for the duration of the API call.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    if ok == 0 {
        // SAFETY: GetLastError is read immediately after the failed Win32 API call.
        return Err(format!(
            "GetSystemTimes failed with Win32 error {}",
            unsafe { GetLastError() }
        ));
    }
    Ok((
        filetime_to_u64(idle),
        filetime_to_u64(kernel),
        filetime_to_u64(user),
    ))
}

fn filetime_to_u64(value: FILETIME) -> u64 {
    (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime)
}

fn collect_memory(readings: &mut Vec<SensorReading>, sampled_at: SystemTime) -> DeviceStatus {
    let mut status = DeviceStatus::Available;
    let mut memory = unsafe { std::mem::zeroed::<MEMORYSTATUSEX>() };
    memory.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: MEMORYSTATUSEX is zero-initialized and dwLength is set as required by Win32.
    if unsafe { GlobalMemoryStatusEx(&mut memory) } == 0 {
        let error = format!("GlobalMemoryStatusEx failed with Win32 error {}", unsafe {
            GetLastError()
        });
        status = DeviceStatus::Error(error.clone());
        for (sensor_id, label) in [
            ("memory.physical_total", "Physical memory total"),
            ("memory.physical_available", "Physical memory available"),
            ("memory.physical_used", "Physical memory used"),
        ] {
            readings.push(SensorReading::error(
                MEMORY_ID,
                sensor_id,
                label,
                Unit::Bytes,
                WINDOWS_SOURCE,
                sampled_at,
                error.clone(),
            ));
        }
    } else {
        let total = memory.ullTotalPhys;
        let available = memory.ullAvailPhys;
        if available > total {
            status = DeviceStatus::Error(
                "Windows reported available physical memory greater than total".to_owned(),
            );
            readings.push(SensorReading::valid(
                MEMORY_ID,
                "memory.physical_total",
                "Physical memory total",
                total as f64,
                Unit::Bytes,
                WINDOWS_SOURCE,
                sampled_at,
            ));
            readings.push(SensorReading::error(
                MEMORY_ID,
                "memory.physical_available",
                "Physical memory available",
                Unit::Bytes,
                WINDOWS_SOURCE,
                sampled_at,
                "invalid Windows memory counters: available exceeds total",
            ));
            readings.push(SensorReading::error(
                MEMORY_ID,
                "memory.physical_used",
                "Physical memory used",
                Unit::Bytes,
                WINDOWS_SOURCE,
                sampled_at,
                "invalid Windows memory counters: available exceeds total",
            ));
        } else {
            readings.push(SensorReading::valid(
                MEMORY_ID,
                "memory.physical_total",
                "Physical memory total",
                total as f64,
                Unit::Bytes,
                WINDOWS_SOURCE,
                sampled_at,
            ));
            readings.push(SensorReading::valid(
                MEMORY_ID,
                "memory.physical_available",
                "Physical memory available",
                available as f64,
                Unit::Bytes,
                WINDOWS_SOURCE,
                sampled_at,
            ));
            readings.push(SensorReading::valid(
                MEMORY_ID,
                "memory.physical_used",
                "Physical memory used (total minus available)",
                (total - available) as f64,
                Unit::Bytes,
                WINDOWS_SOURCE,
                sampled_at,
            ));
        }
    }

    let mut performance = unsafe { std::mem::zeroed::<PERFORMANCE_INFORMATION>() };
    performance.cb = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
    let performance_size = performance.cb;
    // SAFETY: PERFORMANCE_INFORMATION is zero-initialized and cb is set as required by Win32.
    if unsafe { GetPerformanceInfo(&mut performance, performance_size) } == 0 {
        let error = format!("GetPerformanceInfo failed with Win32 error {}", unsafe {
            GetLastError()
        });
        for (sensor_id, label) in [
            ("memory.commit_used", "System commit charge"),
            ("memory.commit_limit", "System commit limit"),
            ("memory.commit_available", "Available system commit"),
        ] {
            readings.push(SensorReading::error(
                MEMORY_ID,
                sensor_id,
                label,
                Unit::Bytes,
                "Windows GetPerformanceInfo",
                sampled_at,
                error.clone(),
            ));
        }
        if status == DeviceStatus::Available {
            status = DeviceStatus::Error(error);
        }
    } else if performance.PageSize == 0 || performance.CommitTotal > performance.CommitLimit {
        let error = "invalid page size or commit counters from Windows";
        for (sensor_id, label) in [
            ("memory.commit_used", "System commit charge"),
            ("memory.commit_limit", "System commit limit"),
            ("memory.commit_available", "Available system commit"),
        ] {
            readings.push(SensorReading::error(
                MEMORY_ID,
                sensor_id,
                label,
                Unit::Bytes,
                "Windows GetPerformanceInfo",
                sampled_at,
                error,
            ));
        }
        if status == DeviceStatus::Available {
            status = DeviceStatus::Error(error.to_owned());
        }
    } else {
        let page_size = performance.PageSize as u64;
        readings.push(SensorReading::valid(
            MEMORY_ID,
            "memory.commit_used",
            "System commit charge",
            (performance.CommitTotal as u64 * page_size) as f64,
            Unit::Bytes,
            "Windows GetPerformanceInfo",
            sampled_at,
        ));
        readings.push(SensorReading::valid(
            MEMORY_ID,
            "memory.commit_limit",
            "System commit limit",
            (performance.CommitLimit as u64 * page_size) as f64,
            Unit::Bytes,
            "Windows GetPerformanceInfo",
            sampled_at,
        ));
        readings.push(SensorReading::valid(
            MEMORY_ID,
            "memory.commit_available",
            "Available system commit",
            ((performance.CommitLimit - performance.CommitTotal) as u64 * page_size) as f64,
            Unit::Bytes,
            "Windows GetPerformanceInfo",
            sampled_at,
        ));
    }

    let process = unsafe { GetCurrentProcess() };
    let mut process_memory = unsafe { std::mem::zeroed::<PROCESS_MEMORY_COUNTERS_EX>() };
    process_memory.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let process_memory_size = process_memory.cb;
    // SAFETY: process is the documented pseudo-handle for this process and the EX structure begins with the base structure.
    let process_ok = unsafe {
        GetProcessMemoryInfo(
            process,
            &mut process_memory as *mut PROCESS_MEMORY_COUNTERS_EX as *mut PROCESS_MEMORY_COUNTERS,
            process_memory_size,
        )
    };
    if process_ok == 0 {
        readings.push(SensorReading::error(
            "process:titan",
            "process.working_set",
            "TITAN process working set",
            Unit::Bytes,
            "Windows GetProcessMemoryInfo",
            sampled_at,
            format!("GetProcessMemoryInfo failed with Win32 error {}", unsafe {
                GetLastError()
            }),
        ));
    } else {
        readings.push(SensorReading::valid(
            "process:titan",
            "process.working_set",
            "TITAN process working set",
            process_memory.WorkingSetSize as f64,
            Unit::Bytes,
            "Windows GetProcessMemoryInfo",
            sampled_at,
        ));
    }
    status
}

fn cpu_brand_string() -> Option<String> {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::__cpuid;
        let maximum = __cpuid(0x8000_0000).eax;
        if maximum < 0x8000_0004 {
            return None;
        }
        let mut bytes = Vec::with_capacity(48);
        for leaf in 0x8000_0002..=0x8000_0004 {
            let registers = __cpuid(leaf);
            for register in [registers.eax, registers.ebx, registers.ecx, registers.edx] {
                bytes.extend_from_slice(&register.to_le_bytes());
            }
        }
        return String::from_utf8(bytes)
            .ok()
            .map(|text| text.trim_matches('\0').trim().to_owned());
    }
    #[allow(unreachable_code)]
    None
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BaseboardRow {
    manufacturer: Option<String>,
    product: Option<String>,
    model: Option<String>,
    version: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BiosRow {
    manufacturer: Option<String>,
    #[serde(rename = "SMBIOSBIOSVersion")]
    smbios_bios_version: Option<String>,
    bios_version: Option<Vec<String>>,
    release_date: Option<String>,
    #[serde(rename = "SMBIOSPresent")]
    smbios_present: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DiskDriveRow {
    manufacturer: Option<String>,
    model: Option<String>,
    interface_type: Option<String>,
    size: Option<u64>,
    device_id: Option<String>,
}

#[derive(Debug, Clone)]
struct StorageRecord {
    manufacturer: Option<String>,
    model: Option<String>,
    interface_type: Option<String>,
    size_bytes: Option<u64>,
    device_id: Option<String>,
}

fn discover_wmi_inventory() -> (
    Result<String, String>,
    Result<String, String>,
    Result<Vec<StorageRecord>, String>,
) {
    let connection = match WMIConnection::new() {
        Ok(connection) => connection,
        Err(error) => {
            let error = format!("could not connect to local WMI ROOT\\CIMV2: {error}");
            return (Err(error.clone()), Err(error.clone()), Err(error));
        }
    };

    let board = connection
        .raw_query::<BaseboardRow>(
            "SELECT Manufacturer, Product, Model, Version FROM Win32_BaseBoard",
        )
        .map_err(|error| format!("Win32_BaseBoard query failed: {error}"))
        .and_then(|rows| {
            rows.into_iter()
                .next()
                .ok_or_else(|| "Win32_BaseBoard query returned no rows".to_owned())
        })
        .map(|row| {
            let label = [row.manufacturer, row.product, row.model, row.version]
                .into_iter()
                .flatten()
                .map(|part| part.trim().to_owned())
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            if label.is_empty() {
                "Motherboard reported by firmware (model unavailable)".to_owned()
            } else {
                label
            }
        });
    let bios = connection
        .raw_query::<BiosRow>("SELECT Manufacturer, SMBIOSBIOSVersion, BIOSVersion, ReleaseDate, SMBIOSPresent FROM Win32_BIOS")
        .map_err(|error| format!("Win32_BIOS query failed: {error}"))
        .and_then(|rows| rows.into_iter().next().ok_or_else(|| "Win32_BIOS query returned no rows".to_owned()))
        .map(|row| {
            let mut parts = Vec::new();
            if let Some(manufacturer) = row.manufacturer.filter(|value| !value.trim().is_empty()) { parts.push(manufacturer); }
            if let Some(version) = row.smbios_bios_version.filter(|value| !value.trim().is_empty()) { parts.push(version); }
            if let Some(versions) = row.bios_version.filter(|versions| !versions.is_empty()) { parts.push(versions.join(", ")); }
            if let Some(release_date) = row.release_date.filter(|value| !value.trim().is_empty()) { parts.push(release_date); }
            if row.smbios_present == Some(false) { parts.push("SMBIOS unavailable".to_owned()); }
            if parts.is_empty() { "BIOS reported by firmware (version unavailable)".to_owned() } else { parts.join(" · ") }
        });
    let board_result = board;
    let bios_result = bios;

    let storage = connection
        .raw_query::<DiskDriveRow>(
            "SELECT Manufacturer, Model, InterfaceType, Size, DeviceID FROM Win32_DiskDrive",
        )
        .map_err(|error| format!("Win32_DiskDrive query failed: {error}"))
        .map(|rows| {
            rows.into_iter()
                .map(|row| StorageRecord {
                    manufacturer: row.manufacturer,
                    model: row.model,
                    interface_type: row.interface_type,
                    size_bytes: row.size,
                    device_id: row.device_id,
                })
                .collect()
        });

    (board_result, bios_result, storage)
}

fn initialize_nvml() -> Result<Nvml, String> {
    let path = nvml_library_path().ok_or_else(|| {
        "nvml.dll was not found in NVIDIA's documented Windows locations".to_owned()
    })?;
    Nvml::builder()
        .lib_path(path.as_os_str())
        .init()
        .map_err(|error| format!("NVML initialization failed: {error}"))
}

fn nvml_library_path() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(program_files) = env::var_os("ProgramW6432").or_else(|| env::var_os("ProgramFiles"))
    {
        candidates.push(
            PathBuf::from(program_files)
                .join("NVIDIA Corporation")
                .join("NVSMI")
                .join("nvml.dll"),
        );
    }
    if let Some(system_root) = env::var_os("SystemRoot") {
        candidates.push(PathBuf::from(system_root).join("System32").join("nvml.dll"));
    }
    candidates.into_iter().find(|candidate| candidate.is_file())
}
