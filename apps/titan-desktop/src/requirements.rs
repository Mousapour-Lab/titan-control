//! Hardware-fit suggestions for games (ticket 05).
//!
//! For Steam games the official `pc_requirements` text is fetched once
//! from the Steam Store API and cached locally; for standalone exe games
//! the requirements are the ones the user typed in. Both tiers are parsed
//! into numbers where possible and compared with the detected hardware.
//! The verdict is always a *suggestion* with stated reasons — CPU/GPU
//! model names are shown for the user to judge, never auto-compared,
//! because requirement strings name specific parts that cannot be ranked
//! reliably without a benchmark database.

use crate::games::{GameEntry, GameKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// One requirements tier (minimum or recommended).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpecTier {
    pub cpu: String,
    pub gpu: String,
    pub ram_gb: Option<f64>,
    pub vram_gb: Option<f64>,
    pub storage_gb: Option<f64>,
}

impl SpecTier {
    /// One-line human summary; empty fields are skipped.
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.cpu.is_empty() {
            parts.push(format!("CPU: {}", self.cpu));
        }
        if let Some(ram) = self.ram_gb {
            parts.push(format!("RAM: {} GB", trim_number(ram)));
        }
        if !self.gpu.is_empty() {
            parts.push(format!("GPU: {}", self.gpu));
        }
        if let Some(vram) = self.vram_gb {
            parts.push(format!("VRAM: {} GB", trim_number(vram)));
        }
        if let Some(storage) = self.storage_gb {
            parts.push(format!("Storage: {} GB", trim_number(storage)));
        }
        parts.join(" · ")
    }

    pub fn is_empty(&self) -> bool {
        self.cpu.is_empty()
            && self.gpu.is_empty()
            && self.ram_gb.is_none()
            && self.vram_gb.is_none()
            && self.storage_gb.is_none()
    }
}

/// Requirements entered manually by the user for a non-Steam game
/// (ticket 05 R4). Persisted in `settings.toml` under the game's key.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ManualRequirements {
    pub minimum: SpecTier,
    pub recommended: SpecTier,
}

impl ManualRequirements {
    pub fn is_empty(&self) -> bool {
        self.minimum.is_empty() && self.recommended.is_empty()
    }
}

/// Official requirements cached from the Steam Store API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedRequirements {
    pub fetched_at_unix: i64,
    pub minimum_html: String,
    pub recommended_html: String,
}

/// Hardware detected by the telemetry provider, reduced to the numbers
/// the comparison can actually use.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DetectedHardware {
    pub cpu_name: String,
    pub gpu_name: String,
    pub ram_gb: Option<f64>,
    pub vram_gb: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionLevel {
    LikelySmooth,
    LikelyRough,
    Unknown,
}

