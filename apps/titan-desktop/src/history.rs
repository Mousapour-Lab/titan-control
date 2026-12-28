//! SQLite persistence for TITAN Control history.
//!
//! The store deliberately accepts a database path instead of inventing one.
//! The integrator should pass the path used by the existing DNS store so that
//! DNS shortlist data and history share one SQLite database. All tables and
//! migration records are namespaced; this module does not use PRAGMA
//! `user_version` and does not drop or replace pre-existing tables.
//!
//! Synchronous repository calls can wait on SQLite locks and disk I/O. Do not
//! call them from the Slint event thread. Use [`HistoryWorker`] to submit
//! bounded asynchronous work and poll the returned [`HistoryRequest`].

use rusqlite::{
    Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior, params, params_from_iter,
    types::{Type, Value},
};
use std::{
    collections::HashSet,
    fmt,
    io::{self, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Mutex, MutexGuard,
        mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError},
    },
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub type HistoryResult<T> = std::result::Result<T, HistoryError>;

pub const CURRENT_SCHEMA_VERSION: i64 = 2;
pub const MAX_PAGE_SIZE: u32 = 1_000;
pub const MAX_HARDWARE_BATCH_SAMPLES: usize = 512;
pub const MAX_BATCH_SENSOR_ROWS: usize = 10_000;
pub const MAX_DNS_RESULTS_PER_SESSION: usize = 10_000;
pub const MAX_EVENT_BATCH: usize = 1_000;
pub const MAX_CSV_SENSOR_IDS: usize = 256;
pub const MAX_CSV_EXPORT_ROWS: u64 = 2_000_000;
const DEFAULT_BUSY_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_SHORT_TEXT_BYTES: usize = 1_024;
const MAX_DETAIL_BYTES: usize = 8_192;
const MAX_PATH_BYTES: usize = 4_096;

const MIGRATION_TABLE_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS titan_history_schema_migrations (
    version          INTEGER PRIMARY KEY,
    name             TEXT NOT NULL,
    applied_at_ms    INTEGER NOT NULL
);
"#;

struct Migration {
    version: i64,
    name: &'static str,
    sql: &'static str,
}

const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "core_history_tables",
        sql: include_str!("history/migrations/0001_core.sql"),
    },
    Migration {
        version: 2,
        name: "history_indexes",
        sql: include_str!("history/migrations/0002_indexes.sql"),
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryErrorKind {
    Busy,
    Corrupt,
    StorageFull,
    Io,
    Sqlite,
    Validation,
    Schema,
    UnsupportedSchema,
    QueueFull,
    WorkerNotReady,
    WorkerStopped,
    Timeout,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryError {
    pub kind: HistoryErrorKind,
    pub message: String,
}

impl HistoryError {
    fn new(kind: HistoryErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }

    fn validation(message: impl Into<String>) -> Self {
        Self::new(HistoryErrorKind::Validation, message)
    }

    fn internal(message: impl Into<String>) -> Self {
        Self::new(HistoryErrorKind::Internal, message)
    }

    fn worker_stopped() -> Self {
        Self::new(
            HistoryErrorKind::WorkerStopped,
            "history worker has stopped",
        )
    }

    fn from_io(operation: &str, error: io::Error) -> Self {
        Self::new(HistoryErrorKind::Io, format!("{operation}: {error}"))
    }
}

impl fmt::Display for HistoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.message)
    }
}

impl std::error::Error for HistoryError {}

impl From<rusqlite::Error> for HistoryError {
    fn from(error: rusqlite::Error) -> Self {
        let kind = match &error {
            rusqlite::Error::SqliteFailure(info, _) => match &info.code {
                ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked => HistoryErrorKind::Busy,
                ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => HistoryErrorKind::Corrupt,
                ErrorCode::DiskFull => HistoryErrorKind::StorageFull,
                _ => HistoryErrorKind::Sqlite,
            },
            _ => HistoryErrorKind::Sqlite,
        };
        Self::new(kind, error.to_string())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HistoryOptions {
    /// SQLite's lock wait. Zero disables waiting; it does not make database
    /// calls asynchronous.
    pub busy_timeout: Duration,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        Self {
            busy_timeout: DEFAULT_BUSY_TIMEOUT,
        }
    }
}

/// An existing-DNS-database-compatible history store.
///
/// `Connection` access is serialized by a mutex. Independent stores opened on
/// the same path rely on SQLite locking and the configured busy timeout.
impl fmt::Debug for HistoryStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryStore")
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

pub struct HistoryStore {
    path: PathBuf,
    connection: Mutex<Connection>,
}

/// Roll-up of stored history for the History page: per-kind totals plus
/// the newest row of each kind. Built from `page_*` queries limited to a
/// single row, so the shared history worker answers with a COUNT and one
/// row per kind instead of scanning stored history.
#[derive(Debug, Clone)]
pub struct HistoryOverview {
    pub hardware_samples: u64,
    pub dns_sessions: u64,
    pub game_sessions: u64,
    pub performance_sessions: u64,
    pub recordings: u64,
    pub latest_hardware_sample_at_ms: Option<i64>,
    pub latest_game_session: Option<GameSessionRecord>,
    pub latest_dns_session: Option<DnsBenchmarkSessionRecord>,
    pub latest_performance_session: Option<PerformanceSessionRecord>,
    pub latest_recording: Option<RecordingMetadataRecord>,
}

impl HistoryStore {
    /// Opens or creates the database at `path` and applies missing migrations.
    ///
    /// The caller is responsible for passing the existing shared TITAN
    /// database path. This function never deletes, renames, or replaces a
    /// corrupt database.
    pub fn open(path: impl AsRef<Path>) -> HistoryResult<Self> {
        Self::open_with_options(path, HistoryOptions::default())
    }

    pub fn open_with_options(
        path: impl AsRef<Path>,
        options: HistoryOptions,
    ) -> HistoryResult<Self> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(|error| {
                HistoryError::from_io("could not create database directory", error)
            })?;
        }

        let mut connection = Connection::open(&path)?;
        connection.busy_timeout(options.busy_timeout)?;
        connection.pragma_update(None, "foreign_keys", true)?;

        // WAL permits readers while a writer is active. SQLite may report a
        // different journal mode on filesystems where WAL is unavailable;
        // that is not treated as data loss or as permission to create another
        // database.
        let _: String = connection.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        connection.pragma_update(None, "wal_autocheckpoint", 1_000_i64)?;

        apply_migrations(&mut connection)?;

        Ok(Self {
            path,
            connection: Mutex::new(connection),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn hardware(&self) -> HardwareRepository<'_> {
        HardwareRepository { store: self }
    }

    pub fn dns(&self) -> DnsRepository<'_> {
        DnsRepository { store: self }
    }

