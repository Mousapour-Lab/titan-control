//! Suggested game settings from official requirements (ticket 05).
//!
//! For Steam games the official `pc_requirements` are fetched from the
//! Steam Store API (WinHTTP on Windows, short timeouts), cached locally
//! in `steam-requirements.toml`, and compared with the hardware profile
//! detected by the telemetry provider. The comparison is deliberately
//! a *suggestion* — GPU/CPU names in requirement texts are fuzzy, so
//! models are mapped to coarse tier scores and the verdict is one of
//! ProbablySmooth / ProbablyRough / Unknown. When there is no network
//! and no cache, the verdict stays Unknown and the app never crashes
//! (R1). Standalone (exe) games accept a manual spec from the user
//! (R4), stored in `manual-game-specs.toml`.

use crate::{
    json::{JsonValue, parse_json},
    telemetry::{DeviceClass, DeviceStatus, TelemetrySnapshot},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

pub const REQ_CACHE_FILE_NAME: &str = "steam-requirements.toml";
pub const MANUAL_SPECS_FILE_NAME: &str = "manual-game-specs.toml";
/// Cached Steam requirements older than this are refreshed on demand.
pub const REQ_CACHE_MAX_AGE_SECS: i64 = 30 * 24 * 60 * 60;

// ---------------------------------------------------------------------------
// Parsed requirement specs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ParsedSpec {
    pub cpu: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu: Option<String>,
    pub vram_gb: Option<f64>,
    pub storage_gb: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RequirementSet {
    pub minimum: Option<ParsedSpec>,
    pub recommended: Option<ParsedSpec>,
}

impl RequirementSet {
    fn has_any(&self) -> bool {
        self.minimum.is_some() || self.recommended.is_some()
    }

    /// Minimum spec, falling back to the recommended one.
    pub fn minimum_spec(&self) -> Option<&ParsedSpec> {
        self.minimum.as_ref().or(self.recommended.as_ref())
    }

    /// Recommended spec, falling back to the minimum (some games only
    /// publish a minimum).
    pub fn recommended_spec(&self) -> Option<&ParsedSpec> {
        self.recommended.as_ref().or(self.minimum.as_ref())
    }
}

/// Removes HTML tags from a Steam requirement blurb, turning block
/// tags (`<br>`, `<li>`, `<p>`) into newlines and decoding the common
/// entities afterwards.
pub fn strip_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut tag = String::new();
            for next in chars.by_ref() {
                if next == '>' {
                    break;
                }
                tag.push(next);
            }
            let tag_lower = tag.trim_start_matches('/').trim_start().to_lowercase();
            let head = tag_lower
                .split(|ch: char| ch.is_whitespace() || ch == '/')
                .next()
                .unwrap_or("");
            if head == "br" || head == "li" || head == "p" {
                out.push('\n');
            }
        } else {
            out.push(c);
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// First size in GB found in `text` ("16 GB", "16384 MB", "1.5 TB").
fn first_size_gb(text: &str) -> Option<f64> {
    size_occurrences_gb(text).into_iter().next()
}

/// All sizes in GB (at least 0.25 GB to ignore stray numbers).
fn size_occurrences_gb(text: &str) -> Vec<f64> {
    let lower = text.to_lowercase();
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() || bytes[i] == b'.' {
            let start = i;
            let mut seen_digit = false;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                seen_digit |= bytes[i].is_ascii_digit();
                i += 1;
            }
            if !seen_digit {
                continue;
            }
            let number: f64 = lower[start..i].parse().ok().unwrap_or(0.0);
            // Optional whitespace, then a unit.
            let mut j = i;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            let unit = if lower[j..].starts_with("gb") {
                Some(1.0)
            } else if lower[j..].starts_with("mb") {
                Some(1.0 / 1024.0)
            } else if lower[j..].starts_with("tb") {
                Some(1024.0)
            } else {
                None
            };
            if let Some(factor) = unit {
                let gb = number * factor;
                if gb >= 0.25 {
                    out.push(gb);
                }
            }
        } else {
            i += 1;
        }
    }
    out
}

/// VRAM extracted from a graphics requirement segment: the smallest
/// stated size when alternatives are listed ("GTX 1060 6GB / RX 580
/// 8GB" needs only 6 GB from either card).
fn parse_vram_gb(gpu_segment: &str) -> Option<f64> {
    let occurrences = size_occurrences_gb(gpu_segment);
    occurrences
        .into_iter()
        .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))
}

const FIELD_LABELS: &[(&str, &str)] = &[
    ("os:", "os"),
    ("processor:", "cpu"),
    ("cpu:", "cpu"),
    ("memory:", "ram"),
    ("graphics:", "gpu"),
    ("video card:", "gpu"),
    ("video:", "gpu"),
    ("storage:", "storage"),
    ("hard drive:", "storage"),
    ("directx:", "other"),
    ("network:", "other"),
    ("sound card:", "other"),
    ("sound:", "other"),
];

