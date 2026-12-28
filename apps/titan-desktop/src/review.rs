//! Game settings recommendation (ticket 05).
//!
//! Fetches Steam `pc_requirements` through the Steam Store API with a local
//! cache and a short timeout, parses minimum/recommended requirements
//! (CPU, RAM, GPU, VRAM, storage), compares them with the detected hardware
//! and returns one of three levels: *likely smooth*, *likely not smooth* or
//! *unknown*. The result is always presented as a **suggestion** (پیشنهاد),
//! never as a guarantee.
//!
//! Networking is isolated behind the [`RequirementsSource`] trait so tests
//! never touch the network; the Windows implementation shells out to the
//! `curl.exe` shipped with Windows 10/11 with a hard `--max-time` limit.

use crate::config::ManualGameSpec;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The fixed UI label for every recommendation (R5). The value is the
/// Persian word "پیشنهاد" (suggestion) — never "recommended setting" or a
/// definitive claim.
pub const SUGGESTION_LABEL: &str = "پیشنهاد";

/// Parsed hardware requirements for one tier (minimum or recommended).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Requirements {
    pub cpu: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu: Option<String>,
    pub vram_gb: Option<f64>,
    pub storage_gb: Option<f64>,
}

impl Requirements {
    pub fn is_empty(&self) -> bool {
        self.cpu.is_none()
            && self.ram_gb.is_none()
            && self.gpu.is_none()
            && self.vram_gb.is_none()
            && self.storage_gb.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RequirementsPair {
    pub minimum: Requirements,
    pub recommended: Requirements,
}

impl RequirementsPair {
    /// The tier compared against the hardware: recommended when parsed,
    /// otherwise minimum.
    pub fn effective(&self) -> &Requirements {
        if self.recommended.is_empty() {
            &self.minimum
        } else {
            &self.recommended
        }
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Strips HTML tags and decodes the small set of entities Steam uses, so
/// the requirement text can be read line by line.
pub fn strip_html(input: &str) -> String {
    let mut text = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            // Treat line breaks as separators before dropping the tag. The
            // remainder is lowercased only for the ASCII tag comparison so
            // no byte offset is ever taken from a different string.
            let rest = input[i..].to_ascii_lowercase();
            if rest.starts_with("<br") {
                text.push('\n');
            } else if rest.starts_with("</li") || rest.starts_with("<li") {
                text.push('\n');
            }
            // Skip to the closing '>'.
            while i < bytes.len() && bytes[i] != b'>' {
                i += 1;
            }
            i += 1;
        } else {
            text.push(input[i..].chars().next().unwrap_or(' '));
            i += input[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        }
    }
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

/// Extracts the first number followed by `gb`/`mb` in a requirement value
/// and returns it in gigabytes.
fn parse_size_gb(value: &str) -> Option<f64> {
    let lower = value.to_ascii_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let number: String = chars[start..i].iter().collect();
            let rest: String = chars[i..].iter().take(6).collect();
            let rest = rest.trim_start();
            let Ok(amount) = number.parse::<f64>() else {
                continue;
            };
            if rest.starts_with("gb") {
                return Some(amount);
            }
            if rest.starts_with("mb") {
                return Some(amount / 1024.0);
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Parses one requirement block (already stripped of HTML) into
/// [`Requirements`]. Unknown labels are ignored.
pub fn parse_requirement_text(text: &str) -> Requirements {
    let mut requirements = Requirements::default();
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['*', '-', '•']).trim();
        if line.is_empty() {
            continue;
        }
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        let label = label.trim().to_ascii_lowercase();
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        if label.contains("processor") || label.contains("cpu") {
            requirements.cpu = Some(value.to_owned());
            // Some CPUs list VRAM-like sizes; only GPU lines set VRAM.
        } else if label.contains("memory") || label.contains("ram") {
            requirements.ram_gb = parse_size_gb(value);
        } else if label.contains("graphics")
            || label.contains("video card")
            || label.contains("gpu")
        {
            requirements.gpu = Some(value.to_owned());
            requirements.vram_gb = parse_size_gb(value);
        } else if label.contains("storage")
            || label.contains("hard disk")
            || label.contains("hard drive")
            || label.contains("available space")
        {
            requirements.storage_gb = parse_size_gb(value);
        }
    }
    requirements
}

/// The subset of the Steam Store `appdetails` response that is used.
#[derive(Debug, Deserialize)]
struct AppDetailsResponse {
    #[serde(default)]
    data: Option<AppDetailsData>,
    #[serde(default)]
    success: bool,
}

#[derive(Debug, Deserialize)]
struct AppDetailsData {
    #[serde(default)]
    pc_requirements: Option<serde_json::Value>,
}

/// Parses a Steam Store `appdetails` JSON response into a requirements
/// pair. Returns `None` when the response is invalid, unsuccessful or
/// carries no requirement text (e.g. a game without a store page).
pub fn parse_appdetails_json(json: &str) -> Option<RequirementsPair> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    // The response is keyed by appid: `{ "<appid>": { success, data } }`.
    let object = value.as_object()?;
    let entry = object.values().next()?;
    let response: AppDetailsResponse = serde_json::from_value(entry.clone()).ok()?;
    if !response.success {
        return None;
    }
    let requirements = response.data?.pc_requirements?;
    let (minimum_text, recommended_text) = match &requirements {
        serde_json::Value::Object(map) => (
            map.get("minimum").and_then(|v| v.as_str()).unwrap_or(""),
            map.get("recommended")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        ),
        // Some apps return an array; there is nothing usable then.
        _ => ("", ""),
    };
    let pair = RequirementsPair {
        minimum: parse_requirement_text(&strip_html(minimum_text)),
        recommended: parse_requirement_text(&strip_html(recommended_text)),
    };
    if pair.minimum.is_empty() && pair.recommended.is_empty() {
        None
    } else {
        Some(pair)
    }
}

/// Builds a requirements pair from a user-entered manual spec (R4).
pub fn manual_requirements(spec: &ManualGameSpec) -> RequirementsPair {
    let requirements = Requirements {
        cpu: if spec.cpu.trim().is_empty() {
            None
        } else {
            Some(spec.cpu.trim().to_owned())
        },
        ram_gb: spec.ram_gb.filter(|ram| *ram > 0.0),
        gpu: if spec.gpu.trim().is_empty() {
            None
        } else {
            Some(spec.gpu.trim().to_owned())
        },
        vram_gb: None,
        storage_gb: None,
    };
    RequirementsPair {
        minimum: requirements.clone(),
        recommended: Requirements::default(),
    }
}

// ---------------------------------------------------------------------------
// Comparison
// ---------------------------------------------------------------------------

/// Per-component comparison outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Meets,
    Below,
    Unknown,
}

/// The three-level recommendation (R3). Does not promise frame rates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionLevel {
    LikelySmooth,
    LikelyNotSmooth,
    Unknown,
}

impl SuggestionLevel {
    /// Persian + English text shown in the UI next to [`SUGGESTION_LABEL`].
    pub const fn text(self) -> &'static str {
        match self {
            Self::LikelySmooth => "احتمالاً روان · likely smooth",
            Self::LikelyNotSmooth => "احتمالاً نه‌چندان روان · likely not smooth",
            Self::Unknown => "نامشخص · unknown",
        }
    }

