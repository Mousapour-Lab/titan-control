#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod games;
mod netmon;
mod nuisances;
mod playtime;
mod provider;
mod providers;
mod review;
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
    // `config` itself is consumed by the clones above.
    let _ = &mut config;

    let (latest_snapshot, worker) = SamplingWorker::start(SamplingMode::Normal)
        .context("failed to start bounded telemetry worker")?;
    // Shared with the gaming timer, which switches between Normal and Gaming
    // sampling while a library game runs (ticket 04 R5).
    let worker = Rc::new(worker);

    // -----------------------------------------------------------------
    // Game library (03), play time (04), settings suggestion (05),
    // per-app traffic (15) and gaming mode (18).
    // -----------------------------------------------------------------
    let shared_config = Rc::new(RefCell::new(config.clone()));
    let settings_path = config_path.clone();

    // Scan results arrive from a background thread so the first frame is
    // never blocked by registry or disk access (ticket 03 R1).
    let scan_slot: Arc<Mutex<Option<Vec<games::Game>>>> = Arc::new(Mutex::new(None));
    let start_scan: Rc<dyn Fn(games::ScanOptions)> = {
        let slot = Arc::clone(&scan_slot);
        Rc::new(move |options: games::ScanOptions| {
            let slot = Arc::clone(&slot);
            let spawned = std::thread::Builder::new()
                .name("titan-game-scan".to_owned())
                .spawn(move || {
                    let found = games::scan_games(&options);
                    info!(games = found.len(), "game library scan finished");
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some(found);
                    }
                });
            if let Err(error) = spawned {
                warn!(%error, "could not start the game library scan thread");
            }
        })
    };
    start_scan(scan_options_for(&shared_config.borrow()));

    // Cached in memory; a rescan replaces it (ticket 03 R6).
    let library_games: Rc<RefCell<Vec<games::Game>>> = Rc::new(RefCell::new(Vec::new()));
    let selected_game: Rc<RefCell<Option<usize>>> = Rc::new(RefCell::new(None));
    let running_keys: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let running_exe: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let net_rows_state: Rc<RefCell<Vec<netmon::AppTrafficRow>>> = Rc::new(RefCell::new(Vec::new()));
    let tracker: Rc<RefCell<playtime::SessionTracker>> =
        Rc::new(RefCell::new(playtime::SessionTracker::new()));
    let sessions_path = playtime::default_sessions_path().ok();
    if let Some(path) = sessions_path.as_ref() {
        let persisted = playtime::load_sessions(path);
        if !persisted.is_empty() {
            let count = persisted.len();
            // Open sessions from a crashed run are closed right now (R3).
            tracker.borrow_mut().load(persisted, current_unix());
            info!(
                sessions = count,
                "play sessions loaded; any session left open by a crash was closed at startup"
            );
        }
    }

    // Steam requirements: cache first, short timeout, offline is *unknown*
    // (ticket 05 R1).
    let requirements_cache_dir = AppConfig::default_directory()
        .ok()
        .map(|directory| directory.join("cache"));
    let requirements_slot: Arc<Mutex<Option<(usize, Option<review::RequirementsPair>)>>> =
        Arc::new(Mutex::new(None));
    let fetch_requirements: Rc<dyn Fn(usize)> = {
        let slot = Arc::clone(&requirements_slot);
        let games_for_fetch = Rc::clone(&library_games);
        let cache_dir = requirements_cache_dir.clone();
        Rc::new(move |index: usize| {
            let appid = games_for_fetch
                .borrow()
                .get(index)
                .and_then(|game| game.appid);
            let (Some(appid), Some(cache_dir)) = (appid, cache_dir.clone()) else {
                return;
            };
            let slot = Arc::clone(&slot);
            let spawned = std::thread::Builder::new()
                .name("titan-requirements".to_owned())
                .spawn(move || {
                    let source = review::CurlSource::default();
                    let pair = review::load_requirements(
                        appid,
                        &cache_dir,
                        Duration::from_secs(60 * 60 * 24 * 7),
                        &source,
                    );
                    info!(
                        appid,
                        available = pair.is_some(),
                        "Steam requirements lookup finished"
                    );
                    if let Ok(mut guard) = slot.lock() {
                        *guard = Some((index, pair));
                    }
                });
            if let Err(error) = spawned {
                warn!(%error, "could not start the requirements fetch thread");
            }
        })
    };

    ui.set_nuisance_rows(nuisance_rows(&shared_config.borrow()));
    ui.set_gaming_auto_close(shared_config.borrow().gaming_auto_close);
    ui.set_gaming_mode_enabled(shared_config.borrow().gaming_mode_enabled);
    ui.set_gaming_protect_comms(shared_config.borrow().protect_communication_apps);
    ui.set_library_status("SCANNING".into());
    ui.set_library_status_kind(0);
    ui.set_library_summary("Scanning Steam libraries, installed apps and the Start menu…".into());
    ui.set_net_notice(netmon::inactive_notice().into());

    // ---- select a game (03) + suggestion (05) ------------------------
    let ui_weak = ui.as_weak();
    let select_games = Rc::clone(&library_games);
    let select_index = Rc::clone(&selected_game);
    let select_fetch = Rc::clone(&fetch_requirements);
    let select_snapshot = Arc::clone(&latest_snapshot);
    let select_config = Rc::clone(&shared_config);
    ui.on_select_game(move |index| {
        let Some(ui) = ui_weak.upgrade() else {
            return;
        };
        let index = index.max(0) as usize;
        let game = {
            let games = select_games.borrow();
            match games.get(index).cloned() {
                Some(game) => game,
                None => return,
            }
        };
        *select_index.borrow_mut() = Some(index);
        ui.set_selected_game(index as i32);
        ui.set_selected_name(game.name.clone().into());
        ui.set_selected_detail(game.display_detail().into());
        // Standalone games get the manual specification form (ticket 05 R4).
        ui.set_selected_standalone(game.appid.is_none());
        let key = game.dedup_key();
        let existing_spec = select_config
            .borrow()
            .manual_game_specs
            .iter()
            .find(|spec| spec.game_key == key)
            .cloned();
        match &existing_spec {
            Some(spec) => {
                ui.set_manual_cpu(spec.cpu.clone().into());
                ui.set_manual_ram(
                    spec.ram_gb
                        .map(|ram| format!("{ram:.0}"))
                        .unwrap_or_default()
                        .into(),
                );
                ui.set_manual_gpu(spec.gpu.clone().into());
            }
            None => {
                ui.set_manual_cpu("".into());
                ui.set_manual_ram("".into());
                ui.set_manual_gpu("".into());
            }
        }

        let profile = {
            let snapshot = select_snapshot
                .lock()
                .ok()
                .and_then(|guard| guard.clone());
            hardware_profile(snapshot.as_deref())
        };
        if game.appid.is_some() {
            ui.set_suggestion_text("در حال بررسی · checking…".into());
            ui.set_suggestion_kind(0);
            ui.set_suggestion_reasons(
                "Requirements are read from the local cache or the Steam Store API with a 4 s timeout. Offline means unknown, never a guess."
                    .into(),
            );
            select_fetch(index);
        } else {
            // Standalone games use the user's manual spec (ticket 05 R4).
            match existing_spec {
                Some(spec) => {
                    let pair = review::manual_requirements(&spec);
                    apply_suggestion(&ui, Some(&pair), &profile, "");
                }
                None => apply_suggestion(
                    &ui,
                    None,
                    &profile,
                    "This standalone game has no manual specification yet, so the suggestion is unknown. No value is invented.",
                ),
            }
        }
    });

    // ---- launch (03) -------------------------------------------------
    let ui_weak = ui.as_weak();
    let launch_games = Rc::clone(&library_games);
    let launch_index = Rc::clone(&selected_game);
    ui.on_launch_selected(move || {
        let Some(index) = *launch_index.borrow() else {
            warn!("launch requested without a selected game");
            return;
        };
        let Some(game) = launch_games.borrow().get(index).cloned() else {
            return;
        };
        let outcome = games::launch_game(&game);
        match &outcome {
            Ok(()) => info!(game = %game.name, "game launch requested"),
            Err(error) => warn!(%error, game = %game.name, "game launch failed"),
        }
        if let Some(ui) = ui_weak.upgrade() {
            let message = match &outcome {
                Ok(()) => format!("Launch requested for {}.", game.name),
                Err(error) => format!("Could not launch {}: {error}", game.name),
            };
            ui.set_library_summary(message.into());
        }
    });

    // ---- manual hardware specification for standalone games (05 R4) --
    let ui_weak = ui.as_weak();
    let spec_config = Rc::clone(&shared_config);
    let spec_settings_path = settings_path.clone();
    let spec_games = Rc::clone(&library_games);
    let spec_index = Rc::clone(&selected_game);
    let spec_snapshot = Arc::clone(&latest_snapshot);
    ui.on_save_manual_spec(move || {
        let Some(ui) = ui_weak.upgrade() else {
            return;
        };
        let Some(index) = *spec_index.borrow() else {
            return;
        };
        let Some(game) = spec_games.borrow().get(index).cloned() else {
            return;
        };
        if game.appid.is_some() {
            ui.set_suggestion_reasons(
                "Steam games use the requirements published by the Steam Store; a manual specification is only needed for standalone executables."
                    .into(),
            );
            return;
        }
        let cpu = ui.get_manual_cpu().trim().to_owned();
        let ram_text = ui.get_manual_ram().trim().replace(',', ".");
        let gpu = ui.get_manual_gpu().trim().to_owned();
        let ram_gb = ram_text.parse::<f64>().ok().filter(|ram| *ram > 0.0);
        let key = game.dedup_key();
        let spec = config::ManualGameSpec {
            game_key: key.clone(),
            cpu,
            ram_gb,
            gpu,
        };
        {
            let mut config = spec_config.borrow_mut();
            config.manual_game_specs.retain(|entry| entry.game_key != key);
            config.manual_game_specs.push(spec.clone());
            persist_config(&config, &spec_settings_path);
        }
        info!(game = %game.name, "manual hardware specification saved");
        let profile = {
            let snapshot = spec_snapshot.lock().ok().and_then(|guard| guard.clone());
            hardware_profile(snapshot.as_deref())
        };
        let pair = review::manual_requirements(&spec);
        apply_suggestion(&ui, Some(&pair), &profile, "");
    });

    // ---- rescan (03) -------------------------------------------------
    let ui_weak = ui.as_weak();
    let rescan_config = Rc::clone(&shared_config);
    let rescan_scan = Rc::clone(&start_scan);
    ui.on_rescan_library(move || {
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_library_status("SCANNING".into());
            ui.set_library_status_kind(0);
            ui.set_library_summary("Rescanning the library…".into());
        }
        rescan_scan(scan_options_for(&rescan_config.borrow()));
        info!("manual library rescan requested");
    });

    // ---- add a user-selected folder (03 R1) --------------------------
    let ui_weak = ui.as_weak();
    let folder_config = Rc::clone(&shared_config);
    let folder_settings_path = settings_path.clone();
    let folder_scan = Rc::clone(&start_scan);
    ui.on_add_game_folder(move |path| {
        let path = path.trim().to_owned();
        if path.is_empty() {
            return;
        }
        {
            let mut config = folder_config.borrow_mut();
            if !config
                .custom_game_folders
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(&path))
            {
                config.custom_game_folders.push(path.clone());
            }
            persist_config(&config, &folder_settings_path);
        }
        info!(folder = %path, "custom game folder added");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_folder_input("".into());
            ui.set_library_status("SCANNING".into());
            ui.set_library_status_kind(0);
            ui.set_library_summary(format!("Scanning {path}…").into());
        }
        folder_scan(scan_options_for(&folder_config.borrow()));
    });

    // ---- gaming mode settings (18) -----------------------------------
    let ui_weak = ui.as_weak();
    let nuisance_config = Rc::clone(&shared_config);
    let nuisance_settings_path = settings_path.clone();
    ui.on_toggle_nuisance(move |index| {
        let index = index.max(0) as usize;
        let Some(app) = nuisances::DEFAULT_NUISANCE_APPS.get(index) else {
            return;
        };
        let enabled = {
            let mut config = nuisance_config.borrow_mut();
            let disabled = config
                .nuisance_disabled
                .iter()
                .any(|id| id.eq_ignore_ascii_case(app.id));
            if disabled {
                config
                    .nuisance_disabled
                    .retain(|id| !id.eq_ignore_ascii_case(app.id));
            } else {
                config.nuisance_disabled.push(app.id.to_owned());
            }
            persist_config(&config, &nuisance_settings_path);
            disabled
        };
        info!(app = app.id, enabled, "gaming-mode nuisance app toggled");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_nuisance_rows(nuisance_rows(&nuisance_config.borrow()));
        }
    });

    let ui_weak = ui.as_weak();
    let auto_config = Rc::clone(&shared_config);
    let auto_settings_path = settings_path.clone();
    ui.on_set_gaming_auto(move |enabled| {
        {
            let mut config = auto_config.borrow_mut();
            config.gaming_auto_close = enabled;
            persist_config(&config, &auto_settings_path);
        }
        info!(enabled, "gaming-mode auto-close preference changed");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_auto_close(enabled);
        }
    });

    let ui_weak = ui.as_weak();
    let enabled_config = Rc::clone(&shared_config);
    let enabled_settings_path = settings_path.clone();
    ui.on_set_gaming_enabled(move |enabled| {
        {
            let mut config = enabled_config.borrow_mut();
            config.gaming_mode_enabled = enabled;
            persist_config(&config, &enabled_settings_path);
        }
        info!(enabled, "gaming mode switched");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_mode_enabled(enabled);
        }
    });

    let ui_weak = ui.as_weak();
    let comms_config = Rc::clone(&shared_config);
    let comms_settings_path = settings_path.clone();
    ui.on_set_gaming_protect_comms(move |enabled| {
        {
            let mut config = comms_config.borrow_mut();
            config.protect_communication_apps = enabled;
            persist_config(&config, &comms_settings_path);
        }
        info!(enabled, "communication apps protection changed");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_protect_comms(enabled);
        }
    });

    // The plan is stored by "Review & close" and applied by "Apply plan",
    // so nothing is closed before the user saw the list and the reasons.
    let pending_plan: Rc<RefCell<Option<nuisances::GamingModePlan>>> = Rc::new(RefCell::new(None));

    let ui_weak = ui.as_weak();
    let review_config = Rc::clone(&shared_config);
    let review_running = Rc::clone(&running_exe);
    let review_plan = Rc::clone(&pending_plan);
    ui.on_review_gaming_mode(move || {
        let settings = gaming_settings(&review_config.borrow());
        let game_exe = review_running.borrow().clone();
        let metrics = nuisances::process_metrics();
        let plan = nuisances::plan_gaming_mode(&metrics, &settings, game_exe.as_deref());
        info!(
            candidates = plan.close.len(),
            protected = plan.protected.len(),
            auto_close = plan.auto_close,
            "gaming-mode plan reviewed"
        );
        let summary = plan.summary();
        *review_plan.borrow_mut() = Some(plan);
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_mode_summary(summary.into());
        }
    });

    let ui_weak = ui.as_weak();
    let apply_plan = Rc::clone(&pending_plan);
    ui.on_apply_gaming_plan(move || {
        let Some(plan) = apply_plan.borrow_mut().take() else {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_gaming_mode_summary(
                    "Review the plan first: nothing is closed without the list and the reasons (unless auto-close is enabled)."
                        .into(),
                );
            }
            return;
        };
        let closed = close_planned(&plan);
        let report = nuisances::end_of_gaming_mode_report(&closed);
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_mode_summary(report.into());
        }
    });

    // ---- per-app "ignore" for the network monitor (15 R2) ------------
    let ui_weak = ui.as_weak();
    let ignore_config = Rc::clone(&shared_config);
    let ignore_settings_path = settings_path.clone();
    let ignore_rows = Rc::clone(&net_rows_state);
    ui.on_toggle_net_ignore(move |index| {
        let index = index.max(0) as usize;
        let app = ignore_rows.borrow().get(index).map(|row| row.app.clone());
        let Some(app) = app else {
            return;
        };
        let updated = {
            let mut config = ignore_config.borrow_mut();
            let already = config
                .ignored_network_apps
                .iter()
                .any(|entry| entry.eq_ignore_ascii_case(&app));
            let updated = netmon::toggle_ignored(&config.ignored_network_apps, &app, !already);
            config.ignored_network_apps = updated.clone();
            persist_config(&config, &ignore_settings_path);
            updated
        };
        info!(app = %app, ignored = updated.len(), "network monitor ignore list updated");
        if let Some(ui) = ui_weak.upgrade() {
            let rows = ignore_rows.borrow().clone();
            ui.set_net_rows(net_rows(rows));
        }
    });

    let ui_weak = ui.as_weak();
    let timer = Timer::default();
    let telemetry_snapshot = Arc::clone(&latest_snapshot);
    let mut last_snapshot: Option<Arc<TelemetrySnapshot>> = None;
    let mut last_update = Instant::now();
    let mut stale_notice_shown = false;
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        let snapshot = match telemetry_snapshot.lock() {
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

    // -----------------------------------------------------------------
    // Game detection loop: library refresh (03), sessions (04), traffic
    // (15) and gaming mode (18). Runs every 5 s on the GUI thread.
    // -----------------------------------------------------------------
    let gaming_timer = Timer::default();
    let ui_weak = ui.as_weak();
    let timer_scan_slot = Arc::clone(&scan_slot);
    let timer_requirements = Arc::clone(&requirements_slot);
    let timer_snapshot = Arc::clone(&latest_snapshot);
    let timer_library = Rc::clone(&library_games);
    let timer_selected = Rc::clone(&selected_game);
    let timer_tracker = Rc::clone(&tracker);
    let timer_running_keys = Rc::clone(&running_keys);
    let timer_running_exe = Rc::clone(&running_exe);
    let timer_net_rows = Rc::clone(&net_rows_state);
    let timer_config = Rc::clone(&shared_config);
    let timer_worker = Rc::clone(&worker);
    let timer_sessions_path = sessions_path.clone();
    let mut last_running: Vec<String> = Vec::new();
    let mut last_mode: Option<SamplingMode> = None;

    gaming_timer.start(TimerMode::Repeated, Duration::from_secs(5), move || {
        // 1. A finished scan refreshes the library and the status line.
        let scanned = timer_scan_slot
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some(found) = scanned {
            let count = found.len();
            *timer_library.borrow_mut() = found;
            info!(games = count, "game library updated in the UI");
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_library_status(
                    if count == 0 {
                        "NO GAMES FOUND".to_owned()
                    } else {
                        format!("{count} GAME(S)")
                    }
                    .into(),
                );
                ui.set_library_status_kind(if count == 0 { 2 } else { 1 });
                ui.set_library_summary(
                    format!(
                        "{count} game(s) · Steam libraries, installed apps, Start menu, added folders"
                    )
                    .into(),
                );
            }
            let len = timer_library.borrow().len();
            let mut selected = timer_selected.borrow_mut();
            if selected.is_some_and(|index| index >= len) {
                *selected = None;
            }
        }

        let games_snapshot = timer_library.borrow().clone();
        if games_snapshot.is_empty() {
            return;
        }

        // 2. Detection (04 R1): live processes against the scanned library.
        let processes = playtime::list_processes();
        let keys = playtime::running_game_keys(&processes, &games_snapshot);
        let game_exe = processes
            .iter()
            .find(|process| playtime::match_process_to_game(process, &games_snapshot).is_some())
            .map(|process| process.name.clone());
        let now = current_unix();
        let changed = keys != last_running;
        timer_tracker.borrow_mut().poll(&keys, now);
        if changed {
            if let Some(path) = timer_sessions_path.as_ref() {
                let sessions = timer_tracker.borrow().all_sessions();
                if let Err(error) = playtime::save_sessions(path, &sessions) {
                    warn!(%error, "could not persist play sessions");
                }
            }
            info!(
                running = keys.len(),
                "running game set changed; play sessions updated"
            );
        }
        last_running = keys.clone();
        *timer_running_keys.borrow_mut() = keys.clone();
        *timer_running_exe.borrow_mut() = game_exe.clone();

        // 3. Adaptive sampling follows detection (04 R5).
        let mode = if keys.is_empty() {
            SamplingMode::Normal
        } else {
            SamplingMode::Gaming
        };
        if last_mode != Some(mode) {
            match timer_worker.set_mode(mode) {
                Ok(()) => {
                    last_mode = Some(mode);
                    info!(?mode, "sampling mode changed");
                }
                Err(error) => warn!(%error, "could not change the sampling mode"),
            }
        }

        // 4. Auto-close at game start only when the user enabled it (18 R3).
        if changed && !keys.is_empty() {
            let settings = gaming_settings(&timer_config.borrow());
            if settings.enabled && settings.auto_close {
                let metrics = nuisances::process_metrics();
                let plan = nuisances::plan_gaming_mode(&metrics, &settings, game_exe.as_deref());
                let closed = close_planned(&plan);
                let report = nuisances::end_of_gaming_mode_report(&closed);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_gaming_mode_summary(report.into());
                }
            }
        }

        // 5. Play time per game and the library rows (04 R4).
        if let Some(ui) = ui_weak.upgrade() {
            {
                let tracker = timer_tracker.borrow();
                ui.set_game_rows(game_rows(&games_snapshot, &tracker, &keys, now));
                ui.set_playtime_summary(
                    play_time_lines(&games_snapshot, &tracker, &keys, now).into(),
                );
            }
            let selected = *timer_selected.borrow();
            ui.set_selected_game(selected.map(|index| index as i32).unwrap_or(-1));
            if let Some(game) = selected.and_then(|index| games_snapshot.get(index)) {
                ui.set_selected_name(game.name.clone().into());
                ui.set_selected_detail(game.display_detail().into());
                ui.set_selected_standalone(game.appid.is_none());
            }
        }

        // 6. Per-app traffic, only while a game runs (15 R4).
        if netmon::monitor_active(game_exe.as_deref()) {
            let connections = netmon::list_connections();
            let samples = netmon::traffic_samples();
            let process_pairs: Vec<(u32, String)> = processes
                .iter()
                .map(|process| (process.pid, process.name.clone()))
                .collect();
            let ignored = timer_config.borrow().ignored_network_apps.clone();
            let rows = netmon::build_app_rows(
                &process_pairs,
                &connections,
                &samples,
                &ignored,
                game_exe.as_deref(),
            );
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_net_rows(net_rows(rows.clone()));
                ui.set_net_notice(
                    format!(
                        "Sampling while {} runs. Traffic is an approximation of process I/O (network + disk), not measured per-app bandwidth.",
                        game_exe.clone().unwrap_or_default()
                    )
                    .into(),
                );
            }
            *timer_net_rows.borrow_mut() = rows;
        } else if let Some(ui) = ui_weak.upgrade() {
            let had_rows = !timer_net_rows.borrow().is_empty();
            timer_net_rows.borrow_mut().clear();
            if had_rows {
                ui.set_net_rows(slint::ModelRc::new(slint::VecModel::from(Vec::<NetAppRow>::new())));
            }
            ui.set_net_notice(netmon::inactive_notice().into());
        }

        // 7. Steam requirements fetched in the background (05).
        let fetched = timer_requirements
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        if let Some((index, pair)) = fetched {
            let profile = {
                let snapshot = timer_snapshot.lock().ok().and_then(|guard| guard.clone());
                hardware_profile(snapshot.as_deref())
            };
            if let Some(ui) = ui_weak.upgrade() {
                if *timer_selected.borrow() == Some(index) {
                    apply_suggestion(
                        &ui,
                        pair.as_ref(),
                        &profile,
                        "The requirements are unavailable (offline and no cache entry). The suggestion stays unknown.",
                    );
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
    gaming_timer.stop();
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

fn page_subtitle(page: Page) -> &'static str {
    match page {
        Page::Overview => {
            "Live system snapshot from the read-only provider — nothing here is simulated."
        }
        Page::Hardware => "Discovered devices and provider-reported sensor readings.",
        Page::Gaming => {
            "Real scanned library, play time and a suggestions-only settings hint. A game is only ever started, never suspended."
        }
        Page::Performance => {
            "Frame-time analysis is planned; unsupported metrics stay unsupported."
        }
        Page::CoolingGpu => {
            "Read-only GPU and cooling telemetry. Controls are prohibited in this stage."
        }
        Page::Network => {
            "Per-app connections and approximate traffic while a game runs. DNS changes are never made."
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
            "Scanning reads Steam manifests, the uninstall registry and the Start menu. Closing a nuisance app happens only above the CPU/thread threshold and only with your confirmation, unless auto-close is on."
        }
        Page::Network => {
            "Traffic per app is an approximation of process I/O, not measured bandwidth; the monitor only runs during gameplay."
        }
        _ => {
            "This section is reserved for a later milestone; read-only hardware sampling remains active."
        }
    }
}

/// Unix seconds (UTC) used by the play-session store.
fn current_unix() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Best-effort persistence: a failed settings write never breaks the shell.
fn persist_config(config: &AppConfig, path: &std::path::Path) {
    if let Err(error) = config.save_to(path) {
        warn!(%error, "could not persist settings");
    }
}

fn scan_options_for(config: &AppConfig) -> games::ScanOptions {
    games::ScanOptions {
        custom_folders: config
            .custom_game_folders
            .iter()
            .map(std::path::PathBuf::from)
            .collect(),
    }
}

fn gaming_settings(config: &AppConfig) -> nuisances::GamingModeSettings {
    nuisances::GamingModeSettings {
        enabled: config.gaming_mode_enabled,
        auto_close: config.gaming_auto_close,
        disabled_ids: config.nuisance_disabled.clone(),
        protected_apps: if config.protect_communication_apps {
            nuisances::COMMUNICATION_APPS
                .iter()
                .map(|app| (*app).to_owned())
                .collect()
        } else {
            Vec::new()
        },
    }
}

/// Rows for the gaming-mode section; every default nuisance app has an
/// on/off switch (ticket 18 R1).
fn nuisance_rows(config: &AppConfig) -> slint::ModelRc<NuisanceRow> {
    let detail = format!(
        "closed only above {:.0}% CPU or {} threads",
        nuisances::CPU_PERCENT_THRESHOLD,
        nuisances::THREAD_COUNT_THRESHOLD
    );
    let rows: Vec<NuisanceRow> = nuisances::DEFAULT_NUISANCE_APPS
        .iter()
        .map(|app| NuisanceRow {
            id: app.id.into(),
            display: app.display_name.into(),
            detail: detail.clone().into(),
            enabled: !config
                .nuisance_disabled
                .iter()
                .any(|id| id.eq_ignore_ascii_case(app.id)),
        })
        .collect();
    slint::ModelRc::new(slint::VecModel::from(rows))
}

fn net_rows(rows: Vec<netmon::AppTrafficRow>) -> slint::ModelRc<NetAppRow> {
    let rows: Vec<NetAppRow> = rows
        .into_iter()
        .map(|row| NetAppRow {
            app: row.app.into(),
            display: row.display_name.into(),
            connections: row.connections as i32,
            traffic: row.traffic.into(),
            ignored: row.ignored,
        })
        .collect();
    slint::ModelRc::new(slint::VecModel::from(rows))
}

/// Hardware as the recommendation matcher sees it (never guessed).
fn hardware_profile(snapshot: Option<&TelemetrySnapshot>) -> review::HardwareProfile {
    let Some(snapshot) = snapshot else {
        return review::HardwareProfile::default();
    };
    let cpu = snapshot
        .devices
        .iter()
        .find(|device| device.class == DeviceClass::Cpu)
        .map(|device| device.name.clone());
    let gpu = snapshot
        .devices
        .iter()
        .find(|device| device.class == DeviceClass::Gpu)
        .map(|device| device.name.clone());
    let to_gib = |bytes: f64| bytes / (1024.0 * 1024.0 * 1024.0);
    let ram_gb = snapshot
        .reading("memory.physical_total")
        .and_then(|reading| reading.value)
        .map(to_gib);
    let vram_gb = snapshot
        .readings
        .iter()
        .find(|reading| reading.display_name == "GPU memory total")
        .and_then(|reading| reading.value)
        .map(to_gib);
    review::HardwareProfile {
        cpu,
        ram_gb,
        gpu,
        vram_gb,
        free_storage_gb: None,
    }
}

/// Renders a recommendation into the UI. The label is always پیشنهاد and a
/// missing requirement set is *unknown*, never "smooth" (ticket 05 R1/R5).
fn apply_suggestion(
    ui: &MainWindow,
    pair: Option<&review::RequirementsPair>,
    profile: &review::HardwareProfile,
    fallback: &str,
) {
    match pair {
        Some(pair) => {
            let suggestion = review::suggest(pair, profile);
            ui.set_suggestion_text(suggestion.text.clone().into());
            ui.set_suggestion_kind(suggestion.level.badge_kind());
            ui.set_suggestion_reasons(
                format!(
                    "{} · {}",
                    review::SUGGESTION_LABEL,
                    suggestion.reasons.join(" · ")
                )
                .into(),
            );
        }
        None => {
            ui.set_suggestion_text(review::SuggestionLevel::Unknown.text().into());
            ui.set_suggestion_kind(0);
            ui.set_suggestion_reasons(fallback.to_owned().into());
        }
    }
}

/// Library rows with play time (ticket 04 R4).
fn game_rows(
    games: &[games::Game],
    tracker: &playtime::SessionTracker,
    running: &[String],
    now: i64,
) -> slint::ModelRc<GameRow> {
    let rows: Vec<GameRow> = games
        .iter()
        .map(|game| {
            let key = game.dedup_key();
            let total = tracker.total_secs(&key, now);
            let last = tracker
                .last_session(&key)
                .map(|session| {
                    format!(
                        "last {}",
                        playtime::format_duration(session.duration_secs(now))
                    )
                })
                .unwrap_or_else(|| "never played".to_owned());
            GameRow {
                key: key.clone().into(),
                name: game.name.clone().into(),
                detail: game.display_detail().into(),
                source: game.source.label().into(),
                total_time: if total > 0 {
                    playtime::format_duration(total)
                } else {
                    "—".to_owned()
                }
                .into(),
                last_session: last.into(),
                running: running.contains(&key),
            }
        })
        .collect();
    slint::ModelRc::new(slint::VecModel::from(rows))
}

/// "Total time + last session" text for every played game (ticket 04 R4).
fn play_time_lines(
    games: &[games::Game],
    tracker: &playtime::SessionTracker,
    running: &[String],
    now: i64,
) -> String {
    let mut lines = Vec::new();
    for game in games {
        let key = game.dedup_key();
        let total = tracker.total_secs(&key, now);
        let is_running = running.contains(&key);
        if total == 0 && !is_running {
            continue;
        }
        let last = tracker
            .last_session(&key)
            .map(|session| playtime::format_duration(session.duration_secs(now)))
            .unwrap_or_else(|| "—".to_owned());
        lines.push(format!(
            "{}: total {}{} · last session {}",
            game.name,
            playtime::format_duration(total),
            if is_running { " · running now" } else { "" },
            last
        ));
    }
    if lines.is_empty() {
        "No play sessions recorded yet. A session starts when a library game is detected; history is stored in sessions.json next to settings.toml."
            .to_owned()
    } else {
        lines.join("\n")
    }
}

/// Closes every app in a reviewed plan and reports what happened (R5).
fn close_planned(plan: &nuisances::GamingModePlan) -> Vec<nuisances::ClosedApp> {
    let mut closed = Vec::new();
    for request in &plan.close {
        match nuisances::close_process(request.pid) {
            Ok(()) => {
                info!(
                    app = %request.app_id,
                    pid = request.pid,
                    reason = %request.reason,
                    "closed a nuisance app for gaming mode"
                );
                closed.push(nuisances::ClosedApp {
                    app_id: request.app_id.clone(),
                    display_name: request.display_name.clone(),
                    exe: request.exe.clone(),
                });
            }
            Err(error) => warn!(
                %error,
                app = %request.app_id,
                pid = request.pid,
                "could not close a nuisance app"
            ),
        }
    }
    closed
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
