#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod games;
mod gamingmode;
mod netmonitor;
mod processes;
mod provider;
mod providers;
mod recommend;
mod scheduler;
mod sessions;
mod state;
mod telemetry;
mod theme;

use anyhow::{Context, Result};
use config::AppConfig;
use games::GameEntry;
use scheduler::{SamplingMode, SamplingWorker};
use sessions::{SessionTracker, SessionTransition};
use slint::{ComponentHandle, Timer, TimerMode};
use state::{AppEvent, AppState, Page};
use std::collections::{BTreeMap, BTreeSet};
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

    // Game library (ticket 03): load the on-disk cache when present so
    // later launches do not rescan the whole PC; the first run scans
    // Steam, the uninstall registry, the Start menu and `game_folders`.
    let library_cache_path = games::library_cache_path();
    let scan_roots = games::default_scan_roots(&config.game_folders);
    let (initial_games, library_from_cache) =
        games::library_or_cache(library_cache_path.as_deref(), &scan_roots);
    info!(
        count = initial_games.len(),
        from_cache = library_from_cache,
        "game library ready"
    );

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
    // Shared with the launch/rescan callbacks below (single GUI thread).
    let games_state = std::rc::Rc::new(std::cell::RefCell::new(initial_games));
    // Play sessions (ticket 04): load persisted history and close any
    // session left open by a crashed/killed previous run (R3).
    let sessions_file = sessions::sessions_path();
    let mut initial_tracker = sessions_file
        .as_deref()
        .and_then(sessions::load_sessions)
        .unwrap_or_default();
    if initial_tracker.recover_open_session() {
        info!("recovered an unfinished play session from the previous run");
        if let Some(path) = sessions_file.as_deref() {
            if let Err(error) = sessions::save_sessions(path, &initial_tracker) {
                warn!(%error, "could not persist recovered play sessions");
            }
        }
    }
    let sessions_state = std::rc::Rc::new(std::cell::RefCell::new(initial_tracker));
    // Suggestion inputs (ticket 05): hardware profile starts unknown and
    // is filled from the first telemetry snapshot; Steam requirements and
    // manual specs load from their local caches.
    let hardware_state = std::rc::Rc::new(std::cell::RefCell::new(
        recommend::HardwareProfile::default(),
    ));
    let requirements_cache_file = recommend::requirements_cache_path();
    let requirements_cache_state = std::rc::Rc::new(std::cell::RefCell::new(
        requirements_cache_file
            .as_deref()
            .map(recommend::load_requirements_cache)
            .unwrap_or_default(),
    ));
    let manual_specs_file = recommend::manual_specs_path();
    let manual_specs_state = std::rc::Rc::new(std::cell::RefCell::new(
        manual_specs_file
            .as_deref()
            .map(recommend::load_manual_specs)
            .unwrap_or_default(),
    ));
    // Traffic monitor state (ticket 15): persisted ignore list plus the
    // sampler baseline, which only lives while a game session runs.
    let ignored_apps_state = std::rc::Rc::new(std::cell::RefCell::new(
        config
            .ignored_apps
            .iter()
            .map(|app| app.trim().to_ascii_lowercase())
            .filter(|app| !app.is_empty())
            .collect::<BTreeSet<String>>(),
    ));
    let traffic_sampler_state =
        std::rc::Rc::new(std::cell::RefCell::new(netmonitor::TrafficSampler::new()));
    let traffic_rates_state = std::rc::Rc::new(std::cell::RefCell::new(Vec::<
        netmonitor::TrafficRate,
    >::new()));
    // Gaming mode (ticket 18): nuisance prefs merged with defaults; the
    // protected self name comes from the running executable file name.
    let gaming_state = std::rc::Rc::new(std::cell::RefCell::new(gamingmode::GamingModeState::new(
        gamingmode::default_prefs(&config.nuisance_apps),
        config.gaming_auto_close,
    )));
    let self_exe_name = std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_ascii_lowercase())
        })
        .unwrap_or_else(|| "titan-desktop.exe".to_owned());
    refresh_gaming_ui(
        &ui,
        &games_state.borrow(),
        &sessions_state.borrow(),
        &collect_gaming_extras(
            &hardware_state,
            &requirements_cache_state,
            &manual_specs_state,
        ),
        if library_from_cache {
            "Loaded from cache · Rescan library refreshes it."
        } else {
            "Scanned this PC · result cached for the next launch."
        },
    );
    refresh_gamingmode_ui(&ui, &gaming_state.borrow());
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

    // One shared config object for every settings-writing callback, so a
    // later write can never clobber an earlier one with a stale clone.
    let config_state = std::rc::Rc::new(std::cell::RefCell::new(config.clone()));

    // Theme switching: apply immediately (no restart), persist to
    // settings.toml so the choice survives the next launch.
    let ui_weak = ui.as_weak();
    let theme_config = std::rc::Rc::clone(&config_state);
    let theme_config_path = config_path.clone();
    let theme_state = std::rc::Rc::clone(&state);
    ui.on_apply_theme(move |theme_id| {
        let theme = ThemeId::from_id(theme_id);
        theme_state
            .borrow_mut()
            .dispatch(AppEvent::ApplyTheme(theme));
        let mut cfg = theme_config.borrow_mut();
        cfg.set_theme(theme);
        if let Err(error) = cfg.save_to(&theme_config_path) {
            warn!(%error, theme = theme.as_str(), "theme applied in memory but could not be persisted");
        } else {
            info!(theme = theme.as_str(), "theme applied and persisted");
        }
        drop(cfg);
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_theme_id(theme.id());
            ui.set_theme_name(theme.display_name().into());
        }
    });

    // Stored preferences only: neither toggle registers anything with the
    // OS in this milestone, and the Settings page says so explicitly.
    let ui_weak = ui.as_weak();
    let startup_config = std::rc::Rc::clone(&config_state);
    let startup_config_path = config_path.clone();
    ui.on_set_startup(move |enabled| {
        startup_config.borrow_mut().launch_at_startup = enabled;
        if let Err(error) = startup_config.borrow().save_to(&startup_config_path) {
            warn!(%error, "startup preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_startup_enabled(enabled);
        }
    });

    let ui_weak = ui.as_weak();
    let minimized_config = std::rc::Rc::clone(&config_state);
    let minimized_config_path = config_path.clone();
    ui.on_set_start_minimized(move |enabled| {
        minimized_config.borrow_mut().start_minimized = enabled;
        if let Err(error) = minimized_config.borrow().save_to(&minimized_config_path) {
            warn!(%error, "start-minimized preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_start_minimized_enabled(enabled);
        }
    });
    // Game launch (ticket 03): Steam games through the steam:// protocol,
    // standalone games from their exe with the install dir as working dir.
    let ui_weak = ui.as_weak();
    let launch_games = std::rc::Rc::clone(&games_state);
    ui.on_launch_game(move |index| {
        let game = {
            let games = launch_games.borrow();
            usize::try_from(index)
                .ok()
                .and_then(|row| games.get(row).cloned())
        };
        let Some(game) = game else {
            warn!(index, "launch requested for an unknown game row");
            return;
        };
        let status = match games::launch_game(&game) {
            Ok(()) => {
                info!(game = %game.name, "game launch requested");
                format!("Launched {} just now.", game.name)
            }
            Err(error) => {
                warn!(%error, game = %game.name, "game launch failed");
                format!("Could not launch {}: {error}", game.name)
            }
        };
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_games_status(status.into());
        }
    });

    // Explicit rescan (ticket 03, R6): refreshes every source and the cache.
    let ui_weak = ui.as_weak();
    let rescan_games = std::rc::Rc::clone(&games_state);
    let rescan_sessions = std::rc::Rc::clone(&sessions_state);
    let rescan_hardware = std::rc::Rc::clone(&hardware_state);
    let rescan_requirements = std::rc::Rc::clone(&requirements_cache_state);
    let rescan_manual = std::rc::Rc::clone(&manual_specs_state);
    let rescan_roots = games::default_scan_roots(&config.game_folders);
    let rescan_cache_path = library_cache_path.clone();
    ui.on_rescan_library(move || {
        let scanned = games::scan_library(&rescan_roots);
        let count = scanned.len();
        if let Some(path) = rescan_cache_path.as_deref() {
            if let Err(error) = games::save_library_cache(path, &scanned, games::now_unix_seconds())
            {
                warn!(%error, "could not persist rescanned game library");
            }
        }
        *rescan_games.borrow_mut() = scanned;
        info!(count, "game library rescanned");
        if let Some(ui) = ui_weak.upgrade() {
            let games = rescan_games.borrow();
            refresh_gaming_ui(
                &ui,
                &games,
                &rescan_sessions.borrow(),
                &collect_gaming_extras(&rescan_hardware, &rescan_requirements, &rescan_manual),
                "Rescanned this PC just now · cache updated.",
            );
        }
    });

    // Ignore one traffic app (ticket 15, R2): persisted in settings.toml
    // so the choice survives restarts.
    let ui_weak = ui.as_weak();
    let ignore_rates = std::rc::Rc::clone(&traffic_rates_state);
    let ignore_apps = std::rc::Rc::clone(&ignored_apps_state);
    let ignore_config = std::rc::Rc::clone(&config_state);
    let ignore_config_path = config_path.clone();
    ui.on_ignore_traffic_app(move |index| {
        let exe_name = {
            let rates = ignore_rates.borrow();
            usize::try_from(index)
                .ok()
                .and_then(|row| rates.get(row).map(|rate| rate.exe_name.clone()))
        };
        let Some(exe_name) = exe_name else {
            warn!(index, "ignore requested for an unknown traffic row");
            return;
        };
        ignore_apps.borrow_mut().insert(exe_name.clone());
        {
            let mut cfg = ignore_config.borrow_mut();
            if !cfg.ignored_apps.contains(&exe_name) {
                cfg.ignored_apps.push(exe_name.clone());
                cfg.ignored_apps.sort();
            }
            if let Err(error) = cfg.save_to(&ignore_config_path) {
                warn!(%error, "could not persist ignored traffic apps");
            }
        }
        ignore_rates
            .borrow_mut()
            .retain(|rate| rate.exe_name != exe_name);
        info!(app = %exe_name, "traffic app ignored");
        if let Some(ui) = ui_weak.upgrade() {
            let rates = ignore_rates.borrow();
            refresh_traffic_ui(&ui, &rates, true);
        }
    });

    // Steam requirements (ticket 05, R1): fetch missing/stale entries
    // with a short timeout, cache them locally for 30 days. Offline this
    // simply keeps whatever cache exists and suggestions stay unknown.
    let ui_weak = ui.as_weak();
    let check_games = std::rc::Rc::clone(&games_state);
    let check_sessions = std::rc::Rc::clone(&sessions_state);
    let check_hardware = std::rc::Rc::clone(&hardware_state);
    let check_requirements = std::rc::Rc::clone(&requirements_cache_state);
    let check_manual = std::rc::Rc::clone(&manual_specs_state);
    let check_cache_path = requirements_cache_file.clone();
    ui.on_check_suggestions(move || {
        let fetcher = recommend::CurlFetcher;
        let now = recommend::now_unix();
        let mut fetched = 0usize;
        {
            let games = check_games.borrow();
            let mut cache = check_requirements.borrow_mut();
            for game in games.iter() {
                if let Some(appid) = game.steam_appid {
                    let was_fresh = cache.fresh_get(appid, now).is_some();
                    if !was_fresh
                        && recommend::requirements_for_steam(appid, &fetcher, &mut cache, now)
                            .is_some()
                    {
                        fetched += 1;
                    }
                }
            }
        }
        if let Some(path) = check_cache_path.as_deref() {
            recommend::warn_cache_save(path, &check_requirements.borrow());
        }
        info!(fetched, "steam requirements check finished");
        if let Some(ui) = ui_weak.upgrade() {
            let games = check_games.borrow();
            let tracker = check_sessions.borrow();
            let extras = collect_gaming_extras(&check_hardware, &check_requirements, &check_manual);
            refresh_gaming_ui(
                &ui,
                &games,
                &tracker,
                &extras,
                &format!(
                    "Checked Steam requirements · {fetched} fetched · cached locally (30 days)."
                ),
            );
        }
    });

    // Manual specs for standalone exe games (ticket 05, R4): matched to a
    // library game by its exact display name and stored locally.
    let ui_weak = ui.as_weak();
    let manual_games = std::rc::Rc::clone(&games_state);
    let manual_sessions = std::rc::Rc::clone(&sessions_state);
    let manual_hardware = std::rc::Rc::clone(&hardware_state);
    let manual_requirements = std::rc::Rc::clone(&requirements_cache_state);
    let manual_specs = std::rc::Rc::clone(&manual_specs_state);
    let manual_specs_path = manual_specs_file.clone();
    ui.on_save_manual_spec(move |name, cpu, ram, gpu, vram| {
        let trimmed_name = name.trim();
        let key = {
            let games = manual_games.borrow();
            games
                .iter()
                .find(|game| game.name.eq_ignore_ascii_case(trimmed_name))
                .map(sessions::game_identity_key)
        };
        let status = match key {
            None => {
                format!(
                    "Manual spec: no library game named '{trimmed_name}' — copy its exact name."
                )
            }
            Some(key) => {
                let non_empty = |value: slint::SharedString| {
                    let value = value.trim().to_owned();
                    (!value.is_empty()).then_some(value)
                };
                let spec = recommend::ManualSpec {
                    cpu: non_empty(cpu),
                    ram_gb: recommend::parse_gb_value(&ram),
                    gpu: non_empty(gpu),
                    vram_gb: recommend::parse_gb_value(&vram),
                    storage_gb: None,
                };
                if spec.cpu.is_none()
                    && spec.ram_gb.is_none()
                    && spec.gpu.is_none()
                    && spec.vram_gb.is_none()
                {
                    format!("Manual spec for '{trimmed_name}' needs at least one value.")
                } else {
                    manual_specs.borrow_mut().insert(key, spec);
                    if let Some(path) = manual_specs_path.as_deref() {
                        if let Err(error) =
                            recommend::save_manual_specs(path, &manual_specs.borrow())
                        {
                            warn!(%error, "could not persist manual game specs");
                        }
                    }
                    format!("Saved manual spec for '{trimmed_name}' · stored locally.")
                }
            }
        };
        if let Some(ui) = ui_weak.upgrade() {
            let games = manual_games.borrow();
            let tracker = manual_sessions.borrow();
            let extras =
                collect_gaming_extras(&manual_hardware, &manual_requirements, &manual_specs);
            refresh_gaming_ui(&ui, &games, &tracker, &extras, &status);
        }
    });

    // Gaming-mode nuisance toggles (ticket 18, R1/R3): every pref and the
    // auto-close flag persist into settings.toml via the shared config.
    let ui_weak = ui.as_weak();
    let toggle_gaming = std::rc::Rc::clone(&gaming_state);
    let toggle_config = std::rc::Rc::clone(&config_state);
    let toggle_config_path = config_path.clone();
    ui.on_toggle_nuisance(move |index, enabled| {
        let applied = {
            let mut gm = toggle_gaming.borrow_mut();
            match usize::try_from(index)
                .ok()
                .and_then(|row| gm.prefs.get_mut(row))
            {
                Some(pref) => {
                    pref.enabled = enabled;
                    true
                }
                None => false,
            }
        };
        if applied {
            persist_gaming_config(&toggle_config, &toggle_config_path, &toggle_gaming);
        } else {
            warn!(index, "nuisance toggle requested for an unknown row");
        }
        if let Some(ui) = ui_weak.upgrade() {
            refresh_gamingmode_ui(&ui, &toggle_gaming.borrow());
        }
    });

    let ui_weak = ui.as_weak();
    let auto_gaming = std::rc::Rc::clone(&gaming_state);
    let auto_config = std::rc::Rc::clone(&config_state);
    let auto_config_path = config_path.clone();
    ui.on_set_gaming_auto_close(move |enabled| {
        auto_gaming.borrow_mut().auto_close = enabled;
        persist_gaming_config(&auto_config, &auto_config_path, &auto_gaming);
        info!(
            auto_close = enabled,
            "gaming mode auto-close preference changed"
        );
        if let Some(ui) = ui_weak.upgrade() {
            refresh_gamingmode_ui(&ui, &auto_gaming.borrow());
        }
    });

    // Manual close (ticket 18, R3): terminate the currently listed apps.
    // Closed apps are recorded and deliberately never relaunched (R5).
    let ui_weak = ui.as_weak();
    let close_gaming = std::rc::Rc::clone(&gaming_state);
    ui.on_close_nuisance_apps(move || {
        let decisions = close_gaming.borrow().pending.clone();
        let status = if decisions.is_empty() {
            "Nothing is over its CPU/thread threshold right now.".to_owned()
        } else {
            let (closed, failed) = gamingmode::close_processes(
                &decisions,
                &gamingmode::WindowsTerminator,
                games::now_unix_seconds(),
            );
            let closed_count = closed.len();
            let failed_count = failed.len();
            close_gaming.borrow_mut().record_closed(closed);
            if failed_count == 0 {
                format!("Closed {closed_count} app(s). They will not be reopened automatically.")
            } else {
                format!(
                    "Closed {closed_count} app(s); {failed_count} could not be closed (access denied?)."
                )
            }
        };
        if let Some(ui) = ui_weak.upgrade() {
            refresh_gamingmode_ui(&ui, &close_gaming.borrow());
            ui.set_nuisance_status(status.into());
        }
    });

    // `config` itself is consumed by the clones above.
    let _ = &mut config;

    let (latest_snapshot, worker) = SamplingWorker::start(SamplingMode::Normal)
        .context("failed to start bounded telemetry worker")?;
    // Shared with the 1 s UI timer below (single GUI thread): the timer
    // switches sampling to Gaming mode while a tracked game runs (R5).
    let worker = std::rc::Rc::new(worker);
    let timer_games = std::rc::Rc::clone(&games_state);
    let timer_sessions = std::rc::Rc::clone(&sessions_state);
    let timer_worker = std::rc::Rc::clone(&worker);
    let timer_sessions_path = sessions_file.clone();
    let timer_hardware = std::rc::Rc::clone(&hardware_state);
    let timer_requirements = std::rc::Rc::clone(&requirements_cache_state);
    let timer_manual = std::rc::Rc::clone(&manual_specs_state);
    let timer_traffic_sampler = std::rc::Rc::clone(&traffic_sampler_state);
    let timer_ignored_apps = std::rc::Rc::clone(&ignored_apps_state);
    let timer_traffic_rates = std::rc::Rc::clone(&traffic_rates_state);
    let timer_gaming = std::rc::Rc::clone(&gaming_state);
    let timer_self_exe = self_exe_name.clone();
    let mut last_process_poll: Option<Instant> = None;
    let ui_weak = ui.as_weak();
    let timer = Timer::default();
    let mut last_snapshot: Option<Arc<TelemetrySnapshot>> = None;
    let mut last_update = Instant::now();
    let mut stale_notice_shown = false;
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        poll_game_sessions(
            &ui_weak,
            &timer_games,
            &timer_sessions,
            &timer_worker,
            &timer_hardware,
            &timer_requirements,
            &timer_manual,
            &timer_traffic_sampler,
            &timer_ignored_apps,
            &timer_traffic_rates,
            &timer_gaming,
            &timer_self_exe,
            timer_sessions_path.as_deref(),
            &mut last_process_poll,
        );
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
                    // Ticket 05: keep the suggestion hardware profile in
                    // sync; refresh rows once it actually changes.
                    let new_hardware = recommend::hardware_profile(snapshot.as_ref());
                    if *timer_hardware.borrow() != new_hardware {
                        *timer_hardware.borrow_mut() = new_hardware;
                        let status = ui.get_games_status().to_string();
                        let games = timer_games.borrow();
                        let tracker = timer_sessions.borrow();
                        let extras = collect_gaming_extras(
                            &timer_hardware,
                            &timer_requirements,
                            &timer_manual,
                        );
                        refresh_gaming_ui(&ui, &games, &tracker, &extras, &status);
                    }
                }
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
    // Graceful close: end any still-running session at shutdown time so
    // its duration is exact (a crash still recovers via last-seen, R3).
    {
        let mut tracker = sessions_state.borrow_mut();
        if tracker.active().is_some() {
            tracker.observe(None, games::now_unix_seconds());
            if let Some(path) = sessions_file.as_deref() {
                if let Err(error) = sessions::save_sessions(path, &tracker) {
                    warn!(%error, "could not persist play sessions at shutdown");
                }
            }
        }
    }
    // Dropping the timer releases its worker/games/sessions clones first.
    drop(timer);
    drop(worker);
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

