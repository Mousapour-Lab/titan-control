//! Read-only DNS benchmarking (ticket 14).
//!
//! At startup (and on manual re-run) TITAN sends a handful of ordinary
//! UDP DNS queries to each candidate resolver, measures average latency,
//! jitter (population standard deviation of successful samples) and
//! packet loss, scores the results with a weighted formula, rejects
//! resolvers that cross the acceptance thresholds and saves the ranked
//! list next to `settings.toml` as `dns-benchmark.toml`.
//!
//! This module never changes the OS DNS configuration — applying a
//! resolver is ticket 17 and is deliberately out of scope here. No
//! network answer is ever fabricated: when nothing answers, every
//! server simply records 100 % loss and is rejected.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fs;
use std::net::{IpAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering as AtomicOrdering},
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

pub const REPORT_SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_SAMPLES_PER_SERVER: usize = 3;
pub const DEFAULT_QUERY_TIMEOUT_MS: u64 = 1_500;
const REPORT_FILE_NAME: &str = "dns-benchmark.toml";
const DNS_PORT: u16 = 53;
const DNS_TYPE_A: u16 = 1;
const DNS_CLASS_IN: u16 = 1;

/// One resolver endpoint that can be benchmarked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsServer {
    pub provider: String,
    /// Canonical string form of the IP address (`"1.1.1.1"`).
    pub address: String,
    /// True when this endpoint is (also) one of the system's resolvers.
    pub is_system: bool,
}

impl DnsServer {
    pub fn new(provider: impl Into<String>, address: impl Into<String>, is_system: bool) -> Self {
        Self {
            provider: provider.into(),
            address: address.into(),
            is_system,
        }
    }

    pub fn ip_address(&self) -> Option<IpAddr> {
        self.address.parse().ok()
    }
}

/// A public DNS provider in the built-in catalogue. Only well-known,
/// officially published provider addresses are listed; the IPv6 address
/// is catalogued for display/future use, while benchmarking targets the
/// IPv4 endpoint (labelled as such in the UI).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DnsCatalogueEntry {
    pub provider: String,
    pub ipv4: String,
    #[serde(default)]
    pub ipv6: Option<String>,
}

pub fn dns_catalogue() -> Vec<DnsCatalogueEntry> {
    let raw: &[(&str, &str, Option<&str>)] = &[
        ("Cloudflare", "1.1.1.1", Some("2606:4700:4700::1111")),
        ("Google Public DNS", "8.8.8.8", Some("2001:4860:4860::8888")),
        ("Quad9", "9.9.9.9", Some("2620:fe::fe")),
        ("OpenDNS", "208.67.222.222", Some("2620:119:35::35")),
        ("AdGuard DNS", "94.140.14.14", Some("2a10:50c0::ad1:ff")),
        ("CleanBrowsing", "185.228.168.9", None),
        ("Control D", "76.76.2.0", None),
        ("DNS.WATCH", "84.200.69.80", None),
    ];
    raw.iter()
        .map(|(provider, ipv4, ipv6)| DnsCatalogueEntry {
            provider: (*provider).to_owned(),
            ipv4: (*ipv4).to_owned(),
            ipv6: ipv6.map(str::to_owned),
        })
        .collect()
}

/// The default public DNS endpoints (IPv4) used for benchmarking.
pub fn default_public_dns() -> Vec<DnsServer> {
    dns_catalogue()
        .into_iter()
        .map(|entry| DnsServer::new(entry.provider, entry.ipv4, false))
        .collect()
}

fn push_unique_ip(out: &mut Vec<IpAddr>, ip: IpAddr) {
    if !out.contains(&ip) {
        out.push(ip);
    }
}

fn dedup_ip_addresses(values: &[IpAddr]) -> Vec<IpAddr> {
    let mut out = Vec::new();
    for ip in values {
        push_unique_ip(&mut out, *ip);
    }
    out
}

/// Default public endpoints plus the system's current resolvers,
/// de-duplicated by address. A default endpoint that the system also
/// uses is kept once and flagged with `is_system`.
pub fn candidate_servers(system_dns: &[IpAddr]) -> Vec<DnsServer> {
    let mut servers = default_public_dns();
    for ip in dedup_ip_addresses(system_dns) {
        let address = ip.to_string();
        if let Some(existing) = servers
            .iter_mut()
            .find(|server| server.address == address)
        {
            existing.is_system = true;
        } else {
            servers.push(DnsServer::new("Current system DNS", address, true));
        }
    }
    servers
}

/// Aggregate statistics over the samples taken for one server.
/// A sample is `Some(duration)` for an answered query and `None` for a
/// timeout / network error (counted as packet loss, never dropped).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SampleStats {
    pub samples_total: usize,
    pub samples_succeeded: usize,
    /// Mean latency of successful samples, milliseconds.
    #[serde(default)]
    pub mean_ms: Option<f64>,
    /// Jitter: population standard deviation of successful samples, ms.
    #[serde(default)]
    pub jitter_ms: Option<f64>,
    /// `lost / total`; an empty sample set counts as 100 % loss.
    pub loss_rate: f64,
}

