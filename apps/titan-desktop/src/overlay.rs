//! Desktop overlay subsystem.
//!
//! This module consumes the existing telemetry mailbox. It deliberately does
//! not create hardware providers, inspect game processes, inject code, or
//! estimate frame rate.
//!
//! The native window backend is Windows-only. Other targets can load and
//! persist preferences, but enabling the native overlay is rejected.

use crate::{
    scheduler::LatestSnapshot,
    telemetry::{ReadingStatus, SensorReading, TelemetrySnapshot, Unit},
};
use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime},
};

#[cfg(windows)]
mod win32;

const STALE_AFTER: Duration = Duration::from_secs(15);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Metrics that can be selected for display.
///
/// The temperature metrics are separate so CPU and GPU temperatures can be
/// enabled independently. FPS is only populated through `PerformanceProvider`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(usize)]
#[serde(rename_all = "snake_case")]
pub enum MetricId {
    CpuUtilization = 0,
    GpuUtilization = 1,
    RamUsage = 2,
    VramUsage = 3,
    CpuTemperature = 4,
    GpuTemperature = 5,
    Fps = 6,
}

impl MetricId {
    pub const COUNT: usize = 7;

    pub const ALL: [Self; Self::COUNT] = [
        Self::CpuUtilization,
        Self::GpuUtilization,
        Self::RamUsage,
        Self::VramUsage,
        Self::CpuTemperature,
        Self::GpuTemperature,
        Self::Fps,
    ];

    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::CpuUtilization => "CPU",
            Self::GpuUtilization => "GPU",
            Self::RamUsage => "RAM",
            Self::VramUsage => "VRAM",
            Self::CpuTemperature => "CPU TEMP",
            Self::GpuTemperature => "GPU TEMP",
            Self::Fps => "FPS",
        }
    }

    const fn is_memory_pair(self) -> bool {
        matches!(self, Self::RamUsage | Self::VramUsage)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MetricStatus {
    Live,
    Stale,
    Unsupported,
    Unavailable,
    Error,
}

impl MetricStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Stale => "stale",
            Self::Unsupported => "unsupported",
            Self::Unavailable => "unavailable",
            Self::Error => "error",
        }
    }

    const fn carries_numeric_value(self) -> bool {
        matches!(self, Self::Live | Self::Stale)
    }
}

/// A number and, for RAM/VRAM, an optional total.
///
/// `value` is the used amount for RAM/VRAM and the measured amount for other
/// metrics. No value is supplied for missing, unsupported, or invalid data.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MetricValue {
    pub status: MetricStatus,
    pub value: Option<f64>,
    pub total: Option<f64>,
}

impl MetricValue {
    pub const fn new(status: MetricStatus, value: Option<f64>, total: Option<f64>) -> Self {
        Self {
            status,
            value,
            total,
        }
    }

    pub const fn unavailable() -> Self {
        Self::new(MetricStatus::Unavailable, None, None)
    }

    pub const fn unsupported() -> Self {
        Self::new(MetricStatus::Unsupported, None, None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayFrame {
    metrics: [MetricValue; MetricId::COUNT],
}

impl Default for OverlayFrame {
    fn default() -> Self {
        Self {
            metrics: [MetricValue::unavailable(); MetricId::COUNT],
        }
    }
}

impl OverlayFrame {
    pub fn metric(&self, id: MetricId) -> MetricValue {
        self.metrics[id.index()]
    }

    fn set(&mut self, id: MetricId, value: MetricValue) {
        self.metrics[id.index()] = value;
    }
}

/// An FPS observation supplied by a real frame-performance provider.
///
/// The overlay never derives FPS from refresh rate, CPU/GPU utilization, or
/// telemetry update timing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameRateSample {
    pub fps: f64,
    pub sampled_at: SystemTime,
}

/// Contract for the existing Performance subsystem.
///
/// Implementations must return promptly and must only return an observation
/// from a real frame-data source. Do not implement this trait with an estimate
/// or a timer-based guess.
pub trait PerformanceProvider: Send + Sync + 'static {
    fn latest_frame_rate(&self) -> Option<FrameRateSample>;
}

/// Project the shared hardware snapshot and, optionally, real performance
/// data into the fixed-size values used by the overlay.
///
/// Missing hardware values remain unavailable. With no Performance provider,
/// FPS is unsupported. No hardware provider is constructed here.
pub fn project_overlay_frame(
    snapshot: Option<&TelemetrySnapshot>,
    performance: Option<&dyn PerformanceProvider>,
    now: SystemTime,
) -> OverlayFrame {
    let mut frame = OverlayFrame::default();

    if let Some(snapshot) = snapshot {
        frame.set(
            MetricId::CpuUtilization,
            single_metric(snapshot.reading("cpu.utilization"), Unit::Percent, now),
        );

        let gpu_utilization = find_gpu_reading(snapshot, "gpu.utilization", &["GPU utilization"]);
        frame.set(
            MetricId::GpuUtilization,
            single_metric(gpu_utilization, Unit::Percent, now),
        );

        let ram_used = snapshot.reading("memory.physical_used");
        let ram_total = snapshot.reading("memory.physical_total");
        frame.set(MetricId::RamUsage, paired_metric(ram_used, ram_total, now));

        let (vram_used, vram_total) = find_vram_pair(snapshot);
        frame.set(
            MetricId::VramUsage,
            paired_metric(vram_used, vram_total, now),
        );

        let cpu_temperature = snapshot.readings.iter().find(|reading| {
            reading.device_id.starts_with("cpu:")
                && (reading.sensor_id == "cpu.temperature"
                    || reading.sensor_id == "cpu.package_temperature"
                    || reading.display_name == "CPU temperature"
                    || reading.display_name == "CPU package temperature")
        });
        frame.set(
            MetricId::CpuTemperature,
            single_metric(cpu_temperature, Unit::Celsius, now),
        );

        let gpu_temperature = find_gpu_reading(
            snapshot,
            "gpu.temperature",
            &["GPU core temperature", "GPU temperature"],
        );
        frame.set(
            MetricId::GpuTemperature,
            single_metric(gpu_temperature, Unit::Celsius, now),
        );
    }

    frame.set(MetricId::Fps, project_fps(performance, now));

    frame
}

fn find_gpu_reading<'a>(
    snapshot: &'a TelemetrySnapshot,
    sensor_id: &str,
    display_names: &[&str],
) -> Option<&'a SensorReading> {
    snapshot.readings.iter().find(|reading| {
        reading.device_id.starts_with("gpu:")
            && (reading.sensor_id == sensor_id
                || display_names
                    .iter()
                    .any(|name| reading.display_name == *name))
    })
}

