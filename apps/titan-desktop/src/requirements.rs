//! Suggested game settings from official Steam requirements (ticket 05).
//!
//! For Steam games the official `pc_requirements` are fetched from the
//! Steam Store API once and cached locally (`steam-requirements.json`);
//! for standalone exe games the user can enter a manual spec (stored in
//! `manual-specs.json`). The detected hardware (CPU name, total RAM,
//! GPU name, VRAM) is compared against the minimum/recommended tiers.
//!
//! The verdict is always a **suggestion** (R5) with three levels:
//! likely smooth, likely not smooth, or unknown. Only quantities that
//! are genuinely comparable participate — RAM and VRAM sizes. CPU/GPU
//! *model names* are never ranked against each other (a text match
//! like "i5-8400" vs "Ryzen 5 3600" cannot be ordered honestly), so
//! they contribute "unknown" instead of a fabricated verdict.
//!
//! Fetching must never crash or block the app (R1): it runs on a
//! background thread with short WinHTTP timeouts on Windows, failures
//! fall back to the cache, and with neither cache nor network the
//! verdict is simply Unknown. On non-Windows platforms the fetcher
//! reports unavailable (the cache and manual specs still work).

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

/// Minimum/recommended tier of one requirement set. Text fields keep
/// the original Steam wording for display/debug; the `*_mb` fields are
/// the parsed comparable quantities (when present in the text).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementTier {
    pub os_text: String,
    pub cpu_text: String,
    pub ram_mb: Option<u64>,
    pub gpu_text: String,
    pub vram_mb: Option<u64>,
    pub storage_mb: Option<u64>,
}

/// Official requirements for one game (Steam) or a synthesized
/// minimum-only set (manual spec).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PcRequirements {
    pub minimum: Option<RequirementTier>,
    pub recommended: Option<RequirementTier>,
}

/// Decoded hardware profile from a telemetry snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HardwareProfile {
    pub cpu_name: String,
    pub ram_mb: Option<u64>,
    pub gpu_name: String,
    pub vram_mb: Option<u64>,
}

impl HardwareProfile {
    /// Builds the profile from a snapshot (devices + readings). Every
    /// field degrades to "unknown" instead of a guessed value: e.g. a
    /// GPU without a valid memory-total reading has `vram_mb = None`.
    pub fn from_snapshot(snapshot: &crate::telemetry::TelemetrySnapshot) -> Self {
        use crate::telemetry::{DeviceClass, DeviceStatus, ReadingStatus};

        let available_name = |class: DeviceClass| -> String {
            snapshot
                .devices
                .iter()
                .find(|d| d.class == class && d.status == DeviceStatus::Available)
                .map(|d| d.name.clone())
                .unwrap_or_default()
        };
        let ram_mb = snapshot
            .reading("memory.physical_total")
            .and_then(valid_value)
            .map(|bytes| (bytes / 1_048_576.0) as u64);
        let vram_mb = snapshot
            .readings
            .iter()
            .find(|r| r.device_id.starts_with("gpu:") && r.display_name == "GPU memory total")
            .and_then(valid_value)
            .map(|bytes| (bytes / 1_048_576.0) as u64);
        fn valid_value(reading: &crate::telemetry::SensorReading) -> Option<f64> {
            match &reading.status {
                ReadingStatus::Valid | ReadingStatus::Stale(_) => {
                    reading.value.filter(|v| v.is_finite() && *v > 0.0)
                }
                _ => None,
            }
        }
        Self {
            cpu_name: available_name(DeviceClass::Cpu),
            ram_mb,
            gpu_name: available_name(DeviceClass::Gpu),
            vram_mb,
        }
    }
}

/// The three suggestion levels (R3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionLevel {
    LikelySmooth,
    LikelyNotSmooth,
    Unknown,
}

impl SuggestionLevel {
    /// R5: the label always says "Suggestion" — never a definitive
    /// claim about how the game will run.
    pub const fn label(self) -> &'static str {
        match self {
            Self::LikelySmooth => "Suggestion: likely smooth",
            Self::LikelyNotSmooth => "Suggestion: likely not smooth",
            Self::Unknown => "Suggestion: unknown",
        }
    }
}

/// Verdict plus the human-readable reason shown next to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestionReport {
    pub level: SuggestionLevel,
    pub detail: String,
}

impl SuggestionReport {
    pub fn unknown(detail: impl Into<String>) -> Self {
        Self {
            level: SuggestionLevel::Unknown,
            detail: detail.into(),
        }
    }