/// Pure statistics: mean, jitter (population standard deviation) and
/// packet-loss rate for one sequence of samples. Empty and
/// all-failed sequences are well-defined (no mean/jitter, 100 % loss).
pub fn summarize_samples(samples: &[Option<Duration>]) -> SampleStats {
    let successes: Vec<f64> = samples
        .iter()
        .filter_map(|sample| sample.map(|d| d.as_secs_f64() * 1_000.0))
        .filter(|ms| ms.is_finite())
        .collect();
    let mean_ms = if successes.is_empty() {
        None
    } else {
        Some(successes.iter().sum::<f64>() / successes.len() as f64)
    };
    let jitter_ms = mean_ms.map(|mean| {
        let variance = successes
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f64>()
            / successes.len() as f64;
        variance.sqrt()
    });
    let loss_rate = if samples.is_empty() {
        1.0
    } else {
        (samples.len() - successes.len()) as f64 / samples.len() as f64
    };
    SampleStats {
        samples_total: samples.len(),
        samples_succeeded: successes.len(),
        mean_ms,
        jitter_ms,
        loss_rate,
    }
}

/// Acceptance thresholds. A server crossing any of them is rejected
/// (excluded from the ranked list, kept in the saved report with the
/// rejection reason).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkThresholds {
    pub max_loss_rate: f64,
    pub max_mean_ms: f64,
    pub max_jitter_ms: f64,
}

impl Default for BenchmarkThresholds {
    fn default() -> Self {
        Self {
            max_loss_rate: 0.25,
            max_mean_ms: 300.0,
            max_jitter_ms: 100.0,
        }
    }
}

impl BenchmarkThresholds {
    /// The first failing check (loss first), or `None` when accepted.
    pub fn rejection_reason(&self, stats: &SampleStats) -> Option<String> {
        if stats.loss_rate > self.max_loss_rate {
            return Some(format!(
                "packet loss {:.0}% exceeds {:.0}% threshold",
                stats.loss_rate * 100.0,
                self.max_loss_rate * 100.0
            ));
        }
        let mean_ms = stats.mean_ms?;
        if mean_ms > self.max_mean_ms {
            return Some(format!(
                "average latency {mean_ms:.0} ms exceeds {:.0} ms threshold",
                self.max_mean_ms
            ));
        }
        if let Some(jitter_ms) = stats.jitter_ms {
            if jitter_ms > self.max_jitter_ms {
                return Some(format!(
                    "jitter {jitter_ms:.0} ms exceeds {:.0} ms threshold",
                    self.max_jitter_ms
                ));
            }
        }
        None
    }
}

/// Relative weights of the ranking score (lower is better):
/// `latency_weight * mean_ms + jitter_weight * jitter_ms
///  + loss_weight * loss_rate * 1000`. The loss term converts a rate
/// into a millisecond-equivalent penalty (100 % loss adds 150 points
/// with the defaults), so a lossy resolver cannot win on raw ping.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScoreWeights {
    pub latency: f64,
    pub jitter: f64,
    pub loss: f64,
}

impl Default for ScoreWeights {
    fn default() -> Self {
        Self {
            latency: 0.6,
            jitter: 0.25,
            loss: 0.15,
        }
    }
}

pub fn weighted_score(stats: &SampleStats, weights: &ScoreWeights) -> Option<f64> {
    let mean_ms = stats.mean_ms?;
    let score = weights.latency * mean_ms
        + weights.jitter * stats.jitter_ms.unwrap_or(0.0)
        + weights.loss * stats.loss_rate * 1_000.0;
    if score.is_finite() {
        Some(score)
    } else {
        None
    }
}

/// Knobs for one benchmark run.
#[derive(Debug, Clone, PartialEq)]
pub struct BenchmarkConfig {
    pub samples_per_server: usize,
    pub timeout: Duration,
    pub query_name: String,
    pub thresholds: BenchmarkThresholds,
    pub weights: ScoreWeights,
}

impl Default for BenchmarkConfig {
    fn default() -> Self {
        Self {
            samples_per_server: DEFAULT_SAMPLES_PER_SERVER,
            timeout: Duration::from_millis(DEFAULT_QUERY_TIMEOUT_MS),
            query_name: "example.com".to_owned(),
            thresholds: BenchmarkThresholds::default(),
            weights: ScoreWeights::default(),
        }
    }
}

/// Benchmark outcome for one server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DnsBenchmarkResult {
    pub server: DnsServer,
    pub stats: SampleStats,
    /// Weighted score (lower is better); `None` without any success.
    #[serde(default)]
    pub score: Option<f64>,
    pub accepted: bool,
    #[serde(default)]
    pub rejection_reason: Option<String>,
    /// 1-based position in the accepted ranking; `None` when rejected.
    #[serde(default)]
    pub rank: Option<usize>,
}

/// Score and judge one server from its raw samples.
pub fn evaluate_server(
    server: &DnsServer,
    samples: &[Option<Duration>],
    config: &BenchmarkConfig,
) -> DnsBenchmarkResult {
    let stats = summarize_samples(samples);
    let score = weighted_score(&stats, &config.weights);
    let rejection_reason = config.thresholds.rejection_reason(&stats);
    DnsBenchmarkResult {
        server: server.clone(),
        accepted: rejection_reason.is_none(),
        rejection_reason,
        score,
        rank: None,
    }
}

fn score_key(result: &DnsBenchmarkResult) -> f64 {
    result
        .score
        .filter(|value| value.is_finite())
        .unwrap_or(f64::INFINITY)
}