/// Pushes the current library rows into the Gaming page models, including
/// per-game total playtime and the running marker (ticket 04, R4).
/// Suggestion inputs snapshot for one refresh (ticket 05).
#[derive(Clone, Default)]
struct GamingExtras {
    hardware: recommend::HardwareProfile,
    steam_requirements: BTreeMap<u32, recommend::GameRequirements>,
    manual_specs: recommend::ManualSpecStore,
}

fn collect_gaming_extras(
    hardware: &std::rc::Rc<std::cell::RefCell<recommend::HardwareProfile>>,
    cache: &std::rc::Rc<std::cell::RefCell<recommend::RequirementsCache>>,
    manual: &std::rc::Rc<std::cell::RefCell<recommend::ManualSpecStore>>,
) -> GamingExtras {
    GamingExtras {
        hardware: hardware.borrow().clone(),
        steam_requirements: cache
            .borrow()
            .entries
            .iter()
            .map(|(appid, cached)| (*appid, cached.requirements.clone()))
            .collect(),
        manual_specs: manual.borrow().clone(),
    }
}

fn refresh_gaming_ui(
    ui: &MainWindow,
    games: &[GameEntry],
    tracker: &SessionTracker,
    extras: &GamingExtras,
    status: &str,
) {
    let names: Vec<String> = games.iter().map(|game| game.name.clone()).collect();
    let details: Vec<String> = games
        .iter()
        .map(|game| {
            let mut detail = game.display_detail();
            let summary = tracker.summary_for(&sessions::game_identity_key(game));
            if summary.running {
                detail.push_str(" · RUNNING");
            }
            if summary.total_secs > 0 {
                detail.push_str(&format!(
                    " · Total {}",
                    sessions::format_duration(summary.total_secs)
                ));
            }
            if summary.session_count > 0 {
                detail.push_str(&format!(" · {} session(s)", summary.session_count));
            }
            // Ticket 05: the verdict is always labelled a suggestion.
            let suggestion = if let Some(appid) = game.steam_appid {
                extras
                    .steam_requirements
                    .get(&appid)
                    .map(|req| recommend::suggest(&extras.hardware, req))
            } else {
                extras
                    .manual_specs
                    .get(&sessions::game_identity_key(game))
                    .map(|spec| recommend::suggest(&extras.hardware, &spec.to_requirements()))
            };
            if let Some(suggestion) = suggestion {
                detail.push_str(&format!(" · {}", suggestion.label()));
            }
            detail
        })
        .collect();
    let name_model: Vec<slint::SharedString> =
        names.into_iter().map(slint::SharedString::from).collect();
    let detail_model: Vec<slint::SharedString> =
        details.into_iter().map(slint::SharedString::from).collect();
    ui.set_game_names(slint::ModelRc::new(slint::VecModel::from(name_model)));
    ui.set_game_details(slint::ModelRc::new(slint::VecModel::from(detail_model)));
    let count = if games.len() == 1 {
        "1 game".to_owned()
    } else {
        format!("{} games", games.len())
    };
    ui.set_games_count(count.into());
    ui.set_games_status(status.into());
}

