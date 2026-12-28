#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod games;
mod gaming_mode;
mod network_apps;
mod processes;
mod provider;
mod providers;
mod requirements;
mod scheduler;
mod sessions;
mod state;
mod telemetry;
mod theme;

use anyhow::{Context, Result};
use config::AppConfig;
use games::{GameEntry, GameLibrary, ScanOptions, default_steam_dirs};
use processes::{ProcessInfo, ProcessPoller};
use gaming_mode::{ClosedRecord, NuisanceCandidate};
use network_apps::AppTraffic;
use requirements::{
    HardwareProfile, ManualSpec, ManualSpecs, PcRequirements, RequirementsCache,
};
use sessions::{SessionTracker, format_duration, format_unix_datetime};
use std::collections::HashSet;
use scheduler::{SamplingMode, SamplingWorker};
use slint::{ComponentHandle, Timer, TimerMode};
use state::{AppEvent, AppState, Page};
use std::sync::Arc;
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

    let mut config = AppConfig::load().context("failed to load application configuration")?;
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
    ui.set_telemetry_state("Waiting".into());
    let ui_weak = ui.as_weak();
    // Shared between the navigation and theme callbacks (single GUI thread).
    let state = std::rc::Rc::new(std::cell::RefCell::new(AppState::default()));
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
    let mut theme_config = config.clone();
    let theme_config_path = config_path.clone();
    let theme_state = std::rc::Rc::clone(&state);
    ui.on_apply_theme(move |theme_id| {
        let theme = ThemeId::from_id(theme_id);
        theme_state
            .borrow_mut()
            .dispatch(AppEvent::ApplyTheme(theme));
        theme_config.set_theme(theme);
        if let Err(error) = theme_config.save_to(&theme_config_path) {
            warn!(%error, theme = theme.as_str(), "theme applied in memory but could not be persisted");
        } else {
            info!(theme = theme.as_str(), "theme applied and persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_theme_id(theme.id());
            ui.set_theme_name(theme.display_name().into());
        }
    });

    // Stored preferences only: neither toggle registers anything with the
    // OS in this milestone, and the Settings page says so explicitly.
    let ui_weak = ui.as_weak();
    let mut startup_config = config.clone();
    let startup_config_path = config_path.clone();
    ui.on_set_startup(move |enabled| {
        startup_config.launch_at_startup = enabled;
        if let Err(error) = startup_config.save_to(&startup_config_path) {
            warn!(%error, "startup preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_startup_enabled(enabled);
        }
    });

    let ui_weak = ui.as_weak();
    let mut minimized_config = config.clone();
    let minimized_config_path = config_path.clone();
    ui.on_set_start_minimized(move |enabled| {
        minimized_config.start_minimized = enabled;
        if let Err(error) = minimized_config.save_to(&minimized_config_path) {
            warn!(%error, "start-minimized preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_start_minimized_enabled(enabled);
        }
    });
    // Game library (ticket 03) + playtime (ticket 04): the library is
    // scanned once at startup into an in-memory cache; Rescan forces a
    // fresh pass. Launching goes through games::launch_game (steam://
    // for Steam games, exe with its folder as working directory
    // otherwise). Sessions load from sessions.json; an open session
    // left by a crash is closed at its last heartbeat (R3).
    let scan_options = scan_options_from_config(&config);
    let sessions_path = data_file_path("sessions.json");
    let mut tracker = match sessions_path.as_deref() {
        Some(path) => SessionTracker::load_from(path).unwrap_or_else(|error| {
            warn!(%error, "session history unreadable; starting with empty history");
            SessionTracker::new()
        }),
        None => SessionTracker::new(),
    };
    let recovered = tracker.recover_interrupted();
    if recovered > 0 {
        info!(
            recovered,
            "closed interrupted play session(s) at their last heartbeat"
        );
        if let Some(path) = sessions_path.as_deref() {
            if let Err(error) = tracker.save_to(path) {
                warn!(%error, "could not persist recovered sessions");
            }
        }
    }
    let req_cache_path = data_file_path("steam-requirements.json");
    let mut req_cache = match req_cache_path.as_deref() {
        Some(path) => RequirementsCache::load_from(path).unwrap_or_else(|error| {
            warn!(%error, "Steam requirements cache unreadable; starting empty");
            RequirementsCache::default()
        }),
        None => RequirementsCache::default(),
    };
    let manual_path = data_file_path("manual-specs.json");
    let manual_specs = match manual_path.as_deref() {
        Some(path) => ManualSpecs::load_from(path).unwrap_or_else(|error| {
            warn!(%error, "manual game specs unreadable; starting empty");
            ManualSpecs::default()
        }),
        None => ManualSpecs::default(),
    };
    let gaming = std::rc::Rc::new(std::cell::RefCell::new(GamingRuntime {
        library: GameLibrary::new(),
        tracker,
        sessions_path,
        last_processes: Vec::new(),
        req_cache,
        req_rx: None,
        req_cache_path,
        manual_specs,
        manual_path,
        hw_profile: HardwareProfile::default(),
        ignored_network: config.ignored_network_apps.iter().cloned().collect(),
        last_traffic: Vec::new(),
        nuisance_toggles: config.nuisance_toggles.clone(),
        gaming_auto_close: config.gaming_auto_close,
        last_candidates: Vec::new(),
        closed_records: Vec::new(),
        config: config.clone(),
        config_path: config_path.clone(),
    }));
    {
        let mut gaming = gaming.borrow_mut();
        let found = gaming.library.get_or_scan(&scan_options);
        info!(games = found.len(), "game library scanned at startup");
        spawn_missing_requirements(&mut gaming);
    }
    let ui_weak = ui.as_weak();
    let launch_gaming = std::rc::Rc::clone(&gaming);
    ui.on_launch_game(move |index| {
        if index < 0 {
            warn!(index, "ignored out-of-range launch request");
            return;
        }
        let game = launch_gaming.borrow().library.get(index as usize).cloned();
        let Some(game) = game else {
            warn!(
                index,
                "launch requested for a game that is no longer listed"
            );
            return;
        };
        let status = match games::launch_game(&game) {
            Ok(()) => {
                info!(game = %game.name, "game launch requested");
                format!("Launched {}", game.name)
            }
            Err(error) => {
                warn!(%error, game = %game.name, "game launch failed");
                format!("Could not launch {}: {error}", game.name)
            }
        };
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_library_status(status.into());
        }
    });

    let ui_weak = ui.as_weak();
    let rescan_gaming = std::rc::Rc::clone(&gaming);
    let rescan_options = scan_options.clone();
    ui.on_rescan_games(move || {
        let count = {
            let mut runtime = rescan_gaming.borrow_mut();
            let count = runtime.library.rescan(&rescan_options).len();
            drain_requirements(&mut runtime);
            spawn_missing_requirements(&mut runtime);
            count
        };
        info!(games = count, "game library rescanned");
        if let Some(ui) = ui_weak.upgrade() {
            refresh_library_ui(&ui, &rescan_gaming.borrow(), unix_now(), None);
        }
    });

    // Traffic ignore switch (ticket 15, R2): persisted in settings.toml.
    let ui_weak = ui.as_weak();
    let ignore_gaming = std::rc::Rc::clone(&gaming);
    ui.on_toggle_ignore(move |key, ignored| {
        {
            let mut runtime = ignore_gaming.borrow_mut();
            if ignored {
                runtime.ignored_network.insert(key.clone());
            } else {
                runtime.ignored_network.remove(&key);
            }
            let mut persisted: Vec<String> = runtime.ignored_network.iter().cloned().collect();
            persisted.sort();
            runtime.config.ignored_network_apps = persisted;
            persist_gaming_config(&runtime);
        }
        if let Some(ui) = ui_weak.upgrade() {
            refresh_library_ui(&ui, &ignore_gaming.borrow(), unix_now(), None);
        }
    });

    // Per-rule nuisance toggle (ticket 18, R1): persisted as key=value.
    let ui_weak = ui.as_weak();
    let toggle_gaming = std::rc::Rc::clone(&gaming);
    ui.on_toggle_nuisance(move |index, enabled| {
        let Some(rule) = gaming_mode::NUISANCE_RULES.get(index.max(0) as usize) else {
            warn!(index, "ignored out-of-range nuisance toggle");
            return;
        };
        {
            let rule_key = rule.key;
            let mut runtime = toggle_gaming.borrow_mut();
            runtime.nuisance_toggles =
                gaming_mode::apply_toggle(&runtime.nuisance_toggles, rule_key, enabled);
            runtime.config.nuisance_toggles = runtime.nuisance_toggles.clone();
            persist_gaming_config(&runtime);
        }
        if let Some(ui) = ui_weak.upgrade() {
            refresh_library_ui(&ui, &toggle_gaming.borrow(), unix_now(), None);
        }
    });

    // Manual close of one rule's candidates (ticket 18, R3).
    let ui_weak = ui.as_weak();
    let close_gaming = std::rc::Rc::clone(&gaming);
    ui.on_close_nuisance(move |index| {
        let Some(rule) = gaming_mode::NUISANCE_RULES.get(index.max(0) as usize) else {
            warn!(index, "ignored out-of-range nuisance close");
            return;
        };
        let rule_key = rule.key;
        {
            let mut runtime = close_gaming.borrow_mut();
            let candidates: Vec<NuisanceCandidate> = runtime
                .last_candidates
                .iter()
                .filter(|candidate| candidate.rule_key == rule_key)
                .cloned()
                .collect();
            for candidate in &candidates {
                close_one(&mut runtime, candidate);
            }
            let closed_pids: HashSet<u32> =
                candidates.iter().map(|candidate| candidate.pid).collect();
            runtime
                .last_candidates
                .retain(|candidate| !closed_pids.contains(&candidate.pid));
        }
        if let Some(ui) = ui_weak.upgrade() {
            refresh_library_ui(&ui, &close_gaming.borrow(), unix_now(), None);
        }
    });

    // Automatic-close preference (ticket 18, R3): stored, applied on
    // the next detection poll.
    let ui_weak = ui.as_weak();
    let auto_gaming = std::rc::Rc::clone(&gaming);
    ui.on_set_gaming_auto(move |enabled| {
        {
            let mut runtime = auto_gaming.borrow_mut();
            runtime.gaming_auto_close = enabled;
            runtime.config.gaming_auto_close = enabled;
            persist_gaming_config(&runtime);
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_auto_close(enabled);
        }
    });

    // Manual spec for a standalone game (ticket 05, R4). Inputs arrive
    // as strings (the page's row index plus GB amounts); everything is
    // validated here, nothing panics on bad input.
    let ui_weak = ui.as_weak();
    let manual_gaming = std::rc::Rc::clone(&gaming);
    ui.on_save_manual_spec(move |index_text, ram_text, vram_text| {
        let parsed_index = index_text.trim().parse::<usize>().ok();
        let mut runtime = manual_gaming.borrow_mut();
        let status = match parsed_index
            .and_then(|index| runtime.library.get(index).cloned())
        {
            None => "Manual spec: game # not found in the list.".to_owned(),
            Some(game) => {
                let spec = ManualSpec {
                    min_ram_mb: requirements::parse_gb_to_mb(&ram_text),
                    min_vram_mb: requirements::parse_gb_to_mb(&vram_text),
                };
                if spec.min_ram_mb.is_none() && spec.min_vram_mb.is_none() {
                    "Manual spec needs at least RAM or VRAM in GB.".to_owned()
                } else {
                    runtime.manual_specs.insert(game.key(), spec);
                    if let Some(path) = runtime.manual_path.as_deref() {
                        if let Err(error) = runtime.manual_specs.save_to(path) {
                            warn!(%error, "could not persist manual game spec");
                        }
                    }
                    format!("Manual spec saved for {} (used as a suggestion).", game.name)
                }
            }
        };
        drop(runtime);
        if let Some(ui) = ui_weak.upgrade() {
            refresh_library_ui(&ui, &manual_gaming.borrow(), unix_now(), Some(&status));
        }
    });

    if let Some(ui_window) = ui.as_weak().upgrade() {
        refresh_library_ui(&ui_window, &gaming.borrow(), unix_now(), None);
    }

    // `config` itself is consumed by the clones above.
    let _ = &mut config;

    let (latest_snapshot, worker) = SamplingWorker::start(SamplingMode::Normal)
        .context("failed to start bounded telemetry worker")?;
    // The timer closure (and only it) drives adaptive mode switches;
    // the worker lives in a cell so the closure can borrow it while
    // the main function still owns shutdown after the event loop.
    let worker_cell = std::rc::Rc::new(std::cell::RefCell::new(Some(worker)));
    let timer_worker = std::rc::Rc::clone(&worker_cell);
    let timer_gaming = std::rc::Rc::clone(&gaming);
    let ui_weak = ui.as_weak();
    let timer = Timer::default();
    let mut last_snapshot: Option<Arc<TelemetrySnapshot>> = None;
    let mut last_update = Instant::now();
    let mut stale_notice_shown = false;
    let mut process_poller = ProcessPoller::new();
    let mut poll_tick: u64 = 0;
    let mut current_mode = SamplingMode::Normal;
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        // Game detection + session tracking (ticket 04): poll the
        // process list every third second (~one poll granularity),
        // feed the matcher into the session state machine, persist
        // on change, switch the sampler to Gaming while a game runs
        // (R5), and refresh the Gaming page (totals/last session R4).
        poll_tick += 1;
        if poll_tick % 3 == 0 {
            let processes = process_poller.poll();
            let now = unix_now();
            let mut runtime = timer_gaming.borrow_mut();
            runtime.last_processes = processes.clone();
            let detected = detect_running_game(&processes, runtime.library.games());
            let previous_active = runtime.tracker.active_key().map(str::to_owned);
            let changed = runtime.tracker.observe(detected.as_ref(), now);
            // A brand-new gaming session starts with a clean
            // closed-apps list (ticket 18, R5: the list describes
            // this session; it is never acted on automatically).
            let active_now = runtime.tracker.active_key().map(str::to_owned);
            if active_now.is_some() && active_now != previous_active {
                runtime.closed_records.clear();
            }
            // Steam requirements fetched in the background land here
            // (ticket 05); the channel ends when the fetcher is done.
            drain_requirements(&mut runtime);
            // Traffic (15) + nuisance watching (18) run only while a
            // game is playing (15 R4 / 18 depends on 04 detection).
            let active_game = runtime
                .tracker
                .active_key()
                .and_then(|key| {
                    runtime
                        .library
                        .games()
                        .iter()
                        .find(|game| game.key() == key)
                        .cloned()
                });
            if let Some(game) = &active_game {
                let counts = network_apps::connection_counts_by_pid();
                let apps = network_apps::aggregate_traffic(&processes, &counts);
                runtime.last_traffic = network_apps::ui_traffic_rows(
                    &apps,
                    &runtime.ignored_network,
                    game,
                    &processes,
                );
                let enabled_rules =
                    gaming_mode::enabled_rule_keys(&runtime.nuisance_toggles);
                let candidates = gaming_mode::find_candidates(
                    &processes,
                    &enabled_rules,
                    std::process::id(),
                    &runtime.ignored_network,
                );
                runtime.last_candidates = candidates.clone();
                if gaming_mode::decide_action(runtime.gaming_auto_close, &candidates)
                    == gaming_mode::GamingAction::AutoClose
                {
                    for candidate in &candidates {
                        close_one(&mut runtime, candidate);
                    }
                    runtime.last_candidates.clear();
                }
            } else {
                runtime.last_traffic.clear();
                runtime.last_candidates.clear();
            }
            if changed {
                if let Some(path) = runtime.sessions_path.as_deref() {
                    if let Err(error) = runtime.tracker.save_to(path) {
                        warn!(%error, "could not persist play sessions");
                    }
                }
            }
            let desired_mode = if runtime.tracker.active_session().is_some() {
                SamplingMode::Gaming
            } else {
                SamplingMode::Normal
            };
            if desired_mode != current_mode {
                current_mode = desired_mode;
                if let Some(worker) = timer_worker.borrow().as_ref() {
                    if let Err(error) = worker.set_mode(desired_mode) {
                        warn!(%error, "could not switch sampling mode");
                    } else {
                        info!(?desired_mode, "sampling mode switched by game detection");
                    }
                }
            }
            drop(runtime);
            if let Some(ui) = ui_weak.upgrade() {
                refresh_library_ui(&ui, &timer_gaming.borrow(), now, None);
            }
        }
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
                timer_gaming.borrow_mut().hw_profile =
                    requirements::HardwareProfile::from_snapshot(snapshot.as_ref());
            }
        }

        if !received_new_snapshot && last_update.elapsed() >= SamplingMode::Normal.interval() * 3 {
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
    });

    info!(
        sampling_interval_seconds = SamplingMode::Normal.interval().as_secs(),
        "desktop shell and read-only telemetry pipeline ready"
    );
    let result = ui.run().context("Slint event loop failed");
    timer.stop();
    drop(timer);
    if let Some(worker) = worker_cell.borrow_mut().take() {
        drop(worker);
    }
    info!("application event loop ended");
    result
}