fn compare_results(left: &DnsBenchmarkResult, right: &DnsBenchmarkResult) -> Ordering {
    score_key(left)
        .partial_cmp(&score_key(right))
        .unwrap_or(Ordering::Equal)
        .then_with(|| {
            let left_mean = left.stats.mean_ms.unwrap_or(f64::INFINITY);
            let right_mean = right.stats.mean_ms.unwrap_or(f64::INFINITY);
            left_mean
                .partial_cmp(&right_mean)
                .unwrap_or(Ordering::Equal)
        })
        .then_with(|| left.server.address.cmp(&right.server.address))
}

/// Split results into (ranked accepted, rejected), best first. Only
/// accepted servers enter the ranking; rejected ones keep their
/// rejection reason for the saved report/UI diagnostics.
pub fn rank_results(
    results: Vec<DnsBenchmarkResult>,
) -> (Vec<DnsBenchmarkResult>, Vec<DnsBenchmarkResult>) {
    let mut accepted = Vec::new();
    let mut rejected = Vec::new();
    for result in results {
        if result.accepted {
            accepted.push(result);
        } else {
            rejected.push(result);
        }
    }
    accepted.sort_by(compare_results);
    rejected.sort_by(compare_results);
    for (index, result) in accepted.iter_mut().enumerate() {
        result.rank = Some(index + 1);
    }
    for result in &mut rejected {
        result.rank = None;
    }
    (accepted, rejected)
}

/// The persisted benchmark report (`dns-benchmark.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub schema_version: u32,
    pub generated_at_unix_seconds: u64,
    pub samples_per_server: usize,
    pub query_timeout_ms: u64,
    pub current_system_dns: Vec<String>,
    /// Accepted servers, ranked best first.
    pub ranked: Vec<DnsBenchmarkResult>,
    /// Servers that crossed a threshold, with reasons.
    pub rejected: Vec<DnsBenchmarkResult>,
}

impl BenchmarkReport {
    pub fn summary_line(&self) -> String {
        format!(
            "Saved · {} accepted · {} rejected",
            self.ranked.len(),
            self.rejected.len()
        )
    }
}

fn now_unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// Benchmark every server with an injected prober (one call per sample).
/// The prober returns `Some(latency)` for an answered query and `None`
/// for loss/timeout. This is the testable core: no sockets involved.
pub fn benchmark_with_prober<F>(
    servers: &[DnsServer],
    system_dns: &[IpAddr],
    config: &BenchmarkConfig,
    prober: F,
) -> BenchmarkReport
where
    F: FnMut(&DnsServer) -> Option<Duration>,
{
    let cancelled = AtomicBool::new(false);
    benchmark_with_prober_cancellable(servers, system_dns, config, &cancelled, prober)
        .expect("an uncancelled benchmark always completes")
}

fn benchmark_with_prober_cancellable<F>(
    servers: &[DnsServer],
    system_dns: &[IpAddr],
    config: &BenchmarkConfig,
    cancelled: &AtomicBool,
    mut prober: F,
) -> Option<BenchmarkReport>
where
    F: FnMut(&DnsServer) -> Option<Duration>,
{
    let samples_per_server = config.samples_per_server.max(1);
    let mut results = Vec::with_capacity(servers.len());
    for server in servers {
        if cancelled.load(AtomicOrdering::Acquire) {
            return None;
        }
        let mut samples = Vec::with_capacity(samples_per_server);
        for _ in 0..samples_per_server {
            if cancelled.load(AtomicOrdering::Acquire) {
                return None;
            }
            samples.push(prober(server));
        }
        results.push(evaluate_server(server, &samples, config));
    }
    let (ranked, rejected) = rank_results(results);
    Some(BenchmarkReport {
        schema_version: REPORT_SCHEMA_VERSION,
        generated_at_unix_seconds: now_unix_seconds(),
        samples_per_server,
        query_timeout_ms: config.timeout.as_millis() as u64,
        current_system_dns: dedup_ip_addresses(system_dns)
            .iter()
            .map(IpAddr::to_string)
            .collect(),
        ranked,
        rejected,
    })
}

/// Build a minimal DNS `A` query packet for `name`.
pub fn build_dns_query(id: u16, name: &str) -> Option<Vec<u8>> {
    let trimmed = name.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > 253 {
        return None;
    }
    let mut packet = Vec::with_capacity(12 + trimmed.len() + 6);
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&0x0100u16.to_be_bytes()); // RD set, opcode 0
    packet.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    packet.extend_from_slice(&0u16.to_be_bytes()); // ANCOUNT
    packet.extend_from_slice(&0u16.to_be_bytes()); // NSCOUNT
    packet.extend_from_slice(&0u16.to_be_bytes()); // ARCOUNT
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        if !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return None;
        }
        packet.push(u8::try_from(label.len()).ok()?);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&DNS_TYPE_A.to_be_bytes());
    packet.extend_from_slice(&DNS_CLASS_IN.to_be_bytes());
    Some(packet)
}

/// True when `packet` is a successful response to query `expected_id`:
/// matching ID, QR bit set, RCODE 0, at least one question and answer.
pub fn is_successful_dns_response(expected_id: u16, packet: &[u8]) -> bool {
    if packet.len() < 12 {
        return false;
    }
    let id = u16::from_be_bytes([packet[0], packet[1]]);
    let flags = u16::from_be_bytes([packet[2], packet[3]]);
    let qdcount = u16::from_be_bytes([packet[4], packet[5]]);
    let ancount = u16::from_be_bytes([packet[6], packet[7]]);
    id == expected_id && flags & 0x8000 != 0 && flags & 0x000f == 0 && qdcount > 0 && ancount > 0
}