    /// One-line UI text: label + reason.
    pub fn line(&self) -> String {
        format!("{} — {}", self.level.label(), self.detail)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum TierComparison {
    BelowMinimum,
    AtLeastMinimum,
    AtLeastRecommended,
}

/// Compares one hardware quantity against a tier pair. Boundary rule
/// (ticket 05 TDD): below minimum → BelowMinimum; at-or-above minimum
/// → AtLeastMinimum; at-or-above recommended → AtLeastRecommended.
/// When only a recommended tier exists it doubles as the minimum
/// threshold (there is no softer official bar to clear).
fn compare_component(
    hardware_mb: Option<u64>,
    minimum_mb: Option<u64>,
    recommended_mb: Option<u64>,
) -> Option<TierComparison> {
    let hardware = hardware_mb?;
    let floor = minimum_mb.or(recommended_mb)?;
    if hardware < floor {
        return Some(TierComparison::BelowMinimum);
    }
    if let Some(recommended) = recommended_mb {
        if hardware >= recommended {
            return Some(TierComparison::AtLeastRecommended);
        }
    }
    Some(TierComparison::AtLeastMinimum)
}

/// The suggestion engine (R3). RAM and VRAM participate; CPU/GPU model
/// names are reported in the detail but never ranked.
pub fn evaluate(requirements: &PcRequirements, hardware: &HardwareProfile) -> SuggestionReport {
    if requirements.minimum.is_none() && requirements.recommended.is_none() {
        return SuggestionReport::unknown(
            "no official requirements are available for this game yet",
        );
    }
    evaluate_tiers(
        requirements.minimum.as_ref(),
        requirements.recommended.as_ref(),
        hardware,
    )
}

fn evaluate_tiers(
    minimum: Option<&RequirementTier>,
    recommended: Option<&RequirementTier>,
    hardware: &HardwareProfile,
) -> SuggestionReport {
    let ram = compare_component(
        hardware.ram_mb,
        minimum.and_then(|t| t.ram_mb),
        recommended.and_then(|t| t.ram_mb),
    );
    let vram = compare_component(
        hardware.vram_mb,
        minimum.and_then(|t| t.vram_mb),
        recommended.and_then(|t| t.vram_mb),
    );
    let compared: Vec<(&str, TierComparison)> = [("RAM", ram), ("VRAM", vram)]
        .into_iter()
        .filter_map(|(name, tier)| tier.map(|t| (name, t)))
        .collect();

    if compared.is_empty() {
        return SuggestionReport::unknown(
            "detected RAM/VRAM could not be compared with the requirements",
        );
    }
    let below: Vec<&str> = compared
        .iter()
        .filter(|(_, tier)| *tier == TierComparison::BelowMinimum)
        .map(|(name, _)| *name)
        .collect();
    if !below.is_empty() {
        return SuggestionReport {
            level: SuggestionLevel::LikelyNotSmooth,
            detail: format!(
                "{} below the official minimum ({} / {}); RAM/VRAM from this PC vs the store listing",
                below.join(" and "),
                hardware
                    .ram_mb
                    .map(|mb| format!("{mb} MB"))
                    .unwrap_or_else(|| "?".to_owned()),
                hardware
                    .vram_mb
                    .map(|mb| format!("{mb} MB"))
                    .unwrap_or_else(|| "?".to_owned()),
            ),
        };
    }
    let all_recommended = compared
        .iter()
        .all(|(_, tier)| *tier == TierComparison::AtLeastRecommended);
    let names: Vec<&str> = compared.iter().map(|(name, _)| *name).collect();
    SuggestionReport {
        level: SuggestionLevel::LikelySmooth,
        detail: if all_recommended {
            format!(
                "{} meets the recommended tier; CPU/GPU model names are not ranked",
                names.join(" and ")
            )
        } else {
            format!(
                "{} meets the minimum tier (not every component reaches the recommended tier); CPU/GPU model names are not ranked",
                names.join(" and ")
            )
        },
    }
}

// ---------------------------------------------------------------------------
// Steam pc_requirements text parsing (pure).
// ---------------------------------------------------------------------------

/// Strips the light HTML Steam wraps requirements in (`<strong>`,
/// `<br>`, `<li>`, `<ul>`) into `Label: value` lines.
fn requirements_text_to_lines(text: &str) -> Vec<String> {
    let mut cleaned = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_tag = false;
    while let Some(ch) = chars.next() {
        match ch {
            '<' => {
                in_tag = true;
                // Block-ish tags become line breaks.
                let tag: String = chars.by_ref().take_while(|c| *c != '>').collect();
                // `take_while` consumes the closing `>` as its first
                // failing element, so the tag is already over here.
                in_tag = false;
                let tag_lower = tag.to_lowercase();
                // Only block boundaries become newlines: `<br>` and the
                // closing list/item tags. Inline closers like
                // `</strong>` must stay glued (`Memory:</strong> 8 GB`
                // is one label/value line, not two).
                if tag_lower.starts_with('b') || matches!(tag_lower.as_str(), "/li" | "/ul" | "/p")
                {
                    cleaned.push('\n');
                }
            }
            '>' => {
                in_tag = false;
            }
            _ if !in_tag => {
                // Minimal entity handling for the separators Steam emits.
                if ch == '&' {
                    let entity: String = chars.by_ref().take_while(|c| *c != ';').collect();
                    match entity.as_str() {
                        "amp" => cleaned.push('&'),
                        "lt" => cleaned.push('<'),
                        "gt" => cleaned.push('>'),
                        "nbsp" => cleaned.push(' '),
                        _ => {
                            cleaned.push('&');
                            cleaned.push_str(&entity);
                            cleaned.push(';');
                        }
                    }
                } else {
                    cleaned.push(ch);
                }
            }
            _ => {}
        }
    }
    cleaned
        .lines()
        .map(|line| line.trim().trim_end_matches(':').to_owned())
        .filter(|line| !line.is_empty())
        .collect()
}

/// Finds the first `(number, unit)` pair like `8 GB` / `512 MB` in
/// `text`, returned as MB. Numbers may be decimal (`1.5 GB`).
fn first_quantity_mb(text: &str) -> Option<u64> {
    let lower = text.to_lowercase();
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let number: f64 = lower[start..i].parse().ok()?;
            let mut j = i;
            while j < bytes.len() && bytes[j] == b' ' {
                j += 1;
            }
            if lower[j..].starts_with("gb") {
                return Some((number * 1024.0) as u64);
            }
            if lower[j..].starts_with("mb") {
                return Some(number as u64);
            }
            // Number was part of a model name etc.: keep scanning.
            continue;
        }
        i += 1;
    }
    None
}

