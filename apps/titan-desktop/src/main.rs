#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod dns_benchmark;
mod dns_store;
mod gaming;
mod hardware_monitor;
mod history;
mod history_store;
mod network_monitor;
mod overlay;
mod performance;
mod provider;
mod providers;
mod recording;
mod scheduler;
mod state;
mod telemetry;
mod theme;

use anyhow::{Context, Result};
use config::AppConfig;
use scheduler::{SamplingMode, SamplingWorker};
use slint::{ComponentHandle, Timer, TimerMode};
use state::{AppEvent, AppState, Page};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use telemetry::{DeviceClass, DeviceStatus, ReadingStatus, SensorReading, TelemetrySnapshot, Unit};
use theme::ThemeId;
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
    if let Ok(log_path) = log_file_path() {
        info!(log_path = %log_path.display(), "structured log destinations: this file (tee) and stderr");
    }

    let config = AppConfig::load().context("failed to load application configuration")?;
    let initial_theme = config.theme_id();
    info!(language = %config.language, start_minimized = config.start_minimized, theme = initial_theme.as_str(), "configuration loaded");
    if config.launch_at_startup {
        warn!(
            "launch-at-startup preference is stored but applying OS startup registration is not implemented in this milestone"
        );
    }
    let config_path = AppConfig::default_path().context("could not determine config path")?;

    let ui = MainWindow::new().context("failed to create Slint window")?;
    ui.set_module_notice("Read-only discovery is active where a platform provider is available; target-PC validation is pending.".into());
    // Apply the persisted theme before the first frame (restart persistence).
    ui.set_theme_id(initial_theme.id());
    ui.set_theme_name(initial_theme.display_name().into());
    ui.set_language_value(config.language.clone().into());
    ui.set_startup_enabled(config.launch_at_startup);
    ui.set_start_minimized_enabled(config.start_minimized);
    ui.set_sampling_mode(config.sampling_mode_id());
    ui.set_dns_privacy_notice(dns_benchmark::DNS_PRIVACY_NOTICE.into());
    ui.set_dns_include_candidates(config.dns_include_candidates);
    ui.set_telemetry_state("Waiting".into());
    // One shared config behind every settings callback (single GUI thread):
    // each save writes the whole file, so independent clones could clobber
    // each other's fields when a different preference is changed later.
    let config_state = Rc::new(RefCell::new(config));
    let config_path_shared = config_path.clone();

    let initial_sampling_mode = sampling_mode_from_id(config_state.borrow().sampling_mode_id());
    let (latest_snapshot, worker) = SamplingWorker::start(initial_sampling_mode)
        .context("failed to start bounded telemetry worker")?;
    let worker = Arc::new(worker);

    // Overlay (Stage 7): a separate click-through topmost window fed from
    // the same telemetry mailbox (no new hardware provider). FPS stays
    // Unsupported: no verified frame provider is connected. Preferences
    // live in overlay.toml next to settings.toml.
    let mut overlay_path = config_path.clone();
    overlay_path.set_file_name("overlay.toml");
    let mut overlay_runtime: Option<overlay::OverlayRuntime> =
        match overlay::OverlayRuntime::start_with_path(
            overlay_path,
            Arc::clone(&latest_snapshot),
            None,
        ) {
            Ok(runtime) => Some(runtime),
            Err(error) => {
                warn!(%error, "overlay runtime could not be started; overlay stays unavailable");
                None
            }
        };
    let overlay_controller: Option<overlay::OverlayController> = overlay_runtime
        .as_ref()
        .map(overlay::OverlayRuntime::controller);

    // Network monitor (Stage 2): read-only IP Helper sampling on its own
    // thread; the GUI timer only drains the mailbox. Sampling every 3 s
    // keeps counter rates meaningful without busy polling. The thread is
    // process-lifetime (there is no runtime stop from the UI in this stage).
    let network_mailbox: Arc<Mutex<Option<Arc<network_monitor::NetworkSnapshot>>>> =
        Arc::new(Mutex::new(None));
    {
        let mailbox = Arc::clone(&network_mailbox);
        let spawned = std::thread::Builder::new()
            .name("titan-network".to_owned())
            .spawn(move || {
                let mut monitor = network_monitor::NetworkMonitor::new();
                loop {
                    let snapshot = Arc::new(monitor.sample());
                    if let Ok(mut slot) = mailbox.lock() {
                        *slot = Some(snapshot);
                    }
                    std::thread::sleep(Duration::from_secs(3));
                }
            });
        if let Err(error) = spawned {
            warn!(%error, "network monitor thread could not be started; network counters stay Unavailable");
        }
    }
    let current_sampling_mode = Rc::new(std::cell::Cell::new(initial_sampling_mode));
    // Adaptive sampling (Stage 4): remembers the mode to restore after a
    // game session ends. Any manual mode change clears it (user wins).
    let gaming_auto_restore: Rc<RefCell<Option<SamplingMode>>> = Rc::new(RefCell::new(None));

    let dns_state = Rc::new(RefCell::new(DnsUiState {
        running: false,
        cancel: None,
        include_candidates: config_state.borrow().dns_include_candidates,
        events_rx: None,
    }));

    let ui_weak = ui.as_weak();
    // Shared between the navigation and theme callbacks (single GUI thread).
    let state = Rc::new(RefCell::new(AppState::default()));
    state.borrow_mut().seed_theme(initial_theme);
    let navigate_state = std::rc::Rc::clone(&state);
    ui.on_navigate(move |page_id| {
        let Some(page) = Page::from_id(page_id) else {
            warn!(page_id, "ignored invalid navigation request");
            return;
        };

        let current_page = {
            let mut state = navigate_state.borrow_mut();
            state.dispatch(AppEvent::Navigate(page));
            state.current_page()
        };
        info!(page = current_page.title(), "navigation changed");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_active_page(current_page.id());
            ui.set_active_page_title(current_page.title().into());
            ui.set_active_page_subtitle(page_subtitle(current_page).into());
            ui.set_module_notice(module_notice(current_page).into());
        } else {
            warn!("window closed before navigation update");
        }
    });

    // Theme switching: apply immediately (no restart), persist to
    // settings.toml so the choice survives the next launch.
    let ui_weak = ui.as_weak();
    let theme_config = Rc::clone(&config_state);
    let theme_config_path = config_path_shared.clone();
    let theme_state = Rc::clone(&state);
    ui.on_apply_theme(move |theme_id| {
        let theme = ThemeId::from_id(theme_id);
        theme_state
            .borrow_mut()
            .dispatch(AppEvent::ApplyTheme(theme));
        let mut persisted = true;
        {
            let mut cfg = theme_config.borrow_mut();
            cfg.set_theme(theme);
            if let Err(error) = cfg.save_to(&theme_config_path) {
                warn!(%error, theme = theme.as_str(), "theme applied in memory but could not be persisted");
                persisted = false;
            }
        }
        if persisted {
            info!(theme = theme.as_str(), "theme applied and persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_theme_id(theme.id());
            ui.set_theme_name(theme.display_name().into());
        }
    });

    // Stored preferences: startup/minimized are persisted (OS-level startup
    // registration arrives with the System milestone and the UI says so).
    let ui_weak = ui.as_weak();
    let startup_config = Rc::clone(&config_state);
    let startup_config_path = config_path_shared.clone();
    ui.on_set_startup(move |enabled| {
        {
            let mut cfg = startup_config.borrow_mut();
            cfg.launch_at_startup = enabled;
            if let Err(error) = cfg.save_to(&startup_config_path) {
                warn!(%error, "startup preference could not be persisted");
            }
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_startup_enabled(enabled);
        }
    });

    let ui_weak = ui.as_weak();
    let minimized_config = Rc::clone(&config_state);
    let minimized_config_path = config_path_shared.clone();
    ui.on_set_start_minimized(move |enabled| {
        {
            let mut cfg = minimized_config.borrow_mut();
            cfg.start_minimized = enabled;
            if let Err(error) = cfg.save_to(&minimized_config_path) {
                warn!(%error, "start-minimized preference could not be persisted");
            }
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_start_minimized_enabled(enabled);
        }
    });

    // Sampling mode: persisted and applied live to the telemetry worker
    // (bounded command queue; the worker applies it between samples).
    let ui_weak = ui.as_weak();
    let sampling_config = Rc::clone(&config_state);
    let sampling_config_path = config_path_shared.clone();
    let sampling_worker = Arc::clone(&worker);
    let sampling_mode_cell = Rc::clone(&current_sampling_mode);
    let gaming_auto_restore_cb = Rc::clone(&gaming_auto_restore);
    ui.on_set_sampling_mode(move |mode_id| {
        *gaming_auto_restore_cb.borrow_mut() = None;
        let mode = sampling_mode_from_id(mode_id);
        sampling_mode_cell.set(mode);
        {
            let mut cfg = sampling_config.borrow_mut();
            cfg.set_sampling_mode_id(mode_id);
            if let Err(error) = cfg.save_to(&sampling_config_path) {
                warn!(%error, "sampling mode could not be persisted");
            }
        }
        match sampling_worker.set_mode(mode) {
            Ok(()) => info!(sampling_mode = ?mode, "sampling mode applied to telemetry worker"),
            Err(error) => warn!(%error, "sampling mode change rejected by telemetry worker"),
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_sampling_mode(sampling_mode_id_of(mode));
        }
    });

    // History engine (Stage 3): shares the dns_store database file; its
    // tables are namespaced (titan_history_*) so shortlist data is untouched.
    // Failures are logged and history stays disabled — never fatal to the UI.
    let history_worker: Option<Arc<Mutex<history::HistoryWorker>>> =
        match dns_store::database_path() {
            Ok(history_db_path) => match history::HistoryWorker::start(history_db_path, 64) {
                Ok(worker) => {
                    info!("history worker started (shared database, namespaced tables)");
                    Some(Arc::new(Mutex::new(worker)))
                }
                Err(error) => {
                    warn!(%error, "history worker could not start; history recording disabled");
                    None
                }
            },
            Err(error) => {
                warn!(%error, "dns_store database path unavailable; history recording disabled");
                None
            }
        };

    // History overview (Stabilization): a low-frequency reader thread runs
    // cheap COUNT/latest queries through the shared history worker and
    // posts snapshots to a mailbox; the 1 s UI timer only renders them.
    // No database work ever runs on the GUI thread, and no second
    // database/connection is created.
    let history_overview_mailbox: Arc<Mutex<Option<Arc<HistoryOverviewState>>>> =
        Arc::new(Mutex::new(None));
    {
        let mailbox = Arc::clone(&history_overview_mailbox);
        let worker_for_overview = history_worker.clone();
        let spawned = std::thread::Builder::new()
            .name("titan-history-overview".to_owned())
            .spawn(move || {
                loop {
                    let state = query_history_overview(worker_for_overview.as_ref());
                    if let Ok(mut slot) = mailbox.lock() {
                        *slot = Some(Arc::new(state));
                    }
                    std::thread::sleep(Duration::from_secs(5));
                }
            });
        if let Err(error) = spawned {
            warn!(%error, "history overview thread could not be started; History page shows unavailable");
            if let Ok(mut slot) = history_overview_mailbox.lock() {
                *slot = Some(Arc::new(HistoryOverviewState {
                    overview: None,
                    error: Some("history overview thread could not start".to_owned()),
                }));
            }
        }
    }

    // Gaming detection (Stage 4): read-only process-table polling on its
    // own thread (2 s cadence). Session events flow into the Stage 3
    // history database through HistoryGameSessionSink; the Performance
    // sink stays a documented no-op until Stage 5 wires the real adapter.
    // Performance (Stage 5): latest capture report produced by the gaming
    // performance sink; the UI timer only reads it. With the current
    // UnverifiedPresentMonSource every report is honestly Unsupported.
    let performance_report_state: Arc<Mutex<Option<performance::SessionReport>>> =
        Arc::new(Mutex::new(None));
    let gaming_mailbox: Arc<Mutex<Option<Arc<gaming::integration::GamingStatusSnapshot>>>> =
        Arc::new(Mutex::new(None));
    {
        let mailbox = Arc::clone(&gaming_mailbox);
        let history_for_sink = history_worker.clone();
        let performance_for_sink = Arc::clone(&performance_report_state);
        let spawned = std::thread::Builder::new()
            .name("titan-gaming".to_owned())
            .spawn(move || {
                let provider: Box<dyn gaming::process::ProcessDiscoveryProvider> = {
                    #[cfg(windows)]
                    {
                        Box::new(gaming::process::WindowsProcessProvider::new())
                    }
                    #[cfg(not(windows))]
                    {
                        Box::new(NullGamingProvider)
                    }
                };
                let history_sink: Box<dyn gaming::integration::HistorySessionSink> =
                    match history_for_sink {
                        Some(worker) => Box::new(HistoryGameSessionSink::new(worker)),
                        None => Box::new(gaming::integration::NoopHistorySink),
                    };
                let mut engine = gaming::GamingEngine::new(
                    provider,
                    Box::new(gaming::library::StdPathChecker),
                    gaming::library::GameLibrary::new(),
                    Box::new(PerformanceCaptureSink::new(performance_for_sink)),
                    history_sink,
                );
                match (
                    gaming::store::GamingStore::default_library_path(),
                    gaming::store::GamingStore::default_checkpoint_path(),
                ) {
                    (Ok(library_path), Ok(checkpoint_path)) => {
                        engine = engine.with_persistence_paths(library_path, checkpoint_path);
                    }
                    (library, checkpoint) => {
                        warn!(
                            library_error = library.is_err(),
                            checkpoint_error = checkpoint.is_err(),
                            "gaming persistence paths unavailable; detection runs in-memory only"
                        );
                    }
                }
                match engine.initialize_and_recover() {
                    Ok(snapshot) => {
                        if let Ok(mut slot) = mailbox.lock() {
                            *slot = Some(Arc::new(snapshot));
                        }
                    }
                    Err(error) => {
                        warn!(%error, "gaming engine startup poll failed; detection will retry");
                    }
                }
                loop {
                    match engine.poll() {
                        Ok(snapshot) => {
                            if let Ok(mut slot) = mailbox.lock() {
                                *slot = Some(Arc::new(snapshot));
                            }
                        }
                        Err(error) => {
                            warn!(%error, "gaming poll failed; retrying next cycle");
                        }
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
        if let Err(error) = spawned {
            warn!(%error, "gaming detection thread could not be started; game detection stays unavailable");
        }
    }

    // Recording (Stage 6): FFmpeg controller on its own thread with an
    // mpsc command channel (same pattern as the DNS worker). The GUI only
    // sends intents and renders progress snapshots from the mailbox;
    // probe/start/stop never block the Slint event loop. Recording writes
    // only to <app-data>/recordings and only after an explicit Start.
    let recording_mailbox: Arc<Mutex<Option<Arc<recording::RecordingProgress>>>> =
        Arc::new(Mutex::new(None));
    let (recording_tx, recording_rx) = std::sync::mpsc::channel::<RecordingCommand>();
    let recording_commands = Rc::new(RefCell::new(Some(recording_tx)));
    let recording_output_dir = recording_output_dir();
    ui.set_rec_output_dir(recording_output_dir.display().to_string().into());
    ui.set_rec_resolution_label(recording::Resolution::default().display_label().into());
    ui.set_rec_fps_label(format!("{} FPS", recording::FrameRate::default().as_u32()).into());
    ui.set_rec_format_label("MP4 · Auto".into());
    let recording_thread_handle = {
        let mailbox = Arc::clone(&recording_mailbox);
        let history_for_recording = history_worker.clone();
        let output_dir = recording_output_dir.clone();
        match std::thread::Builder::new()
            .name("titan-recording".to_owned())
            .spawn(move || {
                run_recording_worker(recording_rx, mailbox, output_dir, history_for_recording)
            }) {
            Ok(handle) => Some(handle),
            Err(error) => {
                warn!(%error, "recording worker thread could not be started; recording stays unavailable");
                None
            }
        }
    };

    // Recording controls (explicit user intents only).
    {
        let commands = Rc::clone(&recording_commands);
        ui.on_start_recording(move || {
            send_recording_command(&commands, RecordingCommand::Start);
        });
    }
    {
        let commands = Rc::clone(&recording_commands);
        ui.on_pause_resume_recording(move || {
            send_recording_command(&commands, RecordingCommand::PauseResume);
        });
    }
    {
        let commands = Rc::clone(&recording_commands);
        ui.on_stop_recording(move || {
            send_recording_command(&commands, RecordingCommand::Stop);
        });
    }
    {
        let commands = Rc::clone(&recording_commands);
        ui.on_probe_encoders(move || {
            send_recording_command(&commands, RecordingCommand::Probe);
        });
    }

    // Overlay controls (Stage 7): preferences round-trip through the
    // controller (persisted to overlay.toml). The native window thread
    // applies changes; the GUI only writes preferences.
    if let Some(controller) = &overlay_controller {
        match controller.preferences() {
            Ok(preferences) => apply_overlay_preferences(&ui, &preferences),
            Err(error) => {
                warn!(%error, "overlay preferences could not be read for initial UI state");
                ui.set_overlay_status_text("Overlay preferences unavailable.".into());
            }
        }
    }
    {
        let controller = overlay_controller.clone();
        let ui_weak = ui.as_weak();
        ui.on_set_overlay_enabled(move |enabled| {
            if let Some(ui) = ui_weak.upgrade() {
                run_overlay_update(&ui, controller.as_ref(), |c| c.set_enabled(enabled));
            }
        });
    }
    {
        let controller = overlay_controller.clone();
        let ui_weak = ui.as_weak();
        ui.on_set_overlay_visible(move |visible| {
            if let Some(ui) = ui_weak.upgrade() {
                run_overlay_update(&ui, controller.as_ref(), |c| c.set_visible(visible));
            }
        });
    }
    {
        let controller = overlay_controller.clone();
        let ui_weak = ui.as_weak();
        ui.on_set_overlay_opacity(move |percent| {
            if let Some(ui) = ui_weak.upgrade() {
                let opacity = (percent.clamp(0.0, 100.0) * 255.0 / 100.0 + 0.5) as u8;
                run_overlay_update(&ui, controller.as_ref(), |c| c.set_opacity(opacity));
            }
        });
    }
    {
        let controller = overlay_controller.clone();
        let ui_weak = ui.as_weak();
        ui.on_set_overlay_metric(move |index, selected| {
            if let Some(ui) = ui_weak.upgrade() {
                let metric = usize::try_from(index)
                    .ok()
                    .and_then(|i| overlay::MetricId::ALL.get(i).copied());
                match metric {
                    Some(metric) => run_overlay_update(&ui, controller.as_ref(), |c| {
                        c.set_metric_selected(metric, selected)
                    }),
                    None => warn!(index, "overlay metric index out of range"),
                }
            }
        });
    }
    {
        let controller = overlay_controller.clone();
        let ui_weak = ui.as_weak();
        ui.on_probe_overlay_monitors(move || {
            if let Some(ui) = ui_weak.upgrade() {
                match controller.as_ref() {
                    Some(controller) => match controller.available_monitors() {
                        Ok(monitors) if !monitors.is_empty() => {
                            let text = monitors
                                .iter()
                                .map(|m| {
                                    format!(
                                        "{}{} — {}x{} @{} DPI",
                                        m.id,
                                        if m.primary { " (primary)" } else { "" },
                                        m.bounds.width(),
                                        m.bounds.height(),
                                        m.dpi_x
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.set_overlay_monitors_text(text.into());
                        }
                        Ok(_) => ui.set_overlay_monitors_text("No monitors reported.".into()),
                        Err(error) => {
                            warn!(%error, "overlay monitor enumeration failed");
                            ui.set_overlay_monitors_text(format!("Unavailable: {error}").into());
                        }
                    },
                    None => {
                        ui.set_overlay_monitors_text("Overlay runtime unavailable.".into());
                    }
                }
            }
        });
    }

    // DNS benchmark controls (Milestone 3). The benchmark runs on a
    // dedicated worker thread with its own lazily-created tokio runtime;
    // progress/completion flow back through a bounded channel that the
    // 1-second UI timer drains. The GUI thread never touches the network.
    let ui_weak = ui.as_weak();
    let dns_start_state = Rc::clone(&dns_state);
    ui.on_start_dns_benchmark(move || {
        if begin_dns_run(&dns_start_state, false) {
            info!("DNS benchmark requested (full scan)");
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_dns_running(true);
                ui.set_dns_progress(0.0);
                ui.set_dns_progress_text("Starting…".into());
                ui.set_dns_status_text("Running full scan against the global seed catalog…".into());
            }
        }
    });

    let ui_weak = ui.as_weak();
    let dns_quick_state = Rc::clone(&dns_state);
    ui.on_quick_retest_dns(move || {
        if begin_dns_run(&dns_quick_state, true) {
            info!("DNS benchmark requested (quick retest)");
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_dns_running(true);
                ui.set_dns_progress(0.0);
                ui.set_dns_progress_text("Starting…".into());
                ui.set_dns_status_text(
                    "Quick retest: re-measuring the saved shortlist when it is fresh…".into(),
                );
            }
        }
    });

    let dns_cancel_state = Rc::clone(&dns_state);
    ui.on_cancel_dns_benchmark(move || {
        let state = dns_cancel_state.borrow();
        if let Some(cancel) = &state.cancel {
            cancel.store(true, AtomicOrdering::Relaxed);
            info!("DNS benchmark cancellation requested");
        }
    });

    let ui_weak = ui.as_weak();
    let dns_toggle_state = Rc::clone(&dns_state);
    let dns_toggle_config = Rc::clone(&config_state);
    let dns_toggle_path = config_path_shared.clone();
    ui.on_set_dns_include_candidates(move |enabled| {
        dns_toggle_state.borrow_mut().include_candidates = enabled;
        {
            let mut cfg = dns_toggle_config.borrow_mut();
            cfg.dns_include_candidates = enabled;
            if let Err(error) = cfg.save_to(&dns_toggle_path) {
                warn!(%error, "DNS candidate opt-in could not be persisted");
            }
        }
        info!(
            include_candidates = enabled,
            "regional/Iranian DNS candidate opt-in changed"
        );
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_dns_include_candidates(enabled);
        }
    });

    let ui_weak = ui.as_weak();
    let dns_timer_state = Rc::clone(&dns_state);
    let network_timer_mailbox = Arc::clone(&network_mailbox);
    let history_timer_worker = history_worker.clone();
    let gaming_timer_mailbox = Arc::clone(&gaming_mailbox);
    let performance_timer_state = Arc::clone(&performance_report_state);
    let recording_timer_mailbox = Arc::clone(&recording_mailbox);
    let history_timer_mailbox = Arc::clone(&history_overview_mailbox);
    let gaming_timer_worker = Arc::clone(&worker);
    let gaming_timer_restore = Rc::clone(&gaming_auto_restore);
    let mut history_ready_logged = false;
    let mode_timer_state = Rc::clone(&current_sampling_mode);
    let timer = Timer::default();
    let mut last_snapshot: Option<Arc<TelemetrySnapshot>> = None;
    let mut last_update = Instant::now();
    let mut stale_notice_shown = false;
    let mut last_network_sample: Option<SystemTime> = None;
    let mut last_gaming_poll: Option<u64> = None;
    let mut gaming_applied_mode: Option<SamplingMode> = None;
    let mut last_recording_progress: Option<Arc<recording::RecordingProgress>> = None;
    let mut last_history_state: Option<Arc<HistoryOverviewState>> = None;
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let snapshot = match latest_snapshot.lock() {
            Ok(slot) => slot.as_ref().cloned(),
            Err(_) => {
                warn!("telemetry mailbox lock poisoned; UI update skipped");
                None
            }
        };
        let mut received_new_snapshot = false;
        if let Some(snapshot) = snapshot {
            let is_new = match last_snapshot.as_ref() {
                Some(previous) => !Arc::ptr_eq(previous, &snapshot),
                None => true,
            };
            if is_new {
                received_new_snapshot = true;
                last_update = Instant::now();
                stale_notice_shown = false;
                last_snapshot = Some(snapshot.clone());
                if let Some(ui) = ui_weak.upgrade() {
                    apply_snapshot(&ui, snapshot.as_ref(), false);
                }
            }
        }

        if !received_new_snapshot && last_update.elapsed() >= mode_timer_state.get().interval() * 3
        {
            if let Some(ui) = ui_weak.upgrade() {
                if let Some(snapshot) = last_snapshot.as_ref() {
                    if !stale_notice_shown {
                        apply_snapshot(&ui, snapshot.as_ref(), true);
                        stale_notice_shown = true;
                    } else {
                        update_stale_age(&ui, snapshot.as_ref());
                    }
                } else if !stale_notice_shown {
                    apply_no_snapshot(&ui);
                    stale_notice_shown = true;
                }
            }
        }

        // Drain the network monitor mailbox (Stage 2): only repaint when
        // a newer sample arrived; formatting never invents numbers.
        {
            let fresh = match network_timer_mailbox.lock() {
                Ok(slot) => slot.as_ref().cloned(),
                Err(_) => None,
            };
            if let Some(snapshot) = fresh
                && last_network_sample != Some(snapshot.sampled_at)
            {
                last_network_sample = Some(snapshot.sampled_at);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_network_adapters_text(format_network_snapshot(snapshot.as_ref()).into());
                }
            }
        }

        // History (Stage 3): once the DB worker reports ready, record each
        // newly received telemetry snapshot on the history thread. Queue
        // backpressure drops the sample with a debug log — recording must
        // never stall the UI timer or discard the live snapshot.
        if let Some(worker_cell) = history_timer_worker.as_ref() {
            let ready = {
                let mut worker = worker_cell
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match worker.poll_ready() {
                    Ok(ready) => ready,
                    Err(error) => {
                        warn!(%error, "history worker is not ready; recording paused");
                        false
                    }
                }
            };
            if ready && !history_ready_logged {
                history_ready_logged = true;
                info!("history worker ready; recording telemetry snapshots");
            }
            if ready && received_new_snapshot {
                if let Some(snapshot) = last_snapshot.as_ref() {
                    match hardware_sample_input(snapshot.as_ref()) {
                        Some(input) => {
                            let worker_guard = worker_cell
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            let submitted = worker_guard
                                .try_execute(move |store| store.hardware().insert_batch(&[input]));
                            match submitted {
                                Ok(_request) => {}
                                Err(error)
                                    if error.kind == history::HistoryErrorKind::QueueFull =>
                                {
                                    tracing::debug!("history queue full; sample dropped");
                                }
                                Err(error) => {
                                    warn!(%error, "history sample submission failed");
                                }
                            }
                        }
                        None => {
                            tracing::debug!(
                                "telemetry snapshot has no usable timestamp; history sample skipped"
                            );
                        }
                    }
                }
            }
        }

        // Gaming (Stage 4): repaint status on each new poll and adapt the
        // sampling rate while a tracked game runs. A manual mode change
        // (Settings callback) clears the pending restore, so the user's
        // choice always wins over automatic switching.
        {
            let fresh = match gaming_timer_mailbox.lock() {
                Ok(slot) => slot.as_ref().cloned(),
                Err(_) => None,
            };
            if let Some(snapshot) = fresh
                && last_gaming_poll != Some(snapshot.polled_at_unix_secs)
            {
                last_gaming_poll = Some(snapshot.polled_at_unix_secs);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_gaming_status_text(format_gaming_status(snapshot.as_ref()).into());
                }
                if snapshot.primary_session.is_some() {
                    if gaming_applied_mode.is_none() {
                        let current = mode_timer_state.get();
                        let target = snapshot.recommended_sampling_mode;
                        if current != target {
                            *gaming_timer_restore.borrow_mut() = Some(current);
                            gaming_applied_mode = Some(target);
                            mode_timer_state.set(target);
                            if let Err(error) = gaming_timer_worker.set_mode(target) {
                                warn!(%error, "adaptive gaming sampling mode change rejected by telemetry worker");
                            }
                            if let Some(ui) = ui_weak.upgrade() {
                                ui.set_sampling_mode(sampling_mode_id_of(target));
                            }
                            info!(?target, "adaptive sampling: game session active");
                        }
                    }
                } else if let Some(applied) = gaming_applied_mode.take() {
                    let previous = gaming_timer_restore.borrow_mut().take();
                    if mode_timer_state.get() == applied
                        && let Some(previous_mode) = previous
                    {
                        mode_timer_state.set(previous_mode);
                        if let Err(error) = gaming_timer_worker.set_mode(previous_mode) {
                            warn!(%error, "restoring sampling mode after game session failed");
                        }
                        if let Some(ui) = ui_weak.upgrade() {
                            ui.set_sampling_mode(sampling_mode_id_of(previous_mode));
                        }
                        info!(?previous_mode, "adaptive sampling: game session ended, mode restored");
                    }
                }
            }
        }

        // Performance (Stage 5): surface the latest capture report. Until a
        // verified frame provider exists this is always the Unsupported
        // report summary — never estimated FPS/frametime numbers.
        {
            let latest = match performance_timer_state.lock() {
                Ok(slot) => slot.as_ref().map(|report| report.summary_text()),
                Err(_) => None,
            };
            if let Some(text) = latest
                && let Some(ui) = ui_weak.upgrade()
            {
                ui.set_performance_status_text(text.into());
            }
        }

        // History overview (Stabilization): repaint when a fresher
        // snapshot arrived from the reader thread.
        {
            let fresh = match history_timer_mailbox.lock() {
                Ok(slot) => slot.as_ref().cloned(),
                Err(_) => None,
            };
            if let Some(state) = fresh {
                let is_new = match last_history_state.as_ref() {
                    Some(previous) => !Arc::ptr_eq(previous, &state),
                    None => true,
                };
                if is_new {
                    last_history_state = Some(state.clone());
                    if let Some(ui) = ui_weak.upgrade() {
                        apply_history_overview(&ui, state.as_ref());
                    }
                }
            }
        }

        // Recording (Stage 6): repaint from the worker mailbox whenever a
        // newer progress snapshot arrived.
        {
            let fresh = match recording_timer_mailbox.lock() {
                Ok(slot) => slot.as_ref().cloned(),
                Err(_) => None,
            };
            if let Some(progress) = fresh {
                let is_new = match last_recording_progress.as_ref() {
                    Some(previous) => !Arc::ptr_eq(previous, &progress),
                    None => true,
                };
                if is_new {
                    last_recording_progress = Some(progress.clone());
                    if let Some(ui) = ui_weak.upgrade() {
                        apply_recording_progress(&ui, progress.as_ref());
                    }
                }
            }
        }

        // Drain DNS benchmark worker events (progress + completion).
        let dns_events: Vec<DnsWorkerEvent> = {
            let state = dns_timer_state.borrow();
            let mut drained = Vec::new();
            if let Some(receiver) = state.events_rx.as_ref() {
                while let Ok(event) = receiver.try_recv() {
                    drained.push(event);
                }
            }
            drained
        };
        if !dns_events.is_empty() {
            if let Some(ui) = ui_weak.upgrade() {
                for event in dns_events {
                    match event {
                        DnsWorkerEvent::Progress { completed, total } => {
                            ui.set_dns_progress(if total > 0 {
                                completed as f32 / total as f32
                            } else {
                                0.0
                            });
                            ui.set_dns_progress_text(
                                format!("{completed} / {total} probes").into(),
                            );
                        }
                        DnsWorkerEvent::Completed { rows, status } => {
                            {
                                let mut state = dns_timer_state.borrow_mut();
                                state.running = false;
                                state.cancel = None;
                                state.events_rx = None;
                            }
                            ui.set_dns_running(false);
                            if rows.is_empty() {
                                ui.set_dns_progress(0.0);
                                ui.set_dns_progress_text("No results".into());
                            } else {
                                ui.set_dns_progress(1.0);
                                ui.set_dns_progress_text("Done".into());
                            }
                            ui.set_dns_status_text(status.into());
                            ui.set_dns_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
                        }
                    }
                }
            }
        }
    });

    info!(
        sampling_interval_seconds = initial_sampling_mode.interval().as_secs(),
        "desktop shell and read-only telemetry pipeline ready"
    );
    let result = ui.run().context("Slint event loop failed");
    timer.stop();
    // Drop the window first so callback-held worker/DNS references are
    // released before the final worker handle shuts the thread down.
    drop(ui);
    drop(worker);
    // Release recording command senders so the worker drains, finalizes
    // any active capture, and exits before the process does.
    drop(recording_commands);
    if let Some(handle) = recording_thread_handle {
        let _ = handle.join();
    }
    // Stop the overlay window thread before the process exits.
    // Drain the history queue (last telemetry batches, session ends,
    // recording metadata) and checkpoint WAL before exiting. Bounded:
    // shutdown detaches the worker if it cannot finish within the
    // deadline, so exit is never blocked indefinitely.
    if let Some(history_worker) = &history_worker {
        let mut worker = history_worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Err(error) = worker.shutdown(Duration::from_secs(5)) {
            warn!(%error, "history worker did not shut down cleanly; detached");
        }
    }
    if let Some(mut runtime) = overlay_runtime.take() {
        runtime.shutdown();
    }
    info!("application event loop ended");
    result
}

