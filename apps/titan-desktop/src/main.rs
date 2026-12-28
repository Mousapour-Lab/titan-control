#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod game_library;
mod game_settings;
mod gaming_mode;
mod network_monitor;
mod platform;
mod playtime;
mod processes;
mod provider;
mod providers;
mod scheduler;
mod state;
mod telemetry;
mod theme;

use anyhow::{Context, Result};
use config::AppConfig;
use game_library::{
    Game, LibrarySnapshot, ScanRoots, common_game_folders, launch_plan, scan_library,
    start_menu_dirs, steam_library_paths,
};
use scheduler::{SamplingMode, SamplingWorker};
use slint::{ComponentHandle, ModelRc, Timer, TimerMode, VecModel};
use state::{AppEvent, AppState, Page};
use std::path::PathBuf;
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

    let config = AppConfig::load().context("failed to load application configuration")?;
    let initial_theme = config.theme_id();
    info!(language = %config.language, start_minimized = config.start_minimized, theme = initial_theme.as_str(), "configuration loaded");
    if config.launch_at_startup {
        warn!(
            "launch-at-startup preference is stored but applying OS startup registration is not implemented in this milestone"
        );
    }
    let config_path = AppConfig::default_path().context("could not determine config path")?;

    // Game library (ticket 03): reuse the persisted scan cache from the last
    // run instead of rescanning on every start (R6). The first visit to the
    // Gaming page scans when no cache exists; Rescan always rescans.
    let library_cache_path = AppConfig::default_directory()
        .unwrap_or_else(|_| {
            config_path
                .parent()
                .map(std::path::Path::to_path_buf)
                .unwrap_or_default()
        })
        .join("game-library.json");
    let cached_library = LibrarySnapshot::load_from(&library_cache_path);
    // Play-time sessions (ticket 04): load persisted sessions and close any
    // session a previous run left open (crash recovery, R3).
    let sessions_path = library_cache_path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default()
        .join(playtime::sessions_file_name());
    let stored_sessions = playtime::PlaytimeStore::load_from(&sessions_path)
        .map(|store| store.sessions)
        .unwrap_or_default();
    let mut tracker = playtime::SessionTracker::new(stored_sessions);
    let recovered_sessions = tracker.recover_incomplete();
    if recovered_sessions > 0 {
        info!(
            recovered = recovered_sessions,
            "closed play-time sessions left open by a previous run"
        );
        let store = playtime::PlaytimeStore {
            sessions: tracker.sessions().to_vec(),
        };
        if let Err(error) = store.save_to(&sessions_path) {
            warn!(%error, "recovered sessions could not be persisted");
        } else {
            tracker.mark_saved();
        }
    }
    // Requirements cache (ticket 05): shared with a background refresh
    // thread because fetching must never block the UI thread.
    let requirements_path = library_cache_path
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default()
        .join("game-requirements.json");
    let requirements_cache = Arc::new(std::sync::Mutex::new(
        game_settings::RequirementsCache::load_from(&requirements_path),
    ));
    let gaming_shared = std::rc::Rc::new(std::cell::RefCell::new(GamingShared {
        games: cached_library
            .as_ref()
            .map(|snapshot| snapshot.games.clone())
            .unwrap_or_default(),
        cache_path: library_cache_path.clone(),
        scanned: cached_library.is_some(),
        tracker,
        sessions_path,
        last_sessions_saved: playtime::now_epoch_secs(),
        requirements: Arc::clone(&requirements_cache),
        requirements_path: requirements_path.clone(),
        hardware: game_settings::DetectedHardware::default(),
        selected_game: None,
        ignored_apps: config
            .network_ignored_apps
            .iter()
            .map(|name| processes::normalize_exe_name(name))
            .collect(),
        network_samples: Vec::new(),
        prev_io: std::collections::HashMap::new(),
        game_app_keys: std::collections::HashSet::new(),
        nuisance_enabled: gaming_mode::effective_enabled(
            &config
                .nuisance_disabled_apps
                .iter()
                .map(|name| processes::normalize_exe_name(name))
                .collect(),
        ),
        protected_comms: gaming_mode::effective_protected(
            &config
                .protected_comms_apps
                .iter()
                .map(|name| processes::normalize_exe_name(name))
                .collect(),
        ),
        auto_close: config.nuisance_auto_close,
        prev_cpu: std::collections::HashMap::new(),
        candidates: Vec::new(),
        closed_this_session: Vec::new(),
        self_pid: self_identity().0,
        self_exe: self_identity().1,
    }));
    if !gaming_shared.borrow().games.is_empty() {
        spawn_requirements_refresh(
            gaming_shared.borrow().games.clone(),
            requirements_cache,
            requirements_path,
        );
    }

    // One shared config handle for every settings save callback, so
    // concurrent toggles (theme, folders, ignore lists) never overwrite
    // each other with stale whole-file snapshots.
    let shared_config = std::rc::Rc::new(std::cell::RefCell::new(config.clone()));

    let ui = MainWindow::new().context("failed to create Slint window")?;
    ui.set_module_notice("Read-only discovery is active where a platform provider is available; target-PC validation is pending.".into());
    // Apply the persisted theme before the first frame (restart persistence).
    ui.set_theme_id(initial_theme.id());
    ui.set_theme_name(initial_theme.display_name().into());
    ui.set_language_value(config.language.clone().into());
    ui.set_startup_enabled(config.launch_at_startup);
    ui.set_start_minimized_enabled(config.start_minimized);
    ui.set_telemetry_state("Waiting".into());
    {
        let shared = gaming_shared.borrow();
        apply_games_to_ui(&ui, &shared);
        apply_nuisance_to_ui(&ui, &shared);
        if shared.scanned {
            ui.set_gaming_status(
                format!(
                    "Loaded {} cached game(s) from the last scan — Rescan searches this PC again.",
                    shared.games.len()
                )
                .into(),
            );
        } else {
            ui.set_gaming_status(
                "No scan cache yet — opening Gaming scans Steam, Windows game registrations, the Start menu and your folders."
                    .into(),
            );
        }
    }
    let ui_weak = ui.as_weak();
    // Shared between the navigation and theme callbacks (single GUI thread).
    let state = std::rc::Rc::new(std::cell::RefCell::new(AppState::default()));
    state.borrow_mut().seed_theme(initial_theme);
    let navigate_state = std::rc::Rc::clone(&state);
    let navigate_gaming = std::rc::Rc::clone(&gaming_shared);
    let navigate_gaming_config = std::rc::Rc::clone(&shared_config);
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
        // First Gaming visit without a cache: scan once, then rely on the
        // in-memory/persisted cache (R6) until the user presses Rescan.
        let mut gaming_status: Option<String> = None;
        if current_page == Page::Gaming && !navigate_gaming.borrow().scanned {
            let mut shared = navigate_gaming.borrow_mut();
            gaming_status = Some(scan_and_cache(
                &mut shared,
                &navigate_gaming_config.borrow(),
            ));
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_active_page(current_page.id());
            ui.set_active_page_title(current_page.title().into());
            ui.set_active_page_subtitle(page_subtitle(current_page).into());
            ui.set_module_notice(module_notice(current_page).into());
            if let Some(status) = gaming_status {
                apply_games_to_ui(&ui, &navigate_gaming.borrow());
                ui.set_gaming_status(status.into());
            }
        } else {
            warn!("window closed before navigation update");
        }
    });

    // Theme switching: apply immediately (no restart), persist to
    // settings.toml so the choice survives the next launch.
    let ui_weak = ui.as_weak();
    let theme_config = std::rc::Rc::clone(&shared_config);
    let theme_config_path = config_path.clone();
    let theme_state = std::rc::Rc::clone(&state);
    ui.on_apply_theme(move |theme_id| {
        let theme = ThemeId::from_id(theme_id);
        theme_state
            .borrow_mut()
            .dispatch(AppEvent::ApplyTheme(theme));
        let saved = {
            let mut current = theme_config.borrow_mut();
            current.set_theme(theme);
            current.save_to(&theme_config_path)
        };
        if let Err(error) = saved {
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
    let startup_config = std::rc::Rc::clone(&shared_config);
    let startup_config_path = config_path.clone();
    ui.on_set_startup(move |enabled| {
        let saved = {
            let mut current = startup_config.borrow_mut();
            current.launch_at_startup = enabled;
            current.save_to(&startup_config_path)
        };
        if let Err(error) = saved {
            warn!(%error, "startup preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_startup_enabled(enabled);
        }
    });

    let ui_weak = ui.as_weak();
    let minimized_config = std::rc::Rc::clone(&shared_config);
    let minimized_config_path = config_path.clone();
    ui.on_set_start_minimized(move |enabled| {
        let saved = {
            let mut current = minimized_config.borrow_mut();
            current.start_minimized = enabled;
            current.save_to(&minimized_config_path)
        };
        if let Err(error) = saved {
            warn!(%error, "start-minimized preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_start_minimized_enabled(enabled);
        }
    });
    // Game library callbacks (ticket 03): rescan, add a user folder, launch.
    let ui_weak = ui.as_weak();
    let rescan_gaming = std::rc::Rc::clone(&gaming_shared);
    let rescan_config = std::rc::Rc::clone(&shared_config);
    ui.on_rescan_games(move || {
        let status = {
            let mut shared = rescan_gaming.borrow_mut();
            scan_and_cache(&mut shared, &rescan_config.borrow())
        };
        if let Some(ui) = ui_weak.upgrade() {
            apply_games_to_ui(&ui, &rescan_gaming.borrow());
            ui.set_gaming_status(status.into());
        }
    });

    let ui_weak = ui.as_weak();
    let folder_gaming = std::rc::Rc::clone(&gaming_shared);
    let folder_config = std::rc::Rc::clone(&shared_config);
    let folder_config_path = config_path.clone();
    ui.on_add_game_folder(move |folder| {
        let folder = folder.trim().to_owned();
        let mut should_scan = false;
        let status = if folder.is_empty() {
            "Type a folder path first (for example D:\\Games).".to_owned()
        } else {
            let normalized = game_library::normalize_path_str(&folder);
            let already_added = folder_config
                .borrow()
                .game_folders
                .iter()
                .any(|existing| game_library::normalize_path_str(existing) == normalized);
            if already_added {
                format!("Folder already in the library scan list: {folder}")
            } else {
                folder_config.borrow_mut().game_folders.push(folder.clone());
                should_scan = true;
                if let Err(error) = folder_config.borrow().save_to(&folder_config_path) {
                    warn!(%error, folder, "game folder could not be persisted");
                    format!("Folder added for this session but could not be saved: {folder}")
                } else {
                    format!("Added folder {folder} — rescanning.")
                }
            }
        };
        let status = if should_scan {
            let mut shared = folder_gaming.borrow_mut();
            let scan_status = scan_and_cache(&mut shared, &folder_config.borrow());
            format!("{status} {scan_status}")
        } else {
            status
        };
        if let Some(ui) = ui_weak.upgrade() {
            apply_games_to_ui(&ui, &folder_gaming.borrow());
            ui.set_gaming_status(status.into());
        }
    });

    let ui_weak = ui.as_weak();
    let launch_gaming = std::rc::Rc::clone(&gaming_shared);
    ui.on_launch_game(move |index| {
        let game = launch_gaming.borrow().games.get(index as usize).cloned();
        let Some(game) = game else {
            warn!(index, "launch requested for a missing library entry");
            return;
        };
        let status = match launch_plan(&game) {
            Some(plan) => match platform::execute_launch(&plan) {
                Ok(()) => {
                    info!(game = %game.name, "game launch requested");
                    format!("Launching {} …", game.name)
                }
                Err(error) => {
                    warn!(game = %game.name, %error, "game launch failed");
                    format!("Could not launch {}: {error}", game.name)
                }
            },
            None => format!(
                "{} has no launchable target (no Steam appid or executable).",
                game.name
            ),
        };
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_gaming_status(status.into());
        }
    });

    // Manual requirement specs for standalone games (ticket 05 R4): the
    // "Spec…" button selects a game, the form stores its numbers.
    let ui_weak = ui.as_weak();
    let select_gaming = std::rc::Rc::clone(&gaming_shared);
    ui.on_select_game(move |index| {
        let mut shared = select_gaming.borrow_mut();
        let name = shared
            .games
            .get(index as usize)
            .map(|game| game.name.clone());
        match name {
            Some(name) => {
                shared.selected_game = Some(index as usize);
                drop(shared);
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_selected_game_name(name.into());
                }
            }
            None => warn!(index, "spec requested for a missing library entry"),
        }
    });

    let ui_weak = ui.as_weak();
    let manual_gaming = std::rc::Rc::clone(&gaming_shared);
    ui.on_save_manual_spec(move |min_ram, rec_ram, min_vram, rec_vram, storage| {
        let (status, refresh) = {
            let shared = manual_gaming.borrow();
            match shared
                .selected_game
                .and_then(|index| shared.games.get(index))
                .cloned()
            {
                Some(game) => {
                    let requirements = game_settings::manual_requirements(
                        game_settings::parse_optional_f64(&min_ram),
                        game_settings::parse_optional_f64(&rec_ram),
                        game_settings::parse_optional_u32(&min_vram),
                        game_settings::parse_optional_u32(&rec_vram),
                        game_settings::parse_optional_f64(&storage),
                    );
                    let has_value = requirements
                        .minimum
                        .as_ref()
                        .map(|spec| {
                            spec.ram_gb.is_some()
                                || spec.vram_mb.is_some()
                                || spec.storage_gb.is_some()
                        })
                        .unwrap_or(false)
                        || requirements
                            .recommended
                            .as_ref()
                            .map(|spec| spec.ram_gb.is_some() || spec.vram_mb.is_some())
                            .unwrap_or(false);
                    if !has_value {
                        (
                            "Enter at least one number for the manual spec.".to_owned(),
                            false,
                        )
                    } else {
                        let key = game.key();
                        {
                            let mut cache = lock_requirements(&shared.requirements);
                            cache.put(
                                key.clone(),
                                game_settings::CachedRequirements {
                                    fetched_at_epoch_secs: playtime::now_epoch_secs(),
                                    manual: true,
                                    requirements,
                                },
                            );
                        }
                        {
                            let cache = lock_requirements(&shared.requirements);
                            if let Err(error) = cache.save_to(&shared.requirements_path) {
                                warn!(%error, "manual spec could not be persisted");
                            }
                        }
                        let detail = {
                            let cache = lock_requirements(&shared.requirements);
                            game_settings::cached_recommendation(
                                &shared.hardware,
                                &cache,
                                &key,
                                game.steam_appid.is_some(),
                            )
                        };
                        let reason = detail.reasons.first().cloned().unwrap_or_default();
                        (
                            format!(
                                "Saved manual spec for {} — {} ({reason})",
                                game.name,
                                detail.suggestion_line()
                            ),
                            true,
                        )
                    }
                }
                None => (
                    "Select a game with the Spec… button first.".to_owned(),
                    false,
                ),
            }
        };
        if let Some(ui) = ui_weak.upgrade() {
            if refresh {
                apply_games_to_ui(&ui, &manual_gaming.borrow());
            }
            ui.set_gaming_status(status.into());
        }
    });

    // Ignore/restore an app in the in-game traffic monitor (ticket 15 R2).
    // Persisted normalized in settings.toml via the shared config handle.
    let ui_weak = ui.as_weak();
    let ignore_gaming = std::rc::Rc::clone(&gaming_shared);
    let ignore_config = std::rc::Rc::clone(&shared_config);
    let ignore_config_path = config_path.clone();
    ui.on_toggle_ignore_app(move |app_key, ignored| {
        let key = processes::normalize_exe_name(&app_key);
        let persisted: Vec<String> = {
            let mut shared = ignore_gaming.borrow_mut();
            if ignored {
                shared.ignored_apps.insert(key.clone());
            } else {
                shared.ignored_apps.remove(&key);
            }
            let mut values: Vec<String> = shared.ignored_apps.iter().cloned().collect();
            values.sort();
            values
        };
        let saved = {
            let mut current = ignore_config.borrow_mut();
            current.network_ignored_apps = persisted;
            current.save_to(&ignore_config_path)
        };
        if let Err(error) = saved {
            warn!(%error, "ignored-apps list could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            apply_network_to_ui(&ui, &ignore_gaming.borrow());
        }
    });

    // Gaming-mode controls (ticket 18): per-app toggles, auto-close opt-in
    // and the manual close button. All persisted via the shared config.
    let ui_weak = ui.as_weak();
    let nuisance_gaming = std::rc::Rc::clone(&gaming_shared);
    let nuisance_config = std::rc::Rc::clone(&shared_config);
    let nuisance_config_path = config_path.clone();
    ui.on_toggle_nuisance(move |exe_name, enabled| {
        let key = processes::normalize_exe_name(&exe_name);
        let disabled: Vec<String> = {
            let mut shared = nuisance_gaming.borrow_mut();
            if enabled {
                shared.nuisance_enabled.insert(key.clone());
            } else {
                shared.nuisance_enabled.remove(&key);
            }
            let mut values: Vec<String> = gaming_mode::DEFAULT_NUISANCE
                .iter()
                .map(|app| app.exe_name.to_owned())
                .filter(|exe| !shared.nuisance_enabled.contains(exe))
                .collect();
            values.sort();
            values
        };
        let saved = {
            let mut current = nuisance_config.borrow_mut();
            current.nuisance_disabled_apps = disabled;
            current.save_to(&nuisance_config_path)
        };
        if let Err(error) = saved {
            warn!(%error, "nuisance toggles could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            apply_nuisance_to_ui(&ui, &nuisance_gaming.borrow());
        }
    });

    let ui_weak = ui.as_weak();
    let auto_gaming = std::rc::Rc::clone(&gaming_shared);
    let auto_config = std::rc::Rc::clone(&shared_config);
    let auto_config_path = config_path.clone();
    ui.on_set_auto_close(move |enabled| {
        auto_gaming.borrow_mut().auto_close = enabled;
        let saved = {
            let mut current = auto_config.borrow_mut();
            current.nuisance_auto_close = enabled;
            current.save_to(&auto_config_path)
        };
        if let Err(error) = saved {
            warn!(%error, "auto-close preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            apply_nuisance_to_ui(&ui, &auto_gaming.borrow());
        }
    });

    let ui_weak = ui.as_weak();
    let close_gaming = std::rc::Rc::clone(&gaming_shared);
    ui.on_close_candidates(move || {
        let (closed_count, failed_count) = {
            let mut shared = close_gaming.borrow_mut();
            let candidates = std::mem::take(&mut shared.candidates);
            let mut closed_lines: Vec<String> = Vec::new();
            let mut failed: Vec<gaming_mode::CloseCandidate> = Vec::new();
            for candidate in &candidates {
                // The button press is the manual confirmation (R3).
                if gaming_mode::close_decision(shared.auto_close, true)
                    && platform::terminate_process(candidate.pid)
                {
                    closed_lines.push(format!(
                        "{} ({}) — {}",
                        candidate.display_name,
                        candidate.exe_name,
                        candidate.reasons.join("; ")
                    ));
                    info!(
                        exe = %candidate.exe_name,
                        pid = candidate.pid,
                        "closed nuisance app (manual confirmation)"
                    );
                } else {
                    failed.push(candidate.clone());
                }
            }
            let closed_count = closed_lines.len();
            let failed_count = failed.len();
            shared.closed_this_session.extend(closed_lines);
            shared.candidates = failed;
            (closed_count, failed_count)
        };
        let status = if closed_count == 0 && failed_count == 0 {
            "No candidates are listed right now.".to_owned()
        } else if failed_count == 0 {
            format!("Closed {closed_count} app(s).")
        } else {
            format!("Closed {closed_count} app(s); {failed_count} could not be closed.")
        };
        if let Some(ui) = ui_weak.upgrade() {
            apply_nuisance_to_ui(&ui, &close_gaming.borrow());
            ui.set_gaming_status(status.into());
        }
    });

    let (latest_snapshot, worker) = SamplingWorker::start(SamplingMode::Normal)
        .context("failed to start bounded telemetry worker")?;
    // Shared with the UI timer so play-time polls can switch the sampling
    // mode while a game runs (ticket 04 R5). The worker only shuts down when
    // the last Rc drops (after the timer is stopped below).
    let worker = std::rc::Rc::new(worker);
    let poll_worker = std::rc::Rc::clone(&worker);
    let poll_gaming = std::rc::Rc::clone(&gaming_shared);
    let mut poll_ticks: u32 = 0;
    let mut was_gaming_active = false;
    let ui_weak = ui.as_weak();
    let timer = Timer::default();
    let mut last_snapshot: Option<Arc<TelemetrySnapshot>> = None;
    let mut last_update = Instant::now();
    let mut stale_notice_shown = false;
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
                // Keep the suggestion engine's hardware view current
                // (ticket 05); best-effort, never blocks the telemetry path.
                if let Ok(mut shared) = poll_gaming.try_borrow_mut() {
                    shared.hardware =
                        game_settings::DetectedHardware::from_snapshot(snapshot.as_ref());
                }
            }
        }

        // Play-time poll every 4 ticks (ticket 04): process matching is
        // cheap, but there is no need to enumerate processes every second.
        poll_ticks += 1;
        if poll_ticks % 4 == 1 {
            poll_playtime(&ui_weak, &poll_gaming, &poll_worker, &mut was_gaming_active);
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
    // Flush the latest play-time heartbeat; an open session is closed by
    // crash recovery on the next start either way (ticket 04 R3).
    {
        let mut shared = gaming_shared.borrow_mut();
        if shared.tracker.is_dirty() {
            if let Err(error) = shared.save_sessions() {
                warn!(%error, "final play-time session save failed");
            }
        }
    }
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

/// Shared game-library state for the GUI thread (tickets 03–05).
struct GamingShared {
    games: Vec<Game>,
    cache_path: PathBuf,
    scanned: bool,
    tracker: playtime::SessionTracker,
    sessions_path: PathBuf,
    last_sessions_saved: u64,
    requirements: Arc<std::sync::Mutex<game_settings::RequirementsCache>>,
    requirements_path: PathBuf,
    hardware: game_settings::DetectedHardware,
    selected_game: Option<usize>,
    ignored_apps: std::collections::HashSet<String>,
    network_samples: Vec<network_monitor::AppTrafficSample>,
    prev_io: std::collections::HashMap<u32, (u64, u64)>,
    game_app_keys: std::collections::HashSet<String>,
    nuisance_enabled: std::collections::HashSet<String>,
    protected_comms: std::collections::HashSet<String>,
    auto_close: bool,
    prev_cpu: std::collections::HashMap<u32, (f64, u64)>,
    candidates: Vec<gaming_mode::CloseCandidate>,
    closed_this_session: Vec<String>,
    self_pid: u32,
    self_exe: String,
}

impl GamingShared {
    /// Persists sessions (ticket 04 R2) and clears the dirty flag.
    fn save_sessions(&mut self) -> Result<(), String> {
        let store = playtime::PlaytimeStore {
            sessions: self.tracker.sessions().to_vec(),
        };
        store
            .save_to(&self.sessions_path)
            .map_err(|error| error.to_string())?;
        self.tracker.mark_saved();
        self.last_sessions_saved = playtime::now_epoch_secs();
        Ok(())
    }
}

fn run_library_scan(config: &AppConfig) -> Vec<Game> {
    let steam_libraries = platform::steam_root()
        .map(|root| steam_library_paths(&root))
        .unwrap_or_default();
    let roots = ScanRoots {
        steam_libraries,
        start_menu_dirs: start_menu_dirs(),
        user_folders: config
            .game_folders
            .iter()
            .filter(|folder| !folder.trim().is_empty())
            .map(PathBuf::from)
            .collect(),
        common_folders: common_game_folders(),
        uninstall_entries: platform::uninstall_entries(),
    };
    scan_library(&roots)
}

/// Runs a full scan, updates the in-memory cache and persists it so the next
/// start does not rescan (R6). Returns the status line for the Gaming page.
fn scan_and_cache(shared: &mut GamingShared, config: &AppConfig) -> String {
    let games = run_library_scan(config);
    let count = games.len();
    shared.games = games;
    shared.scanned = true;
    let snapshot = LibrarySnapshot::new(shared.games.clone());
    if let Err(error) = snapshot.save_to(&shared.cache_path) {
        warn!(%error, "game library cache could not be saved");
    }
    info!(games = count, "game library scan finished");
    spawn_requirements_refresh(
        shared.games.clone(),
        Arc::clone(&shared.requirements),
        shared.requirements_path.clone(),
    );
    format!("Found {count} game(s). The result is cached; press Rescan to search again.")
}

/// Downloads missing/stale Steam requirements on a detached thread
/// (ticket 05 R1: short timeout, cached, offline-safe). The UI thread only
/// ever reads the shared cache.
fn spawn_requirements_refresh(
    games: Vec<Game>,
    cache: Arc<std::sync::Mutex<game_settings::RequirementsCache>>,
    requirements_path: PathBuf,
) {
    let spawned = std::thread::Builder::new()
        .name("titan-requirements".to_owned())
        .spawn(move || {
            let now = playtime::now_epoch_secs();
            let mut changed = false;
            for game in &games {
                let Some(appid) = game.steam_appid else {
                    continue;
                };
                {
                    let guard = lock_requirements(&cache);
                    if guard.get_fresh(&game.key(), now).is_some() {
                        continue;
                    }
                }
                let mut guard = lock_requirements(&cache);
                changed |= game_settings::refresh_one(
                    &game.key(),
                    appid,
                    &|id| {
                        game_settings::fetch_steam_appdetails(
                            id,
                            game_settings::DEFAULT_FETCH_TIMEOUT,
                        )
                    },
                    &mut guard,
                    now,
                );
            }
            if changed {
                let guard = lock_requirements(&cache);
                if let Err(error) = guard.save_to(&requirements_path) {
                    warn!(%error, "requirements cache could not be saved");
                }
            }
        });
    if let Err(error) = spawned {
        warn!(%error, "requirements refresh thread could not start");
    }
}

fn lock_requirements(
    cache: &Arc<std::sync::Mutex<game_settings::RequirementsCache>>,
) -> std::sync::MutexGuard<'_, game_settings::RequirementsCache> {
    match cache.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn apply_games_to_ui(ui: &MainWindow, shared: &GamingShared) {
    let summaries = shared.tracker.summaries();
    let cache = lock_requirements(&shared.requirements);
    let entries: Vec<GameEntry> = shared
        .games
        .iter()
        .map(|game| {
            let key = game.key();
            let summary = summaries.get(&key);
            let suggestion = game_settings::cached_recommendation(
                &shared.hardware,
                &cache,
                &key,
                game.steam_appid.is_some(),
            )
            .suggestion_line();
            GameEntry {
                name: game.name.clone().into(),
                source: game.source.label().into(),
                detail: game_row_detail(
                    game,
                    summary,
                    shared.tracker.is_running(&key),
                    &suggestion,
                )
                .into(),
            }
        })
        .collect();
    drop(cache);
    ui.set_games(ModelRc::new(VecModel::from(entries)));
}

/// Library row detail with the setting suggestion (ticket 05) and
/// play-time totals (ticket 04 R4).
fn game_row_detail(
    game: &Game,
    summary: Option<&playtime::PlaySummary>,
    running: bool,
    suggestion: &str,
) -> String {
    let mut detail = format!("{} · {suggestion}", game.detail());
    if running {
        detail.push_str(" · Running now");
    }
    if let Some(summary) = summary {
        if summary.total_secs > 0 {
            detail.push_str(&format!(
                " · Total {}",
                playtime::format_duration(summary.total_secs)
            ));
            if let Some(last_end) = summary.last_end {
                detail.push_str(&format!(
                    " · Last session {}",
                    playtime::format_clock(last_end)
                ));
            }
        }
    }
    detail
}

fn set_active_game_ui(ui: &MainWindow, active: Option<(String, u64)>) {
    match active {
        Some((name, started_at)) => {
            ui.set_active_game_name(name.into());
            ui.set_active_game_status(
                format!(
                    "Running since {} UTC — this session is being tracked locally.",
                    playtime::format_clock(started_at)
                )
                .into(),
            );
        }
        None => {
            ui.set_active_game_name("—".into());
            ui.set_active_game_status("No known game is running.".into());
        }
    }
}

/// One play-time poll (ticket 04): list processes, match library games,
/// advance the session tracker, persist sessions (throttled heartbeats)
/// and switch the sampling mode while a game runs (R5).
fn poll_playtime(
    ui_weak: &slint::Weak<MainWindow>,
    shared: &std::rc::Rc<std::cell::RefCell<GamingShared>>,
    worker: &SamplingWorker,
    was_gaming_active: &mut bool,
) {
    let now = playtime::now_epoch_secs();
    let processes = platform::list_processes();
    let (changed, active_info, gaming_changed, now_active) = {
        let mut shared = shared.borrow_mut();
        let matched = playtime::match_running_games(&processes, &shared.games);
        let changed = shared.tracker.observe(&matched, now);
        let now_active = !matched.is_empty();
        let due_to_save = changed
            || (shared.tracker.is_dirty() && now.saturating_sub(shared.last_sessions_saved) >= 30);
        if due_to_save {
            if let Err(error) = shared.save_sessions() {
                warn!(%error, "play-time sessions could not be persisted");
            }
        }
        let active_info = shared
            .tracker
            .active_session()
            .map(|session| (session.game_name.clone(), session.started_at));
        // Network monitor (ticket 15): only while a game runs (R4). The
        // running game's own executables are always excluded (R3).
        shared.game_app_keys = matched
            .iter()
            .filter_map(|(key, _)| shared.games.iter().find(|game| &game.key() == key))
            .flat_map(|game| {
                let mut keys: Vec<String> = game
                    .exe_names
                    .iter()
                    .map(|name| processes::normalize_exe_name(name))
                    .collect();
                if let Some(exe_name) = game.exe_path.as_ref().and_then(|path| path.file_name()) {
                    keys.push(processes::normalize_exe_name(&exe_name.to_string_lossy()));
                }
                keys
            })
            .collect();
        if now_active {
            let counts = platform::tcp_connection_counts();
            let mut samples = Vec::new();
            for process in &processes {
                let Some(&connections) = counts.get(&process.pid) else {
                    continue;
                };
                let rate = match platform::process_io_total(process.pid) {
                    Some(current) => {
                        let rate = match shared.prev_io.get(&process.pid) {
                            Some(&(previous, previous_at)) => network_monitor::io_delta_per_sec(
                                previous,
                                current,
                                now.saturating_sub(previous_at) as f64,
                            ),
                            None => 0.0,
                        };
                        shared.prev_io.insert(process.pid, (current, now));
                        rate
                    }
                    None => 0.0,
                };
                samples.push(network_monitor::AppTrafficSample::new(
                    &process.exe_name,
                    process.pid,
                    rate,
                    connections,
                ));
            }
            shared.prev_io.retain(|pid, _| counts.contains_key(pid));
            shared.network_samples = samples;
        } else if !shared.network_samples.is_empty() {
            shared.network_samples.clear();
        }
        // Gaming mode (ticket 18): per-process CPU percentages from the
        // previous poll, then candidate evaluation while a game runs.
        let session_started = now_active && !*was_gaming_active;
        if session_started {
            shared.closed_this_session.clear();
        }
        let mut cpu_percents: std::collections::HashMap<u32, f64> = std::collections::HashMap::new();
        for process in &processes {
            let percent = match shared.prev_cpu.get(&process.pid) {
                Some(&(previous_secs, previous_at)) => processes::cpu_percent_between(
                    previous_secs,
                    process.cpu_time_secs,
                    now.saturating_sub(previous_at) as f64,
                ),
                None => 0.0,
            };
            cpu_percents.insert(process.pid, percent);
        }
        shared.prev_cpu = processes
            .iter()
            .map(|process| (process.pid, (process.cpu_time_secs, now)))
            .collect();
        if now_active {
            let candidates = gaming_mode::evaluate_candidates(
                &processes,
                &cpu_percents,
                &shared.nuisance_enabled,
                &shared.protected_comms,
                shared.self_pid,
                &shared.self_exe,
                &shared.game_app_keys,
            );
            shared.candidates = candidates;
            if gaming_mode::close_decision(shared.auto_close, false) {
                let current = shared.candidates.clone();
                let mut terminated: Vec<u32> = Vec::new();
                let mut closed_lines: Vec<String> = Vec::new();
                for candidate in &current {
                    if platform::terminate_process(candidate.pid) {
                        terminated.push(candidate.pid);
                        closed_lines.push(format!(
                            "{} ({}) — {}",
                            candidate.display_name,
                            candidate.exe_name,
                            candidate.reasons.join("; ")
                        ));
                        info!(
                            exe = %candidate.exe_name,
                            pid = candidate.pid,
                            "auto-closed nuisance app during game"
                        );
                    } else {
                        warn!(
                            exe = %candidate.exe_name,
                            pid = candidate.pid,
                            "nuisance app could not be closed"
                        );
                    }
                }
                shared.closed_this_session.extend(closed_lines);
                shared
                    .candidates
                    .retain(|candidate| !terminated.contains(&candidate.pid));
            }
        } else {
            shared.candidates.clear();
        }
        let gaming_changed = now_active != *was_gaming_active;
        *was_gaming_active = now_active;
        (changed, active_info, gaming_changed, now_active)
    };
    if gaming_changed {
        let mode = if now_active {
            SamplingMode::Gaming
        } else {
            SamplingMode::Normal
        };
        if let Err(error) = worker.set_mode(mode) {
            warn!(%error, "could not switch sampling mode for game state");
        } else {
            info!(?mode, "sampling mode follows game state");
        }
    }
    if changed || gaming_changed {
        if let Some(ui) = ui_weak.upgrade() {
            apply_games_to_ui(&ui, &shared.borrow());
            set_active_game_ui(&ui, active_info);
        }
    }
    // Traffic rows and nuisance candidates change every poll while gaming
    // (tickets 15 and 18).
    if now_active || gaming_changed {
        if let Some(ui) = ui_weak.upgrade() {
            apply_network_to_ui(&ui, &shared.borrow());
            apply_nuisance_to_ui(&ui, &shared.borrow());
        }
    }
}

fn self_identity() -> (u32, String) {
    let exe_name = std::env::current_exe()
        .ok()
        .and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        .unwrap_or_default();
    (std::process::id(), exe_name)
}

/// Rebuilds the gaming-mode nuisance section (ticket 18): per-app toggles,
/// the current candidate list with reasons, and the closed-this-session
/// record. Closed apps are listed, never reopened automatically (R5).
fn apply_nuisance_to_ui(ui: &MainWindow, shared: &GamingShared) {
    let entries: Vec<NuisanceEntry> = gaming_mode::DEFAULT_NUISANCE
        .iter()
        .map(|app| NuisanceEntry {
            name: app.display_name.into(),
            exe_name: app.exe_name.into(),
            enabled: shared.nuisance_enabled.contains(app.exe_name),
        })
        .collect();
    ui.set_nuisance_apps(ModelRc::new(VecModel::from(entries)));
    ui.set_auto_close(shared.auto_close);

    let gaming_active = shared.tracker.active_session().is_some();
    let candidates_text = if !gaming_active {
        if shared.closed_this_session.is_empty() {
            "Nuisance evaluation happens while a game is running.".to_owned()
        } else {
            "No game is running. Apps closed during the last session are listed below."
                .to_owned()
        }
    } else if shared.candidates.is_empty() {
        "No enabled nuisance app is over the CPU 5% / 50-thread thresholds right now."
            .to_owned()
    } else {
        let mut text = format!(
            "Candidates ({}):",
            shared.candidates.len()
        );
        for candidate in &shared.candidates {
            text.push_str(&format!(
                "\n• {} ({}, pid {}) — {}",
                candidate.display_name,
                candidate.exe_name,
                candidate.pid,
                candidate.reasons.join("; ")
            ));
        }
        text
    };
    ui.set_nuisance_candidates(candidates_text.into());

    let closed_text = if shared.closed_this_session.is_empty() {
        String::new()
    } else {
        let mut text = "Closed this session — not reopened automatically:".to_owned();
        for line in &shared.closed_this_session {
            text.push_str(&format!("\n• {line}"));
        }
        text
    };
    ui.set_gaming_closed(closed_text.into());
}

/// Rebuilds the Network page traffic list (ticket 15 R1/R2): visible apps
/// first (sorted via `network_monitor`), then the user's ignored apps so
/// they can be restored. The game itself never appears.
fn apply_network_to_ui(ui: &MainWindow, shared: &GamingShared) {
    let gaming_active = shared.tracker.active_session().is_some();
    let visible = network_monitor::visible_rows(
        &shared.network_samples,
        &shared.ignored_apps,
        &shared.game_app_keys,
        gaming_active,
    );
    let ignored =
        network_monitor::ignored_rows(&shared.network_samples, &shared.ignored_apps, gaming_active);
    let mut entries: Vec<NetworkAppEntry> = visible
        .iter()
        .map(|sample| NetworkAppEntry {
            name: sample.display_name.clone().into(),
            detail: format!(
                "≈ {} · {} connection(s)",
                network_monitor::format_rate(sample.bytes_per_sec),
                sample.connections
            )
            .into(),
            app_key: sample.app_key.clone().into(),
            ignored: false,
        })
        .collect();
    entries.extend(ignored.iter().map(|sample| {
        NetworkAppEntry {
            name: sample.display_name.clone().into(),
            detail: format!(
                "≈ {} · ignored by you",
                network_monitor::format_rate(sample.bytes_per_sec)
            )
            .into(),
            app_key: sample.app_key.clone().into(),
            ignored: true,
        }
    }));
    let status = if !gaming_active {
        "The traffic monitor activates while a game is running.".to_owned()
    } else if entries.is_empty() {
        "No app traffic detected right now — rates are approximate (process IO counters)."
            .to_owned()
    } else {
        format!(
            "{} app(s) with active connections — approximate IO-counter rates. The running game itself is excluded.",
            entries.len()
        )
    };
    ui.set_network_apps(ModelRc::new(VecModel::from(entries)));
    ui.set_network_status(status.into());
}

fn page_subtitle(page: Page) -> &'static str {
    match page {
        Page::Overview => {
            "Live system snapshot from the read-only provider — nothing here is simulated."
        }
        Page::Hardware => "Discovered devices and provider-reported sensor readings.",
        Page::Gaming => "Installed games found on this PC — launch them or add your own folders.",
        Page::Performance => {
            "Frame-time analysis is planned; unsupported metrics stay unsupported."
        }
        Page::CoolingGpu => {
            "Read-only GPU and cooling telemetry. Controls are prohibited in this stage."
        }
        Page::Network => {
            "In-game app traffic is monitored while a game runs. DNS benchmarking is planned; no DNS changes are ever made silently."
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
            "The library is scanned and cached locally. Launching starts the game through Steam or its own executable — TITAN never modifies a running game."
        }
        Page::Network => {
            "Traffic rates are approximate (process IO counters). The monitor only runs while a game is active, and TITAN never changes DNS settings silently."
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