impl SuggestionLevel {
    /// Short headline shown in the UI (always a suggestion, ticket 05 R5).
    pub const fn headline(self) -> &'static str {
        match self {
            Self::LikelySmooth => "Likely smooth",
            Self::LikelyRough => "Likely rough",
            Self::Unknown => "Unknown",
        }
    }

    /// GameRow suggestion-kind mapping for the UI badges
    /// (0 unknown · 1 smooth · 3 rough, matching `StatusBadge`).
    pub const fn row_kind(self) -> i32 {
        match self {
            Self::LikelySmooth => 1,
            Self::LikelyRough => 3,
            Self::Unknown => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SuggestionReport {
    pub level: SuggestionLevel,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DimOutcome {
    BelowMinimum,
    MeetsRecommended,
    MeetsMinimumOnly,
    Unknown,
}

fn compare_dim(
    detected: Option<f64>,
    minimum: Option<f64>,
    recommended: Option<f64>,
    label: &str,
    reasons: &mut Vec<String>,
) -> DimOutcome {
    let (Some(detected), Some(minimum)) = (detected, minimum) else {
        return DimOutcome::Unknown;
    };
    if detected < minimum {
        reasons.push(format!(
            "{label} {} GB is below the minimum {} GB",
            trim_number(detected),
            trim_number(minimum)
        ));
        return DimOutcome::BelowMinimum;
    }
    match recommended {
        Some(recommended) if detected >= recommended => {
            reasons.push(format!(
                "{label} {} GB meets the recommended {} GB",
                trim_number(detected),
                trim_number(recommended)
            ));
            DimOutcome::MeetsRecommended
        }
        Some(recommended) => {
            reasons.push(format!(
                "{label} {} GB meets the minimum {} GB but is below the recommended {} GB",
                trim_number(detected),
                trim_number(minimum),
                trim_number(recommended)
            ));
            DimOutcome::MeetsMinimumOnly
        }
        None => {
            reasons.push(format!(
                "{label} {} GB meets the minimum {} GB",
                trim_number(detected),
                trim_number(minimum)
            ));
            DimOutcome::MeetsMinimumOnly
        }
    }
}

/// Compares detected hardware with a game's minimum/recommended tiers
/// (ticket 05 R3). Only quantifiable dimensions (RAM, VRAM) move the
/// verdict; CPU/GPU names are reported as information for the user.
pub fn evaluate(
    minimum: &SpecTier,
    recommended: &SpecTier,
    hardware: &DetectedHardware,
) -> SuggestionReport {
    let mut reasons: Vec<String> = Vec::new();
    let ram = compare_dim(
        hardware.ram_gb,
        minimum.ram_gb,
        recommended.ram_gb,
        "RAM",
        &mut reasons,
    );
    let vram = compare_dim(
        hardware.vram_gb,
        minimum.vram_gb,
        recommended.vram_gb,
        "VRAM",
        &mut reasons,
    );

    if hardware.ram_gb.is_none() {
        reasons.push("System RAM could not be detected".to_owned());
    }
    if hardware.vram_gb.is_none() && (minimum.vram_gb.is_some() || recommended.vram_gb.is_some()) {
        reasons.push("GPU memory (VRAM) could not be detected".to_owned());
    }
    if !minimum.cpu.is_empty() {
        if hardware.cpu_name.is_empty() {
            reasons.push(format!(
                "Minimum CPU: {} (your CPU was not detected)",
                minimum.cpu
            ));
        } else {
            reasons.push(format!(
                "Minimum CPU: {} · yours: {} (not auto-compared)",
                minimum.cpu, hardware.cpu_name
            ));
        }
    }
    if !minimum.gpu.is_empty() {
        if hardware.gpu_name.is_empty() {
            reasons.push(format!(
                "Minimum GPU: {} (your GPU was not detected)",
                minimum.gpu
            ));
        } else {
            reasons.push(format!(
                "Minimum GPU: {} · yours: {} (not auto-compared)",
                minimum.gpu, hardware.gpu_name
            ));
        }
    }

    let outcomes = [ram, vram];
    let any_below = outcomes.contains(&DimOutcome::BelowMinimum);
    let any_known = outcomes
        .iter()
        .any(|outcome| *outcome != DimOutcome::Unknown);
    let any_recommended = [recommended.ram_gb, recommended.vram_gb]
        .iter()
        .any(|value| value.is_some());
    let all_meet_recommended = outcomes
        .iter()
        .all(|outcome| *outcome == DimOutcome::MeetsRecommended || *outcome == DimOutcome::Unknown);

    let level = if any_below {
        SuggestionLevel::LikelyRough
    } else if any_known && any_recommended && all_meet_recommended {
        SuggestionLevel::LikelySmooth
    } else {
        SuggestionLevel::Unknown
    };

    SuggestionReport { level, reasons }
}

/// The suggestion for one library game, if data exists. Steam games read
/// the API cache, exe games read the user's manual entry (ticket 05 R4);
/// without data there is no suggestion — never a guess.
pub fn suggestion_for_game(
    game: &GameEntry,
    cached: Option<&CachedRequirements>,
    manual: Option<&ManualRequirements>,
    hardware: &DetectedHardware,
) -> Option<SuggestionReport> {
    match &game.kind {
        GameKind::Steam { .. } => {
            let cached = cached?;
            let (minimum, recommended) =
                parse_pc_requirements(&cached.minimum_html, &cached.recommended_html);
            Some(evaluate(&minimum, &recommended, hardware))
        }
        GameKind::Exe { .. } | GameKind::Shortcut { .. } => {
            let manual = manual?;
            if manual.is_empty() {
                let empty = SpecTier::default();
                return Some(evaluate(&manual.minimum, &empty, hardware));
            }
            Some(evaluate(&manual.minimum, &manual.recommended, hardware))
        }
    }
}

/// Formats a GB quantity without a trailing `.0`.
fn trim_number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1.0e15 {
        format!("{}", value as i64)
    } else {
        let text = format!("{value:.1}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

// ---------------------------------------------------------------------------
// Steam Store API
// ---------------------------------------------------------------------------

/// Store API endpoint for one app. `None` for an invalid appid.
pub fn steam_store_api_url(appid: u32) -> Option<String> {
    if appid == 0 {
        return None;
    }
    Some(format!(
        "https://store.steampowered.com/api/appdetails?appids={appid}"
    ))
}

/// Extracts the raw `pc_requirements` HTML pair from a Store API response.
/// `None` when the response is malformed, unsuccessful, or has no PC
/// requirements (e.g. non-PC titles).
pub fn steam_store_requirements(json_text: &str, appid: u32) -> Option<(String, String)> {
    let value: serde_json::Value = serde_json::from_str(json_text).ok()?;
    let entry = value.get(appid.to_string())?;
    if entry.get("success")?.as_bool()? != true {
        return None;
    }
    let requirements = entry.get("data")?.get("pc_requirements")?;
    let minimum = requirements
        .get("minimum")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    let recommended = requirements
        .get("recommended")
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_owned();
    Some((minimum, recommended))
}

// ---------------------------------------------------------------------------
// pc_requirements HTML parsing
// ---------------------------------------------------------------------------

/// Strips HTML tags from a requirements blob, turning `<br>` into line
/// breaks and common entities into their characters.
fn html_to_lines(html: &str) -> Vec<String> {
    let mut text = String::with_capacity(html.len());
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                let mut tag = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == '>' {
                        closed = true;
                        break;
                    }
                    tag.push(next);
                }
                if !closed {
                    break;
                }
                let tag_name = tag
                    .trim()
                    .trim_start_matches('/')
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_lowercase();
                if tag_name == "br" {
                    text.push('\n');
                } else {
                    text.push(' ');
                }
            }
            '&' => {
                let mut entity = String::new();
                let mut closed = false;
                for next in chars.by_ref() {
                    if next == ';' {
                        closed = true;
                        break;
                    }
                    if next == '&' || next == '<' || entity.len() > 10 {
                        break;
                    }
                    entity.push(next);
                }
                if closed {
                    match entity.to_lowercase().as_str() {
                        "nbsp" => text.push(' '),
                        "amp" => text.push('&'),
                        "lt" => text.push('<'),
                        "gt" => text.push('>'),
                        "quot" => text.push('"'),
                        "#39" | "apos" => text.push('\''),
                        _ => {
                            text.push('&');
                            text.push_str(&entity);
                            text.push(';');
                        }
                    }
                } else {
                    text.push('&');
                    text.push_str(&entity);
                }
            }
            other => text.push(other),
        }
    }
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect()
}

/// Extracts the first `<number> GB`/`MB` quantity from a text fragment.
fn extract_gb(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index].is_ascii_digit() {
            let start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_digit() || bytes[index] == b'.' || bytes[index] == b',')
            {
                index += 1;
            }
            let token = &text[start..index];
            let mut probe = index;
            while probe < bytes.len() && (bytes[probe] == b' ' || bytes[probe] == b'\t') {
                probe += 1;
            }
            let unit = text[probe..].to_lowercase();
            let factor = if unit.starts_with("gb") {
                Some(1.0)
            } else if unit.starts_with("mb") {
                Some(1.0 / 1024.0)
            } else {
                None
            };
            if let Some(factor) = factor {
                // `1,024` is a thousands separator; `1,5` a decimal comma.
                let is_thousands = token.split(',').nth(1).is_some_and(|part| {
                    part.len() == 3 && part.bytes().all(|byte| byte.is_ascii_digit())
                });
                let cleaned = if token.contains(',') && is_thousands {
                    token.replace(',', "")
                } else {
                    token.replace(',', ".")
                };
                if let Ok(value) = cleaned.parse::<f64>() {
                    if value > 0.0 {
                        return Some(value * factor);
                    }
                }
            }
        } else {
            index += 1;
        }
    }
    None
}

