use super::process::extract_executable_name;
use super::profiles::GameProfile;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallationStatus {
    Installed,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameDefinition {
    pub id: String,
    pub display_name: String,
    pub primary_executable: PathBuf,
    #[serde(default)]
    pub related_executables: Vec<PathBuf>,
    #[serde(default)]
    pub launcher_executables: Vec<PathBuf>,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub install_dir: Option<PathBuf>,
    #[serde(default)]
    pub allow_filename_fallback: bool,
    pub installation_status: InstallationStatus,
    #[serde(default)]
    pub profile: GameProfile,
    pub created_at_unix_secs: u64,
    pub updated_at_unix_secs: u64,
}

#[derive(Debug, Clone)]
pub struct NewGameInput {
    pub id: Option<String>,
    pub display_name: String,
    pub primary_executable: PathBuf,
    pub related_executables: Vec<PathBuf>,
    pub launcher_executables: Vec<PathBuf>,
    pub aliases: Vec<String>,
    pub install_dir: Option<PathBuf>,
    pub allow_filename_fallback: bool,
    pub profile: GameProfile,
}

#[derive(Debug, Clone, Default)]
pub struct GameEditPatch {
    pub display_name: Option<String>,
    pub primary_executable: Option<PathBuf>,
    pub related_executables: Option<Vec<PathBuf>>,
    pub launcher_executables: Option<Vec<PathBuf>>,
    pub aliases: Option<Vec<String>>,
    pub install_dir: Option<Option<PathBuf>>,
    pub allow_filename_fallback: Option<bool>,
    pub profile: Option<GameProfile>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LibraryError {
    EmptyDisplayName,
    EmptyExecutablePath,
    DuplicateId(String),
    DuplicatePrimaryExecutable(String),
    ConflictingLauncherExecutable(String),
    NotFound(String),
    InvalidProfile(String),
}

impl std::fmt::Display for LibraryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EmptyDisplayName => write!(f, "game display_name must not be empty"),
            Self::EmptyExecutablePath => write!(f, "primary_executable path must not be empty"),
            Self::DuplicateId(id) => write!(f, "game id '{id}' already exists"),
            Self::DuplicatePrimaryExecutable(p) => {
                write!(f, "another game already owns primary executable '{p}'")
            }
            Self::ConflictingLauncherExecutable(p) => {
                write!(
                    f,
                    "executable '{p}' cannot be both a game and launcher binary"
                )
            }
            Self::NotFound(id) => write!(f, "game '{id}' was not found"),
            Self::InvalidProfile(msg) => write!(f, "invalid game profile: {msg}"),
        }
    }
}

impl std::error::Error for LibraryError {}

/// Abstraction for checking whether an executable path exists on disk.
pub trait PathChecker: Send + Sync {
    fn file_exists(&self, path: &Path) -> bool;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct StdPathChecker;

impl PathChecker for StdPathChecker {
    fn file_exists(&self, path: &Path) -> bool {
        path.is_file()
    }
}

/// Normalizes a file path for deterministic, case-insensitive comparison.
/// Strips Windows `\\?\` extended-length prefixes and unifies separators.
pub fn normalize_executable_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    let stripped = if let Some(rest) = trimmed.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = trimmed.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        trimmed.to_owned()
    };

    let unified = stripped.replace('\\', "/");
    let has_unc_prefix = unified.starts_with("//");
    let mut collapsed = String::with_capacity(unified.len());
    let mut prev_slash = false;
    for (idx, ch) in unified.chars().enumerate() {
        if ch == '/' {
            if has_unc_prefix && idx < 2 {
                collapsed.push('/');
            } else if !prev_slash {
                collapsed.push('/');
            }
            prev_slash = true;
        } else {
            prev_slash = false;
            collapsed.push(ch);
        }
    }

    while collapsed.len() > 1 && collapsed.ends_with('/') {
        collapsed.pop();
    }
    collapsed.to_lowercase()
}

