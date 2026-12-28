//! Small persistence helpers shared by the game library, play sessions,
//! Steam requirement cache, manual specs and gaming-mode stores.
//!
//! Format policy: local stores are TOML (the `toml` crate is already a
//! direct dependency), written atomically through a sibling temp file so a
//! crash mid-write cannot leave a half-written store behind. Reads are
//! best-effort: a missing or corrupt store yields `None` and the caller
//! falls back to a safe default instead of failing to start.

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// A file named `name` inside the per-user TITAN Control directory
/// (`%APPDATA%\TITAN Control\` on Windows).
pub fn app_data_file(name: &str) -> Option<PathBuf> {
    crate::config::AppConfig::default_directory()
        .ok()
        .map(|dir| dir.join(name))
}

/// Seconds since the Unix epoch (negative before it; never in practice).
pub fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Loads a TOML store, returning `None` when the file is missing or does
/// not parse. Corruption must never crash the shell.
pub fn load_toml<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let contents = fs::read_to_string(path).ok()?;
    toml::from_str(&contents).ok()
}

/// Saves `value` as TOML next to `path` via a temp sibling + rename.
pub fn save_toml_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "store path has no parent directory".to_owned())?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
    let contents =
        toml::to_string_pretty(value).map_err(|e| format!("could not serialize store: {e}"))?;
    let mut temp_name = path.as_os_str().to_owned();
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp_path = PathBuf::from(temp_name);
    fs::write(&temp_path, contents).map_err(|e| format!("could not write temporary store: {e}"))?;
    fs::rename(&temp_path, path).map_err(|e| {
        let _ = fs::remove_file(&temp_path);
        format!("could not replace store {}: {e}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Serialize, Deserialize, PartialEq)]
    struct Sample {
        name: String,
        values: Vec<i64>,
    }

    fn unique_dir() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("titan-store-test-{}-{nonce}", std::process::id()))
    }

    #[test]
    fn toml_store_round_trips() {
        let dir = unique_dir();
        let path = dir.join("sample.toml");
        let value = Sample {
            name: "alpha".to_owned(),
            values: vec![1, 2, 3],
        };
        save_toml_atomic(&path, &value).expect("store saves");
        let loaded: Sample = load_toml(&path).expect("store loads");
        assert_eq!(loaded, value);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_corrupt_store_loads_as_none() {
        let dir = unique_dir();
        let path = dir.join("missing.toml");
        assert!(load_toml::<Sample>(&path).is_none());
        fs::create_dir_all(&dir).expect("create dir");
        fs::write(&path, "this is = not valid toml ][[").expect("write corrupt store");
        assert!(load_toml::<Sample>(&path).is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
