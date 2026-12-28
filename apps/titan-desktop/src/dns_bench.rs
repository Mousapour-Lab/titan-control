//! Read-only DNS benchmark runner (ticket 14).
//!
//! The runner sends a handful of ordinary DNS queries to every candidate
//! resolver, measures the round-trip time, and feeds the samples into the
//! pure scoring functions in [`crate::dns_ranking`]. Nothing here changes a
//! Windows DNS setting: the feature only produces a ranked, locally saved
//! report (switching is ticket 17 and is out of scope).
//!
//! Design:
//! * the full benchmark runs on a dedicated background thread whose priority
//!   is lowered where the OS supports it (Windows `THREAD_PRIORITY_BELOW_NORMAL`);
//! * progress and the final report reach the UI through a channel, so the
//!   Slint event loop never blocks on network I/O;
//! * the last report is stored as TOML next to `settings.toml`
//!   (`dns-benchmark.toml`) and reloaded at startup.

use crate::dns_ranking::{self, DnsMetrics, Thresholds};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{info, warn};

/// Number of queries sent to each resolver per benchmark run.
pub const SAMPLE_COUNT: usize = 6;
/// Timeout for a single query; a timeout counts as a lost query.
pub const QUERY_TIMEOUT_MS: u64 = 800;
/// Stable, cache-friendly query name used for every probe.
pub const QUERY_NAME: &str = "example.com";
/// File name of the locally stored report.
pub const REPORT_FILE_NAME: &str = "dns-benchmark.toml";

/// One public resolver offered as a benchmark candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PublicResolver {
    pub id: &'static str,
    pub name: &'static str,
    pub ipv4: &'static str,
    pub ipv6: &'static str,
}

/// Default public resolver candidates. IPv4 endpoints are probed; IPv6
/// addresses are listed for reference (and for the later switching ticket).
pub const PUBLIC_RESOLVERS: &[PublicResolver] = &[
    PublicResolver {
        id: "cloudflare",
        name: "Cloudflare",
        ipv4: "1.1.1.1",
        ipv6: "2606:4700:4700::1111",
    },
    PublicResolver {
        id: "google",
        name: "Google Public DNS",
        ipv4: "8.8.8.8",
        ipv6: "2001:4860:4860::8888",
    },
    PublicResolver {
        id: "quad9",
        name: "Quad9",
        ipv4: "9.9.9.9",
        ipv6: "2620:fe::fe",
    },
    PublicResolver {
        id: "opendns",
        name: "OpenDNS",
        ipv4: "208.67.222.222",
        ipv6: "2620:119:35::35",
    },
    PublicResolver {
        id: "adguard",
        name: "AdGuard DNS",
        ipv4: "94.140.14.14",
        ipv6: "2a10:50c0::ad1:ff",
    },
];

/// A resolver that is either the current system DNS or a public candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolverCandidate {
    /// Stable identifier used for ranking (`cloudflare`, `system:1.1.1.1`).
    pub id: String,
    /// Human readable name shown in the UI and the saved report.
    pub name: String,
    /// IPv4 endpoint that is actually probed.
    pub ipv4: String,
    /// IPv6 endpoint kept for reference only.
    pub ipv6: String,
    /// True for a resolver discovered from the current system configuration.
    pub system: bool,
}

impl ResolverCandidate {
    /// Socket address probed for this candidate; `None` if the stored IPv4
    /// text is not a valid address.
    pub fn address(&self) -> Option<SocketAddr> {
        let ip: IpAddr = self.ipv4.parse().ok()?;
        Some(SocketAddr::new(ip, 53))
    }
}

/// One measured server in a benchmark report.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DnsReportEntry {
    /// 1-based rank among accepted servers; `None` when rejected.
    pub rank: Option<u32>,
    pub id: String,
    pub name: String,
    pub address: String,
    pub ipv6: String,
    pub system: bool,
    /// Mean round-trip time in ms; `None` when no query was answered.
    pub mean_ms: Option<f64>,
    /// Population standard deviation of the round-trip times in ms.
    pub jitter_ms: Option<f64>,
    /// Lost-query percentage (0.0 ..= 100.0).
    pub loss_pct: f64,
    /// Weighted score (lower is better); `None` when unbounded.
    pub score: Option<f64>,
    /// False when the server exceeded at least one threshold.
    pub accepted: bool,
}

