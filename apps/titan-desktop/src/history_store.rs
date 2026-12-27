//! DNS benchmark history stored in the same SQLite database as dns_store.rs.
//!
//! Full resolver reports are serialized with the already-declared `toml`
//! dependency. Shortlists remain owned by dns_store.rs. Historical measurements
//! must not be presented as live values; a quick retest still measures again.

use crate::dns_benchmark::{
    BenchmarkRun, DNS_CATALOG_REVISION, EndpointReport, FilterClass,
};
use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const SCHEMA_VERSION: u32 = 1;

const MIGRATION_1: &str = "
CREATE TABLE IF NOT EXISTS dns_benchmark_sessions (
    id                       INTEGER PRIMARY KEY AUTOINCREMENT,
    payload_schema_version   INTEGER NOT NULL,
    benchmark_profile_id     TEXT NOT NULL,
    catalog_revision         TEXT NOT NULL,
    started_at_unix_secs     INTEGER NOT NULL CHECK (started_at_unix_secs >= 0),
    finished_at_unix_secs    INTEGER NOT NULL CHECK (finished_at_unix_secs >= 0),
    completed_samples        INTEGER NOT NULL CHECK (completed_samples >= 0),
    total_samples            INTEGER NOT NULL CHECK (total_samples >= 0),
    cancelled                INTEGER NOT NULL CHECK (cancelled IN (0, 1)),
    worker_errors_toml       TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_dns_benchmark_sessions_started
    ON dns_benchmark_sessions(started_at_unix_secs DESC);

CREATE TABLE IF NOT EXISTS dns_resolver_results (
    session_id                  INTEGER NOT NULL
                                REFERENCES dns_benchmark_sessions(id)
                                ON DELETE CASCADE,
    endpoint_id                 TEXT NOT NULL,
    profile_id                  TEXT NOT NULL,
    provider                    TEXT NOT NULL,
    variant                     TEXT NOT NULL,
    region_label                TEXT NOT NULL,
    address                     TEXT NOT NULL,
    port                        INTEGER NOT NULL,
    filter_class                TEXT NOT NULL,
    evidence_status             TEXT NOT NULL,
    privacy_status              TEXT NOT NULL,
    source_reference_for_review TEXT,
    measured_at_unix_secs       INTEGER NOT NULL,
    eligible_for_shortlist      INTEGER NOT NULL
                                CHECK (eligible_for_shortlist IN (0, 1)),
    result_toml                 TEXT NOT NULL,
    PRIMARY KEY (session_id, endpoint_id)
);

CREATE INDEX IF NOT EXISTS idx_dns_resolver_results_endpoint
    ON dns_resolver_results(endpoint_id);
";

#[derive(Clone, Debug)]
pub struct StoredSession {
    pub id: i64,
    pub catalog_revision: String,
    pub finished_at_unix_secs: u64,
    pub run: BenchmarkRun,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneSummary {
    pub sessions_removed: usize,
    pub shortlists_removed: usize,
}

#[derive(Clone, Debug)]
pub struct MaintenanceReport {
    pub integrity_messages: Vec<String>,
    pub vacuumed: bool,
}

#[derive(Serialize, Deserialize)]
struct StoredWorkerErrors {
    items: Vec<String>,
}

/// Open the application database used by dns_store.rs and apply migrations.
pub fn open(path: &Path) -> Result<Connection> {
    let mut connection = crate::dns_store::open(path)?;
    initialize(&mut connection)?;
    Ok(connection)
}

/// Open the existing per-user TITAN database; do not create a second database.
pub fn open_current() -> Result<Connection> {
    let path = crate::dns_store::database_path()?;
    open(&path)
}

/// Idempotently ensures the existing shortlist table and applies this module's
/// versioned migrations to the same connection.
pub fn initialize(connection: &mut Connection) -> Result<()> {
    connection
        .execute_batch(crate::dns_store::SCHEMA)
        .context("could not ensure the existing DNS shortlist table")?;
    connection
        .execute_batch("PRAGMA foreign_keys = ON;")
        .context("could not enable SQLite foreign keys")?;

    let current_version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .context("could not read SQLite schema version")?;

    if current_version > i64::from(SCHEMA_VERSION) {
        bail!(
            "database schema version {current_version} is newer than supported version {SCHEMA_VERSION}"
        );
    }

    if current_version < 1 {
        let transaction = connection
            .transaction()
            .context("could not begin history schema migration")?;
        transaction
            .execute_batch(MIGRATION_1)
            .context("could not apply history schema migration 1")?;
        transaction
            .execute_batch("PRAGMA user_version = 1;")
            .context("could not record history schema version")?;
        transaction
            .commit()
            .context("could not commit history schema migration")?;
    }

    Ok(())
}

/// Save one completed (or cancelled) run and all its resolver reports.
/// Returns the new history session ID.
pub fn insert_run(connection: &mut Connection, run: &BenchmarkRun) -> Result<i64> {
    initialize(connection)?;

    let started = u64_to_i64(run.started_at_unix_secs, "started_at_unix_secs")?;
    let finished = run
        .reports
        .iter()
        .map(|report| report.measured_at_unix_secs)
        .max()
        .unwrap_or(run.started_at_unix_secs)
        .max(run.started_at_unix_secs);
    let finished = u64_to_i64(finished, "finished_at_unix_secs")?;
    let completed = usize_to_i64(run.completed_samples, "completed_samples")?;
    let total = usize_to_i64(run.total_samples, "total_samples")?;
    let errors_toml = toml::to_string(&StoredWorkerErrors {
        items: run.worker_errors.clone(),
    })
    .context("could not serialize benchmark worker errors")?;

    let transaction = connection
        .transaction()
        .context("could not start benchmark-history transaction")?;

    transaction
        .execute(
            "INSERT INTO dns_benchmark_sessions
             (payload_schema_version, benchmark_profile_id, catalog_revision,
              started_at_unix_secs, finished_at_unix_secs, completed_samples,
              total_samples, cancelled, worker_errors_toml)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                i64::from(SCHEMA_VERSION),
                &run.benchmark_profile_id,
                DNS_CATALOG_REVISION,
                started,
                finished,
                completed,
                total,
                run.cancelled,
                errors_toml,
            ],
        )
        .context("could not insert benchmark session")?;

    let session_id = transaction.last_insert_rowid();

    for report in &run.reports {
        insert_report(&transaction, session_id, report)?;
    }

    transaction
        .commit()
        .context("could not commit benchmark-history transaction")?;

    Ok(session_id)
}

fn insert_report(
    transaction: &Transaction<'_>,
    session_id: i64,
    report: &EndpointReport,
) -> Result<()> {
    let result_toml =
        toml::to_string(report).context("could not serialize resolver benchmark report")?;

    transaction
        .execute(
            "INSERT INTO dns_resolver_results
             (session_id, endpoint_id, profile_id, provider, variant, region_label,
              address, port, filter_class, evidence_status, privacy_status,
              source_reference_for_review, measured_at_unix_secs,
              eligible_for_shortlist, result_toml)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                session_id,
                &report.endpoint_id,
                &report.profile_id,
                &report.provider,
                &report.variant,
                &report.region_label,
                &report.address,
                i64::from(report.port),
                filter_class_name(report.filter_class),
                evidence_status_name(report.evidence_status),
                privacy_status_name(report.privacy_status),
                &report.source_reference_for_review,
                u64_to_i64(report.measured_at_unix_secs, "measured_at_unix_secs")?,
                report.stats.eligible_for_shortlist,
                result_toml,
            ],
        )
        .with_context(|| format!("could not insert resolver result {}", report.endpoint_id))?;

    Ok(())
}