/// Real UDP prober: sends `build_dns_query` to `server:53` and times the
/// first valid response. Every socket error is one lost sample.
pub struct UdpDnsProber {
    timeout: Duration,
    query_name: String,
    counter: AtomicU32,
}

impl UdpDnsProber {
    pub fn new(timeout: Duration, query_name: String) -> Self {
        Self {
            timeout,
            query_name,
            counter: AtomicU32::new(0),
        }
    }

    fn next_query_id(&self) -> u16 {
        let counter = self.counter.fetch_add(1, AtomicOrdering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos() as u32)
            .unwrap_or(0);
        ((counter ^ nanos ^ std::process::id()) & 0xffff) as u16
    }

    pub fn probe(&self, server: &DnsServer) -> Option<Duration> {
        let address = server.ip_address()?;
        let bind_address = if address.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        };
        let socket = UdpSocket::bind(bind_address).ok()?;
        socket.set_read_timeout(Some(self.timeout)).ok()?;
        socket.set_write_timeout(Some(self.timeout)).ok()?;
        socket.connect((address, DNS_PORT)).ok()?;
        let id = self.next_query_id();
        let packet = build_dns_query(id, &self.query_name)?;
        let started = Instant::now();
        socket.send(&packet).ok()?;
        let mut buffer = [0u8; 2048];
        let received = socket.recv(&mut buffer).ok()?;
        if !is_successful_dns_response(id, &buffer[..received]) {
            return None;
        }
        Some(started.elapsed())
    }
}

/// Benchmark with the real UDP prober. Offline hosts simply produce a
/// report in which every server is rejected at 100 % loss.
pub fn benchmark_all(
    servers: &[DnsServer],
    system_dns: &[IpAddr],
    config: &BenchmarkConfig,
) -> BenchmarkReport {
    let prober = UdpDnsProber::new(config.timeout, config.query_name.clone());
    benchmark_with_prober(servers, system_dns, config, |server| prober.probe(server))
}

fn parse_ip_suffix(suffix: &str) -> Option<IpAddr> {
    // Drop an ipconfig zone id (`fe80::1%12`) before parsing.
    let host = suffix.trim().split('%').next()?;
    host.trim().parse().ok()
}

/// Parse `nameserver` lines from resolv.conf contents.
pub fn parse_resolv_conf(contents: &str) -> Vec<IpAddr> {
    let mut out = Vec::new();
    for line in contents.lines() {
        let without_comment = line.split('#').next().unwrap_or("");
        let mut fields = without_comment.split_whitespace();
        if fields.next() == Some("nameserver") {
            if let Some(raw) = fields.next() {
                let cleaned = raw.split('%').next().unwrap_or(raw);
                if let Ok(ip) = cleaned.parse::<IpAddr>() {
                    push_unique_ip(&mut out, ip);
                }
            }
        }
    }
    out
}

/// Parse DNS servers from Windows `ipconfig /all` output, including
/// indented continuation lines that start with `:`.
pub fn parse_windows_ipconfig_dns(contents: &str) -> Vec<IpAddr> {
    let mut out = Vec::new();
    let mut in_dns_section = false;
    for line in contents.lines() {
        if line.contains("DNS Servers") {
            in_dns_section = true;
            if let Some(suffix) = line.split(": ").nth(1) {
                if let Some(ip) = parse_ip_suffix(suffix) {
                    push_unique_ip(&mut out, ip);
                }
            }
            continue;
        }
        if in_dns_section {
            let trimmed = line.trim();
            if trimmed.starts_with(':') {
                if let Some(suffix) = trimmed.split(": ").nth(1).or_else(|| {
                    trimmed
                        .split(':')
                        .nth(1)
                        .map(|rest| rest.trim())
                }) {
                    if let Some(ip) = parse_ip_suffix(suffix) {
                        push_unique_ip(&mut out, ip);
                    }
                }
            } else {
                // Blank line, next adapter, or next labelled field:
                // the DNS continuation list has ended.
                in_dns_section = false;
            }
        }
    }
    out
}

/// The system's currently configured DNS resolvers (read-only).
/// Any failure yields an empty list instead of an error.
pub fn system_dns_servers() -> Vec<IpAddr> {
    #[cfg(target_os = "windows")]
    {
        use std::process::Command;
        match Command::new("ipconfig").arg("/all").output() {
            Ok(output) if output.status.success() => {
                parse_windows_ipconfig_dns(&String::from_utf8_lossy(&output.stdout))
            }
            _ => Vec::new(),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        match fs::read_to_string("/etc/resolv.conf") {
            Ok(contents) => parse_resolv_conf(&contents),
            Err(_) => Vec::new(),
        }
    }
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", std::process::id()));
    PathBuf::from(name)
}

pub fn default_report_path() -> Result<PathBuf> {
    Ok(crate::config::AppConfig::default_directory()?.join(REPORT_FILE_NAME))
}

/// Persist the report atomically (temp file + rename, like the config).
pub fn save_report_to(path: &Path, report: &BenchmarkReport) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).with_context(|| {
                format!("could not create report directory {}", parent.display())
            })?;
        }
    }
    let contents =
        toml::to_string_pretty(report).context("could not serialize DNS benchmark report")?;
    let temp_path = temporary_path(path);
    fs::write(&temp_path, contents)
        .with_context(|| format!("could not write temporary report {}", temp_path.display()))?;
    fs::rename(&temp_path, path)
        .with_context(|| format!("could not replace report at {}", path.display()))?;
    Ok(())
}

