use super::library::GameLibrary;
use super::session::PersistedActiveSessions;
use crate::config::AppConfig;
use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

const LIBRARY_FILENAME: &str = "gaming_library.toml";
const CHECKPOINT_FILENAME: &str = "gaming_sessions_checkpoint.toml";

/// Atomic TOML persistence for user-managed game definitions and active-session
/// restart-recovery checkpoints. Intentionally uses TOML config/state files
/// rather than creating a competing SQLite database.
pub struct GamingStore;

impl GamingStore {
    pub fn default_library_path() -> Result<PathBuf> {
        Ok(AppConfig::default_directory()?.join(LIBRARY_FILENAME))
    }

    pub fn default_checkpoint_path() -> Result<PathBuf> {
        Ok(AppConfig::default_directory()?.join(CHECKPOINT_FILENAME))
    }

    pub fn load_library_from(path: &Path) -> Result<GameLibrary> {
        if !path.exists() {
            let empty = GameLibrary::new();
            Self::save_library_to(path, &empty)?;
            return Ok(empty);
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("could not read game library at {}", path.display()))?;
        let library: GameLibrary = toml::from_str(&raw)
            .with_context(|| format!("could not parse game library at {}", path.display()))?;
        Ok(library)
    }

    pub fn save_library_to(path: &Path, library: &GameLibrary) -> Result<()> {
        write_toml_atomic(path, library, "game library")
    }

    pub fn load_checkpoint_from(path: &Path) -> Result<PersistedActiveSessions> {
        if !path.exists() {
            return Ok(PersistedActiveSessions::default());
        }
        let raw = fs::read_to_string(path)
            .with_context(|| format!("could not read session checkpoint at {}", path.display()))?;
        let checkpoint: PersistedActiveSessions = toml::from_str(&raw)
            .with_context(|| format!("could not parse session checkpoint at {}", path.display()))?;
        Ok(checkpoint)
    }

    pub fn save_checkpoint_to(path: &Path, checkpoint: &PersistedActiveSessions) -> Result<()> {
        write_toml_atomic(path, checkpoint, "session checkpoint")
    }
}

fn write_toml_atomic<T: serde::Serialize>(path: &Path, value: &T, label: &str) -> Result<()> {
    let parent = path
        .parent()
        .with_context(|| format!("{label} path has no parent directory"))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("could not create directory {}", parent.display()))?;
    let serialized =
        toml::to_string_pretty(value).with_context(|| format!("could not serialize {label}"))?;
    let tmp = temporary_path(path);
    fs::write(&tmp, serialized)
        .with_context(|| format!("could not write temporary {label} {}", tmp.display()))?;
    fs::rename(&tmp, path)
        .with_context(|| format!("could not atomically replace {label} at {}", path.display()))?;
    Ok(())
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    PathBuf::from(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gaming::library::{MockPathChecker, NewGameInput};
    use crate::gaming::profiles::GameProfile;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_dir() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir().join(format!("titan-gaming-store-{}-{nonce}", std::process::id()))
    }

    #[test]
    fn round_trips_library_and_checkpoint_via_atomic_toml() {
        let dir = unique_dir();
        let lib_path = dir.join(LIBRARY_FILENAME);
        let cp_path = dir.join(CHECKPOINT_FILENAME);

        let mut lib = GameLibrary::new();
        lib.add_game(
            NewGameInput {
                id: None,
                display_name: "RoundTrip Game".to_owned(),
                primary_executable: PathBuf::from(r"C:\Games\RT\rt.exe"),
                related_executables: vec![],
                launcher_executables: vec![],
                aliases: vec!["RT".to_owned()],
                install_dir: None,
                allow_filename_fallback: false,
                profile: GameProfile::default(),
            },
            &MockPathChecker::default(),
            42,
        )
        .expect("add");

        GamingStore::save_library_to(&lib_path, &lib).expect("save library");
        let loaded = GamingStore::load_library_from(&lib_path).expect("load library");
        assert_eq!(loaded.list_games().len(), 1);
        assert_eq!(loaded.list_games()[0].display_name, "RoundTrip Game");

        let cp = PersistedActiveSessions::default();
        GamingStore::save_checkpoint_to(&cp_path, &cp).expect("save checkpoint");
        let loaded_cp = GamingStore::load_checkpoint_from(&cp_path).expect("load checkpoint");
        assert!(loaded_cp.sessions.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