/// VRAM extraction from a Graphics line: prefer an explicit
/// `VRAM: N GB`, else the last `N GB`/`N MB` quantity in the line
/// (model numbers like `GTX 1060 3GB` carry their size at the end).
fn parse_vram_mb(graphics_text: &str) -> Option<u64> {
    let lower = graphics_text.to_lowercase();
    if let Some(pos) = lower.find("vram") {
        if let Some(mb) = first_quantity_mb(&graphics_text[pos..]) {
            return Some(mb);
        }
    }
    // Last quantity wins for the trailing-size style: scan every
    // `<num> GB|MB` occurrence and keep the final one.
    let mut found = None;
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(number) = lower[start..i].parse::<f64>() {
                let mut j = i;
                while j < bytes.len() && bytes[j] == b' ' {
                    j += 1;
                }
                if lower[j..].starts_with("gb") {
                    found = Some((number * 1024.0) as u64);
                } else if lower[j..].starts_with("mb") {
                    found = Some(number as u64);
                }
            }
            continue;
        }
        i += 1;
    }
    found
}

/// Parses one Steam tier text (`"Minimum: <ul>..."`) into structured
/// quantities. Missing labels keep their field empty/`None`.
pub fn parse_requirement_tier(text: &str) -> RequirementTier {
    let mut tier = RequirementTier::default();
    for line in requirements_text_to_lines(text) {
        let Some((label, value)) = line.split_once(':') else {
            continue;
        };
        let label = label.trim().to_lowercase();
        let value = value.trim();
        match label.as_str() {
            "os" | "system" => tier.os_text = value.to_owned(),
            "processor" | "cpu" => tier.cpu_text = value.to_owned(),
            "memory" | "ram" => {
                tier.ram_mb = first_quantity_mb(value);
            }
            "graphics" | "gpu" | "video" => {
                tier.gpu_text = value.to_owned();
                tier.vram_mb = parse_vram_mb(value);
            }
            "storage" => {
                tier.storage_mb = first_quantity_mb(value);
            }
            _ => {}
        }
    }
    tier
}

/// Parses a Steam Store `appdetails` JSON response for one app id into
/// structured requirements. `None` for error/age-gated/malformed
/// payloads (`success: false`, missing data, bad JSON).
pub fn parse_steam_appdetails(json: &str, appid: u32) -> Option<PcRequirements> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let app = value.get(appid.to_string())?;
    if app.get("success")?.as_bool()? != true {
        return None;
    }
    let data = app.get("data")?;
    let tiers = data.get("pc_requirements")?.as_array()?;
    let first = tiers.first()?;
    let minimum = first
        .get("minimum")
        .and_then(|v| v.as_str())
        .map(parse_requirement_tier);
    let recommended = first
        .get("recommended")
        .and_then(|v| v.as_str())
        .map(parse_requirement_tier);
    if minimum.is_none() && recommended.is_none() {
        return None;
    }
    Some(PcRequirements {
        minimum,
        recommended,
    })
}