    /// Badge kind for the Slint `StatusBadge` (1 success, 2 warning, 0 neutral).
    pub const fn badge_kind(self) -> i32 {
        match self {
            Self::LikelySmooth => 1,
            Self::LikelyNotSmooth => 2,
            Self::Unknown => 0,
        }
    }
}

/// Hardware as detected by the app (all fields optional — a missing value
/// makes that component *unknown* instead of being guessed).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HardwareProfile {
    pub cpu: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu: Option<String>,
    pub vram_gb: Option<f64>,
    pub free_storage_gb: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suggestion {
    pub level: SuggestionLevel,
    /// Always [`SUGGESTION_LABEL`] (R5).
    pub label: String,
    pub text: String,
    pub reasons: Vec<String>,
}

impl Suggestion {
    fn new(level: SuggestionLevel, reasons: Vec<String>) -> Self {
        Self {
            level,
            label: SUGGESTION_LABEL.to_owned(),
            text: level.text().to_owned(),
            reasons,
        }
    }
}

/// Compares a RAM-like requirement (GB) with the hardware value.
fn verdict_at_least(required: Option<f64>, available: Option<f64>) -> Verdict {
    match (required, available) {
        (Some(required), Some(available)) if available + 0.001 >= required => Verdict::Meets,
        (Some(_), Some(_)) => Verdict::Below,
        _ => Verdict::Unknown,
    }
}

