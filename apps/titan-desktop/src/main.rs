#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod autostart;
mod config;
mod dns_bench;
// DNS ranking core is used by the benchmark module.
#[allow(dead_code)]
mod dns_ranking;
#[allow(dead_code)]
mod dns_switch;
#[allow(dead_code)]
mod fan;
mod game_library;
mod game_settings;
mod gaming_mode;
mod json;
mod network_monitor;
#[allow(dead_code)]
mod overlay;
mod playtime;
mod processes;
mod provider;
mod providers;
#[allow(dead_code)]
mod rgb;
mod scheduler;
mod state;
mod store;
mod telemetry;
mod theme;

use anyhow::{Context, Result};
use config::AppConfig;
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
    match autostart::sync(config.launch_at_startup) {
        Ok(action) => info!(?action, "start-with-Windows task synchronised"),
        Err(error) => warn!(error = %error, "start-with-Windows task could not be synchronised"),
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
    // DNS benchmark (ticket 14). The benchmark itself runs on a low-priority
    // worker thread; this thread only polls its channel so the event loop
    // never blocks on network I/O.
    let config_directory = config_path
        .parent()
        .context("config path has no parent directory")?
        .to_path_buf();
    let dns_report_path = dns_bench::report_path(&config_directory);
    match dns_bench::load_report(&dns_report_path) {
        Some(report) => {
            ui.set_dns_summary(dns_bench::format_summary(&report).into());
            ui.set_dns_rankings(dns_bench::format_report(&report).into());
            ui.set_dns_sources(dns_bench::format_sources(&report).into());
            info!(
                entries = report.entries.len(),
                path = %dns_report_path.display(),
                "loaded the saved DNS benchmark report"
            );
        }
        None => {
            ui.set_dns_summary("No DNS benchmark has run yet.".into());
            ui.set_dns_rankings(
                "No local report exists yet. Run the benchmark to measure latency, jitter and packet loss for every candidate resolver.".into(),
            );
            ui.set_dns_sources(
                "The current system DNS is discovered from the Windows adapter configuration when a benchmark starts.".into(),
            );
        }
    }
    ui.set_dns_running(false);

    let dns_run = std::rc::Rc::new(std::cell::RefCell::new(None::<dns_bench::BenchmarkRun>));

    let ui_weak = ui.as_weak();
    let dns_run_for_click = std::rc::Rc::clone(&dns_run);
    let dns_report_path_for_click = dns_report_path.clone();
    ui.on_run_dns_benchmark(move || {
        start_dns_benchmark(
            &ui_weak,
            &dns_run_for_click,
            dns_report_path_for_click.clone(),
        );
    });

    // The benchmark also runs at launch (R4: full run in the background at low
    // priority). A saved report keeps a ranking visible until the new one lands.
    start_dns_benchmark(&ui.as_weak(), &dns_run, dns_report_path.clone());

    let dns_timer = Timer::default();
    let ui_weak = ui.as_weak();
    let dns_run_for_timer = std::rc::Rc::clone(&dns_run);
    dns_timer.start(TimerMode::Repeated, Duration::from_millis(500), move || {
        loop {
            let event = {
                let slot = dns_run_for_timer.borrow();
                let Some(run) = slot.as_ref() else {
                    return;
                };
                match run.receiver.try_recv() {
                    Ok(event) => Some(event),
                    Err(std::sync::mpsc::TryRecvError::Empty) => None,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        Some(dns_bench::BenchmarkEvent::Failed(
                            "the benchmark worker stopped unexpectedly".to_owned(),
                        ))
                    }
                }
            };
            let Some(event) = event else {
                return;
            };
            match event {
                dns_bench::BenchmarkEvent::Started => {}
                dns_bench::BenchmarkEvent::Finished(report) => {
                    *dns_run_for_timer.borrow_mut() = None;
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_dns_running(false);
                        ui.set_dns_summary(dns_bench::format_summary(&report).into());
                        ui.set_dns_rankings(dns_bench::format_report(&report).into());
                        ui.set_dns_sources(dns_bench::format_sources(&report).into());
                    }
                    info!(
                        servers = report.entries.len(),
                        "DNS benchmark results applied to the interface"
                    );
                    return;
                }
                dns_bench::BenchmarkEvent::Failed(error) => {
                    *dns_run_for_timer.borrow_mut() = None;
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_dns_running(false);
                        ui.set_dns_summary(format!("Benchmark failed: {error}").into());
                    }
                    warn!(%error, "DNS benchmark failed");
                    return;
                }
            }
        }
    });

    // `config` itself is consumed by the clones above.
    let _ = &mut config;

    // Game library (ticket 03): show the cached scan immediately and
    // only rescan in a background thread when the cache is missing or
    // stale, or when the user presses Refresh (R6).
    let tracker_state = std::rc::Rc::new(std::cell::RefCell::new(playtime::SessionTracker::load()));
    let recovered_sessions = tracker_state.borrow_mut().recover_open_sessions();
    if recovered_sessions {
        if let Err(error) = tracker_state.borrow().save() {
            warn!(%error, "recovered play sessions could not be persisted");
        } else {
            info!("open play sessions from the previous run were closed and marked recovered");
        }
    }

    let gaming_enabled_state =
        std::rc::Rc::new(std::cell::RefCell::new(config.gaming_mode_enabled));
    let gaming_auto_state =
        std::rc::Rc::new(std::cell::RefCell::new(config.gaming_mode_auto_close));
    let nuisance_enabled_state =
        std::rc::Rc::new(std::cell::RefCell::new(config.nuisance_app_enabled.clone()));
    let protected_apps_state = std::rc::Rc::new(std::cell::RefCell::new(
        config
            .gaming_mode_protected_apps
            .clone()
            .unwrap_or_else(|| {
                gaming_mode::DEFAULT_PROTECTED_COMMS
                    .iter()
                    .map(|(exe, _)| (*exe).to_owned())
                    .collect()
            }),
    ));
    let gaming_candidates_state = std::rc::Rc::new(std::cell::RefCell::new(Vec::<
        gaming_mode::CloseCandidate,
    >::new()));
    let gaming_closed_state = std::rc::Rc::new(std::cell::RefCell::new(Vec::<String>::new()));
    let cpu_prev_state = std::rc::Rc::new(std::cell::RefCell::new(std::collections::HashMap::<
        u32,
        (u64, Instant),
    >::new()));
    let logical_cores = std::thread::available_parallelism()
        .map(|n| n.get() as u32)
        .unwrap_or(1);
    ui.set_gaming_enabled(config.gaming_mode_enabled);
    ui.set_gaming_auto_close(config.gaming_mode_auto_close);
    refresh_gaming_lists(
        &ui,
        &nuisance_enabled_state.borrow(),
        &protected_apps_state.borrow(),
    );
    ui.set_gaming_status(
        if config.gaming_mode_enabled {
            "Gaming mode on — candidates appear while a game runs above thresholds."
        } else {
            "Gaming mode is off."
        }
        .into(),
    );
    ui.set_candidates_text("No game running — candidates appear here during gameplay.".into());

    let ignored_apps_state = std::rc::Rc::new(std::cell::RefCell::new(
        config
            .ignored_network_apps
            .iter()
            .map(|name| name.trim().to_lowercase())
            .filter(|name| !name.is_empty())
            .collect::<Vec<String>>(),
    ));
    let network_rows_state = std::rc::Rc::new(std::cell::RefCell::new(Vec::<
        network_monitor::VisibleApp,
    >::new()));
    let network_game_state =
        std::rc::Rc::new(std::cell::RefCell::new(None::<game_library::GameEntry>));

    let suggestions_state =
        std::rc::Rc::new(std::cell::RefCell::new(std::collections::BTreeMap::<
            String,
            String,
        >::new()));
    let hw_profile_state = std::rc::Rc::new(std::cell::RefCell::new(
        None::<game_settings::HardwareProfile>,
    ));
    let req_cache_state = std::rc::Rc::new(std::cell::RefCell::new(
        game_settings::SteamRequirementsCache::load(),
    ));
    let manual_specs_state =
        std::rc::Rc::new(std::cell::RefCell::new(game_settings::ManualSpecs::load()));
    let selected_game_state = std::rc::Rc::new(std::cell::RefCell::new(None::<String>));
    let suggest_in_flight = std::rc::Rc::new(std::cell::Cell::new(false));
    let pending_suggest = std::rc::Rc::new(std::cell::RefCell::new(None::<(u32, String)>));

    let library_state = std::rc::Rc::new(std::cell::RefCell::new(
        Vec::<game_library::GameEntry>::new(),
    ));
    let scan_in_flight = std::rc::Rc::new(std::cell::Cell::new(false));
    let (scan_tx, scan_rx) = std::sync::mpsc::channel::<Vec<game_library::GameEntry>>();
    let (suggest_tx, suggest_rx) = std::sync::mpsc::channel::<(u32, Result<String, String>)>();
    let library_folders = config.game_library_folders.clone();
    {
        let now = store::now_epoch_secs();
        match game_library::load_cache() {
            Some(cache) if cache.is_fresh(now, game_library::CACHE_MAX_AGE_SECS) => {
                let count = cache.games.len();
                *library_state.borrow_mut() = cache.games;
                refresh_library_ui(
                    &ui,
                    &library_state.borrow(),
                    &tracker_state.borrow(),
                    &suggestions_state.borrow(),
                    &format!("Cached library · {count} game(s) · loaded from local cache"),
                );
            }
            Some(stale_cache) => {
                *library_state.borrow_mut() = stale_cache.games;
                refresh_library_ui(
                    &ui,
                    &library_state.borrow(),
                    &tracker_state.borrow(),
                    &suggestions_state.borrow(),
                    "Cached library is stale — rescanning in the background…",
                );
                start_library_scan(scan_tx.clone(), library_folders.clone(), &scan_in_flight);
            }
            None => {
                ui.set_library_status("Scanning for installed games…".into());
                start_library_scan(scan_tx.clone(), library_folders.clone(), &scan_in_flight);
            }
        }
    }

    let ui_weak = ui.as_weak();
    let launch_library = std::rc::Rc::clone(&library_state);
    ui.on_launch_game(move |game_id: slint::SharedString| {
        let games = launch_library.borrow();
        let Some(game) = games.iter().find(|game| game.id == game_id.as_str()) else {
            warn!(game_id = %game_id, "launch requested for an unknown library entry");
            return;
        };
        let Some(plan) = game_library::launch_plan(game) else {
            warn!(game = %game.name, "library entry cannot be launched automatically");
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_library_status(
                    format!(
                        "{} cannot be launched automatically (no appid, executable or shortcut is known).",
                        game.name
                    )
                    .into(),
                );
            }
            return;
        };
        match game_library::execute_launch(&plan) {
            Ok(()) => {
                info!(game = %game.name, "game launch requested");
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_library_status(format!("Launching {}…", game.name).into());
                }
            }
            Err(error) => {
                warn!(game = %game.name, %error, "game launch failed");
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_library_status(
                        format!("Could not launch {}: {error}", game.name).into(),
                    );
                }
            }
        }
    });

    let ui_weak = ui.as_weak();
    let refresh_tx = scan_tx.clone();
    let refresh_folders = library_folders.clone();
    let refresh_in_flight = std::rc::Rc::clone(&scan_in_flight);
    ui.on_refresh_library(move || {
        start_library_scan(
            refresh_tx.clone(),
            refresh_folders.clone(),
            &refresh_in_flight,
        );
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_library_status("Scanning for installed games…".into());
        }
    });

    let ui_weak = ui.as_weak();
    let suggest_library = std::rc::Rc::clone(&library_state);
    let suggest_suggestions = std::rc::Rc::clone(&suggestions_state);
    let suggest_hw = std::rc::Rc::clone(&hw_profile_state);
    let suggest_cache = std::rc::Rc::clone(&req_cache_state);
    let suggest_manual = std::rc::Rc::clone(&manual_specs_state);
    let suggest_tracker = std::rc::Rc::clone(&tracker_state);
    let suggest_tx_cb = suggest_tx.clone();
    let suggest_in_flight_cb = std::rc::Rc::clone(&suggest_in_flight);
    let suggest_pending = std::rc::Rc::clone(&pending_suggest);
    ui.on_suggest_game(move |game_id: slint::SharedString| {
        let game_id = game_id.to_string();
        let game = suggest_library
            .borrow()
            .iter()
            .find(|g| g.id == game_id)
            .cloned();
        let Some(game) = game else {
            warn!(game_id = %game_id, "suggestion requested for an unknown game");
            return;
        };
        let now = store::now_epoch_secs();
        let has_local_source = suggest_manual.borrow().get(&game.id).is_some()
            || game
                .appid
                .map(|a| suggest_cache.borrow().stale(a).is_some())
                .unwrap_or(false);
        let text = if game.appid.is_some() && !has_local_source {
            if !suggest_in_flight_cb.get() {
                suggest_in_flight_cb.set(true);
                let appid = game.appid.unwrap();
                *suggest_pending.borrow_mut() = Some((appid, game.id.clone()));
                let tx = suggest_tx_cb.clone();
                let spawned = std::thread::Builder::new()
                    .name("titan-steam-req".to_owned())
                    .spawn(move || {
                        let _ = tx.send((appid, game_settings::fetch_app_details_text(appid)));
                    });
                if spawned.is_err() {
                    suggest_in_flight_cb.set(false);
                }
            }
            "Suggestion: loading official Steam requirements…".to_owned()
        } else {
            compute_suggestion_text(
                &game,
                &suggest_hw.borrow(),
                &suggest_cache.borrow(),
                &suggest_manual.borrow(),
                now,
            )
        };
        suggest_suggestions
            .borrow_mut()
            .insert(game.id.clone(), text);
        if let Some(ui) = ui_weak.upgrade() {
            let status = ui.get_library_status().to_string();
            refresh_library_ui(
                &ui,
                &suggest_library.borrow(),
                &suggest_tracker.borrow(),
                &suggest_suggestions.borrow(),
                &status,
            );
        }
    });

    let ui_weak = ui.as_weak();
    let select_library = std::rc::Rc::clone(&library_state);
    let select_manual = std::rc::Rc::clone(&manual_specs_state);
    let select_selected = std::rc::Rc::clone(&selected_game_state);
    ui.on_select_game(move |game_id: slint::SharedString| {
        let game_id = game_id.to_string();
        let found = {
            let library = select_library.borrow();
            let manual = select_manual.borrow();
            library
                .iter()
                .find(|g| g.id == game_id)
                .map(|g| (g.name.clone(), manual.get(&g.id).cloned()))
        };
        let Some((name, spec)) = found else {
            warn!(game_id = %game_id, "selection requested for an unknown game");
            return;
        };
        *select_selected.borrow_mut() = Some(game_id);
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_selected_game(name.into());
            ui.set_manual_cpu(
                spec.as_ref()
                    .and_then(|s| s.cpu.clone())
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_manual_ram(format_gb_input(spec.as_ref().and_then(|s| s.ram_gb)).into());
            ui.set_manual_gpu(
                spec.as_ref()
                    .and_then(|s| s.gpu.clone())
                    .unwrap_or_default()
                    .into(),
            );
            ui.set_manual_vram(format_gb_input(spec.as_ref().and_then(|s| s.vram_gb)).into());
            ui.set_spec_status(
                if spec.is_some() {
                    "Manual spec loaded from saved values."
                } else {
                    "No manual spec saved for this game yet — fill in what it needs, then Save."
                }
                .into(),
            );
        }
    });

    let ui_weak = ui.as_weak();
    let save_selected = std::rc::Rc::clone(&selected_game_state);
    let save_manual = std::rc::Rc::clone(&manual_specs_state);
    let save_library = std::rc::Rc::clone(&library_state);
    let save_suggestions = std::rc::Rc::clone(&suggestions_state);
    let save_hw = std::rc::Rc::clone(&hw_profile_state);
    let save_cache = std::rc::Rc::clone(&req_cache_state);
    let save_tracker = std::rc::Rc::clone(&tracker_state);
    ui.on_save_manual_spec(
        move |cpu: slint::SharedString,
              ram: slint::SharedString,
              gpu: slint::SharedString,
              vram: slint::SharedString| {
            let set_status = |ui: &MainWindow, message: String| {
                ui.set_spec_status(message.into());
            };
            let Some(game_id) = save_selected.borrow().clone() else {
                if let Some(ui) = ui_weak.upgrade() {
                    set_status(
                        &ui,
                        "Click a game name first, then save its manual spec.".to_owned(),
                    );
                }
                return;
            };
            let ram_gb = match parse_opt_gb_input(&ram) {
                Ok(value) => value,
                Err(error) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_status(&ui, error);
                    }
                    return;
                }
            };
            let vram_gb = match parse_opt_gb_input(&vram) {
                Ok(value) => value,
                Err(error) => {
                    if let Some(ui) = ui_weak.upgrade() {
                        set_status(&ui, error);
                    }
                    return;
                }
            };
            let trimmed = |text: &slint::SharedString| {
                let text = text.trim();
                if text.is_empty() {
                    None
                } else {
                    Some(text.to_owned())
                }
            };
            let spec = game_settings::ManualGameSpec {
                cpu: trimmed(&cpu),
                ram_gb,
                gpu: trimmed(&gpu),
                vram_gb,
                storage_gb: None,
            };
            let note = {
                let mut manual = save_manual.borrow_mut();
                manual.set(&game_id, spec);
                match manual.save() {
                    Ok(()) => {
                        "Manual spec saved. The suggestion was recomputed from it.".to_owned()
                    }
                    Err(error) => {
                        format!("Spec kept for this session but could not be persisted: {error}")
                    }
                }
            };
            {
                let library = save_library.borrow();
                if let Some(game) = library.iter().find(|g| g.id == game_id) {
                    let text = compute_suggestion_text(
                        game,
                        &save_hw.borrow(),
                        &save_cache.borrow(),
                        &save_manual.borrow(),
                        store::now_epoch_secs(),
                    );
                    save_suggestions.borrow_mut().insert(game_id.clone(), text);
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                set_status(&ui, note);
                let status = ui.get_library_status().to_string();
                refresh_library_ui(
                    &ui,
                    &save_library.borrow(),
                    &save_tracker.borrow(),
                    &save_suggestions.borrow(),
                    &status,
                );
            }
        },
    );

    let ui_weak = ui.as_weak();
    let toggle_ignored = std::rc::Rc::clone(&ignored_apps_state);
    let toggle_rows = std::rc::Rc::clone(&network_rows_state);
    let toggle_game = std::rc::Rc::clone(&network_game_state);
    let mut net_config = config.clone();
    let net_config_path = config_path.clone();
    ui.on_toggle_ignore(move |name: slint::SharedString, ignored: bool| {
        let key = name.trim().to_lowercase();
        {
            let mut list = toggle_ignored.borrow_mut();
            if ignored {
                if !list.contains(&key) {
                    list.push(key.clone());
                }
            } else {
                list.retain(|existing| existing != &key);
            }
        }
        net_config.ignored_network_apps = toggle_ignored.borrow().clone();
        if let Err(error) = net_config.save_to(&net_config_path) {
            warn!(%error, app = %name, "ignored-apps setting could not be persisted");
        }
        info!(app = %name, ignored, "network ignore preference updated");
        if let Some(ui) = ui_weak.upgrade() {
            refresh_network_ui(
                &ui,
                &toggle_rows.borrow(),
                toggle_game.borrow().as_ref(),
                &toggle_ignored.borrow(),
            );
        }
    });

    let ui_weak = ui.as_weak();
    let gm_enabled_cb = std::rc::Rc::clone(&gaming_enabled_state);
    let mut gm_enabled_config = config.clone();
    let gm_enabled_path = config_path.clone();
    ui.on_set_gaming_enabled(move |enabled| {
        *gm_enabled_cb.borrow_mut() = enabled;
        gm_enabled_config.gaming_mode_enabled = enabled;
        if let Err(error) = gm_enabled_config.save_to(&gm_enabled_path) {
            warn!(%error, "gaming-mode preference could not be persisted");
        }
        info!(enabled, "gaming mode preference updated");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_enabled(enabled);
            ui.set_gaming_status(
                if enabled {
                    "Gaming mode on — candidates appear while a game runs above thresholds."
                } else {
                    "Gaming mode is off."
                }
                .into(),
            );
        }
    });

    let ui_weak = ui.as_weak();
    let gm_auto_cb = std::rc::Rc::clone(&gaming_auto_state);
    let mut gm_auto_config = config.clone();
    let gm_auto_path = config_path.clone();
    ui.on_set_gaming_auto_close(move |auto| {
        *gm_auto_cb.borrow_mut() = auto;
        gm_auto_config.gaming_mode_auto_close = auto;
        if let Err(error) = gm_auto_config.save_to(&gm_auto_path) {
            warn!(%error, "gaming-mode auto-close preference could not be persisted");
        }
        info!(auto, "gaming mode auto-close preference updated");
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_auto_close(auto);
        }
    });

    let ui_weak = ui.as_weak();
    let gm_nuisance_cb = std::rc::Rc::clone(&nuisance_enabled_state);
    let gm_nuisance_protected = std::rc::Rc::clone(&protected_apps_state);
    let mut gm_nuisance_config = config.clone();
    let gm_nuisance_path = config_path.clone();
    ui.on_toggle_nuisance(move |name: slint::SharedString, enabled: bool| {
        let key = name.trim().to_lowercase();
        gm_nuisance_cb.borrow_mut().insert(key, enabled);
        gm_nuisance_config.nuisance_app_enabled = gm_nuisance_cb.borrow().clone();
        if let Err(error) = gm_nuisance_config.save_to(&gm_nuisance_path) {
            warn!(%error, app = %name, "nuisance rule preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            refresh_gaming_lists(
                &ui,
                &gm_nuisance_cb.borrow(),
                &gm_nuisance_protected.borrow(),
            );
        }
    });

    let ui_weak = ui.as_weak();
    let gm_protected_cb = std::rc::Rc::clone(&protected_apps_state);
    let gm_protected_nuisance = std::rc::Rc::clone(&nuisance_enabled_state);
    let mut gm_protected_config = config.clone();
    let gm_protected_path = config_path.clone();
    ui.on_toggle_protected(move |name: slint::SharedString, protected: bool| {
        let key = name.trim().to_lowercase();
        {
            let mut list = gm_protected_cb.borrow_mut();
            if protected {
                if !list.contains(&key) {
                    list.push(key.clone());
                }
            } else {
                list.retain(|existing| existing != &key);
            }
        }
        gm_protected_config.gaming_mode_protected_apps = Some(gm_protected_cb.borrow().clone());
        if let Err(error) = gm_protected_config.save_to(&gm_protected_path) {
            warn!(%error, app = %name, "protected-apps preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            refresh_gaming_lists(
                &ui,
                &gm_protected_nuisance.borrow(),
                &gm_protected_cb.borrow(),
            );
        }
    });

    let ui_weak = ui.as_weak();
    let close_candidates_state = std::rc::Rc::clone(&gaming_candidates_state);
    let close_closed_state = std::rc::Rc::clone(&gaming_closed_state);
    let close_enabled_map = std::rc::Rc::clone(&nuisance_enabled_state);
    let close_protected = std::rc::Rc::clone(&protected_apps_state);
    ui.on_close_candidates(move || {
        let candidates = close_candidates_state.borrow().clone();
        if candidates.is_empty() {
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_candidates_text("No candidates above the thresholds right now.".into());
            }
            return;
        }
        // Re-validate against a fresh snapshot before acting: the
        // process must still exist, still be the same executable, and
        // still pass every safety check in decide_close.
        let fresh = processes::list_running_processes();
        let enabled = close_enabled_map.borrow().clone();
        let protected_set: std::collections::HashSet<String> =
            close_protected.borrow().iter().cloned().collect();
        let thresholds = gaming_mode::Thresholds::default();
        let self_pid = std::process::id();
        let mut closed_names: Vec<String> = Vec::new();
        for candidate in &candidates {
            let Some(current) = fresh
                .iter()
                .find(|p| p.pid == candidate.usage.pid && p.exe_name == candidate.usage.exe_name)
            else {
                continue;
            };
            let mut usage = candidate.usage.clone();
            usage.thread_count = current.thread_count;
            if matches!(
                gaming_mode::decide_close(&usage, &enabled, &protected_set, self_pid, &thresholds),
                gaming_mode::CloseDecision::Close { .. }
            ) && processes::terminate_process(usage.pid)
            {
                closed_names.push(usage.exe_name.clone());
            }
        }
        close_candidates_state.borrow_mut().clear();
        if !closed_names.is_empty() {
            info!(closed = %closed_names.join(","), "gaming mode closed listed nuisance apps");
            close_closed_state
                .borrow_mut()
                .extend(closed_names.iter().cloned());
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_candidates_text(
                if closed_names.is_empty() {
                    "No listed app still qualifies — nothing was closed."
                } else {
                    "Closed just now (see below)."
                }
                .into(),
            );
            let closed_list = close_closed_state.borrow();
            ui.set_closed_text(
                if closed_list.is_empty() {
                    String::new()
                } else {
                    format!(
                        "Closed during this gaming session (not restarted automatically): {}",
                        closed_list.join(", ")
                    )
                }
                .into(),
            );
        }
    });

    let (latest_snapshot, worker) = SamplingWorker::start(SamplingMode::Normal)
        .context("failed to start bounded telemetry worker")?;
    let worker = std::rc::Rc::new(worker);
    let ui_weak = ui.as_weak();
    let timer = Timer::default();
    let mut last_snapshot: Option<Arc<TelemetrySnapshot>> = None;
    let mut last_update = Instant::now();
    let mut stale_notice_shown = false;
    let timer_library = std::rc::Rc::clone(&library_state);
    let timer_scan_in_flight = std::rc::Rc::clone(&scan_in_flight);
    let timer_tracker = std::rc::Rc::clone(&tracker_state);
    let timer_suggestions = std::rc::Rc::clone(&suggestions_state);
    let timer_gaming_enabled = std::rc::Rc::clone(&gaming_enabled_state);
    let timer_gaming_auto = std::rc::Rc::clone(&gaming_auto_state);
    let timer_nuisance_enabled = std::rc::Rc::clone(&nuisance_enabled_state);
    let timer_protected_apps = std::rc::Rc::clone(&protected_apps_state);
    let timer_gaming_candidates = std::rc::Rc::clone(&gaming_candidates_state);
    let timer_gaming_closed = std::rc::Rc::clone(&gaming_closed_state);
    let timer_cpu_prev = std::rc::Rc::clone(&cpu_prev_state);
    let timer_cores = logical_cores;
    let timer_ignored_apps = std::rc::Rc::clone(&ignored_apps_state);
    let timer_network_rows = std::rc::Rc::clone(&network_rows_state);
    let timer_network_game = std::rc::Rc::clone(&network_game_state);
    let timer_hw_profile = std::rc::Rc::clone(&hw_profile_state);
    let timer_req_cache = std::rc::Rc::clone(&req_cache_state);
    let timer_manual = std::rc::Rc::clone(&manual_specs_state);
    let timer_suggest_in_flight = std::rc::Rc::clone(&suggest_in_flight);
    let timer_pending_suggest = std::rc::Rc::clone(&pending_suggest);
    let timer_worker = std::rc::Rc::clone(&worker);
    let mut poll_ticks: u64 = 0;
    let mut current_mode = SamplingMode::Normal;
    let mut last_session_persist = Instant::now();
    timer.start(TimerMode::Repeated, Duration::from_secs(1), move || {
        // Background library scan finished: persist to the local cache
        // and refresh the Gaming page (R6).
        while let Ok(games) = scan_rx.try_recv() {
            timer_scan_in_flight.set(false);
            let count = games.len();
            let cache = game_library::LibraryCache::new(games.clone(), store::now_epoch_secs());
            if let Err(error) = game_library::save_cache(&cache) {
                warn!(%error, "game library cache could not be persisted");
            }
            *timer_library.borrow_mut() = games;
            info!(games = count, "game library scan complete");
            if let Some(ui) = ui_weak.upgrade() {
                refresh_library_ui(
                    &ui,
                    &timer_library.borrow(),
                    &timer_tracker.borrow(),
                    &timer_suggestions.borrow(),
                    &format!("Library · {count} game(s) · scanned just now"),
                );
            }
        }
        // Steam requirements fetch finished: cache it, then recompute
        // the pending game's suggestion (offline falls back to cache).
        while let Ok((appid, fetch_result)) = suggest_rx.try_recv() {
            timer_suggest_in_flight.set(false);
            let pending = timer_pending_suggest.borrow().clone();
            let now = store::now_epoch_secs();
            let pending_game_text = |cache: &game_settings::SteamRequirementsCache| {
                match &pending {
                    Some((pending_appid, game_id)) if *pending_appid == appid => {
                        let library = timer_library.borrow();
                        match library.iter().find(|g| &g.id == game_id) {
                            Some(game) => Some(compute_suggestion_text(
                                game,
                                &timer_hw_profile.borrow(),
                                cache,
                                &timer_manual.borrow(),
                                now,
                            )),
                            None => None,
                        }
                    }
                    _ => None,
                }
            };
            let text = match fetch_result {
                Ok(body) => match game_settings::parse_app_requirements(&body, appid) {
                    Ok(set) => {
                        timer_req_cache.borrow_mut().insert(appid, set, now);
                        if let Err(error) = timer_req_cache.borrow().save() {
                            warn!(%error, "Steam requirements cache could not be persisted");
                        }
                        pending_game_text(&timer_req_cache.borrow())
                    }
                    Err(error) => Some(format!(
                        "Suggestion: unknown — Steam returned no usable requirements ({error})."
                    )),
                },
                Err(error) => {
                    if timer_req_cache.borrow().stale(appid).is_some() {
                        pending_game_text(&timer_req_cache.borrow())
                    } else {
                        Some(format!(
                            "Suggestion: unknown — could not load Steam requirements ({error}); no cached copy on this PC."
                        ))
                    }
                }
            };
            if let (Some(text), Some((_, game_id))) = (text, pending) {
                timer_suggestions.borrow_mut().insert(game_id, text);
            }
            if let Some(ui) = ui_weak.upgrade() {
                let status = ui.get_library_status().to_string();
                refresh_library_ui(
                    &ui,
                    &timer_library.borrow(),
                    &timer_tracker.borrow(),
                    &timer_suggestions.borrow(),
                    &status,
                );
            }
        }
        // Every ~5 s: map processes to a library game, advance the
        // session tracker, and switch the sampling mode (R5).
        poll_ticks += 1;
        if poll_ticks % 5 == 0 {
            let processes = processes::list_running_processes();
            let matched: Option<(String, String)> = {
                let library = timer_library.borrow();
                playtime::match_running_game(&processes, &library, "titan-desktop.exe")
                    .map(|game| (game.id.clone(), game.name.clone()))
            };
            let now = store::now_epoch_secs();
            let outcome = {
                let mut tracker = timer_tracker.borrow_mut();
                tracker.observe(
                    now,
                    matched
                        .as_ref()
                        .map(|(id, name)| (id.as_str(), name.as_str())),
                )
            };
            match &outcome {
                playtime::ObserveOutcome::Started { game_id } => {
                    info!(game_id = %game_id, "game session started");
                }
                playtime::ObserveOutcome::Ended { game_id } => {
                    info!(game_id = %game_id, "game session ended");
                }
                playtime::ObserveOutcome::Switched { from, to } => {
                    info!(from = %from, to = %to, "game session switched");
                }
                playtime::ObserveOutcome::Unchanged | playtime::ObserveOutcome::Heartbeat => {}
            }
            match &outcome {
                playtime::ObserveOutcome::Started { .. }
                | playtime::ObserveOutcome::Switched { .. } => {
                    // A new gaming session starts with a clean closed list.
                    timer_gaming_closed.borrow_mut().clear();
                    timer_gaming_candidates.borrow_mut().clear();
                    timer_cpu_prev.borrow_mut().clear();
                }
                playtime::ObserveOutcome::Ended { .. } => {
                    timer_gaming_candidates.borrow_mut().clear();
                    timer_cpu_prev.borrow_mut().clear();
                }
                playtime::ObserveOutcome::Unchanged | playtime::ObserveOutcome::Heartbeat => {}
            }
            let persist_now = !matches!(
                outcome,
                playtime::ObserveOutcome::Unchanged | playtime::ObserveOutcome::Heartbeat
            ) || last_session_persist.elapsed() >= Duration::from_secs(30);
            if persist_now {
                match timer_tracker.borrow().save() {
                    Ok(()) => last_session_persist = Instant::now(),
                    Err(error) => warn!(%error, "play sessions could not be persisted"),
                }
            }
            let desired_mode = if timer_tracker.borrow().currently_playing().is_some() {
                SamplingMode::Gaming
            } else {
                SamplingMode::Normal
            };
            if desired_mode != current_mode {
                match timer_worker.set_mode(desired_mode) {
                    Ok(()) => {
                        info!(?desired_mode, "sampling mode switched for game session");
                        current_mode = desired_mode;
                    }
                    Err(error) => warn!(%error, "could not switch sampling mode"),
                }
            }
            // Ticket 15: app-traffic sampling runs only while a
            // tracked game is playing (R4); the game is excluded (R3).
            {
                let current_game = {
                    let library = timer_library.borrow();
                    matched
                        .as_ref()
                        .and_then(|(id, _)| library.iter().find(|g| &g.id == id).cloned())
                };
                match &current_game {
                    Some(game) => {
                        let samples =
                            network_monitor::list_connection_samples(&processes);
                        let ignored_set = network_monitor::effective_ignored_set(
                            &timer_ignored_apps.borrow(),
                            Some(game),
                        );
                        let visible = network_monitor::visible_apps(
                            &samples,
                            &ignored_set,
                            Some(game),
                        );
                        *timer_network_rows.borrow_mut() = visible;
                        *timer_network_game.borrow_mut() = Some(game.clone());
                    }
                    None => {
                        timer_network_rows.borrow_mut().clear();
                        *timer_network_game.borrow_mut() = None;
                    }
                }
                if let Some(ui) = ui_weak.upgrade() {
                    refresh_network_ui(
                        &ui,
                        &timer_network_rows.borrow(),
                        timer_network_game.borrow().as_ref(),
                        &timer_ignored_apps.borrow(),
                    );
                }
            }
            // Ticket 18: gaming-mode nuisance evaluation, only while
            // a game runs (R3: list first unless auto-close is on).
            {
                let gaming_on = *timer_gaming_enabled.borrow();
                let playing = timer_tracker.borrow().currently_playing().is_some();
                if gaming_on && playing {
                    let self_pid = std::process::id();
                    let thresholds = gaming_mode::Thresholds::default();
                    let mut usages: Vec<gaming_mode::ProcessUsage> = Vec::new();
                    let mut next_prev: std::collections::HashMap<u32, (u64, Instant)> =
                        std::collections::HashMap::new();
                    for proc in &processes {
                        if !gaming_mode::is_nuisance_exe(&proc.exe_name) {
                            continue;
                        }
                        let ticks = processes::process_total_cpu_ticks(proc.pid);
                        let cpu_percent = match ticks {
                            Some(now_ticks) => {
                                let prev = timer_cpu_prev.borrow().get(&proc.pid).cloned();
                                match prev {
                                    Some((prev_ticks, prev_at)) => {
                                        gaming_mode::cpu_percent_between(
                                            prev_ticks,
                                            now_ticks,
                                            prev_at.elapsed().as_secs_f64(),
                                            timer_cores,
                                        )
                                    }
                                    None => None,
                                }
                            }
                            None => None,
                        };
                        if let Some(now_ticks) = ticks {
                            next_prev.insert(proc.pid, (now_ticks, Instant::now()));
                        }
                        usages.push(gaming_mode::ProcessUsage {
                            pid: proc.pid,
                            exe_name: proc.exe_name.clone(),
                            thread_count: proc.thread_count,
                            cpu_percent,
                        });
                    }
                    *timer_cpu_prev.borrow_mut() = next_prev;
                    let enabled_map = timer_nuisance_enabled.borrow().clone();
                    let protected_set: std::collections::HashSet<String> =
                        timer_protected_apps.borrow().iter().cloned().collect();
                    let mut candidates: Vec<gaming_mode::CloseCandidate> = Vec::new();
                    for usage in &usages {
                        if let gaming_mode::CloseDecision::Close { reason } =
                            gaming_mode::decide_close(
                                usage,
                                &enabled_map,
                                &protected_set,
                                self_pid,
                                &thresholds,
                            )
                        {
                            candidates.push(gaming_mode::CloseCandidate {
                                usage: usage.clone(),
                                reason,
                            });
                        }
                    }
                    let mut candidate_lines: Vec<String> = candidates
                        .iter()
                        .map(|c| {
                            format!(
                                "{} (PID {}) — {}",
                                c.usage.exe_name, c.usage.pid, c.reason
                            )
                        })
                        .collect();
                    if *timer_gaming_auto.borrow() && !candidates.is_empty() {
                        let mut closed_now: Vec<String> = Vec::new();
                        for candidate in &candidates {
                            if processes::terminate_process(candidate.usage.pid) {
                                closed_now.push(candidate.usage.exe_name.clone());
                            }
                        }
                        if !closed_now.is_empty() {
                            info!(closed = %closed_now.join(","), "gaming mode auto-closed nuisance apps");
                            timer_gaming_closed
                                .borrow_mut()
                                .extend(closed_now.iter().cloned());
                        }
                        candidate_lines = vec![if closed_now.is_empty() {
                            "Auto-close tried, but the OS refused to close the listed apps.".to_owned()
                        } else {
                            format!("Auto-close acted on: {}", closed_now.join(", "))
                        }];
                        candidates.clear();
                    }
                    *timer_gaming_candidates.borrow_mut() = candidates;
                    if let Some(ui) = ui_weak.upgrade() {
                        ui.set_gaming_status(
                            "Gaming mode on — watching nuisance apps while you play.".into(),
                        );
                        ui.set_candidates_text(
                            if candidate_lines.is_empty() {
                                "Nothing above the CPU/thread thresholds right now.".to_owned()
                            } else {
                                candidate_lines.join("\n")
                            }
                            .into(),
                        );
                        let closed_list = timer_gaming_closed.borrow();
                        ui.set_closed_text(
                            if closed_list.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    "Closed during this gaming session (not restarted automatically): {}",
                                    closed_list.join(", ")
                                )
                            }
                            .into(),
                        );
                    }
                } else if let Some(ui) = ui_weak.upgrade() {
                    ui.set_gaming_status(
                        if gaming_on {
                            "Gaming mode on — candidates appear while a game runs."
                        } else {
                            "Gaming mode is off."
                        }
                        .into(),
                    );
                    ui.set_candidates_text(
                        if playing {
                            "Gaming mode is off."
                        } else {
                            "No game running — candidates appear here during gameplay."
                        }
                        .into(),
                    );
                    timer_gaming_candidates.borrow_mut().clear();
                }
            }
            if let Some(ui) = ui_weak.upgrade() {
                let status = ui.get_library_status().to_string();
                refresh_library_ui(
                    &ui,
                    &timer_library.borrow(),
                    &timer_tracker.borrow(),
                    &timer_suggestions.borrow(),
                    &status,
                );
                let now_playing = match timer_tracker.borrow().currently_playing() {
                    Some(session) => format!(
                        "Now playing: {} · {}",
                        session.game_name,
                        playtime::format_duration(session.duration_secs())
                    ),
                    None => String::new(),
                };
                ui.set_now_playing(now_playing.into());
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
                *timer_hw_profile.borrow_mut() = Some(
                    game_settings::HardwareProfile::from_snapshot(snapshot.as_ref()),
                );
                recompute_suggestions(
                    &timer_library.borrow(),
                    &timer_hw_profile.borrow(),
                    &timer_req_cache.borrow(),
                    &timer_manual.borrow(),
                    &mut timer_suggestions.borrow_mut(),
                    store::now_epoch_secs(),
                );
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
    dns_timer.stop();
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

/// Starts a background library scan unless one is already running.
/// The result arrives on the channel the 1-second UI timer drains.
fn start_library_scan(
    tx: std::sync::mpsc::Sender<Vec<game_library::GameEntry>>,
    user_folders: Vec<String>,
    in_flight: &std::cell::Cell<bool>,
) {
    if in_flight.get() {
        return;
    }
    in_flight.set(true);
    let spawned = std::thread::Builder::new()
        .name("titan-game-scan".to_owned())
        .spawn(move || {
            let games = game_library::scan_library(&user_folders);
            let _ = tx.send(games);
        });
    if let Err(error) = spawned {
        in_flight.set(false);
        warn!(%error, "failed to start the background game-library scan");
    }
}

/// Builds the always-suggestion-labelled verdict text for one game
/// (R5): manual spec first, then fresh/cached Steam requirements.
fn compute_suggestion_text(
    game: &game_library::GameEntry,
    hw: &Option<game_settings::HardwareProfile>,
    cache: &game_settings::SteamRequirementsCache,
    manual: &game_settings::ManualSpecs,
    now: i64,
) -> String {
    if let Some(spec) = manual.get(&game.id) {
        return match hw.as_ref() {
            Some(hw) => {
                let (verdict, detail) = game_settings::recommend(hw, &spec.to_requirement_set());
                format!(
                    "Suggestion: {} — {} (your manual spec)",
                    verdict.label(),
                    detail
                )
            }
            None => {
                "Suggestion: unknown — hardware not detected yet (open Overview once).".to_owned()
            }
        };
    }
    if let Some(appid) = game.appid {
        let fresh = cache.fresh(appid, now);
        let entry = fresh.or_else(|| cache.stale(appid));
        return match (entry, hw.as_ref()) {
            (Some(entry), Some(hw)) => {
                let (verdict, detail) =
                    game_settings::recommend(hw, &entry.to_requirement_set());
                let suffix = if fresh.is_some() { "" } else { " (cached requirements)" };
                format!("Suggestion: {} — {detail}{suffix}", verdict.label())
            }
            (Some(_), None) => {
                "Suggestion: unknown — hardware not detected yet (open Overview once).".to_owned()
            }
            (None, _) => {
                "Suggestion: unknown — press Suggest to load the official Steam requirements (needs internet once).".to_owned()
            }
        };
    }
    "Suggestion: unknown — add a manual spec below for this game.".to_owned()
}

/// Recomputes every already-shown suggestion against the newest
/// hardware profile (called when a fresh snapshot arrives).
fn recompute_suggestions(
    library: &[game_library::GameEntry],
    hw: &Option<game_settings::HardwareProfile>,
    cache: &game_settings::SteamRequirementsCache,
    manual: &game_settings::ManualSpecs,
    suggestions: &mut std::collections::BTreeMap<String, String>,
    now: i64,
) {
    if suggestions.is_empty() {
        return;
    }
    for (game_id, text) in suggestions.iter_mut() {
        if let Some(game) = library.iter().find(|g| &g.id == game_id) {
            *text = compute_suggestion_text(game, hw, cache, manual, now);
        }
    }
}

/// Starts a DNS benchmark unless one is already running. Shared by the launch
/// run and the manual "Run DNS benchmark" action.
fn start_dns_benchmark(
    ui_weak: &slint::Weak<MainWindow>,
    run_slot: &std::rc::Rc<std::cell::RefCell<Option<dns_bench::BenchmarkRun>>>,
    report_path: std::path::PathBuf,
) {
    if run_slot.borrow().is_some() {
        warn!("DNS benchmark already running; duplicate request ignored");
        return;
    }
    match dns_bench::spawn_benchmark(report_path) {
        Ok(run) => {
            *run_slot.borrow_mut() = Some(run);
            info!("DNS benchmark started on a low-priority background thread");
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_dns_running(true);
                ui.set_dns_summary("Benchmark running in the background at low priority…".into());
            }
        }
        Err(error) => {
            warn!(%error, "could not start the DNS benchmark");
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_dns_summary(format!("Could not start the benchmark: {error}").into());
            }
        }
    }
}