/// Log file kept next to `settings.toml`:
/// `%APPDATA%\TITAN Control\logs\titan.log` on Windows,
/// `$XDG_CONFIG_HOME/TITAN Control/logs/titan.log` (or `~/.config/...`) elsewhere.
fn log_directory() -> Result<std::path::PathBuf> {
    Ok(AppConfig::default_directory()?.join("logs"))
}

fn log_file_path() -> Result<std::path::PathBuf> {
    Ok(log_directory()?.join("titan.log"))
}

/// Size at which the previous log is rotated to `titan.log.1` (one kept
/// generation, best-effort and only at startup — no background writes).
const LOG_ROTATION_BYTES: u64 = 2_000_000;

fn should_rotate(size_bytes: u64, limit_bytes: u64) -> bool {
    size_bytes > limit_bytes
}

/// Rotates `path` to `path.1` when it exceeds `limit_bytes`.
/// Returns whether a rotation happened. Failures are soft: logging to the
/// existing file is preferable to crashing the shell.
fn rotate_log_if_needed(path: &std::path::Path, limit_bytes: u64) -> bool {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if !should_rotate(size, limit_bytes) {
        return false;
    }
    let rotated = {
        let mut name = path.as_os_str().to_owned();
        name.push(".1");
        std::path::PathBuf::from(name)
    };
    let _ = std::fs::remove_file(&rotated);
    std::fs::rename(path, &rotated).is_ok()
}

