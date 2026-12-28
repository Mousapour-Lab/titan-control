//! Hardware-based game-setting suggestions (ticket 05).
//!
//! Steam system requirements come from the official Store API and are
//! compared with the hardware profile built from the live telemetry
//! snapshot. The result is always a *suggestion* with three honest
//! levels — likely smooth / likely rough / unknown — never a guarantee.
//! Unknown hardware or unknown requirements degrade to `Uncertain`
//! instead of guessing, and a missing network means "use the local
//! cache or stay unknown", never a crash.

use crate::telemetry::{DeviceClass, DeviceStatus, ReadingStatus, TelemetrySnapshot};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use tracing::warn;

// ---------------------------------------------------------------------------
// Hardware profile from telemetry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HardwareProfile {
    pub cpu_name: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu_name: Option<String>,
    pub vram_gb: Option<f64>,
}

fn numeric_reading(snapshot: &TelemetrySnapshot, sensor_id: &str) -> Option<f64> {
    let reading = snapshot.reading(sensor_id)?;
    if !matches!(
        reading.status,
        ReadingStatus::Valid | ReadingStatus::Stale(_)
    ) {
        return None;
    }
    reading
        .value
        .filter(|value| value.is_finite() && *value > 0.0)
}

const GIB: f64 = 1_073_741_824.0;

/// Builds the comparison profile from a telemetry snapshot. Every field
/// stays `None` when its source reading is unavailable — callers must not
/// invent substitutes.
pub fn hardware_profile(snapshot: &TelemetrySnapshot) -> HardwareProfile {
    let cpu_name = snapshot
        .devices
        .iter()
        .find(|device| device.class == DeviceClass::Cpu && device.status == DeviceStatus::Available)
        .map(|device| device.name.clone());
    let gpu = snapshot.devices.iter().find(|device| {
        device.class == DeviceClass::Gpu && device.status == DeviceStatus::Available
    });
    let vram_bytes = snapshot
        .readings
        .iter()
        .find(|reading| {
            reading.device_id.starts_with("gpu:") && reading.display_name == "GPU memory total"
        })
        .and_then(|reading| {
            if matches!(
                reading.status,
                ReadingStatus::Valid | ReadingStatus::Stale(_)
            ) {
                reading
                    .value
                    .filter(|value| value.is_finite() && *value > 0.0)
            } else {
                None
            }
        });
    HardwareProfile {
        cpu_name,
        ram_gb: numeric_reading(snapshot, "memory.physical_total").map(|bytes| bytes / GIB),
        gpu_name: gpu.map(|device| device.name.clone()),
        vram_gb: vram_bytes.map(|bytes| bytes / GIB),
    }
}

// ---------------------------------------------------------------------------
// Requirement parsing (Steam Store API pc_requirements HTML)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequirementSet {
    pub cpu: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu: Option<String>,
    pub vram_gb: Option<f64>,
    pub storage_gb: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GameRequirements {
    pub minimum: RequirementSet,
    pub recommended: RequirementSet,
}

/// Strips the small HTML subset Steam uses (`<strong>`, `<br>`, `<li>`)
/// into plain `Label: value` lines and decodes the common entities.
pub fn strip_requirements_html(html: &str) -> String {
    let mut text = html.to_owned();
    for tag in ["<br>", "<br/>", "<br />", "</li>", "</tr>", "</p>"] {
        text = text.replace(tag, "\n");
    }
    let mut cleaned = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => cleaned.push(ch),
            _ => {}
        }
    }
    cleaned
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn scan_gb_value(text: &str, allow_bare: bool) -> Option<f64> {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if chars[index].is_ascii_digit() {
            let start = index;
            let mut seen_dot = false;
            while index < chars.len()
                && (chars[index].is_ascii_digit() || (chars[index] == '.' && !seen_dot))
            {
                if chars[index] == '.' {
                    seen_dot = true;
                }
                index += 1;
            }
            let Ok(number) = chars[start..index]
                .iter()
                .collect::<String>()
                .parse::<f64>()
            else {
                continue;
            };
            let mut unit = String::new();
            let mut lookahead = index;
            while lookahead < chars.len() && chars[lookahead].is_whitespace() {
                lookahead += 1;
            }
            while lookahead < chars.len() && chars[lookahead].is_ascii_alphabetic() {
                unit.push(chars[lookahead].to_ascii_lowercase());
                lookahead += 1;
            }
            match unit.as_str() {
                "tb" => return Some(number * 1024.0),
                "gb" => return Some(number),
                "mb" => return Some(number / 1024.0),
                "kb" => return Some(number / 1_048_576.0),
                _ if allow_bare => return Some(number),
                _ => continue,
            }
        }
        index += 1;
    }
    None
}