/// Compares a CPU/GPU model string with the detected model name.
///
/// Only facts are used: an exact (case-insensitive) containment match counts
/// as *meets*; otherwise the first 3+-digit model number in the requirement
/// is compared with the detected model number within the same vendor family
/// (NVIDIA/AMD/Intel). Anything else stays *unknown* rather than guessing.
/// Requirements that list alternatives (`"A / B"`) count as met when any
/// alternative is met and as below only when every alternative is below.
pub fn verdict_model(required: Option<&str>, detected: Option<&str>) -> Verdict {
    let (Some(required), Some(detected)) = (required, detected) else {
        return Verdict::Unknown;
    };
    let detected_lower = detected.to_ascii_lowercase();
    if detected_lower.trim().is_empty() {
        return Verdict::Unknown;
    }
    let alternatives: Vec<&str> = required
        .split(['/', ',', '|'])
        .map(str::trim)
        .filter(|alternative| !alternative.is_empty())
        .collect();
    if alternatives.is_empty() {
        return Verdict::Unknown;
    }
    let verdicts: Vec<Verdict> = alternatives
        .iter()
        .map(|alternative| verdict_single_model(alternative, &detected_lower))
        .collect();
    if verdicts.contains(&Verdict::Meets) {
        Verdict::Meets
    } else if verdicts.iter().all(|verdict| *verdict == Verdict::Below) {
        Verdict::Below
    } else {
        Verdict::Unknown
    }
}

/// Vendor family of a model string, used to keep number comparisons
/// meaningful.
fn vendor_family(text: &str) -> Option<&'static str> {
    if text.contains("nvidia")
        || text.contains("geforce")
        || text.contains("gtx")
        || text.contains("rtx")
    {
        Some("nvidia")
    } else if text.contains("amd") || text.contains("radeon") || text.contains(" rx ") {
        Some("amd")
    } else if text.contains("intel") || text.contains("core i") || text.contains("ryzen") {
        Some("x86")
    } else {
        None
    }
}

/// First number with at least three digits (e.g. `GTX 1060` → 1060).
fn first_model_number(text: &str) -> Option<u32> {
    // Only numeric chunks count; the alphabetic chunks that `split`
    // produces are skipped instead of hiding the model number.
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|part| part.len() >= 3)
        .find_map(|part| part.parse::<u32>().ok())
}

fn verdict_single_model(required: &str, detected_lower: &str) -> Verdict {
    let required_lower = required.to_ascii_lowercase();
    if required_lower.trim().is_empty() {
        return Verdict::Unknown;
    }
    // A detected name that contains the requirement is a direct hit.
    if required_lower.len() >= 4 && detected_lower.contains(&required_lower) {
        return Verdict::Meets;
    }
    let (Some(required_family), Some(detected_family)) = (
        vendor_family(&required_lower),
        vendor_family(detected_lower),
    ) else {
        return Verdict::Unknown;
    };
    if required_family != detected_family {
        // Different vendors: no ordered comparison is meaningful.
        return Verdict::Unknown;
    }
    match (
        first_model_number(&required_lower),
        first_model_number(detected_lower),
    ) {
        (Some(required), Some(detected)) if detected + 50 >= required => Verdict::Meets,
        (Some(_), Some(_)) => Verdict::Below,
        _ => Verdict::Unknown,
    }
}