/// Writer that tees every structured event to the log file and to stderr.
/// The stderr copy matters for the Windows GUI probe/CI (parent-redirected
/// stderr is how navigation is confirmed) and for developers running in a
/// console; with the `windows` subsystem and no console it is discarded.
struct TeeLogWriter {
    file: Arc<std::sync::Mutex<std::fs::File>>,
}

impl std::io::Write for TeeLogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut file) = self.file.lock() {
            let _ = file.write_all(buf);
            let _ = file.flush();
        }
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(buf);
        let _ = stderr.flush();
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn install_panic_hook(log_path: std::path::PathBuf) {
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        let location = panic_info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_owned());
        let payload = if let Some(s) = panic_info.payload().downcast_ref::<&str>() {
            (*s).to_owned()
        } else if let Some(s) = panic_info.payload().downcast_ref::<String>() {
            s.clone()
        } else {
            "non-string panic payload".to_owned()
        };
        let line = format!("PANIC at {location}: {payload}\n");
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
        {
            use std::io::Write as _;
            let _ = file.write_all(line.as_bytes());
        }
        previous_hook(panic_info);
    }));
}

fn page_subtitle(page: Page) -> &'static str {
    match page {
        Page::Overview => {
            "Live system snapshot from the read-only provider — nothing here is simulated."
        }
        Page::Hardware => "Discovered devices and provider-reported sensor readings.",
        Page::Gaming => "Game detection and library are planned; no process is touched today.",
        Page::Performance => {
            "Frame-time analysis is planned; unsupported metrics stay unsupported."
        }
        Page::CoolingGpu => {
            "Read-only GPU and cooling telemetry. Controls are prohibited in this stage."
        }
        Page::Network => {
            "Read-only DNS benchmark against public resolvers. Windows DNS is never changed."
        }
        Page::Overlay => "A lightweight in-game overlay is planned. No injection is used.",
        Page::Recording => "Real recording is planned. Nothing is being captured today.",
        Page::System => {
            "Preferences and approved system actions. Sensitive actions will require confirmation."
        }
        Page::History => "Persistent history is planned (SQLite roadmap). Nothing is stored yet.",
        Page::Settings => {
            "Theme, language and stored preferences. Theme applies instantly and persists."
        }
    }
}

fn initialize_logging() -> Result<()> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    // Preferred destination: the per-user log file (the release Windows GUI
    // has no console, so stderr alone would lose every diagnostic).
    let file_writer = match log_file_path() {
        Ok(path) => {
            let opened = (|| -> std::io::Result<std::fs::File> {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                rotate_log_if_needed(&path, LOG_ROTATION_BYTES);
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
            })();
            match opened {
                Ok(file) => {
                    install_panic_hook(path);
                    Some(Arc::new(std::sync::Mutex::new(file)))
                }
                Err(error) => {
                    eprintln!(
                        "TITAN Control: could not open log file ({error}); logging to stderr only"
                    );
                    None
                }
            }
        }
        Err(error) => {
            eprintln!("TITAN Control: log directory unavailable ({error}); logging to stderr only");
            None
        }
    };

    let subscriber = tracing_subscriber::fmt().json().with_env_filter(filter);
    if let Some(file) = file_writer {
        let writer_file = Arc::clone(&file);
        subscriber
            .with_writer(move || TeeLogWriter {
                file: Arc::clone(&writer_file),
            })
            .try_init()
            .map_err(|error| anyhow::anyhow!("failed to initialize structured logging: {error}"))
    } else {
        subscriber
            .with_writer(std::io::stderr)
            .try_init()
            .map_err(|error| anyhow::anyhow!("failed to initialize structured logging: {error}"))
    }
}

fn module_notice(page: Page) -> &'static str {
    match page {
        Page::Overview | Page::Hardware => {
            "Read-only provider data is provisional until compared with independent tools on the target PC."
        }
        Page::Network => {
            "The benchmark queries only fixed diagnostic hostnames. It does not measure game-server ping; catalog endpoints are seeds pending official review."
        }
        _ => {
            "This section is reserved for a later milestone; read-only hardware sampling remains active."
        }
    }
}

// ---------------------------------------------------------------------------
// DNS benchmark wiring (Network Center, Milestone 3)
// ---------------------------------------------------------------------------

