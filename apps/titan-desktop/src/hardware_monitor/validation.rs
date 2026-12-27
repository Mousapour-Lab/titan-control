//! Sensor data-integrity validation, source metadata checks, and staleness tracking.

use crate::telemetry::{ReadingStatus, SensorReading, TelemetrySnapshot, Unit};
use std::time::{Duration, SystemTime};

/// Validates a raw provider value via [`SensorReading::validated`] while
/// guaranteeing non-empty source metadata.
#[allow(clippy::too_many_arguments)]
pub fn validate_reading(
    device_id: impl Into<String>,
    sensor_id: impl Into<String>,
    display_name: impl Into<String>,
    value: f64,
    unit: Unit,
    source: impl Into<String>,
    timestamp: SystemTime,
) -> SensorReading {
    let source = source.into();
    let normalized_source = if source.trim().is_empty() {
        "unspecified provider".to_owned()
    } else {
        source
    };

    SensorReading::validated(
        device_id,
        sensor_id,
        display_name,
        value,
        unit,
        normalized_source,
        timestamp,
    )
}

/// Policy for transitioning previously valid readings into [`ReadingStatus::Stale`]
/// once their sample age exceeds `max_age`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StalenessPolicy {
    pub max_age: Duration,
}

impl StalenessPolicy {
    pub const fn new(max_age: Duration) -> Self {
        Self { max_age }
    }

    /// Marks a reading as [`ReadingStatus::Stale`] if it is currently `Valid`
    /// and older than `max_age` relative to `now`. Preserves `value` and `timestamp`.
    pub fn apply_to_reading(&self, reading: &mut SensorReading, now: SystemTime, reason: &str) {
        if reading.status != ReadingStatus::Valid {
            return;
        }
        if let Ok(age) = now.duration_since(reading.timestamp)
            && age > self.max_age
        {
            reading.status = ReadingStatus::Stale(format!(
                "{reason} (last sampled {} ms ago)",
                age.as_millis()
            ));
        }
    }

    /// Marks any expired `Valid` readings in `snapshot` as `Stale` while
    /// leaving `Unsupported`, `Unavailable`, and `Error` readings unchanged.
    pub fn apply_to_snapshot(
        &self,
        mut snapshot: TelemetrySnapshot,
        now: SystemTime,
        reason: &str,
    ) -> TelemetrySnapshot {
        for reading in &mut snapshot.readings {
            self.apply_to_reading(reading, now, reason);
        }
        snapshot
    }
}

/// Retains the most recent [`TelemetrySnapshot`] so callers can surface
/// explicitly marked stale readings during transient collection failures
/// without fabricating values or rewriting original timestamps.
#[derive(Debug, Default)]
pub struct SnapshotCache {
    last_snapshot: Option<TelemetrySnapshot>,
}

impl SnapshotCache {
    pub fn new() -> Self {
        Self {
            last_snapshot: None,
        }
    }

    pub fn update(&mut self, snapshot: TelemetrySnapshot) {
        self.last_snapshot = Some(snapshot);
    }

    pub fn stale_fallback(&self, reason: impl Into<String>) -> Option<TelemetrySnapshot> {
        self.last_snapshot
            .as_ref()
            .cloned()
            .map(|snapshot| snapshot.into_stale(reason))
    }

    #[allow(dead_code)]
    pub fn latest(&self) -> Option<&TelemetrySnapshot> {
        self.last_snapshot.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_celsius_never_validates_as_live_temperature() {
        let reading = validate_reading(
            "gpu:0",
            "gpu:0.temperature",
            "GPU core temperature",
            0.0,
            Unit::Celsius,
            "NVIDIA NVML",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(reading.value, None);
        assert!(matches!(reading.status, ReadingStatus::Unavailable(_)));
    }

    #[test]
    fn implausible_high_temperature_is_rejected_as_error() {
        let reading = validate_reading(
            "gpu:0",
            "gpu:0.temperature",
            "GPU core temperature",
            175.0,
            Unit::Celsius,
            "NVIDIA NVML",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(reading.value, None);
        assert!(matches!(reading.status, ReadingStatus::Error(_)));
    }

    #[test]
    fn blank_source_is_normalized() {
        let reading = validate_reading(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            12.5,
            Unit::Percent,
            "   ",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(reading.source, "unspecified provider");
        assert_eq!(reading.status, ReadingStatus::Valid);
    }

    #[test]
    fn staleness_policy_marks_expired_valid_readings_and_preserves_timestamps() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let t1 = t0 + Duration::from_secs(15);
        let policy = StalenessPolicy::new(Duration::from_secs(10));

        let mut valid = validate_reading(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            42.0,
            Unit::Percent,
            "Windows GetSystemTimes",
            t0,
        );
        let mut unsupported = SensorReading::unsupported(
            "cpu:system",
            "cpu.temperature",
            "CPU temperature",
            Unit::Celsius,
            "no verified CPU temperature provider",
            t0,
            "not exposed",
        );

        policy.apply_to_reading(&mut valid, t1, "sampling delayed");
        policy.apply_to_reading(&mut unsupported, t1, "sampling delayed");

        assert_eq!(valid.value, Some(42.0));
        assert_eq!(valid.timestamp, t0);
        assert!(matches!(valid.status, ReadingStatus::Stale(_)));

        assert_eq!(unsupported.value, None);
        assert!(matches!(unsupported.status, ReadingStatus::Unsupported(_)));
    }

    #[test]
    fn snapshot_cache_marks_prior_snapshot_stale_on_fallback() {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(50);
        let mut cache = SnapshotCache::new();
        let snap = TelemetrySnapshot {
            sampled_at: t0,
            devices: vec![],
            readings: vec![validate_reading(
                "memory:system",
                "memory.physical_percent",
                "Physical memory used (%)",
                65.0,
                Unit::Percent,
                "Windows GlobalMemoryStatusEx",
                t0,
            )],
            summary: "ok".to_owned(),
        };
        cache.update(snap);

        let stale = cache
            .stale_fallback("transient provider failure")
            .expect("cached snapshot exists");
        let reading = stale
            .reading("memory.physical_percent")
            .expect("reading exists");
        assert_eq!(reading.value, Some(65.0));
        assert_eq!(reading.timestamp, t0);
        assert!(matches!(reading.status, ReadingStatus::Stale(_)));
    }
}