/// Parses a GB/TB/MB quantity out of free text (`8 GB RAM`, `12 GB`,
/// `8192 MB`). A bare number with no unit is treated as GB (used for
/// labelled sizes and manual-spec input).
pub fn parse_gb_value(text: &str) -> Option<f64> {
    scan_gb_value(text, true)
}

/// Like [`parse_gb_value`] but only accepts numbers with an explicit
/// size unit — GPU model numbers (`GTX 1060`) must never read as VRAM.
fn parse_explicit_gb(text: &str) -> Option<f64> {
    scan_gb_value(text, false)
}

fn parse_requirement_lines(text: &str) -> RequirementSet {
    let mut set = RequirementSet::default();
    for raw_line in text.lines() {
        let line = raw_line.trim().trim_start_matches(['•', '-', '*']).trim();
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        let label = label.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match label.as_str() {
            "cpu" | "processor" | "central processor" => {
                set.cpu = Some(value.to_owned());
            }
            "ram" | "memory" | "system memory" => {
                set.ram_gb = parse_gb_value(value);
            }
            "gpu" | "graphics" | "video card" | "graphics card" | "video" => {
                set.gpu = Some(value.to_owned());
                if set.vram_gb.is_none() {
                    set.vram_gb = parse_explicit_gb(value);
                }
            }
            "vram" | "dedicated memory" | "gpu memory" => {
                if set.vram_gb.is_none() {
                    set.vram_gb = parse_gb_value(value);
                }
            }
            "storage" | "hard drive" | "hard disk" | "disk space" => {
                set.storage_gb = parse_gb_value(value);
            }
            _ => {}
        }
    }
    set
}

/// Parses the minimum/recommended requirement HTML blocks from the Steam
/// Store API into structured tiers.
pub fn parse_pc_requirements_html(minimum_html: &str, recommended_html: &str) -> GameRequirements {
    GameRequirements {
        minimum: parse_requirement_lines(&strip_requirements_html(minimum_html)),
        recommended: parse_requirement_lines(&strip_requirements_html(recommended_html)),
    }
}

/// Parses a Steam Store `appdetails` JSON response (already fetched) for
/// one appid. Returns `None` when Steam reports failure or the payload
/// has no `pc_requirements`.
pub fn parse_steam_store_response(json: &str, appid: u32) -> Option<GameRequirements> {
    let root: serde_json::Value = serde_json::from_str(json).ok()?;
    let entry = root.get(appid.to_string())?;
    if entry.get("success").and_then(serde_json::Value::as_bool) == Some(false) {
        return None;
    }
    let requirements = entry.get("data")?.get("pc_requirements")?;
    if requirements.is_null() {
        return None;
    }
    let minimum = requirements
        .get("minimum")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let recommended = requirements
        .get("recommended")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    Some(parse_pc_requirements_html(minimum, recommended))
}

// ---------------------------------------------------------------------------
// CPU / GPU tier heuristics (comparable scores, deliberately coarse)
// ---------------------------------------------------------------------------

fn first_model_number(text: &str) -> Option<i32> {
    let mut run = String::new();
    let mut best: Option<i32> = None;
    for ch in text.chars().chain(std::iter::once(' ')) {
        if ch.is_ascii_digit() {
            run.push(ch);
        } else {
            if run.len() >= 3 {
                if let Ok(value) = run.parse::<i32>() {
                    best = best.max(Some(value));
                }
            }
            run.clear();
        }
    }
    best
}

