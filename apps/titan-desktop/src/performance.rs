//! Backend-neutral performance capture and analysis core.
//!
//! This file deliberately contains no PresentMon API binding or executable
//! invocation. PresentMon's official interface, version, license, Windows
//! compatibility, and runtime requirements were not verifiable from the
//! supplied project. `UnverifiedPresentMonSource` therefore reports
//! Unsupported, rather than guessing a vendor interface or fabricating data.
//!
//! `CaptureSource`, `FrameEvent`, and `UtilizationSample` are TITAN-owned
//! integration contracts. A future verified backend must provide actual
//! displayed-frame events and a shared monotonic timebase for correlation.

use std::{
    fmt,
    time::{Duration, Instant, SystemTime},
};

const NANOS_PER_SECOND: u64 = 1_000_000_000;
const NANOS_PER_SECOND_F64: f64 = 1_000_000_000.0;
const NANOS_PER_MILLISECOND_F64: f64 = 1_000_000.0;
const CORRELATION_WINDOW_NS: u64 = NANOS_PER_SECOND;

/// Default hard limits. Exact percentiles retain frame timestamps in memory;
/// capture fails rather than silently dropping events when a limit is reached.
pub const DEFAULT_MAX_FRAME_EVENTS: usize = 2_000_000;
pub const DEFAULT_MAX_TELEMETRY_SAMPLES: usize = 250_000;

/// The Gaming module should provide this identity for the process instance it
/// has already discovered. This module does not enumerate or manipulate
/// processes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pid: u32,
    created_at: SystemTime,
}

impl ProcessIdentity {
    pub fn new(pid: u32, created_at: SystemTime) -> Result<Self, SessionError> {
        if pid == 0 {
            return Err(SessionError::InvalidProcessId);
        }

        Ok(Self { pid, created_at })
    }

    pub const fn pid(&self) -> u32 {
        self.pid
    }

    pub fn created_at(&self) -> &SystemTime {
        &self.created_at
    }
}

/// One normalized event for a real displayed frame.
///
/// `display_time_ns` must be monotonic nanoseconds on the session timebase.
/// It is not a guessed frame time or a CPU-side Present-call timestamp.
/// A verified source adapter is responsible for supplying only the frame
/// events whose semantics it has verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameEvent {
    process_id: u32,
    display_time_ns: u64,
}

impl FrameEvent {
    pub fn new(process_id: u32, display_time_ns: u64) -> Result<Self, SessionError> {
        if process_id == 0 {
            return Err(SessionError::InvalidFramePid);
        }

        Ok(Self {
            process_id,
            display_time_ns,
        })
    }

    pub const fn process_id(self) -> u32 {
        self.process_id
    }

    pub const fn display_time_ns(self) -> u64 {
        self.display_time_ns
    }
}

/// Parses TITAN's normalized test/adapter-boundary record:
///
/// `titan-frame-v1,<pid>,<display_time_ns>`
///
/// This is **not** a PresentMon CSV format or vendor protocol.
pub fn parse_normalized_frame_event(
    record: &str,
) -> Result<FrameEvent, FrameEventParseError> {
    let mut fields = record.trim().split(',');

    let version = fields
        .next()
        .ok_or(FrameEventParseError::WrongFieldCount)?
        .trim();

    if version != "titan-frame-v1" {
        return Err(FrameEventParseError::WrongVersion);
    }

    let pid_text = fields
        .next()
        .ok_or(FrameEventParseError::WrongFieldCount)?
        .trim();

    let time_text = fields
        .next()
        .ok_or(FrameEventParseError::WrongFieldCount)?
        .trim();

    if fields.next().is_some() {
        return Err(FrameEventParseError::WrongFieldCount);
    }

    let process_id = pid_text
        .parse::<u32>()
        .map_err(|_| FrameEventParseError::InvalidPid)?;

    let display_time_ns = time_text
        .parse::<u64>()
        .map_err(|_| FrameEventParseError::InvalidTimestamp)?;

    FrameEvent::new(process_id, display_time_ns)
        .map_err(|_| FrameEventParseError::InvalidPid)
}

/// One CPU/GPU telemetry sample aligned to the capture session's monotonic
/// nanosecond timebase. Values are percentages in the inclusive range 0–100.
/// A source that cannot align its telemetry to frame time must not submit
/// samples for correlation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UtilizationSample {
    at_ns: u64,
    cpu_percent: Option<f64>,
    gpu_percent: Option<f64>,
}

impl UtilizationSample {
    pub fn new(
        at_ns: u64,
        cpu_percent: Option<f64>,
        gpu_percent: Option<f64>,
    ) -> Result<Self, SessionError> {
        if cpu_percent.is_none() && gpu_percent.is_none() {
            return Err(SessionError::EmptyUtilizationSample);
        }

        validate_percent("CPU utilization", cpu_percent)?;
        validate_percent("GPU utilization", gpu_percent)?;

        Ok(Self {
            at_ns,
            cpu_percent,
            gpu_percent,
        })
    }
}

