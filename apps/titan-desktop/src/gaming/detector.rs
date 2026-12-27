use super::library::{
    GameDefinition, GameLibrary, normalize_executable_name, normalize_executable_path,
};
use super::process::{DiscoveredProcess, ProcessIdentity, ProcessKey};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchedProcessRole {
    GamePrimary,
    GameRelated,
    Launcher,
}

impl MatchedProcessRole {
    pub fn is_gameplay(self) -> bool {
        matches!(self, Self::GamePrimary | Self::GameRelated)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchConfidence {
    ExactPrimaryPath,
    ExactRelatedPath,
    ExactLauncherPath,
    FilenameFallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedProcessMatch {
    pub game_id: String,
    pub display_name: String,
    pub role: MatchedProcessRole,
    pub confidence: MatchConfidence,
    pub process_key: ProcessKey,
    pub process: ProcessIdentity,
}

#[derive(Debug, Clone, Default)]
pub struct GameDetectionSnapshot {
    pub matches: Vec<DetectedProcessMatch>,
    pub active_game_ids: HashSet<String>,
    pub active_launcher_game_ids: HashSet<String>,
    pub unmatched_accessible_count: usize,
    pub missing_path_count: usize,
}

/// Matches validated processes against user-managed `GameLibrary` definitions.
#[derive(Debug, Default)]
pub struct GameDetector;

impl GameDetector {
    pub fn new() -> Self {
        Self
    }

    pub fn detect(
        &self,
        library: &GameLibrary,
        processes: &[DiscoveredProcess],
    ) -> GameDetectionSnapshot {
        let index = LibraryMatchIndex::build(library);
        let mut result = GameDetectionSnapshot::default();

        for proc_info in processes {
            if !proc_info.is_accessible() {
                continue;
            }
            let Some(key) = proc_info.key() else {
                continue;
            };
            let Some(exe_path) = proc_info.identity.executable_path.as_deref() else {
                result.missing_path_count += 1;
                if let Some(matched) =
                    index.match_by_filename_only(proc_info.identity.executable_name.as_deref())
                {
                    Self::record_match(&mut result, matched, key, &proc_info.identity);
                }
                continue;
            };

            if let Some(matched) = index.match_path(exe_path) {
                Self::record_match(&mut result, matched, key, &proc_info.identity);
            } else {
                result.unmatched_accessible_count += 1;
            }
        }

        result
    }

    fn record_match(
        result: &mut GameDetectionSnapshot,
        entry: &IndexedEntry,
        key: ProcessKey,
        identity: &ProcessIdentity,
    ) {
        if entry.role.is_gameplay() {
            result.active_game_ids.insert(entry.game_id.clone());
        } else {
            result
                .active_launcher_game_ids
                .insert(entry.game_id.clone());
        }

        result.matches.push(DetectedProcessMatch {
            game_id: entry.game_id.clone(),
            display_name: entry.display_name.clone(),
            role: entry.role,
            confidence: entry.confidence,
            process_key: key,
            process: identity.clone(),
        });
    }
}

struct IndexedEntry {
    game_id: String,
    display_name: String,
    role: MatchedProcessRole,
    confidence: MatchConfidence,
}

struct LibraryMatchIndex {
    by_exact_path: HashMap<String, IndexedEntry>,
    by_filename_fallback: HashMap<String, IndexedEntry>,
}

impl LibraryMatchIndex {
    fn build(library: &GameLibrary) -> Self {
        let mut by_exact_path = HashMap::new();
        let mut by_filename_fallback = HashMap::new();

        for game in library.list_games() {
            Self::index_game(game, &mut by_exact_path, &mut by_filename_fallback);
        }

        Self {
            by_exact_path,
            by_filename_fallback,
        }
    }

    fn index_game(
        game: &GameDefinition,
        by_exact_path: &mut HashMap<String, IndexedEntry>,
        by_filename_fallback: &mut HashMap<String, IndexedEntry>,
    ) {
        // Primary executable takes highest priority.
        let primary_norm = normalize_executable_path(&game.primary_executable);
        if !primary_norm.is_empty() {
            by_exact_path.insert(
                primary_norm,
                IndexedEntry {
                    game_id: game.id.clone(),
                    display_name: game.display_name.clone(),
                    role: MatchedProcessRole::GamePrimary,
                    confidence: MatchConfidence::ExactPrimaryPath,
                },
            );
        }

        for rel in &game.related_executables {
            let rel_norm = normalize_executable_path(rel);
            if !rel_norm.is_empty() {
                by_exact_path
                    .entry(rel_norm)
                    .or_insert_with(|| IndexedEntry {
                        game_id: game.id.clone(),
                        display_name: game.display_name.clone(),
                        role: MatchedProcessRole::GameRelated,
                        confidence: MatchConfidence::ExactRelatedPath,
                    });
            }
        }

        for launcher in &game.launcher_executables {
            let launcher_norm = normalize_executable_path(launcher);
            if !launcher_norm.is_empty() {
                by_exact_path
                    .entry(launcher_norm)
                    .or_insert_with(|| IndexedEntry {
                        game_id: game.id.clone(),
                        display_name: game.display_name.clone(),
                        role: MatchedProcessRole::Launcher,
                        confidence: MatchConfidence::ExactLauncherPath,
                    });
            }
        }

        if game.allow_filename_fallback {
            if let Some(name) = normalize_executable_name(&game.primary_executable) {
                by_filename_fallback
                    .entry(name)
                    .or_insert_with(|| IndexedEntry {
                        game_id: game.id.clone(),
                        display_name: game.display_name.clone(),
                        role: MatchedProcessRole::GamePrimary,
                        confidence: MatchConfidence::FilenameFallback,
                    });
            }
            for rel in &game.related_executables {
                if let Some(name) = normalize_executable_name(rel) {
                    by_filename_fallback
                        .entry(name)
                        .or_insert_with(|| IndexedEntry {
                            game_id: game.id.clone(),
                            display_name: game.display_name.clone(),
                            role: MatchedProcessRole::GameRelated,
                            confidence: MatchConfidence::FilenameFallback,
                        });
                }
            }
        }
    }

    fn match_path(&self, exe_path: &Path) -> Option<&IndexedEntry> {
        let norm = normalize_executable_path(exe_path);
        if let Some(hit) = self.by_exact_path.get(&norm) {
            return Some(hit);
        }
        if let Some(name) = normalize_executable_name(exe_path) {
            return self.by_filename_fallback.get(&name);
        }
        None
    }

    fn match_by_filename_only(&self, exe_name: Option<&str>) -> Option<&IndexedEntry> {
        let name = exe_name?.trim().to_lowercase();
        if name.is_empty() {
            return None;
        }
        self.by_filename_fallback.get(&name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gaming::library::{MockPathChecker, NewGameInput};
    use crate::gaming::process::{DiscoveredProcess, MockProcessProvider, ProcessAccessStatus};
    use crate::gaming::profiles::GameProfile;
    use std::path::PathBuf;

    #[test]
    fn distinguishes_launchers_related_executables_and_missing_paths() {
        let checker = MockPathChecker::with_paths([r"C:\Games\Shooter\ShooterDX12.exe"]);
        let mut library = GameLibrary::new();
        library
            .add_game(
                NewGameInput {
                    id: Some("shooter".to_owned()),
                    display_name: "Custom Shooter".to_owned(),
                    primary_executable: PathBuf::from(r"C:\Games\Shooter\Shooter.exe"),
                    related_executables: vec![PathBuf::from(r"C:\Games\Shooter\ShooterDX12.exe")],
                    launcher_executables: vec![PathBuf::from(r"C:\Launcher\GameLauncher.exe")],
                    aliases: vec![],
                    install_dir: None,
                    allow_filename_fallback: false,
                    profile: GameProfile::default(),
                },
                &checker,
                100,
            )
            .expect("add shooter");

        let detector = GameDetector::new();

        // Launcher alone does not mark game active.
        let launcher_only = detector.detect(
            &library,
            &[MockProcessProvider::accessible(
                100,
                133_800_000_000_000_000,
                r"C:\Launcher\GameLauncher.exe",
            )],
        );
        assert!(launcher_only.active_game_ids.is_empty());
        assert!(launcher_only.active_launcher_game_ids.contains("shooter"));

        // Related executable + missing path process + access denied process
        let missing_path_proc = DiscoveredProcess {
            identity: ProcessIdentity {
                pid: 300,
                start_time_ticks: Some(133_800_000_000_000_001),
                start_time_unix_secs: None,
                executable_name: None,
                executable_path: None,
            },
            access: ProcessAccessStatus::Accessible,
        };
        let mixed = detector.detect(
            &library,
            &[
                MockProcessProvider::access_denied(4),
                missing_path_proc,
                MockProcessProvider::accessible(
                    200,
                    133_800_000_000_000_002,
                    r"\\?\C:\Games\Shooter\shooterdx12.exe",
                ),
            ],
        );
        assert!(mixed.active_game_ids.contains("shooter"));
        assert_eq!(mixed.missing_path_count, 1);
        assert_eq!(mixed.matches.len(), 1);
        assert_eq!(mixed.matches[0].role, MatchedProcessRole::GameRelated);
    }
}