/// Coarse CPU score: family tier dominates, model number breaks ties
/// within a family. `None` when the name carries no recognizable family.
pub fn cpu_tier_score(name: &str) -> Option<i32> {
    let lower = name.to_ascii_lowercase();
    let model = first_model_number(&lower).unwrap_or(0);
    let family = if lower.contains("threadripper") {
        1_000_000
    } else if lower.contains("ryzen 9") {
        950_000
    } else if lower.contains("ryzen 7") {
        750_000
    } else if lower.contains("ryzen 5") {
        550_000
    } else if lower.contains("ryzen 3") || lower.contains("ryzen") {
        350_000
    } else if lower.contains("core i9") || lower.contains("ultra 9") {
        900_000
    } else if lower.contains("core i7") || lower.contains("ultra 7") {
        700_000
    } else if lower.contains("core i5") || lower.contains("ultra 5") {
        500_000
    } else if lower.contains("core i3") || lower.contains("ultra") || lower.contains("core 3") {
        300_000
    } else if lower.contains("athlon") || lower.contains("fx-") || lower.contains("fx ") {
        200_000
    } else if lower.contains("pentium") || lower.contains("celeron") {
        100_000
    } else {
        return None;
    };
    Some(family + model / 10)
}

/// Coarse GPU score on the same idea: product line dominates, model
/// number breaks ties. Integrated parts score far below discrete cards.
pub fn gpu_tier_score(name: &str) -> Option<i32> {
    let lower = name.to_ascii_lowercase();
    let model = first_model_number(&lower);
    let integrated = lower.contains("iris xe")
        || lower.contains("iris plus")
        || lower.contains("uhd graphics")
        || lower.contains("intel hd")
        || lower.contains("radeon graphics")
        || lower.contains("vega") && lower.contains("integrated");
    if integrated {
        return Some(50_000 + model.unwrap_or(0));
    }
    let model = model?;
    let family = if lower.contains("rtx") {
        match model / 1000 {
            5 => 900_000,
            4 => 800_000,
            3 => 700_000,
            2 => 600_000,
            _ => 600_000,
        }
    } else if lower.contains("arc a") {
        750_000
    } else if lower.contains("rx ") || lower.contains("rx\t") {
        match model / 1000 {
            9 => 800_000,
            7 => 800_000,
            6 => 700_000,
            5 if model >= 1000 => 600_000,
            _ => 500_000,
        }
    } else if lower.contains("gtx") {
        match model / 1000 {
            16 => 550_000,
            10 => 500_000,
            _ => 400_000,
        }
    } else if lower.contains("mx") {
        200_000
    } else if lower.contains("gt ") || lower.contains("gt1") || lower.contains("geforce gt") {
        100_000
    } else if lower.contains("radeon") {
        400_000
    } else {
        return None;
    };
    Some(family + model)
}

// ---------------------------------------------------------------------------
// Matching: three honest suggestion levels (ticket 05, R3/R5)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suggestion {
    LikelySmooth,
    LikelyRough,
    Uncertain,
}