fn collapse_ws(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parses one stripped requirement blurb ("Minimum:" or
/// "Recommended:" section, HTML already removed) into a spec.
pub fn parse_requirement_text(stripped: &str) -> ParsedSpec {
    let lower = stripped.to_lowercase();
    let mut marks: Vec<(usize, &'static str, usize)> = Vec::new();
    for (label, kind) in FIELD_LABELS {
        let mut from = 0;
        while let Some(pos) = lower[from..].find(label) {
            marks.push((from + pos, kind, label.len()));
            from += pos + label.len();
        }
    }
    marks.sort_by_key(|(pos, _, _)| *pos);

    let mut spec = ParsedSpec::default();
    for (index, (pos, kind, label_len)) in marks.iter().enumerate() {
        let start = pos + label_len;
        let end = marks
            .get(index + 1)
            .map(|(next, _, _)| *next)
            .unwrap_or(stripped.len());
        let segment = collapse_ws(&stripped[start..end]);
        match *kind {
            "cpu" if spec.cpu.is_none() => spec.cpu = Some(segment),
            "ram" if spec.ram_gb.is_none() => spec.ram_gb = first_size_gb(&segment),
            "gpu" if spec.gpu.is_none() => {
                spec.vram_gb = parse_vram_gb(&segment);
                spec.gpu = Some(segment);
            }
            "storage" if spec.storage_gb.is_none() => {
                spec.storage_gb = first_size_gb(&segment);
            }
            _ => {}
        }
    }
    spec
}

/// Parses a Steam Store `appdetails` response body for one appid into
/// its minimum/recommended requirement sets.
pub fn parse_app_requirements(json_text: &str, appid: u32) -> Result<RequirementSet, String> {
    let root = parse_json(json_text).map_err(|e| format!("invalid Steam response: {e}"))?;
    let key = appid.to_string();
    let entry = root
        .get(&key)
        .ok_or_else(|| format!("Steam response has no entry for app {appid}"))?;
    if entry.get("success").and_then(JsonValue::as_bool) == Some(false) {
        return Err(format!("Steam reports no data for app {appid}"));
    }
    let data = entry
        .get("data")
        .ok_or_else(|| format!("Steam response for app {appid} has no data"))?;
    let Some(pc) = data.get("pc_requirements") else {
        return Ok(RequirementSet::default());
    };
    let parse_side = |side: &str| -> Option<ParsedSpec> {
        let html = pc.get(side).and_then(JsonValue::as_str)?;
        if html.trim().is_empty() {
            return None;
        }
        Some(parse_requirement_text(&strip_html(html)))
    };
    Ok(RequirementSet {
        minimum: parse_side("minimum"),
        recommended: parse_side("recommended"),
    })
}

// ---------------------------------------------------------------------------
// Tier scores for fuzzy GPU/CPU names
// ---------------------------------------------------------------------------

/// First plausible model number (3-5 consecutive digits) in a name.
fn model_number(lower: &str) -> Option<u32> {
    let mut current = String::new();
    for c in lower.chars().chain(std::iter::once(' ')) {
        if c.is_ascii_digit() {
            current.push(c);
        } else {
            if current.len() >= 3 {
                if let Ok(value) = current.parse::<u32>() {
                    return Some(value);
                }
            }
            current.clear();
        }
    }
    None
}

/// Coarse GPU tier (higher is faster) from a marketing name. `None`
/// when the name carries no recognizable model.
pub fn gpu_score(name: &str) -> Option<i32> {
    let lower = name.to_lowercase();
    // Integrated graphics first: their "model" numbers are not tiers.
    if lower.contains("iris xe") {
        return Some(14);
    }
    if lower.contains("iris plus") || lower.contains("iris pro") {
        return Some(12);
    }
    if lower.contains("uhd graphics") {
        return Some(if lower.contains("770") || lower.contains("730") {
            9
        } else {
            6
        });
    }
    if lower.contains("hd graphics") || lower.contains("hd4000") || lower.contains("hd 4000") {
        return Some(4);
    }
    if lower.contains("radeon graphics") && !lower.contains("rx ") && !lower.contains("radeon rx") {
        return Some(11);
    }
    if lower.contains("vega") && !lower.contains("rx ") {
        return Some(12);
    }

    let model = model_number(&lower)?;
    let laptop_adjust = if lower.contains("laptop") { 8 } else { 0 };
    let scored: i32 = if lower.contains("rtx") {
        match model {
            4090 => 100,
            4080 => 96,
            4070 => 90,
            4060 => 82,
            3090 => 94,
            3080 => 87,
            3070 => 78,
            3060 => 70,
            3050 => 56,
            2080 => 74,
            2070 => 65,
            2060 => 58,
            // Unlisted RTX number: interpolate by generation.
            m if (4000..5000).contains(&m) => 70 + ((m - 4000) / 100) as i32,
            m if (3000..4000).contains(&m) => 56 + ((m - 3000) / 100) as i32,
            _ => 55,
        }
    } else if lower.contains("gtx") || lower.contains("geforce") {
        if model == 1660 && lower.contains("ti") {
            50
        } else {
            match model {
                1080 => 66,
                1070 => 52,
                1060 => 38,
                1050 => {
                    if lower.contains("ti") {
                        30
                    } else {
                        26
                    }
                }
                1650 => 34,
                1660 => 46,
                980 => 55,
                970 => 44,
                960 => 36,
                m if (1600..1700).contains(&m) => 30 + ((m - 1600) / 20) as i32,
                m if (1000..1100).contains(&m) => 18 + ((m - 1000) / 12) as i32,
                m if (900..1000).contains(&m) => 30 + ((m - 900) / 15) as i32,
                _ => 20,
            }
        }
    } else if lower.contains("arc") {
        match model {
            770 => 66,
            750 => 62,
            380 => 40,
            310 => 24,
            _ => 30,
        }
    } else if lower.contains("rx") || lower.contains("radeon") {
        match model {
            7900 => 97,
            7800 => 90,
            7700 => 82,
            7600 => 72,
            6950 => 92,
            6900 => 90,
            6800 => 79,
            6700 => 66,
            6650 => 58,
            6600 => 56,
            6500 => 40,
            5700 => 54,
            5600 => 46,
            5500 => 36,
            590 => 30,
            580 => 28,
            570 => 24,
            480 => 26,
            470 => 22,
            m if (7000..8000).contains(&m) => 62 + ((m - 7000) / 40) as i32,
            m if (6000..7000).contains(&m) => 48 + ((m - 6000) / 50) as i32,
            m if (5000..6000).contains(&m) => 30 + ((m - 5000) / 60) as i32,
            m if (400..600).contains(&m) => 18 + ((m - 400) / 25) as i32,
            _ => 30,
        }
    } else {
        return None;
    };
    Some((scored - laptop_adjust).max(1))
}

/// Effective GPU requirement score: when alternatives are listed
/// ("GTX 1060 / RX 580"), either card suffices, so the lower score
/// is the requirement.
fn requirement_gpu_score(gpu_text: &str) -> Option<i32> {
    let mut best: Option<i32> = None;
    for part in gpu_text.split('/') {
        if let Some(score) = gpu_score(part) {
            best = Some(match best {
                Some(existing) => existing.min(score),
                None => score,
            });
        }
    }
    best.or_else(|| gpu_score(gpu_text))
}

/// Coarse CPU tier (higher is faster) from a marketing name.
pub fn cpu_score(name: &str) -> Option<i32> {
    let lower = name.to_lowercase();
    let base: i32 = if lower.contains("core i9")
        || lower.contains("ryzen 9")
        || lower.contains("threadripper")
    {
        20
    } else if lower.contains("core i7") || lower.contains("ryzen 7") {
        14
    } else if lower.contains("core i5") || lower.contains("ryzen 5") {
        7
    } else if lower.contains("core i3") || lower.contains("ryzen 3") {
        0
    } else if lower.contains("pentium") || lower.contains("celeron") || lower.contains("athlon") {
        -6
    } else if lower.contains("core 2") || lower.contains("dual-core") && !lower.contains("core i") {
        -10
    } else {
        return None;
    };
    let generation: i32 = match model_number(&lower) {
        Some(model) if model >= 10_000 => (model / 1_000) as i32, // i5-12400 -> 12
        // Ryzen numbering lags Intel generations by roughly five
        // (Ryzen 5 5600 ~= Intel 10th generation).
        Some(model) if (1_000..10_000).contains(&model) && lower.contains("ryzen") => {
            (model / 1_000) as i32 + 5
        }
        Some(model) if model >= 1_000 => (model / 1_000) as i32, // i5-8700 -> 8
        _ => 7, // Bare tier name ("Intel Core i5"): assume a mid generation.
    };
    let mut score = base + generation * 2;
    if lower.contains("8-core") || lower.contains("eight") {
        score += 2;
    }
    Some(score.max(1))
}

/// Effective CPU requirement score (alternatives separated by '/').
fn requirement_cpu_score(cpu_text: &str) -> Option<i32> {
    let mut best: Option<i32> = None;
    for part in cpu_text.split('/') {
        if let Some(score) = cpu_score(part) {
            best = Some(match best {
                Some(existing) => existing.min(score),
                None => score,
            });
        }
    }
    best.or_else(|| cpu_score(cpu_text))
}

// ---------------------------------------------------------------------------
// Hardware profile + verdict
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct HardwareProfile {
    pub cpu_name: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu_name: Option<String>,
    pub vram_gb: Option<f64>,
}

impl HardwareProfile {
    /// Extracts the comparison inputs from a telemetry snapshot.
    /// Missing/unavailable readings stay `None` (never fabricated).
    pub fn from_snapshot(snapshot: &TelemetrySnapshot) -> Self {
        let cpu_name = snapshot
            .devices
            .iter()
            .find(|d| d.class == DeviceClass::Cpu && d.status == DeviceStatus::Available)
            .map(|d| d.name.clone());
        let gpu_name = snapshot
            .devices
            .iter()
            .find(|d| d.class == DeviceClass::Gpu && d.status == DeviceStatus::Available)
            .map(|d| d.name.clone());
        let numeric_gb = |sensor_id: &str| -> Option<f64> {
            snapshot
                .readings
                .iter()
                .find(|r| r.sensor_id == sensor_id)
                .and_then(|r| r.value.filter(|v| v.is_finite() && *v > 0.0))
                .map(|bytes| bytes / 1_073_741_824.0)
        };
        let ram_gb = numeric_gb("memory.physical_total");
        let vram_gb = snapshot
            .readings
            .iter()
            .find(|r| r.device_id.starts_with("gpu:") && r.display_name == "GPU memory total")
            .and_then(|r| r.value.filter(|v| v.is_finite() && *v > 0.0))
            .map(|bytes| bytes / 1_073_741_824.0);
        Self {
            cpu_name,
            ram_gb,
            gpu_name,
            vram_gb,
        }
    }

    pub fn has_any(&self) -> bool {
        self.cpu_name.is_some() || self.ram_gb.is_some() || self.gpu_name.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    ProbablySmooth,
    ProbablyRough,
    Unknown,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Self::ProbablySmooth => "likely smooth",
            Self::ProbablyRough => "likely rough",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Comparison {
    aspect: &'static str,
    meets: u8, // 2 recommended, 1 minimum only, 0 below minimum
}

fn compare_numeric(
    aspect: &'static str,
    hw: Option<f64>,
    min: Option<f64>,
    rec: Option<f64>,
) -> Option<Comparison> {
    let (hw, min) = (hw?, min?);
    let rec = rec.unwrap_or(min);
    let meets = if hw >= rec {
        2
    } else if hw >= min {
        1
    } else {
        0
    };
    Some(Comparison { aspect, meets })
}

fn compare_score(
    aspect: &'static str,
    hw: Option<i32>,
    min: Option<i32>,
    rec: Option<i32>,
    tolerance: i32,
) -> Option<Comparison> {
    let (hw, min) = (hw?, min?);
    let rec = rec.unwrap_or(min);
    let meets = if hw + tolerance >= rec {
        2
    } else if hw + tolerance >= min {
        1
    } else {
        0
    };
    Some(Comparison { aspect, meets })
}

/// Compares detected hardware with a requirement set (R3). The result
/// is a suggestion: aspects that cannot be scored (unknown models,
/// missing readings) are skipped, and when nothing can be compared
/// the verdict is Unknown.
pub fn recommend(hw: &HardwareProfile, requirements: &RequirementSet) -> (Verdict, String) {
    let Some(min) = requirements.minimum_spec() else {
        return (
            Verdict::Unknown,
            "no published requirements to compare against".to_owned(),
        );
    };
    let rec = requirements.recommended_spec();

    let mut comparisons: Vec<Comparison> = Vec::new();
    if let Some(c) = compare_score(
        "GPU",
        hw.gpu_name.as_deref().and_then(gpu_score),
        min.gpu.as_deref().and_then(requirement_gpu_score),
        rec.and_then(|r| r.gpu.as_deref())
            .and_then(requirement_gpu_score),
        0,
    ) {
        comparisons.push(c);
    }
    if let Some(c) = compare_numeric("VRAM", hw.vram_gb, min.vram_gb, rec.and_then(|r| r.vram_gb)) {
        comparisons.push(c);
    }
    if let Some(c) = compare_score(
        "CPU",
        hw.cpu_name.as_deref().and_then(cpu_score),
        min.cpu.as_deref().and_then(requirement_cpu_score),
        rec.and_then(|r| r.cpu.as_deref())
            .and_then(requirement_cpu_score),
        5,
    ) {
        comparisons.push(c);
    }
    if let Some(c) = compare_numeric("RAM", hw.ram_gb, min.ram_gb, rec.and_then(|r| r.ram_gb)) {
        comparisons.push(c);
    }

    if comparisons.is_empty() {
        return (
            Verdict::Unknown,
            "your hardware or the requirements could not be identified well enough to compare"
                .to_owned(),
        );
    }
    let below: Vec<&str> = comparisons
        .iter()
        .filter(|c| c.meets == 0)
        .map(|c| c.aspect)
        .collect();
    if !below.is_empty() {
        return (
            Verdict::ProbablyRough,
            format!("below the minimum on: {}", below.join(", ")),
        );
    }
    let minimum_only: Vec<&str> = comparisons
        .iter()
        .filter(|c| c.meets == 1)
        .map(|c| c.aspect)
        .collect();
    if !minimum_only.is_empty() {
        return (
            Verdict::ProbablyRough,
            format!(
                "meets the minimum, but not the recommended level, on: {}",
                minimum_only.join(", ")
            ),
        );
    }
    (
        Verdict::ProbablySmooth,
        "meets or exceeds the recommended level on every checked part".to_owned(),
    )
}

// ---------------------------------------------------------------------------
// Manual specs for standalone games (R4)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ManualGameSpec {
    pub cpu: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu: Option<String>,
    pub vram_gb: Option<f64>,
    pub storage_gb: Option<f64>,
}

impl ManualGameSpec {
    /// A manual spec acts as both minimum and recommended (it is the
    /// user's own statement of what the game needs).
    pub fn to_requirement_set(&self) -> RequirementSet {
        let spec = ParsedSpec {
            cpu: self.cpu.clone(),
            ram_gb: self.ram_gb,
            gpu: self.gpu.clone(),
            vram_gb: self.vram_gb,
            storage_gb: self.storage_gb,
        };
        RequirementSet {
            minimum: Some(spec.clone()),
            recommended: Some(spec),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.cpu.as_deref().map(str::trim).unwrap_or("").is_empty()
            && self.gpu.as_deref().map(str::trim).unwrap_or("").is_empty()
            && self.ram_gb.is_none()
            && self.vram_gb.is_none()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ManualSpecs {
    #[serde(default)]
    pub specs: BTreeMap<String, ManualGameSpec>,
}

impl ManualSpecs {
    pub fn load() -> Self {
        manual_specs_path()
            .and_then(|path| crate::store::load_toml(&path))
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = manual_specs_path()
            .ok_or_else(|| "could not determine the application data directory".to_owned())?;
        crate::store::save_toml_atomic(&path, self)
    }

    pub fn get(&self, game_id: &str) -> Option<&ManualGameSpec> {
        self.specs.get(game_id)
    }

    pub fn set(&mut self, game_id: &str, spec: ManualGameSpec) {
        if spec.is_empty() {
            self.specs.remove(game_id);
        } else {
            self.specs.insert(game_id.to_owned(), spec);
        }
    }
}

pub fn manual_specs_path() -> Option<PathBuf> {
    crate::store::app_data_file(MANUAL_SPECS_FILE_NAME)
}

// ---------------------------------------------------------------------------
// Steam requirements cache (R1)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedRequirements {
    pub fetched_at_epoch: i64,
    pub minimum: Option<ParsedSpec>,
    pub recommended: Option<ParsedSpec>,
}

impl CachedRequirements {
    pub fn to_requirement_set(&self) -> RequirementSet {
        RequirementSet {
            minimum: self.minimum.clone(),
            recommended: self.recommended.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SteamRequirementsCache {
    #[serde(default)]
    pub entries: BTreeMap<u32, CachedRequirements>,
}

impl SteamRequirementsCache {
    pub fn load() -> Self {
        req_cache_path()
            .and_then(|path| crate::store::load_toml(&path))
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = req_cache_path()
            .ok_or_else(|| "could not determine the application data directory".to_owned())?;
        crate::store::save_toml_atomic(&path, self)
    }

    /// Cached requirements for an appid when present and still fresh.
    pub fn fresh(&self, appid: u32, now_epoch: i64) -> Option<&CachedRequirements> {
        let entry = self.entries.get(&appid)?;
        if now_epoch.saturating_sub(entry.fetched_at_epoch) < REQ_CACHE_MAX_AGE_SECS
            && entry.fetched_at_epoch <= now_epoch
        {
            Some(entry)
        } else {
            None
        }
    }

    /// Any cached entry regardless of age (offline fallback).
    pub fn stale(&self, appid: u32) -> Option<&CachedRequirements> {
        self.entries.get(&appid)
    }

    pub fn insert(&mut self, appid: u32, set: RequirementSet, now_epoch: i64) {
        self.entries.insert(
            appid,
            CachedRequirements {
                fetched_at_epoch: now_epoch,
                minimum: set.minimum,
                recommended: set.recommended,
            },
        );
    }
}

pub fn req_cache_path() -> Option<PathBuf> {
    crate::store::app_data_file(REQ_CACHE_FILE_NAME)
}

// ---------------------------------------------------------------------------
// Fetching (Windows WinHTTP; honestly unavailable elsewhere)
// ---------------------------------------------------------------------------

/// Fetches the raw `appdetails` JSON body for an appid from the Steam
/// Store API with short timeouts. Any failure (offline, TLS, HTTP
/// error) is an `Err`; callers fall back to cache/Unknown (R1).
pub fn fetch_app_details_text(appid: u32) -> Result<String, String> {
    if appid == 0 {
        return Err("invalid Steam appid 0".to_owned());
    }
    #[cfg(windows)]
    {
        windows::fetch_app_details_text(appid)
    }
    #[cfg(not(windows))]
    {
        let _ = appid;
        Err("fetching Steam requirements over HTTPS is only implemented on Windows".to_owned())
    }
}

#[cfg(windows)]
mod windows {
    use windows_sys::Win32::{
        Foundation::{GetLastError, HANDLE},
        Networking::WinHttp::{
            WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
            WinHttpQueryDataAvailable, WinHttpQueryHeaders, WinHttpReadData,
            WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
        },
    };

    const WINHTTP_ACCESS_TYPE_NO_PROXY: u32 = 1;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;

    /// `HINTERNET`; windows-sys does not re-export the alias here.
    type HInternet = *mut std::ffi::c_void;

    struct InternetHandle(HInternet);

    impl Drop for InternetHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: handle came from a WinHttp create call above.
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
                self.0 = std::ptr::null_mut();
            }
        }
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn last_error(action: &str) -> String {
        format!("{action} failed (Win32 error {})", unsafe {
            GetLastError()
        })
    }

    pub(super) fn fetch_app_details_text(appid: u32) -> Result<String, String> {
        let agent = wide("TITAN Control/0.1");
        // SAFETY: agent buffer outlives the call; null proxy/referer
        // pointers per the WinHttp contract.
        let session = InternetHandle(unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_NO_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                0,
            )
        });
        if session.0.is_null() {
            return Err(last_error("WinHttpOpen"));
        }
        // Short timeouts (R1): never let one game block the UI thread
        // (this runs on a background thread anyway).
        // SAFETY: session handle is live.
        unsafe {
            WinHttpSetTimeouts(session.0, 5_000, 5_000, 5_000, 8_000);
        }
        let host = wide("store.steampowered.com");
        // SAFETY: host buffer outlives the call; port 443 for HTTPS.
        let connect = InternetHandle(unsafe { WinHttpConnect(session.0, host.as_ptr(), 443, 0) });
        if connect.0.is_null() {
            return Err(last_error("WinHttpConnect"));
        }
        let verb = wide("GET");
        let path = wide(&format!("/api/appdetails?appids={appid}"));
        // SAFETY: buffers outlive the call; WINHTTP_FLAG_SECURE selects
        // HTTPS on the 443 connection.
        let request = InternetHandle(unsafe {
            WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                path.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        });
        if request.0.is_null() {
            return Err(last_error("WinHttpOpenRequest"));
        }
        // SAFETY: no optional headers/body; lengths are zero.
        let sent = unsafe {
            WinHttpSendRequest(
                request.0,
                std::ptr::null(),
                0,
                std::ptr::null_mut(),
                0,
                0,
                0,
            )
        };
        if sent == 0 {
            return Err(last_error("WinHttpSendRequest"));
        }
        // SAFETY: response may now be read from the request handle.
        if unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) } == 0 {
            return Err(last_error("WinHttpReceiveResponse"));
        }
        let mut status: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let mut index: u32 = 0;
        // SAFETY: status/size/index are writable out-params; the
        // numeric flag makes the buffer a single DWORD.
        let queried = unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                &mut status as *mut u32 as *mut std::ffi::c_void,
                &mut size,
                &mut index,
            )
        };
        if queried == 0 {
            return Err(last_error("WinHttpQueryHeaders"));
        }
        if status != 200 {
            return Err(format!("Steam Store returned HTTP {status}"));
        }
        let mut body: Vec<u8> = Vec::new();
        loop {
            let mut available: u32 = 0;
            // SAFETY: out-param points at writable storage.
            if unsafe { WinHttpQueryDataAvailable(request.0, &mut available) } == 0 {
                return Err(last_error("WinHttpQueryDataAvailable"));
            }
            if available == 0 {
                break;
            }
            let mut chunk = vec![0u8; available as usize];
            let mut read: u32 = 0;
            // SAFETY: chunk buffer capacity matches the byte count.
            let ok = unsafe {
                WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr() as *mut std::ffi::c_void,
                    available,
                    &mut read,
                )
            };
            if ok == 0 {
                return Err(last_error("WinHttpReadData"));
            }
            if read == 0 {
                break;
            }
            chunk.truncate(read as usize);
            body.extend_from_slice(&chunk);
            if body.len() > 16 * 1024 * 1024 {
                return Err("Steam response exceeded 16 MiB sanity limit".to_owned());
            }
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    #[allow(dead_code)]
    fn _handle_type(_: HANDLE) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPDETAILS_FIXTURE: &str = r#"{
  "730": {
    "success": true,
    "data": {
      "type": "game",
      "name": "Counter-Strike 2",
      "pc_requirements": {
        "minimum": "<strong>Minimum:</strong><br><ul class=\"bb_ul\"><li><strong>OS:</strong> Windows 10 (64-bit)</li><li><strong>Processor:</strong> Intel Core i5-7500 / AMD Ryzen 3 1300X</li><li><strong>Memory:</strong> 8 GB RAM</li><li><strong>Graphics:</strong> NVIDIA GeForce GTX 1060 6GB / AMD Radeon RX 580 8GB</li><li><strong>DirectX:</strong> Version 12</li><li><strong>Storage:</strong> 85 GB available space</li></ul>",
        "recommended": "<strong>Recommended:</strong><br><ul class=\"bb_ul\"><li><strong>OS:</strong> Windows 11 (64-bit)</li><li><strong>Processor:</strong> Intel Core i7-9700K / AMD Ryzen 7 3700X</li><li><strong>Memory:</strong> 16 GB RAM</li><li><strong>Graphics:</strong> NVIDIA GeForce RTX 3060 12GB / AMD Radeon RX 6700 XT 12GB</li><li><strong>DirectX:</strong> Version 12</li><li><strong>Storage:</strong> 85 GB available space</li></ul>"
      }
    }
  }
}"#;

    #[test]
    fn parses_pc_requirements_from_appdetails_fixture() {
        let set = parse_app_requirements(APPDETAILS_FIXTURE, 730).expect("fixture parses");
        let min = set.minimum.expect("minimum present");
        assert!(min.cpu.as_deref().unwrap().contains("i5-7500"));
        assert_eq!(min.ram_gb, Some(8.0));
        assert!(min.gpu.as_deref().unwrap().contains("GTX 1060"));
        assert_eq!(min.vram_gb, Some(6.0));
        assert_eq!(min.storage_gb, Some(85.0));
        let rec = set.recommended.expect("recommended present");
        assert!(rec.cpu.as_deref().unwrap().contains("i7-9700K"));
        assert_eq!(rec.ram_gb, Some(16.0));
        assert!(rec.gpu.as_deref().unwrap().contains("RTX 3060"));
        assert_eq!(rec.vram_gb, Some(12.0));
    }

    #[test]
    fn appdetails_failures_are_errors_not_panics() {
        assert!(parse_app_requirements(r#"{"730":{"success":false}}"#, 730).is_err());
        assert!(parse_app_requirements(r#"{"999":{"success":true,"data":{}}}"#, 730).is_err());
        assert!(parse_app_requirements("not json", 730).is_err());
        // No pc_requirements is an honest empty set, not an error.
        let empty = parse_app_requirements(r#"{"730":{"success":true,"data":{"name":"X"}}}"#, 730)
            .expect("empty requirements ok");
        assert!(!empty.has_any());
    }

    #[test]
    fn size_parsing_covers_mb_gb_and_tb() {
        assert_eq!(first_size_gb("Memory: 16 GB RAM"), Some(16.0));
        assert_eq!(first_size_gb("16384 MB"), Some(16.0));
        assert_eq!(first_size_gb("1.5 TB"), Some(1536.0));
        assert_eq!(first_size_gb("Version 12"), None);
        assert_eq!(parse_vram_gb("NVIDIA GeForce RTX 3060 12GB"), Some(12.0));
        assert_eq!(parse_vram_gb("GTX 1060 6GB / RX 580 8GB"), Some(6.0));
        assert_eq!(parse_vram_gb("NVIDIA GeForce RTX 4070"), None);
    }

    #[test]
    fn gpu_scores_rank_known_models() {
        let rtx4090 = gpu_score("NVIDIA GeForce RTX 4090").unwrap();
        let rtx3060 = gpu_score("NVIDIA GeForce RTX 3060").unwrap();
        let gtx1060 = gpu_score("NVIDIA GeForce GTX 1060 6GB").unwrap();
        let iris = gpu_score("Intel Iris Xe Graphics").unwrap();
        assert!(rtx4090 > rtx3060 && rtx3060 > gtx1060 && gtx1060 > iris);
        assert_eq!(gpu_score("Mystery Accelerator XYZ-9000 Ultra"), None);
        // Laptop variants score below their desktop namesakes.
        let laptop = gpu_score("NVIDIA GeForce RTX 4060 Laptop GPU").unwrap();
        let desktop = gpu_score("NVIDIA GeForce RTX 4060").unwrap();
        assert!(laptop < desktop);
    }

    #[test]
    fn cpu_scores_rank_known_models() {
        let i7 = cpu_score("Intel Core i7-9700K").unwrap();
        let i5_new = cpu_score("Intel Core i5-12400F").unwrap();
        let i5_bare = cpu_score("Intel Core i5").unwrap();
        let ryzen = cpu_score("AMD Ryzen 5 5600X").unwrap();
        assert!(i7 > i5_new && i5_new > i5_bare);
        assert!(ryzen > i5_bare);
        assert_eq!(cpu_score("Fictional Chip 9000"), None);
    }

    fn fixture_set() -> RequirementSet {
        parse_app_requirements(APPDETAILS_FIXTURE, 730).expect("fixture")
    }

    fn hardware(cpu: &str, ram_gb: f64, gpu: &str, vram_gb: f64) -> HardwareProfile {
        HardwareProfile {
            cpu_name: Some(cpu.to_owned()),
            ram_gb: Some(ram_gb),
            gpu_name: Some(gpu.to_owned()),
            vram_gb: Some(vram_gb),
        }
    }

    #[test]
    fn verdict_boundaries_recommended_minimum_below_unknown() {
        let set = fixture_set();
        // Exactly at recommended on every checked aspect.
        let (verdict, _) = recommend(
            &hardware("Intel Core i7-9700K", 16.0, "NVIDIA GeForce RTX 3060", 12.0),
            &set,
        );
        assert_eq!(verdict, Verdict::ProbablySmooth);
        // Exactly at minimum: runs, but only at the rough level.
        let (verdict, detail) = recommend(
            &hardware("Intel Core i5-7500", 8.0, "NVIDIA GeForce GTX 1060", 6.0),
            &set,
        );
        assert_eq!(verdict, Verdict::ProbablyRough);
        assert!(detail.contains("minimum"));
        // Below minimum on GPU/RAM.
        let (verdict, detail) = recommend(
            &hardware("Intel Core i5-7500", 4.0, "Intel UHD Graphics 620", 1.0),
            &set,
        );
        assert_eq!(verdict, Verdict::ProbablyRough);
        assert!(detail.contains("below the minimum"));
        // Nothing identifiable: unknown, never a guess.
        let (verdict, _) = recommend(&HardwareProfile::default(), &set);
        assert_eq!(verdict, Verdict::Unknown);
        // No requirements at all: unknown.
        let (verdict, _) = recommend(
            &hardware("Intel Core i7-9700K", 16.0, "NVIDIA GeForce RTX 3060", 12.0),
            &RequirementSet::default(),
        );
        assert_eq!(verdict, Verdict::Unknown);
    }

    #[test]
    fn verdict_uses_the_lower_alternative_in_requirement_lists() {
        // Recommended lists RTX 3060 / RX 6700 XT; an RX 580-class card
        // (min-tier) must not pass as recommended.
        let set = fixture_set();
        let (verdict, _) = recommend(
            &hardware("Intel Core i7-9700K", 32.0, "AMD Radeon RX 580", 8.0),
            &set,
        );
        assert_eq!(verdict, Verdict::ProbablyRough);
    }

    #[test]
    fn manual_spec_becomes_a_requirement_set() {
        let manual = ManualGameSpec {
            cpu: Some("Intel Core i5-10400F".to_owned()),
            ram_gb: Some(16.0),
            gpu: Some("NVIDIA GeForce GTX 1660 SUPER".to_owned()),
            vram_gb: Some(6.0),
            storage_gb: None,
        };
        let set = manual.to_requirement_set();
        let (verdict, _) = recommend(
            &hardware(
                "Intel Core i5-10400F",
                16.0,
                "NVIDIA GeForce GTX 1660 SUPER",
                8.0,
            ),
            &set,
        );
        assert_eq!(verdict, Verdict::ProbablySmooth);
        assert!(ManualGameSpec::default().is_empty());
    }

    #[test]
    fn requirements_cache_freshness_and_round_trip() {
        let mut cache = SteamRequirementsCache::default();
        let set = fixture_set();
        cache.insert(730, set_fixture_clone(&set), 10_000);
        assert!(cache.fresh(730, 10_000 + 60).is_some());
        assert!(
            cache
                .fresh(730, 10_000 + REQ_CACHE_MAX_AGE_SECS + 60)
                .is_none()
        );
        assert!(cache.stale(730).is_some());
        assert!(cache.fresh(999, 10_000).is_none());

        let dir = std::env::temp_dir().join(format!(
            "titan-reqcache-test-{}-{}",
            std::process::id(),
            crate::store::now_epoch_secs()
        ));
        let path = dir.join(REQ_CACHE_FILE_NAME);
        crate::store::save_toml_atomic(&path, &cache).expect("cache saves");
        let loaded: SteamRequirementsCache = crate::store::load_toml(&path).expect("cache loads");
        assert_eq!(loaded.fresh(730, 10_060).unwrap().fetched_at_epoch, 10_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn set_fixture_clone(set: &RequirementSet) -> RequirementSet {
        RequirementSet {
            minimum: set.minimum.clone(),
            recommended: set.recommended.clone(),
        }
    }

    #[test]
    fn manual_specs_round_trip_and_clear_on_empty() {
        let dir = std::env::temp_dir().join(format!(
            "titan-manualspec-test-{}-{}",
            std::process::id(),
            crate::store::now_epoch_secs()
        ));
        let path = dir.join(MANUAL_SPECS_FILE_NAME);
        let mut specs = ManualSpecs::default();
        specs.set(
            "exe:e:/games/indie/indie.exe",
            ManualGameSpec {
                cpu: None,
                ram_gb: Some(8.0),
                gpu: Some("NVIDIA GeForce GTX 1050 Ti".to_owned()),
                vram_gb: Some(4.0),
                storage_gb: None,
            },
        );
        crate::store::save_toml_atomic(&path, &specs).expect("specs save");
        let loaded: ManualSpecs = crate::store::load_toml(&path).expect("specs load");
        assert_eq!(
            loaded.get("exe:e:/games/indie/indie.exe").unwrap().ram_gb,
            Some(8.0)
        );
        let mut loaded = loaded;
        loaded.set("exe:e:/games/indie/indie.exe", ManualGameSpec::default());
        assert!(loaded.get("exe:e:/games/indie/indie.exe").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