/// GUI-side mirror of the in-flight benchmark. Lives on the GUI thread
/// behind `Rc<RefCell<...>>`; the worker thread only sees the cancel flag
/// and the bounded event channel.
struct DnsUiState {
    running: bool,
    cancel: Option<Arc<AtomicBool>>,
    include_candidates: bool,
    events_rx: Option<Receiver<DnsWorkerEvent>>,
}

enum DnsWorkerEvent {
    Progress {
        completed: usize,
        total: usize,
    },
    Completed {
        rows: Vec<DnsResultRow>,
        status: String,
    },
}

fn sampling_mode_from_id(id: i32) -> SamplingMode {
    match id {
        0 => SamplingMode::Idle,
        2 => SamplingMode::Gaming,
        _ => SamplingMode::Normal,
    }
}

fn sampling_mode_id_of(mode: SamplingMode) -> i32 {
    match mode {
        SamplingMode::Idle => 0,
        SamplingMode::Gaming => 2,
        SamplingMode::Normal => 1,
    }
}

/// Starts the DNS worker unless one is already running. Returns whether a
/// run was actually started (the caller then flips the UI to "running").
fn begin_dns_run(state: &Rc<RefCell<DnsUiState>>, quick_retest: bool) -> bool {
    let (tx, cancel, include_candidates) = {
        let mut state = state.borrow_mut();
        if state.running {
            return false;
        }
        let (tx, rx) = std::sync::mpsc::channel::<DnsWorkerEvent>();
        let cancel = Arc::new(AtomicBool::new(false));
        state.running = true;
        state.cancel = Some(Arc::clone(&cancel));
        state.events_rx = Some(rx);
        (tx, cancel, state.include_candidates)
    };

    let spawned = std::thread::Builder::new()
        .name("titan-dns-benchmark".to_owned())
        .spawn(move || run_dns_worker(tx, cancel, include_candidates, quick_retest));
    match spawned {
        Ok(_) => true,
        Err(error) => {
            warn!(%error, "could not spawn DNS benchmark worker");
            let mut state = state.borrow_mut();
            state.running = false;
            state.cancel = None;
            state.events_rx = None;
            false
        }
    }
}

/// Worker-thread entry point: plans endpoints, runs the benchmark on a
/// lazily created tokio runtime, persists the shortlist, and reports rows
/// back over the bounded channel. Never touches the GUI thread.
fn run_dns_worker(
    tx: Sender<DnsWorkerEvent>,
    cancel: Arc<AtomicBool>,
    include_candidates: bool,
    quick_retest: bool,
) {
    let (endpoints, plan_note) = match plan_dns_endpoints(include_candidates, quick_retest) {
        Ok(plan) => plan,
        Err(error) => {
            let _ = tx.send(DnsWorkerEvent::Completed {
                rows: Vec::new(),
                status: format!("Could not prepare the benchmark: {error}"),
            });
            return;
        }
    };

    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let _ = tx.send(DnsWorkerEvent::Completed {
                rows: Vec::new(),
                status: format!("Could not start the benchmark runtime: {error}"),
            });
            return;
        }
    };

    let tx_progress = tx.clone();
    let joined = runtime.block_on(async move {
        let config = dns_benchmark::BenchmarkConfig::default();
        let (progress_tx, mut progress_rx) =
            tokio::sync::mpsc::channel::<dns_benchmark::BenchmarkProgress>(128);
        // The profile is built inside the spawned task: tokio::spawn
        // requires a 'static future, so it cannot borrow a local.
        let mut handle = tokio::spawn(async move {
            let profile = dns_benchmark::global_profile();
            dns_benchmark::run_benchmark(
                &profile,
                endpoints,
                config,
                Arc::clone(&cancel),
                Some(progress_tx),
            )
            .await
        });
        let mut channel_open = true;
        loop {
            if channel_open {
                tokio::select! {
                    joined = &mut handle => break joined,
                    maybe = progress_rx.recv() => {
                        match maybe {
                            Some(progress) => {
                                let _ = tx_progress.send(DnsWorkerEvent::Progress {
                                    completed: progress.completed_samples,
                                    total: progress.total_samples,
                                });
                            }
                            None => channel_open = false,
                        }
                    }
                }
            } else {
                break (&mut handle).await;
            }
        }
    });

    let run = match joined {
        Ok(Ok(run)) => run,
        Ok(Err(error)) => {
            let _ = tx.send(DnsWorkerEvent::Completed {
                rows: Vec::new(),
                status: format!("Benchmark failed: {error}"),
            });
            return;
        }
        Err(error) => {
            let _ = tx.send(DnsWorkerEvent::Completed {
                rows: Vec::new(),
                status: format!("Benchmark task failed: {error}"),
            });
            return;
        }
    };

    let mut sorted: Vec<&dns_benchmark::EndpointReport> = run.reports.iter().collect();
    sorted.sort_by(|a, b| dns_benchmark::compare_report_quality(a, b));
    let rows = format_dns_rows(&sorted);

    let mut status = String::new();
    if let Some(note) = plan_note {
        status.push_str(&note);
        status.push(' ');
    }
    if run.cancelled {
        status.push_str(&format!(
            "Cancelled — partial results shown ({} of {} probes); nothing was saved.",
            run.completed_samples, run.total_samples
        ));
    } else {
        let shortlists = dns_benchmark::build_shortlists(
            "global",
            &run.reports,
            &[],
            dns_store::now_unix_secs(),
            3,
        );
        match dns_store::save_current_shortlists(&shortlists) {
            Ok(saved_classes) => {
                status.push_str(&format!(
                "Done — {} of {} probes across {} resolvers. Shortlist saved for {} filter classes; a quick retest re-measures instead of trusting stored values.",
                run.completed_samples,
                run.total_samples,
                run.reports.len(),
                    saved_classes
                ));
                // Stage 3: also persist the full resolver report as a history
                // session (same database file; shortlist ownership stays with
                // dns_store). Runs on this worker thread, never the GUI thread.
                match history_store::open_current() {
                    Ok(mut connection) => match history_store::insert_run(&mut connection, &run) {
                        Ok(session_id) => {
                            info!(session_id, "DNS benchmark session stored in history");
                        }
                        Err(error) => {
                            warn!(%error, "DNS benchmark session could not be stored in history");
                        }
                    },
                    Err(error) => {
                        warn!(%error, "history database could not be opened for DNS session storage");
                    }
                }
            }
            Err(error) => {
                warn!(%error, "DNS shortlist could not be saved");
                status.push_str(&format!(
                    "Done — {} of {} probes across {} resolvers. The shortlist could NOT be saved ({error}).",
                    run.completed_samples,
                    run.total_samples,
                    run.reports.len()
                ));
            }
        }
    }
    if !run.worker_errors.is_empty() {
        warn!(errors = ?run.worker_errors, "DNS benchmark worker errors");
        status.push_str(&format!(
            " ({} worker errors logged)",
            run.worker_errors.len()
        ));
    }
    info!(%status, "DNS benchmark finished");
    let _ = tx.send(DnsWorkerEvent::Completed { rows, status });
}

/// Decides which endpoints a run measures. A full scan uses the global
/// seed catalog (regional/Iranian candidates only on explicit opt-in). A
/// quick retest re-measures the endpoints in the saved shortlist when it
/// is still fresh under the current catalog revision; otherwise it falls
/// back to a full scan and says so.
fn plan_dns_endpoints(
    include_candidates: bool,
    quick_retest: bool,
) -> std::result::Result<(Vec<dns_benchmark::ResolverEndpoint>, Option<String>), String> {
    let catalog = dns_benchmark::select_catalog_endpoints(dns_benchmark::CatalogSelection {
        include_global_seed_list: true,
        include_additional_candidates: include_candidates,
        include_network_local_candidates: false,
    })?;
    if !quick_retest {
        return Ok((catalog, None));
    }

    let saved = dns_store::load_current_shortlists().unwrap_or_default();
    let now = dns_store::now_unix_secs();
    let mut chosen: Vec<dns_benchmark::ResolverEndpoint> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut any_usable = false;
    for shortlist in saved.iter().filter(|s| s.benchmark_profile_id == "global") {
        let plan = dns_benchmark::select_quick_retest(
            &catalog,
            Some(shortlist),
            "global",
            shortlist.filter_class,
            &[],
            dns_benchmark::DNS_CATALOG_REVISION,
            now,
            dns_benchmark::SHORTLIST_MAX_AGE_SECS,
        );
        any_usable |= plan.shortlist_was_usable;
        for endpoint in plan.endpoints {
            if seen.insert(endpoint.endpoint_id.clone()) {
                chosen.push(endpoint);
            }
        }
    }

    if any_usable && !chosen.is_empty() {
        let count = chosen.len();
        Ok((
            chosen,
            Some(format!(
                "Quick retest: re-measuring {count} saved shortlist resolvers."
            )),
        ))
    } else {
        Ok((
            catalog,
            Some("Saved shortlist is missing or stale — running a full scan instead.".into()),
        ))
    }
}

/// Formats measured reports into table rows. Missing statistics render as
/// "—", never as invented numbers.
fn format_dns_rows(reports: &[&dns_benchmark::EndpointReport]) -> Vec<DnsResultRow> {
    reports
        .iter()
        .map(|report| {
            let stats = &report.stats;
            let badge = if stats.eligible_for_shortlist {
                "SHORTLIST"
            } else if stats.valid_dns_responses == 0 {
                "NO RESPONSE"
            } else {
                ""
            };
            DnsResultRow {
                provider: format!("{} · {}", report.provider, report.variant).into(),
                address: report.address.clone().into(),
                median: fmt_ms(stats.median_response_ms),
                p95: fmt_ms(stats.p95_response_ms),
                success: fmt_pct(stats.response_rate_pct),
                timeout: fmt_pct(stats.timeout_rate_pct),
                stability: fmt_pct(stats.stability_pct),
                badge: badge.into(),
                eligible: stats.eligible_for_shortlist,
            }
        })
        .collect()
}

fn fmt_ms(value: Option<f64>) -> slint::SharedString {
    match value {
        Some(value) if value.is_finite() => format!("{value:.1} ms").into(),
        _ => "—".into(),
    }
}

fn fmt_pct(value: Option<f64>) -> slint::SharedString {
    match value {
        Some(value) if value.is_finite() => {
            let rounded = value.round();
            if (value - rounded).abs() < 0.05 {
                format!("{rounded:.0}%").into()
            } else {
                format!("{value:.1}%").into()
            }
        }
        _ => "—".into(),
    }
}

fn apply_snapshot(ui: &MainWindow, snapshot: &TelemetrySnapshot, is_stale: bool) {
    let stale_snapshot = if is_stale {
        Some(
            (*snapshot)
                .clone()
                .into_stale("last provider snapshot retained"),
        )
    } else {
        None
    };
    let snapshot = stale_snapshot.as_ref().unwrap_or(snapshot);

    let cpu = snapshot.reading("cpu.utilization");
    let (cpu_value, cpu_status) = format_percent(cpu);
    ui.set_cpu_value(cpu_value.into());
    ui.set_cpu_status(cpu_status.into());
    ui.set_cpu_percent(percent_value(cpu) as f32);

    let gpu = snapshot.readings.iter().find(|reading| {
        reading.device_id.starts_with("gpu:") && reading.display_name == "GPU utilization"
    });
    let (gpu_value, gpu_status) = format_percent(gpu);
    ui.set_gpu_value(gpu_value.into());
    ui.set_gpu_status(gpu_status.into());
    ui.set_gpu_percent(percent_value(gpu) as f32);

    let used = snapshot.reading("memory.physical_used");
    let total = snapshot.reading("memory.physical_total");
    let available = snapshot.reading("memory.physical_available");
    let (memory_value, memory_status) = format_memory(used, total, available);
    ui.set_memory_value(memory_value.into());
    ui.set_memory_status(memory_status.into());
    ui.set_memory_percent(memory_percent(used, total) as f32);

    // GPU temperature / VRAM cards (Overview + Cooling & GPU). The
    // temperature formatter applies the zero-sentinel guard: a provider
    // that still reports 0 °C as Valid is shown as Unavailable, never 0 °C.
    let temperature = snapshot.readings.iter().find(|reading| {
        reading.device_id.starts_with("gpu:") && reading.display_name == "GPU core temperature"
    });
    let (temperature_value, temperature_status) = format_temperature(temperature);
    ui.set_gpu_temperature_value(temperature_value.into());
    ui.set_gpu_temperature_status(temperature_status.into());

    let vram_used = snapshot.readings.iter().find(|reading| {
        reading.device_id.starts_with("gpu:") && reading.display_name == "GPU memory used"
    });
    let vram_total = snapshot.readings.iter().find(|reading| {
        reading.device_id.starts_with("gpu:") && reading.display_name == "GPU memory total"
    });
    let (vram_value, vram_status) = format_memory(vram_used, vram_total, None);
    ui.set_gpu_vram_value(vram_value.into());
    // format_memory appends "available amount unavailable" without the
    // memory.available reading; keep the VRAM status short and explicit.
    let vram_status = vram_status.replace(" · available amount unavailable", "");
    ui.set_gpu_vram_status(vram_status.into());
    ui.set_gpu_vram_percent(memory_percent(vram_used, vram_total) as f32);

    // Fan/power are Unsupported in the current provider; surface the
    // provider's own status word instead of inventing a reading.
    let (fan_value, fan_status) = format_named_sensor(snapshot, "GPU fan speed", "RPM");
    ui.set_gpu_fan_value(fan_value.into());
    ui.set_gpu_fan_status(fan_status.into());
    let (power_value, power_status) = format_named_sensor(snapshot, "GPU power", "W");
    ui.set_gpu_power_value(power_value.into());
    ui.set_gpu_power_status(power_status.into());

    ui.set_telemetry_state((if is_stale { "Stale" } else { "Live" }).into());
    ui.set_telemetry_summary(telemetry_summary(snapshot, is_stale).into());
    ui.set_inventory_summary(summarize_inventory(snapshot).into());
    ui.set_device_stats(device_stats(snapshot).into());
    ui.set_hardware_summary(hardware_summary(snapshot, is_stale).into());
    ui.set_hardware_devices(format_device_inventory(snapshot).into());
    ui.set_hardware_sensors(format_sensor_inventory(snapshot).into());
}