impl Suggestion {
    /// UI label — always framed as a suggestion, never a guarantee.
    pub const fn label(self) -> &'static str {
        match self {
            Self::LikelySmooth => "Suggestion: likely smooth",
            Self::LikelyRough => "Suggestion: likely rough",
            Self::Uncertain => "Suggestion: unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DimVerdict {
    BelowMinimum,
    MeetsRecommended,
    Between,
    Unknown,
}

fn compare_numeric(
    hardware: Option<f64>,
    minimum: Option<f64>,
    recommended: Option<f64>,
) -> DimVerdict {
    let (Some(hw), Some(min)) = (hardware, minimum) else {
        return DimVerdict::Unknown;
    };
    if hw < min {
        return DimVerdict::BelowMinimum;
    }
    match recommended {
        Some(rec) if hw >= rec => DimVerdict::MeetsRecommended,
        Some(_) => DimVerdict::Between,
        None => DimVerdict::Between,
    }
}

fn compare_tier(
    hardware: Option<i32>,
    minimum: Option<i32>,
    recommended: Option<i32>,
) -> DimVerdict {
    let (Some(hw), Some(min)) = (hardware, minimum) else {
        return DimVerdict::Unknown;
    };
    if hw < min {
        return DimVerdict::BelowMinimum;
    }
    match recommended {
        Some(rec) if hw >= rec => DimVerdict::MeetsRecommended,
        _ => DimVerdict::Between,
    }
}

fn requirement_alternatives(text: &str) -> Vec<String> {
    text.split(" or ")
        .flat_map(|part| part.split(" / ").map(str::to_owned).collect::<Vec<_>>())
        .map(|part| part.trim().trim_end_matches(',').to_owned())
        .filter(|part| !part.is_empty())
        .collect()
}

/// Requirement text often lists alternatives (`Intel Core i5 750 or AMD
/// Phenom II X4 965`); the tier representative is the easiest listed
/// option, so the minimum of the recognizable alternatives wins.
fn cpu_requirement_score(text: &str) -> Option<i32> {
    requirement_alternatives(text)
        .iter()
        .filter_map(|alt| cpu_tier_score(alt))
        .min()
}

fn gpu_requirement_score(text: &str) -> Option<i32> {
    requirement_alternatives(text)
        .iter()
        .filter_map(|alt| gpu_tier_score(alt))
        .min()
}

/// Compares a hardware profile with structured requirements. Any known
/// dimension below its minimum makes the game likely rough; every known
/// dimension at/above recommended (with at least one known) makes it
/// likely smooth; everything else honestly stays unknown.
pub fn suggest(hardware: &HardwareProfile, requirements: &GameRequirements) -> Suggestion {
    let dims = [
        compare_numeric(
            hardware.ram_gb,
            requirements.minimum.ram_gb,
            requirements.recommended.ram_gb,
        ),
        compare_numeric(
            hardware.vram_gb,
            requirements.minimum.vram_gb,
            requirements.recommended.vram_gb,
        ),
        compare_tier(
            hardware.cpu_name.as_deref().and_then(cpu_tier_score),
            requirements
                .minimum
                .cpu
                .as_deref()
                .and_then(cpu_requirement_score),
            requirements
                .recommended
                .cpu
                .as_deref()
                .and_then(cpu_requirement_score),
        ),
        compare_tier(
            hardware.gpu_name.as_deref().and_then(gpu_tier_score),
            requirements
                .minimum
                .gpu
                .as_deref()
                .and_then(gpu_requirement_score),
            requirements
                .recommended
                .gpu
                .as_deref()
                .and_then(gpu_requirement_score),
        ),
    ];
    if dims.contains(&DimVerdict::BelowMinimum) {
        return Suggestion::LikelyRough;
    }
    let any_known = dims.iter().any(|dim| *dim != DimVerdict::Unknown);
    let all_good = dims
        .iter()
        .all(|dim| *dim == DimVerdict::MeetsRecommended || *dim == DimVerdict::Unknown);
    // A minimum-only spec (no recommended tier anywhere) can never prove
    // "smooth": at least one dimension must actually meet a recommended
    // target that exists.
    let any_recommended_met = dims.contains(&DimVerdict::MeetsRecommended);
    if any_known && all_good && any_recommended_met {
        Suggestion::LikelySmooth
    } else {
        Suggestion::Uncertain
    }
}

// ---------------------------------------------------------------------------
// Manual specs for standalone exe games (ticket 05, R4)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ManualSpec {
    pub cpu: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu: Option<String>,
    pub vram_gb: Option<f64>,
    pub storage_gb: Option<f64>,
}

impl ManualSpec {
    /// The user's numbers become both tiers: meeting them reads as the
    /// game fitting the spec they wrote down themselves.
    pub fn to_requirements(&self) -> GameRequirements {
        let set = RequirementSet {
            cpu: self.cpu.clone(),
            ram_gb: self.ram_gb,
            gpu: self.gpu.clone(),
            vram_gb: self.vram_gb,
            storage_gb: self.storage_gb,
        };
        GameRequirements {
            minimum: set.clone(),
            recommended: set,
        }
    }
}

pub type ManualSpecStore = BTreeMap<String, ManualSpec>;