fn parse_tier(html: &str) -> SpecTier {
    let mut tier = SpecTier::default();
    for line in html_to_lines(html) {
        let lower = line.to_lowercase();
        let value_of = |prefixes: &[&str]| -> Option<String> {
            for prefix in prefixes {
                if let Some(rest) = lower.strip_prefix(prefix) {
                    let rest = rest.trim();
                    // Recover the original-cased value from the raw line.
                    let offset = line.len() - rest.len();
                    return Some(line[offset..].trim().to_owned());
                }
            }
            None
        };
        if lower.starts_with("minimum:") || lower.starts_with("recommended:") {
            continue;
        }
        if let Some(cpu) = value_of(&["processor:", "cpu:"]) {
            tier.cpu = cpu;
        } else if let Some(memory) = value_of(&["memory:"]) {
            tier.ram_gb = extract_gb(&memory);
        } else if let Some(graphics) = value_of(&["graphics:", "video card:"]) {
            tier.vram_gb = extract_gb(&graphics);
            tier.gpu = graphics;
        } else if let Some(storage) = value_of(&["storage:", "hard drive:"]) {
            tier.storage_gb = extract_gb(&storage);
        }
    }
    tier
}

/// Parses the minimum/recommended `pc_requirements` HTML blobs into
/// numeric tiers (ticket 05 R2).
pub fn parse_pc_requirements(minimum_html: &str, recommended_html: &str) -> (SpecTier, SpecTier) {
    (parse_tier(minimum_html), parse_tier(recommended_html))
}