impl Default for DnsReportEntry {
    fn default() -> Self {
        Self {
            rank: None,
            id: String::new(),
            name: String::new(),
            address: String::new(),
            ipv6: String::new(),
            system: false,
            mean_ms: None,
            jitter_ms: None,
            loss_pct: 0.0,
            score: None,
            accepted: false,
        }
    }
}

/// The complete result of one benchmark run, persisted as TOML.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DnsBenchmarkReport {
    pub schema_version: u32,
    /// Completion time in Unix seconds (UTC).
    pub completed_at_unix_seconds: u64,
    pub samples_per_server: u32,
    pub query_name: String,
    /// DNS servers read from the current system configuration.
    pub system_resolvers: Vec<String>,
    /// Every measured server in candidate order; the rank field orders them.
    pub entries: Vec<DnsReportEntry>,
}

impl Default for DnsBenchmarkReport {
    fn default() -> Self {
        Self {
            schema_version: 1,
            completed_at_unix_seconds: 0,
            samples_per_server: 0,
            query_name: QUERY_NAME.to_owned(),
            system_resolvers: Vec::new(),
            entries: Vec::new(),
        }
    }
}

/// Transport used by the benchmark. Tests inject a fake probe so no packet
/// leaves the machine.
pub trait QueryProbe {
    /// Returns the round-trip time in milliseconds, or `None` for a lost
    /// query (timeout, refused, malformed answer).
    fn query(&self, server: SocketAddr, name: &str, timeout: Duration) -> Option<f64>;
}

/// UDP DNS probe built on `std::net`; no third-party resolver crate.
#[derive(Debug, Default)]
pub struct UdpDnsProbe {
    next_id: AtomicU16,
}

/// Lifecycle events published by a background benchmark thread.
#[derive(Debug)]
pub enum BenchmarkEvent {
    /// The worker started and is about to query the candidates.
    Started,
    /// The benchmark finished and (if possible) the report was saved.
    Finished(Box<DnsBenchmarkReport>),
    /// The worker could not finish; the message is user-facing.
    Failed(String),
}

/// Handle to a running background benchmark.
pub struct BenchmarkRun {
    pub receiver: Receiver<BenchmarkEvent>,
}

/// Build the DNS query packet for an A/IN question.
pub fn build_query(id: u16, name: &str) -> Vec<u8> {
    todo!("ticket 14: build_query({id}, {name})")
}

/// True when `response` is a reply that answers query `id` successfully.
pub fn is_valid_response(response: &[u8], id: u16) -> bool {
    todo!("ticket 14: is_valid_response({}, {id})", response.len())
}

/// Parse `nameserver` lines from a resolv.conf-style file (the non-Windows
/// development fallback; Windows uses WMI in `system_resolver_addresses`).
pub fn parse_resolv_conf(contents: &str) -> Vec<IpAddr> {
    todo!("ticket 14: parse_resolv_conf({contents:?})")
}

/// DNS servers configured on this machine, in discovery order.
pub fn system_resolver_addresses() -> Vec<IpAddr> {
    todo!("ticket 14: system_resolver_addresses()")
}

/// System resolvers first, then the public defaults. Duplicate IPv4
/// endpoints are only listed once.
pub fn candidates(system: &[IpAddr]) -> Vec<ResolverCandidate> {
    todo!("ticket 14: candidates({system:?})")
}

/// Measure every candidate and score the results.
pub fn benchmark_with(
    probe: &dyn QueryProbe,
    servers: &[ResolverCandidate],
    samples: usize,
    thresholds: &Thresholds,
) -> DnsBenchmarkReport {
    todo!("ticket 14: benchmark_with({}, {samples})", servers.len())
}

/// Run a full benchmark on the current thread (the caller picks the thread).
pub fn run_benchmark(thresholds: &Thresholds) -> DnsBenchmarkReport {
    todo!("ticket 14: run_benchmark({thresholds:?})")
}

/// Start the benchmark on a low-priority background thread.
pub fn spawn_benchmark(report_path: PathBuf) -> Result<BenchmarkRun, String> {
    todo!("ticket 14: spawn_benchmark({})", report_path.display())
}

/// Report location inside the per-user configuration directory.
pub fn report_path(config_directory: &Path) -> PathBuf {
    config_directory.join(REPORT_FILE_NAME)
}

