use crate::theme::ThemeId;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AppConfig {
    pub language: String,
    pub start_minimized: bool,
    pub launch_at_startup: bool,
    /// Persisted theme identity (`vice-city` | `cyberpunk` | `tactical`).
    /// Missing key (legacy files) and unknown values fall back to the safe
    /// default in [`AppConfig::load_from`] instead of failing to start.
    pub theme: String,
    /// Persisted telemetry sampling mode: `idle` (10 s), `normal` (3 s) or
    /// `gaming` (1 s). Unknown values fall back to `normal`.
    pub sampling_mode: String,
    /// Opt-in for regional/Iranian DNS benchmark candidates on the Network
    /// page. Off by default; global seed resolvers are always included.
    pub dns_include_candidates: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: "en".to_owned(),
            start_minimized: false,
            launch_at_startup: false,
            theme: ThemeId::default().as_str().to_owned(),
            sampling_mode: "normal".to_owned(),
            dns_include_candidates: false,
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

    /// Sampling mode selector id used by the Settings page:
    /// 0 = idle (10 s), 1 = normal (3 s), 2 = gaming (1 s).
    /// Unknown persisted values resolve to normal (1).
    pub fn sampling_mode_id(&self) -> i32 {
        match self.sampling_mode.as_str() {
            "idle" => 0,
            "gaming" => 2,
            _ => 1,
        }
    }

    /// Sets the sampling mode from the selector id; unknown ids store the
    /// safe default (`normal`) instead of an invalid value.
    pub fn set_sampling_mode_id(&mut self, id: i32) {
        self.sampling_mode = match id {
            0 => "idle",
            2 => "gaming",
            _ => "normal",
        }
        .to_owned();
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
        config.set_sampling_mode_id(config.sampling_mode_id());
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
        // Nanosecond timestamps alone can collide when tests start in the
        // same clock tick (observed flake: two tests sharing one path
        // overwrote each other's config). A process-wide counter keeps
        // every parallel test on its own path.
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
            sampling_mode: "gaming".to_owned(),
            dns_include_candidates: true,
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
    fn sampling_mode_survives_a_save_and_load_round_trip() {
        let path = unique_test_path();
        for (id, name) in [(0, "idle"), (1, "normal"), (2, "gaming")] {
            let mut config = AppConfig::default();
            config.set_sampling_mode_id(id);
            config.save_to(&path).expect("config should save");
            let loaded = AppConfig::load_from(&path).expect("config should load");
            assert_eq!(loaded.sampling_mode_id(), id);
            assert_eq!(loaded.sampling_mode, name);
        }
    }

    #[test]
    fn unknown_persisted_sampling_mode_falls_back_to_normal() {
        let path = unique_test_path();
        fs::create_dir_all(path.parent().expect("test path parent"))
            .expect("create test directory");
        fs::write(&path, "language = \"en\"\nsampling_mode = \"turbo\"\n")
            .expect("write config with unknown sampling mode");
        let config = AppConfig::load_from(&path).expect("unknown mode should fall back");
        assert_eq!(config.sampling_mode_id(), 1);
        assert_eq!(config.sampling_mode, "normal");
    }

    #[test]
    fn dns_candidate_opt_in_survives_a_round_trip() {
        let path = unique_test_path();
        let mut config = AppConfig::default();
        assert!(!config.dns_include_candidates);
        config.dns_include_candidates = true;
        config.save_to(&path).expect("config should save");
        let loaded = AppConfig::load_from(&path).expect("config should load");
        assert!(loaded.dns_include_candidates);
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