fn apply_no_snapshot(ui: &MainWindow) {
    ui.set_cpu_value("—".into());
    ui.set_cpu_status("Unavailable · no telemetry snapshot received".into());
    ui.set_cpu_percent(-1.0);
    ui.set_gpu_value("—".into());
    ui.set_gpu_status("Unavailable · no telemetry snapshot received".into());
    ui.set_gpu_percent(-1.0);
    ui.set_memory_value("—".into());
    ui.set_memory_status("Unavailable · no telemetry snapshot received".into());
    ui.set_memory_percent(-1.0);
    ui.set_gpu_temperature_value("—".into());
    ui.set_gpu_temperature_status("Unavailable · no telemetry snapshot received".into());
    ui.set_gpu_vram_value("—".into());
    ui.set_gpu_vram_status("Unavailable · no telemetry snapshot received".into());
    ui.set_gpu_vram_percent(-1.0);
    ui.set_gpu_fan_value("—".into());
    ui.set_gpu_fan_status("Unavailable · no telemetry snapshot received".into());
    ui.set_gpu_power_value("—".into());
    ui.set_gpu_power_status("Unavailable · no telemetry snapshot received".into());
    ui.set_telemetry_state("Unavailable".into());
    ui.set_telemetry_summary("Unavailable · telemetry worker has not delivered a snapshot.".into());
    ui.set_inventory_summary("No device inventory has been received.".into());
    ui.set_device_stats("0 available · 0 total devices".into());
    ui.set_hardware_summary("Unavailable · no hardware snapshot has been received.".into());
    ui.set_hardware_devices("Unavailable · device inventory has not been received.".into());
    ui.set_hardware_sensors("Unavailable · sensor readings have not been received.".into());
}

/// Numeric percent for progress bars; `-1` means "no displayable value"
/// (the Slint card hides the bar fill instead of showing a fake 0%).
fn percent_value(reading: Option<&SensorReading>) -> f64 {
    match reading {
        Some(reading) if has_numeric_status(reading) => reading
            .value
            .filter(|value| value.is_finite() && (0.0..=100.0).contains(value))
            .unwrap_or(-1.0),
        _ => -1.0,
    }
}

fn memory_percent(used: Option<&SensorReading>, total: Option<&SensorReading>) -> f64 {
    match (display_value(used), display_value(total)) {
        (Some(used), Some(total)) if total > 0.0 => (used / total * 100.0).clamp(0.0, 100.0),
        _ => -1.0,
    }
}

/// True when a Celsius reading carries the invalid zero sentinel. Defense
/// in depth next to `SensorReading::validated` in the provider: even a
/// legacy `Valid` 0 °C must not be rendered as a live temperature.
fn is_invalid_celsius(reading: &SensorReading) -> bool {
    reading.unit == Unit::Celsius
        && reading
            .value
            .map(|value| !value.is_finite() || value <= 0.0)
            .unwrap_or(false)
}

fn format_temperature(reading: Option<&SensorReading>) -> (String, String) {
    match reading {
        Some(reading) if is_invalid_celsius(reading) => (
            "—".to_owned(),
            "Unavailable · provider reported 0 °C (invalid sentinel); source: ".to_owned()
                + &reading.source,
        ),
        Some(reading)
            if matches!(
                &reading.status,
                ReadingStatus::Valid | ReadingStatus::Stale(_)
            ) =>
        {
            match reading.value {
                Some(value) if value.is_finite() && value > 0.0 => {
                    (format!("{value:.0} °C"), status_label(&reading.status))
                }
                _ => ("—".to_owned(), "Error · missing numeric value".to_owned()),
            }
        }
        Some(reading) => ("—".to_owned(), status_label(&reading.status)),
        None => ("—".to_owned(), "Unavailable".to_owned()),
    }
}

fn format_named_sensor(
    snapshot: &TelemetrySnapshot,
    display_name: &str,
    unit_suffix: &str,
) -> (String, String) {
    let reading = snapshot
        .readings
        .iter()
        .find(|reading| reading.display_name == display_name);
    match reading {
        Some(reading)
            if matches!(
                &reading.status,
                ReadingStatus::Valid | ReadingStatus::Stale(_)
            ) =>
        {
            match reading.value.filter(|value| value.is_finite()) {
                Some(value) => (
                    format!("{value:.0} {unit_suffix}"),
                    status_label(&reading.status),
                ),
                None => ("—".to_owned(), "Error · missing numeric value".to_owned()),
            }
        }
        Some(reading) => ("—".to_owned(), status_label(&reading.status)),
        None => ("—".to_owned(), "Unavailable".to_owned()),
    }
}

fn device_stats(snapshot: &TelemetrySnapshot) -> String {
    let available = snapshot
        .devices
        .iter()
        .filter(|device| device.status == DeviceStatus::Available)
        .count();
    format!(
        "{} available · {} total devices",
        available,
        snapshot.devices.len()
    )
}

fn telemetry_summary(snapshot: &TelemetrySnapshot, is_stale: bool) -> String {
    let age_seconds = SystemTime::now()
        .duration_since(snapshot.sampled_at)
        .unwrap_or_default()
        .as_secs();
    let available_devices = snapshot
        .devices
        .iter()
        .filter(|device| device.status == DeviceStatus::Available)
        .count();
    if is_stale {
        format!(
            "Stale · last snapshot {age_seconds}s ago · {available_devices}/{} devices available · target-PC verification pending.",
            snapshot.devices.len()
        )
    } else {
        format!(
            "Snapshot {age_seconds}s ago · {available_devices}/{} devices available · not independently verified on target PC.",
            snapshot.devices.len()
        )
    }
}

fn update_stale_age(ui: &MainWindow, snapshot: &TelemetrySnapshot) {
    // Avoid re-cloning and re-formatting every reading on each UI timer tick.
    ui.set_telemetry_summary(telemetry_summary(snapshot, true).into());
    ui.set_hardware_summary(hardware_summary(snapshot, true).into());
}

fn format_percent(reading: Option<&SensorReading>) -> (String, String) {
    match reading {
        Some(reading)
            if matches!(
                &reading.status,
                ReadingStatus::Valid | ReadingStatus::Stale(_)
            ) =>
        {
            match reading.value {
                Some(value) if value.is_finite() => {
                    (format!("{value:.0}%"), status_label(&reading.status))
                }
                _ => ("—".to_owned(), "Error · missing numeric value".to_owned()),
            }
        }
        Some(reading) => ("—".to_owned(), status_label(&reading.status)),
        None => ("—".to_owned(), "Unavailable".to_owned()),
    }
}

/// Non-Windows stand-in: detection reports an empty process table instead
/// of guessing. (The shipped target platform is Windows.)
#[cfg(not(target_os = "windows"))]
struct NullGamingProvider;

#[cfg(not(target_os = "windows"))]
impl gaming::process::ProcessDiscoveryProvider for NullGamingProvider {
    fn snapshot(&mut self) -> anyhow::Result<Vec<gaming::process::DiscoveredProcess>> {
        Ok(Vec::new())
    }

    fn probe_liveness(
        &mut self,
        _key: &gaming::process::ProcessKey,
    ) -> gaming::process::ProcessLiveness {
        gaming::process::ProcessLiveness::ExitedOrReused
    }
}

/// Receives validated game targets from the gaming engine and attempts to
/// start a performance capture session for each new one. The only capture
/// source in this build is `UnverifiedPresentMonSource`, so every attempt
/// ends in an honest Unsupported report (stored for the Performance page)
/// instead of invented frame metrics. Runs on the gaming thread.
struct PerformanceCaptureSink {
    latest_report: Arc<Mutex<Option<performance::SessionReport>>>,
    attempted_sessions: Mutex<std::collections::HashSet<String>>,
    next_session_id: std::sync::atomic::AtomicU64,
}

impl PerformanceCaptureSink {
    fn new(latest_report: Arc<Mutex<Option<performance::SessionReport>>>) -> Self {
        Self {
            latest_report,
            attempted_sessions: Mutex::new(std::collections::HashSet::new()),
            next_session_id: std::sync::atomic::AtomicU64::new(1),
        }
    }
}

impl gaming::integration::PerformanceIntegrationSink for PerformanceCaptureSink {
    fn update_active_targets(&self, targets: &[gaming::integration::PerformanceTargetProcess]) {
        for target in targets {
            {
                let Ok(mut attempted) = self.attempted_sessions.lock() else {
                    continue;
                };
                if !attempted.insert(target.session_id.clone()) {
                    continue;
                }
            }
            let Some(started_secs) = target.process.start_time_unix_secs else {
                tracing::debug!(
                    game = %target.display_name,
                    "performance capture skipped: process start time unknown"
                );
                continue;
            };
            let created_at = SystemTime::UNIX_EPOCH + Duration::from_secs(started_secs);
            let identity = match performance::ProcessIdentity::new(target.process.pid, created_at) {
                Ok(identity) => identity,
                Err(error) => {
                    warn!(%error, game = %target.display_name, "performance capture identity rejected");
                    continue;
                }
            };
            let session_id = self
                .next_session_id
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut source = performance::UnverifiedPresentMonSource;
            match performance::begin_capture(&mut source, session_id, identity) {
                performance::CaptureStartResult::Unsupported(report) => {
                    info!(
                        game = %target.display_name,
                        summary = %report.summary_text(),
                        "performance capture is Unsupported (no verified PresentMon adapter)"
                    );
                    if let Ok(mut slot) = self.latest_report.lock() {
                        *slot = Some(report);
                    }
                }
                performance::CaptureStartResult::Failed(report) => {
                    warn!(
                        game = %target.display_name,
                        summary = %report.summary_text(),
                        "performance capture start failed"
                    );
                    if let Ok(mut slot) = self.latest_report.lock() {
                        *slot = Some(report);
                    }
                }
                performance::CaptureStartResult::Started(_session) => {
                    // Unreachable with UnverifiedPresentMonSource; a future
                    // verified source must drive next_event from a worker.
                    warn!("performance capture unexpectedly started without a frame-event reader");
                }
            }
        }
    }
}

/// Forwards gaming session events into the Stage 3 history database.
/// Runs on the gaming thread; each event is submitted to the history
/// worker and awaited briefly (session events are rare, unlike samples).
struct HistoryGameSessionSink {
    worker: Arc<Mutex<history::HistoryWorker>>,
    session_ids: Mutex<std::collections::HashMap<String, i64>>,
}