pub fn normalize_executable_name(path: &Path) -> Option<String> {
    extract_executable_name(path).map(|name| name.to_lowercase())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GameLibrary {
    pub schema_version: u32,
    pub games: Vec<GameDefinition>,
}

impl GameLibrary {
    pub fn new() -> Self {
        Self {
            schema_version: 1,
            games: Vec::new(),
        }
    }

    pub fn add_game(
        &mut self,
        input: NewGameInput,
        checker: &dyn PathChecker,
        now_unix_secs: u64,
    ) -> Result<GameDefinition, LibraryError> {
        let display_name = input.display_name.trim().to_owned();
        if display_name.is_empty() {
            return Err(LibraryError::EmptyDisplayName);
        }
        let norm_primary = normalize_executable_path(&input.primary_executable);
        if norm_primary.is_empty() {
            return Err(LibraryError::EmptyExecutablePath);
        }
        input
            .profile
            .validate()
            .map_err(LibraryError::InvalidProfile)?;

        let id = match input.id {
            Some(custom) if !custom.trim().is_empty() => custom.trim().to_owned(),
            _ => self.generate_unique_id(&display_name),
        };
        if self.games.iter().any(|g| g.id == id) {
            return Err(LibraryError::DuplicateId(id));
        }
        if self
            .games
            .iter()
            .any(|g| normalize_executable_path(&g.primary_executable) == norm_primary)
        {
            return Err(LibraryError::DuplicatePrimaryExecutable(norm_primary));
        }

        let related_executables = dedupe_paths(input.related_executables);
        let launcher_executables = dedupe_paths(input.launcher_executables);
        validate_no_launcher_conflict(
            &input.primary_executable,
            &related_executables,
            &launcher_executables,
        )?;

        let installation_status =
            evaluate_install_status(&input.primary_executable, &related_executables, checker);

        let def = GameDefinition {
            id,
            display_name,
            primary_executable: input.primary_executable,
            related_executables,
            launcher_executables,
            aliases: dedupe_strings(input.aliases),
            install_dir: input.install_dir,
            allow_filename_fallback: input.allow_filename_fallback,
            installation_status,
            profile: input.profile,
            created_at_unix_secs: now_unix_secs,
            updated_at_unix_secs: now_unix_secs,
        };
        self.games.push(def.clone());
        Ok(def)
    }

    pub fn edit_game(
        &mut self,
        id: &str,
        patch: GameEditPatch,
        checker: &dyn PathChecker,
        now_unix_secs: u64,
    ) -> Result<GameDefinition, LibraryError> {
        let index = self
            .games
            .iter()
            .position(|g| g.id == id)
            .ok_or_else(|| LibraryError::NotFound(id.to_owned()))?;

        let mut candidate = self.games[index].clone();

        if let Some(name) = patch.display_name {
            let trimmed = name.trim().to_owned();
            if trimmed.is_empty() {
                return Err(LibraryError::EmptyDisplayName);
            }
            candidate.display_name = trimmed;
        }
        if let Some(primary) = patch.primary_executable {
            let norm = normalize_executable_path(&primary);
            if norm.is_empty() {
                return Err(LibraryError::EmptyExecutablePath);
            }
            if self.games.iter().enumerate().any(|(i, g)| {
                i != index && normalize_executable_path(&g.primary_executable) == norm
            }) {
                return Err(LibraryError::DuplicatePrimaryExecutable(norm));
            }
            candidate.primary_executable = primary;
        }
        if let Some(related) = patch.related_executables {
            candidate.related_executables = dedupe_paths(related);
        }
        if let Some(launchers) = patch.launcher_executables {
            candidate.launcher_executables = dedupe_paths(launchers);
        }
        if let Some(aliases) = patch.aliases {
            candidate.aliases = dedupe_strings(aliases);
        }
        if let Some(install_dir) = patch.install_dir {
            candidate.install_dir = install_dir;
        }
        if let Some(fallback) = patch.allow_filename_fallback {
            candidate.allow_filename_fallback = fallback;
        }
        if let Some(profile) = patch.profile {
            profile.validate().map_err(LibraryError::InvalidProfile)?;
            candidate.profile = profile;
        }

        validate_no_launcher_conflict(
            &candidate.primary_executable,
            &candidate.related_executables,
            &candidate.launcher_executables,
        )?;

        candidate.installation_status = evaluate_install_status(
            &candidate.primary_executable,
            &candidate.related_executables,
            checker,
        );
        candidate.updated_at_unix_secs = now_unix_secs;
        self.games[index] = candidate.clone();
        Ok(candidate)
    }

    pub fn remove_game(&mut self, id: &str) -> Result<GameDefinition, LibraryError> {
        let index = self
            .games
            .iter()
            .position(|g| g.id == id)
            .ok_or_else(|| LibraryError::NotFound(id.to_owned()))?;
        Ok(self.games.remove(index))
    }

    pub fn get_game(&self, id: &str) -> Option<&GameDefinition> {
        self.games.iter().find(|g| g.id == id)
    }

    pub fn list_games(&self) -> &[GameDefinition] {
        &self.games
    }

    pub fn refresh_installation_statuses(&mut self, checker: &dyn PathChecker) {
        for game in &mut self.games {
            game.installation_status = evaluate_install_status(
                &game.primary_executable,
                &game.related_executables,
                checker,
            );
        }
    }

    /// Searches by display name or user-defined aliases (case-insensitive substring).
    pub fn find_by_name_or_alias(&self, query: &str) -> Vec<&GameDefinition> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return self.games.iter().collect();
        }
        self.games
            .iter()
            .filter(|game| {
                game.display_name.to_lowercase().contains(&needle)
                    || game
                        .aliases
                        .iter()
                        .any(|alias| alias.to_lowercase().contains(&needle))
            })
            .collect()
    }

    fn generate_unique_id(&self, display_name: &str) -> String {
        let slug: String = display_name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_owned();
        let base = if slug.is_empty() {
            "game".to_owned()
        } else {
            slug
        };
        let existing: HashSet<&str> = self.games.iter().map(|g| g.id.as_str()).collect();
        if !existing.contains(base.as_str()) {
            return base;
        }
        let mut suffix = 2usize;
        loop {
            let candidate = format!("{base}-{suffix}");
            if !existing.contains(candidate.as_str()) {
                return candidate;
            }
            suffix += 1;
        }
    }
}