/// Produces the three-level suggestion for a requirements pair (R3).
///
/// * any decisive component below the requirement → *likely not smooth*
/// * every comparable component meets the requirement → *likely smooth*
/// * otherwise → *unknown* (never a fabricated verdict)
pub fn suggest(requirements: &RequirementsPair, hardware: &HardwareProfile) -> Suggestion {
    let tier = requirements.effective();
    if tier.is_empty() {
        return Suggestion::new(
            SuggestionLevel::Unknown,
            vec!["no game requirements are available".to_owned()],
        );
    }
    let mut verdicts = Vec::new();
    let mut reasons = Vec::new();

    let cpu = verdict_model(tier.cpu.as_deref(), hardware.cpu.as_deref());
    verdicts.push(cpu);
    reasons.push(match cpu {
        Verdict::Meets => format!(
            "CPU: {} — detected {}",
            tier.cpu.as_deref().unwrap_or("?"),
            hardware.cpu.as_deref().unwrap_or("?")
        ),
        Verdict::Below => format!(
            "CPU looks below the requirement ({} vs {})",
            hardware.cpu.as_deref().unwrap_or("?"),
            tier.cpu.as_deref().unwrap_or("?")
        ),
        Verdict::Unknown => format!(
            "CPU: could not be compared (requirement {}, detected {})",
            tier.cpu.as_deref().unwrap_or("not stated"),
            hardware.cpu.as_deref().unwrap_or("not detected")
        ),
    });

    let ram = verdict_at_least(tier.ram_gb, hardware.ram_gb);
    verdicts.push(ram);
    reasons.push(match (tier.ram_gb, hardware.ram_gb) {
        (Some(required), Some(available)) => format!(
            "RAM: {available:.0} GB detected, {required:.0} GB required — {}",
            if ram == Verdict::Meets {
                "meets"
            } else {
                "below"
            }
        ),
        _ => "RAM: requirement or detection is unknown".to_owned(),
    });

    let gpu = verdict_model(tier.gpu.as_deref(), hardware.gpu.as_deref());
    verdicts.push(gpu);
    reasons.push(match gpu {
        Verdict::Meets => format!(
            "GPU: {} — detected {}",
            tier.gpu.as_deref().unwrap_or("?"),
            hardware.gpu.as_deref().unwrap_or("?")
        ),
        Verdict::Below => format!(
            "GPU looks below the requirement ({} vs {})",
            hardware.gpu.as_deref().unwrap_or("?"),
            tier.gpu.as_deref().unwrap_or("?")
        ),
        Verdict::Unknown => format!(
            "GPU: could not be compared (requirement {}, detected {})",
            tier.gpu.as_deref().unwrap_or("not stated"),
            hardware.gpu.as_deref().unwrap_or("not detected")
        ),
    });

    let vram = verdict_at_least(tier.vram_gb, hardware.vram_gb);
    if tier.vram_gb.is_some() {
        verdicts.push(vram);
        reasons.push(match (tier.vram_gb, hardware.vram_gb) {
            (Some(required), Some(available)) => {
                format!("VRAM: {available:.1} GB detected, {required:.1} GB required")
            }
            _ => "VRAM: requirement or detection is unknown".to_owned(),
        });
    }

    let storage = verdict_at_least(tier.storage_gb, hardware.free_storage_gb);
    if tier.storage_gb.is_some() {
        verdicts.push(storage);
        reasons.push(match (tier.storage_gb, hardware.free_storage_gb) {
            (Some(required), Some(available)) => {
                format!("Storage: {available:.0} GB free, {required:.0} GB required")
            }
            _ => "Storage: requirement or free space is unknown".to_owned(),
        });
    }

    let level = if verdicts.iter().any(|verdict| *verdict == Verdict::Below) {
        SuggestionLevel::LikelyNotSmooth
    } else if !verdicts.is_empty() && verdicts.iter().all(|verdict| *verdict == Verdict::Meets) {
        SuggestionLevel::LikelySmooth
    } else {
        SuggestionLevel::Unknown
    };
    Suggestion::new(level, reasons)
}

/// One-line UI text for a suggestion (label first, then the level).
pub fn suggestion_line(suggestion: &Suggestion) -> String {
    format!("{}: {}", suggestion.label, suggestion.text)
}

// ---------------------------------------------------------------------------
// Cache + fetch
// ---------------------------------------------------------------------------

/// Source of Steam Store `appdetails` JSON. Implementations must respect a
/// short timeout and return `None` instead of failing.
pub trait RequirementsSource {
    fn fetch_appdetails(&self, appid: u64) -> Option<String>;
}