    pub fn games(&self) -> GameRepository<'_> {
        GameRepository { store: self }
    }

    pub fn performance(&self) -> PerformanceRepository<'_> {
        PerformanceRepository { store: self }
    }

    pub fn recordings(&self) -> RecordingRepository<'_> {
        RecordingRepository { store: self }
    }

    pub fn events(&self) -> ApplicationEventRepository<'_> {
        ApplicationEventRepository { store: self }
    }

    fn lock_connection(&self) -> HistoryResult<MutexGuard<'_, Connection>> {
        self.connection
            .lock()
            .map_err(|_| HistoryError::internal("database connection mutex was poisoned"))
    }

    /// Totals plus the newest row of each history kind (see
    /// [`HistoryOverview`]). Errors propagate as `HistoryError`; callers
    /// on background threads should log/show them, never panic.
    pub fn overview(&self) -> HistoryResult<HistoryOverview> {
        let all_time = TimeRange::new(i64::MIN, i64::MAX)?;
        let first_only = PageRequest {
            limit: 1,
            offset: 0,
        };

        let hardware = self.hardware().page_samples(all_time, first_only)?;
        let dns = self.dns().page_sessions(all_time, first_only)?;
        let games = self.games().page_sessions(all_time, first_only)?;
        let performance = self.performance().page_sessions(all_time, first_only)?;
        let recordings = self.recordings().page(all_time, first_only)?;

        let hardware_samples = hardware.total_count;
        let dns_sessions = dns.total_count;
        let game_sessions = games.total_count;
        let performance_sessions = performance.total_count;
        let recording_count = recordings.total_count;

        Ok(HistoryOverview {
            hardware_samples,
            dns_sessions,
            game_sessions,
            performance_sessions,
            recordings: recording_count,
            latest_hardware_sample_at_ms: hardware
                .items
                .into_iter()
                .next()
                .map(|record| record.captured_at_ms),
            latest_game_session: games.items.into_iter().next(),
            latest_dns_session: dns.items.into_iter().next(),
            latest_performance_session: performance.items.into_iter().next(),
            latest_recording: recordings.items.into_iter().next(),
        })
    }

    pub fn schema_version(&self) -> HistoryResult<i64> {
        let connection = self.lock_connection()?;
        let version = connection.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM titan_history_schema_migrations",
            [],
            |row| row.get(0),
        )?;
        Ok(version)
    }

    /// Performs SQLite's full integrity check. This can be expensive for a
    /// large database; run it on a worker thread, not in a UI callback.
    pub fn integrity_check(&self) -> HistoryResult<IntegrityReport> {
        let connection = self.lock_connection()?;
        let mut statement = connection.prepare("PRAGMA integrity_check")?;
        let messages = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let ok = messages.len() == 1 && messages[0].eq_ignore_ascii_case("ok");
        Ok(IntegrityReport { ok, messages })
    }

    /// Runs a passive WAL checkpoint. A busy result is reported, not treated
    /// as permission to discard or replace any database files.
    pub fn checkpoint_wal(&self) -> HistoryResult<WalCheckpointReport> {
        let connection = self.lock_connection()?;
        let (busy, log_frames, checkpointed_frames): (i64, i64, i64) =
            connection.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        Ok(WalCheckpointReport {
            busy: busy != 0,
            log_frames,
            checkpointed_frames,
        })
    }

    /// Explicitly compacts the database. This does not delete logical history,
    /// but may require temporary free disk space and can take time.
    pub fn vacuum(&self) -> HistoryResult<()> {
        let connection = self.lock_connection()?;
        connection.execute_batch("VACUUM;")?;
        Ok(())
    }

    /// Explicitly removes rows older than the caller-supplied cutoffs.
    ///
    /// No retention policy runs automatically. DNS child rows and sensor
    /// readings are removed only by the declared foreign-key cascade or when
    /// their explicit cutoff is applied.
    pub fn apply_retention(&self, cutoffs: RetentionCutoffs) -> HistoryResult<RetentionReport> {
        let mut connection = self.lock_connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut report = RetentionReport::default();

        if let Some(cutoff) = cutoffs.hardware_before_ms {
            let sensor_count: i64 = transaction.query_row(
                "SELECT COUNT(*) FROM titan_history_sensor_history \
                 WHERE captured_at_ms < ?1",
                [cutoff],
                |row| row.get(0),
            )?;
            report.sensor_rows = to_u64(sensor_count, "sensor row count")?;
            report.hardware_samples = transaction.execute(
                "DELETE FROM titan_history_hardware_samples WHERE captured_at_ms < ?1",
                [cutoff],
            )? as u64;
        }

        if let Some(cutoff) = cutoffs.dns_before_ms {
            let result_count: i64 = transaction.query_row(
                "SELECT COUNT(*) \
                 FROM titan_history_dns_results AS r \
                 JOIN titan_history_dns_sessions AS s ON s.id = r.session_id \
                 WHERE s.completed_at_ms < ?1",
                [cutoff],
                |row| row.get(0),
            )?;
            report.dns_results = to_u64(result_count, "DNS result count")?;
            report.dns_sessions = transaction.execute(
                "DELETE FROM titan_history_dns_sessions WHERE completed_at_ms < ?1",
                [cutoff],
            )? as u64;
        }

        if let Some(cutoff) = cutoffs.games_before_ms {
            report.game_sessions = transaction.execute(
                "DELETE FROM titan_history_game_sessions \
                 WHERE ended_at_ms IS NOT NULL AND ended_at_ms < ?1",
                [cutoff],
            )? as u64;
        }

        if let Some(cutoff) = cutoffs.performance_before_ms {
            report.performance_sessions = transaction.execute(
                "DELETE FROM titan_history_performance_sessions \
                 WHERE ended_at_ms IS NOT NULL AND ended_at_ms < ?1",
                [cutoff],
            )? as u64;
        }

        if let Some(cutoff) = cutoffs.recordings_before_ms {
            report.recordings = transaction.execute(
                "DELETE FROM titan_history_recordings \
                 WHERE ended_at_ms IS NOT NULL AND ended_at_ms < ?1",
                [cutoff],
            )? as u64;
        }

        if let Some(cutoff) = cutoffs.events_before_ms {
            report.application_events = transaction.execute(
                "DELETE FROM titan_history_application_events WHERE occurred_at_ms < ?1",
                [cutoff],
            )? as u64;
        }

        transaction.commit()?;
        Ok(report)
    }

    /// Exports selected sensor IDs over a half-open time range as UTF-8 CSV.
    /// Every field is quoted and embedded quotes are doubled. The export is
    /// capped before writing so an accidental unbounded export cannot exhaust
    /// memory or disk through this API.
    pub fn export_sensor_csv<W: Write>(
        &self,
        request: &CsvExportRequest,
        writer: &mut W,
    ) -> HistoryResult<u64> {
        request.range.validate()?;
        if request.sensor_ids.is_empty() {
            return Err(HistoryError::validation(
                "CSV export requires at least one selected sensor ID",
            ));
        }
        if request.sensor_ids.len() > MAX_CSV_SENSOR_IDS {
            return Err(HistoryError::validation(format!(
                "CSV export supports at most {MAX_CSV_SENSOR_IDS} sensor IDs"
            )));
        }

        let mut seen = HashSet::with_capacity(request.sensor_ids.len());
        for sensor_id in &request.sensor_ids {
            validate_nonempty("sensor_id", sensor_id, MAX_SHORT_TEXT_BYTES)?;
            if !seen.insert(sensor_id) {
                return Err(HistoryError::validation(format!(
                    "duplicate sensor ID in CSV selection: {sensor_id}"
                )));
            }
        }

        let mut connection = self.lock_connection()?;
        let transaction = connection.transaction()?;
        let placeholders = (0..request.sensor_ids.len())
            .map(|index| format!("?{}", index + 3))
            .collect::<Vec<_>>()
            .join(", ");
        let predicate = format!(
            "captured_at_ms >= ?1 AND captured_at_ms < ?2 AND sensor_id IN ({placeholders})"
        );
        let count_sql =
            format!("SELECT COUNT(*) FROM titan_history_sensor_history WHERE {predicate}");
        let query_sql = format!(
            "SELECT captured_at_ms, sensor_id, display_name, value, unit, status, \
                    status_detail, source \
             FROM titan_history_sensor_history WHERE {predicate} \
             ORDER BY captured_at_ms ASC, id ASC"
        );
        let query_values = csv_query_values(request);
        let total: i64 =
            transaction.query_row(&count_sql, params_from_iter(query_values.iter()), |row| {
                row.get(0)
            })?;
        let total = to_u64(total, "CSV row count")?;
        if total > MAX_CSV_EXPORT_ROWS {
            return Err(HistoryError::validation(format!(
                "CSV export has {total} rows; limit is {MAX_CSV_EXPORT_ROWS}"
            )));
        }

        write_csv_record(
            writer,
            &[
                "timestamp_unix_ms",
                "sensor_id",
                "display_name",
                "value",
                "unit",
                "status",
                "status_detail",
                "source",
            ],
        )
        .map_err(|error| HistoryError::from_io("could not write CSV header", error))?;

        let mut written = 0_u64;
        {
            let mut statement = transaction.prepare_cached(&query_sql)?;
            let mut rows = statement.query(params_from_iter(query_values.iter()))?;
            while let Some(row) = rows.next()? {
                let timestamp: i64 = row.get(0)?;
                let sensor_id: String = row.get(1)?;
                let display_name: String = row.get(2)?;
                let value: Option<f64> = row.get(3)?;
                let unit: String = row.get(4)?;
                let status: String = row.get(5)?;
                let detail: Option<String> = row.get(6)?;
                let source: String = row.get(7)?;
                let fields = [
                    timestamp.to_string(),
                    sensor_id,
                    display_name,
                    value.map(|value| value.to_string()).unwrap_or_default(),
                    unit,
                    status,
                    detail.unwrap_or_default(),
                    source,
                ];
                let refs = fields.iter().map(String::as_str).collect::<Vec<_>>();
                write_csv_record(writer, &refs)
                    .map_err(|error| HistoryError::from_io("could not write CSV row", error))?;
                written += 1;
            }
        }
        transaction.commit()?;
        Ok(written)
    }
}

fn apply_migrations(connection: &mut Connection) -> HistoryResult<()> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute_batch(MIGRATION_TABLE_SQL)?;

    let mut current: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM titan_history_schema_migrations",
        [],
        |row| row.get(0),
    )?;
    if current > CURRENT_SCHEMA_VERSION {
        return Err(HistoryError::new(
            HistoryErrorKind::UnsupportedSchema,
            format!(
                "database history schema version {current} is newer than this build supports ({CURRENT_SCHEMA_VERSION})"
            ),
        ));
    }

    for migration in MIGRATIONS {
        if migration.version <= current {
            let present: Option<i64> = transaction
                .query_row(
                    "SELECT version FROM titan_history_schema_migrations WHERE version = ?1",
                    [migration.version],
                    |row| row.get(0),
                )
                .optional()?;
            if present.is_none() {
                return Err(HistoryError::new(
                    HistoryErrorKind::Schema,
                    format!(
                        "history migration sequence has a gap at version {}",
                        migration.version
                    ),
                ));
            }
            continue;
        }

        if migration.version != current + 1 {
            return Err(HistoryError::new(
                HistoryErrorKind::Schema,
                format!(
                    "cannot apply migration {} after schema version {current}",
                    migration.version
                ),
            ));
        }

        transaction.execute_batch(migration.sql)?;
        transaction.execute(
            "INSERT INTO titan_history_schema_migrations (version, name, applied_at_ms) \
             VALUES (?1, ?2, ?3)",
            params![migration.version, migration.name, now_unix_ms()],
        )?;
        current = migration.version;
    }

    transaction.commit()?;
    Ok(())
}