// ---------------------------------------------------------------------------
// Persistent stores: Steam cache + manual specs (JSON files).
// ---------------------------------------------------------------------------

fn load_json_map<T: for<'de> serde::Deserialize<'de>>(path: &Path, what: &str) -> Result<T, String>
where
    T: Default,
{
    if !path.exists() {
        return Ok(T::default());
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("could not read {what} {}: {error}", path.display()))?;
    if text.trim().is_empty() {
        return Ok(T::default());
    }
    serde_json::from_str(&text)
        .map_err(|error| format!("could not parse {what} {}: {error}", path.display()))
}

fn save_json_atomic<T: Serialize>(path: &Path, value: &T, what: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| format!("could not serialize {what}: {error}"))?;
    let temp_path = {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{}.tmp", std::process::id()));
        PathBuf::from(name)
    };
    std::fs::write(&temp_path, text)
        .map_err(|error| format!("could not write {}: {error}", temp_path.display()))?;
    std::fs::rename(&temp_path, path)
        .map_err(|error| format!("could not replace {}: {error}", path.display()))?;
    Ok(())
}

/// Cache of fetched Steam requirements, keyed by `steam:<appid>`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RequirementsCache {
    #[serde(default)]
    pub entries: HashMap<String, PcRequirements>,
}

impl RequirementsCache {
    pub fn load_from(path: &Path) -> Result<Self, String> {
        load_json_map(path, "requirements cache")
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        save_json_atomic(path, self, "requirements cache")
    }

    pub fn get(&self, appid: u32) -> Option<&PcRequirements> {
        self.entries.get(&format!("steam:{appid}"))
    }

    pub fn insert(&mut self, appid: u32, requirements: PcRequirements) {
        self.entries.insert(format!("steam:{appid}"), requirements);
    }

    pub fn contains(&self, appid: u32) -> bool {
        self.entries.contains_key(&format!("steam:{appid}"))
    }
}

/// User-entered minimum spec for one standalone game (R4), keyed by
/// [`crate::games::GameEntry::key`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualSpec {
    pub min_ram_mb: Option<u64>,
    pub min_vram_mb: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ManualSpecs {
    #[serde(default)]
    pub specs: HashMap<String, ManualSpec>,
}

impl ManualSpecs {
    pub fn load_from(path: &Path) -> Result<Self, String> {
        load_json_map(path, "manual specs")
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        save_json_atomic(path, self, "manual specs")
    }

    pub fn get(&self, game_key: &str) -> Option<&ManualSpec> {
        self.specs.get(game_key)
    }

    pub fn insert(&mut self, game_key: String, spec: ManualSpec) {
        self.specs.insert(game_key, spec);
    }

    /// Synthesizes a minimum-only [`PcRequirements`] for a manual spec:
    /// with no recommended tier, quantities below the user's minimum
    /// count as below-minimum, at-or-above as meeting it.
    pub fn requirements_for(&self, game_key: &str) -> Option<PcRequirements> {
        let spec = self.specs.get(game_key)?;
        if spec.min_ram_mb.is_none() && spec.min_vram_mb.is_none() {
            return None;
        }
        Some(PcRequirements {
            minimum: Some(RequirementTier {
                ram_mb: spec.min_ram_mb,
                vram_mb: spec.min_vram_mb,
                ..RequirementTier::default()
            }),
            recommended: None,
        })
    }
}

/// Resolves the requirement source for one game: Steam cache for
/// Steam games (by appid), manual spec otherwise (R4).
pub fn requirements_for_game(
    game: &crate::games::GameEntry,
    cache: &RequirementsCache,
    manual: &ManualSpecs,
) -> Option<PcRequirements> {
    if let Some(appid) = game.appid {
        if let Some(requirements) = cache.get(appid) {
            return Some(requirements.clone());
        }
    }
    manual.requirements_for(&game.key())
}

/// Returns the cached requirements for `appid`, fetching through the
/// injected `fetch` only on a cache miss. A fetch failure leaves the
/// cache untouched and returns `None` (the no-network path, R1) —
/// callers evaluate that as Unknown instead of crashing.
pub fn ensure_cached(
    cache: &mut RequirementsCache,
    appid: u32,
    fetch: impl FnOnce(u32) -> Result<PcRequirements, String>,
) -> Option<PcRequirements> {
    if let Some(hit) = cache.get(appid) {
        return Some(hit.clone());
    }
    match fetch(appid) {
        Ok(requirements) => {
            cache.insert(appid, requirements.clone());
            Some(requirements)
        }
        Err(_) => None,
    }
}