/// Scan options from persisted config: platform Steam locations plus the
/// folders the user listed in `settings.toml` (`custom_game_folders`).
fn scan_options_from_config(config: &AppConfig) -> ScanOptions {
    ScanOptions {
        steam_dirs: default_steam_dirs(),
        user_folders: config
            .custom_game_folders
            .iter()
            .map(std::path::PathBuf::from)
            .collect(),
    }
}

/// Shared gaming state (tickets 03–05, 15, 18): the GUI thread owns
/// this through an `Rc<RefCell<..>>`, exactly like the theme state.
/// The 1-second UI timer is the only poller; callbacks mutate through
/// the same cell, so library, sessions and the latest process list
/// can never disagree with each other.
struct GamingRuntime {
    library: GameLibrary,
    tracker: SessionTracker,
    sessions_path: Option<std::path::PathBuf>,
    /// Most recent process poll (ticket 04 detection feeds tickets
    /// 15/18 evaluation); empty until the first poll tick.
    last_processes: Vec<ProcessInfo>,
    /// Steam requirements cache (ticket 05): fetched rows plus the
    /// background fetcher channel, drained on each UI tick.
    req_cache: RequirementsCache,
    req_rx: Option<std::sync::mpsc::Receiver<(u32, PcRequirements)>>,
    req_cache_path: Option<std::path::PathBuf>,
    manual_specs: ManualSpecs,
    manual_path: Option<std::path::PathBuf>,
    /// Hardware profile from the latest telemetry snapshot (the
    /// comparison side of every suggestion).
    hw_profile: HardwareProfile,
    /// User-ignored traffic apps (ticket 15); doubles as the
    /// protected-apps set for gaming mode (ticket 18, R4).
    ignored_network: HashSet<String>,
    /// Latest traffic rows `(app, ignored)`; empty unless a game runs.
    last_traffic: Vec<(AppTraffic, bool)>,
    /// Persisted per-rule nuisance toggles (ticket 18), mirrored into
    /// `config.nuisance_toggles` on every change.
    nuisance_toggles: Vec<String>,
    gaming_auto_close: bool,
    last_candidates: Vec<NuisanceCandidate>,
    closed_records: Vec<ClosedRecord>,
    config: AppConfig,
    config_path: std::path::PathBuf,
}