/// Persist `report` as TOML, replacing an older report atomically.
pub fn save_report(path: &Path, report: &DnsBenchmarkReport) -> std::io::Result<()> {
    todo!("ticket 14: save_report({}, ...)", path.display())
}

/// Load a previously saved report. Missing, unreadable or incompatible
/// reports return `None` (the caller shows an empty state).
pub fn load_report(path: &Path) -> Option<DnsBenchmarkReport> {
    todo!("ticket 14: load_report({})", path.display())
}

/// One-line status for the header ("Last run …, 6 queries/server, …").
pub fn format_summary(report: &DnsBenchmarkReport) -> String {
    todo!("ticket 14: format_summary({} entries)", report.entries.len())
}

/// Multi-line ranking body for the Network page.
pub fn format_report(report: &DnsBenchmarkReport) -> String {
    todo!("ticket 14: format_report({} entries)", report.entries.len())
}

/// System DNS and candidate provenance line.
pub fn format_sources(report: &DnsBenchmarkReport) -> String {
    todo!("ticket 14: format_sources({} entries)", report.entries.len())
}

/// Format Unix seconds as `YYYY-MM-DD HH:MM UTC` without a date crate.
pub fn format_utc_timestamp(unix_seconds: u64) -> String {
    todo!("ticket 14: format_utc_timestamp({unix_seconds})")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns_ranking::{DnsMetrics, Thresholds};

    /// Probe that answers every query with a fixed round-trip time, or drops
    /// every query when built with `None` (simulated offline machine).
    struct FixedProbe {
        rtt_ms: Option<f64>,
    }

    impl QueryProbe for FixedProbe {
        fn query(&self, _server: SocketAddr, _name: &str, _timeout: Duration) -> Option<f64> {
            self.rtt_ms
        }
    }

    /// Probe that assigns an RTT per server IP, so ranking can be asserted.
    struct MapProbe {
        rtts: Vec<(&'static str, f64)>,
    }

    impl QueryProbe for MapProbe {
        fn query(&self, server: SocketAddr, _name: &str, _timeout: Duration) -> Option<f64> {
            let ip = server.ip().to_string();
            self.rtts
                .iter()
                .find(|(candidate, _)| *candidate == ip.as_str())
                .map(|(_, rtt)| *rtt)
        }
    }

    fn temp_report_path() -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "titan-dns-benchmark-test-{}-{nonce}",
                std::process::id()
            ))
            .join(REPORT_FILE_NAME)
    }

    #[test]
    fn parse_resolv_conf_extracts_unique_nameservers() {
        let contents = "# comment\nnameserver 1.1.1.1\nsearch lan\nnameserver 9.9.9.9\nnameserver 1.1.1.1\n";
        assert_eq!(
            parse_resolv_conf(contents),
            vec![
                IpAddr::from([1, 1, 1, 1]),
                IpAddr::from([9, 9, 9, 9])
            ]
        );
    }

    #[test]
    fn parse_resolv_conf_ignores_garbage_without_panicking() {
        let contents = "nameserver\nnameserver not-an-ip\nnameserver 2606:4700:4700::1111\n";
        assert_eq!(
            parse_resolv_conf(contents),
            vec!["2606:4700:4700::1111".parse::<IpAddr>().expect("ip")]
        );
        assert!(parse_resolv_conf("").is_empty());
    }

    #[test]
    fn build_query_encodes_header_and_labels() {
        let query = build_query(0x1234, QUERY_NAME);
        assert_eq!(&query[0..2], &[0x12, 0x34]);
        assert_eq!(&query[2..4], &[0x01, 0x00], "recursion desired");
        assert_eq!(&query[4..6], &[0x00, 0x01], "one question");
        assert_eq!(query[12], 7, "first label length");
        assert_eq!(&query[13..20], b"example");
        assert_eq!(*query.last().expect("trailing bytes"), 1, "A/IN class");
    }

    #[test]
    fn is_valid_response_requires_matching_id_and_success_rcode() {
        let mut response = vec![0u8; 12];
        response[0..2].copy_from_slice(&0x1234u16.to_be_bytes());
        response[2] = 0x81; // QR + RD
        assert!(is_valid_response(&response, 0x1234));
        assert!(!is_valid_response(&response, 0x1111), "wrong id");
        assert!(!is_valid_response(&response[..8], 0x1234), "short");
        response[3] = 3; // NXDOMAIN
        assert!(!is_valid_response(&response, 0x1234), "rcode");
        response[3] = 0;
        response[2] = 0x01; // not a reply
        assert!(!is_valid_response(&response, 0x1234), "not a response");
    }

    #[test]
    fn candidates_put_the_system_dns_first_and_skip_duplicates() {
        let system = vec![IpAddr::from([1, 1, 1, 1]), IpAddr::from([9, 9, 9, 9])];
        let candidates = candidates(&system);
        assert!(candidates[0].system);
        assert_eq!(candidates[0].ipv4, "1.1.1.1");
        assert_eq!(candidates[1].ipv4, "9.9.9.9");
        let public: Vec<String> = candidates
            .iter()
            .filter(|candidate| !candidate.system)
            .map(|candidate| candidate.id.clone())
            .collect();
        assert_eq!(public, vec!["google", "opendns", "adguard"]);
    }

    #[test]
    fn every_default_public_resolver_is_a_valid_candidate() {
        for resolver in PUBLIC_RESOLVERS {
            let ip: IpAddr = resolver.ipv4.parse().expect("public IPv4");
            assert!(ip.is_ipv4());
            let candidate = ResolverCandidate {
                id: resolver.id.to_owned(),
                name: resolver.name.to_owned(),
                ipv4: resolver.ipv4.to_owned(),
                ipv6: resolver.ipv6.to_owned(),
                system: false,
            };
            assert_eq!(
                candidate.address().map(|address| address.port()),
                Some(53)
            );
        }
    }

    #[test]
    fn benchmark_without_network_marks_every_server_rejected() {
        let servers = candidates(&[IpAddr::from([192, 0, 2, 53])]);
        let report = benchmark_with(
            &FixedProbe { rtt_ms: None },
            &servers,
            SAMPLE_COUNT,
            &Thresholds::default(),
        );
        assert_eq!(report.entries.len(), servers.len());
        assert!(report.entries.iter().all(|entry| !entry.accepted));
        assert!(report.entries.iter().all(|entry| entry.rank.is_none()));
        assert!(report.entries.iter().all(|entry| entry.mean_ms.is_none()));
        assert!(report.entries.iter().all(|entry| entry.loss_pct == 100.0));
        assert_eq!(report.system_resolvers, vec!["192.0.2.53".to_owned()]);
    }

    #[test]
    fn benchmark_ranks_the_fastest_public_resolver_first() {
        let servers = candidates(&[]);
        let report = benchmark_with(
            &MapProbe {
                rtts: vec![("1.1.1.1", 5.0), ("8.8.8.8", 40.0), ("9.9.9.9", 20.0)],
            },
            &servers,
            SAMPLE_COUNT,
            &Thresholds::default(),
        );
        let cloudflare = report
            .entries
            .iter()
            .find(|entry| entry.id == "cloudflare")
            .expect("cloudflare entry");
        assert_eq!(cloudflare.rank, Some(1));
        assert!(cloudflare.accepted);
        let quad9 = report
            .entries
            .iter()
            .find(|entry| entry.id == "quad9")
            .expect("quad9 entry");
        assert_eq!(quad9.rank, Some(2));
        let google = report
            .entries
            .iter()
            .find(|entry| entry.id == "google")
            .expect("google entry");
        assert_eq!(google.rank, Some(3));
        let opendns = report
            .entries
            .iter()
            .find(|entry| entry.id == "opendns")
            .expect("opendns entry");
        assert!(!opendns.accepted, "no reply means rejected");
    }

    #[test]
    fn report_round_trips_through_a_local_toml_file() {
        let path = temp_report_path();
        let report = DnsBenchmarkReport {
            schema_version: 1,
            completed_at_unix_seconds: 1_700_000_000,
            samples_per_server: 4,
            query_name: QUERY_NAME.to_owned(),
            system_resolvers: vec!["1.1.1.1".to_owned()],
            entries: vec![
                DnsReportEntry {
                    rank: Some(1),
                    id: "cloudflare".to_owned(),
                    name: "Cloudflare".to_owned(),
                    address: "1.1.1.1".to_owned(),
                    ipv6: String::new(),
                    system: false,
                    mean_ms: Some(12.5),
                    jitter_ms: Some(1.5),
                    loss_pct: 0.0,
                    score: Some(15.5),
                    accepted: true,
                },
                DnsReportEntry {
                    rank: None,
                    id: "system:192.0.2.53".to_owned(),
                    name: "Current system DNS (192.0.2.53)".to_owned(),
                    address: "192.0.2.53".to_owned(),
                    ipv6: String::new(),
                    system: true,
                    mean_ms: None,
                    jitter_ms: None,
                    loss_pct: 100.0,
                    score: None,
                    accepted: false,
                },
            ],
        };
        save_report(&path, &report).expect("save report");
        let loaded = load_report(&path).expect("load report");
        assert_eq!(loaded, report);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn missing_report_is_not_an_error() {
        let path = temp_report_path();
        assert!(load_report(&path).is_none());
    }

    #[test]
    fn summary_lists_counts_and_utc_time() {
        let mut report = DnsBenchmarkReport {
            completed_at_unix_seconds: 1_700_000_000,
            samples_per_server: SAMPLE_COUNT as u32,
            ..DnsBenchmarkReport::default()
        };
        report.entries = vec![
            DnsReportEntry {
                accepted: true,
                rank: Some(1),
                ..DnsReportEntry::default()
            },
            DnsReportEntry::default(),
        ];
        let summary = format_summary(&report);
        assert!(summary.contains("2023-11-14 22:13 UTC"));
        assert!(summary.contains("1 accepted"));
        assert!(summary.contains("2 servers"));
    }

    #[test]
    fn report_formatting_marks_rejected_servers() {
        let report = DnsBenchmarkReport {
            completed_at_unix_seconds: 0,
            samples_per_server: 2,
            entries: vec![
                DnsReportEntry {
                    rank: Some(1),
                    name: "Cloudflare".to_owned(),
                    address: "1.1.1.1".to_owned(),
                    mean_ms: Some(10.0),
                    jitter_ms: Some(1.0),
                    loss_pct: 0.0,
                    score: Some(12.0),
                    accepted: true,
                    ..DnsReportEntry::default()
                },
                DnsReportEntry {
                    name: "Current system DNS (192.0.2.53)".to_owned(),
                    address: "192.0.2.53".to_owned(),
                    loss_pct: 100.0,
                    ..DnsReportEntry::default()
                },
            ],
            ..DnsBenchmarkReport::default()
        };
        let text = format_report(&report);
        assert!(text.contains("#1 Cloudflare"));
        assert!(text.contains("Rejected"));
        assert!(text.contains("Current system DNS"));
    }

    #[test]
    fn unix_seconds_format_as_utc() {
        assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_utc_timestamp(1_700_000_000), "2023-11-14 22:13 UTC");
        assert_eq!(format_utc_timestamp(1_735_689_599), "2024-12-31 23:59 UTC");
    }

    #[test]
    fn metrics_are_derived_from_the_same_samples_the_runner_uses() {
        // Guard against a regression where the runner stops using the pure
        // scoring module (the ticket's single source of truth).
        let servers = candidates(&[]);
        let report = benchmark_with(
            &FixedProbe { rtt_ms: Some(20.0) },
            &servers,
            SAMPLE_COUNT,
            &Thresholds::default(),
        );
        let expected =
            dns_ranking::summarize(&[Some(20.0); SAMPLE_COUNT]).expect("metrics");
        let entry = &report.entries[0];
        assert_eq!(entry.mean_ms, Some(expected.mean_ms));
        assert_eq!(entry.loss_pct, expected.loss_pct);
        assert_eq!(entry.score, Some(dns_ranking::score(&expected)));
    }

    #[test]
    fn zero_samples_are_clamped_to_one_sample() {
        let servers = candidates(&[]);
        let report = benchmark_with(
            &FixedProbe { rtt_ms: Some(5.0) },
            &servers,
            0,
            &Thresholds::default(),
        );
        assert_eq!(report.samples_per_server, 1, "at least one sample is taken");
        assert!(report.entries.iter().all(|entry| entry.accepted));
    }

    #[test]
    fn unused_metrics_helper_keeps_the_type_public() {
        // Documents the metric shape shared with the scoring module.
        let metrics = DnsMetrics {
            mean_ms: 1.0,
            jitter_ms: 1.0,
            loss_pct: 1.0,
        };
        assert_eq!(metrics.loss_pct, 1.0);
    }
}