/// Load one previous run. Its values are historical and must not be displayed
/// as current measurements.
pub fn load_session(connection: &Connection, id: i64) -> Result<Option<StoredSession>> {
    type Header = (i64, String, i64, i64, i64, bool, String);

    let header: Option<Header> = connection
        .query_row(
            "SELECT payload_schema_version, benchmark_profile_id,
                    started_at_unix_secs, finished_at_unix_secs,
                    completed_samples, cancelled, worker_errors_toml
             FROM dns_benchmark_sessions
             WHERE id = ?1",
            [id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .optional()
        .context("could not load benchmark session header")?;

    let Some((
        payload_version,
        profile_id,
        started,
        finished,
        completed,
        cancelled,
        errors_toml,
    )) = header
    else {
        return Ok(None);
    };

    if payload_version != i64::from(SCHEMA_VERSION) {
        bail!("unsupported benchmark payload schema version {payload_version}");
    }

    let total: i64 = connection
        .query_row(
            "SELECT total_samples FROM dns_benchmark_sessions WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .context("could not load benchmark session sample count")?;

    let worker_errors: StoredWorkerErrors = toml::from_str(&errors_toml)
        .context("could not deserialize benchmark worker errors")?;

    let mut statement = connection
        .prepare(
            "SELECT result_toml
             FROM dns_resolver_results
             WHERE session_id = ?1
             ORDER BY endpoint_id",
        )
        .context("could not prepare resolver-history query")?;

    let rows = statement
        .query_map([id], |row| row.get::<_, String>(0))
        .context("could not query resolver-history rows")?;

    let mut reports = Vec::new();
    for row in rows {
        let payload = row.context("could not read resolver-history row")?;
        reports.push(
            toml::from_str::<EndpointReport>(&payload)
                .context("could not deserialize stored resolver report")?,
        );
    }

    Ok(Some(StoredSession {
        id,
        catalog_revision: DNS_CATALOG_REVISION.to_owned(),
        finished_at_unix_secs: nonnegative_u64(finished, "finished_at_unix_secs")?,
        run: BenchmarkRun {
            benchmark_profile_id: profile_id,
            started_at_unix_secs: nonnegative_u64(started, "started_at_unix_secs")?,
            completed_samples: nonnegative_usize(completed, "completed_samples")?,
            total_samples: nonnegative_usize(total, "total_samples")?,
            cancelled,
            worker_errors: worker_errors.items,
            reports,
        },
    }))
}

/// Load the newest history sessions, newest first.
pub fn load_recent_sessions(
    connection: &Connection,
    limit: usize,
) -> Result<Vec<StoredSession>> {
    let limit = usize_to_i64(limit.min(5_000), "history limit")?;
    let mut statement = connection
        .prepare(
            "SELECT id
             FROM dns_benchmark_sessions
             ORDER BY started_at_unix_secs DESC, id DESC
             LIMIT ?1",
        )
        .context("could not prepare recent-session query")?;

    let ids = statement
        .query_map([limit], |row| row.get::<_, i64>(0))
        .context("could not query recent-session IDs")?;

    let mut sessions = Vec::new();
    for id in ids {
        let id = id.context("could not read recent-session ID")?;
        if let Some(session) = load_session(connection, id)? {
            sessions.push(session);
        }
    }
    Ok(sessions)
}

/// Delete old benchmark sessions and old rows from dns_store.rs's existing
/// shortlist table. Resolver results are removed by the foreign-key cascade.
pub fn prune_before(connection: &mut Connection, cutoff_unix_secs: u64) -> Result<PruneSummary> {
    initialize(connection)?;
    let cutoff = u64_to_i64(cutoff_unix_secs, "retention cutoff")?;
    let transaction = connection
        .transaction()
        .context("could not start history-prune transaction")?;

    let sessions_removed = transaction
        .execute(
            "DELETE FROM dns_benchmark_sessions
             WHERE started_at_unix_secs < ?1",
            [cutoff],
        )
        .context("could not prune old benchmark sessions")?;

    let shortlists_removed = transaction
        .execute(
            "DELETE FROM dns_candidate_shortlists
             WHERE saved_at_unix_secs < ?1",
            [cutoff],
        )
        .context("could not prune old DNS shortlists")?;

    transaction
        .commit()
        .context("could not commit history-prune transaction")?;

    Ok(PruneSummary {
        sessions_removed,
        shortlists_removed,
    })
}

pub fn prune_retention(
    connection: &mut Connection,
    now_unix_secs: u64,
    retention: Duration,
) -> Result<PruneSummary> {
    prune_before(
        connection,
        now_unix_secs.saturating_sub(retention.as_secs()),
    )
}

/// Stream a summary CSV. DNS probe hostnames and individual samples are not
/// included in this export; full reports remain available inside the database.
pub fn export_results_csv<W: Write>(connection: &Connection, mut output: W) -> Result<()> {
    let headers = [
        "session_id",
        "benchmark_profile_id",
        "catalog_revision",
        "started_at_unix_secs",
        "finished_at_unix_secs",
        "cancelled",
        "endpoint_id",
        "provider",
        "variant",
        "region_label",
        "address",
        "port",
        "filter_class",
        "evidence_status",
        "privacy_status",
        "measured_at_unix_secs",
        "eligible_for_shortlist",
        "scheduled",
        "attempted",
        "network_unavailable",
        "valid_dns_responses",
        "noerror_responses",
        "positive_answers",
        "nxdomain",
        "servfail",
        "refused",
        "other_rcode",
        "timeouts",
        "transport_errors",
        "invalid_responses",
        "response_rate_pct",
        "noerror_rate_pct",
        "positive_answer_rate_pct",
        "timeout_rate_pct",
        "average_response_ms",
        "median_response_ms",
        "p95_response_ms",
        "response_mad_ms",
        "stability_pct",
        "average_positive_answer_ms",
        "median_positive_answer_ms",
    ];
    write_csv_record(
        &mut output,
        &headers.iter().map(|value| (*value).to_owned()).collect::<Vec<_>>(),
    )?;

    let mut statement = connection
        .prepare(
            "SELECT s.id, s.benchmark_profile_id, s.catalog_revision,
                    s.started_at_unix_secs, s.finished_at_unix_secs, s.cancelled,
                    r.endpoint_id, r.provider, r.variant, r.region_label,
                    r.address, r.port, r.filter_class, r.evidence_status,
                    r.privacy_status, r.measured_at_unix_secs,
                    r.eligible_for_shortlist, r.result_toml
             FROM dns_benchmark_sessions AS s
             JOIN dns_resolver_results AS r ON r.session_id = s.id
             ORDER BY s.started_at_unix_secs, s.id, r.endpoint_id",
        )
        .context("could not prepare DNS history CSV query")?;
    let mut rows = statement
        .query([])
        .context("could not query DNS history for CSV export")?;

    while let Some(row) = rows.next().context("could not read DNS history CSV row")? {
        let payload: String = row.get(17)?;
        let report: EndpointReport =
            toml::from_str(&payload).context("could not deserialize CSV resolver report")?;
        let stats = &report.stats;

        let fields = vec![
            row.get::<_, i64>(0)?.to_string(),
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?.to_string(),
            row.get::<_, i64>(4)?.to_string(),
            row.get::<_, bool>(5)?.to_string(),
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
            row.get::<_, String>(8)?,
            row.get::<_, String>(9)?,
            row.get::<_, String>(10)?,
            row.get::<_, i64>(11)?.to_string(),
            row.get::<_, String>(12)?,
            row.get::<_, String>(13)?,
            row.get::<_, String>(14)?,
            row.get::<_, i64>(15)?.to_string(),
            row.get::<_, bool>(16)?.to_string(),
            stats.scheduled.to_string(),
            stats.attempted.to_string(),
            stats.network_unavailable.to_string(),
            stats.valid_dns_responses.to_string(),
            stats.noerror_responses.to_string(),
            stats.positive_answers.to_string(),
            stats.nxdomain.to_string(),
            stats.servfail.to_string(),
            stats.refused.to_string(),
            stats.other_rcode.to_string(),
            stats.timeouts.to_string(),
            stats.transport_errors.to_string(),
            stats.invalid_responses.to_string(),
            csv_optional_f64(stats.response_rate_pct),
            csv_optional_f64(stats.noerror_rate_pct),
            csv_optional_f64(stats.positive_answer_rate_pct),
            csv_optional_f64(stats.timeout_rate_pct),
            csv_optional_f64(stats.average_response_ms),
            csv_optional_f64(stats.median_response_ms),
            csv_optional_f64(stats.p95_response_ms),
            csv_optional_f64(stats.response_mad_ms),
            csv_optional_f64(stats.stability_pct),
            csv_optional_f64(stats.average_positive_answer_ms),
            csv_optional_f64(stats.median_positive_answer_ms),
        ];
        write_csv_record(&mut output, &fields)?;
    }

    Ok(())
}

fn write_csv_record<W: Write>(output: &mut W, fields: &[String]) -> Result<()> {
    for (index, field) in fields.iter().enumerate() {
        if index != 0 {
            output.write_all(b",")?;
        }
        output.write_all(b"\"")?;
        output.write_all(field.replace('"', "\"\"").as_bytes())?;
        output.write_all(b"\"")?;
    }
    output.write_all(b"\r\n")?;
    Ok(())
}

fn csv_optional_f64(value: Option<f64>) -> String {
    value.map(|number| number.to_string()).unwrap_or_default()
}

/// Read SQLite's integrity-check messages. The caller decides how to present
/// any message other than "ok".
pub fn integrity_check(connection: &Connection) -> Result<Vec<String>> {
    let mut statement = connection
        .prepare("PRAGMA integrity_check")
        .context("could not prepare SQLite integrity check")?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .context("could not run SQLite integrity check")?;

    let mut messages = Vec::new();
    for row in rows {
        messages.push(row.context("could not read SQLite integrity-check result")?);
    }
    Ok(messages)
}

pub fn optimize(connection: &Connection) -> Result<()> {
    connection
        .execute_batch("PRAGMA optimize;")
        .context("SQLite optimize failed")
}

/// VACUUM is intentionally explicit; it can take time and must not run inside
/// a transaction.
pub fn vacuum(connection: &Connection) -> Result<()> {
    connection
        .execute_batch("VACUUM;")
        .context("SQLite VACUUM failed")
}

pub fn maintenance(connection: &Connection, run_vacuum: bool) -> Result<MaintenanceReport> {
    optimize(connection)?;
    let integrity_messages = integrity_check(connection)?;
    if run_vacuum {
        vacuum(connection)?;
    }
    Ok(MaintenanceReport {
        integrity_messages,
        vacuumed: run_vacuum,
    })
}

fn filter_class_name(class: FilterClass) -> &'static str {
    match class {
        FilterClass::Standard => "standard",
        FilterClass::Security => "security",
        FilterClass::Family => "family",
        FilterClass::AdsAndTrackers => "ads_and_trackers",
        FilterClass::Configurable => "configurable",
        FilterClass::Unknown => "unknown",
    }
}

fn evidence_status_name(status: crate::dns_benchmark::EvidenceStatus) -> &'static str {
    use crate::dns_benchmark::EvidenceStatus;
    match status {
        EvidenceStatus::SeedNeedsOfficialReview => "seed_needs_official_review",
        EvidenceStatus::UserProvided => "user_provided",
        EvidenceStatus::OfficiallyReviewed => "officially_reviewed",
    }
}

fn privacy_status_name(status: crate::dns_benchmark::PrivacyStatus) -> &'static str {
    use crate::dns_benchmark::PrivacyStatus;
    match status {
        PrivacyStatus::Unknown => "unknown",
    }
}

