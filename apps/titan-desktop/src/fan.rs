//! Fan identification (Ticket 10), manual control (Ticket 11), and automatic
//! fan policy state machine (Ticket 12).
//!
//! All core logic in this module is pure and hardware-independent so it can be
//! verified on CI without a kernel driver. Hardware writes are abstracted behind
//! the [`FanBackend`] trait.

use crate::telemetry::{ReadingStatus, SensorReading, Unit};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;
use tracing::{info, warn};

/// Maximum plausible fan tachometer reading (RPM). Values above this or equal
/// to zero are treated as invalid/unavailable rather than guessed.
pub const MAX_VALID_RPM: f64 = 20_000.0;

/// Persian label shown for protected fans (CPU AIO / GPU).
pub const PROTECTED_LABEL_FA: &str = "محافظت‌شده";

/// Read status of an identified fan channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FanReadingStatus {
    Valid,
    Unavailable(String),
}

/// Identified fan channel exposed to the Hardware page (Ticket 10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanInfo {
    pub id: String,
    pub name: String,
    pub rpm: Option<u32>,
    pub status: FanReadingStatus,
    pub source: String,
    pub protected: bool,
    pub label: Option<&'static str>,
}

/// Returns `true` when a fan sensor ID or display name matches a protected
/// thermal zone (CPU AIO radiator fans, pump, or GPU fan).
pub fn is_auto_protected(sensor_id: &str, display_name: &str) -> bool {
    let id_lower = sensor_id.to_ascii_lowercase();
    let name_lower = display_name.to_ascii_lowercase();
    let keywords = ["cpu", "aio", "pump", "radiator", "gpu", "vga"];
    keywords
        .iter()
        .any(|kw| id_lower.contains(kw) || name_lower.contains(kw))
}

