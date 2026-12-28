#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod games;
mod platform;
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

    // Game library (ticket 03): reuse the cached scan when one exists so a
    // normal start does not walk the registry and every Steam library
    // again; scan fresh on first run and on demand via Rescan.
    let library_cache_path = app_data_file("games-cache.json");
    let (library, library_from_cache) = match library_cache_path
        .as_ref()
        .and_then(|path| games::load_library_cache(path))
    {
        Some(cached) => {
            info!(
                count = cached.len(),
                "game library loaded from cache (no rescan)"
            );
            (cached, true)
        }
        None => {
            let scanned = scan_library(&config.game_folders);
            if let Some(path) = &library_cache_path {
                if let Err(error) = games::save_library_cache(path, &scanned) {
                    warn!(
                        %error,
                        games = scanned.len(),
                        "game library cache could not be saved"
                    );
                }
            }
            info!(count = scanned.len(), "game library scanned");
            (scanned, false)
        }
    };
    let library_state = std::rc::Rc::new(std::cell::RefCell::new(library));

    // Play-session store (ticket 04): load persisted history and close a
    // leftover open session from an unclean previous exit right away.
    let sessions_path = app_data_file("sessions.json");
    let mut session_store = sessions_path
        .as_ref()
        .map(|path| sessions::SessionStore::load(path))
        .unwrap_or_default();
    if session_store.recover_open() {
        info!("recovered an interrupted play session from the previous run");
        if let Some(path) = &sessions_path {
            if let Err(error) = session_store.save(path) {
                warn!(%error, "recovered session store could not be saved");
            }
        }
    }
    let session_runtime = std::rc::Rc::new(std::cell::RefCell::new(GameWatcherState {
        tracker: sessions::SessionTracker::new(),
        store: session_store,
        store_path: sessions_path,
        ticks_since_save: 0,
        gaming_mode_active: false,
    }));

    // Requirements/suggestions state (ticket 05): Steam API cache loaded
    // from disk, manual specs from settings, detected hardware filled in
    // by the telemetry timer, and a background-fetch result slot drained
    // by the game watcher on the UI thread.
    let requirements_cache_path = app_data_file("requirements-cache.json");
    let requirements_state = std::rc::Rc::new(std::cell::RefCell::new(RequirementsState {
        cache: requirements_cache_path
            .as_ref()
            .map(|path| requirements::load_requirements_cache(path))
            .unwrap_or_default(),
        cache_path: requirements_cache_path.clone(),
        manual: config.manual_requirements.clone(),
        expanded: Vec::new(),
        hardware: requirements::DetectedHardware::default(),
        fetch_in_flight: false,
        last_fetch_attempt_unix: 0,
        pending_fetch: Arc::new(std::sync::Mutex::new(None)),
    }));

    let ui = MainWindow::new().context("failed to create Slint window")?;
    ui.set_module_notice("Read-only discovery is active where a platform provider is available; target-PC validation is pending.".into());
    // Apply the persisted theme before the first frame (restart persistence).
    ui.set_theme_id(initial_theme.id());
    ui.set_theme_name(initial_theme.display_name().into());
    ui.set_language_value(config.language.clone().into());
    ui.set_startup_enabled(config.launch_at_startup);
    ui.set_start_minimized_enabled(config.start_minimized);
    ui.set_telemetry_state("Waiting".into());
    refresh_games_model(
        &ui,
        &library_state.borrow(),
        &session_runtime.borrow().store,
        &requirements_state.borrow(),
    );
    kick_requirements_fetch(
        &library_state.borrow(),
        &mut *requirements_state.borrow_mut(),
    );
    ui.set_games_scan_status(
        if library_from_cache {
            format!(
                "Cached library · {} games (Rescan to refresh)",
                library_state.borrow().len()
            )
        } else {
            format!("Scanned · {} games found", library_state.borrow().len())
        }
        .into(),
    );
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
    let theme_requirements = std::rc::Rc::clone(&requirements_state);
    let theme_state = std::rc::Rc::clone(&state);
    ui.on_apply_theme(move |theme_id| {
        let theme = ThemeId::from_id(theme_id);
        theme_state
            .borrow_mut()
            .dispatch(AppEvent::ApplyTheme(theme));
        theme_config.set_theme(theme);
        theme_config.manual_requirements = theme_requirements.borrow().manual.clone();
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
    let startup_requirements = std::rc::Rc::clone(&requirements_state);
    ui.on_set_startup(move |enabled| {
        startup_config.launch_at_startup = enabled;
        startup_config.manual_requirements = startup_requirements.borrow().manual.clone();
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
    let minimized_requirements = std::rc::Rc::clone(&requirements_state);
    ui.on_set_start_minimized(move |enabled| {
        minimized_config.start_minimized = enabled;
        minimized_config.manual_requirements = minimized_requirements.borrow().manual.clone();
        if let Err(error) = minimized_config.save_to(&minimized_config_path) {
            warn!(%error, "start-minimized preference could not be persisted");
        }
        if let Some(ui) = ui_weak.upgrade() {
            ui.set_start_minimized_enabled(enabled);
        }
    });

    // Game library actions (ticket 03). Launching happens only on an
    // explicit click; scanning is cached and refreshed on demand.
    let ui_weak = ui.as_weak();
    let launch_library = std::rc::Rc::clone(&library_state);
    ui.on_launch_game(move |key| {
        let key_string = key.to_string();
        let entry = launch_library
            .borrow()
            .iter()
            .find(|game| game.dedup_key() == key_string)
            .cloned();
        let Some(entry) = entry else {
            warn!(key = %key_string, "launch requested for an unknown game");
            return;
        };
        match platform::launch_game(&entry) {
            Ok(()) => {
                info!(title = %entry.title, "game launch requested");
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_games_scan_status(format!("Launched: {}", entry.title).into());
                }
            }
            Err(error) => {
                warn!(%error, title = %entry.title, "game launch failed");
                if let Some(ui) = ui_weak.upgrade() {
                    ui.set_games_scan_status(format!("Launch failed: {error}").into());
                }
            }
        }
    });

    let ui_weak = ui.as_weak();
    let rescan_library = std::rc::Rc::clone(&library_state);
    let rescan_runtime = std::rc::Rc::clone(&session_runtime);
    let rescan_requirements = std::rc::Rc::clone(&requirements_state);
    let rescan_cache_path = library_cache_path.clone();
    let rescan_folders = config.game_folders.clone();
    ui.on_rescan_games(move || {
        let scanned = scan_library(&rescan_folders);
        let count = scanned.len();
        if let Some(path) = &rescan_cache_path {
            if let Err(error) = games::save_library_cache(path, &scanned) {
                warn!(%error, "game library cache could not be saved after rescan");
            }
        }
        *rescan_library.borrow_mut() = scanned;
        info!(count, "game library rescanned");
        if let Some(ui) = ui_weak.upgrade() {
            refresh_games_model(
                &ui,
                &rescan_library.borrow(),
                &rescan_runtime.borrow().store,
                &rescan_requirements.borrow(),
            );
            kick_requirements_fetch(
                &rescan_library.borrow(),
                &mut *rescan_requirements.borrow_mut(),
            );
            ui.set_games_scan_status(format!("{count} games found · just scanned").into());
        }
    });

    let ui_weak = ui.as_weak();
    let folder_library = std::rc::Rc::clone(&library_state);
    let folder_runtime = std::rc::Rc::clone(&session_runtime);
    let folder_requirements = std::rc::Rc::clone(&requirements_state);
    let folder_cache_path = library_cache_path.clone();
    let mut folder_config = config.clone();
    let folder_config_path = config_path.clone();
    ui.on_add_game_folder(move |path| {
        let trimmed = path.trim().to_owned();
        if trimmed.is_empty() {
            return;
        }
        if !folder_config
            .game_folders
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(&trimmed))
        {
            folder_config.game_folders.push(trimmed.clone());
            folder_config.manual_requirements = folder_requirements.borrow().manual.clone();
            if let Err(error) = folder_config.save_to(&folder_config_path) {
                warn!(%error, "game folder preference could not be persisted");
            }
        }
        let mut merged = folder_library.borrow().clone();
        merged.extend(platform::scan_user_folder_games(std::slice::from_ref(
            &trimmed,
        )));
        let mut merged = games::dedupe_games(merged);
        games::sort_games(&mut merged);
        let count = merged.len();
        if let Some(cache_path) = &folder_cache_path {
            if let Err(error) = games::save_library_cache(cache_path, &merged) {
                warn!(%error, "game library cache could not be saved after folder add");
            }
        }
        *folder_library.borrow_mut() = merged;
        info!(folder = %trimmed, count, "game folder added and library updated");
        if let Some(ui) = ui_weak.upgrade() {
            refresh_games_model(
                &ui,
                &folder_library.borrow(),
                &folder_runtime.borrow().store,
                &folder_requirements.borrow(),
            );
            kick_requirements_fetch(
                &folder_library.borrow(),
                &mut *folder_requirements.borrow_mut(),
            );
            ui.set_games_scan_status(format!("{count} games in library").into());
        }
    });
    // Requirement detail expansion + manual specs (ticket 05). Expansion
    // state lives here and is mirrored into the `expanded-games` model.
    let toggle_ui_weak = ui.as_weak();
    let toggle_requirements = std::rc::Rc::clone(&requirements_state);
    ui.on_toggle_game_details(move |key, currently_expanded| {
        let key = key.to_string();
        let expanded_now = {
            let mut req = toggle_requirements.borrow_mut();
            if currently_expanded {
                req.expanded.retain(|existing| existing != &key);
            } else if !req.expanded.contains(&key) {
                req.expanded.push(key.clone());
            }
            req.expanded
                .iter()
                .map(|entry| slint::SharedString::from(entry.as_str()))
                .collect::<Vec<_>>()
        };
        if let Some(ui) = toggle_ui_weak.upgrade() {
            ui.set_expanded_games(slint::ModelRc::new(slint::VecModel::from(expanded_now)));
        }
    });

    let save_ui_weak = ui.as_weak();
    let save_library = std::rc::Rc::clone(&library_state);
    let save_runtime = std::rc::Rc::clone(&session_runtime);
    let save_requirements = std::rc::Rc::clone(&requirements_state);
    let save_config_path = config_path.clone();
    ui.on_save_manual_requirements(move |key, min_ram, min_vram, rec_ram, rec_vram| {
        let key = key.to_string();
        let fields = [
            ("Min RAM", min_ram.as_ref()),
            ("Min VRAM", min_vram.as_ref()),
            ("Rec RAM", rec_ram.as_ref()),
            ("Rec VRAM", rec_vram.as_ref()),
        ];
        let mut parsed = [None, None, None, None];
        for (index, (label, text)) in fields.iter().enumerate() {
            match parse_gb_input(text) {
                Ok(value) => parsed[index] = value,
                Err(()) => {
                    if let Some(ui) = save_ui_weak.upgrade() {
                        ui.set_manual_specs_status(
                            format!("{label}: use a number like 8 or 16 (GB), or leave empty.")
                                .into(),
                        );
                    }
                    return;
                }
            }
        }
        let entry = requirements::ManualRequirements {
            minimum: requirements::SpecTier {
                ram_gb: parsed[0],
                vram_gb: parsed[1],
                ..requirements::SpecTier::default()
            },
            recommended: requirements::SpecTier {
                ram_gb: parsed[2],
                vram_gb: parsed[3],
                ..requirements::SpecTier::default()
            },
        };
        let manual_snapshot = {
            let mut req = save_requirements.borrow_mut();
            if entry.is_empty() {
                req.manual.remove(&key);
            } else {
                req.manual.insert(key.clone(), entry);
            }
            req.manual.clone()
        };
        persist_manual_requirements(&save_config_path, &manual_snapshot);
        if let Some(ui) = save_ui_weak.upgrade() {
            ui.set_manual_specs_status("Specs saved — suggestion updated.".into());
            refresh_games_model(
                &ui,
                &save_library.borrow(),
                &save_runtime.borrow().store,
                &save_requirements.borrow(),
            );
        }
    });

    // `config` itself is consumed by the clones above.
    let _ = &mut config;

    let (latest_snapshot, worker) = SamplingWorker::start(SamplingMode::Normal)
        .context("failed to start bounded telemetry worker")?;
    let ui_weak = ui.as_weak();
    let hw_requirements_state = std::rc::Rc::clone(&requirements_state);
    let hw_library = std::rc::Rc::clone(&library_state);
    let hw_session_runtime = std::rc::Rc::clone(&session_runtime);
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
                let detected = detect_hardware(snapshot.as_ref());
                let hardware_changed = {
                    let mut req = hw_requirements_state.borrow_mut();
                    let changed = req.hardware != detected;
                    req.hardware = detected;
                    changed
                };
                if hardware_changed {
                    if let Some(ui) = ui_weak.upgrade() {
                        refresh_games_model(
                            &ui,
                            &hw_library.borrow(),
                            &hw_session_runtime.borrow().store,
                            &hw_requirements_state.borrow(),
                        );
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

    // Game watcher (ticket 04): polls the process list, tracks sessions
    // and switches the sampler between Normal and Gaming mode. It owns
    // the sampling worker so mode changes ride the same bounded control
    // channel that startup already uses.
    let watcher_ui_weak = ui.as_weak();
    let watcher_library = std::rc::Rc::clone(&library_state);
    let watcher_runtime = std::rc::Rc::clone(&session_runtime);
    let watcher_requirements = std::rc::Rc::clone(&requirements_state);
    let watcher_timer = Timer::default();
    watcher_timer.start(TimerMode::Repeated, Duration::from_secs(2), move || {
        let now_unix = unix_now();
        let matched = {
            let infos: Vec<sessions::ProcessSnapshotInfo> = platform::list_processes()
                .iter()
                .map(|proc_| sessions::ProcessSnapshotInfo {
                    exe_name_lower: proc_.exe_name.to_lowercase(),
                    exe_path_key: proc_.exe_path.as_deref().map(games::normalize_path_key),
                })
                .collect();
            let library = watcher_library.borrow();
            sessions::match_running_game(&infos, &library)
        };
        let outcome = watcher_runtime
            .borrow_mut()
            .tick(matched, now_unix, &worker);
        // Drain background Steam requirements fetches (ticket 05): the
        // fetch thread only hands results over; cache merge + model
        // refresh happen here on the UI thread.
        let fetched = {
            let mut req = watcher_requirements.borrow_mut();
            let taken = req
                .pending_fetch
                .lock()
                .ok()
                .and_then(|mut slot| slot.take());
            match taken {
                Some(entries) => {
                    req.fetch_in_flight = false;
                    for (appid_key, cached) in entries {
                        req.cache.insert(appid_key, cached);
                    }
                    let cache_path = req.cache_path.clone();
                    if let Some(path) = &cache_path {
                        if let Err(error) = requirements::save_requirements_cache(path, &req.cache)
                        {
                            warn!(%error, "requirements cache could not be saved");
                        }
                    }
                    true
                }
                None => false,
            }
        };
        {
            let library = watcher_library.borrow();
            let mut req = watcher_requirements.borrow_mut();
            kick_requirements_fetch(&library, &mut req);
        }
        if let Some(ui) = watcher_ui_weak.upgrade() {
            let meta_dirty = outcome.meta_dirty || fetched;
            ui.set_now_playing(outcome.now_playing.into());
            if meta_dirty {
                let library = watcher_library.borrow();
                let runtime = watcher_runtime.borrow();
                let req = watcher_requirements.borrow();
                refresh_games_model(&ui, &library, &runtime.store, &req);
            }
        }
    });

    info!(
        sampling_interval_seconds = SamplingMode::Normal.interval().as_secs(),
        "desktop shell and read-only telemetry pipeline ready"
    );
    let result = ui.run().context("Slint event loop failed");
    timer.stop();
    watcher_timer.stop();
    // Close any in-progress session cleanly so it is not mistaken for a
    // crash on the next start.
    session_runtime
        .borrow_mut()
        .finish_active_session(unix_now());
    // Dropping the watcher timer drops its closure and the sampling worker.
    drop(watcher_timer);
    info!("application event loop ended");
    result
}

/// File inside the per-user app directory (next to `settings.toml`):
/// library cache, play-session history and requirement cache live here.
/// `None` when the platform has no per-user directory — persistence is
/// then skipped and features degrade to in-memory only.
fn app_data_file(name: &str) -> Option<std::path::PathBuf> {
    AppConfig::default_directory()
        .ok()
        .map(|dir| dir.join(name))
}

/// Runs a full library scan across all sources (ticket 03 R1), then
/// de-duplicates and sorts it.
fn scan_library(folders: &[String]) -> Vec<games::GameEntry> {
    let mut found = Vec::new();
    found.extend(platform::scan_steam_games());
    found.extend(platform::scan_uninstall_games());
    found.extend(platform::scan_start_menu_games());
    found.extend(platform::scan_user_folder_games(folders));
    let mut deduped = games::dedupe_games(found);
    games::sort_games(&mut deduped);
    deduped
}

/// Rebuilds the Gaming page model from the library. Play-time meta and
/// hardware suggestions stay empty until tickets 04/05 fill them — the
/// row renders empty strings as gaps, never as fabricated values.
fn refresh_games_model(
    ui: &MainWindow,
    library: &[games::GameEntry],
    store: &sessions::SessionStore,
    req: &RequirementsState,
) {
    fn gb_prefill(value: Option<f64>) -> String {
        match value {
            Some(value) if value.fract() == 0.0 => format!("{}", value as i64),
            Some(value) => format!("{value}"),
            None => String::new(),
        }
    }
    let rows: Vec<GameRow> = library
        .iter()
        .map(|game| {
            let key = game.dedup_key();
            let cached = match &game.kind {
                games::GameKind::Steam { appid } => req.cache.get(&appid.to_string()),
                _ => None,
            };
            let manual_entry = req.manual.get(&key);
            let report =
                requirements::suggestion_for_game(game, cached, manual_entry, &req.hardware);
            let (suggestion, suggestion_kind, reasons) = match &report {
                Some(report) => (
                    report.level.headline().to_owned(),
                    report.level.row_kind(),
                    report.reasons.join("\n"),
                ),
                None => (String::new(), 0, String::new()),
            };
            let (min_ram, min_vram, rec_ram, rec_vram) = match manual_entry {
                Some(entry) => (
                    gb_prefill(entry.minimum.ram_gb),
                    gb_prefill(entry.minimum.vram_gb),
                    gb_prefill(entry.recommended.ram_gb),
                    gb_prefill(entry.recommended.vram_gb),
                ),
                None => (String::new(), String::new(), String::new(), String::new()),
            };
            GameRow {
                key: key.into(),
                title: game.title.clone().into(),
                source_label: game.source.label().into(),
                meta: game_meta(store, game).into(),
                suggestion: suggestion.into(),
                suggestion_kind,
                suggestion_reasons: reasons.into(),
                manual: !matches!(game.kind, games::GameKind::Steam { .. }),
                manual_min_ram: min_ram.into(),
                manual_min_vram: min_vram.into(),
                manual_rec_ram: rec_ram.into(),
                manual_rec_vram: rec_vram.into(),
            }
        })
        .collect();
    ui.set_games(slint::ModelRc::new(slint::VecModel::from(rows)));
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

/// Outcome of one game-watcher tick, for UI updates.
struct WatchOutcome {
    now_playing: String,
    meta_dirty: bool,
}

/// Mutable watcher state (ticket 04): tracker + persisted store. Lives in
/// an `Rc<RefCell<..>>` shared by the watcher timer and the library
/// callbacks (single GUI thread, like the rest of the shell).
struct GameWatcherState {
    tracker: sessions::SessionTracker,
    store: sessions::SessionStore,
    store_path: Option<std::path::PathBuf>,
    ticks_since_save: u32,
    gaming_mode_active: bool,
}

impl GameWatcherState {
    fn save_store(&self) {
        if let Some(path) = &self.store_path {
            if let Err(error) = self.store.save(path) {
                warn!(%error, "play-session store could not be saved");
            }
        }
    }

    /// Applies one process observation: mirrors tracker transitions into
    /// the store, heartbeats (with periodic saves) while playing, and
    /// switches the sampling mode (ticket 04 R5).
    fn tick(
        &mut self,
        matched: Option<sessions::RunningGame>,
        now_unix: i64,
        worker: &SamplingWorker,
    ) -> WatchOutcome {
        let events = self.tracker.observe(matched, now_unix);
        let mut meta_dirty = false;
        for event in &events {
            match event {
                sessions::SessionEvent::Started(started) => {
                    self.store.begin(sessions::SessionRecord::new_open(
                        started.key.clone(),
                        started.title.clone(),
                        started.started_at_unix,
                    ));
                    meta_dirty = true;
                }
                sessions::SessionEvent::Ended(_) => {
                    self.store.finish_open(now_unix);
                    meta_dirty = true;
                }
            }
        }

        if self.tracker.is_active() {
            self.store.heartbeat(now_unix);
            self.ticks_since_save += 1;
            if self.ticks_since_save >= 15 {
                self.save_store();
                self.ticks_since_save = 0;
            }
        }
        if !events.is_empty() {
            self.save_store();
        }

        let gaming_active = self.tracker.is_active();
        if gaming_active != self.gaming_mode_active {
            let mode = if gaming_active {
                SamplingMode::Gaming
            } else {
                SamplingMode::Normal
            };
            if let Err(error) = worker.set_mode(mode) {
                warn!(%error, ?mode, "sampling mode change could not be queued");
            } else {
                info!(?mode, "sampling mode switched by game watcher");
            }
            self.gaming_mode_active = gaming_active;
        }

        let now_playing = self
            .tracker
            .active()
            .map(|active| {
                format!(
                    "Now playing: {} · {} elapsed",
                    active.title,
                    format_duration(now_unix - active.started_at_unix)
                )
            })
            .unwrap_or_default();

        WatchOutcome {
            now_playing,
            meta_dirty,
        }
    }

    /// Clean shutdown: close the open session at `now_unix` (so it is not
    /// later recovered as crashed) and persist.
    fn finish_active_session(&mut self, now_unix: i64) {
        let events = self.tracker.observe(None, now_unix);
        for event in &events {
            if let sessions::SessionEvent::Ended(_) = event {
                self.store.finish_open(now_unix);
                self.save_store();
            }
        }
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Compact played-time label: `2h 05m`, `45m`, or `30s`.
fn format_duration(secs: i64) -> String {
    let secs = secs.max(0);
    if secs >= 3600 {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Formats a unix timestamp as UTC `YYYY-MM-DD HH:MM` (no chrono
/// dependency; civil-from-days algorithm).
fn format_unix_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let day_seconds = secs.rem_euclid(86_400);
    let (hour, minute) = (day_seconds / 3600, (day_seconds % 3600) / 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

/// Per-game library meta line from the session store (ticket 04 R4).
/// Empty when the game has no recorded sessions — never fabricated.
fn game_meta(store: &sessions::SessionStore, game: &games::GameEntry) -> String {
    let key = game.dedup_key();
    let total = store.total_secs_for(&key);
    match store.last_for(&key) {
        Some(last) => format!(
            "Total {} · Last session {} ending {}",
            format_duration(total),
            format_duration(last.duration_secs().unwrap_or(0)),
            format_unix_utc(last.effective_end_unix())
        ),
        None if total > 0 => format!("Total {}", format_duration(total)),
        None => String::new(),
    }
}

/// Requirements/suggestion runtime state (ticket 05). Owned behind an
/// `Rc<RefCell<..>>` like the session watcher state; the background fetch
/// thread only fills `pending_fetch`, the UI thread drains it.
struct RequirementsState {
    cache: std::collections::BTreeMap<String, requirements::CachedRequirements>,
    cache_path: Option<std::path::PathBuf>,
    manual: std::collections::BTreeMap<String, requirements::ManualRequirements>,
    expanded: Vec<String>,
    hardware: requirements::DetectedHardware,
    fetch_in_flight: bool,
    last_fetch_attempt_unix: i64,
    pending_fetch: Arc<std::sync::Mutex<Option<Vec<(String, requirements::CachedRequirements)>>>>,
}

/// Starts a background fetch for Steam games without cached requirements
/// (ticket 05 R1). No-op while a fetch is in flight or within an hour of
/// the last attempt, so being offline never turns into a retry storm.
/// All network failures simply leave the cache untouched.
fn kick_requirements_fetch(library: &[games::GameEntry], state: &mut RequirementsState) {
    if state.fetch_in_flight {
        return;
    }
    let now_unix = unix_now();
    if state.last_fetch_attempt_unix > 0 && now_unix - state.last_fetch_attempt_unix < 3600 {
        return;
    }
    let missing: Vec<u32> = library
        .iter()
        .filter_map(|game| match &game.kind {
            games::GameKind::Steam { appid } => Some(*appid),
            _ => None,
        })
        .filter(|appid| !state.cache.contains_key(&appid.to_string()))
        .collect();
    if missing.is_empty() {
        return;
    }
    state.fetch_in_flight = true;
    state.last_fetch_attempt_unix = now_unix;
    let pending = Arc::clone(&state.pending_fetch);
    std::thread::spawn(move || {
        let mut fetched = Vec::new();
        for appid in missing {
            let Some(url) = requirements::steam_store_api_url(appid) else {
                continue;
            };
            let Some(text) = platform::fetch_text_https(&url, 5000) else {
                continue;
            };
            if let Some((minimum_html, recommended_html)) =
                requirements::steam_store_requirements(&text, appid)
            {
                fetched.push((
                    appid.to_string(),
                    requirements::CachedRequirements {
                        fetched_at_unix: unix_now(),
                        minimum_html,
                        recommended_html,
                    },
                ));
            }
        }
        if let Ok(mut slot) = pending.lock() {
            *slot = Some(fetched);
        }
    });
}

/// Reduces a telemetry snapshot to the hardware numbers the suggestion
/// engine can compare (ticket 05 R3). Byte counts become GiB; anything
/// the provider did not report stays `None` (→ Unknown, never guessed).
fn detect_hardware(snapshot: &TelemetrySnapshot) -> requirements::DetectedHardware {
    let device_name = |class: DeviceClass| {
        snapshot
            .devices
            .iter()
            .find(|device| device.class == class)
            .map(|device| device.name.clone())
            .unwrap_or_default()
    };
    let gib = |reading: Option<&SensorReading>| {
        reading
            .and_then(|reading| reading.value)
            .filter(|bytes| bytes.is_finite() && *bytes > 0.0)
            .map(|bytes| bytes / 1_073_741_824.0)
    };
    let vram_total = snapshot.readings.iter().find(|reading| {
        reading.device_id.starts_with("gpu:") && reading.display_name == "GPU memory total"
    });
    requirements::DetectedHardware {
        cpu_name: device_name(DeviceClass::Cpu),
        gpu_name: device_name(DeviceClass::Gpu),
        ram_gb: gib(snapshot.reading("memory.physical_total")),
        vram_gb: gib(vram_total),
    }
}

/// Parses one manual-spec input ("8", "16 GB", "1.5", "1,5") into GB.
/// Empty input is `Ok(None)` (field unset); junk is `Err(())`.
fn parse_gb_input(text: &str) -> Result<Option<f64>, ()> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let without_unit = trimmed
        .strip_suffix("GB")
        .or_else(|| trimmed.strip_suffix("gb"))
        .or_else(|| trimmed.strip_suffix("Gb"))
        .unwrap_or(trimmed)
        .trim();
    let normalized = without_unit.replace(',', ".");
    match normalized.parse::<f64>() {
        Ok(value) if value.is_finite() && value > 0.0 => Ok(Some(value)),
        _ => Err(()),
    }
}

/// Persists the manual-requirements map into settings.toml (load-modify-
/// save so unrelated preferences written by other callbacks survive).
fn persist_manual_requirements(
    path: &std::path::Path,
    manual: &std::collections::BTreeMap<String, requirements::ManualRequirements>,
) {
    match AppConfig::load_from(path) {
        Ok(mut config) => {
            config.manual_requirements = manual.clone();
            if let Err(error) = config.save_to(path) {
                warn!(%error, "manual game specs could not be persisted");
            }
        }
        Err(error) => {
            warn!(%error, "settings could not be loaded to persist manual game specs");
        }
    }
}

fn page_subtitle(page: Page) -> &'static str {
    match page {
        Page::Overview => {
            "Live system snapshot from the read-only provider — nothing here is simulated."
        }
        Page::Hardware => "Discovered devices and provider-reported sensor readings.",
        Page::Gaming => {
            "Installed games with play-time. Sessions are recorded only while TITAN runs; launch runs only on click."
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
            "The library is cached locally after each scan; Rescan refreshes it explicitly. Steam games launch through the Steam client."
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
    fn duration_labels_are_compact_and_zero_safe() {
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(45), "45s");
        assert_eq!(format_duration(60), "1m");
        assert_eq!(format_duration(45 * 60), "45m");
        assert_eq!(format_duration(3600), "1h 00m");
        assert_eq!(format_duration(3725), "1h 02m");
        assert_eq!(format_duration(-90), "0s");
    }

    #[test]
    fn unix_timestamps_format_as_utc() {
        assert_eq!(format_unix_utc(0), "1970-01-01 00:00");
        assert_eq!(format_unix_utc(1_735_689_600), "2025-01-01 00:00");
        assert_eq!(
            format_unix_utc(1_735_689_600 + 86_400 + 3_660),
            "2025-01-02 01:01"
        );
        assert_eq!(format_unix_utc(1_735_689_600 - 60), "2024-12-31 23:59");
    }

    #[test]
    fn gb_input_parses_numbers_and_rejects_junk() {
        assert_eq!(parse_gb_input(""), Ok(None));
        assert_eq!(parse_gb_input("   "), Ok(None));
        assert_eq!(parse_gb_input("8"), Ok(Some(8.0)));
        assert_eq!(parse_gb_input("16 GB"), Ok(Some(16.0)));
        assert_eq!(parse_gb_input("1.5gb"), Ok(Some(1.5)));
        assert_eq!(parse_gb_input("1,5"), Ok(Some(1.5)));
        assert_eq!(parse_gb_input("abc"), Err(()));
        assert_eq!(parse_gb_input("-4"), Err(()));
        assert_eq!(parse_gb_input("0"), Err(()));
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