/// Parses a GB input field: empty is `None`, anything else must be a
/// positive finite number.
fn parse_opt_gb_input(text: &str) -> Result<Option<f64>, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    match trimmed.parse::<f64>() {
        Ok(value) if value.is_finite() && value > 0.0 => Ok(Some(value)),
        _ => Err(format!(
            "'{trimmed}' is not a positive number — enter GB like 16 or 6.5, or leave it empty."
        )),
    }
}

fn format_gb_input(value: Option<f64>) -> String {
    match value {
        Some(v) if v.fract() == 0.0 => format!("{}", v as i64),
        Some(v) => format!("{v}"),
        None => String::new(),
    }
}

/// Pushes the network-monitor model to the Network page. The ignore
/// flag is recomputed from the live user list so toggles apply
/// instantly without waiting for the next poll.
/// Builds the nuisance/protected toggle lists for the Gaming page
/// from the persisted maps (defaults applied for missing keys).
fn refresh_gaming_lists(
    ui: &MainWindow,
    enabled: &std::collections::BTreeMap<String, bool>,
    protected: &[String],
) {
    let nuisance: Vec<ToggleRow> = gaming_mode::DEFAULT_NUISANCE_RULES
        .iter()
        .map(|rule| ToggleRow {
            id: rule.exe_name.into(),
            name: rule.label.into(),
            detail: rule.exe_name.into(),
            checked: gaming_mode::rule_enabled(enabled, rule.exe_name),
        })
        .collect();
    let protected_set: std::collections::HashSet<String> =
        protected.iter().map(|n| n.to_lowercase()).collect();
    let protected_rows: Vec<ToggleRow> = gaming_mode::DEFAULT_PROTECTED_COMMS
        .iter()
        .map(|(exe, label)| ToggleRow {
            id: (*exe).into(),
            name: (*label).into(),
            detail: (*exe).into(),
            checked: protected_set.contains(*exe),
        })
        .collect();
    ui.set_nuisance_apps(slint::ModelRc::new(slint::VecModel::from(nuisance)));
    ui.set_protected_apps(slint::ModelRc::new(slint::VecModel::from(protected_rows)));
}

