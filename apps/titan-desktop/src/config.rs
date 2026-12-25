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
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: "en".to_owned(),
            start_minimized: false,
            launch_at_startup: false,
        }
    }
}

impl AppConfig {
    pub fn load() -> Result<Self> {
        Self::load_from(&Self::default_path()?)
    }

    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            let config = Self::default();
            config.save_to(path)?;
            return Ok(config);
        }

        let contents = fs::read_to_string(path)
            .with_context(|| format!("could not read config at {}", path.display()))?;
        let config: Self = toml::from_str(&contents)
            .with_context(|| format!("could not parse config at {}", path.display()))?;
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

    fn default_path() -> Result<PathBuf> {
        #[cfg(target_os = "windows")]
        let base = env::var_os("APPDATA").map(PathBuf::from);

        #[cfg(not(target_os = "windows"))]
        let base = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));

        base.map(|base| base.join("TITAN Control").join("settings.toml"))
            .context("could not determine the per-user configuration directory")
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
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before Unix epoch")
            .as_nanos();
        env::temp_dir()
            .join(format!("titan-config-test-{}-{nonce}", std::process::id()))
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
        };
        config.save_to(&path).expect("config should save");
        assert_eq!(
            AppConfig::load_from(&path).expect("config should load"),
            config
        );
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