impl HistoryGameSessionSink {
    fn new(worker: Arc<Mutex<history::HistoryWorker>>) -> Self {
        Self {
            worker,
            session_ids: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn run_on_history<T, F>(&self, operation: F) -> std::result::Result<T, history::HistoryError>
    where
        T: Send + 'static,
        F: FnOnce(&history::HistoryStore) -> history::HistoryResult<T> + Send + 'static,
    {
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let request = worker.try_execute(operation)?;
        request.wait(Duration::from_secs(10))?
    }

    fn record_started(
        &self,
        record: &gaming::integration::GameSessionRecord,
    ) -> anyhow::Result<()> {
        let input = history::GameSessionInput {
            game_key: record.game_id.clone(),
            display_name: record.display_name.clone(),
            executable_name: record.primary_process.executable_name.clone(),
            detection_method: "process-table".to_owned(),
            started_at_ms: unix_secs_to_ms(record.started_at_unix_secs),
            ended_at_ms: None,
        };
        let id = self.run_on_history(move |store| store.games().insert_session(&input))?;
        if let Ok(mut ids) = self.session_ids.lock() {
            ids.insert(record.session_id.clone(), id);
        }
        Ok(())
    }

    fn record_ended(&self, record: &gaming::integration::GameSessionRecord) -> anyhow::Result<()> {
        let ended_at_ms = unix_secs_to_ms(
            record
                .ended_at_unix_secs
                .unwrap_or(record.started_at_unix_secs + record.duration_secs),
        );
        let known_id = self
            .session_ids
            .lock()
            .ok()
            .and_then(|mut ids| ids.remove(&record.session_id));
        match known_id {
            Some(id) => {
                self.run_on_history(move |store| {
                    store.games().finish_session(id, ended_at_ms).map(|_| ())
                })?;
            }
            None => {
                // Session never recorded (e.g. recovered after restart
                // without a Started event): store it already-ended.
                let input = history::GameSessionInput {
                    game_key: record.game_id.clone(),
                    display_name: record.display_name.clone(),
                    executable_name: record.primary_process.executable_name.clone(),
                    detection_method: "process-table-recovered".to_owned(),
                    started_at_ms: unix_secs_to_ms(record.started_at_unix_secs),
                    ended_at_ms: Some(ended_at_ms),
                };
                self.run_on_history(move |store| store.games().insert_session(&input).map(|_| ()))?;
            }
        }
        Ok(())
    }
}

impl gaming::integration::HistorySessionSink for HistoryGameSessionSink {
    fn record_session_event(
        &self,
        event: &gaming::integration::GameSessionEvent,
    ) -> anyhow::Result<()> {
        use gaming::integration::GameSessionEvent;
        let result = match event {
            GameSessionEvent::SessionStarted(record) => self.record_started(record),
            GameSessionEvent::SessionEnded(record)
            | GameSessionEvent::SessionRecoveredEnded(record) => self.record_ended(record),
        };
        if let Err(error) = &result {
            warn!(%error, "game session event could not be stored in history");
        }
        result
    }
}

fn unix_secs_to_ms(secs: u64) -> i64 {
    i64::try_from(secs.saturating_mul(1000)).unwrap_or(i64::MAX)
}

fn format_gaming_status(snapshot: &gaming::integration::GamingStatusSnapshot) -> String {
    if let Some(primary) = &snapshot.primary_session {
        format!(
            "Playing now: {} · session {} · {} process(es) tracked. Telemetry uses the {} sampling rate; detection is read-only and never modifies a running process.",
            primary.display_name,
            format_session_duration(primary.duration_secs),
            primary.process_count,
            sampling_mode_label(snapshot.recommended_sampling_mode)
        )
    } else if !snapshot.active_launcher_game_ids.is_empty() {
        format!(
            "Launcher running for {} tracked game(s); the gameplay process has not been detected yet.",
            snapshot.active_launcher_game_ids.len()
        )
    } else if snapshot.library_count == 0 {
        "No games in the library yet. Add titles to gaming_library.toml in the TITAN app-data folder; detection polls the process table read-only every 2 s.".to_owned()
    } else {
        format!(
            "{} game(s) in the library; no tracked game is running.",
            snapshot.library_count
        )
    }
}

fn format_session_duration(secs: u64) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    if hours > 0 {
        format!("{hours} h {minutes:02} min")
    } else {
        format!("{minutes} min")
    }
}

fn sampling_mode_label(mode: SamplingMode) -> &'static str {
    match mode {
        SamplingMode::Idle => "Idle (10 s)",
        SamplingMode::Normal => "Normal (3 s)",
        SamplingMode::Gaming => "Gaming (1 s)",
    }
}

/// UI snapshot produced by the history overview reader thread: either a
/// successful roll-up or the exact error to show. Never fabricated.
struct HistoryOverviewState {
    overview: Option<history::HistoryOverview>,
    error: Option<String>,
}

fn query_history_overview(
    worker: Option<&Arc<Mutex<history::HistoryWorker>>>,
) -> HistoryOverviewState {
    let Some(worker) = worker else {
        return HistoryOverviewState {
            overview: None,
            error: Some("history worker unavailable".to_owned()),
        };
    };
    let request = {
        let guard = worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.try_execute(|store| store.overview())
    };
    match request {
        Ok(request) => match request.wait(Duration::from_secs(10)) {
            Ok(Ok(overview)) => HistoryOverviewState {
                overview: Some(overview),
                error: None,
            },
            Ok(Err(error)) => HistoryOverviewState {
                overview: None,
                error: Some(error.to_string()),
            },
            Err(error) => HistoryOverviewState {
                overview: None,
                error: Some(error.to_string()),
            },
        },
        Err(error) => HistoryOverviewState {
            overview: None,
            error: Some(error.to_string()),
        },
    }
}

fn apply_history_overview(ui: &MainWindow, state: &HistoryOverviewState) {
    match &state.overview {
        Some(overview) => {
            let has_data = overview.hardware_samples > 0
                || overview.dns_sessions > 0
                || overview.game_sessions > 0
                || overview.performance_sessions > 0
                || overview.recordings > 0;
            if has_data {
                ui.set_history_badge_text("LIVE DATA".into());
                ui.set_history_badge_kind(1);
            } else {
                ui.set_history_badge_text("EMPTY".into());
                ui.set_history_badge_kind(0);
            }
            ui.set_history_status_text("Connected · local SQLite history store".into());
            ui.set_history_counts_text(format_history_counts(overview).into());
            ui.set_history_recent_text(format_history_recent(overview).into());
        }
        None => {
            ui.set_history_badge_text("UNAVAILABLE".into());
            ui.set_history_badge_kind(2);
            let detail = state.error.as_deref().unwrap_or("unknown error");
            ui.set_history_status_text(format!("History unavailable: {detail}").into());
            ui.set_history_counts_text("—".into());
            ui.set_history_recent_text("—".into());
        }
    }
}

fn format_history_counts(overview: &history::HistoryOverview) -> String {
    format!(
        "Telemetry samples: {}\nGame sessions: {}\nDNS benchmark sessions: {}\nPerformance sessions: {}\nRecordings: {}",
        overview.hardware_samples,
        overview.game_sessions,
        overview.dns_sessions,
        overview.performance_sessions,
        overview.recordings,
    )
}

fn format_history_recent(overview: &history::HistoryOverview) -> String {
    let mut lines: Vec<String> = Vec::new();
    if let Some(at_ms) = overview.latest_hardware_sample_at_ms {
        lines.push(format!("Latest telemetry — {}", format_unix_ms_utc(at_ms)));
    }
    if let Some(game) = &overview.latest_game_session {
        let end = match game.ended_at_ms {
            Some(ended) => format!("ended {}", format_unix_ms_utc(ended)),
            None => "running".to_owned(),
        };
        lines.push(format!(
            "Latest game — {} · started {} · {end}",
            game.display_name,
            format_unix_ms_utc(game.started_at_ms)
        ));
    }
    if let Some(dns) = &overview.latest_dns_session {
        lines.push(format!(
            "Latest DNS run — {} · {}",
            dns_session_status_label(dns.status),
            format_unix_ms_utc(dns.started_at_ms)
        ));
    }
    if let Some(performance) = &overview.latest_performance_session {
        let fps = match performance.average_fps {
            Some(value) => format!(" · avg {value:.1} FPS"),
            None => String::new(),
        };
        lines.push(format!(
            "Latest performance session — {} · {}{fps}",
            performance.provider,
            performance_session_status_label(performance.status)
        ));
    }
    if let Some(recording) = &overview.latest_recording {
        let duration = recording
            .duration_ms
            .map(Duration::from_millis)
            .map(format_recording_duration)
            .unwrap_or_else(|| "—".to_owned());
        lines.push(format!(
            "Latest recording — {} · duration {duration}",
            recording_status_label(recording.status)
        ));
    }
    if lines.is_empty() {
        "No history recorded yet. Telemetry samples, game sessions, DNS runs and recordings will appear here after they happen.".to_owned()
    } else {
        lines.join("\n")
    }
}

fn dns_session_status_label(status: history::DnsSessionStatus) -> &'static str {
    match status {
        history::DnsSessionStatus::Completed => "completed",
        history::DnsSessionStatus::Cancelled => "cancelled",
        history::DnsSessionStatus::Failed => "failed",
    }
}

fn performance_session_status_label(status: history::PerformanceSessionStatus) -> &'static str {
    match status {
        history::PerformanceSessionStatus::Completed => "completed",
        history::PerformanceSessionStatus::Interrupted => "interrupted",
        history::PerformanceSessionStatus::Unsupported => "unsupported",
        history::PerformanceSessionStatus::Error => "error",
    }
}

fn recording_status_label(status: history::RecordingStatus) -> &'static str {
    match status {
        history::RecordingStatus::Completed => "completed",
        history::RecordingStatus::Failed => "failed",
        history::RecordingStatus::Interrupted => "interrupted",
    }
}

/// Formats a Unix millisecond timestamp as `YYYY-MM-DD HH:MM:SS UTC`
/// (proleptic Gregorian calendar, Howard Hinnant's civil-from-days).
fn format_unix_ms_utc(timestamp_ms: i64) -> String {
    let secs = timestamp_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let tod = secs.rem_euclid(86_400);
    let hour = tod / 3600;
    let minute = (tod % 3600) / 60;
    let second = tod % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    if month <= 2 {
        year += 1;
    }
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} UTC")
}

fn overlay_opacity_percent(opacity: u8) -> i32 {
    i32::from((u16::from(opacity) * 100 + 127) / 255)
}

fn apply_overlay_preferences(ui: &MainWindow, preferences: &overlay::OverlayPreferences) {
    use overlay::MetricId;

    ui.set_overlay_enabled(preferences.enabled);
    ui.set_overlay_visible(preferences.visible);
    ui.set_overlay_opacity_percent(overlay_opacity_percent(preferences.opacity));
    let selected = |metric: MetricId| preferences.selected_metrics.contains(&metric);
    ui.set_overlay_metric_cpu(selected(MetricId::CpuUtilization));
    ui.set_overlay_metric_gpu(selected(MetricId::GpuUtilization));
    ui.set_overlay_metric_ram(selected(MetricId::RamUsage));
    ui.set_overlay_metric_vram(selected(MetricId::VramUsage));
    ui.set_overlay_metric_cpu_temp(selected(MetricId::CpuTemperature));
    ui.set_overlay_metric_gpu_temp(selected(MetricId::GpuTemperature));
    ui.set_overlay_metric_fps(selected(MetricId::Fps));
    let state = if preferences.enabled {
        if preferences.visible {
            "Overlay enabled and visible"
        } else {
            "Overlay enabled but hidden"
        }
    } else {
        "Overlay disabled"
    };
    ui.set_overlay_status_text(state.into());
}

fn run_overlay_update<F>(
    ui: &MainWindow,
    controller: Option<&overlay::OverlayController>,
    update: F,
) where
    F: FnOnce(&overlay::OverlayController) -> anyhow::Result<()>,
{
    let Some(controller) = controller else {
        ui.set_overlay_status_text("Overlay runtime unavailable.".into());
        return;
    };
    match update(controller) {
        Ok(()) => match controller.preferences() {
            Ok(preferences) => apply_overlay_preferences(ui, &preferences),
            Err(error) => warn!(%error, "overlay preferences could not be re-read after update"),
        },
        Err(error) => {
            warn!(%error, "overlay update failed");
            ui.set_overlay_status_text(format!("Overlay update failed: {error}").into());
        }
    }
}

/// User intents for the recording worker thread. Every capture begins
/// with an explicit Start intent from the UI; nothing auto-starts.
#[derive(Debug, Clone, Copy)]
enum RecordingCommand {
    Probe,
    Start,
    PauseResume,
    Stop,
}

fn send_recording_command(
    commands: &Rc<RefCell<Option<std::sync::mpsc::Sender<RecordingCommand>>>>,
    command: RecordingCommand,
) {
    let commands = commands.borrow();
    if let Some(tx) = commands.as_ref()
        && let Err(error) = tx.send(command)
    {
        warn!(%error, "recording command could not be delivered to the worker");
    }
}

fn recording_output_dir() -> std::path::PathBuf {
    match config::AppConfig::default_directory() {
        Ok(dir) => dir.join("recordings"),
        Err(error) => {
            warn!(%error, "app data directory unavailable; recordings would use ./recordings");
            std::path::PathBuf::from("recordings")
        }
    }
}

fn unix_now_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    i64::try_from(millis).unwrap_or(i64::MAX)
}

fn post_recording_progress(
    controller: &mut recording::RecordingController,
    mailbox: &Arc<Mutex<Option<Arc<recording::RecordingProgress>>>>,
) {
    let progress = Arc::new(controller.poll());
    if let Ok(mut slot) = mailbox.lock() {
        *slot = Some(progress);
    }
}

fn record_recording_history(
    worker: &Option<Arc<Mutex<history::HistoryWorker>>>,
    input: history::RecordingMetadataInput,
) {
    let Some(worker) = worker else {
        return;
    };
    let guard = worker
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match guard.try_execute(move |store| store.recordings().insert(&input)) {
        Ok(request) => match request.wait(Duration::from_secs(10)) {
            Ok(Ok(id)) => info!(id, "recording stored in history"),
            Ok(Err(error)) => warn!(%error, "recording could not be stored in history"),
            Err(error) => warn!(%error, "recording history request failed"),
        },
        Err(error) => warn!(%error, "recording history submission failed"),
    }
}