fn validate_percent(
    field: &'static str,
    value: Option<f64>,
) -> Result<(), SessionError> {
    if let Some(value) = value
        && (!value.is_finite() || !(0.0..=100.0).contains(&value))
    {
        return Err(SessionError::InvalidUtilization { field });
    }

    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureLimits {
    pub max_frame_events: usize,
    pub max_telemetry_samples: usize,
}

impl Default for CaptureLimits {
    fn default() -> Self {
        Self {
            max_frame_events: DEFAULT_MAX_FRAME_EVENTS,
            max_telemetry_samples: DEFAULT_MAX_TELEMETRY_SAMPLES,
        }
    }
}

impl CaptureLimits {
    fn validate(self) -> Result<(), SessionError> {
        if self.max_frame_events == 0 || self.max_telemetry_samples == 0 {
            return Err(SessionError::InvalidLimits);
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    Capturing,
    Stopped,
    Cancelled,
    ProcessExited,
    Failed,
    Unsupported,
}

impl SessionStatus {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Capturing => "Capturing",
            Self::Stopped => "Stopped",
            Self::Cancelled => "Cancelled",
            Self::ProcessExited => "Process exited",
            Self::Failed => "Failed",
            Self::Unsupported => "Unsupported",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    InvalidProcessId,
    InvalidFramePid,
    InvalidLimits,
    NotCapturing,
    ProcessMismatch {
        expected_pid: u32,
        observed_pid: u32,
    },
    NonMonotonicFrameTimestamp {
        previous_ns: u64,
        observed_ns: u64,
    },
    NonMonotonicTelemetryTimestamp {
        previous_ns: u64,
        observed_ns: u64,
    },
    InvalidUtilization {
        field: &'static str,
    },
    EmptyUtilizationSample,
    FrameLimitExceeded {
        limit: usize,
    },
    TelemetryLimitExceeded {
        limit: usize,
    },
    AllocationFailed,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidProcessId => write!(f, "process id must be nonzero"),
            Self::InvalidFramePid => write!(f, "frame event process id must be nonzero"),
            Self::InvalidLimits => write!(f, "capture limits must be nonzero"),
            Self::NotCapturing => write!(f, "session is not capturing"),
            Self::ProcessMismatch {
                expected_pid,
                observed_pid,
            } => write!(
                f,
                "frame event PID {observed_pid} does not match target PID {expected_pid}"
            ),
            Self::NonMonotonicFrameTimestamp {
                previous_ns,
                observed_ns,
            } => write!(
                f,
                "frame timestamp {observed_ns} ns is not after {previous_ns} ns"
            ),
            Self::NonMonotonicTelemetryTimestamp {
                previous_ns,
                observed_ns,
            } => write!(
                f,
                "telemetry timestamp {observed_ns} ns is not after {previous_ns} ns"
            ),
            Self::InvalidUtilization { field } => {
                write!(f, "{field} must be finite and in 0–100%")
            }
            Self::EmptyUtilizationSample => {
                write!(f, "utilization sample has no CPU or GPU value")
            }
            Self::FrameLimitExceeded { limit } => {
                write!(f, "frame event limit of {limit} was reached")
            }
            Self::TelemetryLimitExceeded { limit } => {
                write!(f, "telemetry sample limit of {limit} was reached")
            }
            Self::AllocationFailed => write!(f, "capture buffer allocation failed"),
        }
    }
}

impl std::error::Error for SessionError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameEventParseError {
    WrongFieldCount,
    WrongVersion,
    InvalidPid,
    InvalidTimestamp,
}

impl fmt::Display for FrameEventParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongFieldCount => write!(f, "expected version, PID, and timestamp fields"),
            Self::WrongVersion => write!(f, "unsupported TITAN normalized event version"),
            Self::InvalidPid => write!(f, "invalid or zero process id"),
            Self::InvalidTimestamp => write!(f, "invalid monotonic timestamp"),
        }
    }
}

impl std::error::Error for FrameEventParseError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceAvailability {
    Available,
    Unsupported(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    Unsupported(String),
    Failed(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(reason) => write!(f, "unsupported: {reason}"),
            Self::Failed(reason) => write!(f, "capture source failed: {reason}"),
        }
    }
}

impl std::error::Error for SourceError {}

/// TITAN-owned adapter boundary, not a PresentMon API.
///
/// Implementations should read only the selected target's frame events.
/// `next_event` must return within the requested wait so a worker can process
/// stop/cancel commands. Do not call it on the GUI thread.
pub trait CaptureSource: Send {
    fn availability(&self) -> SourceAvailability;

    /// Start capture for the already-discovered process instance.
    /// An implementation that fails after partially starting must clean up
    /// its partial start or make `stop` safe to call.
    fn start(&mut self, target: &ProcessIdentity) -> Result<(), SourceError>;

    /// `Ok(None)` means no event arrived during this bounded wait.
    fn next_event(&mut self, wait: Duration) -> Result<Option<FrameEvent>, SourceError>;

    /// Stop the source only. This must not stop or modify the target process.
    fn stop(&mut self) -> Result<(), SourceError>;
}

/// The reason the current build cannot claim a working PresentMon backend.
/// This is an integration status, not a probe for whether a user has installed
/// a particular executable.
pub const PRESENTMON_UNVERIFIED_REASON: &str =
    "No verified PresentMon adapter is included; official interface/version, \
     license, Windows support, and runtime requirements are unconfirmed.";

pub fn presentmon_availability() -> SourceAvailability {
    SourceAvailability::Unsupported(PRESENTMON_UNVERIFIED_REASON.to_owned())
}

/// Explicit unsupported source used until a PresentMon release and its
/// integration requirements have been verified.
#[derive(Debug, Default)]
pub struct UnverifiedPresentMonSource;

impl CaptureSource for UnverifiedPresentMonSource {
    fn availability(&self) -> SourceAvailability {
        presentmon_availability()
    }

    fn start(&mut self, _target: &ProcessIdentity) -> Result<(), SourceError> {
        Err(SourceError::Unsupported(
            PRESENTMON_UNVERIFIED_REASON.to_owned(),
        ))
    }