// ---------------------------------------------------------------------------
// Requirements cache file
// ---------------------------------------------------------------------------

pub fn load_requirements_cache(path: &Path) -> BTreeMap<String, CachedRequirements> {
    let Ok(contents) = std::fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    serde_json::from_str(&contents).unwrap_or_default()
}

pub fn save_requirements_cache(
    path: &Path,
    cache: &BTreeMap<String, CachedRequirements>,
) -> Result<(), String> {
    let contents = serde_json::to_string_pretty(cache)
        .map_err(|error| format!("could not serialize requirements cache: {error}"))?;
    let parent = path
        .parent()
        .ok_or_else(|| "requirements cache path has no parent directory".to_owned())?;
    std::fs::create_dir_all(parent).map_err(|error| {
        format!("could not create requirements cache directory {parent:?}: {error}")
    })?;
    let mut temp_name = path.as_os_str().to_owned();
    temp_name.push(format!(".{}.tmp", std::process::id()));
    let temp_path = std::path::PathBuf::from(temp_name);
    std::fs::write(&temp_path, contents).map_err(|error| {
        format!("could not write temporary requirements cache {temp_path:?}: {error}")
    })?;
    std::fs::rename(&temp_path, path)
        .map_err(|error| format!("could not replace requirements cache at {path:?}: {error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::games::GameSource;

    const MINIMUM_HTML: &str = "<strong>Minimum:</strong><br>OS *: Windows 10 64-bit<br>\
        Processor: Intel Core i5-12400F or AMD Ryzen 5 5600X<br>\
        Memory: 8 GB RAM<br>\
        Graphics: NVIDIA GeForce GTX 1060 3 GB<br>\
        DirectX: Version 11<br>\
        Storage: 50 GB available space<br>";
    const RECOMMENDED_HTML: &str = "<strong>Recommended:</strong><br>\
        Processor: Intel Core i7-12700K<br>\
        Memory: 16 GB RAM<br>\
        Graphics: NVIDIA GeForce RTX 3070 8 GB<br>\
        Storage: 50 GB available space<br>";

    fn tier(ram_gb: Option<f64>, vram_gb: Option<f64>) -> SpecTier {
        SpecTier {
            ram_gb,
            vram_gb,
            ..SpecTier::default()
        }
    }

    fn hardware(ram_gb: Option<f64>, vram_gb: Option<f64>) -> DetectedHardware {
        DetectedHardware {
            cpu_name: "Synthetic CPU".to_owned(),
            gpu_name: "Synthetic GPU".to_owned(),
            ram_gb,
            vram_gb,
        }
    }

    // -- HTML parsing ---------------------------------------------------------

    #[test]
    fn parses_pc_requirements_into_numeric_tiers() {
        let (minimum, recommended) = parse_pc_requirements(MINIMUM_HTML, RECOMMENDED_HTML);
        assert!(minimum.cpu.contains("i5-12400F"), "cpu: {}", minimum.cpu);
        assert_eq!(minimum.ram_gb, Some(8.0));
        assert!(minimum.gpu.contains("GTX 1060"), "gpu: {}", minimum.gpu);
        assert_eq!(minimum.vram_gb, Some(3.0));
        assert_eq!(minimum.storage_gb, Some(50.0));

        assert_eq!(recommended.ram_gb, Some(16.0));
        assert_eq!(recommended.vram_gb, Some(8.0));
        assert!(recommended.cpu.contains("i7-12700K"));
    }

    #[test]
    fn parses_empty_and_malformed_requirements_safely() {
        let (minimum, recommended) = parse_pc_requirements("", "<p>nothing here</p>");
        assert!(minimum.is_empty());
        assert!(recommended.is_empty());
    }

    #[test]
    fn extracts_gb_quantities() {
        assert_eq!(extract_gb("8 GB RAM"), Some(8.0));
        assert_eq!(extract_gb("16GB"), Some(16.0));
        assert_eq!(extract_gb("512 MB"), Some(0.5));
        assert_eq!(extract_gb("1,024 MB"), Some(1.0));
        assert_eq!(extract_gb("1.5 GB"), Some(1.5));
        assert_eq!(extract_gb("Version 11"), None);
        assert_eq!(extract_gb(""), None);
    }

    // -- Store API response ----------------------------------------------------

    fn store_json() -> String {
        format!(
            r#"{{"570":{{"success":true,"data":{{"pc_requirements":{{"minimum":"{}","recommended":"{}"}}}}}}}}"#,
            MINIMUM_HTML.replace('"', "'"),
            RECOMMENDED_HTML.replace('"', "'")
        )
    }

    #[test]
    fn extracts_requirements_from_a_store_api_response() {
        let (minimum, recommended) =
            steam_store_requirements(&store_json(), 570).expect("fixture parses");
        assert!(minimum.contains("Minimum"));
        assert!(recommended.contains("Recommended"));
        let (min_tier, rec_tier) = parse_pc_requirements(&minimum, &recommended);
        assert_eq!(min_tier.ram_gb, Some(8.0));
        assert_eq!(rec_tier.ram_gb, Some(16.0));
    }

    #[test]
    fn store_api_url_and_failures_are_handled() {
        assert_eq!(
            steam_store_api_url(570).as_deref(),
            Some("https://store.steampowered.com/api/appdetails?appids=570")
        );
        assert_eq!(steam_store_api_url(0), None);
        assert!(steam_store_requirements("not json", 570).is_none());
        assert!(steam_store_requirements(r#"{"570":{"success":false}}"#, 570).is_none());
        assert!(steam_store_requirements(r#"{"570":{"success":true,"data":{}}}"#, 570).is_none());
        assert!(steam_store_requirements(&store_json(), 730).is_none());
    }

    // -- Boundary table (ticket 05 TDD) -----------------------------------------

    #[test]
    fn boundary_table_ram() {
        let minimum = tier(Some(8.0), None);
        let recommended = tier(Some(16.0), None);
        // Below minimum -> rough.
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(Some(4.0), None)).level,
            SuggestionLevel::LikelyRough
        );
        // Exactly at minimum (below recommended) -> unknown (borderline).
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(Some(8.0), None)).level,
            SuggestionLevel::Unknown
        );
        // Between minimum and recommended -> unknown.
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(Some(12.0), None)).level,
            SuggestionLevel::Unknown
        );
        // At / above recommended -> smooth.
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(Some(16.0), None)).level,
            SuggestionLevel::LikelySmooth
        );
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(Some(32.0), None)).level,
            SuggestionLevel::LikelySmooth
        );
        // Undetected RAM -> unknown, never guessed.
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(None, None)).level,
            SuggestionLevel::Unknown
        );
    }

    #[test]
    fn boundary_table_vram_and_mixed_dimensions() {
        let minimum = tier(Some(8.0), Some(4.0));
        let recommended = tier(Some(16.0), Some(8.0));
        // VRAM below minimum dominates even with plenty of RAM.
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(Some(64.0), Some(2.0))).level,
            SuggestionLevel::LikelyRough
        );
        // Both at recommended -> smooth.
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(Some(16.0), Some(8.0))).level,
            SuggestionLevel::LikelySmooth
        );
        // RAM at recommended, VRAM only at minimum -> borderline unknown.
        assert_eq!(
            evaluate(&minimum, &recommended, &hardware(Some(16.0), Some(4.0))).level,
            SuggestionLevel::Unknown
        );
        // No recommended tier at all: meeting the minimum is not enough
        // evidence for "smooth".
        let no_rec = SpecTier::default();
        assert_eq!(
            evaluate(&minimum, &no_rec, &hardware(Some(16.0), Some(8.0))).level,
            SuggestionLevel::Unknown
        );
    }

    #[test]
    fn evaluate_reports_reasons_without_claiming_cpu_gpu_rankings() {
        let (minimum, recommended) = parse_pc_requirements(MINIMUM_HTML, RECOMMENDED_HTML);
        let report = evaluate(&minimum, &recommended, &hardware(Some(32.0), Some(12.0)));
        assert_eq!(report.level, SuggestionLevel::LikelySmooth);
        let joined = report.reasons.join("\n");
        assert!(
            joined.contains("RAM 32 GB meets the recommended 16 GB"),
            "{joined}"
        );
        assert!(joined.contains("i5-12400F"), "{joined}");
        assert!(joined.contains("not auto-compared"), "{joined}");
    }

    // -- No-data behavior (offline / not fetched yet) ---------------------------

    fn steam_game() -> GameEntry {
        GameEntry::steam("Cool Game", 570, None, vec![], None)
    }

    fn exe_game() -> GameEntry {
        GameEntry::from_exe(
            "Other",
            "C:\\Games\\Other\\other.exe",
            GameSource::UserFolder,
        )
    }

    #[test]
    fn steam_game_without_cached_requirements_has_no_suggestion() {
        // Offline / never fetched: Unknown must come from evaluate() with
        // real data, never from a fabricated default. No data -> None.
        let report = suggestion_for_game(&steam_game(), None, None, &hardware(Some(8.0), None));
        assert!(report.is_none());
    }

    #[test]
    fn steam_game_with_cached_requirements_gets_a_suggestion() {
        let cached = CachedRequirements {
            fetched_at_unix: 1_735_689_600,
            minimum_html: MINIMUM_HTML.to_owned(),
            recommended_html: RECOMMENDED_HTML.to_owned(),
        };
        let smooth = suggestion_for_game(
            &steam_game(),
            Some(&cached),
            None,
            &hardware(Some(32.0), Some(12.0)),
        )
        .expect("cached requirements produce a suggestion");
        assert_eq!(smooth.level, SuggestionLevel::LikelySmooth);
        let rough = suggestion_for_game(
            &steam_game(),
            Some(&cached),
            None,
            &hardware(Some(2.0), Some(12.0)),
        )
        .expect("cached requirements produce a suggestion");
        assert_eq!(rough.level, SuggestionLevel::LikelyRough);
    }

    #[test]
    fn exe_game_uses_manual_requirements_when_entered() {
        let hw = hardware(Some(16.0), Some(8.0));
        // No manual entry -> no suggestion.
        assert!(suggestion_for_game(&exe_game(), None, None, &hw).is_none());
        // Manual entry that the hardware exceeds -> smooth.
        let manual = ManualRequirements {
            minimum: tier(Some(8.0), Some(4.0)),
            recommended: tier(Some(16.0), Some(8.0)),
        };
        let report = suggestion_for_game(&exe_game(), None, Some(&manual), &hw)
            .expect("manual requirements produce a suggestion");
        assert_eq!(report.level, SuggestionLevel::LikelySmooth);
    }

    // -- Cache -------------------------------------------------------------------

    #[test]
    fn requirements_cache_round_trips() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-requirements-test-{}-{nonce}",
            std::process::id()
        ));
        let path = dir.join("requirements-cache.json");

        assert!(load_requirements_cache(&path).is_empty());
        let mut cache = BTreeMap::new();
        cache.insert(
            "570".to_owned(),
            CachedRequirements {
                fetched_at_unix: 42,
                minimum_html: "min".to_owned(),
                recommended_html: "rec".to_owned(),
            },
        );
        save_requirements_cache(&path, &cache).expect("cache saves");
        assert_eq!(load_requirements_cache(&path), cache);

        std::fs::write(&path, "{corrupt").expect("write corrupt cache");
        assert!(load_requirements_cache(&path).is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