/// Recording worker loop (Stage 6). Owns the FFmpeg controller; probes
/// encoders at startup, executes UI intents, and posts progress snapshots
/// for the GUI timer. On channel disconnect it shuts the controller down
/// (graceful FFmpeg stop) before exiting.
fn run_recording_worker(
    rx: std::sync::mpsc::Receiver<RecordingCommand>,
    mailbox: Arc<Mutex<Option<Arc<recording::RecordingProgress>>>>,
    output_dir: std::path::PathBuf,
    history_worker: Option<Arc<Mutex<history::HistoryWorker>>>,
) {
    use recording::{RecordingState, VideoCodec};

    let mut controller = recording::RecordingController::new();
    let mut started_at_ms: Option<i64> = None;
    let mut last_dims: Option<(u32, u32, f64)> = None;

    match controller.probe(None, None, VideoCodec::default(), true) {
        Ok(_) => info!(
            status = %controller.encoder_status().summary(),
            "recording encoder probe finished"
        ),
        Err(error) => {
            warn!(%error, "recording encoder probe failed (recording stays unavailable until FFmpeg is installed)");
        }
    }
    post_recording_progress(&mut controller, &mailbox);

    loop {
        match rx.recv_timeout(Duration::from_millis(500)) {
            Ok(RecordingCommand::Probe) => {
                match controller.probe(None, None, VideoCodec::default(), true) {
                    Ok(_) => info!(
                        status = %controller.encoder_status().summary(),
                        "recording encoder probe finished"
                    ),
                    Err(error) => warn!(%error, "recording encoder probe failed"),
                }
            }
            Ok(RecordingCommand::Start) => {
                let config = recording::RecordingConfig::with_output_dir(output_dir.clone());
                last_dims = config
                    .resolution
                    .dimensions()
                    .map(|(w, h)| (w, h, f64::from(config.frame_rate.as_u32())));
                started_at_ms = Some(unix_now_ms());
                match controller.start(config) {
                    Ok(()) => info!("recording started"),
                    Err(error) => {
                        warn!(%error, "recording could not start");
                        started_at_ms = None;
                    }
                }
            }
            Ok(RecordingCommand::PauseResume) => {
                let result = match controller.progress().state {
                    RecordingState::Recording { .. } => controller.pause(),
                    RecordingState::Paused { .. } => controller.resume(),
                    _ => Ok(()),
                };
                if let Err(error) = result {
                    warn!(%error, "pause/resume failed");
                }
            }
            Ok(RecordingCommand::Stop) => {
                match controller.stop() {
                    Ok(artifact) => {
                        info!(
                            path = %artifact.output_path.display(),
                            size_bytes = artifact.file_size_bytes,
                            "recording finished"
                        );
                        if let Some(start) = started_at_ms {
                            let (mut width, mut height, fps) = last_dims.unwrap_or((0, 0, 0.0));
                            if let recording::PlaybackValidation::Verified {
                                width: vw,
                                height: vh,
                                ..
                            } = artifact.validation
                            {
                                width = vw;
                                height = vh;
                            }
                            record_recording_history(
                                &history_worker,
                                history::RecordingMetadataInput {
                                    started_at_ms: start,
                                    ended_at_ms: Some(unix_now_ms()),
                                    status: history::RecordingStatus::Completed,
                                    output_path: Some(artifact.output_path.display().to_string()),
                                    file_size_bytes: Some(artifact.file_size_bytes),
                                    duration_ms: Some(
                                        u64::try_from(artifact.active_duration.as_millis())
                                            .unwrap_or(u64::MAX),
                                    ),
                                    width: (width > 0).then_some(width),
                                    height: (height > 0).then_some(height),
                                    nominal_fps: (fps > 0.0).then_some(fps),
                                    video_codec: Some(
                                        artifact.encoder_used.ffmpeg_name().to_owned(),
                                    ),
                                    error: None,
                                },
                            );
                        }
                    }
                    Err(error) => {
                        warn!(%error, "recording stop failed");
                        if let Some(start) = started_at_ms {
                            record_recording_history(
                                &history_worker,
                                history::RecordingMetadataInput {
                                    started_at_ms: start,
                                    ended_at_ms: Some(unix_now_ms()),
                                    status: history::RecordingStatus::Failed,
                                    output_path: None,
                                    file_size_bytes: None,
                                    duration_ms: None,
                                    width: None,
                                    height: None,
                                    nominal_fps: None,
                                    video_codec: None,
                                    error: Some(error.to_string()),
                                },
                            );
                        }
                    }
                }
                started_at_ms = None;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        post_recording_progress(&mut controller, &mailbox);
    }
    controller.shutdown();
}

fn apply_recording_progress(ui: &MainWindow, progress: &recording::RecordingProgress) {
    use recording::RecordingState;

    let (duration, size, detail, is_recording, is_paused, can_start) = match &progress.state {
        RecordingState::Idle => (
            "—".to_owned(),
            "—".to_owned(),
            "Ready. Press Start recording; output goes to the folder below.".to_owned(),
            false,
            false,
            true,
        ),
        RecordingState::Recording {
            encoder_used,
            capture_backend_used,
            ..
        } => (
            format_recording_duration(progress.active_duration),
            format_byte_size(progress.file_size_bytes),
            format!(
                "Recording · {} · {}",
                encoder_used.display_name(),
                capture_backend_used.label()
            ),
            true,
            false,
            false,
        ),
        RecordingState::Paused {
            encoder_used,
            capture_backend_used,
            ..
        } => (
            format_recording_duration(progress.active_duration),
            format_byte_size(progress.file_size_bytes),
            format!(
                "Paused · {} · {}",
                encoder_used.display_name(),
                capture_backend_used.label()
            ),
            false,
            true,
            false,
        ),
        RecordingState::Completed(artifact) => (
            format_recording_duration(artifact.active_duration),
            format_byte_size(artifact.file_size_bytes),
            format!("Saved to {}", artifact.output_path.display()),
            false,
            false,
            true,
        ),
        RecordingState::Failed(error) => (
            "—".to_owned(),
            "—".to_owned(),
            format!("Failed: {error}"),
            false,
            false,
            true,
        ),
    };

    ui.set_rec_duration_label(duration.into());
    ui.set_rec_size_label(size.into());
    ui.set_rec_status_detail(detail.into());
    ui.set_rec_encoder_status(progress.encoder_status.summary().into());
    ui.set_rec_is_recording(is_recording);
    ui.set_rec_is_paused(is_paused);
    ui.set_rec_can_start(can_start);
}

fn format_recording_duration(duration: Duration) -> String {
    let total_secs = duration.as_secs();
    let hours = total_secs / 3600;
    let minutes = (total_secs % 3600) / 60;
    let seconds = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

fn format_byte_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// Maps a live telemetry snapshot into the history engine's input model.
/// Returns `None` only when the snapshot timestamp cannot be represented
/// as Unix milliseconds; per-sensor validation happens in the history DB
/// worker, which rejects (never rewrites) invalid rows.
fn hardware_sample_input(snapshot: &TelemetrySnapshot) -> Option<history::HardwareSampleInput> {
    let captured_at_ms = i64::try_from(
        snapshot
            .sampled_at
            .duration_since(SystemTime::UNIX_EPOCH)
            .ok()?
            .as_millis(),
    )
    .ok()?;

    let sensors = snapshot
        .readings
        .iter()
        .map(|reading| {
            let (status, status_detail) = match &reading.status {
                ReadingStatus::Valid => (history::SensorStatus::Valid, None),
                ReadingStatus::Stale(detail) => {
                    (history::SensorStatus::Stale, Some(detail.clone()))
                }
                ReadingStatus::Unsupported(detail) => {
                    (history::SensorStatus::Unsupported, Some(detail.clone()))
                }
                ReadingStatus::Unavailable(detail) => {
                    (history::SensorStatus::Unavailable, Some(detail.clone()))
                }
                ReadingStatus::Error(detail) => {
                    (history::SensorStatus::Error, Some(detail.clone()))
                }
            };
            history::SensorSampleInput {
                device_id: reading.device_id.clone(),
                sensor_id: reading.sensor_id.clone(),
                display_name: reading.display_name.clone(),
                value: reading.value,
                unit: match reading.unit {
                    Unit::Percent => history::SensorUnit::Percent,
                    Unit::Bytes => history::SensorUnit::Bytes,
                    Unit::Celsius => history::SensorUnit::Celsius,
                    Unit::Megahertz => history::SensorUnit::Megahertz,
                    Unit::Watts => history::SensorUnit::Watts,
                    Unit::RevolutionsPerMinute => history::SensorUnit::RevolutionsPerMinute,
                },
                source: reading.source.clone(),
                status,
                status_detail,
            }
        })
        .collect();

    Some(history::HardwareSampleInput {
        captured_at_ms,
        source: "SamplingWorker".to_owned(),
        summary: truncate_text(&snapshot.summary, 8_000),
        sensors,
    })
}

fn truncate_text(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

fn format_network_snapshot(snapshot: &network_monitor::NetworkSnapshot) -> String {
    use network_monitor::{AdapterOperationalStatus, Measurement};

    let adapters_line = match &snapshot.adapters {
        Measurement::Available(rows) | Measurement::Partial { value: rows, .. } => {
            let up = rows
                .iter()
                .filter(|a| a.operational_status == AdapterOperationalStatus::Up)
                .count();
            let mut down_rate: Option<f64> = None;
            let mut up_rate: Option<f64> = None;
            for adapter in rows {
                if let Measurement::Available(rate) = adapter.received_bytes_per_sec {
                    down_rate = Some(down_rate.unwrap_or(0.0) + rate);
                }
                if let Measurement::Available(rate) = adapter.sent_bytes_per_sec {
                    up_rate = Some(up_rate.unwrap_or(0.0) + rate);
                }
            }
            let rates = match (down_rate, up_rate) {
                (Some(down), Some(up)) => format!(
                    " · download {} · upload {} (interface counters, not a speed test)",
                    format_bytes_per_sec(down),
                    format_bytes_per_sec(up)
                ),
                _ => " · rates unavailable until the second sample".to_owned(),
            };
            format!("Adapters: {up}/{} up{rates}", rows.len())
        }
        Measurement::Unsupported(reason) => format!("Adapters: Unsupported — {reason}"),
        Measurement::Unavailable(reason) => format!("Adapters: Unavailable — {reason}"),
        Measurement::Error(reason) => format!("Adapters: Error — {reason}"),
    };

    let connections_line = match &snapshot.active_connections {
        Measurement::Available(rows) | Measurement::Partial { value: rows, .. } => {
            let tcp = rows
                .iter()
                .filter(|c| c.protocol == network_monitor::ConnectionProtocol::Tcp)
                .count();
            let udp = rows.len().saturating_sub(tcp);
            format!(" · Connections: {tcp} TCP, {udp} UDP endpoints")
        }
        Measurement::Unsupported(reason) => format!(" · Connections: Unsupported — {reason}"),
        Measurement::Unavailable(reason) => format!(" · Connections: Unavailable — {reason}"),
        Measurement::Error(reason) => format!(" · Connections: Error — {reason}"),
    };

    format!(
        "{adapters_line}{connections_line} · Latency, packet loss, per-process usage and Internet reachability: Unsupported (no probe configured; adapter state is not proof of connectivity)."
    )
}

fn format_bytes_per_sec(bytes_per_sec: f64) -> String {
    const UNITS: [&str; 5] = ["B/s", "KB/s", "MB/s", "GB/s", "TB/s"];
    let mut value = bytes_per_sec;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn format_memory(
    used: Option<&SensorReading>,
    total: Option<&SensorReading>,
    available: Option<&SensorReading>,
) -> (String, String) {
    let used_bytes = display_value(used);
    let total_bytes = display_value(total);
    let main_value = match (used_bytes, total_bytes) {
        (Some(used), Some(total)) => format!("{:.1} / {:.1} GiB", used / GIB, total / GIB),
        _ => "—".to_owned(),
    };
    let available_text = display_value(available)
        .map(|bytes| format!("{:.1} GiB available", bytes / GIB))
        .unwrap_or_else(|| "available amount unavailable".to_owned());
    let status = match (used, total) {
        (Some(used_reading), Some(total_reading))
            if display_value(Some(used_reading)).is_some()
                && display_value(Some(total_reading)).is_some() =>
        {
            if let Some(reading) = [used, total, available]
                .into_iter()
                .flatten()
                .find(|reading| !has_numeric_status(reading))
            {
                status_label(&reading.status)
            } else if [used, total, available]
                .into_iter()
                .flatten()
                .any(|reading| matches!(&reading.status, ReadingStatus::Stale(_)))
            {
                format!("{available_text} · Stale · last provider snapshot retained")
            } else {
                format!("{available_text} · read-only")
            }
        }
        (Some(reading), _) if !has_numeric_status(reading) => status_label(&reading.status),
        (_, Some(reading)) if !has_numeric_status(reading) => status_label(&reading.status),
        _ => "Unavailable".to_owned(),
    };
    (main_value, status)
}

const GIB: f64 = 1_073_741_824.0;

fn has_numeric_status(reading: &SensorReading) -> bool {
    matches!(
        &reading.status,
        ReadingStatus::Valid | ReadingStatus::Stale(_)
    )
}

fn display_value(reading: Option<&SensorReading>) -> Option<f64> {
    reading.and_then(|reading| {
        if has_numeric_status(reading) {
            reading.value.filter(|value| value.is_finite())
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

fn hardware_summary(snapshot: &TelemetrySnapshot, is_stale: bool) -> String {
    let age_seconds = SystemTime::now()
        .duration_since(snapshot.sampled_at)
        .unwrap_or_default()
        .as_secs();
    let freshness = if is_stale {
        "Stale · last provider snapshot retained"
    } else {
        "Live · provider-reported"
    };
    format!(
        "{freshness} · snapshot age {age_seconds}s · {}",
        snapshot.summary
    )
}

fn format_device_inventory(snapshot: &TelemetrySnapshot) -> String {
    if snapshot.devices.is_empty() {
        return "No device inventory was returned by the provider.".to_owned();
    }

    snapshot
        .devices
        .iter()
        .map(|device| {
            let status = match &device.status {
                DeviceStatus::Available => "available".to_owned(),
                DeviceStatus::Unavailable(reason) => {
                    format!("unavailable · {}", concise(reason))
                }
                DeviceStatus::Error(reason) => format!("error · {}", concise(reason)),
            };
            format!("{} · {}", device.name, status)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_sensor_inventory(snapshot: &TelemetrySnapshot) -> String {
    if snapshot.readings.is_empty() {
        return "No sensor readings were returned by the provider.".to_owned();
    }

    snapshot
        .readings
        .iter()
        .map(|reading| {
            let device_name = snapshot
                .devices
                .iter()
                .find(|device| device.id.as_str() == reading.device_id.as_str())
                .map(|device| device.name.as_str())
                .unwrap_or(reading.device_id.as_str());
            // Zero-sentinel guard (see is_invalid_celsius): a legacy Valid
            // 0 °C must render as Unavailable, never as a live temperature.
            let numeric_value = if is_invalid_celsius(reading) {
                None
            } else {
                display_value(Some(reading))
            };
            let status = if is_invalid_celsius(reading) {
                "Unavailable · provider reported 0 °C (invalid sentinel)".to_owned()
            } else if has_numeric_status(reading) && numeric_value.is_none() {
                "Error · missing or non-finite numeric value".to_owned()
            } else {
                status_label(&reading.status)
            };
            let value = numeric_value
                .map(|value| format_unit_value(value, reading.unit))
                .unwrap_or_else(|| "—".to_owned());
            format!(
                "{} / {}: {} · {}",
                device_name, reading.display_name, value, status
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn format_unit_value(value: f64, unit: telemetry::Unit) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }
    match unit {
        telemetry::Unit::Percent => format!("{value:.1}%"),
        telemetry::Unit::Bytes if value >= GIB => format!("{:.1} GiB", value / GIB),
        telemetry::Unit::Bytes if value >= 1_048_576.0 => {
            format!("{:.1} MiB", value / 1_048_576.0)
        }
        telemetry::Unit::Bytes if value >= 1_024.0 => {
            format!("{:.1} KiB", value / 1_024.0)
        }
        telemetry::Unit::Bytes => format!("{value:.0} B"),
        telemetry::Unit::Celsius => format!("{value:.1} °C"),
        telemetry::Unit::Megahertz => format!("{value:.0} MHz"),
        telemetry::Unit::Watts => format!("{value:.1} W"),
        telemetry::Unit::RevolutionsPerMinute => format!("{value:.0} RPM"),
    }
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

    #[test]
    fn stale_hardware_view_keeps_last_numeric_values() {
        let at = SystemTime::UNIX_EPOCH;
        let reading = SensorReading::valid(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            42.0,
            Unit::Percent,
            "test provider",
            at,
        );
        let snapshot = TelemetrySnapshot {
            sampled_at: at,
            devices: vec![],
            readings: vec![reading],
            summary: "test".to_owned(),
        };
        let stale = snapshot.into_stale("provider paused");

        let text = format_sensor_inventory(&stale);
        assert!(text.contains("42.0%"));
        assert!(text.contains("Stale · provider paused"));
        assert_eq!(format_percent(stale.reading("cpu.utilization")).0, "42%");
    }

    #[test]
    fn stale_memory_view_retains_values_but_marks_them_stale() {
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
        let snapshot = TelemetrySnapshot {
            sampled_at: at,
            devices: vec![],
            readings: vec![used, total, available],
            summary: "test".to_owned(),
        };
        let stale = snapshot.into_stale("provider paused");
        let (value, status) = format_memory(
            stale.reading("memory.physical_used"),
            stale.reading("memory.physical_total"),
            stale.reading("memory.physical_available"),
        );
        assert_eq!(value, "8.0 / 32.0 GiB");
        assert!(status.contains("Stale"));
    }

    #[test]
    fn hardware_view_does_not_turn_provider_errors_into_zero() {
        let at = SystemTime::UNIX_EPOCH;
        let unavailable = SensorReading::unavailable(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            Unit::Percent,
            "test",
            at,
            "baseline unavailable",
        );
        let error = SensorReading::error(
            "gpu:test",
            "gpu:test.utilization",
            "GPU utilization",
            Unit::Percent,
            "test",
            at,
            "NVML query failed",
        );
        let snapshot = TelemetrySnapshot {
            sampled_at: at,
            devices: vec![telemetry::DeviceInfo {
                id: "gpu:test".to_owned(),
                class: DeviceClass::Gpu,
                name: "Test GPU".to_owned(),
                status: DeviceStatus::Error("NVML query failed".to_owned()),
            }],
            readings: vec![unavailable, error],
            summary: "test".to_owned(),
        };

        let devices = format_device_inventory(&snapshot);
        let sensors = format_sensor_inventory(&snapshot);
        assert!(devices.contains("error · NVML query failed"));
        assert!(sensors.contains("Unavailable · baseline unavailable"));
        assert!(sensors.contains("Error · NVML query failed"));
        assert!(!sensors.contains("0.0%"));
    }

    #[test]
    fn zero_celsius_never_renders_as_a_live_temperature() {
        // Regression for the reported laptop value: a (legacy) Valid
        // 0.0 °C GPU temperature must display as Unavailable everywhere.
        let at = SystemTime::UNIX_EPOCH;
        let zero_temp = SensorReading::valid(
            "gpu:test",
            "gpu:test.temperature",
            "GPU core temperature",
            0.0,
            Unit::Celsius,
            "NVIDIA NVML",
            at,
        );
        let (value, status) = format_temperature(Some(&zero_temp));
        assert_eq!(value, "—");
        assert!(status.contains("Unavailable"));
        assert!(status.contains("invalid sentinel"));
        assert!(status.contains("NVIDIA NVML"));

        let snapshot = TelemetrySnapshot {
            sampled_at: at,
            devices: vec![],
            readings: vec![zero_temp],
            summary: "test".to_owned(),
        };
        let sensors = format_sensor_inventory(&snapshot);
        assert!(!sensors.contains("0.0 °C"));
        assert!(sensors.contains("Unavailable · provider reported 0 °C (invalid sentinel)"));
    }

    #[test]
    fn plausible_temperature_renders_as_a_temperature() {
        let reading = SensorReading::valid(
            "gpu:test",
            "gpu:test.temperature",
            "GPU core temperature",
            62.4,
            Unit::Celsius,
            "NVIDIA NVML",
            SystemTime::UNIX_EPOCH,
        );
        let (value, status) = format_temperature(Some(&reading));
        assert_eq!(value, "62 °C");
        assert!(status.starts_with("Live"));
    }

    #[test]
    fn percent_bars_hide_missing_values_instead_of_showing_zero() {
        let unused = SensorReading::unavailable(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            Unit::Percent,
            "test",
            SystemTime::UNIX_EPOCH,
            "baseline",
        );
        assert_eq!(percent_value(Some(&unused)), -1.0);
        assert_eq!(percent_value(None), -1.0);

        let real_zero = SensorReading::valid(
            "cpu:system",
            "cpu.utilization",
            "CPU utilization",
            0.0,
            Unit::Percent,
            "test",
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(percent_value(Some(&real_zero)), 0.0);
    }

    fn dns_test_report(
        eligible: bool,
        valid_responses: usize,
        median_ms: Option<f64>,
    ) -> crate::dns_benchmark::EndpointReport {
        use crate::dns_benchmark::{
            BenchmarkStats, EndpointReport, EvidenceStatus, FilterClass, PrivacyStatus,
        };
        EndpointReport {
            benchmark_profile_id: "global".into(),
            endpoint_id: "test:v4".into(),
            profile_id: "test".into(),
            provider: "TestDNS".into(),
            variant: "Standard".into(),
            region_label: "Global".into(),
            address: "192.0.2.53".into(),
            port: 53,
            filter_class: FilterClass::Standard,
            evidence_status: EvidenceStatus::SeedNeedsOfficialReview,
            privacy_status: PrivacyStatus::Unknown,
            source_reference_for_review: None,
            note: String::new(),
            measured_at_unix_secs: 1,
            samples: Vec::new(),
            stats: BenchmarkStats {
                scheduled: 20,
                attempted: 20,
                network_unavailable: 0,
                valid_dns_responses: valid_responses,
                noerror_responses: valid_responses,
                positive_answers: valid_responses,
                nxdomain: 0,
                servfail: 0,
                refused: 0,
                other_rcode: 0,
                timeouts: 20 - valid_responses,
                transport_errors: 0,
                invalid_responses: 0,
                response_rate_pct: Some(100.0),
                noerror_rate_pct: Some(100.0),
                positive_answer_rate_pct: Some(100.0),
                timeout_rate_pct: Some(0.0),
                average_response_ms: median_ms,
                median_response_ms: median_ms,
                p95_response_ms: median_ms.map(|v| v * 1.5),
                response_mad_ms: Some(1.0),
                stability_pct: Some(92.0),
                average_positive_answer_ms: median_ms,
                median_positive_answer_ms: median_ms,
                eligible_for_shortlist: eligible,
            },
        }
    }

    #[test]
    fn dns_row_formatting_never_invents_missing_statistics() {
        assert_eq!(&*fmt_ms(Some(12.34)), "12.3 ms");
        assert_eq!(&*fmt_ms(None), "—");
        assert_eq!(&*fmt_pct(Some(100.0)), "100%");
        assert_eq!(&*fmt_pct(Some(95.24)), "95.2%");
        assert_eq!(&*fmt_pct(None), "—");

        let eligible = dns_test_report(true, 20, Some(10.0));
        let rows = format_dns_rows(&[&eligible]);
        assert_eq!(rows.len(), 1);
        assert_eq!(&*rows[0].provider, "TestDNS · Standard");
        assert_eq!(&*rows[0].median, "10.0 ms");
        assert_eq!(&*rows[0].badge, "SHORTLIST");
        assert!(rows[0].eligible);

        let silent = dns_test_report(false, 0, None);
        let rows = format_dns_rows(&[&silent]);
        assert_eq!(&*rows[0].badge, "NO RESPONSE");
        assert_eq!(&*rows[0].median, "—");
        assert!(!rows[0].eligible);
    }

    #[test]
    fn log_rotation_only_triggers_above_the_limit() {
        assert!(!should_rotate(0, LOG_ROTATION_BYTES));
        assert!(!should_rotate(LOG_ROTATION_BYTES, LOG_ROTATION_BYTES));
        assert!(should_rotate(LOG_ROTATION_BYTES + 1, LOG_ROTATION_BYTES));
    }

    #[test]
    fn log_rotation_moves_an_oversized_file_aside() {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-log-rotation-test-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create test dir");
        let path = dir.join("titan.log");
        std::fs::write(&path, b"x".repeat(64)).expect("write oversized log");

        assert!(rotate_log_if_needed(&path, 16));
        assert!(!path.exists());
        assert!(dir.join("titan.log.1").is_file());

        // A second call on the missing file is a harmless no-op.
        assert!(!rotate_log_if_needed(&path, 16));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn unix_ms_formats_known_utc_instants() {
        assert_eq!(format_unix_ms_utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(
            format_unix_ms_utc(1_700_000_000_000),
            "2023-11-14 22:13:20 UTC"
        );
        assert_eq!(
            format_unix_ms_utc(951_782_400_000),
            "2000-02-29 00:00:00 UTC"
        );
    }

    #[test]
    fn history_recent_text_is_honest_when_store_is_empty() {
        let overview = history::HistoryOverview {
            hardware_samples: 0,
            dns_sessions: 0,
            game_sessions: 0,
            performance_sessions: 0,
            recordings: 0,
            latest_hardware_sample_at_ms: None,
            latest_game_session: None,
            latest_dns_session: None,
            latest_performance_session: None,
            latest_recording: None,
        };
        let text = format_history_recent(&overview);
        assert!(text.contains("No history recorded yet"));
        let counts = format_history_counts(&overview);
        assert!(counts.contains("Telemetry samples: 0"));
        assert!(counts.contains("Recordings: 0"));
    }
}