/// Converts a slice of [`SensorReading`]s into identified [`FanInfo`] entries.
///
/// - Only `Unit::RevolutionsPerMinute` readings are mapped.
/// - Zero, negative, non-finite, or `> MAX_VALID_RPM` values become
///   `rpm: None` with `FanReadingStatus::Unavailable`.
/// - Protected status is applied if either auto-detected or listed in
///   `manual_protected_ids`.
pub fn identify_fans(readings: &[SensorReading], manual_protected_ids: &[String]) -> Vec<FanInfo> {
    let manual_set: BTreeSet<&str> = manual_protected_ids.iter().map(String::as_str).collect();

    readings
        .iter()
        .filter(|r| r.unit == Unit::RevolutionsPerMinute)
        .map(|r| {
            let protected = manual_set.contains(r.sensor_id.as_str())
                || is_auto_protected(&r.sensor_id, &r.display_name);

            let (rpm, status) = match (&r.status, r.value) {
                (ReadingStatus::Valid, Some(v))
                    if v.is_finite() && v > 0.0 && v <= MAX_VALID_RPM =>
                {
                    (Some(v.round() as u32), FanReadingStatus::Valid)
                }
                (ReadingStatus::Valid, Some(v)) if v <= 0.0 => (
                    None,
                    FanReadingStatus::Unavailable("Zero or negative RPM reading".to_string()),
                ),
                (ReadingStatus::Valid, Some(_)) => (
                    None,
                    FanReadingStatus::Unavailable("RPM reading out of valid range".to_string()),
                ),
                (ReadingStatus::Valid, None) => (
                    None,
                    FanReadingStatus::Unavailable("Missing RPM value".to_string()),
                ),
                (ReadingStatus::Unavailable(reason), _)
                | (ReadingStatus::Unsupported(reason), _)
                | (ReadingStatus::Stale(reason), _)
                | (ReadingStatus::Error(reason), _) => {
                    (None, FanReadingStatus::Unavailable(reason.clone()))
                }
            };

            FanInfo {
                id: r.sensor_id.clone(),
                name: r.display_name.clone(),
                rpm,
                status,
                source: r.source.clone(),
                protected,
                label: protected.then_some(PROTECTED_LABEL_FA),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Ticket 11: Manual fan control
// ---------------------------------------------------------------------------

/// Safe speed limits (duty-cycle percentage) for a single fan channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanSpeedLimits {
    pub min_percent: u8,
    pub max_percent: u8,
}

impl Default for FanSpeedLimits {
    fn default() -> Self {
        Self {
            min_percent: 25,
            max_percent: 100,
        }
    }
}

/// Errors returned when attempting to change a fan's speed manually.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FanWriteError {
    FanNotFound {
        fan_id: String,
    },
    ProtectedFan {
        fan_id: String,
    },
    OutOfRange {
        fan_id: String,
        requested: u8,
        min: u8,
        max: u8,
    },
    BackendError {
        fan_id: String,
        message: String,
    },
}

/// Audit log record emitted for every manual fan speed change attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanChangeLogEntry {
    pub fan_id: String,
    pub previous_percent: Option<u8>,
    pub requested_percent: u8,
    pub succeeded: bool,
    pub note: String,
}

/// Low-level write backend abstraction for manual fan control.
pub trait FanBackend {
    fn apply_speed_percent(&mut self, fan_id: &str, percent: u8) -> Result<(), String>;
}

/// Registered controllable fan metadata.
#[derive(Debug, Clone)]
struct ManagedFan {
    protected: bool,
    limits: FanSpeedLimits,
    current_percent: Option<u8>,
}

/// Enforces protected-fan locks, min/max safety bounds, rollback on error, and
/// audit logging for manual fan control (Ticket 11).
pub struct FanControlService {
    fans: BTreeMap<String, ManagedFan>,
    log: Vec<FanChangeLogEntry>,
}

impl FanControlService {
    pub fn new() -> Self {
        Self {
            fans: BTreeMap::new(),
            log: Vec::new(),
        }
    }

    pub fn register_fan(
        &mut self,
        fan_id: impl Into<String>,
        protected: bool,
        limits: FanSpeedLimits,
        initial_percent: Option<u8>,
    ) {
        self.fans.insert(
            fan_id.into(),
            ManagedFan {
                protected,
                limits,
                current_percent: initial_percent,
            },
        );
    }

    pub fn current_speed(&self, fan_id: &str) -> Option<u8> {
        self.fans.get(fan_id).and_then(|f| f.current_percent)
    }

    pub fn change_log(&self) -> &[FanChangeLogEntry] {
        &self.log
    }

    /// Sets speed for an unprotected fan. On backend failure, the previous
    /// speed is preserved (rollback) and the failure is recorded in the log.
    pub fn set_manual_speed(
        &mut self,
        backend: &mut dyn FanBackend,
        fan_id: &str,
        requested_percent: u8,
    ) -> Result<(), FanWriteError> {
        let Some(fan) = self.fans.get_mut(fan_id) else {
            return Err(FanWriteError::FanNotFound {
                fan_id: fan_id.to_string(),
            });
        };

        let prev = fan.current_percent;

        if fan.protected {
            let note = "blocked: fan is protected".to_string();
            warn!(fan_id, requested_percent, "{note}");
            self.log.push(FanChangeLogEntry {
                fan_id: fan_id.to_string(),
                previous_percent: prev,
                requested_percent,
                succeeded: false,
                note,
            });
            return Err(FanWriteError::ProtectedFan {
                fan_id: fan_id.to_string(),
            });
        }

        if requested_percent < fan.limits.min_percent || requested_percent > fan.limits.max_percent
        {
            let note = format!(
                "blocked: requested {}% outside safe range {}%..={}%",
                requested_percent, fan.limits.min_percent, fan.limits.max_percent
            );
            warn!(fan_id, requested_percent, "{note}");
            self.log.push(FanChangeLogEntry {
                fan_id: fan_id.to_string(),
                previous_percent: prev,
                requested_percent,
                succeeded: false,
                note,
            });
            return Err(FanWriteError::OutOfRange {
                fan_id: fan_id.to_string(),
                requested: requested_percent,
                min: fan.limits.min_percent,
                max: fan.limits.max_percent,
            });
        }

        match backend.apply_speed_percent(fan_id, requested_percent) {
            Ok(()) => {
                fan.current_percent = Some(requested_percent);
                let note = format!("applied {}% (previous: {:?})", requested_percent, prev);
                info!(fan_id, requested_percent, previous = ?prev, "manual fan speed updated");
                self.log.push(FanChangeLogEntry {
                    fan_id: fan_id.to_string(),
                    previous_percent: prev,
                    requested_percent,
                    succeeded: true,
                    note,
                });
                Ok(())
            }
            Err(message) => {
                // Rollback: keep previous value unchanged.
                fan.current_percent = prev;
                let note = format!("failed and rolled back to {:?}: {}", prev, message);
                warn!(fan_id, requested_percent, error = %message, "manual fan speed failed; rolled back");
                self.log.push(FanChangeLogEntry {
                    fan_id: fan_id.to_string(),
                    previous_percent: prev,
                    requested_percent,
                    succeeded: false,
                    note,
                });
                Err(FanWriteError::BackendError {
                    fan_id: fan_id.to_string(),
                    message,
                })
            }
        }
    }
}

impl Default for FanControlService {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Ticket 12: Automatic fan policy (hysteresis + idle timer + load override)
// ---------------------------------------------------------------------------

/// Configuration for the automatic auxiliary case-fan policy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FanPolicyConfig {
    pub enabled: bool,
    pub off_below_celsius: f64,
    pub on_above_celsius: f64,
    pub idle_delay: Duration,
    pub high_load_threshold_percent: f64,
    pub active_speed_percent: u8,
    pub protected_min_speed_percent: u8,
}

impl Default for FanPolicyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            off_below_celsius: 45.0,
            on_above_celsius: 52.0,
            idle_delay: Duration::from_secs(30),
            high_load_threshold_percent: 70.0,
            active_speed_percent: 55,
            protected_min_speed_percent: 30,
        }
    }
}