/// One process-poll cycle (throttled to 5 s): detect the running game,
/// advance the session state machine, switch the sampler mode, persist,
/// and refresh the Gaming rows + Overview active-game card.
fn poll_game_sessions(
    ui_weak: &slint::Weak<MainWindow>,
    games_state: &std::rc::Rc<std::cell::RefCell<Vec<GameEntry>>>,
    sessions_state: &std::rc::Rc<std::cell::RefCell<SessionTracker>>,
    worker: &SamplingWorker,
    hardware_state: &std::rc::Rc<std::cell::RefCell<recommend::HardwareProfile>>,
    requirements_cache: &std::rc::Rc<std::cell::RefCell<recommend::RequirementsCache>>,
    manual_specs: &std::rc::Rc<std::cell::RefCell<recommend::ManualSpecStore>>,
    traffic_sampler: &std::rc::Rc<std::cell::RefCell<netmonitor::TrafficSampler>>,
    ignored_apps: &std::rc::Rc<std::cell::RefCell<BTreeSet<String>>>,
    traffic_rates: &std::rc::Rc<std::cell::RefCell<Vec<netmonitor::TrafficRate>>>,
    gaming_state: &std::rc::Rc<std::cell::RefCell<gamingmode::GamingModeState>>,
    self_exe_name: &str,
    sessions_path: Option<&std::path::Path>,
    last_poll: &mut Option<Instant>,
) {
    let due = last_poll.is_none_or(|polled_at| polled_at.elapsed() >= Duration::from_secs(5));
    if !due {
        return;
    }
    *last_poll = Some(Instant::now());
    let processes = processes::enumerate_processes();
    let detected = {
        let games = games_state.borrow();
        sessions::detect_running_game(&games, &processes)
    };
    let transition = {
        let mut tracker = sessions_state.borrow_mut();
        tracker.observe(detected.as_ref(), games::now_unix_seconds())
    };
    match &transition {
        SessionTransition::Started(key) => {
            info!(game_key = %key, "play session started; gaming sampling mode");
            if let Err(error) = worker.set_mode(SamplingMode::Gaming) {
                warn!(%error, "could not switch sampler to gaming mode");
            }
        }
        SessionTransition::Ended(key) => {
            info!(game_key = %key, "play session ended; normal sampling mode");
            if let Err(error) = worker.set_mode(SamplingMode::Normal) {
                warn!(%error, "could not switch sampler back to normal mode");
            }
        }
        SessionTransition::Switched { from, to } => {
            info!(from = %from, to = %to, "play session switched; staying in gaming mode");
        }
        SessionTransition::None => {}
    }
    let has_transition = transition != SessionTransition::None;
    let is_active = sessions_state.borrow().active().is_some();
    if has_transition || is_active {
        if let Some(path) = sessions_path {
            let tracker = sessions_state.borrow();
            if let Err(error) = sessions::save_sessions(path, &tracker) {
                warn!(%error, "could not persist play sessions");
            }
        }
    }
    // Ticket 15: sample traffic only while a game session is active;
    // the game's own exes are hidden by default (R3/R4).
    let (visible_rates, in_game) = {
        let active_key = sessions_state
            .borrow()
            .active()
            .map(|session| session.game_key.clone());
        match active_key {
            Some(key) => {
                let game_exe_names: std::collections::HashSet<String> = {
                    let games = games_state.borrow();
                    games
                        .iter()
                        .find(|game| sessions::game_identity_key(game) == key)
                        .map(|game| {
                            let mut names = std::collections::HashSet::new();
                            if let Some(exe) = &game.exe_path {
                                names.insert(
                                    processes::exe_file_name(&exe.display().to_string())
                                        .to_ascii_lowercase(),
                                );
                            }
                            for exe in &game.exe_candidates {
                                names.insert(
                                    processes::exe_file_name(&exe.display().to_string())
                                        .to_ascii_lowercase(),
                                );
                            }
                            names
                        })
                        .unwrap_or_default()
                };
                let samples = netmonitor::collect_samples(&processes);
                let now_secs = games::now_unix_seconds() as f64;
                let rates = traffic_sampler.borrow_mut().sample(samples, now_secs);
                let ignored: std::collections::HashSet<String> =
                    ignored_apps.borrow().iter().cloned().collect();
                let visible = netmonitor::visible_traffic(&rates, &ignored, &game_exe_names, true);
                *traffic_rates.borrow_mut() = visible.clone();
                (visible, true)
            }
            None => {
                traffic_sampler.borrow_mut().reset();
                traffic_rates.borrow_mut().clear();
                (Vec::new(), false)
            }
        }
    };
    // Ticket 18: while a game runs, evaluate enabled nuisance apps
    // against CPU/thread thresholds. Manual mode only lists them (R3);
    // auto mode closes through the same decision list.
    if in_game {
        let protected: std::collections::HashSet<String> =
            ignored_apps.borrow().iter().cloned().collect();
        let decisions = {
            let mut gm = gaming_state.borrow_mut();
            gm.evaluate(
                &processes,
                &protected,
                self_exe_name,
                games::now_unix_seconds() as f64,
            )
        };
        let auto_close = gaming_state.borrow().auto_close;
        let now_closable = gamingmode::closable_now(&decisions, auto_close);
        if !now_closable.is_empty() {
            let (closed, failed) = gamingmode::close_processes(
                &now_closable,
                &gamingmode::WindowsTerminator,
                games::now_unix_seconds(),
            );
            if !failed.is_empty() {
                warn!(
                    count = failed.len(),
                    "some gaming-mode nuisance apps could not be closed"
                );
            }
            if !closed.is_empty() {
                info!(
                    count = closed.len(),
                    "gaming mode auto-closed nuisance apps"
                );
                gaming_state.borrow_mut().record_closed(closed);
            }
        }
    } else {
        gaming_state.borrow_mut().reset_baseline();
    }
    if let Some(ui) = ui_weak.upgrade() {
        refresh_traffic_ui(&ui, &visible_rates, in_game);
        refresh_gamingmode_ui(&ui, &gaming_state.borrow());
        if has_transition || is_active {
            let status = ui.get_games_status().to_string();
            let games = games_state.borrow();
            let tracker = sessions_state.borrow();
            let extras = collect_gaming_extras(hardware_state, requirements_cache, manual_specs);
            refresh_gaming_ui(&ui, &games, &tracker, &extras, &status);
        }
        let tracker = sessions_state.borrow();
        update_active_game_ui(&ui, &tracker);
    }
}