/// Fetches through `curl.exe` (present on Windows 10/11) with a hard
/// timeout. Any failure returns `None` — the caller falls back to the cache
/// or reports *unknown* (R1: no crash offline).
pub struct CurlSource {
    pub timeout: Duration,
}

impl Default for CurlSource {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(4),
        }
    }
}

impl RequirementsSource for CurlSource {
    fn fetch_appdetails(&self, appid: u64) -> Option<String> {
        let url = format!("https://store.steampowered.com/api/appdetails?appids={appid}");
        let output = std::process::Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--location",
                "--max-time",
                &self.timeout.as_secs().max(1).to_string(),
                &url,
            ])
            .output()
            .ok()?;
        if !output.status.success() || output.stdout.is_empty() {
            return None;
        }
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// Cache entry: the raw JSON response plus the fetch time (Unix seconds).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    fetched_at_unix: i64,
    json: String,
}

/// Where per-appid cache files live: `<app dir>/cache/steam-<appid>.json`.
pub fn cache_path(directory: &Path, appid: u64) -> PathBuf {
    directory.join("cache").join(format!("steam-{appid}.json"))
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

/// Reads a cache entry (fresh or stale) for an appid.
pub fn read_cache(directory: &Path, appid: u64) -> Option<(String, i64)> {
    let contents = std::fs::read_to_string(cache_path(directory, appid)).ok()?;
    let entry: CacheEntry = serde_json::from_str(&contents).ok()?;
    Some((entry.json, entry.fetched_at_unix))
}

fn write_cache(directory: &Path, appid: u64, json: &str) -> Result<()> {
    let path = cache_path(directory, appid);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("could not create cache directory {}", parent.display()))?;
    }
    let entry = CacheEntry {
        fetched_at_unix: now_unix(),
        json: json.to_owned(),
    };
    std::fs::write(&path, serde_json::to_string(&entry)?)
        .with_context(|| format!("could not write {}", path.display()))?;
    Ok(())
}