fn evaluate_install_status(
    primary: &Path,
    related: &[PathBuf],
    checker: &dyn PathChecker,
) -> InstallationStatus {
    if checker.file_exists(primary) || related.iter().any(|p| checker.file_exists(p)) {
        InstallationStatus::Installed
    } else {
        InstallationStatus::Missing
    }
}

fn validate_no_launcher_conflict(
    primary: &Path,
    related: &[PathBuf],
    launchers: &[PathBuf],
) -> Result<(), LibraryError> {
    let mut game_paths: HashMap<String, &Path> = HashMap::new();
    game_paths.insert(normalize_executable_path(primary), primary);
    for rel in related {
        game_paths.insert(normalize_executable_path(rel), rel);
    }
    for launcher in launchers {
        let norm = normalize_executable_path(launcher);
        if game_paths.contains_key(&norm) {
            return Err(LibraryError::ConflictingLauncherExecutable(norm));
        }
    }
    Ok(())
}

fn dedupe_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for path in paths {
        let norm = normalize_executable_path(&path);
        if !norm.is_empty() && seen.insert(norm) {
            out.push(path);
        }
    }
    out
}

fn dedupe_strings(values: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for val in values {
        let trimmed = val.trim().to_owned();
        if !trimmed.is_empty() && seen.insert(trimmed.to_lowercase()) {
            out.push(trimmed);
        }
    }
    out
}

#[cfg(test)]
#[derive(Debug, Default)]
pub struct MockPathChecker {
    pub existing: HashSet<String>,
}

#[cfg(test)]
impl MockPathChecker {
    pub fn with_paths<I, P>(paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: AsRef<Path>,
    {
        let existing = paths
            .into_iter()
            .map(|p| normalize_executable_path(p.as_ref()))
            .collect();
        Self { existing }
    }
}

#[cfg(test)]
impl PathChecker for MockPathChecker {
    fn file_exists(&self, path: &Path) -> bool {
        self.existing.contains(&normalize_executable_path(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input(name: &str, exe: &str) -> NewGameInput {
        NewGameInput {
            id: None,
            display_name: name.to_owned(),
            primary_executable: PathBuf::from(exe),
            related_executables: vec![],
            launcher_executables: vec![],
            aliases: vec!["AliasOne".to_owned()],
            install_dir: None,
            allow_filename_fallback: false,
            profile: GameProfile::default(),
        }
    }

    #[test]
    fn crud_and_alias_lookup_work_and_detect_missing_files() {
        let checker = MockPathChecker::with_paths([r"C:\Games\R6\RainbowSix.exe"]);
        let mut lib = GameLibrary::new();

        let added = lib
            .add_game(
                sample_input("Custom Tactical", r"C:\Games\R6\RainbowSix.exe"),
                &checker,
                100,
            )
            .expect("add game");
        assert_eq!(added.installation_status, InstallationStatus::Installed);
        assert_eq!(lib.find_by_name_or_alias("aliasone").len(), 1);

        // Missing file entry must be tracked as Missing without erroring.
        let missing = lib
            .add_game(
                sample_input("Uninstalled Title", r"C:\Missing\Game.exe"),
                &checker,
                101,
            )
            .expect("add missing game");
        assert_eq!(missing.installation_status, InstallationStatus::Missing);

        // Edit display name & executable path
        let edited = lib
            .edit_game(
                &missing.id,
                GameEditPatch {
                    display_name: Some("Reinstalled Title".to_owned()),
                    primary_executable: Some(PathBuf::from(r"\\?\C:\Games\R6\RainbowSix_DX11.exe")),
                    ..Default::default()
                },
                &MockPathChecker::with_paths([r"C:\Games\R6\RainbowSix_DX11.exe"]),
                200,
            )
            .expect("edit game");
        assert_eq!(edited.display_name, "Reinstalled Title");
        assert_eq!(edited.installation_status, InstallationStatus::Installed);

        // Duplicate primary executable must be rejected
        let dup = lib.add_game(
            sample_input("Duplicate", r"c:/games/r6/rainbowsix.exe"),
            &checker,
            300,
        );
        assert!(matches!(
            dup,
            Err(LibraryError::DuplicatePrimaryExecutable(_))
        ));

        lib.remove_game(&edited.id).expect("remove game");
        assert_eq!(lib.list_games().len(), 1);
    }
}