fn find_vram_pair(
    snapshot: &TelemetrySnapshot,
) -> (Option<&SensorReading>, Option<&SensorReading>) {
    let is_used = |reading: &&SensorReading| {
        reading.device_id.starts_with("gpu:")
            && (reading.sensor_id == "gpu.memory_used"
                || reading.sensor_id == "gpu.vram_used"
                || reading.display_name == "GPU memory used")
    };
    let is_total = |reading: &&SensorReading| {
        reading.sensor_id == "gpu.memory_total"
            || reading.sensor_id == "gpu.vram_total"
            || reading.display_name == "GPU memory total"
    };

    let used = snapshot.readings.iter().find(is_used);
    let total = used.and_then(|used_reading| {
        snapshot
            .readings
            .iter()
            .find(|reading| reading.device_id == used_reading.device_id && is_total(&reading))
    });

    (used, total)
}

fn project_fps(performance: Option<&dyn PerformanceProvider>, now: SystemTime) -> MetricValue {
    let Some(provider) = performance else {
        return MetricValue::unsupported();
    };
    let Some(sample) = provider.latest_frame_rate() else {
        return MetricValue::unavailable();
    };

    if !sample.fps.is_finite() || sample.fps < 0.0 {
        return MetricValue::new(MetricStatus::Error, None, None);
    }
    if sample.fps == 0.0 {
        // A zero often means no frame sample was available. Do not render it
        // as a measured FPS value.
        return MetricValue::unavailable();
    }

    let status = if is_older_than(sample.sampled_at, now, STALE_AFTER) {
        MetricStatus::Stale
    } else {
        MetricStatus::Live
    };

    MetricValue::new(status, Some(sample.fps), None)
}

fn single_metric(
    reading: Option<&SensorReading>,
    expected_unit: Unit,
    now: SystemTime,
) -> MetricValue {
    let Some(reading) = reading else {
        return MetricValue::unavailable();
    };

    let status = reading_status(reading, now);
    if !status.carries_numeric_value() {
        return MetricValue::new(status, None, None);
    }

    if reading.unit != expected_unit {
        return MetricValue::new(MetricStatus::Error, None, None);
    }

    let Some(value) = reading.value.filter(|value| value.is_finite()) else {
        return MetricValue::new(MetricStatus::Error, None, None);
    };

    let valid = match expected_unit {
        Unit::Percent => (0.0..=100.0).contains(&value),
        Unit::Celsius => value > 0.0 && value <= 150.0,
        Unit::Bytes => value >= 0.0,
        Unit::Megahertz | Unit::Watts | Unit::RevolutionsPerMinute => value >= 0.0,
    };

    if !valid {
        if expected_unit == Unit::Celsius && value <= 0.0 {
            // Defense in depth for legacy providers that still report a
            // zero-degree no-sensor sentinel as Valid.
            return MetricValue::unavailable();
        }
        return MetricValue::new(MetricStatus::Error, None, None);
    }

    MetricValue::new(status, Some(value), None)
}

