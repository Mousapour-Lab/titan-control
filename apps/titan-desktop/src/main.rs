mod config;
mod provider;
mod providers;
mod scheduler;
mod state;
mod telemetry;

use anyhow::{Context, Result};
use config::AppConfig;
use scheduler::{SamplingMode, SamplingWorker};
use slint::{ComponentHandle, Timer, TimerMode};
use state::{AppEvent, AppState, Page};
use std::time::{Duration, Instant, SystemTime};
use telemetry::{DeviceClass, DeviceStatus, ReadingStatus, SensorReading, TelemetrySnapshot};
use tracing::{info, warn};
use tracing_subscriber::EnvFilter;

slint::include_modules!();

fn main() -> Result<()> {
    initialize_logging()?;
    info!(
        app = "TITAN Control",
        version = env!("CARGO_PKG_VERSION"),
        "starting application"
    );

    let config = AppConfig::load().context("failed to load application configuration")?;
    info!(language = %config.language, start_minimized = config.start_minimized, "configuration loaded");
    if config.launch_at_startup {
        warn!("launch-at-startup is configured but not implemented in this milestone");
    }

    let ui = MainWindow::new().context("failed to create Slint window")?;
    ui.set_module_notice("Read-only discovery is active where a platform provider is available; target-PC validation is pending.".into());
    let ui_weak = ui.as_weak();
    let mut state = AppState::default();
    ui.on_navigate(move |page_id| {
        let Some(page) = Page::from_id(page_id) else {
            warn!(page_id, "ignored invalid navigation request");
            return;
        };

        state.dispatch(AppEvent::Navigate(page));
        let current_page = state.current_page();
        info!(page = current_page.title(), "navigation changed");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_active_page(current_page.id());
            ui.set_active_page_title(current_page.title().into());
            ui.set_module_notice(module_notice(current_page).into());
        } else {
            warn!("window closed before navigation update");
        }
    });

    let (latest_snapshot, worker) = SamplingWorker::start(SamplingMode::Normal)
        .context("failed to start bounded telemetry worker")?;
    let ui_weak = ui.as_weak();
    let timer = Timer::default();
    let mut last_snapshot: Option<TelemetrySnapshot> = None;
    let mut last_update = Instant::now();
    let mut stale_notice_shown = false;
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let snapshot = match latest_snapshot.lock() {
            Ok(mut slot) => slot.take(),
            Err(_) => {
                warn!("telemetry mailbox lock poisoned; UI update skipped");
                None
            }
        };
        if let Some(snapshot) = snapshot {
            last_update = Instant::now();
            stale_notice_shown = false;
            if let Some(ui) = ui_weak.upgrade() {
                apply_snapshot(&ui, &snapshot, false);
            }
            last_snapshot = Some(snapshot);
        } else if !stale_notice_shown
            && last_update.elapsed() >= SamplingMode::Normal.interval() * 3
        {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(snapshot) = last_snapshot.as_ref() {
                    apply_snapshot(&ui, snapshot, true);
                } else {
                    apply_no_snapshot(&ui);
                }
            }
            stale_notice_shown = true;
        }
    });

    info!(
        sampling_interval_seconds = SamplingMode::Normal.interval().as_secs(),
        "desktop shell and read-only telemetry pipeline ready"
    );
    let result = ui.run().context("Slint event loop failed");
    timer.stop();
    drop(worker);
    info!("application shutdown complete");
    result
}

fn initialize_logging() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .try_init()
        .map_err(|error| anyhow::anyhow!("failed to initialize structured logging: {error}"))
}

fn module_notice(page: Page) -> &'static str {
    match page {
        Page::Overview => {
            "Read-only provider data is provisional until compared with independent tools on the target PC."
        }
        _ => {
            "This section is reserved for a later milestone; read-only hardware sampling remains active."
        }
    }
}

