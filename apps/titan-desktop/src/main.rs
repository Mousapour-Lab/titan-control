mod config;
mod state;

use anyhow::{Context, Result};
use config::AppConfig;
use slint::ComponentHandle;
use state::{AppEvent, AppState, Page};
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

    info!("desktop shell ready; hardware telemetry is not connected");
    let result = ui.run().context("Slint event loop failed");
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
            "No hardware provider is connected. Sensor values are intentionally not fabricated."
        }
        _ => "This section is reserved for a later milestone and is not implemented yet.",
    }
}