fn now_unix_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    i64::try_from(millis).unwrap_or(i64::MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeRange {
    /// Inclusive Unix timestamp in milliseconds.
    pub start_inclusive_ms: i64,
    /// Exclusive Unix timestamp in milliseconds.
    pub end_exclusive_ms: i64,
}

impl TimeRange {
    pub fn new(start_inclusive_ms: i64, end_exclusive_ms: i64) -> HistoryResult<Self> {
        let range = Self {
            start_inclusive_ms,
            end_exclusive_ms,
        };
        range.validate()?;
        Ok(range)
    }

    fn validate(self) -> HistoryResult<()> {
        if self.end_exclusive_ms < self.start_inclusive_ms {
            return Err(HistoryError::validation(
                "time range end must be greater than or equal to its start",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRequest {
    pub limit: u32,
    pub offset: u64,
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            limit: 100,
            offset: 0,
        }
    }
}

impl PageRequest {
    fn sql_bounds(self) -> HistoryResult<(i64, i64)> {
        if self.limit == 0 || self.limit > MAX_PAGE_SIZE {
            return Err(HistoryError::validation(format!(
                "page limit must be in 1..={MAX_PAGE_SIZE}"
            )));
        }
        let offset = i64::try_from(self.offset)
            .map_err(|_| HistoryError::validation("page offset is too large"))?;
        Ok((i64::from(self.limit), offset))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total_count: u64,
    pub limit: u32,
    pub offset: u64,
}

fn make_page<T>(items: Vec<T>, total: i64, request: PageRequest) -> HistoryResult<Page<T>> {
    Ok(Page {
        items,
        total_count: to_u64(total, "page total count")?,
        limit: request.limit,
        offset: request.offset,
    })
}

fn to_u64(value: i64, label: &str) -> HistoryResult<u64> {
    u64::try_from(value)
        .map_err(|_| HistoryError::new(HistoryErrorKind::Schema, format!("negative {label}")))
}

fn validate_nonempty(field: &str, value: &str, max_bytes: usize) -> HistoryResult<()> {
    if value.trim().is_empty() {
        return Err(HistoryError::validation(format!(
            "{field} must not be empty"
        )));
    }
    if value.len() > max_bytes {
        return Err(HistoryError::validation(format!(
            "{field} exceeds the {max_bytes}-byte limit"
        )));
    }
    Ok(())
}

fn validate_optional_text(field: &str, value: Option<&str>, max_bytes: usize) -> HistoryResult<()> {
    if let Some(value) = value {
        if value.len() > max_bytes {
            return Err(HistoryError::validation(format!(
                "{field} exceeds the {max_bytes}-byte limit"
            )));
        }
    }
    Ok(())
}

fn validate_finite_nonnegative(field: &str, value: Option<f64>) -> HistoryResult<()> {
    if let Some(value) = value {
        if !value.is_finite() || value < 0.0 {
            return Err(HistoryError::validation(format!(
                "{field} must be finite and non-negative"
            )));
        }
    }
    Ok(())
}

fn validate_percentage(field: &str, value: Option<f64>) -> HistoryResult<()> {
    if let Some(value) = value {
        if !value.is_finite() || !(0.0..=100.0).contains(&value) {
            return Err(HistoryError::validation(format!(
                "{field} must be finite and between 0 and 100"
            )));
        }
    }
    Ok(())
}

fn db_enum_error(index: usize, raw: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        Type::Text,
        Box::new(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unknown value in history database: {raw}"),
        )),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorUnit {
    Percent,
    Bytes,
    Celsius,
    Megahertz,
    Watts,
    RevolutionsPerMinute,
}

impl SensorUnit {
    fn as_db(self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::Bytes => "bytes",
            Self::Celsius => "celsius",
            Self::Megahertz => "megahertz",
            Self::Watts => "watts",
            Self::RevolutionsPerMinute => "rpm",
        }
    }

    fn from_db(value: &str) -> Option<Self> {
        match value {
            "percent" => Some(Self::Percent),
            "bytes" => Some(Self::Bytes),
            "celsius" => Some(Self::Celsius),
            "megahertz" => Some(Self::Megahertz),
            "watts" => Some(Self::Watts),
            "rpm" => Some(Self::RevolutionsPerMinute),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorStatus {
    Valid,
    Stale,
    Unsupported,
    Unavailable,
    Error,
}

impl SensorStatus {
    fn as_db(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Stale => "stale",
            Self::Unsupported => "unsupported",
            Self::Unavailable => "unavailable",
            Self::Error => "error",
        }
    }

    fn from_db(value: &str) -> Option<Self> {
        match value {
            "valid" => Some(Self::Valid),
            "stale" => Some(Self::Stale),
            "unsupported" => Some(Self::Unsupported),
            "unavailable" => Some(Self::Unavailable),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    fn carries_numeric_value(self) -> bool {
        matches!(self, Self::Valid | Self::Stale)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SensorSampleInput {
    pub device_id: String,
    pub sensor_id: String,
    pub display_name: String,
    /// Only valid/stale measurements may contain a numeric value.
    pub value: Option<f64>,
    pub unit: SensorUnit,
    pub source: String,
    pub status: SensorStatus,
    pub status_detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HardwareSampleInput {
    pub captured_at_ms: i64,
    pub source: String,
    pub summary: String,
    pub sensors: Vec<SensorSampleInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareSampleRecord {
    pub id: i64,
    pub captured_at_ms: i64,
    pub source: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SensorHistoryRecord {
    pub id: i64,
    pub sample_id: i64,
    pub captured_at_ms: i64,
    pub device_id: String,
    pub sensor_id: String,
    pub display_name: String,
    pub value: Option<f64>,
    pub unit: SensorUnit,
    pub source: String,
    pub status: SensorStatus,
    pub status_detail: Option<String>,
}

fn validate_sensor_input(sensor: &SensorSampleInput) -> HistoryResult<()> {
    validate_nonempty("device_id", &sensor.device_id, MAX_SHORT_TEXT_BYTES)?;
    validate_nonempty("sensor_id", &sensor.sensor_id, MAX_SHORT_TEXT_BYTES)?;
    validate_nonempty("display_name", &sensor.display_name, MAX_SHORT_TEXT_BYTES)?;
    validate_nonempty("sensor source", &sensor.source, MAX_SHORT_TEXT_BYTES)?;
    validate_optional_text(
        "sensor status detail",
        sensor.status_detail.as_deref(),
        MAX_DETAIL_BYTES,
    )?;

    if sensor.status.carries_numeric_value() != sensor.value.is_some() {
        return Err(HistoryError::validation(
            "valid/stale sensor status must have a value; other statuses must not",
        ));
    }

    if let Some(value) = sensor.value {
        if !value.is_finite() {
            return Err(HistoryError::validation(
                "sensor value must be finite; non-finite measurements are not persisted",
            ));
        }
        match sensor.unit {
            SensorUnit::Percent if !(0.0..=100.0).contains(&value) => {
                return Err(HistoryError::validation(
                    "percentage sensor value is outside 0..=100",
                ));
            }
            SensorUnit::Celsius if value <= 0.0 || value > 150.0 => {
                return Err(HistoryError::validation(
                    "temperature is outside the accepted live-sensor range",
                ));
            }
            SensorUnit::Bytes
            | SensorUnit::Megahertz
            | SensorUnit::Watts
            | SensorUnit::RevolutionsPerMinute
                if value < 0.0 =>
            {
                return Err(HistoryError::validation(
                    "sensor value must be non-negative",
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

fn map_sensor_row(row: &Row<'_>) -> rusqlite::Result<SensorHistoryRecord> {
    let unit_text: String = row.get(7)?;
    let unit = SensorUnit::from_db(&unit_text).ok_or_else(|| db_enum_error(7, &unit_text))?;
    let status_text: String = row.get(9)?;
    let status =
        SensorStatus::from_db(&status_text).ok_or_else(|| db_enum_error(9, &status_text))?;
    Ok(SensorHistoryRecord {
        id: row.get(0)?,
        sample_id: row.get(1)?,
        captured_at_ms: row.get(2)?,
        device_id: row.get(3)?,
        sensor_id: row.get(4)?,
        display_name: row.get(5)?,
        value: row.get(6)?,
        unit,
        source: row.get(8)?,
        status,
        status_detail: row.get(10)?,
    })
}

pub struct HardwareRepository<'a> {
    store: &'a HistoryStore,
}

impl HardwareRepository<'_> {
    /// Inserts samples and all associated sensor rows in one transaction.
    /// The whole batch rolls back if any row fails.
    pub fn insert_batch(&self, samples: &[HardwareSampleInput]) -> HistoryResult<Vec<i64>> {
        if samples.len() > MAX_HARDWARE_BATCH_SAMPLES {
            return Err(HistoryError::validation(format!(
                "hardware batch exceeds {MAX_HARDWARE_BATCH_SAMPLES} samples"
            )));
        }
        let sensor_count: usize = samples.iter().map(|sample| sample.sensors.len()).sum();
        if sensor_count > MAX_BATCH_SENSOR_ROWS {
            return Err(HistoryError::validation(format!(
                "hardware batch exceeds {MAX_BATCH_SENSOR_ROWS} sensor rows"
            )));
        }
        for sample in samples {
            validate_nonempty("sample source", &sample.source, MAX_SHORT_TEXT_BYTES)?;
            validate_optional_text("sample summary", Some(&sample.summary), MAX_DETAIL_BYTES)?;
            let mut seen = HashSet::with_capacity(sample.sensors.len());
            for sensor in &sample.sensors {
                validate_sensor_input(sensor)?;
                if !seen.insert((&sensor.device_id, &sensor.sensor_id)) {
                    return Err(HistoryError::validation(format!(
                        "duplicate sensor {} for device {} in one sample",
                        sensor.sensor_id, sensor.device_id
                    )));
                }
            }
        }
        if samples.is_empty() {
            return Ok(Vec::new());
        }

        let mut connection = self.store.lock_connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut sample_ids = Vec::with_capacity(samples.len());
        {
            let mut sample_statement = transaction.prepare_cached(
                "INSERT INTO titan_history_hardware_samples \
                 (captured_at_ms, source, summary) VALUES (?1, ?2, ?3)",
            )?;
            let mut sensor_statement = transaction.prepare_cached(
                "INSERT INTO titan_history_sensor_history \
                 (sample_id, captured_at_ms, device_id, sensor_id, display_name, value, unit, \
                  source, status, status_detail) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            for sample in samples {
                sample_statement.execute(params![
                    sample.captured_at_ms,
                    sample.source,
                    sample.summary
                ])?;
                let sample_id = transaction.last_insert_rowid();
                sample_ids.push(sample_id);
                for sensor in &sample.sensors {
                    sensor_statement.execute(params![
                        sample_id,
                        sample.captured_at_ms,
                        sensor.device_id,
                        sensor.sensor_id,
                        sensor.display_name,
                        sensor.value,
                        sensor.unit.as_db(),
                        sensor.source,
                        sensor.status.as_db(),
                        sensor.status_detail
                    ])?;
                }
            }
        }
        transaction.commit()?;
        Ok(sample_ids)
    }

    pub fn page_samples(
        &self,
        range: TimeRange,
        page: PageRequest,
    ) -> HistoryResult<Page<HardwareSampleRecord>> {
        range.validate()?;
        let (limit, offset) = page.sql_bounds()?;
        let connection = self.store.lock_connection()?;
        let total: i64 = connection.query_row(
            "SELECT COUNT(*) FROM titan_history_hardware_samples \
             WHERE captured_at_ms >= ?1 AND captured_at_ms < ?2",
            params![range.start_inclusive_ms, range.end_exclusive_ms],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare_cached(
            "SELECT id, captured_at_ms, source, summary \
             FROM titan_history_hardware_samples \
             WHERE captured_at_ms >= ?1 AND captured_at_ms < ?2 \
             ORDER BY captured_at_ms DESC, id DESC LIMIT ?3 OFFSET ?4",
        )?;
        let items = statement
            .query_map(
                params![
                    range.start_inclusive_ms,
                    range.end_exclusive_ms,
                    limit,
                    offset
                ],
                |row| {
                    Ok(HardwareSampleRecord {
                        id: row.get(0)?,
                        captured_at_ms: row.get(1)?,
                        source: row.get(2)?,
                        summary: row.get(3)?,
                    })
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        make_page(items, total, page)
    }

    /// `sensor_id = None` returns all sensor readings in the range.
    pub fn page_sensor_history(
        &self,
        sensor_id: Option<&str>,
        range: TimeRange,
        page: PageRequest,
    ) -> HistoryResult<Page<SensorHistoryRecord>> {
        range.validate()?;
        let (limit, offset) = page.sql_bounds()?;
        if let Some(sensor_id) = sensor_id {
            validate_nonempty("sensor_id", sensor_id, MAX_SHORT_TEXT_BYTES)?;
        }
        let connection = self.store.lock_connection()?;
        let total: i64 = connection.query_row(
            "SELECT COUNT(*) FROM titan_history_sensor_history \
             WHERE captured_at_ms >= ?1 AND captured_at_ms < ?2 \
               AND (?3 IS NULL OR sensor_id = ?3)",
            params![range.start_inclusive_ms, range.end_exclusive_ms, sensor_id],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare_cached(
            "SELECT id, sample_id, captured_at_ms, device_id, sensor_id, display_name, value, \
                    unit, source, status, status_detail \
             FROM titan_history_sensor_history \
             WHERE captured_at_ms >= ?1 AND captured_at_ms < ?2 \
               AND (?3 IS NULL OR sensor_id = ?3) \
             ORDER BY captured_at_ms DESC, id DESC LIMIT ?4 OFFSET ?5",
        )?;
        let items = statement
            .query_map(
                params![
                    range.start_inclusive_ms,
                    range.end_exclusive_ms,
                    sensor_id,
                    limit,
                    offset
                ],
                map_sensor_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        make_page(items, total, page)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsSessionStatus {
    Completed,
    Cancelled,
    Failed,
}

impl DnsSessionStatus {
    fn as_db(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    fn from_db(value: &str) -> Option<Self> {
        match value {
            "completed" => Some(Self::Completed),
            "cancelled" => Some(Self::Cancelled),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DnsResolverResultInput {
    pub endpoint_id: String,
    pub provider: String,
    pub variant: String,
    pub address: String,
    pub scheduled_probes: u32,
    pub valid_responses: u32,
    pub median_response_ms: Option<f64>,
    pub p95_response_ms: Option<f64>,
    pub response_rate_pct: Option<f64>,
    pub timeout_rate_pct: Option<f64>,
    pub stability_pct: Option<f64>,
    pub eligible_for_shortlist: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DnsBenchmarkSessionInput {
    pub profile_id: String,
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
    pub status: DnsSessionStatus,
    pub scheduled_probes: u32,
    pub attempted_probes: u32,
    pub note: Option<String>,
    pub results: Vec<DnsResolverResultInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsBenchmarkSessionRecord {
    pub id: i64,
    pub profile_id: String,
    pub started_at_ms: i64,
    pub completed_at_ms: i64,
    pub status: DnsSessionStatus,
    pub scheduled_probes: u32,
    pub attempted_probes: u32,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DnsResolverResultRecord {
    pub id: i64,
    pub session_id: i64,
    pub endpoint_id: String,
    pub provider: String,
    pub variant: String,
    pub address: String,
    pub scheduled_probes: u32,
    pub valid_responses: u32,
    pub median_response_ms: Option<f64>,
    pub p95_response_ms: Option<f64>,
    pub response_rate_pct: Option<f64>,
    pub timeout_rate_pct: Option<f64>,
    pub stability_pct: Option<f64>,
    pub eligible_for_shortlist: bool,
    pub note: Option<String>,
}

fn validate_dns_result(result: &DnsResolverResultInput) -> HistoryResult<()> {
    validate_nonempty("DNS endpoint_id", &result.endpoint_id, MAX_SHORT_TEXT_BYTES)?;
    validate_nonempty("DNS provider", &result.provider, MAX_SHORT_TEXT_BYTES)?;
    validate_nonempty("DNS variant", &result.variant, MAX_SHORT_TEXT_BYTES)?;
    validate_nonempty("DNS address", &result.address, MAX_SHORT_TEXT_BYTES)?;
    validate_optional_text("DNS result note", result.note.as_deref(), MAX_DETAIL_BYTES)?;
    if result.valid_responses > result.scheduled_probes {
        return Err(HistoryError::validation(
            "DNS valid response count exceeds scheduled probes",
        ));
    }
    validate_finite_nonnegative("DNS median latency", result.median_response_ms)?;
    validate_finite_nonnegative("DNS P95 latency", result.p95_response_ms)?;
    validate_percentage("DNS response rate", result.response_rate_pct)?;
    validate_percentage("DNS timeout rate", result.timeout_rate_pct)?;
    validate_percentage("DNS stability", result.stability_pct)?;
    Ok(())
}

fn map_dns_session_row(row: &Row<'_>) -> rusqlite::Result<DnsBenchmarkSessionRecord> {
    let status_text: String = row.get(4)?;
    let status =
        DnsSessionStatus::from_db(&status_text).ok_or_else(|| db_enum_error(4, &status_text))?;
    Ok(DnsBenchmarkSessionRecord {
        id: row.get(0)?,
        profile_id: row.get(1)?,
        started_at_ms: row.get(2)?,
        completed_at_ms: row.get(3)?,
        status,
        scheduled_probes: row.get(5)?,
        attempted_probes: row.get(6)?,
        note: row.get(7)?,
    })
}

fn map_dns_result_row(row: &Row<'_>) -> rusqlite::Result<DnsResolverResultRecord> {
    Ok(DnsResolverResultRecord {
        id: row.get(0)?,
        session_id: row.get(1)?,
        endpoint_id: row.get(2)?,
        provider: row.get(3)?,
        variant: row.get(4)?,
        address: row.get(5)?,
        scheduled_probes: row.get(6)?,
        valid_responses: row.get(7)?,
        median_response_ms: row.get(8)?,
        p95_response_ms: row.get(9)?,
        response_rate_pct: row.get(10)?,
        timeout_rate_pct: row.get(11)?,
        stability_pct: row.get(12)?,
        eligible_for_shortlist: row.get(13)?,
        note: row.get(14)?,
    })
}

pub struct DnsRepository<'a> {
    store: &'a HistoryStore,
}

impl DnsRepository<'_> {
    /// Stores a benchmark session and all resolver results atomically.
    pub fn insert_session(&self, session: &DnsBenchmarkSessionInput) -> HistoryResult<i64> {
        validate_nonempty("DNS profile_id", &session.profile_id, MAX_SHORT_TEXT_BYTES)?;
        validate_optional_text(
            "DNS session note",
            session.note.as_deref(),
            MAX_DETAIL_BYTES,
        )?;
        if session.completed_at_ms < session.started_at_ms {
            return Err(HistoryError::validation(
                "DNS session completion precedes its start",
            ));
        }
        if session.attempted_probes > session.scheduled_probes {
            return Err(HistoryError::validation(
                "DNS attempted probe count exceeds scheduled probes",
            ));
        }
        if session.results.len() > MAX_DNS_RESULTS_PER_SESSION {
            return Err(HistoryError::validation(format!(
                "DNS session exceeds {MAX_DNS_RESULTS_PER_SESSION} resolver results"
            )));
        }
        let mut endpoints = HashSet::with_capacity(session.results.len());
        for result in &session.results {
            validate_dns_result(result)?;
            if !endpoints.insert(&result.endpoint_id) {
                return Err(HistoryError::validation(format!(
                    "duplicate DNS endpoint result: {}",
                    result.endpoint_id
                )));
            }
        }

        let mut connection = self.store.lock_connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        transaction.execute(
            "INSERT INTO titan_history_dns_sessions \
             (profile_id, started_at_ms, completed_at_ms, status, scheduled_probes, \
              attempted_probes, note) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session.profile_id,
                session.started_at_ms,
                session.completed_at_ms,
                session.status.as_db(),
                i64::from(session.scheduled_probes),
                i64::from(session.attempted_probes),
                session.note
            ],
        )?;
        let session_id = transaction.last_insert_rowid();
        {
            let mut statement = transaction.prepare_cached(
                "INSERT INTO titan_history_dns_results \
                 (session_id, endpoint_id, provider, variant, address, scheduled_probes, \
                  valid_responses, median_response_ms, p95_response_ms, response_rate_pct, \
                  timeout_rate_pct, stability_pct, eligible_for_shortlist, note) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            )?;
            for result in &session.results {
                statement.execute(params![
                    session_id,
                    result.endpoint_id,
                    result.provider,
                    result.variant,
                    result.address,
                    i64::from(result.scheduled_probes),
                    i64::from(result.valid_responses),
                    result.median_response_ms,
                    result.p95_response_ms,
                    result.response_rate_pct,
                    result.timeout_rate_pct,
                    result.stability_pct,
                    result.eligible_for_shortlist,
                    result.note
                ])?;
            }
        }
        transaction.commit()?;
        Ok(session_id)
    }

    pub fn page_sessions(
        &self,
        range: TimeRange,
        page: PageRequest,
    ) -> HistoryResult<Page<DnsBenchmarkSessionRecord>> {
        range.validate()?;
        let (limit, offset) = page.sql_bounds()?;
        let connection = self.store.lock_connection()?;
        let total: i64 = connection.query_row(
            "SELECT COUNT(*) FROM titan_history_dns_sessions \
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2",
            params![range.start_inclusive_ms, range.end_exclusive_ms],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare_cached(
            "SELECT id, profile_id, started_at_ms, completed_at_ms, status, scheduled_probes, \
                    attempted_probes, note \
             FROM titan_history_dns_sessions \
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2 \
             ORDER BY started_at_ms DESC, id DESC LIMIT ?3 OFFSET ?4",
        )?;
        let items = statement
            .query_map(
                params![
                    range.start_inclusive_ms,
                    range.end_exclusive_ms,
                    limit,
                    offset
                ],
                map_dns_session_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        make_page(items, total, page)
    }

    pub fn page_results(
        &self,
        session_id: i64,
        page: PageRequest,
    ) -> HistoryResult<Page<DnsResolverResultRecord>> {
        let (limit, offset) = page.sql_bounds()?;
        let connection = self.store.lock_connection()?;
        let total: i64 = connection.query_row(
            "SELECT COUNT(*) FROM titan_history_dns_results WHERE session_id = ?1",
            [session_id],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare_cached(
            "SELECT id, session_id, endpoint_id, provider, variant, address, scheduled_probes, \
                    valid_responses, median_response_ms, p95_response_ms, response_rate_pct, \
                    timeout_rate_pct, stability_pct, eligible_for_shortlist, note \
             FROM titan_history_dns_results WHERE session_id = ?1 \
             ORDER BY id ASC LIMIT ?2 OFFSET ?3",
        )?;
        let items = statement
            .query_map(params![session_id, limit, offset], map_dns_result_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        make_page(items, total, page)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GameSessionInput {
    pub game_key: String,
    pub display_name: String,
    pub executable_name: Option<String>,
    pub detection_method: String,
    pub started_at_ms: i64,
    /// `None` represents an active session. Detection is read-only; this
    /// repository never opens, stops, suspends, or modifies a process.
    pub ended_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameSessionRecord {
    pub id: i64,
    pub game_key: String,
    pub display_name: String,
    pub executable_name: Option<String>,
    pub detection_method: String,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
}

fn validate_session_times(start: i64, end: Option<i64>, label: &str) -> HistoryResult<()> {
    if end.is_some_and(|end| end < start) {
        return Err(HistoryError::validation(format!(
            "{label} end precedes its start"
        )));
    }
    Ok(())
}

fn map_game_session_row(row: &Row<'_>) -> rusqlite::Result<GameSessionRecord> {
    Ok(GameSessionRecord {
        id: row.get(0)?,
        game_key: row.get(1)?,
        display_name: row.get(2)?,
        executable_name: row.get(3)?,
        detection_method: row.get(4)?,
        started_at_ms: row.get(5)?,
        ended_at_ms: row.get(6)?,
    })
}

pub struct GameRepository<'a> {
    store: &'a HistoryStore,
}

impl GameRepository<'_> {
    pub fn insert_session(&self, session: &GameSessionInput) -> HistoryResult<i64> {
        validate_nonempty("game_key", &session.game_key, MAX_SHORT_TEXT_BYTES)?;
        validate_nonempty(
            "game display name",
            &session.display_name,
            MAX_SHORT_TEXT_BYTES,
        )?;
        validate_optional_text(
            "executable_name",
            session.executable_name.as_deref(),
            MAX_SHORT_TEXT_BYTES,
        )?;
        validate_nonempty(
            "game detection method",
            &session.detection_method,
            MAX_SHORT_TEXT_BYTES,
        )?;
        validate_session_times(session.started_at_ms, session.ended_at_ms, "game session")?;

        let connection = self.store.lock_connection()?;
        connection.execute(
            "INSERT INTO titan_history_game_sessions \
             (game_key, display_name, executable_name, detection_method, started_at_ms, ended_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                session.game_key,
                session.display_name,
                session.executable_name,
                session.detection_method,
                session.started_at_ms,
                session.ended_at_ms
            ],
        )?;
        Ok(connection.last_insert_rowid())
    }

    /// Closes an active session. Returns false if the ID does not exist or
    /// the session was already closed.
    pub fn finish_session(&self, id: i64, ended_at_ms: i64) -> HistoryResult<bool> {
        let connection = self.store.lock_connection()?;
        let changed = connection.execute(
            "UPDATE titan_history_game_sessions SET ended_at_ms = ?1 \
             WHERE id = ?2 AND ended_at_ms IS NULL AND started_at_ms <= ?1",
            params![ended_at_ms, id],
        )?;
        if changed == 0 {
            let exists: Option<i64> = connection
                .query_row(
                    "SELECT started_at_ms FROM titan_history_game_sessions WHERE id = ?1",
                    [id],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_some_and(|start| ended_at_ms < start) {
                return Err(HistoryError::validation(
                    "game session end precedes its start",
                ));
            }
        }
        Ok(changed != 0)
    }

    pub fn page_sessions(
        &self,
        range: TimeRange,
        page: PageRequest,
    ) -> HistoryResult<Page<GameSessionRecord>> {
        range.validate()?;
        let (limit, offset) = page.sql_bounds()?;
        let connection = self.store.lock_connection()?;
        let total: i64 = connection.query_row(
            "SELECT COUNT(*) FROM titan_history_game_sessions \
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2",
            params![range.start_inclusive_ms, range.end_exclusive_ms],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare_cached(
            "SELECT id, game_key, display_name, executable_name, detection_method, \
                    started_at_ms, ended_at_ms \
             FROM titan_history_game_sessions \
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2 \
             ORDER BY started_at_ms DESC, id DESC LIMIT ?3 OFFSET ?4",
        )?;
        let items = statement
            .query_map(
                params![
                    range.start_inclusive_ms,
                    range.end_exclusive_ms,
                    limit,
                    offset
                ],
                map_game_session_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        make_page(items, total, page)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PerformanceSessionStatus {
    Completed,
    Interrupted,
    Unsupported,
    Error,
}

impl PerformanceSessionStatus {
    fn as_db(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::Unsupported => "unsupported",
            Self::Error => "error",
        }
    }

    fn from_db(value: &str) -> Option<Self> {
        match value {
            "completed" => Some(Self::Completed),
            "interrupted" => Some(Self::Interrupted),
            "unsupported" => Some(Self::Unsupported),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PerformanceSessionInput {
    pub game_session_id: Option<i64>,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub provider: String,
    pub status: PerformanceSessionStatus,
    pub frame_count: Option<u64>,
    pub average_fps: Option<f64>,
    pub one_percent_low_fps: Option<f64>,
    pub frame_time_p95_ms: Option<f64>,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PerformanceSessionRecord {
    pub id: i64,
    pub game_session_id: Option<i64>,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub provider: String,
    pub status: PerformanceSessionStatus,
    pub frame_count: Option<u64>,
    pub average_fps: Option<f64>,
    pub one_percent_low_fps: Option<f64>,
    pub frame_time_p95_ms: Option<f64>,
    pub note: Option<String>,
}

fn optional_u64_to_i64(field: &str, value: Option<u64>) -> HistoryResult<Option<i64>> {
    value
        .map(|value| {
            i64::try_from(value)
                .map_err(|_| HistoryError::validation(format!("{field} is too large")))
        })
        .transpose()
}

fn map_performance_row(row: &Row<'_>) -> rusqlite::Result<PerformanceSessionRecord> {
    let status_text: String = row.get(5)?;
    let status = PerformanceSessionStatus::from_db(&status_text)
        .ok_or_else(|| db_enum_error(5, &status_text))?;
    let raw_frame_count: Option<i64> = row.get(6)?;
    let frame_count = raw_frame_count
        .map(|value| {
            u64::try_from(value).map_err(|_| {
                rusqlite::Error::FromSqlConversionFailure(
                    6,
                    Type::Integer,
                    Box::new(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "negative frame count in history database",
                    )),
                )
            })
        })
        .transpose()?;
    Ok(PerformanceSessionRecord {
        id: row.get(0)?,
        game_session_id: row.get(1)?,
        started_at_ms: row.get(2)?,
        ended_at_ms: row.get(3)?,
        provider: row.get(4)?,
        status,
        frame_count,
        average_fps: row.get(7)?,
        one_percent_low_fps: row.get(8)?,
        frame_time_p95_ms: row.get(9)?,
        note: row.get(10)?,
    })
}

pub struct PerformanceRepository<'a> {
    store: &'a HistoryStore,
}

impl PerformanceRepository<'_> {
    /// Persists values supplied by a real frame-data provider. This module
    /// does not estimate FPS or create performance samples.
    pub fn insert_session(&self, session: &PerformanceSessionInput) -> HistoryResult<i64> {
        validate_session_times(
            session.started_at_ms,
            session.ended_at_ms,
            "performance session",
        )?;
        validate_nonempty(
            "performance provider",
            &session.provider,
            MAX_SHORT_TEXT_BYTES,
        )?;
        validate_optional_text(
            "performance note",
            session.note.as_deref(),
            MAX_DETAIL_BYTES,
        )?;
        validate_finite_nonnegative("average FPS", session.average_fps)?;
        validate_finite_nonnegative("1% low FPS", session.one_percent_low_fps)?;
        validate_finite_nonnegative("frame-time P95", session.frame_time_p95_ms)?;
        let has_metrics = session.average_fps.is_some()
            || session.one_percent_low_fps.is_some()
            || session.frame_time_p95_ms.is_some();
        if has_metrics && session.frame_count.unwrap_or(0) == 0 {
            return Err(HistoryError::validation(
                "performance metrics require a non-zero real frame count",
            ));
        }
        if session.status == PerformanceSessionStatus::Unsupported && has_metrics {
            return Err(HistoryError::validation(
                "unsupported performance sessions must not contain numeric frame metrics",
            ));
        }
        let frame_count = optional_u64_to_i64("frame count", session.frame_count)?;

        let connection = self.store.lock_connection()?;
        connection.execute(
            "INSERT INTO titan_history_performance_sessions \
             (game_session_id, started_at_ms, ended_at_ms, provider, status, frame_count, \
              average_fps, one_percent_low_fps, frame_time_p95_ms, note) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                session.game_session_id,
                session.started_at_ms,
                session.ended_at_ms,
                session.provider,
                session.status.as_db(),
                frame_count,
                session.average_fps,
                session.one_percent_low_fps,
                session.frame_time_p95_ms,
                session.note
            ],
        )?;
        Ok(connection.last_insert_rowid())
    }

    pub fn page_sessions(
        &self,
        range: TimeRange,
        page: PageRequest,
    ) -> HistoryResult<Page<PerformanceSessionRecord>> {
        range.validate()?;
        let (limit, offset) = page.sql_bounds()?;
        let connection = self.store.lock_connection()?;
        let total: i64 = connection.query_row(
            "SELECT COUNT(*) FROM titan_history_performance_sessions \
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2",
            params![range.start_inclusive_ms, range.end_exclusive_ms],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare_cached(
            "SELECT id, game_session_id, started_at_ms, ended_at_ms, provider, status, \
                    frame_count, average_fps, one_percent_low_fps, frame_time_p95_ms, note \
             FROM titan_history_performance_sessions \
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2 \
             ORDER BY started_at_ms DESC, id DESC LIMIT ?3 OFFSET ?4",
        )?;
        let items = statement
            .query_map(
                params![
                    range.start_inclusive_ms,
                    range.end_exclusive_ms,
                    limit,
                    offset
                ],
                map_performance_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        make_page(items, total, page)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingStatus {
    Completed,
    Failed,
    Interrupted,
}

impl RecordingStatus {
    fn as_db(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Interrupted => "interrupted",
        }
    }

    fn from_db(value: &str) -> Option<Self> {
        match value {
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "interrupted" => Some(Self::Interrupted),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordingMetadataInput {
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub status: RecordingStatus,
    pub output_path: Option<String>,
    /// Must be measured from the produced output file by the recording
    /// controller; the history layer does not invent or measure it.
    pub file_size_bytes: Option<u64>,
    /// Must come from actual recording state or the produced file.
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub nominal_fps: Option<f64>,
    pub video_codec: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordingMetadataRecord {
    pub id: i64,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub status: RecordingStatus,
    pub output_path: Option<String>,
    pub file_size_bytes: Option<u64>,
    pub duration_ms: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub nominal_fps: Option<f64>,
    pub video_codec: Option<String>,
    pub error: Option<String>,
}

fn map_recording_row(row: &Row<'_>) -> rusqlite::Result<RecordingMetadataRecord> {
    let status_text: String = row.get(3)?;
    let status =
        RecordingStatus::from_db(&status_text).ok_or_else(|| db_enum_error(3, &status_text))?;
    let file_size: Option<i64> = row.get(5)?;
    let duration: Option<i64> = row.get(6)?;
    let width: Option<i64> = row.get(7)?;
    let height: Option<i64> = row.get(8)?;
    let convert = |index: usize, value: Option<i64>, label: &'static str| {
        value
            .map(|value| {
                u64::try_from(value).map_err(|_| {
                    rusqlite::Error::FromSqlConversionFailure(
                        index,
                        Type::Integer,
                        Box::new(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("negative {label} in history database"),
                        )),
                    )
                })
            })
            .transpose()
    };
    Ok(RecordingMetadataRecord {
        id: row.get(0)?,
        started_at_ms: row.get(1)?,
        ended_at_ms: row.get(2)?,
        status,
        output_path: row.get(4)?,
        file_size_bytes: convert(5, file_size, "file size")?,
        duration_ms: convert(6, duration, "recording duration")?,
        width: convert(7, width, "recording width")?.map(|value| value as u32),
        height: convert(8, height, "recording height")?.map(|value| value as u32),
        nominal_fps: row.get(9)?,
        video_codec: row.get(10)?,
        error: row.get(11)?,
    })
}

pub struct RecordingRepository<'a> {
    store: &'a HistoryStore,
}

impl RecordingRepository<'_> {
    /// Persists metadata supplied by a real recording controller. For a
    /// completed recording the caller must supply the actual output path,
    /// file size, duration, and end time.
    pub fn insert(&self, recording: &RecordingMetadataInput) -> HistoryResult<i64> {
        validate_session_times(recording.started_at_ms, recording.ended_at_ms, "recording")?;
        validate_optional_text(
            "recording output path",
            recording.output_path.as_deref(),
            MAX_PATH_BYTES,
        )?;
        validate_optional_text(
            "recording codec",
            recording.video_codec.as_deref(),
            MAX_SHORT_TEXT_BYTES,
        )?;
        validate_optional_text(
            "recording error",
            recording.error.as_deref(),
            MAX_DETAIL_BYTES,
        )?;
        validate_finite_nonnegative("recording FPS", recording.nominal_fps)?;
        if recording.nominal_fps == Some(0.0) {
            return Err(HistoryError::validation(
                "recording FPS must be greater than zero when present",
            ));
        }
        if recording.width.is_some() != recording.height.is_some() {
            return Err(HistoryError::validation(
                "recording width and height must either both be present or both be absent",
            ));
        }
        if recording.width == Some(0) || recording.height == Some(0) {
            return Err(HistoryError::validation(
                "recording dimensions must be greater than zero",
            ));
        }
        if recording.status == RecordingStatus::Completed
            && (recording.ended_at_ms.is_none()
                || recording.output_path.is_none()
                || recording.file_size_bytes.is_none()
                || recording.duration_ms.is_none())
        {
            return Err(HistoryError::validation(
                "completed recording requires end time, output path, actual file size, and duration",
            ));
        }
        let file_size = optional_u64_to_i64("recording file size", recording.file_size_bytes)?;
        let duration = optional_u64_to_i64("recording duration", recording.duration_ms)?;

        let connection = self.store.lock_connection()?;
        connection.execute(
            "INSERT INTO titan_history_recordings \
             (started_at_ms, ended_at_ms, status, output_path, file_size_bytes, duration_ms, \
              width, height, nominal_fps, video_codec, error) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                recording.started_at_ms,
                recording.ended_at_ms,
                recording.status.as_db(),
                recording.output_path,
                file_size,
                duration,
                recording.width.map(i64::from),
                recording.height.map(i64::from),
                recording.nominal_fps,
                recording.video_codec,
                recording.error
            ],
        )?;
        Ok(connection.last_insert_rowid())
    }

    pub fn page(
        &self,
        range: TimeRange,
        page: PageRequest,
    ) -> HistoryResult<Page<RecordingMetadataRecord>> {
        range.validate()?;
        let (limit, offset) = page.sql_bounds()?;
        let connection = self.store.lock_connection()?;
        let total: i64 = connection.query_row(
            "SELECT COUNT(*) FROM titan_history_recordings \
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2",
            params![range.start_inclusive_ms, range.end_exclusive_ms],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare_cached(
            "SELECT id, started_at_ms, ended_at_ms, status, output_path, file_size_bytes, \
                    duration_ms, width, height, nominal_fps, video_codec, error \
             FROM titan_history_recordings \
             WHERE started_at_ms >= ?1 AND started_at_ms < ?2 \
             ORDER BY started_at_ms DESC, id DESC LIMIT ?3 OFFSET ?4",
        )?;
        let items = statement
            .query_map(
                params![
                    range.start_inclusive_ms,
                    range.end_exclusive_ms,
                    limit,
                    offset
                ],
                map_recording_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        make_page(items, total, page)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl EventLevel {
    fn as_db(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    fn from_db(value: &str) -> Option<Self> {
        match value {
            "trace" => Some(Self::Trace),
            "debug" => Some(Self::Debug),
            "info" => Some(Self::Info),
            "warn" => Some(Self::Warn),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationEventInput {
    pub occurred_at_ms: i64,
    pub level: EventLevel,
    pub category: String,
    pub message: String,
    /// Optional caller-supplied text; JSON serialization is intentionally not
    /// assumed because `serde_json` is not a dependency in the supplied app.
    pub context_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationEventRecord {
    pub id: i64,
    pub occurred_at_ms: i64,
    pub level: EventLevel,
    pub category: String,
    pub message: String,
    pub context_text: Option<String>,
}

fn map_event_row(row: &Row<'_>) -> rusqlite::Result<ApplicationEventRecord> {
    let level_text: String = row.get(2)?;
    let level = EventLevel::from_db(&level_text).ok_or_else(|| db_enum_error(2, &level_text))?;
    Ok(ApplicationEventRecord {
        id: row.get(0)?,
        occurred_at_ms: row.get(1)?,
        level,
        category: row.get(3)?,
        message: row.get(4)?,
        context_text: row.get(5)?,
    })
}

pub struct ApplicationEventRepository<'a> {
    store: &'a HistoryStore,
}

impl ApplicationEventRepository<'_> {
    pub fn insert_batch(&self, events: &[ApplicationEventInput]) -> HistoryResult<Vec<i64>> {
        if events.len() > MAX_EVENT_BATCH {
            return Err(HistoryError::validation(format!(
                "event batch exceeds {MAX_EVENT_BATCH} rows"
            )));
        }
        for event in events {
            validate_nonempty("event category", &event.category, MAX_SHORT_TEXT_BYTES)?;
            validate_nonempty("event message", &event.message, MAX_DETAIL_BYTES)?;
            validate_optional_text(
                "event context",
                event.context_text.as_deref(),
                MAX_DETAIL_BYTES,
            )?;
        }
        if events.is_empty() {
            return Ok(Vec::new());
        }

        let mut connection = self.store.lock_connection()?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut ids = Vec::with_capacity(events.len());
        {
            let mut statement = transaction.prepare_cached(
                "INSERT INTO titan_history_application_events \
                 (occurred_at_ms, level, category, message, context_text) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for event in events {
                statement.execute(params![
                    event.occurred_at_ms,
                    event.level.as_db(),
                    event.category,
                    event.message,
                    event.context_text
                ])?;
                ids.push(transaction.last_insert_rowid());
            }
        }
        transaction.commit()?;
        Ok(ids)
    }

    pub fn page(
        &self,
        range: TimeRange,
        page: PageRequest,
    ) -> HistoryResult<Page<ApplicationEventRecord>> {
        range.validate()?;
        let (limit, offset) = page.sql_bounds()?;
        let connection = self.store.lock_connection()?;
        let total: i64 = connection.query_row(
            "SELECT COUNT(*) FROM titan_history_application_events \
             WHERE occurred_at_ms >= ?1 AND occurred_at_ms < ?2",
            params![range.start_inclusive_ms, range.end_exclusive_ms],
            |row| row.get(0),
        )?;
        let mut statement = connection.prepare_cached(
            "SELECT id, occurred_at_ms, level, category, message, context_text \
             FROM titan_history_application_events \
             WHERE occurred_at_ms >= ?1 AND occurred_at_ms < ?2 \
             ORDER BY occurred_at_ms DESC, id DESC LIMIT ?3 OFFSET ?4",
        )?;
        let items = statement
            .query_map(
                params![
                    range.start_inclusive_ms,
                    range.end_exclusive_ms,
                    limit,
                    offset
                ],
                map_event_row,
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        make_page(items, total, page)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetentionCutoffs {
    pub hardware_before_ms: Option<i64>,
    pub dns_before_ms: Option<i64>,
    pub games_before_ms: Option<i64>,
    pub performance_before_ms: Option<i64>,
    pub recordings_before_ms: Option<i64>,
    pub events_before_ms: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetentionReport {
    pub hardware_samples: u64,
    pub sensor_rows: u64,
    pub dns_sessions: u64,
    pub dns_results: u64,
    pub game_sessions: u64,
    pub performance_sessions: u64,
    pub recordings: u64,
    pub application_events: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrityReport {
    pub ok: bool,
    pub messages: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalCheckpointReport {
    pub busy: bool,
    pub log_frames: i64,
    pub checkpointed_frames: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvExportRequest {
    pub range: TimeRange,
    pub sensor_ids: Vec<String>,
}

fn csv_query_values(request: &CsvExportRequest) -> Vec<Value> {
    let mut values = Vec::with_capacity(request.sensor_ids.len() + 2);
    values.push(Value::Integer(request.range.start_inclusive_ms));
    values.push(Value::Integer(request.range.end_exclusive_ms));
    values.extend(request.sensor_ids.iter().cloned().map(Value::Text));
    values
}

fn write_csv_record<W: Write>(writer: &mut W, fields: &[&str]) -> io::Result<()> {
    for (index, field) in fields.iter().enumerate() {
        if index != 0 {
            writer.write_all(b",")?;
        }
        writer.write_all(b"\"")?;
        let escaped = field.replace('"', "\"\"");
        writer.write_all(escaped.as_bytes())?;
        writer.write_all(b"\"")?;
    }
    writer.write_all(b"\r\n")
}

/// A bounded, single-connection worker. The queue is non-blocking to submit
/// into; a full queue returns `HistoryErrorKind::QueueFull`. Jobs are drained
/// in order when shutdown closes the sender.
pub struct HistoryWorker {
    commands: Option<SyncSender<Box<dyn ErasedHistoryJob>>>,
    startup_rx: Receiver<HistoryResult<()>>,
    startup_result: Option<HistoryResult<()>>,
    finished_rx: Receiver<HistoryResult<()>>,
    thread: Option<JoinHandle<HistoryResult<()>>>,
}

impl HistoryWorker {
    pub fn start(path: impl Into<PathBuf>, queue_capacity: usize) -> HistoryResult<Self> {
        Self::start_with_options(path, queue_capacity, HistoryOptions::default())
    }

    pub fn start_with_options(
        path: impl Into<PathBuf>,
        queue_capacity: usize,
        options: HistoryOptions,
    ) -> HistoryResult<Self> {
        if queue_capacity == 0 {
            return Err(HistoryError::validation(
                "history worker queue capacity must be greater than zero",
            ));
        }
        let path = path.into();
        let (commands_tx, commands_rx) =
            mpsc::sync_channel::<Box<dyn ErasedHistoryJob>>(queue_capacity);
        let (startup_tx, startup_rx) = mpsc::sync_channel(1);
        let (finished_tx, finished_rx) = mpsc::sync_channel(1);
        let worker_thread = thread::Builder::new()
            .name("titan-history-db".to_owned())
            .spawn(move || {
                let (store, startup_error) = match HistoryStore::open_with_options(path, options) {
                    Ok(store) => {
                        let _ = startup_tx.send(Ok(()));
                        (Some(store), None)
                    }
                    Err(error) => {
                        let _ = startup_tx.send(Err(error.clone()));
                        (None, Some(error))
                    }
                };

                while let Ok(job) = commands_rx.recv() {
                    if let Some(store) = store.as_ref() {
                        job.run(store);
                    } else {
                        job.fail(
                            startup_error
                                .as_ref()
                                .cloned()
                                .unwrap_or_else(HistoryError::worker_stopped),
                        );
                    }
                }

                let shutdown_result = match store.as_ref() {
                    Some(store) => store.checkpoint_wal().map(|_| ()),
                    None => Ok(()),
                };
                let _ = finished_tx.send(shutdown_result.clone());
                shutdown_result
            })
            .map_err(|error| HistoryError::from_io("could not start history worker", error))?;

        Ok(Self {
            commands: Some(commands_tx),
            startup_rx,
            startup_result: None,
            finished_rx,
            thread: Some(worker_thread),
        })
    }

    /// Non-blocking startup check. Returns `Ok(false)` while the worker is
    /// still opening or migrating the database.
    pub fn poll_ready(&mut self) -> HistoryResult<bool> {
        if let Some(result) = self.startup_result.as_ref() {
            return result.clone().map(|_| true);
        }
        match self.startup_rx.try_recv() {
            Ok(result) => {
                self.startup_result = Some(result.clone());
                result.map(|_| true)
            }
            Err(TryRecvError::Empty) => Ok(false),
            Err(TryRecvError::Disconnected) => Err(HistoryError::worker_stopped()),
        }
    }

    /// Blocking startup wait. Use only off the UI thread.
    pub fn wait_ready(&mut self, timeout: Duration) -> HistoryResult<()> {
        if let Some(result) = self.startup_result.as_ref() {
            return result.clone();
        }
        match self.startup_rx.recv_timeout(timeout) {
            Ok(result) => {
                self.startup_result = Some(result.clone());
                result
            }
            Err(RecvTimeoutError::Timeout) => Err(HistoryError::new(
                HistoryErrorKind::Timeout,
                "timed out waiting for history database initialization",
            )),
            Err(RecvTimeoutError::Disconnected) => Err(HistoryError::worker_stopped()),
        }
    }

    /// Submits a typed operation without waiting for SQLite. Call this only
    /// after the worker reports ready. The closure executes on the database
    /// worker thread.
    pub fn try_execute<T, F>(&self, operation: F) -> HistoryResult<HistoryRequest<T>>
    where
        T: Send + 'static,
        F: FnOnce(&HistoryStore) -> HistoryResult<T> + Send + 'static,
    {
        match self.startup_result.as_ref() {
            Some(Ok(())) => {}
            Some(Err(error)) => return Err(error.clone()),
            None => {
                return Err(HistoryError::new(
                    HistoryErrorKind::WorkerNotReady,
                    "history worker has not reported successful initialization",
                ));
            }
        }

        let commands = self
            .commands
            .as_ref()
            .ok_or_else(HistoryError::worker_stopped)?;
        let (response_tx, response_rx) = mpsc::sync_channel(1);
        let job = Box::new(TypedHistoryJob {
            operation,
            response: response_tx,
        });
        match commands.try_send(job) {
            Ok(()) => Ok(HistoryRequest {
                response: response_rx,
            }),
            Err(TrySendError::Full(_)) => Err(HistoryError::new(
                HistoryErrorKind::QueueFull,
                "history worker queue is full",
            )),
            Err(TrySendError::Disconnected(_)) => Err(HistoryError::worker_stopped()),
        }
    }

    /// Closes the submission queue, drains already-queued operations, performs
    /// a passive checkpoint, and waits up to `timeout`. On timeout the worker
    /// is detached rather than blocking shutdown indefinitely.
    pub fn shutdown(&mut self, timeout: Duration) -> HistoryResult<()> {
        self.commands.take();
        let Some(worker_thread) = self.thread.take() else {
            return Ok(());
        };
        match self.finished_rx.recv_timeout(timeout) {
            Ok(result) => {
                let join_result = worker_thread.join().map_err(|_| {
                    HistoryError::new(
                        HistoryErrorKind::WorkerStopped,
                        "history worker panicked during shutdown",
                    )
                })?;
                result?;
                join_result
            }
            Err(RecvTimeoutError::Timeout) => {
                drop(worker_thread);
                Err(HistoryError::new(
                    HistoryErrorKind::Timeout,
                    "history worker did not finish before the shutdown deadline; it was detached",
                ))
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = worker_thread.join();
                Err(HistoryError::worker_stopped())
            }
        }
    }
}

impl Drop for HistoryWorker {
    fn drop(&mut self) {
        // Drop must not wait on database I/O on the caller's thread. Closing
        // the sender lets the bounded worker drain queued jobs and exit.
        self.commands.take();
        if let Some(worker_thread) = self.thread.take() {
            if worker_thread.is_finished() {
                let _ = worker_thread.join();
            } else {
                drop(worker_thread);
            }
        }
    }
}

impl<T> fmt::Debug for HistoryRequest<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryRequest").finish_non_exhaustive()
    }
}

pub struct HistoryRequest<T> {
    response: Receiver<HistoryResult<T>>,
}

impl<T> HistoryRequest<T> {
    /// Non-blocking result poll. `Ok(None)` means the operation is still
    /// running.
    pub fn try_take(&self) -> HistoryResult<Option<HistoryResult<T>>> {
        match self.response.try_recv() {
            Ok(result) => Ok(Some(result)),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(HistoryError::worker_stopped()),
        }
    }

    /// Blocking result wait. Use only off the UI thread.
    pub fn wait(self, timeout: Duration) -> HistoryResult<HistoryResult<T>> {
        match self.response.recv_timeout(timeout) {
            Ok(result) => Ok(result),
            Err(RecvTimeoutError::Timeout) => Err(HistoryError::new(
                HistoryErrorKind::Timeout,
                "timed out waiting for history operation",
            )),
            Err(RecvTimeoutError::Disconnected) => Err(HistoryError::worker_stopped()),
        }
    }
}

trait ErasedHistoryJob: Send {
    fn run(self: Box<Self>, store: &HistoryStore);
    fn fail(self: Box<Self>, error: HistoryError);
}

struct TypedHistoryJob<T, F> {
    operation: F,
    response: SyncSender<HistoryResult<T>>,
}

impl<T, F> ErasedHistoryJob for TypedHistoryJob<T, F>
where
    T: Send + 'static,
    F: FnOnce(&HistoryStore) -> HistoryResult<T> + Send + 'static,
{
    fn run(self: Box<Self>, store: &HistoryStore) {
        let TypedHistoryJob {
            operation,
            response,
        } = *self;
        let result = catch_unwind(AssertUnwindSafe(|| operation(store)))
            .unwrap_or_else(|_| Err(HistoryError::internal("history operation panicked")));
        let _ = response.send(result);
    }

    fn fail(self: Box<Self>, error: HistoryError) {
        let TypedHistoryJob { response, .. } = *self;
        let _ = response.send(Err(error));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        sync::{
            atomic::{AtomicU64, Ordering},
            mpsc,
        },
    };

    static NEXT_DB_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDb(PathBuf);

    impl TestDb {
        fn new() -> Self {
            let id = NEXT_DB_ID.fetch_add(1, Ordering::Relaxed);
            Self(std::env::temp_dir().join(format!(
                "titan-history-test-{}-{id}.sqlite3",
                std::process::id()
            )))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDb {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.0);
            let _ = fs::remove_file(path_with_suffix(&self.0, "-wal"));
            let _ = fs::remove_file(path_with_suffix(&self.0, "-shm"));
        }
    }

    fn path_with_suffix(path: &Path, suffix: &str) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    }

    fn valid_sensor(sensor_id: &str, value: f64) -> SensorSampleInput {
        SensorSampleInput {
            device_id: "cpu:system".to_owned(),
            sensor_id: sensor_id.to_owned(),
            display_name: format!("{sensor_id} reading"),
            value: Some(value),
            unit: SensorUnit::Percent,
            source: "test provider".to_owned(),
            status: SensorStatus::Valid,
            status_detail: None,
        }
    }

    fn sample(at: i64, sensor_id: &str, value: f64) -> HardwareSampleInput {
        HardwareSampleInput {
            captured_at_ms: at,
            source: "test provider".to_owned(),
            summary: "test sample".to_owned(),
            sensors: vec![valid_sensor(sensor_id, value)],
        }
    }

    fn all_time() -> TimeRange {
        TimeRange::new(i64::MIN, i64::MAX).expect("valid time range")
    }

    #[test]
    fn overview_of_fresh_database_is_empty() {
        let db = TestDb::new();
        let store = HistoryStore::open(db.path()).expect("database opens");

        let overview = store.overview().expect("overview of empty database");

        assert_eq!(overview.hardware_samples, 0);
        assert_eq!(overview.dns_sessions, 0);
        assert_eq!(overview.game_sessions, 0);
        assert_eq!(overview.performance_sessions, 0);
        assert_eq!(overview.recordings, 0);
        assert!(overview.latest_hardware_sample_at_ms.is_none());
        assert!(overview.latest_game_session.is_none());
        assert!(overview.latest_dns_session.is_none());
        assert!(overview.latest_performance_session.is_none());
        assert!(overview.latest_recording.is_none());
    }

    #[test]
    fn overview_counts_rows_and_picks_latest_of_each_kind() {
        let db = TestDb::new();
        let store = HistoryStore::open(db.path()).expect("database opens");

        store
            .hardware()
            .insert_batch(&[
                sample(100, "cpu.utilization", 10.0),
                sample(200, "cpu.utilization", 20.0),
            ])
            .expect("hardware samples insert");

        store
            .dns()
            .insert_session(&DnsBenchmarkSessionInput {
                profile_id: "global".to_owned(),
                started_at_ms: 300,
                completed_at_ms: 320,
                status: DnsSessionStatus::Completed,
                scheduled_probes: 1,
                attempted_probes: 1,
                note: None,
                results: vec![DnsResolverResultInput {
                    endpoint_id: "resolver:v4".to_owned(),
                    provider: "Example".to_owned(),
                    variant: "Standard".to_owned(),
                    address: "192.0.2.1".to_owned(),
                    scheduled_probes: 1,
                    valid_responses: 1,
                    median_response_ms: Some(12.5),
                    p95_response_ms: Some(20.0),
                    response_rate_pct: Some(100.0),
                    timeout_rate_pct: Some(0.0),
                    stability_pct: Some(100.0),
                    eligible_for_shortlist: true,
                    note: None,
                }],
            })
            .expect("dns session inserts");

        store
            .games()
            .insert_session(&GameSessionInput {
                game_key: "older-game".to_owned(),
                display_name: "Older Game".to_owned(),
                executable_name: Some("older.exe".to_owned()),
                detection_method: "read-only process enumeration".to_owned(),
                started_at_ms: 30,
                ended_at_ms: Some(40),
            })
            .expect("older game session inserts");
        let later_game_id = store
            .games()
            .insert_session(&GameSessionInput {
                game_key: "later-game".to_owned(),
                display_name: "Later Game".to_owned(),
                executable_name: Some("later.exe".to_owned()),
                detection_method: "read-only process enumeration".to_owned(),
                started_at_ms: 500,
                ended_at_ms: None,
            })
            .expect("later game session inserts");

        store
            .performance()
            .insert_session(&PerformanceSessionInput {
                game_session_id: Some(later_game_id),
                started_at_ms: 510,
                ended_at_ms: Some(520),
                provider: "test frame provider".to_owned(),
                status: PerformanceSessionStatus::Unsupported,
                frame_count: Some(0),
                average_fps: None,
                one_percent_low_fps: None,
                frame_time_p95_ms: None,
                note: None,
            })
            .expect("performance session inserts");

        store
            .recordings()
            .insert(&RecordingMetadataInput {
                started_at_ms: 600,
                ended_at_ms: Some(610),
                status: RecordingStatus::Completed,
                output_path: Some("capture.mp4".to_owned()),
                file_size_bytes: Some(2048),
                duration_ms: Some(10_000),
                width: Some(1920),
                height: Some(1080),
                nominal_fps: Some(60.0),
                video_codec: Some("h264_nvenc".to_owned()),
                error: None,
            })
            .expect("recording inserts");

        let overview = store.overview().expect("overview reads back");

        assert_eq!(overview.hardware_samples, 2);
        assert_eq!(overview.dns_sessions, 1);
        assert_eq!(overview.game_sessions, 2);
        assert_eq!(overview.performance_sessions, 1);
        assert_eq!(overview.recordings, 1);
        assert_eq!(overview.latest_hardware_sample_at_ms, Some(200));

        let latest_game = overview
            .latest_game_session
            .expect("latest game session present");
        assert_eq!(latest_game.display_name, "Later Game");
        assert_eq!(latest_game.started_at_ms, 500);
        assert!(latest_game.ended_at_ms.is_none());

        let latest_dns = overview
            .latest_dns_session
            .expect("latest dns session present");
        assert_eq!(latest_dns.started_at_ms, 300);
        assert_eq!(latest_dns.status, DnsSessionStatus::Completed);

        let latest_performance = overview
            .latest_performance_session
            .expect("latest performance session present");
        assert_eq!(
            latest_performance.status,
            PerformanceSessionStatus::Unsupported
        );
        assert!(latest_performance.average_fps.is_none());

        let latest_recording = overview
            .latest_recording
            .expect("latest recording present");
        assert_eq!(latest_recording.status, RecordingStatus::Completed);
        assert_eq!(latest_recording.duration_ms, Some(10_000));
    }

    #[test]
    fn first_open_creates_database_and_applies_all_migrations() {
        let db = TestDb::new();
        let store = HistoryStore::open(db.path()).expect("database opens");
        assert!(db.path().is_file());
        assert_eq!(
            store.schema_version().expect("schema version"),
            CURRENT_SCHEMA_VERSION
        );
        assert!(store.integrity_check().expect("integrity check").ok);
    }

    #[test]
    fn version_one_database_is_upgraded_transactionally() {
        let db = TestDb::new();
        let connection = Connection::open(db.path()).expect("raw database opens");
        connection
            .execute_batch(MIGRATION_TABLE_SQL)
            .expect("migration table created");
        connection
            .execute_batch(include_str!("history/migrations/0001_core.sql"))
            .expect("version one schema created");
        connection
            .execute(
                "INSERT INTO titan_history_schema_migrations (version, name, applied_at_ms) \
                 VALUES (1, 'core_history_tables', 1)",
                [],
            )
            .expect("version one recorded");
        drop(connection);

        let store = HistoryStore::open(db.path()).expect("version one database upgrades");
        assert_eq!(store.schema_version().expect("schema version"), 2);
    }

    #[test]
    fn newer_schema_is_rejected_without_deleting_the_database() {
        let db = TestDb::new();
        let connection = Connection::open(db.path()).expect("raw database opens");
        connection
            .execute_batch(MIGRATION_TABLE_SQL)
            .expect("migration table created");
        connection
            .execute(
                "INSERT INTO titan_history_schema_migrations (version, name, applied_at_ms) \
                 VALUES (99, 'future', 1)",
                [],
            )
            .expect("future version inserted");
        drop(connection);

        let error = HistoryStore::open(db.path()).expect_err("future schema is rejected");
        assert_eq!(error.kind, HistoryErrorKind::UnsupportedSchema);
        assert!(db.path().is_file(), "database must not be deleted");
    }

    #[test]
    fn batch_insert_query_pagination_and_restart_persist_real_rows() {
        let db = TestDb::new();
        {
            let store = HistoryStore::open(db.path()).expect("database opens");
            store
                .hardware()
                .insert_batch(&[
                    sample(10, "cpu.utilization", 25.0),
                    sample(20, "cpu.utilization", 40.0),
                ])
                .expect("batch inserts");
            let page = store
                .hardware()
                .page_sensor_history(
                    Some("cpu.utilization"),
                    TimeRange::new(0, 30).expect("range"),
                    PageRequest {
                        limit: 1,
                        offset: 0,
                    },
                )
                .expect("sensor page");
            assert_eq!(page.total_count, 2);
            assert_eq!(page.items.len(), 1);
            assert_eq!(page.items[0].captured_at_ms, 20);
            assert_eq!(page.items[0].value, Some(40.0));
        }

        let store = HistoryStore::open(db.path()).expect("database reopens");
        let page = store
            .hardware()
            .page_samples(all_time(), PageRequest::default())
            .expect("persisted samples query");
        assert_eq!(page.total_count, 2);
    }

    #[test]
    fn failed_batch_rolls_back_all_prior_rows_in_the_batch() {
        let db = TestDb::new();
        let store = HistoryStore::open(db.path()).expect("database opens");
        {
            let connection = store.connection.lock().expect("connection lock");
            connection
                .execute_batch(
                    "CREATE TRIGGER reject_test_sensor \
                     BEFORE INSERT ON titan_history_sensor_history \
                     WHEN NEW.sensor_id = 'explode' \
                     BEGIN SELECT RAISE(ABORT, 'forced test failure'); END;",
                )
                .expect("test trigger created");
        }
        let error = store
            .hardware()
            .insert_batch(&[sample(1, "first", 1.0), sample(2, "explode", 2.0)])
            .expect_err("trigger must abort batch");
        assert_eq!(error.kind, HistoryErrorKind::Sqlite);
        let page = store
            .hardware()
            .page_samples(all_time(), PageRequest::default())
            .expect("query after rollback");
        assert_eq!(page.total_count, 0);
    }

    #[test]
    fn corrupt_database_is_reported_and_left_untouched() {
        let db = TestDb::new();
        fs::write(db.path(), b"this is not a sqlite database").expect("corrupt fixture written");
        let error = HistoryStore::open(db.path()).expect_err("corrupt database is rejected");
        assert_eq!(error.kind, HistoryErrorKind::Corrupt);
        assert_eq!(
            fs::read(db.path()).expect("corrupt file remains"),
            b"this is not a sqlite database"
        );
    }

    #[test]
    fn retention_is_explicit_and_cascades_sensor_rows() {
        let db = TestDb::new();
        let store = HistoryStore::open(db.path()).expect("database opens");
        store
            .hardware()
            .insert_batch(&[sample(10, "old", 1.0), sample(20, "new", 2.0)])
            .expect("samples inserted");

        let report = store
            .apply_retention(RetentionCutoffs {
                hardware_before_ms: Some(15),
                ..RetentionCutoffs::default()
            })
            .expect("retention runs");
        assert_eq!(report.hardware_samples, 1);
        assert_eq!(report.sensor_rows, 1);
        let page = store
            .hardware()
            .page_samples(all_time(), PageRequest::default())
            .expect("remaining samples query");
        assert_eq!(page.total_count, 1);
        assert_eq!(page.items[0].captured_at_ms, 20);
    }

    #[test]
    fn csv_export_selects_metrics_and_escapes_quotes_and_unicode() {
        let db = TestDb::new();
        let store = HistoryStore::open(db.path()).expect("database opens");
        let mut row = valid_sensor("gpu.core", 62.5);
        row.display_name = "GPU, \"Core\"\né".to_owned();
        store
            .hardware()
            .insert_batch(&[HardwareSampleInput {
                captured_at_ms: 123,
                source: "provider".to_owned(),
                summary: String::new(),
                sensors: vec![row],
            }])
            .expect("sample inserted");

        let mut csv = Vec::new();
        let count = store
            .export_sensor_csv(
                &CsvExportRequest {
                    range: TimeRange::new(100, 200).expect("range"),
                    sensor_ids: vec!["gpu.core".to_owned()],
                },
                &mut csv,
            )
            .expect("CSV export");
        assert_eq!(count, 1);
        let csv = String::from_utf8(csv).expect("UTF-8 CSV");
        assert!(csv.starts_with("\"timestamp_unix_ms\",\"sensor_id\""));
        assert!(csv.contains("\"GPU, \"\"Core\"\"\né\""));
        assert!(csv.contains("\"62.5\""));
        assert!(csv.contains("\r\n"));
    }

    #[test]
    fn typed_repositories_persist_dns_game_performance_recording_and_events() {
        let db = TestDb::new();
        let store = HistoryStore::open(db.path()).expect("database opens");
        let dns_id = store
            .dns()
            .insert_session(&DnsBenchmarkSessionInput {
                profile_id: "global".to_owned(),
                started_at_ms: 10,
                completed_at_ms: 20,
                status: DnsSessionStatus::Completed,
                scheduled_probes: 2,
                attempted_probes: 2,
                note: None,
                results: vec![DnsResolverResultInput {
                    endpoint_id: "resolver:v4".to_owned(),
                    provider: "Example".to_owned(),
                    variant: "Standard".to_owned(),
                    address: "192.0.2.1".to_owned(),
                    scheduled_probes: 2,
                    valid_responses: 2,
                    median_response_ms: Some(12.0),
                    p95_response_ms: Some(15.0),
                    response_rate_pct: Some(100.0),
                    timeout_rate_pct: Some(0.0),
                    stability_pct: Some(95.0),
                    eligible_for_shortlist: true,
                    note: None,
                }],
            })
            .expect("DNS session inserts");
        assert_eq!(
            store
                .dns()
                .page_results(dns_id, PageRequest::default())
                .expect("DNS results query")
                .items
                .len(),
            1
        );

        let game_id = store
            .games()
            .insert_session(&GameSessionInput {
                game_key: "example-game".to_owned(),
                display_name: "Example Game".to_owned(),
                executable_name: Some("game.exe".to_owned()),
                detection_method: "read-only process enumeration".to_owned(),
                started_at_ms: 30,
                ended_at_ms: None,
            })
            .expect("game session inserts");
        let performance_id = store
            .performance()
            .insert_session(&PerformanceSessionInput {
                game_session_id: Some(game_id),
                started_at_ms: 31,
                ended_at_ms: Some(40),
                provider: "test frame provider".to_owned(),
                status: PerformanceSessionStatus::Completed,
                frame_count: Some(100),
                average_fps: Some(60.0),
                one_percent_low_fps: Some(45.0),
                frame_time_p95_ms: Some(20.0),
                note: None,
            })
            .expect("performance session inserts");
        assert!(performance_id > 0);

        let recording_id = store
            .recordings()
            .insert(&RecordingMetadataInput {
                started_at_ms: 50,
                ended_at_ms: Some(60),
                status: RecordingStatus::Completed,
                output_path: Some("capture.mkv".to_owned()),
                file_size_bytes: Some(1_024),
                duration_ms: Some(10_000),
                width: Some(1920),
                height: Some(1080),
                nominal_fps: Some(60.0),
                video_codec: Some("h264".to_owned()),
                error: None,
            })
            .expect("recording metadata inserts");
        assert!(recording_id > 0);

        store
            .events()
            .insert_batch(&[ApplicationEventInput {
                occurred_at_ms: 70,
                level: EventLevel::Info,
                category: "history-test".to_owned(),
                message: "persisted".to_owned(),
                context_text: None,
            }])
            .expect("event inserts");
        assert_eq!(
            store
                .events()
                .page(all_time(), PageRequest::default())
                .expect("event query")
                .total_count,
            1
        );
    }

    #[test]
    fn sqlite_lock_is_returned_as_busy_not_silently_ignored() {
        let db = TestDb::new();
        let store = HistoryStore::open_with_options(
            db.path(),
            HistoryOptions {
                busy_timeout: Duration::from_millis(25),
            },
        )
        .expect("database opens");
        let locker = Connection::open(db.path()).expect("second connection opens");
        locker
            .execute_batch("BEGIN IMMEDIATE;")
            .expect("write lock acquired");
        let error = store
            .hardware()
            .insert_batch(&[sample(1, "locked", 1.0)])
            .expect_err("write should time out while locked");
        assert_eq!(error.kind, HistoryErrorKind::Busy);
        locker.execute_batch("ROLLBACK;").expect("lock released");
    }

    #[test]
    fn concurrent_connections_can_write_to_the_same_database() {
        let db = TestDb::new();
        drop(HistoryStore::open(db.path()).expect("database initialized"));
        let mut threads = Vec::new();
        for worker_id in 0..4 {
            let path = db.path().to_path_buf();
            threads.push(thread::spawn(move || {
                let store = HistoryStore::open(path).expect("concurrent store opens");
                for sample_index in 0..10 {
                    let timestamp = (worker_id * 10 + sample_index) as i64;
                    store
                        .hardware()
                        .insert_batch(&[sample(timestamp, "concurrent", 10.0)])
                        .expect("concurrent insert succeeds");
                }
            }));
        }
        for worker in threads {
            worker.join().expect("writer thread succeeds");
        }
        let store = HistoryStore::open(db.path()).expect("database reopens");
        let page = store
            .hardware()
            .page_samples(all_time(), PageRequest::default())
            .expect("all concurrent rows query");
        assert_eq!(page.total_count, 40);
    }

    #[test]
    fn bounded_worker_reports_full_queue_and_shuts_down() {
        let db = TestDb::new();
        let mut worker = HistoryWorker::start(db.path(), 1).expect("worker starts");
        worker
            .wait_ready(Duration::from_secs(2))
            .expect("worker initializes");

        let (entered_tx, entered_rx) = mpsc::sync_channel(1);
        let (release_tx, release_rx) = mpsc::sync_channel(1);
        let first = worker
            .try_execute(move |_| {
                entered_tx.send(()).expect("test receiver exists");
                release_rx.recv().expect("release signal");
                Ok(1_u32)
            })
            .expect("first job queues");
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first job entered");

        let second = worker
            .try_execute(|_| Ok(2_u32))
            .expect("second job occupies bounded queue");
        let full = worker
            .try_execute(|_| Ok(3_u32))
            .expect_err("queue is full");
        assert_eq!(full.kind, HistoryErrorKind::QueueFull);

        release_tx.send(()).expect("worker is waiting");
        assert_eq!(
            first
                .wait(Duration::from_secs(2))
                .expect("first response")
                .expect("first job"),
            1
        );
        assert_eq!(
            second
                .wait(Duration::from_secs(2))
                .expect("second response")
                .expect("second job"),
            2
        );
        worker
            .shutdown(Duration::from_secs(2))
            .expect("worker drains and shuts down");
    }
}