/// File inside the per-user app-data directory (next to settings.toml
/// and logs/). `None` when no config directory can be determined —
/// callers then run memory-only instead of crashing.
fn data_file_path(file_name: &str) -> Option<std::path::PathBuf> {
    AppConfig::default_directory()
        .ok()
        .map(|dir| dir.join(file_name))
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Pure detection glue (ticket 04 R1): running processes + library ->
/// the `(key, name)` observation fed to the session tracker.
fn detect_running_game(
    processes: &[ProcessInfo],
    library: &[GameEntry],
) -> Option<(String, String)> {
    let index = sessions::match_running_game(processes, library)?;
    let game = &library[index];
    Some((game.key(), game.name.clone()))
}

/// Playtime line for one library row (ticket 04 R4): recorded total
/// plus the latest session. The open session (if this is the running
/// game) measures to its last heartbeat; the NOW PLAYING card shows
/// the live elapsed time.
fn playtime_text(runtime: &GamingRuntime, game: &GameEntry) -> String {
    let key = game.key();
    match runtime.tracker.last_session_for(&key) {
        None => "Playtime: not tracked yet".to_owned(),
        Some(last) => {
            let total = runtime.tracker.total_seconds_for(&key);
            let last_end = last.ended_at.unwrap_or(last.last_seen_at);
            format!(
                "Total: {} · Last session {} ({})",
                format_duration(total),
                format_unix_datetime(last.started_at),
                format_duration((last_end - last.started_at).max(0))
            )
        }
    }
}

/// Pushes the library + session state into the Gaming page models.
/// `status` overrides the computed library summary line (recent
/// launch result, etc.); the periodic detection refresh passes
/// `None`, which restores the computed summary — see
/// [`library_summary`]. Suggestion text is filled by ticket 05.
fn refresh_library_ui(ui: &MainWindow, runtime: &GamingRuntime, now: i64, status: Option<&str>) {
    let rows: Vec<GameRow> = runtime
        .library
        .games()
        .iter()
        .enumerate()
        .map(|(index, game)| GameRow {
            idx: index as i32,
            name: game.name.clone().into(),
            detail: game.detail().into(),
            playtime: playtime_text(runtime, game).into(),
            suggestion: suggestion_text(runtime, game, index).into(),
            can_launch: game.is_launchable(),
        })
        .collect();
    ui.set_games_model(slint::ModelRc::new(slint::VecModel::from(rows)));
    ui.set_library_status(
        status
            .map(str::to_owned)
            .unwrap_or_else(|| library_summary(runtime))
            .into(),
    );
    let now_playing = match runtime.tracker.active_session() {
        Some(session) => format!(
            "{} — {} in this session",
            session.game_name,
            format_duration((now - session.started_at).max(0))
        ),
        None => "No game is running.".to_owned(),
    };
    ui.set_now_playing(now_playing.into());

    // Traffic rows (ticket 15): only populated while a game runs.
    let traffic_rows: Vec<TrafficRow> = runtime
        .last_traffic
        .iter()
        .map(|(app, ignored)| TrafficRow {
            key: app.key.clone().into(),
            name: app.name.clone().into(),
            detail: format!("{} active connections (approx. traffic)", app.connections)
                .into(),
            ignored: *ignored,
        })
        .collect();
    ui.set_traffic_model(slint::ModelRc::new(slint::VecModel::from(traffic_rows)));

    // Nuisance rows (ticket 18): one per default rule.
    let enabled_rules = gaming_mode::enabled_rule_keys(&runtime.nuisance_toggles);
    let nuisance_rows: Vec<NuisanceRow> = gaming_mode::NUISANCE_RULES
        .iter()
        .enumerate()
        .map(|(index, rule)| {
            let enabled = enabled_rules.contains(rule.key);
            let matching: Vec<&NuisanceCandidate> = runtime
                .last_candidates
                .iter()
                .filter(|candidate| candidate.rule_key == rule.key)
                .collect();
            let (candidate, detail) = if !enabled {
                (false, "Off — this group is ignored in gaming mode".to_owned())
            } else if matching.is_empty() {
                (
                    false,
                    "Watching — nothing over the CPU/thread threshold right now"
                        .to_owned(),
                )
            } else {
                let first = matching[0];
                let extra = if matching.len() > 1 {
                    format!(" · +{} more process(es)", matching.len() - 1)
                } else {
                    String::new()
                };
                (
                    true,
                    format!(
                        "Candidate: {} (pid {}) — {}{extra}",
                        first.process_name, first.pid, first.reason
                    ),
                )
            };
            NuisanceRow {
                idx: index as i32,
                name: format!("{} ({})", rule.display_name, rule.process_names.join(", "))
                    .into(),
                detail: detail.into(),
                enabled,
                candidate,
            }
        })
        .collect();
    ui.set_nuisance_model(slint::ModelRc::new(slint::VecModel::from(nuisance_rows)));
    ui.set_gaming_status(gaming_status_text(runtime).into());
    ui.set_closed_list(gaming_mode::format_closed_list(&runtime.closed_records).into());
    ui.set_gaming_auto_close(runtime.gaming_auto_close);
}

/// Suggestion line for one library row (ticket 05, R3+R5): Steam
/// cache first, manual spec second, honest unknown otherwise. The
/// hardware side comes from the latest telemetry snapshot.
fn suggestion_text(runtime: &GamingRuntime, game: &GameEntry, index: usize) -> String {
    match requirements::requirements_for_game(game, &runtime.req_cache, &runtime.manual_specs)
    {
        Some(requirements) => {
            requirements::evaluate(&requirements, &runtime.hw_profile).line()
        }
        None => {
            if game.appid.is_some() {
                "Suggestion: unknown — Steam requirements not cached yet (fetched once in the background when online)"
                    .to_owned()
            } else {
                format!("Suggestion: unknown — enter a manual spec below for game #{index}")
            }
        }
    }
}

/// Status line above the nuisance list (ticket 18, R3).
fn gaming_status_text(runtime: &GamingRuntime) -> String {
    match runtime.tracker.active_session() {
        None => {
            "Gaming mode waits for a running game; nuisance watching starts with the session."
                .to_owned()
        }
        Some(session) => {
            if runtime.gaming_auto_close {
                format!(
                    "Auto-close ON — over-threshold nuisance apps in {} are closed as they appear. Protected processes are never touched.",
                    session.game_name
                )
            } else {
                format!(
                    "Manual mode — {} candidate(s) over the CPU/thread threshold in {}. Review each reason, then close what you want.",
                    runtime.last_candidates.len(),
                    session.game_name
                )
            }
        }
    }
}

/// Persists the gaming-related settings (ignored apps, nuisance
/// toggles, auto-close) through the shared config file.
fn persist_gaming_config(runtime: &GamingRuntime) {
    if let Err(error) = runtime.config.save_to(&runtime.config_path) {
        warn!(%error, "gaming preferences could not be persisted");
    }
}

/// Closes one candidate exactly once during this session and records
/// it for the post-session list (ticket 18, R5). Protection was
/// already enforced by `find_candidates`.
fn close_one(runtime: &mut GamingRuntime, candidate: &NuisanceCandidate) {
    if runtime
        .closed_records
        .iter()
        .any(|record| record.pid == candidate.pid)
    {
        return;
    }
    match gaming_mode::close_candidate(candidate, unix_now()) {
        Ok(record) => {
            info!(
                app = %record.display_name,
                pid = record.pid,
                reason = %record.reason,
                "gaming mode closed a nuisance app"
            );
            runtime.closed_records.push(record);
        }
        Err(error) => {
            warn!(%error, pid = candidate.pid, "could not close nuisance app");
        }
    }
}

/// Moves every arrived Steam-requirements fetch into the in-memory
/// cache and drops the receiver once the fetcher thread has finished
/// (ticket 05). The fetcher owns the on-disk cache file meanwhile.
fn drain_requirements(runtime: &mut GamingRuntime) {
    let Some(receiver) = runtime.req_rx.take() else {
        return;
    };
    let (arrived, done) = requirements::drain_fetch_results(&mut runtime.req_cache, &receiver);
    if arrived > 0 {
        info!(arrived, "Steam requirements fetched in the background");
    }
    if !done {
        runtime.req_rx = Some(receiver);
    }
}

/// Starts the one-shot background fetcher for Steam games whose
/// requirements are not cached yet (ticket 05, R1). No-op while a
/// fetch is already running or when nothing is missing.
fn spawn_missing_requirements(runtime: &mut GamingRuntime) {
    if runtime.req_rx.is_some() {
        return;
    }
    let missing: Vec<u32> = runtime
        .library
        .games()
        .iter()
        .filter_map(|game| game.appid)
        .filter(|appid| !runtime.req_cache.contains(*appid))
        .collect();
    if !missing.is_empty() {
        info!(
            count = missing.len(),
            "fetching Steam requirements in the background"
        );
        runtime.req_rx = Some(requirements::spawn_requirements_fetcher(
            missing,
            runtime.req_cache_path.clone(),
        ));
    }
}

fn library_summary(runtime: &GamingRuntime) -> String {
    if runtime.library.games().is_empty() {
        "No games found yet. Use \u{201c}Rescan library\u{201d}, or add a folder under          custom_game_folders in settings.toml."
            .to_owned()
    } else {
        format!(
            "{} game(s) found locally. Steam games launch through steam://.",
            runtime.library.games().len()
        )
    }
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
        Page::Gaming => {
            "Installed games, live session tracking and playtime totals — launchable from this list."
        }
        Page::Performance => {
            "Frame-time analysis is planned; unsupported metrics stay unsupported."
        }
        Page::CoolingGpu => {
            "Read-only GPU and cooling telemetry. Controls are prohibited in this stage."
        }
        Page::Network => {
            "Network usage and DNS benchmarking are planned. No DNS changes are ever made silently."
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
        Page::Gaming => {
            "The library and sessions are stored locally on this PC. Launching never injects into or modifies a game process."
        }
        _ => {
            "This section is reserved for a later milestone; read-only hardware sampling remains active."
        }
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
}