/// Load a saved report; a missing file is `Ok(None)`, not an error.
pub fn load_report_from(path: &Path) -> Result<Option<BenchmarkReport>> {
    if !path.exists() {
        return Ok(None);
    }
    let contents = fs::read_to_string(path)
        .with_context(|| format!("could not read DNS benchmark report at {}", path.display()))?;
    let report: BenchmarkReport = toml::from_str(&contents)
        .with_context(|| format!("could not parse DNS benchmark report at {}", path.display()))?;
    Ok(Some(report))
}

pub fn format_current_system_dns(addresses: &[String]) -> String {
    if addresses.is_empty() {
        "Current system DNS: not detected".to_owned()
    } else {
        format!("Current system DNS: {}", addresses.join(", "))
    }
}

/// Human-readable ranking lines for the Network page. Rejected servers
/// are summarized by count; their reasons live in the saved report.
pub fn format_ranking(report: &BenchmarkReport) -> String {
    if report.ranked.is_empty() {
        if report.rejected.is_empty() {
            return "No DNS servers were benchmarked yet.".to_owned();
        }
        return format!(
            "No DNS server passed the acceptance thresholds. \
             {} rejected — reasons are saved in {} for inspection.",
            report.rejected.len(),
            REPORT_FILE_NAME
        );
    }
    report
        .ranked
        .iter()
        .map(|result| {
            let rank = result.rank.unwrap_or(0);
            let mean = result.stats.mean_ms.unwrap_or(0.0);
            let jitter = result.stats.jitter_ms.unwrap_or(0.0);
            let score = result.score.unwrap_or(0.0);
            let system_marker = if result.server.is_system {
                " · current system"
            } else {
                ""
            };
            format!(
                "#{rank} {} ({}) — {mean:.1} ms avg · jitter {jitter:.1} ms · loss {:.0}% · score {score:.1}{system_marker}",
                result.server.provider,
                result.server.address,
                result.stats.loss_rate * 100.0,
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub type LatestDnsReport = Arc<Mutex<Option<Arc<BenchmarkReport>>>>;

/// Lowers the current thread's priority on Windows; a no-op elsewhere
/// (the benchmark thread is background and network-bound there).
#[cfg(target_os = "windows")]
fn apply_lowest_thread_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST,
    };
    // SAFETY: GetCurrentThread/SetThreadPriority on the calling thread.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_lowest_thread_priority() {}

fn run_benchmark_once(
    report_path: &Path,
    config: &BenchmarkConfig,
    cancelled: &AtomicBool,
) -> Option<BenchmarkReport> {
    let system_dns = system_dns_servers();
    let servers = candidate_servers(&system_dns);
    let prober = UdpDnsProber::new(config.timeout, config.query_name.clone());
    let report = benchmark_with_prober_cancellable(
        &servers,
        &system_dns,
        config,
        cancelled,
        |server| prober.probe(server),
    )?;
    if cancelled.load(AtomicOrdering::Acquire) {
        return None;
    }
    match save_report_to(report_path, &report) {
        Ok(()) => info!(
            accepted = report.ranked.len(),
            rejected = report.rejected.len(),
            path = %report_path.display(),
            "DNS benchmark finished and saved"
        ),
        Err(error) => warn!(
            %error,
            path = %report_path.display(),
            "DNS benchmark could not be saved"
        ),
    }
    Some(report)
}

/// Background benchmark runner: one low-priority thread at a time,
/// started automatically at launch and re-runnable manually (R4/R5).
/// Overlapping starts are refused instead of stacking up threads.
pub struct DnsBenchmarkWorker {
    latest: LatestDnsReport,
    running: Arc<AtomicBool>,
    cancelled: Arc<AtomicBool>,
}

impl Default for DnsBenchmarkWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl DnsBenchmarkWorker {
    pub fn new() -> Self {
        Self {
            latest: Arc::new(Mutex::new(None)),
            running: Arc::new(AtomicBool::new(false)),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn latest(&self) -> LatestDnsReport {
        Arc::clone(&self.latest)
    }

    pub fn is_running(&self) -> bool {
        self.running.load(AtomicOrdering::Acquire)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, AtomicOrdering::Release);
    }

    /// Seed the slot with a previously saved report (shown at startup
    /// while the fresh background benchmark runs).
    pub fn seed_latest(&self, report: BenchmarkReport) {
        if let Ok(mut slot) = self.latest.lock() {
            *slot = Some(Arc::new(report));
        }
    }

    pub(crate) fn try_begin_run(&self) -> bool {
        self.running
            .compare_exchange(
                false,
                true,
                AtomicOrdering::AcqRel,
                AtomicOrdering::Acquire,
            )
            .is_ok()
    }

    pub(crate) fn end_run(&self) {
        self.running.store(false, AtomicOrdering::Release);
    }

    /// Start a background run. Returns `false` when one is already in
    /// flight (manual re-runs included) or the thread cannot spawn.
    pub fn start(&self, report_path: PathBuf, config: BenchmarkConfig) -> bool {
        if !self.try_begin_run() {
            info!("DNS benchmark already running; ignoring overlapping start");
            return false;
        }
        self.cancelled.store(false, AtomicOrdering::Release);
        let latest = Arc::clone(&self.latest);
        let running = Arc::clone(&self.running);
        let cancelled = Arc::clone(&self.cancelled);
        let spawned = std::thread::Builder::new()
            .name("titan-dns-benchmark".to_owned())
            .spawn(move || {
                apply_lowest_thread_priority();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_benchmark_once(&report_path, &config, &cancelled)
                }));
                match outcome {
                    Ok(Some(report)) => {
                        match latest.lock() {
                            Ok(mut slot) => *slot = Some(Arc::new(report)),
                            Err(_) => warn!("DNS report mailbox lock poisoned; result dropped"),
                        }
                    }
                    Ok(None) => info!("DNS benchmark cancelled before completion"),
                    Err(_) => warn!("DNS benchmark panicked; keeping any previous report"),
                }
                running.store(false, AtomicOrdering::Release);
            });
        match spawned {
            Ok(_) => true,
            Err(error) => {
                warn!(%error, "could not spawn DNS benchmark thread");
                self.end_run();
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn server(provider: &str, address: &str) -> DnsServer {
        DnsServer::new(provider, address, false)
    }

    fn ms(values: &[Option<f64>]) -> Vec<Option<Duration>> {
        values
            .iter()
            .map(|value| value.map(|v| Duration::from_secs_f64(v / 1_000.0)))
            .collect()
    }

    fn unique_temp_report_path() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before Unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "titan-dns-benchmark-test-{}-{nonce}.toml",
            std::process::id()
        ))
    }

    #[test]
    fn jitter_and_packet_loss_come_from_the_sample_sequence() {
        // 10, 20, lost, 30 ms: mean 20, population stdev sqrt(200/3),
        // one of four samples lost.
        let stats = summarize_samples(&ms(&[Some(10.0), Some(20.0), None, Some(30.0)]));
        assert_eq!(stats.samples_total, 4);
        assert_eq!(stats.samples_succeeded, 3);
        assert_eq!(stats.mean_ms, Some(20.0));
        let expected_jitter = (200.0f64 / 3.0).sqrt();
        let jitter = stats.jitter_ms.expect("jitter with successes");
        assert!((jitter - expected_jitter).abs() < 1e-9);
        assert_eq!(stats.loss_rate, 0.25);

        let single = summarize_samples(&ms(&[Some(42.0)]));
        assert_eq!(single.jitter_ms, Some(0.0));
        assert_eq!(single.loss_rate, 0.0);
    }

    #[test]
    fn all_lost_and_empty_sequences_have_no_mean_and_full_loss() {
        let lost = summarize_samples(&ms(&[None, None]));
        assert_eq!(lost.mean_ms, None);
        assert_eq!(lost.jitter_ms, None);
        assert_eq!(lost.loss_rate, 1.0);

        let empty = summarize_samples(&[]);
        assert_eq!(empty.samples_total, 0);
        assert_eq!(empty.mean_ms, None);
        assert_eq!(empty.loss_rate, 1.0);
    }

    #[test]
    fn weighted_scoring_and_ranking_order_the_sample_table() {
        let config = BenchmarkConfig::default();
        let fast = server("Fast", "1.1.1.1");
        let steady = server("Steady", "8.8.8.8");
        let lossy = server("Lossy", "9.9.9.9");

        let fast_result = evaluate_server(
            &fast,
            &ms(&[Some(10.0), Some(12.0), Some(11.0)]),
            &config,
        );
        let steady_result =
            evaluate_server(&steady, &ms(&[Some(20.0), Some(20.0), Some(20.0)]), &config);
        let lossy_result = evaluate_server(
            &lossy,
            &ms(&[Some(5.0), Some(5.0), None, None]),
            &config,
        );

        // fast: 0.6*11 + 0.25*0.8165 = 6.80; steady: 0.6*20 = 12.
        let fast_score = fast_result.score.expect("score");
        assert!((fast_score - 6.804_124).abs() < 1e-6);
        assert_eq!(steady_result.score, Some(12.0));
        // The loss penalty dominates the lossy's tiny latency.
        assert!(lossy_result.score.expect("score") > steady_result.score.expect("score"));

        let (ranked, rejected) = rank_results(vec![steady_result, lossy_result, fast_result]);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].server.provider, "Fast");
        assert_eq!(ranked[0].rank, Some(1));
        assert_eq!(ranked[1].server.provider, "Steady");
        assert_eq!(ranked[1].rank, Some(2));
        assert_eq!(rejected.len(), 1);
        assert_eq!(rejected[0].server.provider, "Lossy");
        assert_eq!(rejected[0].rank, None);
    }

    #[test]
    fn packet_loss_above_threshold_rejects_the_server() {
        let config = BenchmarkConfig::default();
        let result = evaluate_server(
            &server("Lossy", "1.1.1.1"),
            &ms(&[Some(10.0), None, None, None]),
            &config,
        );
        assert_eq!(result.stats.loss_rate, 0.75);
        assert!(!result.accepted);
        let reason = result.rejection_reason.expect("rejection reason");
        assert!(reason.contains("packet loss"), "reason was: {reason}");

        // Exactly at the threshold is still accepted on loss alone.
        let edge = evaluate_server(
            &server("Edge", "8.8.8.8"),
            &ms(&[Some(10.0), Some(10.0), Some(10.0), None]),
            &config,
        );
        assert!(edge.accepted, "reason was: {:?}", edge.rejection_reason);
    }

    #[test]
    fn excessive_latency_and_jitter_are_rejected_too() {
        let config = BenchmarkConfig::default();
        let slow = evaluate_server(
            &server("Slow", "1.1.1.1"),
            &ms(&[Some(400.0), Some(400.0), Some(400.0)]),
            &config,
        );
        assert!(!slow.accepted);
        assert!(
            slow.rejection_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("average latency"))
        );

        let erratic = evaluate_server(
            &server("Erratic", "8.8.8.8"),
            &ms(&[Some(10.0), Some(300.0), Some(10.0)]),
            &config,
        );
        assert!(!erratic.accepted);
        assert!(
            erratic.rejection_reason
                .as_deref()
                .is_some_and(|reason| reason.contains("jitter"))
        );
    }

    #[test]
    fn no_network_benchmark_completes_without_crashing() {
        let servers = vec![server("Cloudflare", "1.1.1.1"), server("Google", "8.8.8.8")];
        let config = BenchmarkConfig::default();
        let report = benchmark_with_prober(&servers, &[], &config, |_server| None);
        assert!(report.ranked.is_empty());
        assert_eq!(report.rejected.len(), 2);
        assert!(report
            .rejected
            .iter()
            .all(|result| result.stats.loss_rate == 1.0 && !result.accepted));
        assert!(report.current_system_dns.is_empty());

        // No servers at all is equally harmless.
        let empty = benchmark_with_prober(&[], &[], &config, |_server| None);
        assert!(empty.ranked.is_empty() && empty.rejected.is_empty());
    }

    #[test]
    fn benchmark_asks_the_prober_for_every_sample() {
        let servers = vec![server("Cloudflare", "1.1.1.1")];
        let config = BenchmarkConfig {
            samples_per_server: 4,
            ..BenchmarkConfig::default()
        };
        let mut calls = 0usize;
        let report = benchmark_with_prober(&servers, &[], &config, |_server| {
            calls += 1;
            Some(Duration::from_millis(10))
        });
        assert_eq!(calls, 4);
        assert_eq!(report.samples_per_server, 4);
        assert_eq!(report.ranked.len(), 1);
        assert_eq!(report.ranked[0].stats.samples_succeeded, 4);
    }

    #[test]
    fn catalogue_addresses_are_valid_unique_and_include_the_well_known() {
        let catalogue = dns_catalogue();
        let mut seen = HashSet::new();
        for entry in &catalogue {
            assert!(entry.ipv4.parse::<IpAddr>().is_ok(), "{}", entry.ipv4);
            assert!(seen.insert(entry.ipv4.clone()), "duplicate {}", entry.ipv4);
            if let Some(ipv6) = &entry.ipv6 {
                assert!(ipv6.parse::<IpAddr>().is_ok(), "{ipv6}");
            }
        }
        let defaults = default_public_dns();
        let addresses: Vec<&str> = defaults.iter().map(|s| s.address.as_str()).collect();
        assert!(addresses.contains(&"1.1.1.1"));
        assert!(addresses.contains(&"8.8.8.8"));
        assert!(addresses.contains(&"9.9.9.9"));
        assert!(defaults.iter().all(|s| !s.is_system));
    }

    #[test]
    fn candidates_add_current_system_dns_without_duplicates() {
        let system: Vec<IpAddr> = vec![
            "1.1.1.1".parse().expect("ip"),
            "192.168.1.1".parse().expect("ip"),
            "192.168.1.1".parse().expect("ip"),
        ];
        let candidates = candidate_servers(&system);
        let matches: Vec<&DnsServer> = candidates
            .iter()
            .filter(|s| s.address == "192.168.1.1")
            .collect();
        assert_eq!(matches.len(), 1);
        assert!(matches[0].is_system);
        let cloudflare = candidates
            .iter()
            .find(|s| s.address == "1.1.1.1")
            .expect("cloudflare present");
        assert!(cloudflare.is_system);
        assert_eq!(candidates.len(), default_public_dns().len() + 1);
    }

    #[test]
    fn resolv_conf_and_ipconfig_parsers_find_the_system_dns() {
        let resolv = "# comment\nnameserver 192.168.1.1\nnameserver 2606:4700:4700::1111 # cloudflare\nsearch lan\n";
        assert_eq!(
            parse_resolv_conf(resolv),
            vec![
                "192.168.1.1".parse::<IpAddr>().expect("ip"),
                "2606:4700:4700::1111".parse::<IpAddr>().expect("ip"),
            ]
        );

        let ipconfig = "\
Ethernet adapter Ethernet:\r\n\
   IPv4 Address. . . . . . . . . . . : 192.168.1.20\r\n\
   DNS Servers . . . . . . . . . . . : 192.168.1.1\r\n\
                                       : 8.8.8.8\r\n\
   NetBIOS over Tcpip. . . . . . . . : Enabled\r\n\
\r\n\
Wireless LAN adapter Wi-Fi:\r\n\
   DNS Servers . . . . . . . . . . . : 9.9.9.9\r\n";
        assert_eq!(
            parse_windows_ipconfig_dns(ipconfig),
            vec![
                "192.168.1.1".parse::<IpAddr>().expect("ip"),
                "8.8.8.8".parse::<IpAddr>().expect("ip"),
                "9.9.9.9".parse::<IpAddr>().expect("ip"),
            ]
        );
    }

    #[test]
    fn report_round_trips_through_the_local_file() {
        let servers = vec![server("Cloudflare", "1.1.1.1"), server("Lossy", "8.8.8.8")];
        let config = BenchmarkConfig::default();
        let mut step = 0usize;
        let report = benchmark_with_prober(&servers, &[], &config, |server| {
            step += 1;
            if server.address == "1.1.1.1" {
                Some(Duration::from_millis(12))
            } else if step % 2 == 0 {
                Some(Duration::from_millis(9))
            } else {
                None
            }
        });
        assert_eq!(report.ranked.len(), 1);

        let path = unique_temp_report_path();
        save_report_to(&path, &report).expect("report should save");
        let loaded = load_report_from(&path)
            .expect("report should load")
            .expect("report should exist");
        let _ = fs::remove_file(&path);

        assert_eq!(loaded.schema_version, REPORT_SCHEMA_VERSION);
        assert_eq!(loaded.samples_per_server, report.samples_per_server);
        assert_eq!(loaded.ranked.len(), 1);
        assert_eq!(loaded.ranked[0].server.provider, "Cloudflare");
        assert_eq!(loaded.ranked[0].rank, Some(1));
        assert!(!loaded.rejected.is_empty());
        assert!(loaded.rejected[0].rejection_reason.is_some());
    }

    #[test]
    fn missing_report_file_loads_as_none_not_an_error() {
        let path = unique_temp_report_path();
        assert!(!path.exists());
        let loaded = load_report_from(&path).expect("missing file is not an error");
        assert!(loaded.is_none());
    }

    fn response_packet(id: u16, qr: bool, rcode: u16, ancount: u16) -> Vec<u8> {
        let mut flags = if qr { 0x8000 } else { 0x0000 };
        flags |= 0x0100;
        flags |= rcode & 0x000f;
        let mut packet = Vec::new();
        packet.extend_from_slice(&id.to_be_bytes());
        packet.extend_from_slice(&flags.to_be_bytes());
        packet.extend_from_slice(&1u16.to_be_bytes());
        packet.extend_from_slice(&ancount.to_be_bytes());
        packet.extend_from_slice(&0u16.to_be_bytes());
        packet.extend_from_slice(&0u16.to_be_bytes());
        packet
    }

    #[test]
    fn query_packets_and_responses_are_validated() {
        let packet = build_dns_query(0x1234, "example.com").expect("query builds");
        assert_eq!(&packet[0..2], &[0x12, 0x34]);
        assert_eq!(&packet[12..13], &[7]);
        assert_eq!(&packet[13..20], b"example");
        assert_eq!(*packet.last().expect("last qclass byte"), 1);
        assert!(build_dns_query(1, "").is_none());
        assert!(build_dns_query(1, "bad..name").is_none());
        assert!(build_dns_query(1, "bad name!.com").is_none());

        assert!(is_successful_dns_response(0x1234, &response_packet(0x1234, true, 0, 1)));
        // Wrong ID, a query (not a response), SERVFAIL-ish RCODE,
        // zero answers and a truncated packet are all failures.
        assert!(!is_successful_dns_response(0x1234, &response_packet(0x9999, true, 0, 1)));
        assert!(!is_successful_dns_response(0x1234, &response_packet(0x1234, false, 0, 1)));
        assert!(!is_successful_dns_response(0x1234, &response_packet(0x1234, true, 3, 0)));
        assert!(!is_successful_dns_response(0x1234, &response_packet(0x1234, true, 0, 0)));
        assert!(!is_successful_dns_response(0x1234, &[0x12, 0x34]));
    }

    #[test]
    fn ranking_text_shows_rank_and_marks_the_system_server() {
        let mut system_server = server("Current system DNS", "192.168.1.1");
        system_server.is_system = true;
        let config = BenchmarkConfig::default();
        let report = benchmark_with_prober(
            &[system_server],
            &["192.168.1.1".parse().expect("ip")],
            &config,
            |_server| Some(Duration::from_millis(8)),
        );
        let text = format_ranking(&report);
        assert!(text.contains("#1 Current system DNS (192.168.1.1)"), "{text}");
        assert!(text.contains("current system"), "{text}");
        assert!(text.contains("8.0 ms avg"), "{text}");
        assert_eq!(
            format_current_system_dns(&report.current_system_dns),
            "Current system DNS: 192.168.1.1"
        );
        assert_eq!(
            format_current_system_dns(&[]),
            "Current system DNS: not detected"
        );
    }

    #[test]
    fn worker_refuses_overlapping_runs_until_the_first_ends() {
        let worker = DnsBenchmarkWorker::new();
        assert!(!worker.is_running());
        assert!(worker.try_begin_run());
        assert!(worker.is_running());
        assert!(!worker.try_begin_run());
        worker.end_run();
        assert!(!worker.is_running());
        assert!(worker.try_begin_run());
        worker.end_run();
    }
}