fn paired_metric(
    used: Option<&SensorReading>,
    total: Option<&SensorReading>,
    now: SystemTime,
) -> MetricValue {
    let used_value = single_metric(used, Unit::Bytes, now);
    let total_value = single_metric(total, Unit::Bytes, now);
    let status = combine_status(used_value.status, total_value.status);

    if !status.carries_numeric_value() {
        return MetricValue::new(status, None, None);
    }

    match (used_value.value, total_value.value) {
        (Some(used), Some(total)) if total > 0.0 && used <= total => {
            MetricValue::new(status, Some(used), Some(total))
        }
        (Some(_), Some(total)) if total <= 0.0 => MetricValue::new(MetricStatus::Error, None, None),
        (Some(_), Some(_)) => MetricValue::new(MetricStatus::Error, None, None),
        _ => MetricValue::new(MetricStatus::Error, None, None),
    }
}

fn combine_status(left: MetricStatus, right: MetricStatus) -> MetricStatus {
    for status in [
        MetricStatus::Error,
        MetricStatus::Unsupported,
        MetricStatus::Unavailable,
        MetricStatus::Stale,
        MetricStatus::Live,
    ] {
        if left == status || right == status {
            return status;
        }
    }
    MetricStatus::Unavailable
}

fn reading_status(reading: &SensorReading, now: SystemTime) -> MetricStatus {
    match &reading.status {
        ReadingStatus::Valid => {
            if is_older_than(reading.timestamp, now, STALE_AFTER) {
                MetricStatus::Stale
            } else {
                MetricStatus::Live
            }
        }
        ReadingStatus::Stale(_) => MetricStatus::Stale,
        ReadingStatus::Unsupported(_) => MetricStatus::Unsupported,
        ReadingStatus::Unavailable(_) => MetricStatus::Unavailable,
        ReadingStatus::Error(_) => MetricStatus::Error,
    }
}

fn is_older_than(sampled_at: SystemTime, now: SystemTime, threshold: Duration) -> bool {
    now.duration_since(sampled_at)
        .map(|age| age > threshold)
        .unwrap_or(false)
}

/// Position in device-independent pixels relative to the selected monitor's
/// work-area top-left. A missing monitor ID means “primary monitor”.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayPosition {
    pub monitor_id: Option<String>,
    pub x_dip: i32,
    pub y_dip: i32,
}

impl Default for OverlayPosition {
    fn default() -> Self {
        Self {
            monitor_id: None,
            x_dip: 16,
            y_dip: 16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayPreferences {
    pub enabled: bool,
    #[serde(default = "default_visible")]
    pub visible: bool,
    pub opacity: u8,
    pub position: OverlayPosition,
    pub selected_metrics: Vec<MetricId>,
}

impl Default for OverlayPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            visible: true,
            opacity: 220,
            position: OverlayPosition::default(),
            selected_metrics: vec![
                MetricId::CpuUtilization,
                MetricId::GpuUtilization,
                MetricId::RamUsage,
                MetricId::GpuTemperature,
            ],
        }
    }
}

fn default_visible() -> bool {
    true
}

impl OverlayPreferences {
    /// Load a separate overlay preferences file. A missing file means defaults.
    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }

        let contents = fs::read_to_string(path)
            .with_context(|| format!("could not read overlay preferences at {}", path.display()))?;
        let mut preferences: Self = toml::from_str(&contents).with_context(|| {
            format!("could not parse overlay preferences at {}", path.display())
        })?;
        preferences.normalize();
        Ok(preferences)
    }

    /// Atomically save preferences through a sibling temporary file.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        let mut normalized = self.clone();
        normalized.normalize();

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).with_context(|| {
                format!(
                    "could not create overlay preferences directory {}",
                    parent.display()
                )
            })?;
        }

        let contents = toml::to_string_pretty(&normalized)
            .context("could not serialize overlay preferences")?;
        let temp_path = temporary_path(path);

        fs::write(&temp_path, contents)
            .with_context(|| format!("could not write {}", temp_path.display()))?;

        if let Err(error) = fs::rename(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(error).with_context(|| {
                format!(
                    "could not replace overlay preferences at {}",
                    path.display()
                )
            });
        }

        Ok(())
    }

    fn normalize(&mut self) {
        let mut seen = 0u16;
        self.selected_metrics.retain(|metric| {
            let bit = 1u16 << metric.index();
            if seen & bit != 0 {
                false
            } else {
                seen |= bit;
                true
            }
        });

        self.position.x_dip = self.position.x_dip.clamp(-100_000, 100_000);
        self.position.y_dip = self.position.y_dip.clamp(-100_000, 100_000);

        if let Some(monitor_id) = &self.position.monitor_id {
            let trimmed = monitor_id.trim();
            if trimmed.is_empty() || trimmed.len() > 128 || trimmed.chars().any(char::is_control) {
                self.position.monitor_id = None;
            } else if trimmed != monitor_id {
                self.position.monitor_id = Some(trimmed.to_owned());
            }
        }
    }
}