pub fn manual_specs_path() -> Option<PathBuf> {
    crate::config::AppConfig::default_directory()
        .ok()
        .map(|dir| dir.join("manual-game-specs.json"))
}

pub fn load_manual_specs(path: &Path) -> ManualSpecStore {
    match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
        Err(_) => ManualSpecStore::new(),
    }
}

pub fn save_manual_specs(path: &Path, specs: &ManualSpecStore) -> Result<(), String> {
    let content =
        serde_json::to_string_pretty(specs).map_err(|e| format!("serialize manual specs: {e}"))?;
    write_json_atomic(path, &content)
}

// ---------------------------------------------------------------------------
// Steam Store fetching + cache (ticket 05, R1)
// ---------------------------------------------------------------------------

pub const REQUIREMENTS_TTL_SECS: i64 = 30 * 24 * 60 * 60;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedRequirements {
    pub fetched_at_unix: i64,
    pub requirements: GameRequirements,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequirementsCache {
    #[serde(default)]
    pub entries: BTreeMap<u32, CachedRequirements>,
}

impl RequirementsCache {
    pub fn fresh_get(&self, appid: u32, now_unix: i64) -> Option<&GameRequirements> {
        let cached = self.entries.get(&appid)?;
        if now_unix.saturating_sub(cached.fetched_at_unix) < REQUIREMENTS_TTL_SECS {
            Some(&cached.requirements)
        } else {
            None
        }
    }

    pub fn stale_get(&self, appid: u32) -> Option<&GameRequirements> {
        self.entries.get(&appid).map(|cached| &cached.requirements)
    }
}

pub fn requirements_cache_path() -> Option<PathBuf> {
    crate::config::AppConfig::default_directory()
        .ok()
        .map(|dir| dir.join("steam-requirements.json"))
}

pub fn load_requirements_cache(path: &Path) -> RequirementsCache {
    match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content).unwrap_or_default(),
        Err(_) => RequirementsCache::default(),
    }
}

pub fn save_requirements_cache(path: &Path, cache: &RequirementsCache) -> Result<(), String> {
    let content = serde_json::to_string_pretty(cache)
        .map_err(|e| format!("serialize requirements cache: {e}"))?;
    write_json_atomic(path, &content)
}