/// Pure state machine state for one fan managed by the automatic policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FanPolicyState {
    Disabled,
    Running,
    WaitingToStop { cool_since_ms: u64 },
    Stopped,
}

/// Evaluates the automatic fan policy at time `now_ms` (injected clock for TDD).
///
/// Returns `(next_state, target_speed_percent)`.
/// - When disabled, returns `(FanPolicyState::Disabled, None)`.
/// - Protected fans **never** return `Some(0)` under any input.
/// - Temperatures inside the hysteresis band `[off_below, on_above]` preserve
///   the current running/stopped state to prevent oscillation.
/// - High load (`load_percent >= high_load_threshold_percent`) keeps the fan
///   running and cancels any idle-stop timer.
pub fn evaluate_fan_policy(
    config: &FanPolicyConfig,
    state: FanPolicyState,
    is_protected: bool,
    temp_celsius: f64,
    load_percent: f64,
    now_ms: u64,
) -> (FanPolicyState, Option<u8>) {
    if !config.enabled {
        return (FanPolicyState::Disabled, None);
    }

    let safe_floor = if is_protected {
        config.protected_min_speed_percent.max(1)
    } else {
        0
    };

    let active_speed = config.active_speed_percent.max(safe_floor);
    let high_load = load_percent >= config.high_load_threshold_percent;
    let is_hot = temp_celsius >= config.on_above_celsius;
    let is_cool = temp_celsius <= config.off_below_celsius;

    if is_hot || high_load {
        return (FanPolicyState::Running, Some(active_speed));
    }

    if is_protected {
        // Protected fans can never be stopped by the automatic policy.
        return (FanPolicyState::Running, Some(active_speed));
    }

    let idle_ms = config.idle_delay.as_millis() as u64;

    match state {
        FanPolicyState::Disabled => {
            if is_cool {
                (
                    FanPolicyState::WaitingToStop {
                        cool_since_ms: now_ms,
                    },
                    Some(active_speed),
                )
            } else {
                (FanPolicyState::Running, Some(active_speed))
            }
        }
        FanPolicyState::Running => {
            if is_cool {
                if idle_ms == 0 {
                    (FanPolicyState::Stopped, Some(0))
                } else {
                    (
                        FanPolicyState::WaitingToStop {
                            cool_since_ms: now_ms,
                        },
                        Some(active_speed),
                    )
                }
            } else {
                // Inside hysteresis band: keep running.
                (FanPolicyState::Running, Some(active_speed))
            }
        }
        FanPolicyState::WaitingToStop { cool_since_ms } => {
            if !is_cool {
                // Warmed up into hysteresis band or above: cancel stop timer.
                (FanPolicyState::Running, Some(active_speed))
            } else if now_ms.saturating_sub(cool_since_ms) >= idle_ms {
                (FanPolicyState::Stopped, Some(0))
            } else {
                (
                    FanPolicyState::WaitingToStop { cool_since_ms },
                    Some(active_speed),
                )
            }
        }
        FanPolicyState::Stopped => {
            // Stay stopped while cool or inside hysteresis band.
            (FanPolicyState::Stopped, Some(0))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    struct FakeBackend {
        fail: bool,
        calls: Vec<(String, u8)>,
    }

    impl FanBackend for FakeBackend {
        fn apply_speed_percent(&mut self, fan_id: &str, percent: u8) -> Result<(), String> {
            self.calls.push((fan_id.to_string(), percent));
            if self.fail {
                Err("simulated I/O error".to_string())
            } else {
                Ok(())
            }
        }
    }

    fn rpm_reading(id: &str, name: &str, value: f64) -> SensorReading {
        SensorReading::valid(
            "mb0",
            id,
            name,
            value,
            Unit::RevolutionsPerMinute,
            "SuperIO:NCT6798D",
            SystemTime::UNIX_EPOCH,
        )
    }

    // --- Ticket 10 tests ---

    #[test]
    fn maps_valid_readings_and_labels_protected_fans() {
        let readings = vec![
            rpm_reading("fan1", "CPU AIO Fan 1", 1150.0),
            rpm_reading("fan2", "GPU Fan", 1420.0),
            rpm_reading("fan3", "Case Front Fan", 820.0),
            rpm_reading("fan4", "Rear Exhaust", 760.0),
        ];
        let manual = vec!["fan4".to_string()];
        let fans = identify_fans(&readings, &manual);

        assert_eq!(fans.len(), 4);
        assert!(fans[0].protected);
        assert_eq!(fans[0].label, Some(PROTECTED_LABEL_FA));
        assert_eq!(fans[0].rpm, Some(1150));

        assert!(fans[1].protected);
        assert_eq!(fans[1].label, Some(PROTECTED_LABEL_FA));

        assert!(!fans[2].protected);
        assert_eq!(fans[2].label, None);
        assert_eq!(fans[2].rpm, Some(820));

        // Manually marked protected fan
        assert!(fans[3].protected);
        assert_eq!(fans[3].label, Some(PROTECTED_LABEL_FA));
    }

    #[test]
    fn rejects_zero_negative_and_out_of_range_rpm_as_unavailable() {
        let readings = vec![
            rpm_reading("f_zero", "Case Fan Zero", 0.0),
            rpm_reading("f_neg", "Case Fan Neg", -50.0),
            rpm_reading("f_huge", "Case Fan Huge", 99_999.0),
        ];
        let fans = identify_fans(&readings, &[]);

        for fan in fans {
            assert_eq!(fan.rpm, None);
            assert!(matches!(fan.status, FanReadingStatus::Unavailable(_)));
        }
    }

    // --- Ticket 11 tests ---

    #[test]
    fn rejects_manual_speed_change_for_protected_fan() {
        let mut svc = FanControlService::new();
        svc.register_fan("cpu_aio_1", true, FanSpeedLimits::default(), Some(50));
        let mut backend = FakeBackend {
            fail: false,
            calls: vec![],
        };

        let res = svc.set_manual_speed(&mut backend, "cpu_aio_1", 70);
        assert!(matches!(res, Err(FanWriteError::ProtectedFan { .. })));
        assert!(backend.calls.is_empty());
        assert_eq!(svc.current_speed("cpu_aio_1"), Some(50));
        assert_eq!(svc.change_log().len(), 1);
        assert!(!svc.change_log()[0].succeeded);
    }

    #[test]
    fn enforces_min_and_max_speed_limits() {
        let mut svc = FanControlService::new();
        svc.register_fan(
            "case_1",
            false,
            FanSpeedLimits {
                min_percent: 30,
                max_percent: 90,
            },
            Some(50),
        );
        let mut backend = FakeBackend {
            fail: false,
            calls: vec![],
        };

        assert!(matches!(
            svc.set_manual_speed(&mut backend, "case_1", 10),
            Err(FanWriteError::OutOfRange { .. })
        ));
        assert!(matches!(
            svc.set_manual_speed(&mut backend, "case_1", 95),
            Err(FanWriteError::OutOfRange { .. })
        ));
        assert!(svc.set_manual_speed(&mut backend, "case_1", 65).is_ok());
        assert_eq!(svc.current_speed("case_1"), Some(65));
    }

    #[test]
    fn rolls_back_to_previous_value_on_backend_error() {
        let mut svc = FanControlService::new();
        svc.register_fan("case_1", false, FanSpeedLimits::default(), Some(45));
        let mut backend = FakeBackend {
            fail: true,
            calls: vec![],
        };

        let res = svc.set_manual_speed(&mut backend, "case_1", 80);
        assert!(matches!(res, Err(FanWriteError::BackendError { .. })));
        assert_eq!(svc.current_speed("case_1"), Some(45));
        assert_eq!(svc.change_log().len(), 1);
        assert!(!svc.change_log()[0].succeeded);
    }

    // --- Ticket 12 tests ---

    #[test]
    fn hysteresis_prevents_oscillation() {
        let cfg = FanPolicyConfig {
            idle_delay: Duration::from_secs(0),
            ..FanPolicyConfig::default()
        };

        let (s1, v1) = evaluate_fan_policy(&cfg, FanPolicyState::Running, false, 48.0, 10.0, 0);
        assert_eq!(s1, FanPolicyState::Running);
        assert_eq!(v1, Some(cfg.active_speed_percent));

        let (s2, v2) = evaluate_fan_policy(&cfg, s1, false, 44.0, 10.0, 1000);
        assert_eq!(s2, FanPolicyState::Stopped);
        assert_eq!(v2, Some(0));

        // Inside hysteresis band (45..52) while stopped: must remain stopped.
        let (s3, v3) = evaluate_fan_policy(&cfg, s2, false, 49.0, 10.0, 2000);
        assert_eq!(s3, FanPolicyState::Stopped);
        assert_eq!(v3, Some(0));

        // Above 52°C: turns back on.
        let (s4, v4) = evaluate_fan_policy(&cfg, s3, false, 53.0, 10.0, 3000);
        assert_eq!(s4, FanPolicyState::Running);
        assert_eq!(v4, Some(cfg.active_speed_percent));
    }

    #[test]
    fn idle_timer_delays_stop_with_injected_clock() {
        let cfg = FanPolicyConfig {
            idle_delay: Duration::from_secs(30),
            ..FanPolicyConfig::default()
        };

        let (s1, v1) = evaluate_fan_policy(&cfg, FanPolicyState::Running, false, 40.0, 5.0, 10_000);
        assert_eq!(
            s1,
            FanPolicyState::WaitingToStop {
                cool_since_ms: 10_000
            }
        );
        assert_eq!(v1, Some(cfg.active_speed_percent));

        // Only 20s elapsed -> still waiting, fan stays on.
        let (s2, v2) = evaluate_fan_policy(&cfg, s1, false, 39.0, 5.0, 30_000);
        assert_eq!(s2, s1);
        assert_eq!(v2, Some(cfg.active_speed_percent));

        // 30s elapsed -> now stops.
        let (s3, v3) = evaluate_fan_policy(&cfg, s2, false, 39.0, 5.0, 40_000);
        assert_eq!(s3, FanPolicyState::Stopped);
        assert_eq!(v3, Some(0));
    }

    #[test]
    fn protected_fan_never_turns_off_across_temperatures() {
        let cfg = FanPolicyConfig {
            idle_delay: Duration::from_secs(0),
            ..FanPolicyConfig::default()
        };

        for temp in [0.0, 15.0, 30.0, 44.0, 48.0, 60.0, 95.0] {
            for load in [0.0, 20.0, 80.0, 100.0] {
                let (state, speed) =
                    evaluate_fan_policy(&cfg, FanPolicyState::Running, true, temp, load, 50_000);
                assert_ne!(state, FanPolicyState::Stopped);
                assert!(speed.unwrap_or(0) >= cfg.protected_min_speed_percent.max(1));
            }
        }
    }

    #[test]
    fn high_load_keeps_fan_running_even_when_cool() {
        let cfg = FanPolicyConfig {
            idle_delay: Duration::from_secs(0),
            high_load_threshold_percent: 70.0,
            ..FanPolicyConfig::default()
        };

        let (state, speed) =
            evaluate_fan_policy(&cfg, FanPolicyState::Running, false, 38.0, 85.0, 10_000);
        assert_eq!(state, FanPolicyState::Running);
        assert_eq!(speed, Some(cfg.active_speed_percent));
    }

    #[test]
    fn disabled_policy_returns_none() {
        let cfg = FanPolicyConfig {
            enabled: false,
            ..FanPolicyConfig::default()
        };
        let (state, speed) =
            evaluate_fan_policy(&cfg, FanPolicyState::Running, false, 30.0, 0.0, 1_000);
        assert_eq!(state, FanPolicyState::Disabled);
        assert_eq!(speed, None);
    }
}