fn temporary_path(path: &Path) -> PathBuf {
    let serial = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.{}.tmp", std::process::id(), serial));
    PathBuf::from(name)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub struct RectI {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI {
    pub fn width(self) -> i32 {
        self.right.saturating_sub(self.left).max(0)
    }

    pub fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top).max(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonitorInfo {
    /// On Windows this is the stable device name, such as `\\.\DISPLAY1`.
    pub id: String,
    pub bounds: RectI,
    pub work_area: RectI,
    pub dpi_x: u32,
    pub dpi_y: u32,
    pub primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverlayWindowLayout {
    pub rect: RectI,
    pub dpi_x: u32,
    pub dpi_y: u32,
}

const OVERLAY_WIDTH_DIP: i32 = 320;
const OVERLAY_PADDING_DIP: i32 = 12;
const OVERLAY_LINE_HEIGHT_DIP: i32 = 22;

pub fn dip_to_px(dip: i32, dpi: u32) -> i32 {
    let dpi = i64::from(dpi.max(1));
    let scaled = i64::from(dip) * dpi;
    // Round to the nearest pixel (half away from zero) instead of
    // truncating: 10 DIP at 120 DPI is 12.5 px and must land on pixel 13.
    let pixels = if scaled >= 0 {
        (scaled + 48) / 96
    } else {
        (scaled - 48) / 96
    };
    pixels.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Resolve a stored monitor ID against the current topology. If the stored
/// monitor was removed, use the primary monitor, then the first available
/// monitor. The stored ID itself is not rewritten.
pub fn resolve_window_layout(
    position: &OverlayPosition,
    metric_count: usize,
    monitors: &[MonitorInfo],
) -> Option<OverlayWindowLayout> {
    let monitor = position
        .monitor_id
        .as_deref()
        .and_then(|id| monitors.iter().find(|monitor| monitor.id == id))
        .or_else(|| monitors.iter().find(|monitor| monitor.primary))
        .or_else(|| monitors.first())?;

    Some(compute_window_layout(position, metric_count, monitor))
}

pub fn compute_window_layout(
    position: &OverlayPosition,
    metric_count: usize,
    monitor: &MonitorInfo,
) -> OverlayWindowLayout {
    let dpi_x = monitor.dpi_x.max(1);
    let dpi_y = monitor.dpi_y.max(1);
    let mut work_area = monitor.work_area;

    if work_area.width() == 0 || work_area.height() == 0 {
        work_area = monitor.bounds;
    }

    let work_width = work_area.width().max(1);
    let work_height = work_area.height().max(1);
    let rows = metric_count.clamp(1, MetricId::COUNT) as i32;
    let height_dip = OVERLAY_PADDING_DIP * 2 + rows * OVERLAY_LINE_HEIGHT_DIP;

    let width = dip_to_px(OVERLAY_WIDTH_DIP, dpi_x).max(1).min(work_width);
    let height = dip_to_px(height_dip, dpi_y).max(1).min(work_height);

    let requested_left = work_area
        .left
        .saturating_add(dip_to_px(position.x_dip, dpi_x));
    let requested_top = work_area
        .top
        .saturating_add(dip_to_px(position.y_dip, dpi_y));
    let max_left = work_area.right.saturating_sub(width).max(work_area.left);
    let max_top = work_area.bottom.saturating_sub(height).max(work_area.top);

    let left = requested_left.clamp(work_area.left, max_left);
    let top = requested_top.clamp(work_area.top, max_top);

    OverlayWindowLayout {
        rect: RectI {
            left,
            top,
            right: left.saturating_add(width),
            bottom: top.saturating_add(height),
        },
        dpi_x,
        dpi_y,
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct WindowEvents {
    display_changed: bool,
    quit: bool,
}

trait OverlayWindowBackend {
    fn set_visible(&mut self, visible: bool) -> Result<()>;
    fn set_always_on_top(&mut self) -> Result<()>;
    fn set_opacity(&mut self, opacity: u8) -> Result<()>;
    fn set_layout(&mut self, layout: OverlayWindowLayout) -> Result<()>;
    fn set_frame(&mut self, frame: &OverlayFrame, selected: &[MetricId]) -> Result<()>;
    fn poll_messages(&mut self) -> WindowEvents;
    fn close(&mut self);
}

fn apply_window_preferences(
    window: &mut impl OverlayWindowBackend,
    preferences: &OverlayPreferences,
    monitors: &[MonitorInfo],
) -> Result<()> {
    window.set_always_on_top()?;
    window.set_opacity(preferences.opacity)?;

    let Some(layout) = resolve_window_layout(
        &preferences.position,
        preferences.selected_metrics.len(),
        monitors,
    ) else {
        window.set_visible(false)?;
        return Ok(());
    };

    window.set_layout(layout)?;
    window.set_visible(preferences.enabled && preferences.visible)
}

struct ControlState {
    preferences: OverlayPreferences,
    revision: u64,
    shutdown: bool,
}

struct Shared {
    control: Mutex<ControlState>,
    persistence: Mutex<()>,
    last_error: Mutex<Option<String>>,
}

fn store_runtime_error(shared: &Shared, error: Option<String>) {
    if let Ok(mut last_error) = shared.last_error.lock() {
        *last_error = error;
    }
}

#[derive(Clone)]
pub struct OverlayController {
    shared: Arc<Shared>,
    preferences_path: Arc<PathBuf>,
}

impl OverlayController {
    pub fn preferences(&self) -> Result<OverlayPreferences> {
        let state = self
            .shared
            .control
            .lock()
            .map_err(|_| anyhow!("overlay control state lock was poisoned"))?;
        Ok(state.preferences.clone())
    }

    pub fn set_enabled(&self, enabled: bool) -> Result<()> {
        if enabled && !cfg!(windows) {
            bail!("the native desktop overlay backend is currently implemented for Windows only");
        }

        self.update_preferences(|preferences| preferences.enabled = enabled)
    }

    pub fn set_visible(&self, visible: bool) -> Result<()> {
        self.update_preferences(|preferences| preferences.visible = visible)
    }

    pub fn set_opacity(&self, opacity: u8) -> Result<()> {
        self.update_preferences(|preferences| preferences.opacity = opacity)
    }

    /// Set the position in device-independent pixels relative to the selected
    /// monitor's work-area top-left. The native backend clamps it on-screen.
    pub fn set_position(&self, x_dip: i32, y_dip: i32) -> Result<()> {
        self.update_preferences(|preferences| {
            preferences.position.x_dip = x_dip;
            preferences.position.y_dip = y_dip;
        })
    }

    pub fn set_monitor_id(&self, monitor_id: Option<String>) -> Result<()> {
        self.update_preferences(|preferences| {
            preferences.position.monitor_id = monitor_id;
        })
    }

    pub fn set_metric_selected(&self, metric: MetricId, selected: bool) -> Result<()> {
        self.update_preferences(|preferences| {
            if selected {
                if !preferences.selected_metrics.contains(&metric) {
                    preferences.selected_metrics.push(metric);
                }
            } else {
                preferences
                    .selected_metrics
                    .retain(|selected_metric| *selected_metric != metric);
            }
        })
    }

    pub fn set_metrics(&self, metrics: &[MetricId]) -> Result<()> {
        self.update_preferences(|preferences| {
            preferences.selected_metrics.clear();
            preferences.selected_metrics.extend_from_slice(metrics);
        })
    }

    /// Enumerate monitors using the native backend. On non-Windows targets,
    /// this returns an empty list.
    pub fn available_monitors(&self) -> Result<Vec<MonitorInfo>> {
        #[cfg(windows)]
        {
            win32::enumerate_monitors()
        }
        #[cfg(not(windows))]
        {
            Ok(Vec::new())
        }
    }

    fn update_preferences(&self, update: impl FnOnce(&mut OverlayPreferences)) -> Result<()> {
        {
            let mut state = self
                .shared
                .control
                .lock()
                .map_err(|_| anyhow!("overlay control state lock was poisoned"))?;

            if state.shutdown {
                bail!("overlay runtime has shut down");
            }

            update(&mut state.preferences);
            state.preferences.normalize();
            state.revision = state.revision.wrapping_add(1);
        }

        // Serialize writes so concurrent control callbacks cannot leave an
        // older preference revision on disk.
        let _persistence_guard = self
            .shared
            .persistence
            .lock()
            .map_err(|_| anyhow!("overlay persistence lock was poisoned"))?;
        let latest_preferences = {
            let state = self
                .shared
                .control
                .lock()
                .map_err(|_| anyhow!("overlay control state lock was poisoned"))?;
            state.preferences.clone()
        };

        latest_preferences
            .save_to(&self.preferences_path)
            .with_context(|| {
                format!(
                    "overlay settings changed in memory but could not be saved to {}",
                    self.preferences_path.display()
                )
            })
    }
}

/// Owns the bounded overlay worker and its native window lifecycle.
pub struct OverlayRuntime {
    controller: OverlayController,
    thread: Option<JoinHandle<()>>,
    finished: Option<Receiver<()>>,
}

impl OverlayRuntime {
    pub fn start(
        telemetry: LatestSnapshot,
        performance: Option<Arc<dyn PerformanceProvider>>,
    ) -> Result<Self> {
        let path = crate::config::AppConfig::default_directory()?.join("overlay.toml");
        Self::start_with_path(path, telemetry, performance)
    }

    /// Start with an explicit preferences path. Use a separate `overlay.toml`
    /// file instead of rewriting `settings.toml`; this avoids clobbering
    /// fields owned by `AppConfig`.
    pub fn start_with_path(
        path: impl AsRef<Path>,
        telemetry: LatestSnapshot,
        performance: Option<Arc<dyn PerformanceProvider>>,
    ) -> Result<Self> {
        let preferences_path = path.as_ref().to_path_buf();
        let preferences = OverlayPreferences::load_from(&preferences_path)?;
        let initially_enabled = preferences.enabled;

        let shared = Arc::new(Shared {
            control: Mutex::new(ControlState {
                preferences,
                revision: 0,
                shutdown: false,
            }),
            persistence: Mutex::new(()),
            last_error: Mutex::new(None),
        });

        let controller = OverlayController {
            shared: Arc::clone(&shared),
            preferences_path: Arc::new(preferences_path),
        };

        #[cfg(windows)]
        let (thread, finished) = {
            let thread_shared = Arc::clone(&shared);
            let (finished_tx, finished_rx) = mpsc::sync_channel(1);

            let thread = thread::Builder::new()
                .name("titan-overlay".to_owned())
                .spawn(move || {
                    let worker_shared = Arc::clone(&thread_shared);
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        win32::run(telemetry, performance, worker_shared);
                    }));

                    if outcome.is_err() {
                        tracing::error!("overlay worker panicked");
                        store_runtime_error(
                            &thread_shared,
                            Some("overlay worker panicked".to_owned()),
                        );
                    }

                    let _ = finished_tx.send(());
                })
                .context("could not spawn the TITAN overlay thread")?;

            (Some(thread), Some(finished_rx))
        };

        #[cfg(not(windows))]
        let (thread, finished) = {
            let _ = (telemetry, performance);
            if initially_enabled {
                store_runtime_error(
                    &shared,
                    Some("native overlay window backend is only implemented on Windows".into()),
                );
            }
            (None, None)
        };

        Ok(Self {
            controller,
            thread,
            finished,
        })
    }

    pub fn controller(&self) -> OverlayController {
        self.controller.clone()
    }

    pub fn last_error(&self) -> Option<String> {
        self.controller
            .shared
            .last_error
            .lock()
            .ok()
            .and_then(|error| error.clone())
    }

    pub const fn is_supported() -> bool {
        cfg!(windows)
    }

    /// Request shutdown and wait for the local window thread. The timeout
    /// prevents an application shutdown from hanging indefinitely.
    pub fn shutdown(&mut self) {
        {
            let mut state = self
                .controller
                .shared
                .control
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.shutdown = true;
            state.revision = state.revision.wrapping_add(1);
        }

        let Some(thread) = self.thread.take() else {
            return;
        };

        let completed = self
            .finished
            .as_ref()
            .map(|finished| finished.recv_timeout(SHUTDOWN_TIMEOUT));

        match completed {
            Some(Ok(())) | Some(Err(mpsc::RecvTimeoutError::Disconnected)) => {
                if thread.join().is_err() {
                    tracing::warn!("overlay thread panicked during shutdown");
                }
            }
            Some(Err(mpsc::RecvTimeoutError::Timeout)) => {
                tracing::warn!("overlay thread did not stop before timeout; detaching it");
                drop(thread);
            }
            None => {
                drop(thread);
            }
        }

        self.finished = None;
    }
}

impl Drop for OverlayRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::{SensorReading, TelemetrySnapshot};
    use std::{
        env,
        sync::{Arc, Mutex},
        time::UNIX_EPOCH,
    };

    struct FakeBackend {
        created: bool,
        borderless: bool,
        transparent_background: bool,
        visible: bool,
        topmost: bool,
        opacity: u8,
        layout: Option<OverlayWindowLayout>,
        last_frame: Option<OverlayFrame>,
        closed: bool,
    }

    impl FakeBackend {
        fn create() -> Self {
            Self {
                created: true,
                borderless: true,
                transparent_background: true,
                visible: false,
                topmost: false,
                opacity: 255,
                layout: None,
                last_frame: None,
                closed: false,
            }
        }
    }

    impl OverlayWindowBackend for FakeBackend {
        fn set_visible(&mut self, visible: bool) -> Result<()> {
            self.visible = visible;
            Ok(())
        }

        fn set_always_on_top(&mut self) -> Result<()> {
            self.topmost = true;
            Ok(())
        }

        fn set_opacity(&mut self, opacity: u8) -> Result<()> {
            self.opacity = opacity;
            Ok(())
        }

        fn set_layout(&mut self, layout: OverlayWindowLayout) -> Result<()> {
            self.layout = Some(layout);
            Ok(())
        }

        fn set_frame(&mut self, frame: &OverlayFrame, _selected: &[MetricId]) -> Result<()> {
            self.last_frame = Some(*frame);
            Ok(())
        }

        fn poll_messages(&mut self) -> WindowEvents {
            WindowEvents::default()
        }

        fn close(&mut self) {
            self.closed = true;
            self.visible = false;
        }
    }

    fn monitor(
        id: &str,
        bounds: RectI,
        work_area: RectI,
        dpi_x: u32,
        dpi_y: u32,
        primary: bool,
    ) -> MonitorInfo {
        MonitorInfo {
            id: id.to_owned(),
            bounds,
            work_area,
            dpi_x,
            dpi_y,
            primary,
        }
    }

    fn sample_snapshot(now: SystemTime) -> TelemetrySnapshot {
        let readings = vec![
            SensorReading::valid(
                "cpu:system",
                "cpu.utilization",
                "CPU utilization",
                42.0,
                Unit::Percent,
                "shared telemetry test",
                now,
            ),
            SensorReading::valid(
                "gpu:test",
                "gpu.utilization",
                "GPU utilization",
                71.0,
                Unit::Percent,
                "shared telemetry test",
                now,
            ),
            SensorReading::valid(
                "memory:system",
                "memory.physical_used",
                "Physical memory used",
                8.0 * 1_073_741_824.0,
                Unit::Bytes,
                "shared telemetry test",
                now,
            ),
            SensorReading::valid(
                "memory:system",
                "memory.physical_total",
                "Physical memory total",
                32.0 * 1_073_741_824.0,
                Unit::Bytes,
                "shared telemetry test",
                now,
            ),
            SensorReading::valid(
                "gpu:test",
                "gpu.memory_used",
                "GPU memory used",
                4.0 * 1_073_741_824.0,
                Unit::Bytes,
                "shared telemetry test",
                now,
            ),
            SensorReading::valid(
                "gpu:test",
                "gpu.memory_total",
                "GPU memory total",
                8.0 * 1_073_741_824.0,
                Unit::Bytes,
                "shared telemetry test",
                now,
            ),
            SensorReading::valid(
                "gpu:test",
                "gpu.temperature",
                "GPU core temperature",
                63.0,
                Unit::Celsius,
                "shared telemetry test",
                now,
            ),
        ];

        TelemetrySnapshot {
            sampled_at: now,
            devices: Vec::new(),
            readings,
            summary: "test snapshot".to_owned(),
        }
    }

    struct FixedPerformanceProvider(Option<FrameRateSample>);

    impl PerformanceProvider for FixedPerformanceProvider {
        fn latest_frame_rate(&self) -> Option<FrameRateSample> {
            self.0
        }
    }

    fn unique_path() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        env::temp_dir()
            .join(format!("titan-overlay-test-{}-{nonce}", std::process::id()))
            .join("overlay.toml")
    }

    #[test]
    fn window_creation_is_borderless_layered_and_initially_hidden() {
        let fake = FakeBackend::create();

        assert!(fake.created);
        assert!(fake.borderless);
        assert!(fake.transparent_background);
        assert!(!fake.visible);
    }

    #[test]
    fn show_and_hide_are_applied() {
        let mut fake = FakeBackend::create();
        let monitors = [monitor(
            "DISPLAY1",
            RectI {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            RectI {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            96,
            96,
            true,
        )];

        let mut preferences = OverlayPreferences::default();
        preferences.enabled = true;
        preferences.visible = true;
        apply_window_preferences(&mut fake, &preferences, &monitors).unwrap();
        assert!(fake.visible);

        preferences.visible = false;
        apply_window_preferences(&mut fake, &preferences, &monitors).unwrap();
        assert!(!fake.visible);
    }

    #[test]
    fn always_on_top_is_reasserted() {
        let mut fake = FakeBackend::create();
        let preferences = OverlayPreferences::default();

        apply_window_preferences(&mut fake, &preferences, &[]).unwrap();
        assert!(fake.topmost);
    }

    #[test]
    fn position_and_opacity_are_applied() {
        let mut fake = FakeBackend::create();
        let mut preferences = OverlayPreferences::default();
        preferences.opacity = 127;
        preferences.position.x_dip = 80;
        preferences.position.y_dip = 40;

        let monitors = [monitor(
            "DISPLAY1",
            RectI {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            RectI {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            },
            96,
            96,
            true,
        )];

        apply_window_preferences(&mut fake, &preferences, &monitors).unwrap();

        assert_eq!(fake.opacity, 127);
        assert_eq!(fake.layout.unwrap().rect.left, 80);
        assert_eq!(fake.layout.unwrap().rect.top, 40);
    }

    #[test]
    fn display_change_recomputes_layout_and_falls_back_if_monitor_was_removed() {
        let mut position = OverlayPosition {
            monitor_id: Some("DISPLAY2".into()),
            x_dip: 20,
            y_dip: 30,
        };

        let initial = [
            monitor(
                "DISPLAY1",
                RectI {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                },
                RectI {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                },
                96,
                96,
                true,
            ),
            monitor(
                "DISPLAY2",
                RectI {
                    left: 1920,
                    top: 0,
                    right: 3840,
                    bottom: 1080,
                },
                RectI {
                    left: 1920,
                    top: 0,
                    right: 3840,
                    bottom: 1040,
                },
                144,
                144,
                false,
            ),
        ];

        let before = resolve_window_layout(&position, 2, &initial).unwrap();
        assert_eq!(before.rect.left, 1950);
        assert_eq!(before.dpi_x, 144);

        let after_unplug = [initial[0].clone()];
        let after = resolve_window_layout(&position, 2, &after_unplug).unwrap();
        assert_eq!(after.rect.left, 20);
        assert_eq!(after.dpi_x, 96);

        // The old stable ID is retained so it can be selected again if the
        // display comes back.
        assert_eq!(position.monitor_id.as_deref(), Some("DISPLAY2"));
        position.monitor_id = None;
    }

    #[test]
    fn monitor_selection_supports_multiple_displays() {
        let monitors = [
            monitor(
                "DISPLAY1",
                RectI {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1080,
                },
                RectI {
                    left: 0,
                    top: 0,
                    right: 1920,
                    bottom: 1040,
                },
                96,
                96,
                true,
            ),
            monitor(
                "DISPLAY2",
                RectI {
                    left: -2560,
                    top: 0,
                    right: 0,
                    bottom: 1440,
                },
                RectI {
                    left: -2560,
                    top: 0,
                    right: 0,
                    bottom: 1400,
                },
                120,
                120,
                false,
            ),
        ];

        let position = OverlayPosition {
            monitor_id: Some("DISPLAY2".into()),
            x_dip: 10,
            y_dip: 10,
        };
        let layout = resolve_window_layout(&position, 3, &monitors).unwrap();
        assert_eq!(layout.rect.left, -2547);
        assert_eq!(layout.dpi_x, 120);
    }

    #[test]
    fn dpi_scales_position_and_window_geometry() {
        assert_eq!(dip_to_px(100, 144), 150);

        let target = monitor(
            "DISPLAY1",
            RectI {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1440,
            },
            RectI {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1400,
            },
            144,
            144,
            true,
        );
        let position = OverlayPosition {
            monitor_id: None,
            x_dip: 20,
            y_dip: 30,
        };
        let layout = compute_window_layout(&position, 2, &target);

        assert_eq!(layout.rect.left, 30);
        assert_eq!(layout.rect.top, 45);
        assert_eq!(layout.rect.width(), 480);
        assert_eq!(layout.dpi_y, 144);
    }

    #[test]
    fn missing_metrics_are_not_rendered_as_zero_and_fps_is_unsupported_without_provider() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let frame = project_overlay_frame(None, None, now);

        let cpu = frame.metric(MetricId::CpuUtilization);
        assert_eq!(cpu.status, MetricStatus::Unavailable);
        assert_eq!(cpu.value, None);

        let fps = frame.metric(MetricId::Fps);
        assert_eq!(fps.status, MetricStatus::Unsupported);
        assert_eq!(fps.value, None);
    }

    #[test]
    fn hardware_metrics_come_from_the_existing_snapshot() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let snapshot = sample_snapshot(now);
        let frame = project_overlay_frame(Some(&snapshot), None, now);

        assert_eq!(frame.metric(MetricId::CpuUtilization).value, Some(42.0));
        assert_eq!(frame.metric(MetricId::GpuUtilization).value, Some(71.0));
        assert_eq!(
            frame.metric(MetricId::RamUsage),
            MetricValue::new(
                MetricStatus::Live,
                Some(8.0 * 1_073_741_824.0),
                Some(32.0 * 1_073_741_824.0)
            )
        );
        assert_eq!(
            frame.metric(MetricId::VramUsage).value,
            Some(4.0 * 1_073_741_824.0)
        );
        assert_eq!(frame.metric(MetricId::GpuTemperature).value, Some(63.0));
        assert_eq!(
            frame.metric(MetricId::Fps).status,
            MetricStatus::Unsupported
        );
    }

    #[test]
    fn fps_is_copied_only_from_the_performance_provider() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let provider = FixedPerformanceProvider(Some(FrameRateSample {
            fps: 153.4,
            sampled_at: now,
        }));

        let frame = project_overlay_frame(None, Some(&provider), now);
        assert_eq!(frame.metric(MetricId::Fps).value, Some(153.4));
        assert_eq!(frame.metric(MetricId::Fps).status, MetricStatus::Live);
    }

    #[test]
    fn zero_degree_temperature_sentinel_is_unavailable() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let zero = SensorReading::valid(
            "gpu:test",
            "gpu.temperature",
            "GPU core temperature",
            0.0,
            Unit::Celsius,
            "test provider",
            now,
        );
        let snapshot = TelemetrySnapshot {
            sampled_at: now,
            devices: Vec::new(),
            readings: vec![zero],
            summary: "test".into(),
        };

        let frame = project_overlay_frame(Some(&snapshot), None, now);
        let temperature = frame.metric(MetricId::GpuTemperature);
        assert_eq!(temperature.status, MetricStatus::Unavailable);
        assert_eq!(temperature.value, None);
    }

    #[test]
    fn preferences_round_trip_and_deduplicate_metrics() {
        let path = unique_path();
        let mut preferences = OverlayPreferences::default();
        preferences.enabled = true;
        preferences.opacity = 111;
        preferences.selected_metrics = vec![MetricId::Fps, MetricId::CpuUtilization, MetricId::Fps];

        preferences.save_to(&path).unwrap();
        let loaded = OverlayPreferences::load_from(&path).unwrap();

        assert!(loaded.enabled);
        assert_eq!(loaded.opacity, 111);
        assert_eq!(
            loaded.selected_metrics,
            vec![MetricId::Fps, MetricId::CpuUtilization]
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn shutdown_is_idempotent() {
        let path = unique_path();
        let telemetry: LatestSnapshot = Arc::new(Mutex::new(None));

        let mut runtime = OverlayRuntime::start_with_path(&path, telemetry, None).unwrap();
        runtime.shutdown();
        runtime.shutdown();

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
