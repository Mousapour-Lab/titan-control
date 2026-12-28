use crate::theme::ThemeId;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// User-entered hardware requirements for a standalone (non-Steam) game
/// (ticket 05, R4). Free-text fields are parsed leniently by the
/// recommendation matcher; empty fields mean "unknown".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct ManualGameSpec {
    /// Deduplication key of the game (see `games::Game::dedup_key`).
    pub game_key: String,
    pub cpu: String,
    pub ram_gb: Option<f64>,
    pub gpu: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppConfig {
    pub language: String,
    pub start_minimized: bool,
    pub launch_at_startup: bool,
    /// Persisted theme identity (`vice-city` | `cyberpunk` | `tactical`).
    /// Missing key (legacy files) and unknown values fall back to the safe
    /// default in [`AppConfig::load_from`] instead of failing to start.
    pub theme: String,
    /// User-selected folders scanned for games (ticket 03, R1).
    pub custom_game_folders: Vec<String>,
    /// Executable names ignored by the network monitor (ticket 15, R2).
    pub ignored_network_apps: Vec<String>,
    /// Nuisance-app ids the user turned off (ticket 18, R1). Apps not in
    /// this list are enabled by default.
    pub nuisance_disabled: Vec<String>,
    /// Close nuisance apps automatically during gaming mode without asking
    /// first (ticket 18, R3). Default is manual (confirm first).
    pub gaming_auto_close: bool,
    /// Master switch for gaming-mode nuisance closing (ticket 18).
    pub gaming_mode_enabled: bool,
    /// Never close voice/chat apps (Discord, TeamSpeak, Zoom, …) during
    /// gaming mode (ticket 18, R4). Off by default; when on, every known
    /// communication app is protected.
    pub protect_communication_apps: bool,
    /// Manual hardware requirements for standalone games (ticket 05, R4).
    pub manual_game_specs: Vec<ManualGameSpec>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: "en".to_owned(),
            start_minimized: false,
            launch_at_startup: false,
            theme: ThemeId::default().as_str().to_owned(),
            custom_game_folders: Vec::new(),
            ignored_network_apps: Vec::new(),
            nuisance_disabled: Vec::new(),
            gaming_auto_close: false,
            gaming_mode_enabled: true,
            protect_communication_apps: false,
            manual_game_specs: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn load() -> Result<Self> {
        Self::load_from(&Self::default_path()?)
    }

    /// The effective theme, with fallback applied for unknown values.
    pub fn theme_id(&self) -> ThemeId {
        ThemeId::parse(&self.theme)
    }

    /// Sets the theme from its typed identity (the persisted value is the
    /// canonical `as_str()` form, so aliases never reach the file).
    pub fn set_theme(&mut self, theme: ThemeId) {
        self.theme = theme.as_str().to_owned();
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            let config = Self::default();
            config.save_to(path)?;
            return Ok(config);
        }

        let contents = fs::read_to_string(path)
            .with_context(|| format!("could not read config at {}", path.display()))?;
        let mut config: Self = toml::from_str(&contents)
            .with_context(|| format!("could not parse config at {}", path.display()))?;
        // Normalize the theme: legacy files without the key and unknown
        // values both resolve to a known theme (safe default fallback).
        config.set_theme(config.theme_id());
        config.validate()?;
        Ok(config)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let parent = path
            .parent()
            .context("config path has no parent directory")?;
        fs::create_dir_all(parent)
            .with_context(|| format!("could not create config directory {}", parent.display()))?;

        let contents = toml::to_string_pretty(self).context("could not serialize config")?;
        let temp_path = temporary_path(path);
        fs::write(&temp_path, contents)
            .with_context(|| format!("could not write temporary config {}", temp_path.display()))?;
        fs::rename(&temp_path, path)
            .with_context(|| format!("could not replace config at {}", path.display()))?;
        Ok(())
    }

    /// Per-user application directory:
    /// `%APPDATA%\TITAN Control\` on Windows,
    /// `$XDG_CONFIG_HOME/TITAN Control/` or `$HOME/.config/TITAN Control/` elsewhere.
    /// Settings and logs both live under this directory.
    pub fn default_directory() -> Result<PathBuf> {
        #[cfg(target_os = "windows")]
        let base = env::var_os("APPDATA").map(PathBuf::from);

        #[cfg(not(target_os = "windows"))]
        let base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));

        base.map(|base| base.join("TITAN Control"))
            .context("could not determine the per-user configuration directory")
    }

    pub fn default_path() -> Result<PathBuf> {
        Ok(Self::default_directory()?.join("settings.toml"))
    }

    fn validate(&self) -> Result<()> {
        if self.language.trim().is_empty() {
            bail!("language must not be empty");
        }
        Ok(())
    }
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_test_path() -> PathBuf {
        // The Windows system clock ticks in ~15 ms steps, so the timestamp
        // alone can repeat between parallel tests; the atomic counter keeps
        // every test in its own directory.
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before Unix epoch")
            .as_nanos();
        env::temp_dir()
            .join(format!(
                "titan-config-test-{}-{nonce}-{sequence}",
                std::process::id()
            ))
            .join("settings.toml")
    }

    #[test]
    fn creates_default_config_when_missing() {
        let path = unique_test_path();
        let config = AppConfig::load_from(&path).expect("default config should be created");
        assert_eq!(config, AppConfig::default());
        assert!(path.is_file());
        let _ = fs::remove_dir_all(path.parent().expect("test path parent"));
    }

    #[test]
    fn round_trips_user_settings() {
        let path = unique_test_path();
        let config = AppConfig {
            language: "fa".to_owned(),
            start_minimized: true,
            launch_at_startup: false,
            theme: "tactical".to_owned(),
            custom_game_folders: vec![r"C:\Games".to_owned()],
            ignored_network_apps: vec!["discord.exe".to_owned()],
            nuisance_disabled: vec!["onedrive".to_owned()],
            gaming_auto_close: true,
            gaming_mode_enabled: false,
            protect_communication_apps: true,
            manual_game_specs: vec![ManualGameSpec {
                game_key: "exe:c:\\games\\indie\\indie.exe".to_owned(),
                cpu: "Intel Core i5".to_owned(),
                ram_gb: Some(8.0),
                gpu: "GTX 1060".to_owned(),
            }],
        };
        config.save_to(&path).expect("config should save");
        assert_eq!(
            AppConfig::load_from(&path).expect("config should load"),
            config
        );
        let _ = fs::remove_dir_all(path.parent().expect("test path parent"));
    }

    #[test]
    fn theme_choice_survives_a_save_and_load_round_trip() {
        // Theme persistence across restarts: the exact regression the
        // Settings picker relies on.
        let path = unique_test_path();
        for theme in ThemeId::ALL {
            let mut config = AppConfig::default();
            config.set_theme(theme);
            config.save_to(&path).expect("config should save");
            let loaded = AppConfig::load_from(&path).expect("config should load");
            assert_eq!(loaded.theme_id(), theme);
            assert_eq!(loaded.theme, theme.as_str());
        }
        let _ = fs::remove_dir_all(path.parent().expect("test path parent"));
    }

    #[test]
    fn legacy_config_without_a_theme_key_loads_the_default_theme() {
        let path = unique_test_path();
        fs::create_dir_all(path.parent().expect("test path parent"))
            .expect("create test directory");
        fs::write(&path, "language = \"en\"\n").expect("write legacy config");
        let config = AppConfig::load_from(&path).expect("legacy config should load");
        assert_eq!(config.theme_id(), ThemeId::default());
        let _ = fs::remove_dir_all(path.parent().expect("test path parent"));
    }

    #[test]
    fn unknown_persisted_theme_falls_back_instead_of_failing_to_start() {
        let path = unique_test_path();
        fs::create_dir_all(path.parent().expect("test path parent"))
            .expect("create test directory");
        fs::write(&path, "language = \"en\"\ntheme = \"neon-unicorn\"\n")
            .expect("write config with unknown theme");
        let config = AppConfig::load_from(&path).expect("unknown theme should fall back");
        assert_eq!(config.theme_id(), ThemeId::default());
        assert_eq!(config.theme, ThemeId::default().as_str());
        let _ = fs::remove_dir_all(path.parent().expect("test path parent"));
    }

    #[test]
    fn legacy_config_without_gaming_keys_loads_gaming_defaults() {
        // Files written before tickets 03/15/18 existed must keep loading:
        // new keys fall back to their defaults via `#[serde(default)]`.
        let path = unique_test_path();
        fs::create_dir_all(path.parent().expect("test path parent"))
            .expect("create test directory");
        fs::write(&path, "language = \"en\"\ntheme = \"cyberpunk\"\n")
            .expect("write legacy config");
        let config = AppConfig::load_from(&path).expect("legacy config should load");
        assert_eq!(config.theme_id(), ThemeId::Cyberpunk);
        assert!(config.custom_game_folders.is_empty());
        assert!(config.ignored_network_apps.is_empty());
        assert!(config.nuisance_disabled.is_empty());
        assert!(!config.gaming_auto_close);
        assert!(config.gaming_mode_enabled);
        assert!(!config.protect_communication_apps);
        assert!(config.manual_game_specs.is_empty());
        let _ = fs::remove_dir_all(path.parent().expect("test path parent"));
    }

    #[test]
    fn rejects_empty_language_without_overwriting_the_file() {
        let path = unique_test_path();
        fs::create_dir_all(path.parent().expect("test path parent"))
            .expect("create test directory");
        fs::write(&path, "language = \"\"\n").expect("write invalid config");
        assert!(AppConfig::load_from(&path).is_err());
        let _ = fs::remove_dir_all(path.parent().expect("test path parent"));
    }
}
