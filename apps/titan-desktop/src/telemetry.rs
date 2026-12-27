use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceClass {
    Cpu,
    Gpu,
    Memory,
    Motherboard,
    Storage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
// Error is populated by platform providers; the non-Windows fallback cannot construct it.
#[allow(dead_code)]
pub enum DeviceStatus {
    Available,
    Unavailable(String),
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub class: DeviceClass,
    pub name: String,
    pub status: DeviceStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
// Some physical units are emitted only by the target Windows provider.
#[allow(dead_code)]
pub enum Unit {
    Percent,
    Bytes,
    Celsius,
    Megahertz,
    Watts,
    RevolutionsPerMinute,
}

#[derive(Debug, Clone, PartialEq, Eq)]
// Stale, unsupported, and provider-error readings are populated by target platform adapters.
#[allow(dead_code)]
pub enum ReadingStatus {
    Valid,
    Stale(String),
    Unsupported(String),
    Unavailable(String),
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SensorReading {
    pub device_id: String,
    pub sensor_id: String,
    pub display_name: String,
    pub value: Option<f64>,
    pub unit: Unit,
    pub source: String,
    pub timestamp: SystemTime,
    pub status: ReadingStatus,
}

// Constructors are shared with platform-specific adapters, which are cfg-gated on this host.
#[allow(dead_code)]
impl SensorReading {
    pub fn valid(
        device_id: impl Into<String>,
        sensor_id: impl Into<String>,
        display_name: impl Into<String>,
        value: f64,
        unit: Unit,
        source: impl Into<String>,
        timestamp: SystemTime,
    ) -> Self {
        if value.is_finite() {
            Self {
                device_id: device_id.into(),
                sensor_id: sensor_id.into(),
                display_name: display_name.into(),
                value: Some(value),
                unit,
                source: source.into(),
                timestamp,
                status: ReadingStatus::Valid,
            }
        } else {
            Self::error(
                device_id,
                sensor_id,
                display_name,
                unit,
                source,
                timestamp,
                "provider returned a non-finite number",
            )
        }
    }

    /// Builds a reading from a raw provider value, applying the data-integrity
    /// rules that distinguish *real* readings from provider sentinels:
    ///
    /// * non-finite values become `Error` (never a displayed number);
    /// * a temperature at or below 0 °C becomes `Unavailable`. A powered
    ///   component in this application cannot legitimately sit at 0 °C, and
    ///   several vendor stacks report 0 as "no sensor" while succeeding —
    ///   the laptop report of `GPU Core Temperature = 0.0 °C` with a
    ///   live-reported label is exactly this case. The zero is never shown
    ///   as a temperature and no substitute value is fabricated;
    /// * temperatures above 150 °C, negative byte counts/clocks/power/fan
    ///   values and percentages outside `0..=100` become `Error`;
    /// * a genuine 0 % utilization (or 0 bytes used) remains `Valid`,
    ///   because zero is a real measurement for those units.
    #[allow(clippy::too_many_arguments)]
    pub fn validated(
        device_id: impl Into<String>,
        sensor_id: impl Into<String>,
        display_name: impl Into<String>,
        value: f64,
        unit: Unit,
        source: impl Into<String>,
        timestamp: SystemTime,
    ) -> Self {
        if !value.is_finite() {
            return Self::error(
                device_id,
                sensor_id,
                display_name,
                unit,
                source,
                timestamp,
                "provider returned a non-finite number",
            );
        }
        match unit {
            Unit::Celsius if value <= 0.0 => Self::unavailable(
                device_id,
                sensor_id,
                display_name,
                unit,
                source,
                timestamp,
                format!(
                    "provider reported {value:.1} °C; treated as an invalid/no-sensor \
                     sentinel, not a live temperature"
                ),
            ),
            Unit::Celsius if value > 150.0 => Self::error(
                device_id,
                sensor_id,
                display_name,
                unit,
                source,
                timestamp,
                format!("provider reported an implausible temperature of {value:.1} °C"),
            ),
            Unit::Percent if !(0.0..=100.0).contains(&value) => Self::error(
                device_id,
                sensor_id,
                display_name,
                unit,
                source,
                timestamp,
                format!("provider reported an out-of-range percentage of {value:.1}%"),
            ),
            Unit::Bytes
            | Unit::Megahertz
            | Unit::Watts
            | Unit::RevolutionsPerMinute
                if value < 0.0 =>
            {
                Self::error(
                    device_id,
                    sensor_id,
                    display_name,
                    unit,
                    source,
                    timestamp,
                    format!("provider reported a negative value of {value}"),
                )
            }
            _ => Self::valid(
                device_id,
                sensor_id,
                display_name,
                value,
                unit,
                source,
                timestamp,
            ),
        }
    }

    pub fn unavailable(
        device_id: impl Into<String>,
        sensor_id: impl Into<String>,
        display_name: impl Into<String>,
        unit: Unit,
        source: impl Into<String>,
        timestamp: SystemTime,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            device_id: device_id.into(),
            sensor_id: sensor_id.into(),
            display_name: display_name.into(),
            value: None,
            unit,
            source: source.into(),
            timestamp,
            status: ReadingStatus::Unavailable(reason.into()),
        }
    }

    pub fn unsupported(
        device_id: impl Into<String>,
        sensor_id: impl Into<String>,
        display_name: impl Into<String>,
        unit: Unit,
        source: impl Into<String>,
        timestamp: SystemTime,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            device_id: device_id.into(),
            sensor_id: sensor_id.into(),
            display_name: display_name.into(),
            value: None,
            unit,
            source: source.into(),
            timestamp,
            status: ReadingStatus::Unsupported(reason.into()),
        }
    }

    pub fn error(
        device_id: impl Into<String>,
        sensor_id: impl Into<String>,
        display_name: impl Into<String>,
        unit: Unit,
        source: impl Into<String>,
        timestamp: SystemTime,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            device_id: device_id.into(),
            sensor_id: sensor_id.into(),
            display_name: display_name.into(),
            value: None,
            unit,
            source: source.into(),
            timestamp,
            status: ReadingStatus::Error(reason.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TelemetrySnapshot {
    pub sampled_at: SystemTime,
    pub devices: Vec<DeviceInfo>,
    pub readings: Vec<SensorReading>,
    pub summary: String,
}

impl TelemetrySnapshot {
    pub fn reading(&self, sensor_id: &str) -> Option<&SensorReading> {
        self.readings
            .iter()
            .find(|reading| reading.sensor_id == sensor_id)
    }

    /// Mark current numeric readings as stale while preserving their values and timestamps.
    /// Unsupported, unavailable, and error readings keep their original status.
    pub fn into_stale(mut self, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        for reading in &mut self.readings {
            if reading.status == ReadingStatus::Valid {
                reading.status = ReadingStatus::Stale(reason.clone());
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_reading_has_no_numeric_value() {
        let reading = SensorReading::unavailable(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            Unit::Percent,
            "Windows GetSystemTimes",
            SystemTime::UNIX_EPOCH,
            "first sample establishes a baseline",
        );
        assert_eq!(reading.value, None);
        assert!(matches!(reading.status, ReadingStatus::Unavailable(_)));
    }

    #[test]
    fn valid_zero_is_distinct_from_unavailable() {
        let reading = SensorReading::valid(
            "gpu:example",
            "gpu.utilization",
            "GPU utilization",
            0.0,
            Unit::Percent,
            "NVML",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(reading.value, Some(0.0));
        assert_eq!(reading.status, ReadingStatus::Valid);
    }

    #[test]
    fn provider_zero_celsius_is_an_invalid_sentinel_not_a_temperature() {
        // Regression for the laptop report: GPU core temperature 0.0 °C shown
        // as live. 0 °C must never reach the UI as a temperature reading.
        let reading = SensorReading::validated(
            "gpu:example",
            "gpu.temperature",
            "GPU core temperature",
            0.0,
            Unit::Celsius,
            "NVIDIA NVML",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(reading.value, None);
        assert!(matches!(&reading.status, ReadingStatus::Unavailable(reason) if reason.contains("sentinel")));
    }

    #[test]
    fn plausible_temperature_remains_valid() {
        let reading = SensorReading::validated(
            "gpu:example",
            "gpu.temperature",
            "GPU core temperature",
            62.5,
            Unit::Celsius,
            "NVIDIA NVML",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(reading.value, Some(62.5));
        assert_eq!(reading.status, ReadingStatus::Valid);
    }

    #[test]
    fn real_zero_utilization_remains_valid_but_implausible_values_do_not() {
        let zero = SensorReading::validated(
            "gpu:example",
            "gpu.utilization",
            "GPU utilization",
            0.0,
            Unit::Percent,
            "NVIDIA NVML",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(zero.value, Some(0.0));
        assert_eq!(zero.status, ReadingStatus::Valid);

        let over = SensorReading::validated(
            "gpu:example",
            "gpu.utilization",
            "GPU utilization",
            120.0,
            Unit::Percent,
            "NVIDIA NVML",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(over.value, None);
        assert!(matches!(over.status, ReadingStatus::Error(_)));
    }

    #[test]
    fn non_finite_values_become_errors_not_sensor_values() {
        let reading = SensorReading::valid(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            f64::NAN,
            Unit::Percent,
            "test provider",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(reading.value, None);
        assert!(matches!(reading.status, ReadingStatus::Error(_)));
    }

    #[test]
    fn stale_snapshot_preserves_values_and_original_timestamps() {
        let timestamp = SystemTime::UNIX_EPOCH;
        let reading = SensorReading::valid(
            "gpu:example",
            "gpu.utilization",
            "GPU utilization",
            0.0,
            Unit::Percent,
            "test provider",
            timestamp,
        );
        let unsupported = SensorReading::unsupported(
            "gpu:example",
            "gpu.temperature",
            "GPU temperature",
            Unit::Celsius,
            "test provider",
            timestamp,
            "not exposed",
        );
        let snapshot = TelemetrySnapshot {
            sampled_at: timestamp,
            devices: vec![],
            readings: vec![reading, unsupported],
            summary: "test".to_owned(),
        };

        let stale = snapshot.into_stale("provider paused");
        let reading = stale.reading("gpu.utilization").expect("reading exists");
        assert_eq!(reading.value, Some(0.0));
        assert_eq!(reading.timestamp, timestamp);
        assert!(matches!(&reading.status, ReadingStatus::Stale(_)));

        let unsupported = stale.reading("gpu.temperature").expect("reading exists");
        assert_eq!(unsupported.value, None);
        assert!(matches!(&unsupported.status, ReadingStatus::Unsupported(_)));
    }
}