fn apply_snapshot(ui: &MainWindow, snapshot: &TelemetrySnapshot, is_stale: bool) {
    let cpu = snapshot.reading("cpu.utilization");
    let (cpu_value, cpu_status) = format_percent(cpu);
    ui.set_cpu_value(cpu_value.into());
    ui.set_cpu_status(with_freshness(cpu, cpu_status, is_stale).into());

    let gpu = snapshot.readings.iter().find(|reading| {
        reading.device_id.starts_with("gpu:") && reading.display_name == "GPU utilization"
    });
    let (gpu_value, gpu_status) = format_percent(gpu);
    ui.set_gpu_value(gpu_value.into());
    ui.set_gpu_status(with_freshness(gpu, gpu_status, is_stale).into());

    let used = snapshot.reading("memory.physical_used");
    let total = snapshot.reading("memory.physical_total");
    let available = snapshot.reading("memory.physical_available");
    let (memory_value, memory_status) = format_memory(used, total, available);
    ui.set_memory_value(memory_value.into());
    let memory_status = if is_stale && valid_value(used).is_some() && valid_value(total).is_some() {
        "Stale · last provider snapshot retained".to_owned()
    } else {
        memory_status
    };
    ui.set_memory_status(memory_status.into());

    let available_devices = snapshot
        .devices
        .iter()
        .filter(|device| device.status == DeviceStatus::Available)
        .count();
    let age_seconds = SystemTime::now()
        .duration_since(snapshot.sampled_at)
        .unwrap_or_default()
        .as_secs();
    let summary = if is_stale {
        format!(
            "Stale · last snapshot {age_seconds}s ago · {available_devices}/{} devices available · target-PC verification pending.",
            snapshot.devices.len()
        )
    } else {
        format!(
            "Snapshot {age_seconds}s ago · {available_devices}/{} devices available · not independently verified on target PC.",
            snapshot.devices.len()
        )
    };
    ui.set_telemetry_summary(summary.into());
    ui.set_inventory_summary(summarize_inventory(snapshot).into());
}

fn apply_no_snapshot(ui: &MainWindow) {
    ui.set_cpu_status("Unavailable · no telemetry snapshot received".into());
    ui.set_gpu_status("Unavailable · no telemetry snapshot received".into());
    ui.set_memory_status("Unavailable · no telemetry snapshot received".into());
    ui.set_telemetry_summary("Unavailable · telemetry worker has not delivered a snapshot.".into());
}

fn with_freshness(reading: Option<&SensorReading>, status: String, is_stale: bool) -> String {
    if is_stale
        && matches!(
            reading.map(|reading| &reading.status),
            Some(ReadingStatus::Valid)
        )
    {
        "Stale · last provider snapshot retained".to_owned()
    } else {
        status
    }
}

fn format_percent(reading: Option<&SensorReading>) -> (String, String) {
    match reading {
        Some(reading) if reading.status == ReadingStatus::Valid => match reading.value {
            Some(value) => (
                format!("{value:.0}%"),
                "Live · provider-reported".to_owned(),
            ),
            None => ("—".to_owned(), "Error · missing numeric value".to_owned()),
        },
        Some(reading) => ("—".to_owned(), status_label(&reading.status)),
        None => ("—".to_owned(), "Unavailable".to_owned()),
    }
}

fn format_memory(
    used: Option<&SensorReading>,
    total: Option<&SensorReading>,
    available: Option<&SensorReading>,
) -> (String, String) {
    let used_bytes = valid_value(used);
    let total_bytes = valid_value(total);
    let main_value = match (used_bytes, total_bytes) {
        (Some(used), Some(total)) => format!("{:.1} / {:.1} GiB", used / GIB, total / GIB),
        _ => "—".to_owned(),
    };
    let available_text = valid_value(available)
        .map(|bytes| format!("{:.1} GiB available", bytes / GIB))
        .unwrap_or_else(|| "available amount unavailable".to_owned());
    let status = match (used, total) {
        (Some(used), Some(total))
            if used.status == ReadingStatus::Valid && total.status == ReadingStatus::Valid =>
        {
            format!("{available_text} · read-only")
        }
        (Some(reading), _) if reading.status != ReadingStatus::Valid => {
            status_label(&reading.status)
        }
        (_, Some(reading)) if reading.status != ReadingStatus::Valid => {
            status_label(&reading.status)
        }
        _ => "Unavailable".to_owned(),
    };
    (main_value, status)
}

