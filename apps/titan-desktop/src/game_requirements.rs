use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HardwareSpecs {
    pub cpu: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu: Option<String>,
    pub vram_gb: Option<f64>,
    pub storage_gb: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PcRequirements {
    pub minimum: HardwareSpecs,
    pub recommended: HardwareSpecs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecommendationLevel {
    LikelySmooth,
    LikelyRough,
    Unknown,
}

impl RecommendationLevel {
    /// Label explicitly states this is a recommendation, not a guarantee.
    pub const fn label(self) -> &'static str {
        match self {
            Self::LikelySmooth => "Recommendation: Likely smooth",
            Self::LikelyRough => "Recommendation: Likely rough",
            Self::Unknown => "Recommendation: Unknown",
        }
    }
}

/// Parses a Steam Store API `appdetails` JSON response fixture into `PcRequirements`.
/// Extracts minimum and recommended CPU, RAM, GPU, VRAM, and Storage fields.
pub fn parse_steam_requirements_json(json: &str) -> Option<PcRequirements> {
    let min_html = extract_html_field(json, "minimum");
    let rec_html = extract_html_field(json, "recommended");
    if min_html.is_none() && rec_html.is_none() {
        return None;
    }
    Some(PcRequirements {
        minimum: min_html
            .as_deref()
            .map(parse_requirements_html)
            .unwrap_or_default(),
        recommended: rec_html
            .as_deref()
            .map(parse_requirements_html)
            .unwrap_or_default(),
    })
}

fn extract_html_field(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\":\"");
    let start = json.find(&needle)? + needle.len();
    let rest = &json[start..];
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(esc) = chars.next() {
                match esc {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    other => out.push(other),
                }
            }
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

/// Parses Steam HTML requirement fragments like:
/// `<strong>Memory:</strong> 16 GB RAM<br>`
pub fn parse_requirements_html(html: &str) -> HardwareSpecs {
    let text = strip_html_tags(html);
    let mut specs = HardwareSpecs::default();

    for line in text.lines() {
        let line = line.trim();
        let lower = line.to_ascii_lowercase();
        if let Some(val) = strip_prefix_ci(line, &lower, "processor:") {
            specs.cpu = Some(val.to_owned());
        } else if let Some(val) = strip_prefix_ci(line, &lower, "memory:") {
            specs.ram_gb = parse_gb_value(val);
        } else if let Some(val) = strip_prefix_ci(line, &lower, "graphics:") {
            specs.gpu = Some(val.to_owned());
            if let Some(vram) = parse_gb_value(val) {
                specs.vram_gb = Some(vram);
            }
        } else if let Some(val) = strip_prefix_ci(line, &lower, "storage:") {
            specs.storage_gb = parse_gb_value(val);
        }
    }

    specs
}

fn strip_prefix_ci<'a>(orig: &'a str, lower: &str, prefix: &str) -> Option<&'a str> {
    if lower.starts_with(prefix) {
        Some(orig[prefix.len()..].trim())
    } else {
        None
    }
}

fn strip_html_tags(html: &str) -> String {
    let normalized = html
        .replace("<br>", "\n")
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("</li>", "\n");
    let mut out = String::with_capacity(normalized.len());
    let mut in_tag = false;
    for ch in normalized.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn parse_gb_value(text: &str) -> Option<f64> {
    let lower = text.to_ascii_lowercase();
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
        .filter(|t| !t.is_empty())
        .collect();
    for window in tokens.windows(2) {
        if window[1] == "gb" || window[1] == "gib" {
            if let Ok(val) = window[0].parse::<f64>() {
                return Some(val);
            }
        } else if window[1] == "mb" || window[1] == "mib" {
            if let Ok(val) = window[0].parse::<f64>() {
                return Some(val / 1024.0);
            }
        }
    }
    // Handle combined tokens like "8gb" or "16gb"
    for token in tokens {
        if let Some(num) = token.strip_suffix("gb").or_else(|| token.strip_suffix("gib")) {
            if let Ok(val) = num.parse::<f64>() {
                return Some(val);
            }
        }
    }
    None
}

/// Compares detected hardware against game requirements and produces a
/// three-level recommendation (never definitive).
pub fn evaluate_recommendation(
    hardware: &HardwareSpecs,
    reqs: &PcRequirements,
) -> RecommendationLevel {
    let Some(hw_ram) = hardware.ram_gb else {
        return RecommendationLevel::Unknown;
    };

    // Check minimum RAM requirement if present.
    let min_ram = reqs.minimum.ram_gb;
    let rec_ram = reqs.recommended.ram_gb;

    if min_ram.is_none() && rec_ram.is_none() {
        return RecommendationLevel::Unknown;
    }

    if let Some(min) = min_ram {
        if hw_ram < min {
            return RecommendationLevel::LikelyRough;
        }
    }

    // If VRAM is known on both sides, compare against minimum VRAM.
    if let (Some(hw_vram), Some(min_vram)) = (hardware.vram_gb, reqs.minimum.vram_gb) {
        if hw_vram < min_vram {
            return RecommendationLevel::LikelyRough;
        }
    }

    if let Some(rec) = rec_ram {
        if hw_ram >= rec {
            if let (Some(hw_vram), Some(rec_vram)) = (hardware.vram_gb, reqs.recommended.vram_gb) {
                if hw_vram < rec_vram {
                    return RecommendationLevel::LikelyRough;
                }
            }
            return RecommendationLevel::LikelySmooth;
        }
        // Meets minimum but below recommended: still playable/rough depending on margin.
        if let Some(min) = min_ram {
            if hw_ram >= min {
                return RecommendationLevel::LikelySmooth;
            }
        }
    }

    RecommendationLevel::LikelySmooth
}

/// Offline-safe local cache for Steam requirements and manual standalone specs.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct RequirementsCache {
    pub entries: HashMap<String, PcRequirements>,
}