/// Overview "ACTIVE GAME" card from the live session (ticket 04).
fn update_active_game_ui(ui: &MainWindow, tracker: &SessionTracker) {
    match tracker.active() {
        Some(session) => {
            ui.set_active_game_name(session.game_name.clone().into());
            let elapsed = sessions::format_duration(session.duration_secs());
            ui.set_active_game_detail(
                format!("Running · {elapsed} this session · tracked locally").into(),
            );
        }
        None => {
            ui.set_active_game_name("—".into());
            ui.set_active_game_detail("No tracked game is running right now.".into());
        }
    }
}

/// Pushes the visible per-app traffic rows into the Network page models.
fn refresh_traffic_ui(ui: &MainWindow, rates: &[netmonitor::TrafficRate], in_game: bool) {
    let names: Vec<slint::SharedString> = rates
        .iter()
        .map(|rate| slint::SharedString::from(rate.display_name.as_str()))
        .collect();
    let details: Vec<slint::SharedString> = rates
        .iter()
        .map(|rate| {
            slint::SharedString::from(format!(
                "approx. {} · {} connection(s)",
                netmonitor::format_rate(rate.bytes_per_sec),
                rate.connections
            ))
        })
        .collect();
    ui.set_traffic_names(slint::ModelRc::new(slint::VecModel::from(names)));
    ui.set_traffic_details(slint::ModelRc::new(slint::VecModel::from(details)));
    ui.set_traffic_status(
        if in_game {
            "Live while playing · approximate rates"
        } else {
            "Only collected while a game runs"
        }
        .into(),
    );
}