const GIB: f64 = 1_073_741_824.0;

fn valid_value(reading: Option<&SensorReading>) -> Option<f64> {
    reading.and_then(|reading| {
        if reading.status == ReadingStatus::Valid {
            reading.value
        } else {
            None
        }
    })
}

fn status_label(status: &ReadingStatus) -> String {
    match status {
        ReadingStatus::Valid => "Live · provider-reported".to_owned(),
        ReadingStatus::Stale(reason) => format!("Stale · {}", concise(reason)),
        ReadingStatus::Unsupported(reason) => format!("Unsupported · {}", concise(reason)),
        ReadingStatus::Unavailable(reason) => format!("Unavailable · {}", concise(reason)),
        ReadingStatus::Error(reason) => format!("Error · {}", concise(reason)),
    }
}

fn concise(message: &str) -> &str {
    message.split([';', '\n']).next().unwrap_or(message)
}

fn summarize_inventory(snapshot: &TelemetrySnapshot) -> String {
    let cpu = snapshot
        .devices
        .iter()
        .find(|device| device.class == DeviceClass::Cpu);
    let gpu = snapshot
        .devices
        .iter()
        .find(|device| device.class == DeviceClass::Gpu);
    let board = snapshot
        .devices
        .iter()
        .find(|device| device.class == DeviceClass::Motherboard);
    let storage_count = snapshot
        .devices
        .iter()
        .filter(|device| {
            device.class == DeviceClass::Storage && device.status == DeviceStatus::Available
        })
        .count();
    format!(
        "CPU: {} · GPU: {} · Board: {} · Storage: {storage_count} device(s)",
        short_device(cpu),
        short_device(gpu),
        short_device(board),
    )
}

fn short_device(device: Option<&telemetry::DeviceInfo>) -> String {
    match device {
        Some(device) if device.status == DeviceStatus::Available => truncate(&device.name, 26),
        Some(device) => format!(
            "{} ({})",
            truncate(&device.name, 16),
            status_word(&device.status)
        ),
        None => "unavailable".to_owned(),
    }
}

fn status_word(status: &DeviceStatus) -> &'static str {
    match status {
        DeviceStatus::Available => "available",
        DeviceStatus::Unavailable(_) => "unavailable",
        DeviceStatus::Error(_) => "error",
    }
}

fn truncate(value: &str, max_chars: usize) -> String {
    let mut chars = value.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use telemetry::Unit;

    #[test]
    fn unavailable_cpu_is_never_rendered_as_zero_percent() {
        let reading = SensorReading::unavailable(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            Unit::Percent,
            "test",
            SystemTime::UNIX_EPOCH,
            "first sample establishes a baseline",
        );
        let (value, status) = format_percent(Some(&reading));
        assert_eq!(value, "—");
        assert!(status.starts_with("Unavailable"));
    }

    #[test]
    fn real_zero_percent_remains_a_valid_reading() {
        let reading = SensorReading::valid(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            0.0,
            Unit::Percent,
            "test",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(format_percent(Some(&reading)).0, "0%");
    }

    #[test]
    fn memory_card_shows_distinct_used_total_and_available_values() {
        let at = SystemTime::UNIX_EPOCH;
        let used = SensorReading::valid(
            "memory:system",
            "memory.physical_used",
            "Used",
            8.0 * GIB,
            Unit::Bytes,
            "test",
            at,
        );
        let total = SensorReading::valid(
            "memory:system",
            "memory.physical_total",
            "Total",
            32.0 * GIB,
            Unit::Bytes,
            "test",
            at,
        );
        let available = SensorReading::valid(
            "memory:system",
            "memory.physical_available",
            "Available",
            24.0 * GIB,
            Unit::Bytes,
            "test",
            at,
        );
        let (value, status) = format_memory(Some(&used), Some(&total), Some(&available));
        assert_eq!(value, "8.0 / 32.0 GiB");
        assert!(status.contains("24.0 GiB available"));
    }
}