fn u64_to_i64(value: u64, field: &str) -> Result<i64> {
    i64::try_from(value).with_context(|| format!("{field} exceeds SQLite INTEGER range"))
}

fn usize_to_i64(value: usize, field: &str) -> Result<i64> {
    i64::try_from(value).with_context(|| format!("{field} exceeds SQLite INTEGER range"))
}

fn nonnegative_u64(value: i64, field: &str) -> Result<u64> {
    u64::try_from(value).with_context(|| format!("stored {field} was negative"))
}

fn nonnegative_usize(value: i64, field: &str) -> Result<usize> {
    usize::try_from(value).with_context(|| format!("stored {field} was negative or too large"))
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dns_benchmark::{
        BenchmarkStats, DnsTransportMode, EvidenceStatus, FilterClass, ProbeOutcome, ProbeSample,
        PrivacyStatus, QueryType, TransportUsed,
    };

    fn memory_connection() -> Connection {
        let mut connection = Connection::open_in_memory().expect("in-memory SQLite opens");
        initialize(&mut connection).expect("history migrations apply");
        connection
    }

    fn report() -> EndpointReport {
        let sample = ProbeSample {
            round: 1,
            hostname: "example.com".into(),
            query_type: QueryType::A,
            elapsed_ms: 12.0,
            transport_used: Some(TransportUsed::Udp),
            outcome: ProbeOutcome::NoError {
                answer_count: 1,
                matching_answer_count: 1,
            },
        };

        EndpointReport {
            benchmark_profile_id: "global".into(),
            endpoint_id: "resolver-a".into(),
            profile_id: "cloudflare-standard".into(),
            provider: "Resolver, One".into(),
            variant: "Standard".into(),
            region_label: "Global".into(),
            address: "1.1.1.1".into(),
            port: 53,
            filter_class: FilterClass::Standard,
            evidence_status: EvidenceStatus::SeedNeedsOfficialReview,
            privacy_status: PrivacyStatus::Unknown,
            source_reference_for_review: None,
            note: "Seed only".into(),
            measured_at_unix_secs: 20,
            samples: vec![sample],
            stats: BenchmarkStats {
                scheduled: 1,
                attempted: 1,
                network_unavailable: 0,
                valid_dns_responses: 1,
                noerror_responses: 1,
                positive_answers: 1,
                nxdomain: 0,
                servfail: 0,
                refused: 0,
                other_rcode: 0,
                timeouts: 0,
                transport_errors: 0,
                invalid_responses: 0,
                response_rate_pct: Some(100.0),
                noerror_rate_pct: Some(100.0),
                positive_answer_rate_pct: Some(100.0),
                timeout_rate_pct: Some(0.0),
                average_response_ms: Some(12.0),
                median_response_ms: Some(12.0),
                p95_response_ms: Some(12.0),
                response_mad_ms: Some(0.0),
                stability_pct: Some(100.0),
                average_positive_answer_ms: Some(12.0),
                median_positive_answer_ms: Some(12.0),
                eligible_for_shortlist: true,
            },
        }
    }

    fn run() -> BenchmarkRun {
        BenchmarkRun {
            benchmark_profile_id: "global".into(),
            started_at_unix_secs: 10,
            completed_samples: 1,
            total_samples: 1,
            cancelled: false,
            worker_errors: vec![],
            reports: vec![report()],
        }
    }

    #[test]
    fn migration_sets_version_and_creates_history_tables() {
        let connection = memory_connection();
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .expect("read schema version");
        assert_eq!(version, i64::from(SCHEMA_VERSION));

        let table_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'table' AND name = 'dns_benchmark_sessions'",
                [],
                |row| row.get(0),
            )
            .expect("find sessions table");
        assert_eq!(table_count, 1);
    }

    #[test]
    fn session_and_resolver_report_round_trip() {
        let mut connection = memory_connection();
        let id = insert_run(&mut connection, &run()).expect("insert history");

        let stored = load_session(&connection, id)
            .expect("load query succeeds")
            .expect("session exists");

        assert_eq!(stored.run.started_at_unix_secs, 10);
        assert_eq!(stored.finished_at_unix_secs, 20);
        assert_eq!(stored.run.reports.len(), 1);
        assert_eq!(stored.run.reports[0].provider, "Resolver, One");
        assert_eq!(stored.run.reports[0].stats.attempted, 1);
        assert_eq!(stored.run.reports[0].samples[0].hostname, "example.com");
    }

    #[test]
    fn pruning_removes_old_sessions_and_existing_shortlists() {
        let mut connection = memory_connection();
        crate::dns_store::save_shortlists(
            &mut connection,
            &[crate::dns_benchmark::CandidateShortlist {
                schema_version: 1,
                benchmark_profile_id: "global".into(),
                filter_class: FilterClass::Standard,
                catalog_revision: DNS_CATALOG_REVISION.into(),
                saved_at_unix_secs: 5,
                endpoint_ids: vec!["resolver-a".into()],
            }],
        )
        .expect("save shortlist");

        let id = insert_run(&mut connection, &run()).expect("insert history");
        let removed = prune_before(&mut connection, 15).expect("prune old rows");

        assert_eq!(removed.sessions_removed, 1);
        assert_eq!(removed.shortlists_removed, 1);
        assert!(load_session(&connection, id).expect("load query").is_none());
        assert!(
            crate::dns_store::load_shortlists(&connection)
                .expect("load shortlists")
                .is_empty()
        );
    }

    #[test]
    fn csv_export_quotes_fields_with_commas() {
        let mut connection = memory_connection();
        insert_run(&mut connection, &run()).expect("insert history");

        let mut output = Vec::new();
        export_results_csv(&connection, &mut output).expect("export CSV");
        let csv = String::from_utf8(output).expect("CSV is UTF-8");

        assert!(csv.contains("\"Resolver, One\""));
        assert!(csv.contains("\"100\""));
        assert!(!csv.contains("example.com"));
    }

    #[test]
    fn integrity_check_reports_ok_for_fresh_database() {
        let connection = memory_connection();
        assert_eq!(
            integrity_check(&connection).expect("integrity check"),
            vec!["ok".to_owned()]
        );
    }
}