fn persist_gaming_config(
    config_state: &std::rc::Rc<std::cell::RefCell<AppConfig>>,
    config_path: &std::path::Path,
    gaming_state: &std::rc::Rc<std::cell::RefCell<gamingmode::GamingModeState>>,
) {
    let gm = gaming_state.borrow();
    let mut cfg = config_state.borrow_mut();
    cfg.nuisance_apps = gm.prefs.clone();
    cfg.gaming_auto_close = gm.auto_close;
    if let Err(error) = cfg.save_to(config_path) {
        warn!(%error, "could not persist gaming-mode preferences");
    }
}

/// Pushes nuisance prefs, pending decisions with reasons, and the closed
/// run record into the Gaming page models (ticket 18, R1/R3/R5).
fn refresh_gamingmode_ui(ui: &MainWindow, gm: &gamingmode::GamingModeState) {
    let names: Vec<slint::SharedString> = gm
        .prefs
        .iter()
        .map(|pref| slint::SharedString::from(pref.label.as_str()))
        .collect();
    let details: Vec<slint::SharedString> = gm
        .prefs
        .iter()
        .map(|pref| {
            slint::SharedString::from(format!(
                "{} · {}",
                pref.exe_name,
                if pref.enabled { "watching" } else { "off" }
            ))
        })
        .collect();
    let enabled: Vec<bool> = gm.prefs.iter().map(|pref| pref.enabled).collect();
    ui.set_nuisance_names(slint::ModelRc::new(slint::VecModel::from(names)));
    ui.set_nuisance_details(slint::ModelRc::new(slint::VecModel::from(details)));
    ui.set_nuisance_enabled(slint::ModelRc::new(slint::VecModel::from(enabled)));
    ui.set_gaming_auto_close(gm.auto_close);
    let mut status = String::new();
    if gm.pending.is_empty() {
        status.push_str("No enabled nuisance app is over its CPU/thread threshold right now.");
    } else {
        status.push_str("Ready to close (manual mode waits for your click):");
        for decision in gm.pending.iter().take(6) {
            status.push_str(&format!(
                "\n{} (pid {}) — {}",
                decision.exe_name, decision.pid, decision.reason
            ));
        }
    }
    if !gm.closed.is_empty() {
        status.push_str("\nClosed during this run (not reopened automatically):");
        for record in gm.closed.iter().rev().take(6) {
            status.push_str(&format!("\n{} — {}", record.exe_name, record.reason));
        }
    }
    ui.set_nuisance_status(status.into());
}

fn page_subtitle(page: Page) -> &'static str {
    match page {
        Page::Overview => {
            "Live system snapshot from the read-only provider — nothing here is simulated."
        }
        Page::Hardware => "Discovered devices and provider-reported sensor readings.",
        Page::Gaming => "Installed games found on this PC — launch a game directly from its row.",
        Page::Performance => {
            "Frame-time analysis is planned; unsupported metrics stay unsupported."
        }
        Page::CoolingGpu => {
            "Read-only GPU and cooling telemetry. Controls are prohibited in this stage."
        }
        Page::Network => {
            "Per-app traffic is sampled only while a tracked game runs. DNS benchmarking stays planned; no DNS changes are ever made silently."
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
            "Steam games launch through Steam; standalone games launch from their exe. The full scan result is cached locally."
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
