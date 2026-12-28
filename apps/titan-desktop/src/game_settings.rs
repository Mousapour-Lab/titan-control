//! Recommended game settings from official requirements (ticket 05).
//!
//! Steam requirements come from the Steam Store API and are cached locally;
//! standalone games use a spec the user enters manually. Either way the
//! result is a *suggestion* (پیشنهاد), never a certainty: name-based facts
//! (CPU/GPU model strings) are only reported, while the verdict itself is
//! driven by the numeric dimensions (RAM, VRAM) that can be compared
//! honestly. All network access goes through an injectable fetcher so the
//! no-network behaviour is unit-testable and can never crash the app.

use crate::telemetry::{DeviceClass, DeviceStatus, TelemetrySnapshot};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::{Path, PathBuf},
    time::Duration,
};

/// How long a fetched requirement set is reused before a refresh is due.
pub const REQUIREMENTS_TTL_SECS: u64 = 30 * 86_400;
pub const DEFAULT_FETCH_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DetectedHardware {
    pub cpu_name: Option<String>,
    pub ram_gb: Option<f64>,
    pub gpu_name: Option<String>,
    pub gpu_vram_mb: Option<u32>,
}

impl DetectedHardware {
    /// Builds the comparison input from a telemetry snapshot. Missing
    /// readings stay `None` (unknown), never zero.
    pub fn from_snapshot(snapshot: &TelemetrySnapshot) -> Self {
        let cpu_name = snapshot
            .devices
            .iter()
            .find(|device| {
                device.class == DeviceClass::Cpu && device.status == DeviceStatus::Available
            })
            .map(|device| device.name.clone());
        let gpu_name = snapshot
            .devices
            .iter()
            .find(|device| {
                device.class == DeviceClass::Gpu && device.status == DeviceStatus::Available
            })
            .map(|device| device.name.clone());
        let ram_gb = snapshot
            .reading("memory.physical_total")
            .and_then(|reading| reading.value)
            .filter(|value| value.is_finite() && *value > 0.0)
            .map(|bytes| bytes / 1_073_741_824.0);
        let gpu_vram_mb = snapshot
            .readings
            .iter()
            .find(|reading| {
                reading.device_id.starts_with("gpu:") && reading.display_name == "GPU memory total"
            })
            .and_then(|reading| reading.value)
            .filter(|value| value.is_finite() && *value > 0.0)
            .map(|bytes| (bytes / 1_048_576.0) as u32);
        Self {
            cpu_name,
            ram_gb,
            gpu_name,
            gpu_vram_mb,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SysSpec {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub cpu_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ram_gb: Option<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub gpu_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage_gb: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Requirements {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minimum: Option<SysSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<SysSpec>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    LikelySmooth,
    LikelyNotSmooth,
    Unknown,
}

impl Level {
    pub const fn label(self) -> &'static str {
        match self {
            Self::LikelySmooth => "likely to run smoothly",
            Self::LikelyNotSmooth => "likely NOT to run smoothly",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecommendationDetail {
    pub level: Level,
    pub reasons: Vec<String>,
}

impl RecommendationDetail {
    /// One-line UI label. Always a suggestion, never a certainty (R5).
    pub fn suggestion_line(&self) -> String {
        format!("Suggestion (پیشنهاد): {}", self.level.label())
    }
}

struct Dim {
    name: &'static str,
    unit: &'static str,
    hardware: Option<f64>,
    minimum: Option<f64>,
    recommended: Option<f64>,
}

/// Compares detected hardware with official requirements (R3). Boundary
/// rule: below the minimum is "likely not smooth"; at or above the
/// recommended level (or the minimum when no recommended value exists) on
/// every known numeric dimension is "likely smooth"; everything else —
/// including no data at all — is unknown.
pub fn recommend(hardware: &DetectedHardware, requirements: &Requirements) -> RecommendationDetail {
    let mut reasons: Vec<String> = Vec::new();
    let minimum = requirements.minimum.as_ref();
    let recommended = requirements.recommended.as_ref();
    if minimum.is_none() && recommended.is_none() {
        reasons.push("No official requirements are available for this game.".to_owned());
        return RecommendationDetail {
            level: Level::Unknown,
            reasons,
        };
    }
    let dims = [
        Dim {
            name: "RAM",
            unit: "GB",
            hardware: hardware.ram_gb,
            minimum: minimum.and_then(|spec| spec.ram_gb),
            recommended: recommended.and_then(|spec| spec.ram_gb),
        },
        Dim {
            name: "VRAM",
            unit: "MB",
            hardware: hardware.gpu_vram_mb.map(f64::from),
            minimum: minimum.and_then(|spec| spec.vram_mb.map(f64::from)),
            recommended: recommended.and_then(|spec| spec.vram_mb.map(f64::from)),
        },
    ];

    let mut below_minimum = false;
    let mut known_dims = 0usize;
    let mut meets_bar_everywhere = true;
    for dim in &dims {
        let (Some(hw_value), Some(min_value)) = (dim.hardware, dim.minimum) else {
            if dim.hardware.is_some() {
                reasons.push(format!(
                    "{}: detected, but no minimum is published.",
                    dim.name
                ));
            } else if dim.minimum.is_some() || dim.recommended.is_some() {
                reasons.push(format!("{}: not reported by the provider.", dim.name));
            }
            continue;
        };
        known_dims += 1;
        let bar = dim.recommended.unwrap_or(min_value);
        if hw_value < min_value {
            below_minimum = true;
            meets_bar_everywhere = false;
            reasons.push(format!(
                "{} {hw_value:.0} {} is below the published minimum of {min_value:.0} {}.",
                dim.name, dim.unit, dim.unit
            ));
        } else if hw_value >= bar {
            reasons.push(format!(
                "{} {hw_value:.0} {} meets the {} level ({bar:.0} {}).",
                dim.name,
                dim.unit,
                if dim.recommended.is_some() {
                    "recommended"
                } else {
                    "minimum"
                },
                dim.unit
            ));
        } else {
            meets_bar_everywhere = false;
            reasons.push(format!(
                "{} {hw_value:.0} {} reaches the minimum ({min_value:.0} {}) but not the recommended {} {}.",
                dim.name, dim.unit, dim.unit, bar, dim.unit
            ));
        }
        let _ = dim;
    }

    // CPU/GPU model names are reported honestly but never turn the verdict
    // into a certainty: the store text format cannot be matched reliably.
    match (&hardware.cpu_name, &minimum) {
        (Some(_), Some(spec)) if !spec.cpu_text.is_empty() => {
            reasons.push("CPU model text is published; not string-matched.".to_owned());
        }
        _ => {}
    }
    match (&hardware.gpu_name, &minimum) {
        (Some(_), Some(spec)) if !spec.gpu_text.is_empty() => {
            reasons.push(
                "GPU model text is published; an exact model tier is not inferred.".to_owned(),
            );
        }
        _ => {}
    }

    let level = if below_minimum {
        Level::LikelyNotSmooth
    } else if known_dims > 0 && meets_bar_everywhere {
        Level::LikelySmooth
    } else {
        Level::Unknown
    };
    RecommendationDetail { level, reasons }
}

// ---------------------------------------------------------------------------
// Steam Store parsing (pure)
// ---------------------------------------------------------------------------

/// Finds `"key"` then parses the following JSON string, tolerating the
/// escaped HTML the Store API returns inside requirement blocks.
fn extract_json_string(text: &str, key: &str, after: usize) -> Option<(String, usize)> {
    let needle = format!("\"{key}\"");
    let start = text.get(after..)?.find(&needle)? + after + needle.len();
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() && (bytes[i] == b':' || bytes[i].is_ascii_whitespace()) {
        i += 1;
    }
    if bytes.get(i) != Some(&b'"') {
        return None;
    }
    i += 1;
    let mut value = String::new();
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                return Some((value, i + 1));
            }
            b'\\' => {
                i += 1;
                match bytes.get(i) {
                    Some(b'n') => value.push('\n'),
                    Some(b't') => value.push('\t'),
                    Some(b'r') => value.push('\r'),
                    Some(b'u') => {
                        let hex = text.get(i + 1..i + 5)?;
                        if let Ok(code) = u32::from_str_radix(hex, 16) {
                            if let Some(ch) = char::from_u32(code) {
                                value.push(ch);
                            }
                        }
                        i += 4;
                    }
                    Some(other) => value.push(*other as char),
                    None => break,
                }
                i += 1;
            }
            _ => {
                // Copy one UTF-8 char.
                let ch_len = utf8_len(bytes[i]);
                let end = (i + ch_len).min(bytes.len());
                value.push_str(text.get(i..end)?);
                i = end;
            }
        }
    }
    None
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >= 0xF0 {
        4
    } else if first >= 0xE0 {
        3
    } else if first >= 0xC0 {
        2
    } else {
        1
    }
}

/// Parses requirements out of a Steam Store `appdetails` JSON body for the
/// given appid. Returns `None` when the payload has no usable block.
pub fn parse_steam_requirements(json: &str, appid: u32) -> Option<Requirements> {
    // The payload keys the app object by appid; the requirements live under
    // data.pc_requirements. Locating pc_requirements directly is enough —
    // a missing block (free-to-play apps) yields None.
    let pc_start = json.find("\"pc_requirements\"")?;
    let minimum_html = extract_json_string(json, "minimum", pc_start).map(|(value, _)| value);
    let recommended_html =
        extract_json_string(json, "recommended", pc_start).map(|(value, _)| value);
    let minimum = minimum_html.as_deref().map(parse_requirement_block);
    let recommended = recommended_html.as_deref().map(parse_requirement_block);
    if minimum.is_none() && recommended.is_none() {
        return None;
    }
    let _ = appid; // keyed lookup happens in the caller-selected payload
    Some(Requirements {
        minimum,
        recommended,
    })
}

/// Parses one Steam requirement block (`minimum` / `recommended` HTML).
pub fn parse_requirement_block(html: &str) -> SysSpec {
    let mut spec = SysSpec::default();
    for line in html_to_lines(html) {
        let (label, rest) = match line.split_once(':') {
            Some((label, rest)) => (label.trim().to_lowercase(), rest.trim().to_owned()),
            None => (String::new(), line.clone()),
        };
        if label.contains("processor") || label == "cpu" {
            spec.cpu_text = rest;
        } else if label.contains("vram") || label.contains("video memory") {
            // Before the RAM branch: "vram" itself contains "ram".
            if spec.vram_mb.is_none() {
                spec.vram_mb = find_size_gb(&rest).map(|gb| (gb * 1024.0) as u32);
            }
        } else if label.contains("memory") || label.contains("ram") {
            if spec.ram_gb.is_none() {
                spec.ram_gb = find_size_gb(&rest);
            }
        } else if label.contains("graphics") || label.contains("video") || label.contains("gpu") {
            if spec.gpu_text.is_empty() {
                spec.gpu_text = rest.clone();
            }
            if spec.vram_mb.is_none() {
                spec.vram_mb = find_size_gb(&rest).map(|gb| (gb * 1024.0) as u32);
            }
        } else if label.contains("storage") || label.contains("disk") {
            if spec.storage_gb.is_none() {
                spec.storage_gb = find_size_gb(&rest);
            }
        }
    }
    spec
}

fn html_to_lines(html: &str) -> Vec<String> {
    let lowered_br = html
        .replace("<br />", "\n")
        .replace("<br/>", "\n")
        .replace("<br>", "\n");
    let mut text = String::with_capacity(lowered_br.len());
    let mut in_tag = false;
    for ch in lowered_br.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => text.push(ch),
            _ => {}
        }
    }
    let text = decode_entities(&text);
    text.lines()
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect()
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find(';') else {
            out.push_str(tail);
            break;
        };
        let entity = &tail[1..end];
        let decoded: Option<String> = match entity {
            "nbsp" => Some(" ".to_owned()),
            "amp" => Some("&".to_owned()),
            "lt" => Some("<".to_owned()),
            "gt" => Some(">".to_owned()),
            "quot" => Some("\"".to_owned()),
            "apos" => Some("'".to_owned()),
            _ => entity
                .strip_prefix('#')
                .and_then(|digits| digits.parse::<u32>().ok())
                .and_then(char::from_u32)
                .map(|ch| ch.to_string()),
        };
        match decoded {
            Some(value) => {
                out.push_str(&value);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// First `number + GB/MB/TB` size mentioned in `text`, converted to GB.
pub fn find_size_gb(text: &str) -> Option<f64> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.' || bytes[i] == b',')
        {
            i += 1;
        }
        let number: f64 = match text[start..i].replace(',', ".").parse() {
            Ok(value) => value,
            Err(_) => continue,
        };
        let mut j = i;
        while j < bytes.len() && bytes[j] == b' ' {
            j += 1;
        }
        let unit_ok = |unit: &[u8]| -> Option<f64> {
            if unit.len() < 2 {
                return None;
            }
            let unit = std::str::from_utf8(&unit[..2]).ok()?;
            match unit.to_ascii_uppercase().as_str() {
                "GB" => Some(1.0),
                "MB" => Some(1.0 / 1024.0),
                "TB" => Some(1024.0),
                _ => None,
            }
        };
        let factor = if j + 1 < bytes.len() {
            unit_ok(&bytes[j..j + 2])
        } else {
            None
        };
        if let Some(factor) = factor {
            return Some(number * factor);
        }
        // Not a size (model number): keep scanning after it.
        if i == start {
            i += 1;
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Cache + fetching
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CachedRequirements {
    pub fetched_at_epoch_secs: u64,
    /// User-entered specs are never overwritten by a fetch.
    #[serde(default)]
    pub manual: bool,
    pub requirements: Requirements,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RequirementsCache {
    #[serde(default)]
    pub entries: HashMap<String, CachedRequirements>,
}

impl RequirementsCache {
    pub fn load_from(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
        let temp = {
            let mut name = path.as_os_str().to_owned();
            name.push(format!(".{}.tmp", std::process::id()));
            PathBuf::from(name)
        };
        fs::write(&temp, text)?;
        crate::config::rename_with_retry(&temp, path)
    }

    pub fn get(&self, key: &str) -> Option<&CachedRequirements> {
        self.entries.get(key)
    }

    /// Fresh means present and younger than the TTL; manual entries never
    /// go stale (the user owns them).
    pub fn get_fresh(&self, key: &str, now: u64) -> Option<&CachedRequirements> {
        let entry = self.entries.get(key)?;
        if entry.manual {
            return Some(entry);
        }
        let age = now.saturating_sub(entry.fetched_at_epoch_secs);
        (age < REQUIREMENTS_TTL_SECS).then_some(entry)
    }

    pub fn put(&mut self, key: String, entry: CachedRequirements) {
        self.entries.insert(key, entry);
    }
}

/// One refresh step for a Steam game: returns true when the cache changed.
/// `fetcher` returns the raw Store JSON body; `None` (offline, timeout,
/// redirect loop) leaves the cache untouched so the caller falls back to
/// the previous entry or to Unknown — never a crash (R1).
pub fn refresh_one<F>(
    game_key: &str,
    appid: u32,
    fetcher: &F,
    cache: &mut RequirementsCache,
    now: u64,
) -> bool
where
    F: Fn(u32) -> Option<String>,
{
    if let Some(entry) = cache.get(game_key) {
        if entry.manual {
            return false;
        }
    }
    let Some(body) = fetcher(appid) else {
        return false;
    };
    let Some(requirements) = parse_steam_requirements(&body, appid) else {
        return false;
    };
    cache.put(
        game_key.to_owned(),
        CachedRequirements {
            fetched_at_epoch_secs: now,
            manual: false,
            requirements,
        },
    );
    true
}

/// Suggestion for one game from whatever is cached. Never fetches.
pub fn cached_recommendation(
    hardware: &DetectedHardware,
    cache: &RequirementsCache,
    game_key: &str,
    has_steam_appid: bool,
) -> RecommendationDetail {
    match cache.get(game_key) {
        Some(entry) => recommend(hardware, &entry.requirements),
        None => {
            let reason = if has_steam_appid {
                "Requirements are not cached yet (offline or not fetched yet)."
            } else {
                "No official requirements are known; enter a manual spec below."
            };
            RecommendationDetail {
                level: Level::Unknown,
                reasons: vec![reason.to_owned()],
            }
        }
    }
}

/// Minimal HTTP/1.1 GET for the Store API with a short timeout. The std
/// stack has no TLS, so an https-only response degrades to `None`
/// (Unknown) instead of failing loudly — see the ticket report.
pub fn fetch_steam_appdetails(appid: u32, timeout: Duration) -> Option<String> {
    fetch_http_path(
        "store.steampowered.com",
        &format!("/api/appdetails?appids={appid}&cc=US&l=en"),
        timeout,
        1,
    )
}

fn fetch_http_path(
    host: &str,
    path: &str,
    timeout: Duration,
    redirects_left: u8,
) -> Option<String> {
    let address = (host, 80).to_socket_addrs().ok()?.next()?;
    let mut stream = TcpStream::connect_timeout(&address, timeout).ok()?;
    stream.set_read_timeout(Some(timeout)).ok()?;
    stream.set_write_timeout(Some(timeout)).ok()?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: TITAN-Control/0.1\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut raw: Vec<u8> = Vec::new();
    std::io::Read::by_ref(&mut stream)
        .take(1_000_000)
        .read_to_end(&mut raw)
        .ok()?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n")?;
    let status = head.lines().next().unwrap_or_default();
    if status.contains(" 200") {
        if head.to_lowercase().contains("transfer-encoding: chunked") {
            return dechunk(body);
        }
        return Some(body.to_owned());
    }
    // One http redirect hop (path-only or same-host absolute URL).
    if redirects_left > 0 {
        for line in head.lines() {
            if let Some(location) = line
                .to_lowercase()
                .strip_prefix("location:")
                .map(|value| value.trim().to_owned())
            {
                let search_from = location.find("://").map(|i| i + 3).unwrap_or(0);
                if let Some(offset) = location[search_from..].find('/') {
                    let slash = search_from + offset;
                    return fetch_http_path(host, &location[slash..], timeout, redirects_left - 1);
                }
            }
        }
    }
    None
}

/// Decodes an HTTP chunked body. Malformed input yields `None`.
pub fn dechunk(body: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = body;
    loop {
        let line_end = rest.find("\r\n")?;
        let size_text = rest[..line_end].trim();
        let size = usize::from_str_radix(size_text, 16).ok()?;
        rest = &rest[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        if rest.len() < size + 2 {
            return None;
        }
        out.push_str(&rest[..size]);
        rest = &rest[size + 2..]; // payload + trailing CRLF
    }
}

/// Builds manual requirements from the UI fields (R4). `None` fields stay
/// unknown rather than being guessed as zero.
pub fn manual_requirements(
    min_ram_gb: Option<f64>,
    rec_ram_gb: Option<f64>,
    min_vram_mb: Option<u32>,
    rec_vram_mb: Option<u32>,
    storage_gb: Option<f64>,
) -> Requirements {
    Requirements {
        minimum: Some(SysSpec {
            ram_gb: min_ram_gb,
            vram_mb: min_vram_mb,
            storage_gb,
            ..SysSpec::default()
        }),
        recommended: Some(SysSpec {
            ram_gb: rec_ram_gb,
            vram_mb: rec_vram_mb,
            ..SysSpec::default()
        }),
    }
}

/// Parses a UI numeric field: empty is unknown, `16` / `16.5` / `16,5` are
/// values, anything else is unknown (never an error dialog).
pub fn parse_optional_f64(value: &str) -> Option<f64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace(',', ".");
    normalized
        .parse::<f64>()
        .ok()
        .filter(|number| number.is_finite() && *number >= 0.0)
}

pub fn parse_optional_u32(value: &str) -> Option<u32> {
    parse_optional_f64(value).map(|number| number.round() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APPDETAILS_FIXTURE: &str = r#"{"570":{"success":true,"data":{"name":"Space Cats",
"pc_requirements":{"minimum":"<strong>Minimum:<\/strong><br><strong>OS:<\/strong> Windows 10 64-bit<br><strong>Processor:<\/strong> Intel Core i5-8400<br><strong>Memory:<\/strong> 8 GB RAM<br><strong>Graphics:<\/strong> NVIDIA GeForce GTX 1060 6GB<br><strong>Storage:<\/strong> 60 GB available space<br>","recommended":"<strong>Recommended:<\/strong><br><strong>Processor:<\/strong> Intel Core i7-9700K<br><strong>Memory:<\/strong> 16 GB RAM<br><strong>Graphics:<\/strong> NVIDIA GeForce RTX 3070<br><strong>VRAM:<\/strong> 8 GB<br><strong>Storage:<\/strong> 60 GB available space<br>"}}}}"#;

    #[test]
    fn parses_steam_store_fixture_to_min_and_recommended_specs() {
        let requirements =
            parse_steam_requirements(APPDETAILS_FIXTURE, 570).expect("fixture requirements parse");
        let minimum = requirements.minimum.expect("minimum block");
        assert_eq!(minimum.ram_gb, Some(8.0));
        assert_eq!(minimum.vram_mb, Some(6 * 1024));
        assert_eq!(minimum.storage_gb, Some(60.0));
        assert!(minimum.cpu_text.contains("i5-8400"));
        assert!(minimum.gpu_text.contains("GTX 1060"));
        let recommended = requirements.recommended.expect("recommended block");
        assert_eq!(recommended.ram_gb, Some(16.0));
        assert_eq!(recommended.vram_mb, Some(8 * 1024));
    }

    #[test]
    fn payload_without_pc_requirements_yields_none() {
        assert!(parse_steam_requirements(r#"{"570":{"success":true,"data":{}}}"#, 570).is_none());
        assert!(parse_steam_requirements("not json", 570).is_none());
    }

    fn hardware(ram_gb: Option<f64>, vram_mb: Option<u32>) -> DetectedHardware {
        DetectedHardware {
            cpu_name: Some("Test CPU".to_owned()),
            ram_gb,
            gpu_name: Some("Test GPU".to_owned()),
            gpu_vram_mb: vram_mb,
        }
    }

    fn spec(ram_gb: f64, vram_mb: u32) -> SysSpec {
        SysSpec {
            ram_gb: Some(ram_gb),
            vram_mb: Some(vram_mb),
            ..SysSpec::default()
        }
    }

    #[test]
    fn match_table_covers_below_equal_and_above_boundaries() {
        let requirements = Requirements {
            minimum: Some(spec(8.0, 4096)),
            recommended: Some(spec(16.0, 8192)),
        };
        // Below minimum on RAM.
        assert_eq!(
            recommend(&hardware(Some(4.0), Some(8192)), &requirements).level,
            Level::LikelyNotSmooth
        );
        // Below minimum on VRAM.
        assert_eq!(
            recommend(&hardware(Some(32.0), Some(2048)), &requirements).level,
            Level::LikelyNotSmooth
        );
        // Exactly at the minimum but below recommended: unknown, not smooth.
        assert_eq!(
            recommend(&hardware(Some(8.0), Some(4096)), &requirements).level,
            Level::Unknown
        );
        // Between minimum and recommended: unknown.
        assert_eq!(
            recommend(&hardware(Some(12.0), Some(8192)), &requirements).level,
            Level::Unknown
        );
        // Exactly at recommended on every known dimension: likely smooth.
        assert_eq!(
            recommend(&hardware(Some(16.0), Some(8192)), &requirements).level,
            Level::LikelySmooth
        );
        // Above recommended: likely smooth.
        assert_eq!(
            recommend(&hardware(Some(64.0), Some(24576)), &requirements).level,
            Level::LikelySmooth
        );
        // Nothing known: unknown, never a guess.
        assert_eq!(
            recommend(&hardware(None, None), &requirements).level,
            Level::Unknown
        );
    }

    #[test]
    fn no_requirements_is_unknown_with_a_reason() {
        let detail = recommend(&hardware(Some(32.0), Some(8192)), &Requirements::default());
        assert_eq!(detail.level, Level::Unknown);
        assert!(!detail.reasons.is_empty());
        assert!(detail.suggestion_line().contains("پیشنهاد"));
    }

    #[test]
    fn offline_fetch_keeps_cache_and_stays_unknown() {
        let mut cache = RequirementsCache::default();
        let offline = |_: u32| None;
        assert!(!refresh_one("steam:570", 570, &offline, &mut cache, 1_000));
        assert!(cache.get("steam:570").is_none());
        let detail =
            cached_recommendation(&hardware(Some(32.0), Some(8192)), &cache, "steam:570", true);
        assert_eq!(detail.level, Level::Unknown);

        // A later successful fetch populates the cache; a subsequent
        // offline refresh leaves the stale entry intact (used as-is by
        // cached_recommendation, which never fetches itself).
        let online = |_: u32| Some(APPDETAILS_FIXTURE.to_owned());
        assert!(refresh_one("steam:570", 570, &online, &mut cache, 2_000));
        assert!(cache.get_fresh("steam:570", 3_000).is_some());
        assert!(!refresh_one("steam:570", 570, &offline, &mut cache, 4_000));
        assert!(cache.get("steam:570").is_some());
        // Stale after the TTL.
        assert!(
            cache
                .get_fresh("steam:570", 2_000 + REQUIREMENTS_TTL_SECS + 1)
                .is_none()
        );
    }

    #[test]
    fn manual_spec_is_stored_and_never_overwritten_by_fetch() {
        let manual = manual_requirements(Some(8.0), Some(16.0), Some(4096), Some(8192), Some(50.0));
        let mut cache = RequirementsCache::default();
        cache.put(
            "exe:c:/games/indie/indie.exe".to_owned(),
            CachedRequirements {
                fetched_at_epoch_secs: 10,
                manual: true,
                requirements: manual.clone(),
            },
        );
        let online = |_: u32| Some(APPDETAILS_FIXTURE.to_owned());
        assert!(!refresh_one(
            "exe:c:/games/indie/indie.exe",
            570,
            &online,
            &mut cache,
            20
        ));
        assert_eq!(
            cache
                .get("exe:c:/games/indie/indie.exe")
                .unwrap()
                .requirements,
            manual
        );
        // And it drives a verdict: 16 GB / 8 GB VRAM meets the manual bar.
        let detail = cached_recommendation(
            &hardware(Some(16.0), Some(8192)),
            &cache,
            "exe:c:/games/indie/indie.exe",
            false,
        );
        assert_eq!(detail.level, Level::LikelySmooth);
    }

    #[test]
    fn manual_field_parsing_accepts_dot_and_comma_decimals() {
        assert_eq!(parse_optional_f64("16"), Some(16.0));
        assert_eq!(parse_optional_f64("16,5"), Some(16.5));
        assert_eq!(parse_optional_f64(""), None);
        assert_eq!(parse_optional_f64("abc"), None);
        assert_eq!(parse_optional_u32("8192"), Some(8192));
    }

    #[test]
    fn chunked_http_body_decodes_and_rejects_truncation() {
        let body = "4\r\nWiki\r\n5\r\npedia\r\n0\r\n\r\n";
        assert_eq!(dechunk(body).as_deref(), Some("Wikipedia"));
        assert!(dechunk("4\r\nWi").is_none());
    }

    fn nonce_dir(tag: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-game-settings-test-{tag}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    #[test]
    fn requirements_cache_round_trips_through_json() {
        let dir = nonce_dir("cache");
        let path = dir.join("game-requirements.json");
        let mut cache = RequirementsCache::default();
        cache.put(
            "steam:570".to_owned(),
            CachedRequirements {
                fetched_at_epoch_secs: 42,
                manual: false,
                requirements: Requirements {
                    minimum: Some(spec(8.0, 4096)),
                    recommended: None,
                },
            },
        );
        cache.save_to(&path).expect("cache saves");
        let loaded = RequirementsCache::load_from(&path);
        assert_eq!(loaded.entries.len(), 1);
        assert_eq!(
            loaded
                .get("steam:570")
                .unwrap()
                .requirements
                .minimum
                .as_ref()
                .unwrap()
                .ram_gb,
            Some(8.0)
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