    fn next_event(&mut self, _wait: Duration) -> Result<Option<FrameEvent>, SourceError> {
        Err(SourceError::Unsupported(
            PRESENTMON_UNVERIFIED_REASON.to_owned(),
        ))
    }

    fn stop(&mut self) -> Result<(), SourceError> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinishReason {
    UserStopped,
    Cancelled,
    ProcessExited,
}

#[derive(Debug)]
pub enum CaptureStartResult {
    Started(PerformanceSession),
    Unsupported(SessionReport),
    Failed(SessionReport),
}

/// Check availability and start the source before creating a Capturing
/// session. A missing or unsupported source produces a report with no
/// captured frame count and no numeric frame metrics.
pub fn begin_capture(
    source: &mut dyn CaptureSource,
    session_id: u64,
    process: ProcessIdentity,
) -> CaptureStartResult {
    begin_capture_with_limits(
        source,
        session_id,
        process,
        CaptureLimits::default(),
    )
}

pub fn begin_capture_with_limits(
    source: &mut dyn CaptureSource,
    session_id: u64,
    process: ProcessIdentity,
    limits: CaptureLimits,
) -> CaptureStartResult {
    let requested_at = SystemTime::now();

    if let Err(error) = limits.validate() {
        return CaptureStartResult::Failed(not_started_report(
            session_id,
            process,
            requested_at,
            SessionStatus::Failed,
            error.to_string(),
        ));
    }

    if let SourceAvailability::Unsupported(reason) = source.availability() {
        return CaptureStartResult::Unsupported(not_started_report(
            session_id,
            process,
            requested_at,
            SessionStatus::Unsupported,
            reason,
        ));
    }

    if let Err(start_error) = source.start(&process) {
        // Best-effort cleanup if a source partially initialized before
        // reporting a start error.
        let cleanup_note = source
            .stop()
            .err()
            .map(|error| format!("; cleanup also failed: {error}"))
            .unwrap_or_default();

        return match start_error {
            SourceError::Unsupported(reason) => {
                CaptureStartResult::Unsupported(not_started_report(
                    session_id,
                    process,
                    requested_at,
                    SessionStatus::Unsupported,
                    format!("{reason}{cleanup_note}"),
                ))
            }
            SourceError::Failed(reason) => {
                CaptureStartResult::Failed(not_started_report(
                    session_id,
                    process,
                    requested_at,
                    SessionStatus::Failed,
                    format!("{reason}{cleanup_note}"),
                ))
            }
        };
    }

    let started_at = SystemTime::now();
    let started_monotonic = Instant::now();

    CaptureStartResult::Started(PerformanceSession {
        session_id,
        process,
        requested_at,
        started_at,
        started_monotonic,
        ended_at: None,
        duration: None,
        status: SessionStatus::Capturing,
        detail: None,
        frame_times_ns: Vec::new(),
        utilization_samples: Vec::new(),
        invalid_frame_events: 0,
        limits,
    })
}

/// A structured distribution over consecutive displayed-frame intervals.
/// Percentiles use the nearest-rank method.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameTimeDistribution {
    pub interval_count: u64,
    pub min_ms: f64,
    pub p50_ms: f64,
    pub p90_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FrameMetrics {
    pub captured_frame_count: u64,
    pub interval_count: u64,
    /// FPS from the latest consecutive displayed-frame interval.
    pub last_interval_fps: Option<f64>,
    /// `interval_count / sum(intervals)`; this uses the observed frame span,
    /// not the capture wall-clock duration.
    pub average_fps: Option<f64>,
    pub last_frametime_ms: Option<f64>,
    pub mean_frametime_ms: Option<f64>,
    /// Inverse of the mean frametime of the slowest ceil(intervals / 100)
    /// intervals. See the docs file for the exact formula.
    pub one_percent_low_fps: Option<f64>,
    pub frametime_distribution: Option<FrameTimeDistribution>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CorrelationMetric {
    pub paired_samples: usize,
    pub pearson_r: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CpuGpuCorrelation {
    pub cpu_utilization_vs_fps: CorrelationMetric,
    pub gpu_utilization_vs_fps: CorrelationMetric,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionReport {
    pub session_id: u64,
    pub process: ProcessIdentity,
    pub status: SessionStatus,
    pub requested_at: SystemTime,
    pub started_at: Option<SystemTime>,
    pub ended_at: Option<SystemTime>,
    pub duration: Option<Duration>,
    /// `None` means capture did not start. `Some(0)` means a real capture
    /// started but no displayed-frame events were captured.
    pub frame_count: Option<u64>,
    pub frame_metrics: Option<FrameMetrics>,
    pub correlations: Option<CpuGpuCorrelation>,
    pub invalid_frame_events: u64,
    pub detail: Option<String>,
}

impl SessionReport {
    /// A text summary with em dashes for metrics that are not available.
    pub fn summary_text(&self) -> String {
        let frames = self
            .frame_count
            .map(|count| count.to_string())
            .unwrap_or_else(|| "—".to_owned());

        let duration = self
            .duration
            .map(|duration| format!("{:.1}", duration.as_secs_f64()))
            .unwrap_or_else(|| "—".to_owned());

        let average_fps = self
            .frame_metrics
            .as_ref()
            .and_then(|metrics| metrics.average_fps)
            .map(|value| format!("{value:.1}"))
            .unwrap_or_else(|| "—".to_owned());

        let one_percent_low_fps = self
            .frame_metrics
            .as_ref()
            .and_then(|metrics| metrics.one_percent_low_fps)
            .map(|value| format!("{value:.1}"))
            .unwrap_or_else(|| "—".to_owned());

        let detail = self
            .detail
            .as_ref()
            .map(|detail| format!(" · {detail}"))
            .unwrap_or_default();

        format!(
            "{} · PID {} · {frames} displayed frames · {duration} s \
             · average FPS {average_fps} · 1% low {one_percent_low_fps}{detail}",
            self.status.label(),
            self.process.pid()
        )
    }
}

#[derive(Debug)]
pub struct PerformanceSession {
    session_id: u64,
    process: ProcessIdentity,
    requested_at: SystemTime,
    started_at: SystemTime,
    started_monotonic: Instant,
    ended_at: Option<SystemTime>,
    duration: Option<Duration>,
    status: SessionStatus,
    detail: Option<String>,
    frame_times_ns: Vec<u64>,
    utilization_samples: Vec<UtilizationSample>,
    invalid_frame_events: u64,
    limits: CaptureLimits,
}

impl PerformanceSession {
    pub const fn is_capturing(&self) -> bool {
        matches!(self.status, SessionStatus::Capturing)
    }

    pub const fn status(&self) -> SessionStatus {
        self.status
    }

    /// Record a verified displayed-frame event associated with the target PID.
    /// Wrong-process and non-monotonic events are rejected and counted; they
    /// do not become metric samples.
    pub fn record_frame(&mut self, event: FrameEvent) -> Result<(), SessionError> {
        if !self.is_capturing() {
            return Err(SessionError::NotCapturing);
        }

        if event.process_id() != self.process.pid() {
            self.invalid_frame_events = self.invalid_frame_events.saturating_add(1);
            return Err(SessionError::ProcessMismatch {
                expected_pid: self.process.pid(),
                observed_pid: event.process_id(),
            });
        }

        if let Some(previous_ns) = self.frame_times_ns.last().copied()
            && event.display_time_ns() <= previous_ns
        {
            self.invalid_frame_events = self.invalid_frame_events.saturating_add(1);
            return Err(SessionError::NonMonotonicFrameTimestamp {
                previous_ns,
                observed_ns: event.display_time_ns(),
            });
        }

        if self.frame_times_ns.len() >= self.limits.max_frame_events {
            let limit = self.limits.max_frame_events;
            self.mark_terminal(
                SessionStatus::Failed,
                Some(format!("frame event limit of {limit} reached")),
            );
            return Err(SessionError::FrameLimitExceeded { limit });
        }

        if self.frame_times_ns.try_reserve(1).is_err() {
            self.mark_terminal(
                SessionStatus::Failed,
                Some("frame buffer allocation failed".to_owned()),
            );
            return Err(SessionError::AllocationFailed);
        }

        self.frame_times_ns.push(event.display_time_ns());
        Ok(())
    }

    /// Add already time-aligned CPU/GPU utilization. The adapter must use the
    /// same session-relative monotonic clock as `FrameEvent`.
    pub fn record_utilization(
        &mut self,
        sample: UtilizationSample,
    ) -> Result<(), SessionError> {
        if !self.is_capturing() {
            return Err(SessionError::NotCapturing);
        }

        if sample.cpu_percent.is_none() && sample.gpu_percent.is_none() {
            return Err(SessionError::EmptyUtilizationSample);
        }
        validate_percent("CPU utilization", sample.cpu_percent)?;
        validate_percent("GPU utilization", sample.gpu_percent)?;

        if let Some(previous) = self.utilization_samples.last()
            && sample.at_ns <= previous.at_ns
        {
            return Err(SessionError::NonMonotonicTelemetryTimestamp {
                previous_ns: previous.at_ns,
                observed_ns: sample.at_ns,
            });
        }

        if self.utilization_samples.len() >= self.limits.max_telemetry_samples {
            return Err(SessionError::TelemetryLimitExceeded {
                limit: self.limits.max_telemetry_samples,
            });
        }

        if self.utilization_samples.try_reserve(1).is_err() {
            return Err(SessionError::AllocationFailed);
        }

        self.utilization_samples.push(sample);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<SessionReport, SessionError> {
        self.finish(SessionStatus::Stopped, None)
    }

    pub fn cancel(&mut self) -> Result<SessionReport, SessionError> {
        self.finish(SessionStatus::Cancelled, None)
    }

    /// Called when the Gaming/process monitor reports that this exact target
    /// process instance has exited. This module does not poll or manipulate it.
    pub fn process_exited(&mut self) -> Result<SessionReport, SessionError> {
        self.finish(SessionStatus::ProcessExited, None)
    }

    pub fn fail(
        &mut self,
        detail: impl Into<String>,
    ) -> Result<SessionReport, SessionError> {
        self.finish(SessionStatus::Failed, Some(detail.into()))
    }

    /// Snapshot current or final session metrics. No frames means `None` FPS
    /// metrics, not a fabricated zero.
    pub fn report(&self) -> Result<SessionReport, SessionError> {
        let duration = match self.duration {
            Some(duration) => Some(duration),
            None => Some(self.started_monotonic.elapsed()),
        };

        let frame_metrics = calculate_frame_metrics(&self.frame_times_ns)?;
        let correlations = calculate_correlations(
            &self.frame_times_ns,
            &self.utilization_samples,
        );

        Ok(SessionReport {
            session_id: self.session_id,
            process: self.process.clone(),
            status: self.status,
            requested_at: self.requested_at,
            started_at: Some(self.started_at),
            ended_at: self.ended_at,
            duration,
            frame_count: Some(self.frame_times_ns.len() as u64),
            frame_metrics: Some(frame_metrics),
            correlations: Some(correlations),
            invalid_frame_events: self.invalid_frame_events,
            detail: self.detail.clone(),
        })
    }

    fn finish(
        &mut self,
        status: SessionStatus,
        detail: Option<String>,
    ) -> Result<SessionReport, SessionError> {
        if !self.is_capturing() {
            return Err(SessionError::NotCapturing);
        }

        self.mark_terminal(status, detail);
        self.report()
    }

    fn mark_terminal(&mut self, status: SessionStatus, detail: Option<String>) {
        if self.is_capturing() {
            self.status = status;
            self.ended_at = Some(SystemTime::now());
            self.duration = Some(self.started_monotonic.elapsed());
            self.detail = detail;
        }
    }

    fn append_detail(&mut self, note: String) {
        self.detail = Some(match self.detail.take() {
            Some(existing) => format!("{existing}; {note}"),
            None => note,
        });
    }
}

/// Stop the capture source and finalize the session. The source stop operation
/// must not stop or modify the game process.
pub fn finish_capture(
    source: &mut dyn CaptureSource,
    session: &mut PerformanceSession,
    reason: FinishReason,
) -> Result<SessionReport, SessionError> {
    let stop_error = source.stop().err();

    if !session.is_capturing() {
        if let Some(error) = stop_error {
            session.append_detail(format!("capture source stop failed: {error}"));
        }
        return session.report();
    }

    if let Some(stop_error) = stop_error {
        return session.fail(format!("capture source stop failed: {stop_error}"));
    }

    match reason {
        FinishReason::UserStopped => session.stop(),
        FinishReason::Cancelled => session.cancel(),
        FinishReason::ProcessExited => session.process_exited(),
    }
}

fn not_started_report(
    session_id: u64,
    process: ProcessIdentity,
    requested_at: SystemTime,
    status: SessionStatus,
    detail: String,
) -> SessionReport {
    SessionReport {
        session_id,
        process,
        status,
        requested_at,
        started_at: None,
        ended_at: None,
        duration: None,
        frame_count: None,
        frame_metrics: None,
        correlations: None,
        invalid_frame_events: 0,
        detail: Some(detail),
    }
}

fn calculate_frame_metrics(
    frame_times_ns: &[u64],
) -> Result<FrameMetrics, SessionError> {
    let captured_frame_count = frame_times_ns.len() as u64;
    let interval_count = frame_times_ns.len().saturating_sub(1);

    if interval_count == 0 {
        return Ok(FrameMetrics {
            captured_frame_count,
            interval_count: 0,
            last_interval_fps: None,
            average_fps: None,
            last_frametime_ms: None,
            mean_frametime_ms: None,
            one_percent_low_fps: None,
            frametime_distribution: None,
        });
    }

    let mut intervals_ns = Vec::new();
    intervals_ns
        .try_reserve_exact(interval_count)
        .map_err(|_| SessionError::AllocationFailed)?;

    let mut total_ns: u128 = 0;
    for pair in frame_times_ns.windows(2) {
        // record_frame enforces strictly increasing timestamps.
        let interval_ns = pair[1] - pair[0];
        intervals_ns.push(interval_ns);
        total_ns += u128::from(interval_ns);
    }

    let last_interval_ns = *intervals_ns
        .last()
        .expect("at least one interval when interval_count is nonzero");

    intervals_ns.sort_unstable();

    let mean_interval_ns = total_ns as f64 / interval_count as f64;
    let mean_frametime_ms =
        mean_interval_ns / NANOS_PER_MILLISECOND_F64;
    let average_fps =
        interval_count as f64 * NANOS_PER_SECOND_F64 / total_ns as f64;

    // 1% low = inverse of the arithmetic mean of the slowest
    // ceil(interval_count / 100) frame intervals.
    let slowest_count = interval_count.div_ceil(100).max(1);
    let slowest_total_ns: u128 = intervals_ns[interval_count - slowest_count..]
        .iter()
        .map(|interval| u128::from(*interval))
        .sum();
    let slowest_mean_ns = slowest_total_ns as f64 / slowest_count as f64;
    let one_percent_low_fps = NANOS_PER_SECOND_F64 / slowest_mean_ns;

    let distribution = FrameTimeDistribution {
        interval_count: interval_count as u64,
        min_ms: nanos_to_ms(intervals_ns[0]),
        p50_ms: nanos_to_ms(nearest_rank(intervals_ns.as_slice(), 50)),
        p90_ms: nanos_to_ms(nearest_rank(intervals_ns.as_slice(), 90)),
        p95_ms: nanos_to_ms(nearest_rank(intervals_ns.as_slice(), 95)),
        p99_ms: nanos_to_ms(nearest_rank(intervals_ns.as_slice(), 99)),
        max_ms: nanos_to_ms(intervals_ns[interval_count - 1]),
    };

    Ok(FrameMetrics {
        captured_frame_count,
        interval_count: interval_count as u64,
        last_interval_fps: Some(
            NANOS_PER_SECOND_F64 / last_interval_ns as f64,
        ),
        average_fps: Some(average_fps),
        last_frametime_ms: Some(nanos_to_ms(last_interval_ns)),
        mean_frametime_ms: Some(mean_frametime_ms),
        one_percent_low_fps: Some(one_percent_low_fps),
        frametime_distribution: Some(distribution),
    })
}

/// Nearest-rank percentile: sort ascending, select rank `ceil(p * n)`
/// (one-based), then use index `rank - 1`.
fn nearest_rank(sorted_ns: &[u64], percentile: usize) -> u64 {
    debug_assert!(!sorted_ns.is_empty());
    debug_assert!((1..=100).contains(&percentile));

    let rank = (sorted_ns.len() * percentile).div_ceil(100).max(1);
    sorted_ns[rank - 1]
}

fn nanos_to_ms(nanoseconds: u64) -> f64 {
    nanoseconds as f64 / NANOS_PER_MILLISECOND_F64
}

fn calculate_correlations(
    frame_times_ns: &[u64],
    samples: &[UtilizationSample],
) -> CpuGpuCorrelation {
    let mut cpu = OnlinePearson::default();
    let mut gpu = OnlinePearson::default();

    for sample in samples {
        let Some(fps) = trailing_one_second_fps(frame_times_ns, sample.at_ns) else {
            continue;
        };

        if let Some(cpu_percent) = sample.cpu_percent {
            cpu.push(cpu_percent, fps);
        }
        if let Some(gpu_percent) = sample.gpu_percent {
            gpu.push(gpu_percent, fps);
        }
    }

    CpuGpuCorrelation {
        cpu_utilization_vs_fps: CorrelationMetric {
            paired_samples: cpu.count,
            pearson_r: cpu.coefficient(),
        },
        gpu_utilization_vs_fps: CorrelationMetric {
            paired_samples: gpu.count,
            pearson_r: gpu.coefficient(),
        },
    }
}

/// The sample's FPS is the number of displayed frame events in the complete
/// trailing one-second window `(at_ns - 1s, at_ns]`. Samples before a full
/// second of session time are not paired.
fn trailing_one_second_fps(frame_times_ns: &[u64], at_ns: u64) -> Option<f64> {
    if at_ns < CORRELATION_WINDOW_NS {
        return None;
    }

    let window_start = at_ns - CORRELATION_WINDOW_NS;
    let first = frame_times_ns.partition_point(|time| *time <= window_start);
    let end = frame_times_ns.partition_point(|time| *time <= at_ns);

    Some(end.saturating_sub(first) as f64)
}

#[derive(Default)]
struct OnlinePearson {
    count: usize,
    mean_x: f64,
    mean_y: f64,
    m2_x: f64,
    m2_y: f64,
    co_moment: f64,
}

impl OnlinePearson {
    fn push(&mut self, x: f64, y: f64) {
        self.count += 1;
        let count = self.count as f64;

        let delta_x = x - self.mean_x;
        let delta_y = y - self.mean_y;

        self.mean_x += delta_x / count;
        self.mean_y += delta_y / count;

        self.m2_x += delta_x * (x - self.mean_x);
        self.m2_y += delta_y * (y - self.mean_y);
        self.co_moment += delta_x * (y - self.mean_y);
    }

    fn coefficient(&self) -> Option<f64> {
        if self.count < 2 || self.m2_x <= 0.0 || self.m2_y <= 0.0 {
            return None;
        }

        let denominator = (self.m2_x * self.m2_y).sqrt();
        if !denominator.is_finite() || denominator <= 0.0 {
            return None;
        }

        let coefficient = self.co_moment / denominator;
        coefficient
            .is_finite()
            .then(|| coefficient.clamp(-1.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn process(pid: u32) -> ProcessIdentity {
        ProcessIdentity::new(pid, UNIX_EPOCH).expect("valid test process")
    }

    fn frame(pid: u32, display_time_ns: u64) -> FrameEvent {
        FrameEvent::new(pid, display_time_ns).expect("valid test frame event")
    }

    #[derive(Debug)]
    struct FakeSource {
        availability: SourceAvailability,
        start_error: Option<SourceError>,
        stop_error: Option<SourceError>,
        started: bool,
        stopped: bool,
    }

    impl FakeSource {
        fn available() -> Self {
            Self {
                availability: SourceAvailability::Available,
                start_error: None,
                stop_error: None,
                started: false,
                stopped: false,
            }
        }
    }

    impl CaptureSource for FakeSource {
        fn availability(&self) -> SourceAvailability {
            self.availability.clone()
        }

        fn start(&mut self, _target: &ProcessIdentity) -> Result<(), SourceError> {
            self.started = true;
            match self.start_error.take() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }

        fn next_event(
            &mut self,
            _wait: Duration,
        ) -> Result<Option<FrameEvent>, SourceError> {
            Ok(None)
        }

        fn stop(&mut self) -> Result<(), SourceError> {
            self.stopped = true;
            match self.stop_error.take() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }
    }

    fn start_test_session(
        source: &mut FakeSource,
        limits: CaptureLimits,
    ) -> PerformanceSession {
        match begin_capture_with_limits(source, 1, process(4242), limits) {
            CaptureStartResult::Started(session) => session,
            CaptureStartResult::Unsupported(report) => {
                panic!("unexpected Unsupported: {}", report.summary_text())
            }
            CaptureStartResult::Failed(report) => {
                panic!("unexpected Failed: {}", report.summary_text())
            }
        }
    }

    #[test]
    fn normalized_frame_event_parser_accepts_only_its_internal_record_format() {
        let parsed = parse_normalized_frame_event("titan-frame-v1,4242,123456")
            .expect("valid TITAN normalized event");
        assert_eq!(parsed.process_id(), 4242);
        assert_eq!(parsed.display_time_ns(), 123456);

        assert_eq!(
            parse_normalized_frame_event("vendor-format,4242,123456"),
            Err(FrameEventParseError::WrongVersion)
        );
        assert_eq!(
            parse_normalized_frame_event("titan-frame-v1,0,123456"),
            Err(FrameEventParseError::InvalidPid)
        );
        assert_eq!(
            parse_normalized_frame_event("titan-frame-v1,4242,not-a-time"),
            Err(FrameEventParseError::InvalidTimestamp)
        );
        assert_eq!(
            parse_normalized_frame_event("titan-frame-v1,4242,123456,extra"),
            Err(FrameEventParseError::WrongFieldCount)
        );
    }

    #[test]
    fn unverified_presentmon_is_explicitly_unsupported_and_has_no_metrics() {
        let mut source = UnverifiedPresentMonSource;
        let outcome = begin_capture(&mut source, 8, process(4242));

        let CaptureStartResult::Unsupported(report) = outcome else {
            panic!("unverified PresentMon source must not start");
        };

        assert_eq!(report.status, SessionStatus::Unsupported);
        assert_eq!(report.frame_count, None);
        assert_eq!(report.frame_metrics, None);
        assert_eq!(report.correlations, None);
        assert!(report.summary_text().contains("— displayed frames"));
    }

    #[test]
    fn start_failure_is_reported_and_source_cleanup_is_attempted() {
        let mut source = FakeSource::available();
        source.start_error = Some(SourceError::Failed("synthetic start failure".into()));

        let outcome = begin_capture(&mut source, 9, process(4242));
        let CaptureStartResult::Failed(report) = outcome else {
            panic!("start failure must be reported");
        };

        assert_eq!(report.status, SessionStatus::Failed);
        assert_eq!(report.frame_count, None);
        assert!(report.detail.as_deref().unwrap().contains("synthetic start failure"));
        assert!(source.stopped);
    }

    #[test]
    fn wrong_process_and_non_monotonic_frame_events_are_rejected() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());

        session.record_frame(frame(4242, 100)).expect("first frame");

        assert!(matches!(
            session.record_frame(frame(9999, 200)),
            Err(SessionError::ProcessMismatch { .. })
        ));
        assert!(matches!(
            session.record_frame(frame(4242, 100)),
            Err(SessionError::NonMonotonicFrameTimestamp { .. })
        ));

        let report = session.report().expect("session report");
        assert_eq!(report.frame_count, Some(1));
        assert_eq!(report.invalid_frame_events, 2);
    }

    #[test]
    fn fps_and_mean_frametime_use_real_frame_intervals() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());

        session.record_frame(frame(4242, 0)).expect("frame 1");
        session
            .record_frame(frame(4242, 10_000_000))
            .expect("frame 2");
        session
            .record_frame(frame(4242, 20_000_000))
            .expect("frame 3");

        let report = session.report().expect("session report");
        let metrics = report.frame_metrics.expect("capture has frame metrics");

        assert_eq!(metrics.captured_frame_count, 3);
        assert_eq!(metrics.interval_count, 2);
        assert_eq!(metrics.last_interval_fps, Some(100.0));
        assert_eq!(metrics.average_fps, Some(100.0));
        assert_eq!(metrics.mean_frametime_ms, Some(10.0));
        assert_eq!(metrics.last_frametime_ms, Some(10.0));
    }

    #[test]
    fn frametime_percentiles_use_nearest_rank() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());

        let mut timestamp = 0;
        session.record_frame(frame(4242, timestamp)).expect("first frame");
        for interval_ms in [10_u64, 20, 30, 40] {
            timestamp += interval_ms * 1_000_000;
            session
                .record_frame(frame(4242, timestamp))
                .expect("next frame");
        }

        let report = session.report().expect("session report");
        let distribution = report
            .frame_metrics
            .expect("frame metrics")
            .frametime_distribution
            .expect("distribution");

        assert_eq!(distribution.interval_count, 4);
        assert_eq!(distribution.min_ms, 10.0);
        assert_eq!(distribution.p50_ms, 20.0);
        assert_eq!(distribution.p90_ms, 40.0);
        assert_eq!(distribution.p95_ms, 40.0);
        assert_eq!(distribution.p99_ms, 40.0);
        assert_eq!(distribution.max_ms, 40.0);
    }

    #[test]
    fn one_percent_low_is_inverse_of_mean_slowest_ceil_one_percent_intervals() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());

        let mut timestamp = 0;
        session.record_frame(frame(4242, timestamp)).expect("first frame");

        // 100 intervals at 10 ms, then one interval at 100 ms.
        for _ in 0..100 {
            timestamp += 10_000_000;
            session
                .record_frame(frame(4242, timestamp))
                .expect("10 ms interval");
        }
        timestamp += 100_000_000;
        session
            .record_frame(frame(4242, timestamp))
            .expect("100 ms interval");

        let report = session.report().expect("session report");
        let metrics = report.frame_metrics.expect("frame metrics");

        // ceil(101 / 100) = 2; mean of 100 ms and 10 ms is 55 ms.
        let expected = 1_000_000_000.0 / 55_000_000.0;
        let actual = metrics.one_percent_low_fps.expect("1% low");
        assert!((actual - expected).abs() < 1e-12);
    }

