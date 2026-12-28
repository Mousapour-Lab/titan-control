//! Game settings recommendation based on detected hardware (Ticket 05).

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fs, path::Path};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SystemSpecs {
    pub cpu_name: Option<String>,
    pub ram_gb: Option<u32>,
    pub gpu_name: Option<String>,
    pub vram_gb: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementsSpec {
    pub cpu: Option<String>,
    pub ram_gb: Option<u32>,
    pub gpu: Option<String>,
    pub vram_gb: Option<u32>,
    pub storage_gb: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcRequirements {
    pub minimum: Option<RequirementsSpec>,
    pub recommended: Option<RequirementsSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompatibilityRating {
    LikelySmooth,
    LikelyStruggling,
    Unknown,
}

impl CompatibilityRating {
    /// UI label is explicitly phrased as a suggestion, never a guarantee.
    pub const fn suggestion_label(self) -> &'static str {
        match self {
            Self::LikelySmooth => "Suggestion: Likely smooth",
            Self::LikelyStruggling => "Suggestion: Likely struggling",
            Self::Unknown => "Suggestion: Unknown",
        }
    }
}

/// Evaluates compatibility between system specs and game requirements.
pub fn evaluate_compatibility(
    specs: &SystemSpecs,
    reqs: &PcRequirements,
) -> CompatibilityRating {
    let Some(sys_ram) = specs.ram_gb else {
        return CompatibilityRating::Unknown;
    };

    if let Some(min) = reqs.minimum.as_ref() {
        if let Some(min_ram) = min.ram_gb
            && sys_ram < min_ram
        {
            return CompatibilityRating::LikelyStruggling;
        }
        if let (Some(sys_vram), Some(min_vram)) = (specs.vram_gb, min.vram_gb)
            && sys_vram < min_vram
        {
            return CompatibilityRating::LikelyStruggling;
        }
    }

    if let Some(rec) = reqs.recommended.as_ref() {
        let ram_ok = rec.ram_gb.is_none_or(|r| sys_ram >= r);
        let vram_ok = match (specs.vram_gb, rec.vram_gb) {
            (Some(s), Some(r)) => s >= r,
            (_, None) => true,
            (None, Some(_)) => false,
        };
        if ram_ok && vram_ok {
            return CompatibilityRating::LikelySmooth;
        }
    }

    if reqs.minimum.is_some() {
        CompatibilityRating::LikelySmooth
    } else {
        CompatibilityRating::Unknown
    }
}

/// Extracts the first integer gigabyte value from a requirement snippet like `"16 GB RAM"`.
pub fn parse_gb_value(text: &str) -> Option<u32> {
    let upper = text.to_ascii_uppercase();
    let idx = upper.find("GB")?;
    let prefix = upper[..idx].trim_end();
    let digits_rev: String = prefix
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits_rev.is_empty() {
        return None;
    }
    let digits: String = digits_rev.chars().rev().collect();
    digits.parse().ok()
}

/// Strips simple HTML tags from Steam `pc_requirements` text.
fn strip_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push('\n');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Parses a plain or HTML Steam requirement block (`minimum` or `recommended`).
pub fn parse_requirement_block(html: &str) -> RequirementsSpec {
    let text = strip_html(html);
    let mut spec = RequirementsSpec::default();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("processor:") {
            let _ = rest;
            spec.cpu = line.split_once(':').map(|(_, v)| v.trim().to_owned());
        } else if lower.starts_with("memory:") {
            spec.ram_gb = parse_gb_value(line);
        } else if lower.starts_with("graphics:") {
            spec.gpu = line.split_once(':').map(|(_, v)| v.trim().to_owned());
            spec.vram_gb = parse_gb_value(line);
        } else if lower.starts_with("storage:") {
            spec.storage_gb = parse_gb_value(line);
        }
    }
    spec
}

/// Offline-safe cache + manual requirements store for standalone exe games.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct RequirementsCache {
    pub entries: HashMap<String, PcRequirements>,
}

impl RequirementsCache {
    pub fn load_from(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)?;
        Ok(toml::from_str(&raw)?)
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let contents = toml::to_string_pretty(self)?;
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, contents)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Returns cached rating when offline or when no API fetch is available.
    pub fn evaluate_offline(&self, game_id: &str, specs: &SystemSpecs) -> CompatibilityRating {
        match self.entries.get(game_id) {
            Some(reqs) => evaluate_compatibility(specs, reqs),
            None => CompatibilityRating::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_steam_requirement_html_block() {
        let html = "<strong>Minimum:</strong><ul><li><strong>Processor:</strong> Intel Core i5</li><li><strong>Memory:</strong> 8 GB RAM</li><li><strong>Graphics:</strong> GTX 1060 6 GB</li><li><strong>Storage:</strong> 50 GB available space</li></ul>";
        let spec = parse_requirement_block(html);
        assert_eq!(spec.cpu.as_deref(), Some("Intel Core i5"));
        assert_eq!(spec.ram_gb, Some(8));
        assert_eq!(spec.vram_gb, Some(6));
        assert_eq!(spec.storage_gb, Some(50));
    }

    #[test]
    fn evaluates_compatibility_boundaries() {
        let reqs = PcRequirements {
            minimum: Some(RequirementsSpec {
                ram_gb: Some(8),
                vram_gb: Some(4),
                ..Default::default()
            }),
            recommended: Some(RequirementsSpec {
                ram_gb: Some(16),
                vram_gb: Some(8),
                ..Default::default()
            }),
        };

        let low = SystemSpecs {
            cpu_name: None,
            ram_gb: Some(4),
            gpu_name: None,
            vram_gb: Some(2),
        };
        assert_eq!(
            evaluate_compatibility(&low, &reqs),
            CompatibilityRating::LikelyStruggling
        );

        let equal_min = SystemSpecs {
            cpu_name: None,
            ram_gb: Some(8),
            gpu_name: None,
            vram_gb: Some(4),
        };
        assert_eq!(
            evaluate_compatibility(&equal_min, &reqs),
            CompatibilityRating::LikelySmooth
        );

        let unknown = SystemSpecs {
            cpu_name: None,
            ram_gb: None,
            gpu_name: None,
            vram_gb: None,
        };
        assert_eq!(
            evaluate_compatibility(&unknown, &reqs),
            CompatibilityRating::Unknown
        );
    }

    #[test]
    fn offline_cache_returns_unknown_when_missing() {
        let cache = RequirementsCache::default();
        let specs = SystemSpecs {
            cpu_name: None,
            ram_gb: Some(16),
            gpu_name: None,
            vram_gb: Some(8),
        };
        assert_eq!(
            cache.evaluate_offline("steam:730", &specs),
            CompatibilityRating::Unknown
        );
        assert!(
            CompatibilityRating::LikelySmooth
                .suggestion_label()
                .starts_with("Suggestion:")
        );
    }
}