/// Loads requirements with cache-first behaviour.
///
/// 1. fresh cache (< `ttl`) → parsed from cache, no network
/// 2. otherwise fetch; on success refresh the cache and parse
/// 3. on failure fall back to a stale cache entry, else `None` (unknown)
pub fn load_requirements(
    appid: u64,
    directory: &Path,
    ttl: Duration,
    source: &dyn RequirementsSource,
) -> Option<RequirementsPair> {
    let cached = read_cache(directory, appid);
    let now = now_unix();
    if let Some((json, fetched_at)) = &cached {
        let age = now.saturating_sub(*fetched_at).max(0) as u64;
        if age < ttl.as_secs() {
            if let Some(pair) = parse_appdetails_json(json) {
                return Some(pair);
            }
        }
    }
    if let Some(json) = source.fetch_appdetails(appid) {
        if let Some(pair) = parse_appdetails_json(&json) {
            if let Err(error) = write_cache(directory, appid, &json) {
                tracing::debug!(%error, appid, "could not write requirements cache");
            }
            return Some(pair);
        }
    }
    // Offline / failed fetch: a stale cache is still better than nothing.
    cached.and_then(|(json, _)| parse_appdetails_json(&json))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_JSON: &str = r#"{
        "570": {
            "success": true,
            "data": {
                "name": "Dota 2",
                "pc_requirements": {
                    "minimum": "<strong>Minimum:</strong><br><ul class=\"bb_ul\"><li><strong>OS:</strong> Windows 7<br></li><li><strong>Processor:</strong> Dual core from Intel or AMD at 2.8 GHz<br></li><li><strong>Memory:</strong> 4 GB RAM<br></li><li><strong>Graphics:</strong> NVIDIA GeForce 8600 GT / ATI Radeon HD 2600<br></li><li><strong>Storage:</strong> 15 GB available space</li></ul>",
                    "recommended": "<strong>Recommended:</strong><br><ul class=\"bb_ul\"><li><strong>OS:</strong> Windows 10<br></li><li><strong>Processor:</strong> Intel Core i5-750 / AMD Phenom II X4<br></li><li><strong>Memory:</strong> 8 GB RAM<br></li><li><strong>Graphics:</strong> NVIDIA GeForce GTX 1060 3 GB<br></li><li><strong>Storage:</strong> 30 GB available space</li></ul>"
                }
            }
        }
    }"#;

    struct FakeSource {
        response: Option<String>,
        calls: std::cell::Cell<usize>,
    }

    impl FakeSource {
        fn new(response: Option<&str>) -> Self {
            Self {
                response: response.map(str::to_owned),
                calls: std::cell::Cell::new(0),
            }
        }
    }

    impl RequirementsSource for FakeSource {
        fn fetch_appdetails(&self, _appid: u64) -> Option<String> {
            self.calls.set(self.calls.get() + 1);
            self.response.clone()
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-requirements-{tag}-{}-{nonce}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn sample_json_parses_minimum_and_recommended() {
        let pair = parse_appdetails_json(SAMPLE_JSON).expect("parse sample");
        assert_eq!(pair.minimum.ram_gb, Some(4.0));
        assert_eq!(pair.recommended.ram_gb, Some(8.0));
        assert_eq!(pair.recommended.vram_gb, Some(3.0));
        assert_eq!(pair.recommended.storage_gb, Some(30.0));
        assert!(
            pair.recommended
                .cpu
                .as_deref()
                .unwrap_or("")
                .contains("i5-750")
        );
        assert!(pair.minimum.gpu.as_deref().unwrap_or("").contains("8600"));
    }

    #[test]
    fn html_stripping_produces_readable_lines() {
        let text = strip_html("<ul><li><strong>Memory:</strong> 8 GB RAM<br></li></ul>");
        assert!(text.contains("Memory: 8 GB RAM"));
        assert!(!text.contains('<'));
    }

    #[test]
    fn unsuccessful_or_missing_requirements_yield_none() {
        assert_eq!(parse_appdetails_json("not json"), None);
        assert_eq!(
            parse_appdetails_json(r#"{"1": {"success": false, "data": {}}}"#),
            None
        );
        assert_eq!(
            parse_appdetails_json(
                r#"{"1": {"success": true, "data": {"pc_requirements": {"minimum": "", "recommended": ""}}}}"#
            ),
            None
        );
        assert_eq!(
            parse_appdetails_json(
                r#"{"1": {"success": true, "data": {"pc_requirements": ["", ""]}}}"#
            ),
            None
        );
    }

    #[test]
    fn vram_in_megabytes_is_converted_to_gigabytes() {
        let requirements = parse_requirement_text("Graphics: Intel HD 4000 512 MB");
        assert_eq!(requirements.vram_gb, Some(0.5));
    }

    #[test]
    fn matching_boundary_table_is_respected() {
        // RAM boundary: exactly enough meets, one GB short does not.
        assert_eq!(verdict_at_least(Some(8.0), Some(8.0)), Verdict::Meets);
        assert_eq!(verdict_at_least(Some(8.0), Some(7.0)), Verdict::Below);
        assert_eq!(verdict_at_least(Some(8.0), None), Verdict::Unknown);
        assert_eq!(verdict_at_least(None, Some(16.0)), Verdict::Unknown);
    }

    #[test]
    fn model_comparison_is_conservative() {
        assert_eq!(
            verdict_model(
                Some("NVIDIA GeForce GTX 1060"),
                Some("NVIDIA GeForce GTX 1660")
            ),
            Verdict::Meets
        );
        assert_eq!(
            verdict_model(
                Some("NVIDIA GeForce GTX 1660"),
                Some("NVIDIA GeForce GTX 1050")
            ),
            Verdict::Below
        );
        // Different vendors cannot be ordered: unknown, not a guess.
        assert_eq!(
            verdict_model(Some("NVIDIA GTX 1060"), Some("AMD Radeon RX 580")),
            Verdict::Unknown
        );
        assert_eq!(verdict_model(Some("GTX 1060"), None), Verdict::Unknown);
        assert_eq!(
            verdict_model(Some("Some CPU"), Some("Other CPU")),
            Verdict::Unknown
        );
    }

    #[test]
    fn three_levels_are_returned_for_clear_hardware() {
        let pair = parse_appdetails_json(SAMPLE_JSON).expect("parse");

        let strong = HardwareProfile {
            cpu: Some("Intel Core i5-12400".to_owned()),
            ram_gb: Some(32.0),
            gpu: Some("NVIDIA GeForce RTX 3060".to_owned()),
            vram_gb: Some(12.0),
            free_storage_gb: Some(200.0),
        };
        let suggestion = suggest(&pair, &strong);
        assert_eq!(suggestion.label, SUGGESTION_LABEL);
        assert_eq!(suggestion.level, SuggestionLevel::LikelySmooth);
        assert!(suggestion_line(&suggestion).starts_with("پیشنهاد:"));

        let weak = HardwareProfile {
            cpu: Some("Intel Core i5-12400".to_owned()),
            ram_gb: Some(4.0),
            gpu: Some("NVIDIA GeForce RTX 3060".to_owned()),
            vram_gb: Some(12.0),
            free_storage_gb: Some(200.0),
        };
        assert_eq!(
            suggest(&pair, &weak).level,
            SuggestionLevel::LikelyNotSmooth
        );

        let unknown = HardwareProfile::default();
        let suggestion = suggest(&pair, &unknown);
        assert_eq!(suggestion.level, SuggestionLevel::Unknown);
        // The label never becomes a definitive claim.
        assert_eq!(suggestion.label, "پیشنهاد");
    }

    #[test]
    fn missing_requirements_are_unknown_not_smooth() {
        let suggestion = suggest(&RequirementsPair::default(), &HardwareProfile::default());
        assert_eq!(suggestion.level, SuggestionLevel::Unknown);
    }

    #[test]
    fn manual_spec_is_used_as_a_minimum_requirement() {
        let spec = ManualGameSpec {
            game_key: "exe:c:\\games\\indie\\indie.exe".to_owned(),
            cpu: "Intel Core i5".to_owned(),
            ram_gb: Some(8.0),
            gpu: "NVIDIA GTX 1060".to_owned(),
        };
        let pair = manual_requirements(&spec);
        assert_eq!(pair.minimum.ram_gb, Some(8.0));
        assert_eq!(pair.effective(), &pair.minimum);

        let hardware = HardwareProfile {
            cpu: Some("Intel Core i5-12400".to_owned()),
            ram_gb: Some(16.0),
            gpu: Some("NVIDIA GeForce GTX 1660".to_owned()),
            vram_gb: None,
            free_storage_gb: None,
        };
        assert_eq!(
            suggest(&pair, &hardware).level,
            SuggestionLevel::LikelySmooth
        );
    }

    #[test]
    fn cache_is_used_before_the_network_and_survives_offline() {
        let dir = temp_dir("cache");
        let source = FakeSource::new(Some(SAMPLE_JSON));
        let first = load_requirements(570, &dir, Duration::from_secs(600), &source)
            .expect("first load fetches");
        assert_eq!(source.calls.get(), 1);
        assert_eq!(first.recommended.ram_gb, Some(8.0));

        // Fresh cache: no second network call.
        let second = load_requirements(570, &dir, Duration::from_secs(600), &source)
            .expect("second load from cache");
        assert_eq!(source.calls.get(), 1);
        assert_eq!(second.recommended.ram_gb, Some(8.0));

        // Stale cache + offline: still returns the cached requirements.
        let offline = FakeSource::new(None);
        let third = load_requirements(570, &dir, Duration::from_secs(0), &offline)
            .expect("stale cache fallback");
        assert_eq!(offline.calls.get(), 1);
        assert_eq!(third.minimum.ram_gb, Some(4.0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_without_cache_is_unknown_and_does_not_panic() {
        let dir = temp_dir("offline");
        let offline = FakeSource::new(None);
        assert_eq!(
            load_requirements(999, &dir, Duration::from_secs(60), &offline),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_cache_entries_are_ignored() {
        let dir = temp_dir("corrupt");
        let path = cache_path(&dir, 42);
        std::fs::create_dir_all(path.parent().expect("cache parent")).expect("create cache dir");
        std::fs::write(&path, "garbage").expect("write corrupt cache");
        let offline = FakeSource::new(None);
        assert_eq!(
            load_requirements(42, &dir, Duration::from_secs(60), &offline),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