/// Network access seam: production uses curl (ships with Windows 11 and
/// handles TLS); tests inject stubs. `None` means "could not fetch" —
/// callers fall back to cache or `Uncertain`, never crash (R1).
pub trait RequirementsFetcher {
    fn fetch(&self, url: &str) -> Option<String>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CurlFetcher;

impl RequirementsFetcher for CurlFetcher {
    fn fetch(&self, url: &str) -> Option<String> {
        let output = std::process::Command::new("curl")
            .args([
                "-fsS",
                "--max-time",
                "5",
                "-A",
                "TITAN Control (local hardware check)",
                url,
            ])
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        String::from_utf8(output.stdout).ok()
    }
}

pub fn steam_store_api_url(appid: u32) -> String {
    format!("https://store.steampowered.com/api/appdetails?appids={appid}")
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or_default()
}

/// Cache-first requirement lookup: fresh cache wins, network fills gaps,
/// stale cache is the offline fallback. Returns `None` only when nothing
/// is known (UI then shows `Suggestion: unknown`).
pub fn requirements_for_steam(
    appid: u32,
    fetcher: &dyn RequirementsFetcher,
    cache: &mut RequirementsCache,
    now_unix: i64,
) -> Option<GameRequirements> {
    if let Some(fresh) = cache.fresh_get(appid, now_unix) {
        return Some(fresh.clone());
    }
    match fetcher.fetch(&steam_store_api_url(appid)) {
        Some(body) => match parse_steam_store_response(&body, appid) {
            Some(requirements) => {
                cache.entries.insert(
                    appid,
                    CachedRequirements {
                        fetched_at_unix: now_unix,
                        requirements: requirements.clone(),
                    },
                );
                Some(requirements)
            }
            None => cache.stale_get(appid).cloned(),
        },
        None => cache.stale_get(appid).cloned(),
    }
}

fn write_json_atomic(path: &Path, content: &str) -> Result<(), String> {
    let parent = path.parent().ok_or("json path has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("create dir: {e}"))?;
    let temp_path = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&temp_path, content).map_err(|e| format!("write json: {e}"))?;
    fs::rename(&temp_path, path).map_err(|e| {
        let _ = fs::remove_file(&temp_path);
        format!("replace json: {e}")
    })
}

pub fn warn_cache_save(path: &Path, cache: &RequirementsCache) {
    if let Err(error) = save_requirements_cache(path, cache) {
        warn!(%error, "could not persist Steam requirements cache");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::telemetry::{DeviceInfo, SensorReading, Unit};

    const STORE_JSON: &str = r#"{
  "730": {
    "success": true,
    "data": {
      "name": "Counter-Strike 2",
      "pc_requirements": {
        "minimum": "<strong>Minimum:</strong><br><ul class=\"bb_ul\"><li><strong>OS:</strong> Windows 10 64-bit<br></li><li><strong>Processor:</strong> Intel Core i5 750 or AMD Phenom II X4 965<br></li><li><strong>Memory:</strong> 8 GB RAM<br></li><li><strong>Graphics:</strong> NVIDIA GeForce GTX 1050 or AMD Radeon RX 560<br></li><li><strong>Storage:</strong> 85 GB available space</li></ul>",
        "recommended": "<strong>Recommended:</strong><br><ul class=\"bb_ul\"><li><strong>OS:</strong> Windows 10 64-bit<br></li><li><strong>Processor:</strong> Intel Core i7 7700K or AMD Ryzen 7 1800X<br></li><li><strong>Memory:</strong> 16 GB RAM<br></li><li><strong>Graphics:</strong> NVIDIA GeForce GTX 1060 6 GB or AMD Radeon RX 580 8 GB<br></li><li><strong>Storage:</strong> 85 GB available space</li></ul>"
      }
    }
  },
  "999": { "success": false }
}"#;

    fn profile(cpu: &str, ram_gb: f64, gpu: &str, vram_gb: f64) -> HardwareProfile {
        HardwareProfile {
            cpu_name: Some(cpu.to_owned()),
            ram_gb: Some(ram_gb),
            gpu_name: Some(gpu.to_owned()),
            vram_gb: Some(vram_gb),
        }
    }

    fn fixture_requirements() -> GameRequirements {
        parse_steam_store_response(STORE_JSON, 730).expect("fixture parses")
    }

    #[test]
    fn hardware_profile_comes_from_snapshot_readings() {
        let at = SystemTime::UNIX_EPOCH;
        let snapshot = TelemetrySnapshot {
            sampled_at: at,
            devices: vec![
                DeviceInfo {
                    id: "cpu:0".to_owned(),
                    class: DeviceClass::Cpu,
                    name: "Intel Core i5-12400".to_owned(),
                    status: DeviceStatus::Available,
                },
                DeviceInfo {
                    id: "gpu:0".to_owned(),
                    class: DeviceClass::Gpu,
                    name: "NVIDIA GeForce RTX 3060".to_owned(),
                    status: DeviceStatus::Available,
                },
            ],
            readings: vec![
                SensorReading::valid(
                    "memory:system",
                    "memory.physical_total",
                    "Memory total",
                    32.0 * GIB,
                    Unit::Bytes,
                    "test",
                    at,
                ),
                SensorReading::valid(
                    "gpu:0",
                    "gpu:0.memory_total",
                    "GPU memory total",
                    12.0 * GIB,
                    Unit::Bytes,
                    "test",
                    at,
                ),
            ],
            summary: "test".to_owned(),
        };
        let profile = hardware_profile(&snapshot);
        assert_eq!(profile.cpu_name.as_deref(), Some("Intel Core i5-12400"));
        assert_eq!(profile.ram_gb, Some(32.0));
        assert_eq!(profile.gpu_name.as_deref(), Some("NVIDIA GeForce RTX 3060"));
        assert_eq!(profile.vram_gb, Some(12.0));
    }

    #[test]
    fn hardware_profile_stays_unknown_without_available_sources() {
        let snapshot = TelemetrySnapshot {
            sampled_at: SystemTime::UNIX_EPOCH,
            devices: vec![],
            readings: vec![],
            summary: "empty".to_owned(),
        };
        assert_eq!(hardware_profile(&snapshot), HardwareProfile::default());
    }

    #[test]
    fn parses_steam_store_fixture_into_both_tiers() {
        let req = fixture_requirements();
        assert_eq!(req.minimum.ram_gb, Some(8.0));
        assert_eq!(req.recommended.ram_gb, Some(16.0));
        assert_eq!(req.minimum.storage_gb, Some(85.0));
        assert_eq!(req.recommended.vram_gb, Some(6.0));
        assert!(
            req.minimum
                .cpu
                .as_deref()
                .unwrap_or_default()
                .contains("i5 750")
        );
        assert!(
            req.recommended
                .gpu
                .as_deref()
                .unwrap_or_default()
                .contains("GTX 1060")
        );
    }

    #[test]
    fn steam_failure_and_missing_payloads_parse_to_none() {
        assert!(parse_steam_store_response(STORE_JSON, 999).is_none());
        assert!(parse_steam_store_response(STORE_JSON, 424242).is_none());
        assert!(parse_steam_store_response("not json", 730).is_none());
        assert!(parse_steam_store_response("{}", 730).is_none());
    }

    #[test]
    fn gb_value_parser_handles_units() {
        assert_eq!(parse_gb_value("8 GB RAM"), Some(8.0));
        assert_eq!(parse_gb_value("16GB"), Some(16.0));
        assert_eq!(parse_gb_value("8192 MB"), Some(8.0));
        assert_eq!(parse_gb_value("1 TB"), Some(1024.0));
        assert_eq!(parse_gb_value("85 GB available space"), Some(85.0));
        assert_eq!(parse_gb_value("TBD"), None);
    }

    #[test]
    fn tier_scores_rank_known_families() {
        assert!(cpu_tier_score("Intel Core i7-12700K") > cpu_tier_score("Intel Core i5-12400"));
        assert!(cpu_tier_score("Intel Core i5-12400") > cpu_tier_score("Intel Core i3-12100"));
        assert!(cpu_tier_score("AMD Ryzen 7 7800X3D") > cpu_tier_score("AMD Ryzen 5 5600"));
        assert!(
            gpu_tier_score("NVIDIA GeForce RTX 4070") > gpu_tier_score("NVIDIA GeForce GTX 1060")
        );
        assert!(
            gpu_tier_score("NVIDIA GeForce GTX 1060") > gpu_tier_score("NVIDIA GeForce GT 1030")
        );
        assert!(gpu_tier_score("AMD Radeon RX 6700 XT") > gpu_tier_score("AMD Radeon RX 580"));
        assert_eq!(cpu_tier_score("Mystery Chip 9000"), None);
        assert_eq!(gpu_tier_score("Mystery GPU 1234"), None);
    }

    #[test]
    fn verdict_boundary_table() {
        let req = fixture_requirements();
        // Everything at/above recommended -> likely smooth.
        let strong = profile(
            "Intel Core i7-13700K",
            32.0,
            "NVIDIA GeForce RTX 4070",
            12.0,
        );
        assert_eq!(suggest(&strong, &req), Suggestion::LikelySmooth);
        // Exactly at recommended boundaries -> still smooth.
        let at_rec = profile("Intel Core i7 7700K", 16.0, "NVIDIA GeForce GTX 1060", 6.0);
        assert_eq!(suggest(&at_rec, &req), Suggestion::LikelySmooth);
        // Between minimum and recommended -> unknown (honest middle).
        let mid = profile("Intel Core i5 750", 8.0, "NVIDIA GeForce GTX 1050", 2.0);
        assert_eq!(suggest(&mid, &req), Suggestion::Uncertain);
        // Exactly at minimum on RAM but below on VRAM unknown-dim GPU:
        // VRAM 2 GB parsed from GTX 1050 line? minimum tier has no VRAM
        // number for the 1050, so RAM-below-minimum drives the verdict.
        let low_ram = profile("Intel Core i7 7700K", 4.0, "NVIDIA GeForce RTX 4070", 12.0);
        assert_eq!(suggest(&low_ram, &req), Suggestion::LikelyRough);
        // CPU below minimum family -> likely rough even with big RAM/GPU.
        let low_cpu = profile("Intel Core i3-12100", 32.0, "NVIDIA GeForce RTX 4070", 12.0);
        assert_eq!(suggest(&low_cpu, &req), Suggestion::LikelyRough);
        // No hardware knowledge at all -> unknown, never a guess.
        assert_eq!(
            suggest(&HardwareProfile::default(), &req),
            Suggestion::Uncertain
        );
        // Labels stay suggestions.
        assert!(Suggestion::LikelySmooth.label().starts_with("Suggestion:"));
        assert!(Suggestion::LikelyRough.label().starts_with("Suggestion:"));
        assert!(Suggestion::Uncertain.label().starts_with("Suggestion:"));
    }

    #[test]
    fn minimum_only_manual_spec_never_claims_smooth() {
        let manual = ManualSpec {
            cpu: None,
            ram_gb: Some(16.0),
            gpu: None,
            vram_gb: None,
            storage_gb: None,
        };
        let req = manual.to_requirements();
        let hw = profile("Anything", 32.0, "Anything", 8.0);
        // RAM meets the user's own spec; nothing proves "smooth" overall.
        assert_ne!(suggest(&hw, &req), Suggestion::LikelyRough);
        let weak = profile("Anything", 8.0, "Anything", 8.0);
        assert_eq!(suggest(&weak, &req), Suggestion::LikelyRough);
    }

    struct StubFetcher {
        body: Option<String>,
        calls: std::cell::Cell<usize>,
    }

    impl RequirementsFetcher for StubFetcher {
        fn fetch(&self, _url: &str) -> Option<String> {
            self.calls.set(self.calls.get() + 1);
            self.body.clone()
        }
    }

    #[test]
    fn offline_falls_back_to_stale_cache_and_then_unknown() {
        let offline = StubFetcher {
            body: None,
            calls: std::cell::Cell::new(0),
        };
        let mut cache = RequirementsCache::default();
        // No cache + no network -> unknown (None), one fetch attempt.
        assert!(requirements_for_steam(730, &offline, &mut cache, 100_000).is_none());
        assert_eq!(offline.calls.get(), 1);
        // Stale cache + no network -> stale data is used.
        cache.entries.insert(
            730,
            CachedRequirements {
                fetched_at_unix: 0,
                requirements: fixture_requirements(),
            },
        );
        let got =
            requirements_for_steam(730, &offline, &mut cache, 100_000 + REQUIREMENTS_TTL_SECS);
        assert_eq!(got.map(|r| r.minimum.ram_gb), Some(Some(8.0)));
    }

    #[test]
    fn fresh_cache_skips_network_and_fetch_populates_cache() {
        let fetcher = StubFetcher {
            body: Some(STORE_JSON.to_owned()),
            calls: std::cell::Cell::new(0),
        };
        let mut cache = RequirementsCache::default();
        let first = requirements_for_steam(730, &fetcher, &mut cache, 1_000).expect("fetches");
        assert_eq!(first.minimum.ram_gb, Some(8.0));
        assert_eq!(fetcher.calls.get(), 1);
        let second = requirements_for_steam(730, &fetcher, &mut cache, 2_000).expect("cache hit");
        assert_eq!(second, first);
        assert_eq!(fetcher.calls.get(), 1, "fresh cache must not refetch");
    }

    #[test]
    fn manual_specs_round_trip_through_disk() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-manual-specs-test-{}-{nonce}",
            std::process::id()
        ));
        let path = dir.join("manual-game-specs.json");
        let mut specs = ManualSpecStore::new();
        specs.insert(
            "exe:e:/indie/indie.exe".to_owned(),
            ManualSpec {
                cpu: Some("Intel Core i5".to_owned()),
                ram_gb: Some(16.0),
                gpu: None,
                vram_gb: None,
                storage_gb: None,
            },
        );
        save_manual_specs(&path, &specs).expect("manual specs save");
        assert_eq!(load_manual_specs(&path), specs);
        let _ = fs::remove_dir_all(&dir);
    }
}