    #[test]
    fn empty_capture_has_no_fps_or_frametime_values() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());

        let report = finish_capture(
            &mut source,
            &mut session,
            FinishReason::UserStopped,
        )
        .expect("stop empty capture");

        assert_eq!(report.status, SessionStatus::Stopped);
        assert_eq!(report.frame_count, Some(0));
        assert!(report.started_at.is_some());
        assert!(report.ended_at.is_some());
        assert!(report.duration.is_some());

        let metrics = report.frame_metrics.expect("capture metrics");
        assert_eq!(metrics.captured_frame_count, 0);
        assert_eq!(metrics.last_interval_fps, None);
        assert_eq!(metrics.average_fps, None);
        assert_eq!(metrics.one_percent_low_fps, None);
        assert_eq!(metrics.frametime_distribution, None);
    }

    #[test]
    fn process_exit_finalizes_session_without_touching_the_process() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());
        session.record_frame(frame(4242, 0)).expect("frame");

        let report = finish_capture(
            &mut source,
            &mut session,
            FinishReason::ProcessExited,
        )
        .expect("process exit finalizes capture");

        assert!(source.stopped);
        assert_eq!(report.status, SessionStatus::ProcessExited);
        assert_eq!(report.frame_count, Some(1));
        assert!(report.ended_at.is_some());
        assert!(matches!(
            session.record_frame(frame(4242, 10)),
            Err(SessionError::NotCapturing)
        ));
    }

    #[test]
    fn cancellation_stops_source_and_marks_session_cancelled() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());

        let report = finish_capture(
            &mut source,
            &mut session,
            FinishReason::Cancelled,
        )
        .expect("cancel capture");

        assert!(source.stopped);
        assert_eq!(report.status, SessionStatus::Cancelled);
        assert_eq!(report.frame_count, Some(0));
    }

    #[test]
    fn frame_limit_fails_instead_of_silently_dropping_events() {
        let mut source = FakeSource::available();
        let limits = CaptureLimits {
            max_frame_events: 1,
            max_telemetry_samples: 10,
        };
        let mut session = start_test_session(&mut source, limits);

        session.record_frame(frame(4242, 0)).expect("first frame");
        assert_eq!(
            session.record_frame(frame(4242, 10)),
            Err(SessionError::FrameLimitExceeded { limit: 1 })
        );

        let report = finish_capture(
            &mut source,
            &mut session,
            FinishReason::UserStopped,
        )
        .expect("stop failed session");

        assert!(source.stopped);
        assert_eq!(report.status, SessionStatus::Failed);
        assert_eq!(report.frame_count, Some(1));
    }

    #[test]
    fn cpu_gpu_correlation_uses_aligned_one_second_fps_windows() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());

        session.record_frame(frame(4242, 0)).expect("initial frame");

        // Each full second contains a known number of displayed-frame events.
        for (frames_per_second, interval_ns) in [
            (100_u64, 10_000_000_u64),
            (80, 12_500_000),
            (50, 20_000_000),
            (40, 25_000_000),
            (20, 50_000_000),
        ] {
            for _ in 0..frames_per_second {
                let next = session
                    .frame_times_ns
                    .last()
                    .copied()
                    .expect("initial frame")
                    + interval_ns;
                session
                    .record_frame(frame(4242, next))
                    .expect("synthetic test frame");
            }
        }

        let mut at_ns = 0;
        for fps in [100.0, 80.0, 50.0, 40.0, 20.0] {
            at_ns += NANOS_PER_SECOND;
            let cpu = 100.0 - fps;
            let gpu = fps / 2.0;
            let sample =
                UtilizationSample::new(at_ns, Some(cpu), Some(gpu))
                    .expect("valid synthetic utilization");
            session
                .record_utilization(sample)
                .expect("aligned telemetry sample");
        }

        let report = session.report().expect("session report");
        let correlation = report.correlations.expect("correlation report");

        assert_eq!(
            correlation.cpu_utilization_vs_fps.paired_samples,
            5
        );
        assert_eq!(
            correlation.gpu_utilization_vs_fps.paired_samples,
            5
        );
        assert!(
            (correlation
                .cpu_utilization_vs_fps
                .pearson_r
                .expect("CPU correlation")
                + 1.0)
                .abs()
                < 1e-12
        );
        assert!(
            (correlation
                .gpu_utilization_vs_fps
                .pearson_r
                .expect("GPU correlation")
                - 1.0)
                .abs()
                < 1e-12
        );
    }

    #[test]
    fn correlation_is_unavailable_without_aligned_samples() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());
        session.record_frame(frame(4242, 0)).expect("frame");

        let report = session.report().expect("session report");
        let correlation = report.correlations.expect("correlation report");

        assert_eq!(
            correlation.cpu_utilization_vs_fps.pearson_r,
            None
        );
        assert_eq!(
            correlation.gpu_utilization_vs_fps.pearson_r,
            None
        );
    }

    #[test]
    fn large_capture_is_processed_with_bounded_linear_storage_and_sorting() {
        let mut source = FakeSource::available();
        let mut session = start_test_session(&mut source, CaptureLimits::default());

        const FRAME_COUNT: usize = 100_000;
        const INTERVAL_NS: u64 = 16_666_667;

        for index in 0..FRAME_COUNT {
            let timestamp = index as u64 * INTERVAL_NS;
            session
                .record_frame(frame(4242, timestamp))
                .expect("large synthetic test capture");
        }

        let report = session.report().expect("large session report");
        let metrics = report.frame_metrics.expect("large frame metrics");

        assert_eq!(report.frame_count, Some(FRAME_COUNT as u64));
        assert_eq!(metrics.interval_count, (FRAME_COUNT - 1) as u64);
        assert!(
            (metrics.average_fps.expect("average FPS") - 59.999_998_8).abs()
                < 1e-5
        );
        assert!(metrics.frametime_distribution.is_some());
    }
}