fn refresh_network_ui(
    ui: &MainWindow,
    rows: &[network_monitor::VisibleApp],
    game: Option<&game_library::GameEntry>,
    user_ignored: &[String],
) {
    let ignored_set = network_monitor::effective_ignored_set(user_ignored, game);
    let model: Vec<NetworkRow> = rows
        .iter()
        .map(|app| NetworkRow {
            name: app.row.exe_name.clone().into(),
            detail: network_monitor::detail_text(app).into(),
            ignored: ignored_set.contains(&app.row.exe_name.to_lowercase()),
        })
        .collect();
    let status = if game.is_some() {
        format!(
            "Live while gaming · {} app(s) with connections · the game itself is excluded",
            rows.len()
        )
    } else {
        "The app-traffic monitor runs only while a game is playing.".to_owned()
    };
    ui.set_network_apps(slint::ModelRc::new(slint::VecModel::from(model)));
    ui.set_network_status(status.into());
}

fn refresh_library_ui(
    ui: &MainWindow,
    games: &[game_library::GameEntry],
    tracker: &playtime::SessionTracker,
    suggestions: &std::collections::BTreeMap<String, String>,
    status: &str,
) {
    let rows: Vec<GameRow> = games
        .iter()
        .map(|game| {
            let base = game.detail();
            let summary = playtime::playtime_summary(tracker, game);
            let detail = if summary.is_empty() {
                base
            } else {
                format!("{base} · {summary}")
            };
            GameRow {
                id: game.id.clone().into(),
                name: game.name.clone().into(),
                detail: detail.into(),
                source: game.source.clone().into(),
                suggestion: suggestions
                    .get(&game.id)
                    .cloned()
                    .unwrap_or_default()
                    .into(),
            }
        })
        .collect();
    ui.set_games(slint::ModelRc::new(slint::VecModel::from(rows)));
    ui.set_library_status(status.into());
}

fn page_subtitle(page: Page) -> &'static str {
    match page {
        Page::Overview => {
            "Live system snapshot from the read-only provider — nothing here is simulated."
        }
        Page::Hardware => "Discovered devices and provider-reported sensor readings.",
        Page::Gaming => {
            "Installed games from Steam, installed apps, the Start menu and your folders. Launching starts the game normally — nothing else is touched."
        }
        Page::Performance => {
            "Frame-time analysis is planned; unsupported metrics stay unsupported."
        }
        Page::CoolingGpu => {
            "Read-only GPU and cooling telemetry. Controls are prohibited in this stage."
        }
        Page::Network => {
            "Apps with connections while you game (approximate traffic), plus a read-only DNS benchmark (mean latency, jitter and packet loss). DNS settings are never changed."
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
            "The library scan is read-only. Launching opens the game via Steam or its executable; no other process is stopped or modified."
        }
        Page::Network => {
            "Connection counts are approximate (the OS exposes connection tables, not per-app bytes). The monitor only runs while a game is playing. Benchmark results are local measurements from this machine; public DNS settings are never changed."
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