// ---------------------------------------------------------------------------
// Steam Store fetch (background thread; WinHTTP on Windows).
// ---------------------------------------------------------------------------

const STORE_HOST: &str = "store.steampowered.com";

/// Fetches and parses one app's requirements. Errors are strings meant
/// for logs only; the UI never shows raw network errors as verdicts.
pub fn fetch_steam_requirements(appid: u32) -> Result<PcRequirements, String> {
    if appid == 0 {
        return Err("invalid Steam app id 0".to_owned());
    }
    let path = format!("/api/appdetails?appids={appid}&cc=US&l=en");
    let json = fetch_https_text(STORE_HOST, &path)?;
    parse_steam_appdetails(&json, appid)
        .ok_or_else(|| format!("Steam returned no usable pc_requirements for appid {appid}"))
}

/// Spawns the one-shot background fetcher: for every app id not yet in
/// the on-disk cache, fetch with short timeouts, persist the cache
/// after each success, and stream results to the UI thread. The
/// channel closes when the thread is done (each app id attempted
/// exactly once per spawn) or immediately when there is nothing to do.
pub fn spawn_requirements_fetcher(
    appids: Vec<u32>,
    cache_path: Option<PathBuf>,
) -> Receiver<(u32, PcRequirements)> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("titan-steam-requirements".to_owned())
        .spawn(move || {
            let mut cache = cache_path
                .as_deref()
                .and_then(|path| RequirementsCache::load_from(path).ok())
                .unwrap_or_default();
            for appid in appids {
                if cache.contains(appid) {
                    continue;
                }
                match fetch_steam_requirements(appid) {
                    Ok(requirements) => {
                        cache.insert(appid, requirements.clone());
                        if let Some(path) = cache_path.as_deref() {
                            if let Err(error) = cache.save_to(path) {
                                tracing::warn!(%error, "could not persist Steam requirements cache");
                            }
                        }
                        if sender.send((appid, requirements)).is_err() {
                            break; // UI gone; stop quietly.
                        }
                    }
                    Err(error) => {
                        tracing::debug!(%error, appid, "Steam requirements fetch failed; verdict stays unknown");
                        // Cache-or-nothing: no retry storm, no daily
                        // refresh (out of scope for this ticket).
                    }
                }
            }
        })
        .ok();
    receiver
}

/// Drain helper for the UI timer: pulls every pending fetch result
/// into the in-memory cache. Returns how many arrived. A disconnected
/// channel is reported via `channel_done` so the caller can clear its
/// receiver handle (and re-spawn after a manual rescan if needed).
pub fn drain_fetch_results(
    cache: &mut RequirementsCache,
    receiver: &Receiver<(u32, PcRequirements)>,
) -> (usize, bool) {
    let mut arrived = 0;
    loop {
        match receiver.try_recv() {
            Ok((appid, requirements)) => {
                cache.insert(appid, requirements);
                arrived += 1;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return (arrived, false),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => return (arrived, true),
        }
    }
}

/// Short-timeout HTTPS GET returning the body as text. Windows uses
/// WinHTTP (system TLS, proxy-aware, no extra crate); other platforms
/// report unavailable — the cache/manual paths still work there.
#[cfg(target_os = "windows")]
fn fetch_https_text(host: &str, path: &str) -> Result<String, String> {
    use windows_sys::Win32::Networking::WinHttp::{
        WINHTTP_FLAG_SECURE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
        WinHttpQueryDataAvailable, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
        WinHttpSetTimeouts,
    };

    struct Handle(*mut std::ffi::c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: handle came from a successful WinHttp call.
                unsafe {
                    WinHttpCloseHandle(self.0);
                }
            }
        }
    }
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }
    const ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const TIMEOUT_MS: i32 = 3_000;

    // SAFETY: every string below is NUL-terminated wide text living
    // until the end of its statement; handles are closed by `Handle`.
    unsafe {
        let agent = wide("TITAN-Control/0.1");
        let session_raw = WinHttpOpen(
            agent.as_ptr(),
            ACCESS_TYPE_DEFAULT_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        );
        if session_raw.is_null() {
            return Err("WinHttpOpen failed".to_owned());
        }
        let session = Handle(session_raw);
        WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS);
        let host_wide = wide(host);
        let connect_raw = WinHttpConnect(session.0, host_wide.as_ptr(), 443, 0);
        if connect_raw.is_null() {
            return Err(format!("WinHttpConnect to {host} failed"));
        }
        let connect = Handle(connect_raw);
        let method = wide("GET");
        let path_wide = wide(path);
        let request_raw = WinHttpOpenRequest(
            connect.0,
            method.as_ptr(),
            path_wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if request_raw.is_null() {
            return Err("WinHttpOpenRequest failed".to_owned());
        }
        let request = Handle(request_raw);
        if WinHttpSendRequest(request.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) == 0 {
            return Err("WinHttpSendRequest failed (network unreachable?)".to_owned());
        }
        if WinHttpReceiveResponse(request.0, std::ptr::null_mut()) == 0 {
            return Err("WinHttpReceiveResponse failed".to_owned());
        }
        let mut body: Vec<u8> = Vec::new();
        loop {
            let mut available: u32 = 0;
            if WinHttpQueryDataAvailable(request.0, &mut available) == 0 {
                return Err("WinHttpQueryDataAvailable failed".to_owned());
            }
            if available == 0 {
                break;
            }
            let mut chunk = vec![0u8; available as usize];
            let mut read: u32 = 0;
            if WinHttpReadData(
                request.0,
                chunk.as_mut_ptr() as *mut std::ffi::c_void,
                available,
                &mut read,
            ) == 0
            {
                return Err("WinHttpReadData failed".to_owned());
            }
            chunk.truncate(read as usize);
            body.extend_from_slice(&chunk);
            if body.len() > 2_000_000 {
                return Err("Steam response unexpectedly large; aborted".to_owned());
            }
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    }
}