impl RequirementsCache {
    pub fn get(&self, game_id: &str) -> Option<&PcRequirements> {
        self.entries.get(game_id)
    }

    pub fn set_manual(&mut self, game_id: impl Into<String>, reqs: PcRequirements) {
        self.entries.insert(game_id.into(), reqs);
    }

    /// Evaluates a recommendation without network access: uses cache if present,
    /// otherwise gracefully returns `RecommendationLevel::Unknown`.
    pub fn evaluate_offline(&self, game_id: &str, hardware: &HardwareSpecs) -> RecommendationLevel {
        match self.entries.get(game_id) {
            Some(reqs) => evaluate_recommendation(hardware, reqs),
            None => RecommendationLevel::Unknown,
        }
    }

    #[allow(dead_code)]
    pub fn save_toml(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let temp = path.with_extension("toml.tmp");
        std::fs::write(&temp, content)?;
        std::fs::rename(temp, path)
    }

    #[allow(dead_code)]
    pub fn load_toml(path: &Path) -> std::io::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)?;
        toml::from_str(&content)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_STEAM_JSON: &str = r#"{
        "730": {
            "success": true,
            "data": {
                "pc_requirements": {
                    "minimum": "<strong>Minimum:</strong><br><ul class=\"bb_ul\"><li><strong>Processor:</strong> 4 hardware CPU threads</li><li><strong>Memory:</strong> 8 GB RAM</li><li><strong>Graphics:</strong> Video card must be 1 GB</li><li><strong>Storage:</strong> 85 GB available space</li></ul>",
                    "recommended": "<strong>Recommended:</strong><br><ul class=\"bb_ul\"><li><strong>Processor:</strong> Intel Core i5-750</li><li><strong>Memory:</strong> 16 GB RAM</li><li><strong>Graphics:</strong> 4 GB VRAM</li><li><strong>Storage:</strong> 85 GB available space</li></ul>"
                }
            }
        }
    }"#;

    #[test]
    fn parses_steam_api_json_fixture_into_requirements() {
        let reqs = parse_steam_requirements_json(SAMPLE_STEAM_JSON).expect("valid fixture");
        assert_eq!(reqs.minimum.ram_gb, Some(8.0));
        assert_eq!(reqs.minimum.vram_gb, Some(1.0));
        assert_eq!(reqs.minimum.storage_gb, Some(85.0));
        assert_eq!(reqs.recommended.ram_gb, Some(16.0));
        assert_eq!(reqs.recommended.vram_gb, Some(4.0));
        assert!(reqs.minimum.cpu.is_some());
        assert!(reqs.recommended.gpu.is_some());
    }

    #[test]
    fn evaluates_boundary_table_correctly() {
        let reqs = PcRequirements {
            minimum: HardwareSpecs {
                ram_gb: Some(8.0),
                vram_gb: Some(2.0),
                ..Default::default()
            },
            recommended: HardwareSpecs {
                ram_gb: Some(16.0),
                vram_gb: Some(6.0),
                ..Default::default()
            },
        };

        // Below minimum RAM
        let low_ram = HardwareSpecs {
            ram_gb: Some(4.0),
            vram_gb: Some(4.0),
            ..Default::default()
        };
        assert_eq!(
            evaluate_recommendation(&low_ram, &reqs),
            RecommendationLevel::LikelyRough
        );

        // Equal to minimum RAM and VRAM
        let eq_min = HardwareSpecs {
            ram_gb: Some(8.0),
            vram_gb: Some(2.0),
            ..Default::default()
        };
        assert_eq!(
            evaluate_recommendation(&eq_min, &reqs),
            RecommendationLevel::LikelySmooth
        );

        // Above recommended RAM and VRAM
        let high_spec = HardwareSpecs {
            ram_gb: Some(32.0),
            vram_gb: Some(12.0),
            ..Default::default()
        };
        assert_eq!(
            evaluate_recommendation(&high_spec, &reqs),
            RecommendationLevel::LikelySmooth
        );

        // Missing RAM -> Unknown
        let missing_ram = HardwareSpecs::default();
        assert_eq!(
            evaluate_recommendation(&missing_ram, &reqs),
            RecommendationLevel::Unknown
        );

        // Label always uses "Recommendation" phrasing
        assert!(
            RecommendationLevel::LikelySmooth
                .label()
                .contains("Recommendation")
        );
    }

    #[test]
    fn offline_cache_returns_cached_or_unknown_without_crashing() {
        let mut cache = RequirementsCache::default();
        let hw = HardwareSpecs {
            ram_gb: Some(16.0),
            ..Default::default()
        };

        assert_eq!(
            cache.evaluate_offline("steam:730", &hw),
            RecommendationLevel::Unknown
        );

        let manual = PcRequirements {
            minimum: HardwareSpecs {
                ram_gb: Some(8.0),
                ..Default::default()
            },
            recommended: HardwareSpecs {
                ram_gb: Some(16.0),
                ..Default::default()
            },
        };
        cache.set_manual("exe:indie", manual);
        assert_eq!(
            cache.evaluate_offline("exe:indie", &hw),
            RecommendationLevel::LikelySmooth
        );
    }
}