#[cfg(not(target_os = "windows"))]
fn fetch_https_text(host: &str, path: &str) -> Result<String, String> {
    let _ = (host, path);
    Err("Steam requirements fetching is only implemented on Windows".to_owned())
}

/// Parses a user-entered GB amount (manual spec UI) into MB.
/// Empty/invalid input is `None`, never an error worth a dialog.
pub fn parse_gb_to_mb(text: &str) -> Option<u64> {
    let value: f64 = text.trim().parse().ok()?;
    if !value.is_finite() || value <= 0.0 || value > 1_000_000.0 {
        return None;
    }
    Some((value * 1024.0) as u64)
}

/// Passive hint so the timeout constant is documented next to the
/// fetcher even where WinHTTP is unavailable.
#[allow(dead_code)]
const FETCH_TIMEOUT_FALLBACK: Duration = Duration::from_secs(3);

#[cfg(test)]
mod tests {
    use super::*;

    const STEAM_JSON: &str = r#"{
        "570": {
            "success": true,
            "data": {
                "name": "Fixture Game",
                "pc_requirements": [
                    {
                        "minimum": "<strong>Minimum:</strong><br><ul class=\"bb_ul\"><li><strong>OS:</strong> Windows 10<br></li><li><strong>Processor:</strong> Intel Core i5-8400<br></li><li><strong>Memory:</strong> 8 GB RAM<br></li><li><strong>Graphics:</strong> NVIDIA GeForce GTX 1060 3GB<br></li><li><strong>Storage:</strong> 60 GB available space<br></li></ul>",
                        "recommended": "<strong>Recommended:</strong><br><ul class=\"bb_ul\"><li><strong>Processor:</strong> Intel Core i7-9700<br></li><li><strong>Memory:</strong> 16 GB RAM<br></li><li><strong>Graphics:</strong> NVIDIA GeForce RTX 3070 8GB<br></li><li><strong>Storage:</strong> 60 GB available space<br></li></ul>"
                    }
                ]
            }
        }
    }"#;

    #[test]
    fn parses_steam_appdetails_fixture() {
        let requirements = parse_steam_appdetails(STEAM_JSON, 570).expect("fixture parses");
        let minimum = requirements.minimum.expect("minimum tier");
        assert_eq!(minimum.ram_mb, Some(8 * 1024));
        assert_eq!(minimum.vram_mb, Some(3 * 1024));
        assert_eq!(minimum.storage_mb, Some(60 * 1024));
        assert!(minimum.cpu_text.contains("i5-8400"), "{}", minimum.cpu_text);
        assert!(
            minimum.gpu_text.contains("GTX 1060"),
            "{}",
            minimum.gpu_text
        );
        let recommended = requirements.recommended.expect("recommended tier");
        assert_eq!(recommended.ram_mb, Some(16 * 1024));
        assert_eq!(recommended.vram_mb, Some(8 * 1024));
    }

    #[test]
    fn steam_json_rejections_are_clean_nones() {
        assert!(parse_steam_appdetails("not json", 570).is_none());
        assert!(parse_steam_appdetails(STEAM_JSON, 730).is_none());
        assert!(parse_steam_appdetails(r#"{"570":{"success":false,"data":{}}}"#, 570).is_none());
        assert!(parse_steam_appdetails(r#"{"570":{"success":true,"data":{}}}"#, 570).is_none());
    }

    fn tier(ram_mb: Option<u64>, vram_mb: Option<u64>) -> RequirementTier {
        RequirementTier {
            ram_mb,
            vram_mb,
            ..RequirementTier::default()
        }
    }

    fn hardware(ram_mb: Option<u64>, vram_mb: Option<u64>) -> HardwareProfile {
        HardwareProfile {
            cpu_name: "Test CPU".to_owned(),
            ram_mb,
            gpu_name: "Test GPU".to_owned(),
            vram_mb,
        }
    }

    #[test]
    fn boundary_table_less_equal_greater() {
        // Minimum 8 GiB RAM / 3 GiB VRAM, recommended 16 GiB / 8 GiB.
        let requirements = PcRequirements {
            minimum: Some(tier(Some(8192), Some(3072))),
            recommended: Some(tier(Some(16384), Some(8192))),
        };
        // Strictly below minimum (RAM) -> not smooth.
        let report = evaluate(&requirements, &hardware(Some(4096), Some(8192)));
        assert_eq!(report.level, SuggestionLevel::LikelyNotSmooth, "{report:?}");
        assert!(report.detail.contains("RAM"), "{}", report.detail);
        // Strictly below minimum (VRAM) -> not smooth.
        let report = evaluate(&requirements, &hardware(Some(16384), Some(2048)));
        assert_eq!(report.level, SuggestionLevel::LikelyNotSmooth, "{report:?}");
        assert!(report.detail.contains("VRAM"), "{}", report.detail);
        // Exactly at minimum: smooth, but not "recommended" wording.
        let report = evaluate(&requirements, &hardware(Some(8192), Some(3072)));
        assert_eq!(report.level, SuggestionLevel::LikelySmooth, "{report:?}");
        assert!(report.detail.contains("minimum"), "{}", report.detail);
        // Between minimum and recommended: still likely smooth.
        let report = evaluate(&requirements, &hardware(Some(12288), Some(6144)));
        assert_eq!(report.level, SuggestionLevel::LikelySmooth, "{report:?}");
        // Exactly at recommended, and above: smooth with recommended wording.
        for ram in [16384, 32768] {
            let report = evaluate(&requirements, &hardware(Some(ram), Some(8192)));
            assert_eq!(report.level, SuggestionLevel::LikelySmooth, "{report:?}");
            assert!(
                report.detail.contains("recommended tier"),
                "{}",
                report.detail
            );
        }
    }

    #[test]
    fn unknown_when_nothing_comparable() {
        // Requirements exist but this PC reports neither RAM nor VRAM.
        let requirements = PcRequirements {
            minimum: Some(tier(Some(8192), Some(3072))),
            recommended: None,
        };
        let report = evaluate(&requirements, &hardware(None, None));
        assert_eq!(report.level, SuggestionLevel::Unknown);
        assert!(report.line().starts_with("Suggestion: unknown"));

        // No requirements at all.
        let report = evaluate(
            &PcRequirements::default(),
            &hardware(Some(8192), Some(3072)),
        );
        assert_eq!(report.level, SuggestionLevel::Unknown);

        // Requirements without any comparable quantity.
        let text_only = PcRequirements {
            minimum: Some(RequirementTier {
                cpu_text: "Intel i5".to_owned(),
                gpu_text: "GTX 1060".to_owned(),
                ..RequirementTier::default()
            }),
            recommended: None,
        };
        let report = evaluate(&text_only, &hardware(Some(8192), Some(3072)));
        assert_eq!(report.level, SuggestionLevel::Unknown);
    }

    #[test]
    fn recommended_only_tier_doubles_as_the_floor() {
        let requirements = PcRequirements {
            minimum: None,
            recommended: Some(tier(Some(16384), None)),
        };
        assert_eq!(
            evaluate(&requirements, &hardware(Some(8192), None)).level,
            SuggestionLevel::LikelyNotSmooth
        );
        assert_eq!(
            evaluate(&requirements, &hardware(Some(16384), None)).level,
            SuggestionLevel::LikelySmooth
        );
    }

    #[test]
    fn label_always_says_suggestion_never_definitive() {
        for level in [
            SuggestionLevel::LikelySmooth,
            SuggestionLevel::LikelyNotSmooth,
            SuggestionLevel::Unknown,
        ] {
            assert!(level.label().starts_with("Suggestion"), "{}", level.label());
        }
    }

    #[test]
    fn no_network_falls_back_to_cache_or_unknown_without_crashing() {
        let mut cache = RequirementsCache::default();
        // Failing fetch, empty cache -> None (caller shows Unknown).
        let miss = ensure_cached(&mut cache, 570, |_| Err("network unreachable".to_owned()));
        assert!(miss.is_none());
        assert!(!cache.contains(570));

        // Succeeding fetch populates the cache; a later call hits it
        // even though the (now failing) fetcher would error.
        let fetched = ensure_cached(&mut cache, 570, |appid| {
            assert_eq!(appid, 570);
            Ok(PcRequirements {
                minimum: Some(tier(Some(8192), None)),
                recommended: None,
            })
        });
        assert!(fetched.is_some());
        let hit = ensure_cached(&mut cache, 570, |_| Err("offline now".to_owned()));
        assert_eq!(hit, fetched);
    }

    #[test]
    fn manual_spec_synthesizes_minimum_only_requirements() {
        let mut manual = ManualSpecs::default();
        manual.insert(
            "exe:c:/games/foo/foo.exe".to_owned(),
            ManualSpec {
                min_ram_mb: Some(8192),
                min_vram_mb: Some(4096),
            },
        );
        let requirements = manual
            .requirements_for("exe:c:/games/foo/foo.exe")
            .expect("manual spec");
        assert!(requirements.recommended.is_none());
        let pc = hardware(Some(4096), Some(8192));
        assert_eq!(
            evaluate(&requirements, &pc).level,
            SuggestionLevel::LikelyNotSmooth
        );
        let pc = hardware(Some(8192), Some(4096));
        assert_eq!(
            evaluate(&requirements, &pc).level,
            SuggestionLevel::LikelySmooth
        );

        // Empty manual spec produces no requirements at all.
        manual.insert(
            "exe:c:/games/empty/empty.exe".to_owned(),
            ManualSpec::default(),
        );
        assert!(
            manual
                .requirements_for("exe:c:/games/empty/empty.exe")
                .is_none()
        );
    }

    #[test]
    fn cache_and_manual_specs_round_trip_through_json() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("titan-req-test-{}-{nonce}", std::process::id()));
        let cache_path = dir.join("steam-requirements.json");
        let manual_path = dir.join("manual-specs.json");

        let mut cache = RequirementsCache::default();
        cache.insert(
            570,
            parse_steam_appdetails(STEAM_JSON, 570).expect("fixture"),
        );
        cache.save_to(&cache_path).expect("save cache");
        let loaded = RequirementsCache::load_from(&cache_path).expect("load cache");
        assert_eq!(
            loaded.get(570).unwrap().minimum.as_ref().unwrap().ram_mb,
            Some(8192)
        );

        let mut manual = ManualSpecs::default();
        manual.insert(
            "exe:c:/x.exe".to_owned(),
            ManualSpec {
                min_ram_mb: Some(4096),
                min_vram_mb: None,
            },
        );
        manual.save_to(&manual_path).expect("save manual");
        let loaded_manual = ManualSpecs::load_from(&manual_path).expect("load manual");
        assert_eq!(
            loaded_manual.get("exe:c:/x.exe"),
            Some(&ManualSpec {
                min_ram_mb: Some(4096),
                min_vram_mb: None,
            })
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gb_input_parsing_for_manual_specs() {
        assert_eq!(parse_gb_to_mb("8"), Some(8192));
        assert_eq!(parse_gb_to_mb(" 1.5 "), Some(1536));
        assert_eq!(parse_gb_to_mb(""), None);
        assert_eq!(parse_gb_to_mb("-4"), None);
        assert_eq!(parse_gb_to_mb("abc"), None);
        assert_eq!(parse_gb_to_mb("0"), None);
    }

    #[test]
    fn tier_text_parsing_handles_vram_spellings() {
        assert_eq!(parse_vram_mb("NVIDIA GeForce RTX 3070 8GB"), Some(8192));
        assert_eq!(parse_vram_mb("AMD Radeon RX 580, 8 GB"), Some(8192));
        assert_eq!(parse_vram_mb("Intel UHD Graphics"), None);
        assert_eq!(parse_vram_mb("Some GPU (VRAM: 6 GB)"), Some(6144));
        assert_eq!(first_quantity_mb("16 GB RAM"), Some(16384));
        assert_eq!(first_quantity_mb("512 MB"), Some(512));
        assert_eq!(first_quantity_mb("Core i7-9700K"), None);
    }
}
