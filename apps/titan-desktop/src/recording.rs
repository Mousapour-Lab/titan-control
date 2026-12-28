//! TITAN Control — Windows Screen Recording Engine.
//!
//! # Capture API Evaluation
//!
//! 1. **FFmpeg `ddagrab` (DXGI Desktop Duplication filter, FFmpeg >= 6.0):**
//!    Primary backend for `PrimaryDisplay`, `DisplayIndex`, and `Region`.
//!    Provides hardware-accelerated desktop duplication with low overhead.
//!    Uses `hwdownload,format=bgra` before scaling/encoding so it remains
//!    compatible across hybrid-GPU (Optimus) laptops and both NVENC and
//!    software encoders.
//! 2. **FFmpeg `gdigrab` demuxer:**
//!    Automatic fallback when `ddagrab` is unavailable or unsupported (e.g.
//!    older FFmpeg builds, RDP sessions, or `WindowTitle` capture).
//! 3. **Windows Graphics Capture (`Windows.Graphics.Capture`):**
//!    Evaluated as a future Phase-2 native backend (`WgcPipe`) for occluded
//!    window capture and Win11 border control; avoided in Phase 1 to keep
//!    dependencies minimal and zero-unsafe while external FFmpeg handles both
//!    capture and encoding.
//!
//! # Licensing & Redistribution Posture
//!
//! TITAN Control does **not** bundle or auto-download `ffmpeg` / `ffprobe`.
//! Binaries are discovered at runtime from an explicit user path,
//! `TITAN_FFMPEG_PATH`, or `PATH`. This avoids GPL/LGPL redistribution
//! obligations on `UNLICENSED` TITAN builds and supports both GPL (`libx264`)
//! and LGPL (`h264_nvenc`, `h264_mf`, `libopenh264`) user installations.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracing::{debug, info, warn};

const STDERR_RING_CAPACITY: usize = 200;
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_STARTUP_GRACE: Duration = Duration::from_millis(350);
const DEFAULT_STOP_TIMEOUT: Duration = Duration::from_secs(6);
const DROP_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
const DECODE_VALIDATION_WINDOW_SECS: u32 = 10;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

static SESSION_NONCE: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// Public domain types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureBackendKind {
    /// Prefer `ddagrab` for displays/regions and fall back to `gdigrab`.
    /// Always selects `gdigrab` for `CaptureTarget::WindowTitle`.
    Auto,
    Ddagrab,
    Gdigrab,
}

impl Default for CaptureBackendKind {
    fn default() -> Self {
        Self::Auto
    }
}

impl CaptureBackendKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (ddagrab -> gdigrab)",
            Self::Ddagrab => "DXGI Desktop Duplication (ddagrab)",
            Self::Gdigrab => "GDI Desktop/Window Grab (gdigrab)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureTarget {
    PrimaryDisplay,
    DisplayIndex(u32),
    Region {
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    },
    WindowTitle(String),
}

impl Default for CaptureTarget {
    fn default() -> Self {
        Self::PrimaryDisplay
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Resolution {
    Native,
    R1280x720,
    R1920x1080,
    R2560x1440,
    Custom { width: u32, height: u32 },
}

impl Default for Resolution {
    fn default() -> Self {
        Self::Native
    }
}

impl Resolution {
    pub fn dimensions(self) -> Option<(u32, u32)> {
        match self {
            Self::Native => None,
            Self::R1280x720 => Some((1280, 720)),
            Self::R1920x1080 => Some((1920, 1080)),
            Self::R2560x1440 => Some((2560, 1440)),
            Self::Custom { width, height } => Some((width, height)),
        }
    }

    pub fn display_label(self) -> String {
        match self {
            Self::Native => "Native".to_owned(),
            Self::R1280x720 => "1280x720".to_owned(),
            Self::R1920x1080 => "1920x1080".to_owned(),
            Self::R2560x1440 => "2560x1440".to_owned(),
            Self::Custom { width, height } => format!("{width}x{height}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrameRate {
    Fps30,
    Fps60,
    Custom(u32),
}

impl Default for FrameRate {
    fn default() -> Self {
        Self::Fps60
    }
}

impl FrameRate {
    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Fps30 => 30,
            Self::Fps60 => 60,
            Self::Custom(fps) => fps,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QualityPreset {
    Low,
    Medium,
    High,
    NearLossless,
}

impl Default for QualityPreset {
    fn default() -> Self {
        Self::High
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    /// Picks the best runtime-verified encoder:
    /// `h264_nvenc` -> `libx264` -> `h264_mf` -> `libopenh264`.
    Auto,
    H264Nvenc,
    HevcNvenc,
    LibX264,
    H264MediaFoundation,
    LibOpenH264,
}

impl Default for VideoCodec {
    fn default() -> Self {
        Self::Auto
    }
}

impl VideoCodec {
    pub const fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::H264Nvenc => "h264_nvenc",
            Self::HevcNvenc => "hevc_nvenc",
            Self::LibX264 => "libx264",
            Self::H264MediaFoundation => "h264_mf",
            Self::LibOpenH264 => "libopenh264",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::H264Nvenc => "NVIDIA NVENC H.264",
            Self::HevcNvenc => "NVIDIA NVENC HEVC",
            Self::LibX264 => "x264 (CPU)",
            Self::H264MediaFoundation => "Media Foundation H.264",
            Self::LibOpenH264 => "OpenH264 (CPU)",
        }
    }

    pub const fn is_nvenc(self) -> bool {
        matches!(self, Self::H264Nvenc | Self::HevcNvenc)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContainerFormat {
    Mp4,
    Mkv,
}

impl Default for ContainerFormat {
    fn default() -> Self {
        Self::Mp4
    }
}

impl ContainerFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
        }
    }

    pub const fn ffmpeg_muxer(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "matroska",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingConfig {
    pub output_dir: PathBuf,
    pub target: CaptureTarget,
    pub backend: CaptureBackendKind,
    pub resolution: Resolution,
    pub frame_rate: FrameRate,
    pub quality: QualityPreset,
    pub codec: VideoCodec,
    pub container: ContainerFormat,
    /// When `codec` is an explicit choice (e.g. `H264Nvenc`), allow fallback
    /// to another verified encoder if unavailable at runtime.
    pub allow_encoder_fallback: bool,
    /// Whether to draw the mouse cursor if supported by the backend.
    pub capture_cursor: bool,
    /// Optional explicit binary overrides; otherwise PATH / env is searched.
    pub ffmpeg_path_override: Option<PathBuf>,
    pub ffprobe_path_override: Option<PathBuf>,
    /// Internal timing controls (kept default in production; shortened in CI tests).
    #[serde(skip)]
    pub startup_grace_period: Duration,
    #[serde(skip)]
    pub stop_timeout: Duration,
}

impl RecordingConfig {
    pub fn with_output_dir(output_dir: impl Into<PathBuf>) -> Self {
        Self {
            output_dir: output_dir.into(),
            target: CaptureTarget::default(),
            backend: CaptureBackendKind::default(),
            resolution: Resolution::default(),
            frame_rate: FrameRate::default(),
            quality: QualityPreset::default(),
            codec: VideoCodec::default(),
            container: ContainerFormat::default(),
            allow_encoder_fallback: true,
            capture_cursor: true,
            ffmpeg_path_override: None,
            ffprobe_path_override: None,
            startup_grace_period: DEFAULT_STARTUP_GRACE,
            stop_timeout: DEFAULT_STOP_TIMEOUT,
        }
    }

    pub fn validate(&self) -> Result<(), RecordingError> {
        let fps = self.frame_rate.as_u32();
        if !(1..=240).contains(&fps) {
            return Err(RecordingError::InvalidConfiguration(format!(
                "frame rate {fps} is outside the supported range 1..=240"
            )));
        }
        if let Some((w, h)) = self.resolution.dimensions() {
            if w < 64 || h < 64 || w > 7680 || h > 4320 {
                return Err(RecordingError::InvalidConfiguration(format!(
                    "resolution {w}x{h} must be within 64x64..=7680x4320"
                )));
            }
            if w % 2 != 0 || h % 2 != 0 {
                return Err(RecordingError::InvalidConfiguration(format!(
                    "resolution {w}x{h} must use even width and height for YUV420p video"
                )));
            }
        }
        match &self.target {
            CaptureTarget::Region { width, height, .. } => {
                if *width < 64 || *height < 64 || width % 2 != 0 || height % 2 != 0 {
                    return Err(RecordingError::InvalidConfiguration(format!(
                        "capture region {width}x{height} must be >= 64x64 and have even dimensions"
                    )));
                }
            }
            CaptureTarget::WindowTitle(title) => {
                if title.trim().is_empty() {
                    return Err(RecordingError::InvalidConfiguration(
                        "window title capture target must not be empty".to_owned(),
                    ));
                }
            }
            CaptureTarget::PrimaryDisplay | CaptureTarget::DisplayIndex(_) => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FfmpegBinaries {
    pub ffmpeg: PathBuf,
    pub ffprobe: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncoderStatus {
    Unprobed,
    Ready {
        selected_codec: VideoCodec,
        nvenc_available: bool,
        note: String,
    },
    MissingFfmpeg(String),
    UnsupportedEncoder(String),
    ProbeFailed(String),
}

impl EncoderStatus {
    pub fn summary(&self) -> String {
        match self {
            Self::Unprobed => "Not probed".to_owned(),
            Self::Ready {
                selected_codec,
                nvenc_available,
                note,
            } => {
                let nvenc = if *nvenc_available {
                    "NVENC verified"
                } else {
                    "NVENC unavailable"
                };
                if note.is_empty() {
                    format!("Ready · {} ({nvenc})", selected_codec.display_name())
                } else {
                    format!(
                        "Ready · {} ({nvenc}) · {note}",
                        selected_codec.display_name()
                    )
                }
            }
            Self::MissingFfmpeg(reason) => format!("Missing FFmpeg · {reason}"),
            Self::UnsupportedEncoder(reason) => format!("Unsupported encoder · {reason}"),
            Self::ProbeFailed(reason) => format!("Probe failed · {reason}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendCapabilities {
    pub binaries: FfmpegBinaries,
    pub ffmpeg_version: String,
    pub supports_ddagrab: bool,
    pub supports_gdigrab: bool,
    /// `true` only after an actual 1-frame runtime encode succeeded.
    pub nvenc_h264_verified: bool,
    pub nvenc_hevc_verified: bool,
    pub libx264_listed: bool,
    pub h264_mf_listed: bool,
    pub libopenh264_listed: bool,
}

impl BackendCapabilities {
    pub fn supports_codec(&self, codec: VideoCodec) -> bool {
        match codec {
            VideoCodec::Auto => self.resolve_auto_codec().is_some(),
            VideoCodec::H264Nvenc => self.nvenc_h264_verified,
            VideoCodec::HevcNvenc => self.nvenc_hevc_verified,
            VideoCodec::LibX264 => self.libx264_listed,
            VideoCodec::H264MediaFoundation => self.h264_mf_listed,
            VideoCodec::LibOpenH264 => self.libopenh264_listed,
        }
    }

    pub fn resolve_auto_codec(&self) -> Option<VideoCodec> {
        if self.nvenc_h264_verified {
            Some(VideoCodec::H264Nvenc)
        } else if self.libx264_listed {
            Some(VideoCodec::LibX264)
        } else if self.h264_mf_listed {
            Some(VideoCodec::H264MediaFoundation)
        } else if self.libopenh264_listed {
            Some(VideoCodec::LibOpenH264)
        } else {
            None
        }
    }

    pub fn resolve_codec(
        &self,
        requested: VideoCodec,
        allow_fallback: bool,
    ) -> Result<(VideoCodec, Option<String>), RecordingError> {
        if requested == VideoCodec::Auto {
            return self
                .resolve_auto_codec()
                .map(|c| (c, None))
                .ok_or_else(|| {
                    RecordingError::UnsupportedEncoder(
                        "no supported H.264/HEVC encoder found in FFmpeg (checked h264_nvenc, libx264, h264_mf, libopenh264)".to_owned(),
                    )
                });
        }
        if self.supports_codec(requested) {
            return Ok((requested, None));
        }
        if allow_fallback {
            if let Some(fallback) = self.resolve_auto_codec() {
                let note = format!(
                    "{} unavailable at runtime; using {}",
                    requested.ffmpeg_name(),
                    fallback.ffmpeg_name()
                );
                return Ok((fallback, Some(note)));
            }
        }
        Err(RecordingError::UnsupportedEncoder(format!(
            "requested encoder '{}' is not supported or failed runtime verification",
            requested.ffmpeg_name()
        )))
    }

    pub fn resolve_capture_backend(
        &self,
        requested: CaptureBackendKind,
        target: &CaptureTarget,
    ) -> Result<CaptureBackendKind, RecordingError> {
        let is_window = matches!(target, CaptureTarget::WindowTitle(_));
        match requested {
            CaptureBackendKind::Auto => {
                if !is_window && self.supports_ddagrab {
                    Ok(CaptureBackendKind::Ddagrab)
                } else if self.supports_gdigrab {
                    Ok(CaptureBackendKind::Gdigrab)
                } else if !is_window {
                    Err(RecordingError::UnsupportedCaptureBackend(
                        "neither ddagrab nor gdigrab is available in this FFmpeg build".to_owned(),
                    ))
                } else {
                    Err(RecordingError::UnsupportedCaptureBackend(
                        "window capture requires gdigrab, which is not available in this FFmpeg build".to_owned(),
                    ))
                }
            }
            CaptureBackendKind::Ddagrab => {
                if is_window {
                    return Err(RecordingError::UnsupportedCaptureBackend(
                        "ddagrab captures monitors/regions only; choose Auto or Gdigrab for WindowTitle".to_owned(),
                    ));
                }
                if self.supports_ddagrab {
                    Ok(CaptureBackendKind::Ddagrab)
                } else {
                    Err(RecordingError::UnsupportedCaptureBackend(
                        "ddagrab filter is not present in this FFmpeg build (requires FFmpeg >= 6.0)".to_owned(),
                    ))
                }
            }
            CaptureBackendKind::Gdigrab => {
                if self.supports_gdigrab {
                    Ok(CaptureBackendKind::Gdigrab)
                } else {
                    Err(RecordingError::UnsupportedCaptureBackend(
                        "gdigrab input device is not present in this FFmpeg build".to_owned(),
                    ))
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PlaybackValidation {
    Verified {
        probed_duration_secs: f64,
        video_codec: String,
        width: u32,
        height: u32,
        frame_rate: String,
        decode_checked: bool,
    },
    /// Used only if `ffprobe` is absent; `ffmpeg -v error -i <file> -f null -` still ran.
    DecodeCheckedOnly,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordingArtifact {
    pub output_path: PathBuf,
    pub container: ContainerFormat,
    pub encoder_used: VideoCodec,
    pub capture_backend_used: CaptureBackendKind,
    pub active_duration: Duration,
    pub file_size_bytes: u64,
    pub segment_count: usize,
    pub validation: PlaybackValidation,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordingState {
    Idle,
    Recording {
        output_path: PathBuf,
        encoder_used: VideoCodec,
        capture_backend_used: CaptureBackendKind,
    },
    Paused {
        output_path: PathBuf,
        encoder_used: VideoCodec,
        capture_backend_used: CaptureBackendKind,
    },
    Completed(RecordingArtifact),
    Failed(RecordingError),
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordingProgress {
    pub state: RecordingState,
    pub encoder_status: EncoderStatus,
    pub active_duration: Duration,
    pub file_size_bytes: u64,
    pub pause_supported: bool,
    pub output_path: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordingError {
    InvalidConfiguration(String),
    InvalidOutputDirectory(String),
    MissingFfmpeg(String),
    UnsupportedEncoder(String),
    UnsupportedCaptureBackend(String),
    InvalidStateTransition {
        current: &'static str,
        requested: &'static str,
    },
    StartFailed {
        reason: String,
        stderr_tail: Vec<String>,
    },
    UnexpectedExit {
        exit_code: Option<i32>,
        stderr_tail: Vec<String>,
    },
    StopFailed {
        reason: String,
        stderr_tail: Vec<String>,
    },
    FinalizationFailed {
        reason: String,
        stderr_tail: Vec<String>,
    },
    OutputIntegrityFailed(String),
    Io(String),
}

impl fmt::Display for RecordingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfiguration(msg) => write!(f, "invalid recording configuration: {msg}"),
            Self::InvalidOutputDirectory(msg) => write!(f, "invalid output directory: {msg}"),
            Self::MissingFfmpeg(msg) => write!(f, "FFmpeg is unavailable: {msg}"),
            Self::UnsupportedEncoder(msg) => write!(f, "unsupported encoder: {msg}"),
            Self::UnsupportedCaptureBackend(msg) => write!(f, "unsupported capture backend: {msg}"),
            Self::InvalidStateTransition { current, requested } => {
                write!(f, "cannot {requested} while recording state is {current}")
            }
            Self::StartFailed {
                reason,
                stderr_tail,
            } => {
                write!(f, "failed to start recording: {reason}")?;
                if let Some(last) = stderr_tail.last() {
                    write!(f, " ({last})")?;
                }
                Ok(())
            }
            Self::UnexpectedExit {
                exit_code,
                stderr_tail,
            } => {
                write!(f, "FFmpeg exited unexpectedly (code: {exit_code:?})")?;
                if let Some(last) = stderr_tail.last() {
                    write!(f, " ({last})")?;
                }
                Ok(())
            }
            Self::StopFailed { reason, .. } => {
                write!(f, "failed to stop recording cleanly: {reason}")
            }
            Self::FinalizationFailed { reason, .. } => {
                write!(f, "failed to finalize recording container: {reason}")
            }
            Self::OutputIntegrityFailed(msg) => write!(f, "output integrity check failed: {msg}"),
            Self::Io(msg) => write!(f, "recording I/O error: {msg}"),
        }
    }
}

impl std::error::Error for RecordingError {}

// ---------------------------------------------------------------------------
// Process abstraction (for testable lifecycle without mocking state machine)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessExit {
    pub success: bool,
    pub code: Option<i32>,
}

impl From<ExitStatus> for ProcessExit {
    fn from(status: ExitStatus) -> Self {
        Self {
            success: status.success(),
            code: status.code(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedOutput {
    pub exit: ProcessExit,
    pub stdout: String,
    pub stderr: String,
}

pub trait ProcessHandle: Send {
    fn write_stdin(&mut self, data: &[u8]) -> io::Result<()>;
    fn close_stdin(&mut self);
    fn try_wait(&mut self) -> io::Result<Option<ProcessExit>>;
    fn kill(&mut self) -> io::Result<()>;
    fn wait(&mut self) -> io::Result<ProcessExit>;
    fn stderr_lines(&self) -> Vec<String>;
}

pub trait ProcessSpawner: Send + Sync {
    fn spawn_streaming(
        &self,
        program: &Path,
        args: &[String],
    ) -> io::Result<Box<dyn ProcessHandle>>;

    fn run_captured(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> io::Result<CapturedOutput>;
}

#[derive(Debug, Default)]
pub struct OsProcessSpawner;

struct OsProcessHandle {
    child: Child,
    stdin: Option<ChildStdin>,
    stderr_lines: Arc<Mutex<VecDeque<String>>>,
    stderr_thread: Option<JoinHandle<()>>,
}

impl ProcessHandle for OsProcessHandle {
    fn write_stdin(&mut self, data: &[u8]) -> io::Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "process stdin is already closed",
            ));
        };
        stdin.write_all(data)?;
        stdin.flush()
    }

    fn close_stdin(&mut self) {
        drop(self.stdin.take());
    }

    fn try_wait(&mut self) -> io::Result<Option<ProcessExit>> {
        self.child.try_wait().map(|opt| opt.map(ProcessExit::from))
    }

    fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }

    fn wait(&mut self) -> io::Result<ProcessExit> {
        let status = self.child.wait()?;
        if let Some(thread) = self.stderr_thread.take() {
            let _ = thread.join();
        }
        Ok(ProcessExit::from(status))
    }

    fn stderr_lines(&self) -> Vec<String> {
        self.stderr_lines
            .lock()
            .map(|guard| guard.iter().cloned().collect())
            .unwrap_or_default()
    }
}

impl Drop for OsProcessHandle {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(thread) = self.stderr_thread.take() {
            let _ = thread.join();
        }
    }
}

impl ProcessSpawner for OsProcessSpawner {
    fn spawn_streaming(
        &self,
        program: &Path,
        args: &[String],
    ) -> io::Result<Box<dyn ProcessHandle>> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take();
        let stderr = child.stderr.take();
        let ring = Arc::new(Mutex::new(VecDeque::with_capacity(STDERR_RING_CAPACITY)));
        let reader_ring = Arc::clone(&ring);
        let stderr_thread = stderr
            .map(|pipe| {
                thread::Builder::new()
                    .name("titan-ffmpeg-stderr".to_owned())
                    .spawn(move || {
                        let reader = BufReader::new(pipe);
                        for line in reader.lines().map_while(Result::ok) {
                            debug!(target: "ffmpeg", "{line}");
                            if let Ok(mut guard) = reader_ring.lock() {
                                if guard.len() >= STDERR_RING_CAPACITY {
                                    guard.pop_front();
                                }
                                guard.push_back(line);
                            }
                        }
                    })
                    .ok()
            })
            .flatten();

        Ok(Box::new(OsProcessHandle {
            child,
            stdin,
            stderr_lines: ring,
            stderr_thread,
        }))
    }

    fn run_captured(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> io::Result<CapturedOutput> {
        let mut cmd = Command::new(program);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn()?;
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let stdout_handle = thread::spawn(move || {
            let mut buf = String::new();
            if let Some(mut pipe) = stdout_pipe {
                use io::Read;
                let _ = pipe.read_to_string(&mut buf);
            }
            buf
        });
        let stderr_handle = thread::spawn(move || {
            let mut buf = String::new();
            if let Some(mut pipe) = stderr_pipe {
                use io::Read;
                let _ = pipe.read_to_string(&mut buf);
            }
            buf
        });

        let started = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if started.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "process '{}' timed out after {:?}",
                        program.display(),
                        timeout
                    ),
                ));
            }
            thread::sleep(Duration::from_millis(10));
        };

        let stdout = stdout_handle.join().unwrap_or_default();
        let stderr = stderr_handle.join().unwrap_or_default();
        Ok(CapturedOutput {
            exit: ProcessExit::from(status),
            stdout,
            stderr,
        })
    }
}

// ---------------------------------------------------------------------------
// Binary Discovery, Directory Validation & Capability Probing
// ---------------------------------------------------------------------------

pub fn discover_binaries(
    ffmpeg_override: Option<&Path>,
    ffprobe_override: Option<&Path>,
) -> Result<FfmpegBinaries, RecordingError> {
    let ffmpeg = resolve_executable(
        ffmpeg_override,
        "TITAN_FFMPEG_PATH",
        if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        },
    )
    .ok_or_else(|| {
        RecordingError::MissingFfmpeg(
            "could not locate ffmpeg executable via config override, TITAN_FFMPEG_PATH, or PATH"
                .to_owned(),
        )
    })?;

    let probe_name = if cfg!(windows) {
        "ffprobe.exe"
    } else {
        "ffprobe"
    };
    let ffprobe =
        resolve_executable(ffprobe_override, "TITAN_FFPROBE_PATH", probe_name).or_else(|| {
            // Often ffprobe sits right next to a user-provided ffmpeg.exe.
            ffmpeg
                .parent()
                .map(|dir| dir.join(probe_name))
                .filter(|path| path.is_file())
        });

    Ok(FfmpegBinaries { ffmpeg, ffprobe })
}

fn resolve_executable(explicit: Option<&Path>, env_var: &str, exe_name: &str) -> Option<PathBuf> {
    if let Some(path) = explicit {
        return path.is_file().then(|| path.to_path_buf());
    }
    if let Some(from_env) = std::env::var_os(env_var) {
        let p = PathBuf::from(from_env);
        if p.is_file() {
            return Some(p);
        }
        return None;
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn validate_output_directory(dir: &Path) -> Result<(), RecordingError> {
    if dir.as_os_str().is_empty() {
        return Err(RecordingError::InvalidOutputDirectory(
            "output directory path is empty".to_owned(),
        ));
    }
    if dir.exists() && !dir.is_dir() {
        return Err(RecordingError::InvalidOutputDirectory(format!(
            "'{}' exists and is not a directory",
            dir.display()
        )));
    }
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|err| {
            RecordingError::InvalidOutputDirectory(format!(
                "could not create directory '{}': {err}",
                dir.display()
            ))
        })?;
    }
    // Verify actual write permission via a transient probe file.
    let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
    let probe_file = dir.join(format!(
        ".titan_write_probe_{}_{nonce}.tmp",
        std::process::id()
    ));
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe_file)
        .map_err(|err| {
            RecordingError::InvalidOutputDirectory(format!(
                "output directory '{}' is not writable: {err}",
                dir.display()
            ))
        })?;
    let _ = fs::remove_file(&probe_file);
    Ok(())
}

pub fn probe_capabilities(
    binaries: &FfmpegBinaries,
    spawner: &dyn ProcessSpawner,
) -> Result<BackendCapabilities, RecordingError> {
    let version_out = spawner
        .run_captured(
            &binaries.ffmpeg,
            &["-hide_banner".to_owned(), "-version".to_owned()],
            PROBE_TIMEOUT,
        )
        .map_err(|err| {
            RecordingError::MissingFfmpeg(format!("failed to run ffmpeg -version: {err}"))
        })?;

    if !version_out.exit.success {
        return Err(RecordingError::MissingFfmpeg(format!(
            "ffmpeg -version exited with {:?}: {}",
            version_out.exit.code,
            version_out.stderr.trim()
        )));
    }
    let ffmpeg_version = version_out
        .stdout
        .lines()
        .next()
        .unwrap_or("ffmpeg (unknown version)")
        .trim()
        .to_owned();

    let encoders_out = spawner
        .run_captured(
            &binaries.ffmpeg,
            &["-hide_banner".to_owned(), "-encoders".to_owned()],
            PROBE_TIMEOUT,
        )
        .map_err(|err| RecordingError::Io(format!("failed to query ffmpeg -encoders: {err}")))?;
    let encoders_text = &encoders_out.stdout;

    let filters_out = spawner
        .run_captured(
            &binaries.ffmpeg,
            &["-hide_banner".to_owned(), "-filters".to_owned()],
            PROBE_TIMEOUT,
        )
        .map_err(|err| RecordingError::Io(format!("failed to query ffmpeg -filters: {err}")))?;

    let devices_out = spawner
        .run_captured(
            &binaries.ffmpeg,
            &["-hide_banner".to_owned(), "-devices".to_owned()],
            PROBE_TIMEOUT,
        )
        .map_err(|err| RecordingError::Io(format!("failed to query ffmpeg -devices: {err}")))?;

    let supports_ddagrab = contains_word(&filters_out.stdout, "ddagrab");
    let supports_gdigrab = contains_word(&devices_out.stdout, "gdigrab");

    let libx264_listed = contains_word(encoders_text, "libx264");
    let h264_mf_listed = contains_word(encoders_text, "h264_mf");
    let libopenh264_listed = contains_word(encoders_text, "libopenh264");

    // Critical runtime check: FFmpeg builds often compile NVENC headers in
    // even on machines without an NVIDIA GPU. Test an actual 1-frame encode.
    let nvenc_h264_verified = if contains_word(encoders_text, "h264_nvenc") {
        runtime_probe_encoder(binaries, spawner, "h264_nvenc")
    } else {
        false
    };
    let nvenc_hevc_verified = if contains_word(encoders_text, "hevc_nvenc") {
        runtime_probe_encoder(binaries, spawner, "hevc_nvenc")
    } else {
        false
    };

    Ok(BackendCapabilities {
        binaries: binaries.clone(),
        ffmpeg_version,
        supports_ddagrab,
        supports_gdigrab,
        nvenc_h264_verified,
        nvenc_hevc_verified,
        libx264_listed,
        h264_mf_listed,
        libopenh264_listed,
    })
}

fn runtime_probe_encoder(
    binaries: &FfmpegBinaries,
    spawner: &dyn ProcessSpawner,
    encoder_name: &str,
) -> bool {
    let args = vec![
        "-hide_banner".to_owned(),
        "-v".to_owned(),
        "error".to_owned(),
        "-f".to_owned(),
        "lavfi".to_owned(),
        "-i".to_owned(),
        "color=c=black:s=64x64:d=0.1:r=30".to_owned(),
        "-frames:v".to_owned(),
        "1".to_owned(),
        "-pix_fmt".to_owned(),
        "yuv420p".to_owned(),
        "-c:v".to_owned(),
        encoder_name.to_owned(),
        "-f".to_owned(),
        "null".to_owned(),
        "-".to_owned(),
    ];
    match spawner.run_captured(&binaries.ffmpeg, &args, PROBE_TIMEOUT) {
        Ok(out) => out.exit.success,
        Err(_) => false,
    }
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    haystack
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|token| token == needle)
}

// ---------------------------------------------------------------------------
// FFmpeg Command Builders
// ---------------------------------------------------------------------------

pub fn build_segment_ffmpeg_args(
    config: &RecordingConfig,
    backend: CaptureBackendKind,
    codec: VideoCodec,
    segment_mkv_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_owned(),
        "-y".to_owned(),
        "-loglevel".to_owned(),
        "warning".to_owned(),
    ];

    let fps = config.frame_rate.as_u32();
    let draw_mouse = if config.capture_cursor { "1" } else { "0" };

    match backend {
        CaptureBackendKind::Ddagrab | CaptureBackendKind::Auto => {
            let mut ddagrab = match &config.target {
                CaptureTarget::PrimaryDisplay => {
                    format!("ddagrab=output_idx=0:framerate={fps}:draw_mouse={draw_mouse}")
                }
                CaptureTarget::DisplayIndex(idx) => {
                    format!("ddagrab=output_idx={idx}:framerate={fps}:draw_mouse={draw_mouse}")
                }
                CaptureTarget::Region {
                    x,
                    y,
                    width,
                    height,
                } => {
                    format!(
                        "ddagrab=output_idx=0:framerate={fps}:draw_mouse={draw_mouse}:offset_x={x}:offset_y={y}:video_size={width}x{height}"
                    )
                }
                CaptureTarget::WindowTitle(_) => {
                    // Handled via Gdigrab by resolve_capture_backend.
                    format!("ddagrab=output_idx=0:framerate={fps}:draw_mouse={draw_mouse}")
                }
            };
            ddagrab.push_str(",hwdownload,format=bgra");
            if let Some((w, h)) = config.resolution.dimensions() {
                ddagrab.push_str(&format!(",scale={w}:{h}:flags=lanczos"));
            } else {
                ddagrab.push_str(",scale=trunc(iw/2)*2:trunc(ih/2)*2");
            }
            ddagrab.push_str(",format=yuv420p");

            args.push("-f".to_owned());
            args.push("lavfi".to_owned());
            args.push("-i".to_owned());
            args.push(ddagrab);
        }
        CaptureBackendKind::Gdigrab => {
            args.push("-f".to_owned());
            args.push("gdigrab".to_owned());
            args.push("-framerate".to_owned());
            args.push(fps.to_string());
            args.push("-draw_mouse".to_owned());
            args.push(draw_mouse.to_owned());

            match &config.target {
                CaptureTarget::PrimaryDisplay | CaptureTarget::DisplayIndex(_) => {
                    args.push("-i".to_owned());
                    args.push("desktop".to_owned());
                }
                CaptureTarget::Region {
                    x,
                    y,
                    width,
                    height,
                } => {
                    args.push("-offset_x".to_owned());
                    args.push(x.to_string());
                    args.push("-offset_y".to_owned());
                    args.push(y.to_string());
                    args.push("-video_size".to_owned());
                    args.push(format!("{width}x{height}"));
                    args.push("-i".to_owned());
                    args.push("desktop".to_owned());
                }
                CaptureTarget::WindowTitle(title) => {
                    args.push("-i".to_owned());
                    args.push(format!("title={title}"));
                }
            }

            let vf = if let Some((w, h)) = config.resolution.dimensions() {
                format!("scale={w}:{h}:flags=lanczos,format=yuv420p")
            } else {
                "scale=trunc(iw/2)*2:trunc(ih/2)*2,format=yuv420p".to_owned()
            };
            args.push("-vf".to_owned());
            args.push(vf);
        }
    }

    // Encoder flags (real quality mappings per codec).
    args.push("-c:v".to_owned());
    args.push(codec.ffmpeg_name().to_owned());
    match codec {
        VideoCodec::H264Nvenc | VideoCodec::HevcNvenc => {
            let (preset, cq) = match config.quality {
                QualityPreset::Low => ("p2", "30"),
                QualityPreset::Medium => ("p4", "24"),
                QualityPreset::High => ("p5", "19"),
                QualityPreset::NearLossless => ("p6", "14"),
            };
            args.extend([
                "-preset".to_owned(),
                preset.to_owned(),
                "-rc".to_owned(),
                "vbr".to_owned(),
                "-cq".to_owned(),
                cq.to_owned(),
                "-b:v".to_owned(),
                "0".to_owned(),
            ]);
        }
        VideoCodec::LibX264 | VideoCodec::Auto => {
            let (preset, crf) = match config.quality {
                QualityPreset::Low => ("ultrafast", "28"),
                QualityPreset::Medium => ("veryfast", "23"),
                QualityPreset::High => ("faster", "18"),
                QualityPreset::NearLossless => ("fast", "12"),
            };
            args.extend([
                "-preset".to_owned(),
                preset.to_owned(),
                "-crf".to_owned(),
                crf.to_owned(),
            ]);
        }
        VideoCodec::H264MediaFoundation | VideoCodec::LibOpenH264 => {
            let bitrate = match config.quality {
                QualityPreset::Low => "4M",
                QualityPreset::Medium => "8M",
                QualityPreset::High => "16M",
                QualityPreset::NearLossless => "30M",
            };
            args.extend(["-b:v".to_owned(), bitrate.to_owned()]);
        }
    }

    // Always capture segments into Matroska for crash-safety and seamless concat.
    args.extend([
        "-pix_fmt".to_owned(),
        "yuv420p".to_owned(),
        "-f".to_owned(),
        "matroska".to_owned(),
        segment_mkv_path.to_string_lossy().into_owned(),
    ]);
    args
}

// ---------------------------------------------------------------------------
// Output Probing & Playback Validation
// ---------------------------------------------------------------------------

pub fn validate_recorded_file(
    binaries: &FfmpegBinaries,
    spawner: &dyn ProcessSpawner,
    output_path: &Path,
) -> Result<(u64, PlaybackValidation), RecordingError> {
    let meta = fs::metadata(output_path).map_err(|err| {
        RecordingError::OutputIntegrityFailed(format!(
            "output file '{}' is missing: {err}",
            output_path.display()
        ))
    })?;
    let size_bytes = meta.len();
    if size_bytes == 0 {
        return Err(RecordingError::OutputIntegrityFailed(format!(
            "output file '{}' is 0 bytes",
            output_path.display()
        )));
    }

    // 1. Decode check using ffmpeg (actual frame decoding validation).
    let decode_args = vec![
        "-hide_banner".to_owned(),
        "-v".to_owned(),
        "error".to_owned(),
        "-t".to_owned(),
        DECODE_VALIDATION_WINDOW_SECS.to_string(),
        "-i".to_owned(),
        output_path.to_string_lossy().into_owned(),
        "-f".to_owned(),
        "null".to_owned(),
        "-".to_owned(),
    ];
    let decode_out = spawner
        .run_captured(&binaries.ffmpeg, &decode_args, Duration::from_secs(15))
        .map_err(|err| {
            RecordingError::OutputIntegrityFailed(format!("failed to decode-check output: {err}"))
        })?;
    if !decode_out.exit.success || !decode_out.stderr.trim().is_empty() {
        return Err(RecordingError::OutputIntegrityFailed(format!(
            "playback decode validation failed (code {:?}): {}",
            decode_out.exit.code,
            decode_out.stderr.trim()
        )));
    }

    // 2. Container & stream probe using ffprobe when available.
    let Some(ffprobe) = binaries.ffprobe.as_ref() else {
        return Ok((size_bytes, PlaybackValidation::DecodeCheckedOnly));
    };

    let probe_args = vec![
        "-v".to_owned(),
        "error".to_owned(),
        "-select_streams".to_owned(),
        "v:0".to_owned(),
        "-show_entries".to_owned(),
        "stream=codec_name,width,height,r_frame_rate".to_owned(),
        "-show_entries".to_owned(),
        "format=duration,size,format_name".to_owned(),
        "-of".to_owned(),
        "default=noprint_wrappers=1".to_owned(),
        output_path.to_string_lossy().into_owned(),
    ];
    let probe_out = spawner
        .run_captured(ffprobe, &probe_args, PROBE_TIMEOUT)
        .map_err(|err| {
            RecordingError::OutputIntegrityFailed(format!(
                "ffprobe failed to inspect output: {err}"
            ))
        })?;
    if !probe_out.exit.success {
        return Err(RecordingError::OutputIntegrityFailed(format!(
            "ffprobe exited with {:?}: {}",
            probe_out.exit.code,
            probe_out.stderr.trim()
        )));
    }

    let validation = parse_ffprobe_kv(&probe_out.stdout)?;
    Ok((size_bytes, validation))
}

fn parse_ffprobe_kv(stdout: &str) -> Result<PlaybackValidation, RecordingError> {
    let mut codec_name: Option<String> = None;
    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut r_frame_rate: Option<String> = None;
    let mut duration: Option<f64> = None;

    for line in stdout.lines() {
        let Some((key, val)) = line.split_once('=') else {
            continue;
        };
        let val = val.trim();
        match key.trim() {
            "codec_name" if !val.is_empty() && val != "N/A" => codec_name = Some(val.to_owned()),
            "width" => width = val.parse::<u32>().ok(),
            "height" => height = val.parse::<u32>().ok(),
            "r_frame_rate" if !val.is_empty() && val != "N/A" => {
                r_frame_rate = Some(val.to_owned())
            }
            "duration" => duration = val.parse::<f64>().ok(),
            _ => {}
        }
    }

    let video_codec = codec_name.ok_or_else(|| {
        RecordingError::OutputIntegrityFailed("probed container has no video stream".to_owned())
    })?;
    let width = width.filter(|w| *w > 0).ok_or_else(|| {
        RecordingError::OutputIntegrityFailed("probed video stream has invalid width".to_owned())
    })?;
    let height = height.filter(|h| *h > 0).ok_or_else(|| {
        RecordingError::OutputIntegrityFailed("probed video stream has invalid height".to_owned())
    })?;
    let probed_duration_secs = duration
        .filter(|d| d.is_finite() && *d > 0.0)
        .ok_or_else(|| {
            RecordingError::OutputIntegrityFailed(
                "probed container reported missing or non-positive duration".to_owned(),
            )
        })?;

    Ok(PlaybackValidation::Verified {
        probed_duration_secs,
        video_codec,
        width,
        height,
        frame_rate: r_frame_rate.unwrap_or_else(|| "unknown".to_owned()),
        decode_checked: true,
    })
}

// ---------------------------------------------------------------------------
// Recording Controller State Machine
// ---------------------------------------------------------------------------

struct ActiveSegment {
    path: PathBuf,
    started_at: Instant,
    handle: Box<dyn ProcessHandle>,
}

struct SessionData {
    config: RecordingConfig,
    binaries: FfmpegBinaries,
    backend_used: CaptureBackendKind,
    codec_used: VideoCodec,
    final_output_path: PathBuf,
    temp_prefix: PathBuf,
    completed_segments: Vec<PathBuf>,
    accumulated_duration: Duration,
    accumulated_bytes: u64,
    active_segment: Option<ActiveSegment>,
}

enum ControllerPhase {
    Idle,
    Recording(SessionData),
    Paused(SessionData),
    Completed(RecordingArtifact),
    Failed(RecordingError),
}

impl ControllerPhase {
    const fn name(&self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Recording(_) => "Recording",
            Self::Paused(_) => "Paused",
            Self::Completed(_) => "Completed",
            Self::Failed(_) => "Failed",
        }
    }
}

pub struct RecordingController {
    spawner: Arc<dyn ProcessSpawner>,
    phase: ControllerPhase,
    encoder_status: EncoderStatus,
    cached_capabilities: Option<BackendCapabilities>,
    last_logs: Vec<String>,
}

impl RecordingController {
    pub fn new() -> Self {
        Self::with_spawner(Arc::new(OsProcessSpawner))
    }

    pub fn with_spawner(spawner: Arc<dyn ProcessSpawner>) -> Self {
        Self {
            spawner,
            phase: ControllerPhase::Idle,
            encoder_status: EncoderStatus::Unprobed,
            cached_capabilities: None,
            last_logs: Vec::new(),
        }
    }

    pub fn probe(
        &mut self,
        ffmpeg_override: Option<&Path>,
        ffprobe_override: Option<&Path>,
        requested_codec: VideoCodec,
        allow_fallback: bool,
    ) -> Result<&BackendCapabilities, RecordingError> {
        let binaries = match discover_binaries(ffmpeg_override, ffprobe_override) {
            Ok(b) => b,
            Err(err) => {
                self.encoder_status = EncoderStatus::MissingFfmpeg(err.to_string());
                self.cached_capabilities = None;
                return Err(err);
            }
        };

        let caps = match probe_capabilities(&binaries, self.spawner.as_ref()) {
            Ok(caps) => caps,
            Err(err) => {
                self.encoder_status = match &err {
                    RecordingError::MissingFfmpeg(msg) => EncoderStatus::MissingFfmpeg(msg.clone()),
                    other => EncoderStatus::ProbeFailed(other.to_string()),
                };
                self.cached_capabilities = None;
                return Err(err);
            }
        };

        match caps.resolve_codec(requested_codec, allow_fallback) {
            Ok((selected_codec, note)) => {
                self.encoder_status = EncoderStatus::Ready {
                    selected_codec,
                    nvenc_available: caps.nvenc_h264_verified || caps.nvenc_hevc_verified,
                    note: note.unwrap_or_default(),
                };
            }
            Err(err) => {
                self.encoder_status = EncoderStatus::UnsupportedEncoder(err.to_string());
            }
        }

        self.cached_capabilities = Some(caps);
        Ok(self.cached_capabilities.as_ref().expect("just set"))
    }

    pub fn encoder_status(&self) -> &EncoderStatus {
        &self.encoder_status
    }

    pub fn recent_logs(&self) -> &[String] {
        &self.last_logs
    }

    pub fn start(&mut self, config: RecordingConfig) -> Result<(), RecordingError> {
        match self.phase {
            ControllerPhase::Idle | ControllerPhase::Completed(_) | ControllerPhase::Failed(_) => {}
            ref other => {
                return Err(RecordingError::InvalidStateTransition {
                    current: other.name(),
                    requested: "start",
                });
            }
        }

        if let Err(err) = config.validate() {
            self.phase = ControllerPhase::Failed(err.clone());
            return Err(err);
        }

        if let Err(err) = validate_output_directory(&config.output_dir) {
            self.phase = ControllerPhase::Failed(err.clone());
            return Err(err);
        }

        if self
            .probe(
                config.ffmpeg_path_override.as_deref(),
                config.ffprobe_path_override.as_deref(),
                config.codec,
                config.allow_encoder_fallback,
            )
            .is_err()
        {
            let err = match &self.encoder_status {
                EncoderStatus::MissingFfmpeg(msg) => RecordingError::MissingFfmpeg(msg.clone()),
                EncoderStatus::ProbeFailed(msg) => RecordingError::MissingFfmpeg(msg.clone()),
                EncoderStatus::UnsupportedEncoder(msg) => {
                    RecordingError::UnsupportedEncoder(msg.clone())
                }
                _ => RecordingError::MissingFfmpeg("FFmpeg probe failed".to_owned()),
            };
            self.phase = ControllerPhase::Failed(err.clone());
            return Err(err);
        }

        let caps = self
            .cached_capabilities
            .as_ref()
            .expect("probe succeeded")
            .clone();

        let (codec_used, fallback_note) =
            match caps.resolve_codec(config.codec, config.allow_encoder_fallback) {
                Ok(res) => res,
                Err(err) => {
                    self.encoder_status = EncoderStatus::UnsupportedEncoder(err.to_string());
                    self.phase = ControllerPhase::Failed(err.clone());
                    return Err(err);
                }
            };

        let backend_used = match caps.resolve_capture_backend(config.backend, &config.target) {
            Ok(b) => b,
            Err(err) => {
                self.phase = ControllerPhase::Failed(err.clone());
                return Err(err);
            }
        };

        self.encoder_status = EncoderStatus::Ready {
            selected_codec: codec_used,
            nvenc_available: caps.nvenc_h264_verified || caps.nvenc_hevc_verified,
            note: fallback_note.unwrap_or_default(),
        };

        let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
        let unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let stem = format!("titan_recording_{unix_secs}_{nonce}");
        let final_output_path = config
            .output_dir
            .join(format!("{stem}.{}", config.container.extension()));
        let temp_prefix = config.output_dir.join(format!(".{stem}"));

        let mut session = SessionData {
            config,
            binaries: caps.binaries,
            backend_used,
            codec_used,
            final_output_path,
            temp_prefix,
            completed_segments: Vec::new(),
            accumulated_duration: Duration::ZERO,
            accumulated_bytes: 0,
            active_segment: None,
        };

        if let Err(err) = self.spawn_next_segment(&mut session) {
            cleanup_temp_files(&session);
            self.phase = ControllerPhase::Failed(err.clone());
            return Err(err);
        }

        info!(
            output = %session.final_output_path.display(),
            backend = ?session.backend_used,
            codec = session.codec_used.ffmpeg_name(),
            "screen recording started"
        );
        self.phase = ControllerPhase::Recording(session);
        Ok(())
    }

    pub fn pause(&mut self) -> Result<(), RecordingError> {
        let mut session = match std::mem::replace(&mut self.phase, ControllerPhase::Idle) {
            ControllerPhase::Recording(session) => session,
            other => {
                let name = other.name();
                self.phase = other;
                return Err(RecordingError::InvalidStateTransition {
                    current: name,
                    requested: "pause",
                });
            }
        };

        match self.finish_active_segment(&mut session) {
            Ok(()) => {
                info!(
                    segments = session.completed_segments.len(),
                    active_secs = session.accumulated_duration.as_secs_f64(),
                    "screen recording paused"
                );
                self.phase = ControllerPhase::Paused(session);
                Ok(())
            }
            Err(err) => {
                cleanup_temp_files(&session);
                self.phase = ControllerPhase::Failed(err.clone());
                Err(err)
            }
        }
    }

    pub fn resume(&mut self) -> Result<(), RecordingError> {
        let mut session = match std::mem::replace(&mut self.phase, ControllerPhase::Idle) {
            ControllerPhase::Paused(session) => session,
            other => {
                let name = other.name();
                self.phase = other;
                return Err(RecordingError::InvalidStateTransition {
                    current: name,
                    requested: "resume",
                });
            }
        };

        if let Err(err) = self.spawn_next_segment(&mut session) {
            cleanup_temp_files(&session);
            self.phase = ControllerPhase::Failed(err.clone());
            return Err(err);
        }

        info!(
            segment = session.completed_segments.len(),
            "screen recording resumed"
        );
        self.phase = ControllerPhase::Recording(session);
        Ok(())
    }

    pub fn stop(&mut self) -> Result<RecordingArtifact, RecordingError> {
        let mut session = match std::mem::replace(&mut self.phase, ControllerPhase::Idle) {
            ControllerPhase::Recording(session) | ControllerPhase::Paused(session) => session,
            other => {
                let name = other.name();
                self.phase = other;
                return Err(RecordingError::InvalidStateTransition {
                    current: name,
                    requested: "stop",
                });
            }
        };

        if session.active_segment.is_some() {
            if let Err(err) = self.finish_active_segment(&mut session) {
                cleanup_temp_files(&session);
                self.phase = ControllerPhase::Failed(err.clone());
                return Err(err);
            }
        }

        if let Err(err) = self.finalize_segments(&session) {
            cleanup_temp_files(&session);
            self.phase = ControllerPhase::Failed(err.clone());
            return Err(err);
        }
        cleanup_temp_files(&session);

        let (file_size_bytes, validation) = match validate_recorded_file(
            &session.binaries,
            self.spawner.as_ref(),
            &session.final_output_path,
        ) {
            Ok(res) => res,
            Err(err) => {
                self.phase = ControllerPhase::Failed(err.clone());
                return Err(err);
            }
        };

        let artifact = RecordingArtifact {
            output_path: session.final_output_path,
            container: session.config.container,
            encoder_used: session.codec_used,
            capture_backend_used: session.backend_used,
            active_duration: session.accumulated_duration,
            file_size_bytes,
            segment_count: session.completed_segments.len(),
            validation,
        };
        info!(
            output = %artifact.output_path.display(),
            bytes = artifact.file_size_bytes,
            duration_secs = artifact.active_duration.as_secs_f64(),
            "screen recording finalized and validated"
        );
        self.phase = ControllerPhase::Completed(artifact.clone());
        Ok(artifact)
    }

    /// Polls the live child process for unexpected exits and returns accurate
    /// real-time progress (duration and file size measured on disk).
    pub fn poll(&mut self) -> RecordingProgress {
        if let ControllerPhase::Recording(mut session) =
            std::mem::replace(&mut self.phase, ControllerPhase::Idle)
        {
            let exited =
                session
                    .active_segment
                    .as_mut()
                    .and_then(|seg| match seg.handle.try_wait() {
                        Ok(Some(exit)) => Some((exit, seg.handle.stderr_lines())),
                        Ok(None) => None,
                        Err(err) => Some((
                            ProcessExit {
                                success: false,
                                code: None,
                            },
                            vec![format!("try_wait failed: {err}")],
                        )),
                    });

            if let Some((exit, stderr_tail)) = exited {
                self.last_logs = stderr_tail.clone();
                cleanup_temp_files(&session);
                let err = RecordingError::UnexpectedExit {
                    exit_code: exit.code,
                    stderr_tail,
                };
                warn!(%err, "FFmpeg recording process exited unexpectedly");
                self.phase = ControllerPhase::Failed(err);
            } else {
                self.phase = ControllerPhase::Recording(session);
            }
        }
        self.progress()
    }

    pub fn progress(&self) -> RecordingProgress {
        match &self.phase {
            ControllerPhase::Idle => RecordingProgress {
                state: RecordingState::Idle,
                encoder_status: self.encoder_status.clone(),
                active_duration: Duration::ZERO,
                file_size_bytes: 0,
                pause_supported: true,
                output_path: None,
            },
            ControllerPhase::Recording(session) => {
                let active_elapsed = session
                    .active_segment
                    .as_ref()
                    .map(|s| s.started_at.elapsed())
                    .unwrap_or_default();
                let active_bytes = session
                    .active_segment
                    .as_ref()
                    .and_then(|s| fs::metadata(&s.path).ok())
                    .map(|m| m.len())
                    .unwrap_or(0);
                RecordingProgress {
                    state: RecordingState::Recording {
                        output_path: session.final_output_path.clone(),
                        encoder_used: session.codec_used,
                        capture_backend_used: session.backend_used,
                    },
                    encoder_status: self.encoder_status.clone(),
                    active_duration: session.accumulated_duration + active_elapsed,
                    file_size_bytes: session.accumulated_bytes + active_bytes,
                    pause_supported: true,
                    output_path: Some(session.final_output_path.clone()),
                }
            }
            ControllerPhase::Paused(session) => RecordingProgress {
                state: RecordingState::Paused {
                    output_path: session.final_output_path.clone(),
                    encoder_used: session.codec_used,
                    capture_backend_used: session.backend_used,
                },
                encoder_status: self.encoder_status.clone(),
                active_duration: session.accumulated_duration,
                file_size_bytes: session.accumulated_bytes,
                pause_supported: true,
                output_path: Some(session.final_output_path.clone()),
            },
            ControllerPhase::Completed(artifact) => RecordingProgress {
                state: RecordingState::Completed(artifact.clone()),
                encoder_status: self.encoder_status.clone(),
                active_duration: artifact.active_duration,
                file_size_bytes: artifact.file_size_bytes,
                pause_supported: true,
                output_path: Some(artifact.output_path.clone()),
            },
            ControllerPhase::Failed(err) => RecordingProgress {
                state: RecordingState::Failed(err.clone()),
                encoder_status: self.encoder_status.clone(),
                active_duration: Duration::ZERO,
                file_size_bytes: 0,
                pause_supported: true,
                output_path: None,
            },
        }
    }

    fn spawn_next_segment(&mut self, session: &mut SessionData) -> Result<(), RecordingError> {
        let idx = session.completed_segments.len();
        let seg_path = PathBuf::from(format!(
            "{}_seg{idx:03}.mkv",
            session.temp_prefix.to_string_lossy()
        ));
        let args = build_segment_ffmpeg_args(
            &session.config,
            session.backend_used,
            session.codec_used,
            &seg_path,
        );
        let mut handle = self
            .spawner
            .spawn_streaming(&session.binaries.ffmpeg, &args)
            .map_err(|err| RecordingError::StartFailed {
                reason: format!("could not spawn ffmpeg: {err}"),
                stderr_tail: Vec::new(),
            })?;

        let started_at = Instant::now();
        let grace = session.config.startup_grace_period;
        while started_at.elapsed() < grace {
            match handle.try_wait() {
                Ok(Some(exit)) => {
                    let stderr_tail = handle.stderr_lines();
                    self.last_logs = stderr_tail.clone();
                    return Err(RecordingError::StartFailed {
                        reason: format!("ffmpeg exited immediately with code {:?}", exit.code),
                        stderr_tail,
                    });
                }
                Ok(None) => thread::sleep(Duration::from_millis(15)),
                Err(err) => {
                    let stderr_tail = handle.stderr_lines();
                    self.last_logs = stderr_tail.clone();
                    let _ = handle.kill();
                    let _ = handle.wait();
                    return Err(RecordingError::StartFailed {
                        reason: format!("failed checking ffmpeg startup status: {err}"),
                        stderr_tail,
                    });
                }
            }
        }

        session.active_segment = Some(ActiveSegment {
            path: seg_path,
            started_at,
            handle,
        });
        Ok(())
    }

    fn finish_active_segment(&mut self, session: &mut SessionData) -> Result<(), RecordingError> {
        let Some(mut seg) = session.active_segment.take() else {
            return Ok(());
        };

        // Check if it already died unexpectedly before we asked it to stop.
        if let Ok(Some(exit)) = seg.handle.try_wait() {
            let stderr_tail = seg.handle.stderr_lines();
            self.last_logs = stderr_tail.clone();
            return Err(RecordingError::UnexpectedExit {
                exit_code: exit.code,
                stderr_tail,
            });
        }

        // Request clean container finalization via stdin `'q'`.
        let _ = seg.handle.write_stdin(b"q\n");
        seg.handle.close_stdin();

        let deadline = Instant::now() + session.config.stop_timeout;
        let exit = loop {
            match seg.handle.try_wait() {
                Ok(Some(exit)) => break exit,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = seg.handle.kill();
                        let _ = seg.handle.wait();
                        let stderr_tail = seg.handle.stderr_lines();
                        self.last_logs = stderr_tail.clone();
                        return Err(RecordingError::StopFailed {
                            reason: format!(
                                "ffmpeg did not finalize segment within {:?}",
                                session.config.stop_timeout
                            ),
                            stderr_tail,
                        });
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                Err(err) => {
                    let _ = seg.handle.kill();
                    let _ = seg.handle.wait();
                    let stderr_tail = seg.handle.stderr_lines();
                    self.last_logs = stderr_tail.clone();
                    return Err(RecordingError::StopFailed {
                        reason: format!("failed waiting for ffmpeg exit: {err}"),
                        stderr_tail,
                    });
                }
            }
        };

        let stderr_tail = seg.handle.stderr_lines();
        self.last_logs = stderr_tail.clone();
        if !exit.success {
            return Err(RecordingError::StopFailed {
                reason: format!("ffmpeg exited with non-zero code {:?}", exit.code),
                stderr_tail,
            });
        }

        session.accumulated_duration += seg.started_at.elapsed();
        session.accumulated_bytes += fs::metadata(&seg.path).map(|m| m.len()).unwrap_or(0);
        session.completed_segments.push(seg.path);
        Ok(())
    }

    fn finalize_segments(&mut self, session: &SessionData) -> Result<(), RecordingError> {
        if session.completed_segments.is_empty() {
            return Err(RecordingError::FinalizationFailed {
                reason: "no recorded segments exist to finalize".to_owned(),
                stderr_tail: Vec::new(),
            });
        }

        if session.completed_segments.len() == 1 && session.config.container == ContainerFormat::Mkv
        {
            let seg = &session.completed_segments[0];
            if fs::rename(seg, &session.final_output_path).is_err() {
                fs::copy(seg, &session.final_output_path).map_err(|err| {
                    RecordingError::FinalizationFailed {
                        reason: format!("could not move segment into place: {err}"),
                        stderr_tail: Vec::new(),
                    }
                })?;
                let _ = fs::remove_file(seg);
            }
            return Ok(());
        }

        let mut args = vec![
            "-hide_banner".to_owned(),
            "-y".to_owned(),
            "-v".to_owned(),
            "error".to_owned(),
        ];

        if session.completed_segments.len() == 1 {
            args.push("-i".to_owned());
            args.push(session.completed_segments[0].to_string_lossy().into_owned());
        } else {
            let concat_list = PathBuf::from(format!(
                "{}_concat.txt",
                session.temp_prefix.to_string_lossy()
            ));
            let mut body = String::new();
            for seg in &session.completed_segments {
                let escaped = seg.to_string_lossy().replace('\'', "'\\''");
                body.push_str(&format!("file '{escaped}'\n"));
            }
            fs::write(&concat_list, body).map_err(|err| RecordingError::FinalizationFailed {
                reason: format!("could not write concat manifest: {err}"),
                stderr_tail: Vec::new(),
            })?;
            args.extend([
                "-f".to_owned(),
                "concat".to_owned(),
                "-safe".to_owned(),
                "0".to_owned(),
                "-i".to_owned(),
                concat_list.to_string_lossy().into_owned(),
            ]);
        }

        args.extend(["-c".to_owned(), "copy".to_owned()]);
        if session.config.container == ContainerFormat::Mp4 {
            args.extend(["-movflags".to_owned(), "+faststart".to_owned()]);
        }
        args.extend([
            "-f".to_owned(),
            session.config.container.ffmpeg_muxer().to_owned(),
            session.final_output_path.to_string_lossy().into_owned(),
        ]);

        let out = self
            .spawner
            .run_captured(&session.binaries.ffmpeg, &args, Duration::from_secs(30))
            .map_err(|err| RecordingError::FinalizationFailed {
                reason: format!("failed running ffmpeg finalizer: {err}"),
                stderr_tail: Vec::new(),
            })?;

        if !out.exit.success {
            let lines: Vec<String> = out.stderr.lines().map(ToOwned::to_owned).collect();
            self.last_logs = lines.clone();
            return Err(RecordingError::FinalizationFailed {
                reason: format!("finalization ffmpeg exited with {:?}", out.exit.code),
                stderr_tail: lines,
            });
        }

        Ok(())
    }

    pub fn shutdown(&mut self) {
        if let ControllerPhase::Recording(mut session) | ControllerPhase::Paused(mut session) =
            std::mem::replace(&mut self.phase, ControllerPhase::Idle)
        {
            if let Some(mut seg) = session.active_segment.take() {
                let _ = seg.handle.write_stdin(b"q\n");
                seg.handle.close_stdin();
                let deadline = Instant::now() + DROP_SHUTDOWN_TIMEOUT;
                loop {
                    match seg.handle.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(20));
                        }
                        _ => {
                            let _ = seg.handle.kill();
                            let _ = seg.handle.wait();
                            break;
                        }
                    }
                }
            }
            cleanup_temp_files(&session);
        }
    }
}

impl Default for RecordingController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RecordingController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn cleanup_temp_files(session: &SessionData) {
    if let Some(active) = &session.active_segment {
        let _ = fs::remove_file(&active.path);
    }
    for seg in &session.completed_segments {
        let _ = fs::remove_file(seg);
    }
    let concat_list = PathBuf::from(format!(
        "{}_concat.txt",
        session.temp_prefix.to_string_lossy()
    ));
    let _ = fs::remove_file(concat_list);
}

// ===========================================================================
// CI Unit & Lifecycle Tests (no display server or GPU required)
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize};

    fn unique_test_dir(tag: &str) -> PathBuf {
        let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "titan-rec-{tag}-{}-{nonce}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create test directory");
        dir
    }

    fn dummy_binaries(dir: &Path) -> (PathBuf, PathBuf) {
        let ffmpeg = dir.join(if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        });
        let ffprobe = dir.join(if cfg!(windows) {
            "ffprobe.exe"
        } else {
            "ffprobe"
        });
        fs::write(&ffmpeg, b"stub").expect("write stub ffmpeg");
        fs::write(&ffprobe, b"stub").expect("write stub ffprobe");
        (ffmpeg, ffprobe)
    }

    fn base_config(dir: &Path, ffmpeg: PathBuf, ffprobe: PathBuf) -> RecordingConfig {
        let mut cfg = RecordingConfig::with_output_dir(dir);
        cfg.ffmpeg_path_override = Some(ffmpeg);
        cfg.ffprobe_path_override = Some(ffprobe);
        cfg.startup_grace_period = Duration::from_millis(30);
        cfg.stop_timeout = Duration::from_millis(500);
        cfg
    }

    #[derive(Clone)]
    struct MockBehavior {
        nvenc_runtime_ok: bool,
        libx264_listed: bool,
        immediate_start_failure: bool,
        crash_on_poll: bool,
        ignore_quit_signal: bool,
        empty_ffprobe: bool,
        decode_error: bool,
        write_zero_byte_output: bool,
    }

    impl Default for MockBehavior {
        fn default() -> Self {
            Self {
                nvenc_runtime_ok: true,
                libx264_listed: true,
                immediate_start_failure: false,
                crash_on_poll: false,
                ignore_quit_signal: false,
                empty_ffprobe: false,
                decode_error: false,
                write_zero_byte_output: false,
            }
        }
    }

    struct MockProcessHandle {
        segment_path: PathBuf,
        behavior: MockBehavior,
        quit_received: Arc<AtomicBool>,
        killed: Arc<AtomicBool>,
        poll_count: usize,
        stderr: Vec<String>,
    }

    impl ProcessHandle for MockProcessHandle {
        fn write_stdin(&mut self, data: &[u8]) -> io::Result<()> {
            if data.starts_with(b"q") {
                self.quit_received.store(true, Ordering::SeqCst);
                if !self.behavior.ignore_quit_signal {
                    let payload = if self.behavior.write_zero_byte_output {
                        &b""[..]
                    } else {
                        &b"FAKE_MKV_FRAMES"[..]
                    };
                    let _ = fs::write(&self.segment_path, payload);
                }
            }
            Ok(())
        }

        fn close_stdin(&mut self) {}

        fn try_wait(&mut self) -> io::Result<Option<ProcessExit>> {
            self.poll_count += 1;
            if self.behavior.immediate_start_failure {
                return Ok(Some(ProcessExit {
                    success: false,
                    code: Some(1),
                }));
            }
            if self.behavior.crash_on_poll && self.poll_count >= 3 {
                return Ok(Some(ProcessExit {
                    success: false,
                    code: Some(255),
                }));
            }
            if self.killed.load(Ordering::SeqCst) {
                return Ok(Some(ProcessExit {
                    success: false,
                    code: Some(9),
                }));
            }
            if self.quit_received.load(Ordering::SeqCst) && !self.behavior.ignore_quit_signal {
                return Ok(Some(ProcessExit {
                    success: true,
                    code: Some(0),
                }));
            }
            Ok(None)
        }

        fn kill(&mut self) -> io::Result<()> {
            self.killed.store(true, Ordering::SeqCst);
            Ok(())
        }

        fn wait(&mut self) -> io::Result<ProcessExit> {
            Ok(ProcessExit {
                success: !self.killed.load(Ordering::SeqCst),
                code: if self.killed.load(Ordering::SeqCst) {
                    Some(9)
                } else {
                    Some(0)
                },
            })
        }

        fn stderr_lines(&self) -> Vec<String> {
            self.stderr.clone()
        }
    }

    struct MockSpawner {
        behavior: MockBehavior,
        spawn_count: Arc<AtomicUsize>,
        quit_flags: Mutex<Vec<Arc<AtomicBool>>>,
        kill_flags: Mutex<Vec<Arc<AtomicBool>>>,
        concat_invoked: Arc<AtomicBool>,
    }

    impl MockSpawner {
        fn new(behavior: MockBehavior) -> Self {
            Self {
                behavior,
                spawn_count: Arc::new(AtomicUsize::new(0)),
                quit_flags: Mutex::new(Vec::new()),
                kill_flags: Mutex::new(Vec::new()),
                concat_invoked: Arc::new(AtomicBool::new(false)),
            }
        }
    }

    impl ProcessSpawner for MockSpawner {
        fn spawn_streaming(
            &self,
            _program: &Path,
            args: &[String],
        ) -> io::Result<Box<dyn ProcessHandle>> {
            self.spawn_count.fetch_add(1, Ordering::SeqCst);
            let seg_path = PathBuf::from(args.last().expect("output arg"));
            if !self.behavior.immediate_start_failure && !self.behavior.write_zero_byte_output {
                let _ = fs::write(&seg_path, b"LIVE_PARTIAL");
            }
            let quit = Arc::new(AtomicBool::new(false));
            let killed = Arc::new(AtomicBool::new(false));
            self.quit_flags.lock().unwrap().push(Arc::clone(&quit));
            self.kill_flags.lock().unwrap().push(Arc::clone(&killed));

            let stderr = if self.behavior.immediate_start_failure {
                vec!["Cannot open desktop capture device".to_owned()]
            } else if self.behavior.crash_on_poll {
                vec!["DXGI_ERROR_ACCESS_LOST".to_owned()]
            } else {
                vec!["frame=  60 fps=60.0".to_owned()]
            };

            Ok(Box::new(MockProcessHandle {
                segment_path: seg_path,
                behavior: self.behavior.clone(),
                quit_received: quit,
                killed,
                poll_count: 0,
                stderr,
            }))
        }

        fn run_captured(
            &self,
            program: &Path,
            args: &[String],
            _timeout: Duration,
        ) -> io::Result<CapturedOutput> {
            let prog_name = program.file_name().unwrap_or_default().to_string_lossy();
            if prog_name.contains("ffprobe") {
                if self.behavior.empty_ffprobe {
                    return Ok(CapturedOutput {
                        exit: ProcessExit {
                            success: true,
                            code: Some(0),
                        },
                        stdout: "format_name=mp4\nduration=0.000\n".to_owned(),
                        stderr: String::new(),
                    });
                }
                return Ok(CapturedOutput {
                    exit: ProcessExit {
                        success: true,
                        code: Some(0),
                    },
                    stdout: "codec_name=h264\nwidth=1920\nheight=1080\nr_frame_rate=60/1\nformat_name=mov,mp4\nduration=2.500\nsize=1024\n".to_owned(),
                    stderr: String::new(),
                });
            }

            if args.iter().any(|a| a == "-version") {
                return Ok(CapturedOutput {
                    exit: ProcessExit {
                        success: true,
                        code: Some(0),
                    },
                    stdout: "ffmpeg version 7.0-mock\n".to_owned(),
                    stderr: String::new(),
                });
            }
            if args.iter().any(|a| a == "-encoders") {
                let x264 = if self.behavior.libx264_listed {
                    " V....D libx264\n"
                } else {
                    ""
                };
                return Ok(CapturedOutput {
                    exit: ProcessExit {
                        success: true,
                        code: Some(0),
                    },
                    stdout: format!(" V....D h264_nvenc\n{x264}"),
                    stderr: String::new(),
                });
            }
            if args.iter().any(|a| a == "-filters") {
                return Ok(CapturedOutput {
                    exit: ProcessExit {
                        success: true,
                        code: Some(0),
                    },
                    stdout: " ... ddagrab V->V\n".to_owned(),
                    stderr: String::new(),
                });
            }
            if args.iter().any(|a| a == "-devices") {
                return Ok(CapturedOutput {
                    exit: ProcessExit {
                        success: true,
                        code: Some(0),
                    },
                    stdout: " D  gdigrab\n".to_owned(),
                    stderr: String::new(),
                });
            }
            // Runtime NVENC probe (`-f lavfi ... -c:v h264_nvenc -f null -`)
            if args.iter().any(|a| a == "h264_nvenc") {
                return Ok(CapturedOutput {
                    exit: ProcessExit {
                        success: self.behavior.nvenc_runtime_ok,
                        code: Some(if self.behavior.nvenc_runtime_ok { 0 } else { 1 }),
                    },
                    stdout: String::new(),
                    stderr: if self.behavior.nvenc_runtime_ok {
                        String::new()
                    } else {
                        "Cannot load nvcuda.dll".to_owned()
                    },
                });
            }
            // Playback decode validation (`-i <file> -f null -`)
            if args.windows(2).any(|w| w == ["-f", "null"]) {
                return Ok(CapturedOutput {
                    exit: ProcessExit {
                        success: !self.behavior.decode_error,
                        code: Some(if self.behavior.decode_error { 1 } else { 0 }),
                    },
                    stdout: String::new(),
                    stderr: if self.behavior.decode_error {
                        "Invalid NAL unit size".to_owned()
                    } else {
                        String::new()
                    },
                });
            }
            // Remux / concat finalization: write output file.
            if args.windows(2).any(|w| w == ["-f", "concat"]) {
                self.concat_invoked.store(true, Ordering::SeqCst);
            }
            if let Some(out_path) = args.last() {
                let payload = if self.behavior.write_zero_byte_output {
                    &b""[..]
                } else {
                    &b"VALID_MP4_CONTAINER_BYTES"[..]
                };
                fs::write(out_path, payload)?;
            }
            Ok(CapturedOutput {
                exit: ProcessExit {
                    success: true,
                    code: Some(0),
                },
                stdout: String::new(),
                stderr: String::new(),
            })
        }
    }

    #[test]
    fn rejects_invalid_output_folder() {
        let dir = unique_test_dir("invalid-dir");
        let file_not_dir = dir.join("not_a_directory.txt");
        fs::write(&file_not_dir, b"file").unwrap();

        let (ffmpeg, ffprobe) = dummy_binaries(&dir);
        let spawner = Arc::new(MockSpawner::new(MockBehavior::default()));
        let mut ctrl = RecordingController::with_spawner(spawner);

        let cfg = base_config(&file_not_dir, ffmpeg, ffprobe);
        let err = ctrl
            .start(cfg)
            .expect_err("file path must fail as output dir");
        assert!(matches!(err, RecordingError::InvalidOutputDirectory(_)));
        assert!(matches!(ctrl.progress().state, RecordingState::Failed(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_ffmpeg_is_detected_honestly() {
        let dir = unique_test_dir("missing-ffmpeg");
        let missing = dir.join("definitely_missing_ffmpeg.exe");
        let spawner = Arc::new(MockSpawner::new(MockBehavior::default()));
        let mut ctrl = RecordingController::with_spawner(spawner);

        let mut cfg = RecordingConfig::with_output_dir(&dir);
        cfg.ffmpeg_path_override = Some(missing);
        let err = ctrl.start(cfg).expect_err("missing ffmpeg must fail");
        assert!(matches!(err, RecordingError::MissingFfmpeg(_)));
        assert!(matches!(
            ctrl.encoder_status(),
            EncoderStatus::MissingFfmpeg(_)
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unsupported_encoder_is_rejected_even_when_listed_in_ffmpeg_encoders() {
        let dir = unique_test_dir("unsupported-nvenc");
        let (ffmpeg, ffprobe) = dummy_binaries(&dir);

        // NVENC is listed by `-encoders`, but runtime probe fails (no NVIDIA GPU).
        let spawner = Arc::new(MockSpawner::new(MockBehavior {
            nvenc_runtime_ok: false,
            libx264_listed: true,
            ..Default::default()
        }));
        let mut ctrl = RecordingController::with_spawner(spawner);

        let mut cfg = base_config(&dir, ffmpeg.clone(), ffprobe.clone());
        cfg.codec = VideoCodec::H264Nvenc;
        cfg.allow_encoder_fallback = false;

        let err = ctrl
            .start(cfg)
            .expect_err("strict NVENC without GPU must fail");
        assert!(matches!(err, RecordingError::UnsupportedEncoder(_)));

        // With Auto, runtime probe falls back to libx264 cleanly.
        let mut auto_cfg = base_config(&dir, ffmpeg, ffprobe);
        auto_cfg.codec = VideoCodec::Auto;
        ctrl.start(auto_cfg).expect("Auto falls back to libx264");
        assert!(matches!(
            ctrl.progress().state,
            RecordingState::Recording {
                encoder_used: VideoCodec::LibX264,
                ..
            }
        ));
        ctrl.shutdown();

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_failure_captures_stderr_and_sets_failed_state() {
        let dir = unique_test_dir("start-fail");
        let (ffmpeg, ffprobe) = dummy_binaries(&dir);
        let spawner = Arc::new(MockSpawner::new(MockBehavior {
            immediate_start_failure: true,
            ..Default::default()
        }));
        let mut ctrl = RecordingController::with_spawner(spawner);

        let cfg = base_config(&dir, ffmpeg, ffprobe);
        let err = ctrl.start(cfg).expect_err("immediate exit must fail start");
        match err {
            RecordingError::StartFailed { stderr_tail, .. } => {
                assert!(
                    stderr_tail
                        .iter()
                        .any(|l| l.contains("Cannot open desktop"))
                );
            }
            other => panic!("expected StartFailed, got {other:?}"),
        }
        assert!(matches!(ctrl.progress().state, RecordingState::Failed(_)));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stop_finalizes_and_validates_playable_output() {
        let dir = unique_test_dir("stop-ok");
        let (ffmpeg, ffprobe) = dummy_binaries(&dir);
        let spawner = Arc::new(MockSpawner::new(MockBehavior::default()));
        let mut ctrl = RecordingController::with_spawner(spawner);

        let cfg = base_config(&dir, ffmpeg, ffprobe);
        ctrl.start(cfg).expect("start recording");
        thread::sleep(Duration::from_millis(25));
        assert!(ctrl.progress().active_duration >= Duration::from_millis(20));

        let artifact = ctrl.stop().expect("stop and validate");
        assert!(artifact.output_path.is_file());
        assert!(artifact.file_size_bytes > 0);
        assert_eq!(artifact.segment_count, 1);
        assert!(matches!(
            artifact.validation,
            PlaybackValidation::Verified {
                width: 1920,
                height: 1080,
                decode_checked: true,
                ..
            }
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_and_resume_concatenates_segments() {
        let dir = unique_test_dir("pause-resume");
        let (ffmpeg, ffprobe) = dummy_binaries(&dir);
        let spawner = Arc::new(MockSpawner::new(MockBehavior::default()));
        let mut ctrl =
            RecordingController::with_spawner(Arc::clone(&spawner) as Arc<dyn ProcessSpawner>);

        let cfg = base_config(&dir, ffmpeg, ffprobe);
        ctrl.start(cfg).expect("start");
        thread::sleep(Duration::from_millis(20));
        ctrl.pause().expect("pause");
        assert!(matches!(
            ctrl.progress().state,
            RecordingState::Paused { .. }
        ));

        ctrl.resume().expect("resume");
        assert!(matches!(
            ctrl.progress().state,
            RecordingState::Recording { .. }
        ));
        let artifact = ctrl.stop().expect("stop after resume");
        assert_eq!(artifact.segment_count, 2);
        assert!(spawner.concat_invoked.load(Ordering::SeqCst));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unexpected_exit_is_detected_during_recording() {
        let dir = unique_test_dir("unexpected-exit");
        let (ffmpeg, ffprobe) = dummy_binaries(&dir);
        let spawner = Arc::new(MockSpawner::new(MockBehavior {
            crash_on_poll: true,
            ..Default::default()
        }));
        let mut ctrl = RecordingController::with_spawner(spawner);

        let cfg = base_config(&dir, ffmpeg, ffprobe);
        ctrl.start(cfg)
            .expect("initial start succeeds before poll crash");
        let progress = ctrl.poll();
        match progress.state {
            RecordingState::Failed(RecordingError::UnexpectedExit {
                exit_code: Some(255),
                stderr_tail,
            }) => {
                assert!(
                    stderr_tail
                        .iter()
                        .any(|l| l.contains("DXGI_ERROR_ACCESS_LOST"))
                );
            }
            other => panic!("expected Failed(UnexpectedExit), got {other:?}"),
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn graceful_shutdown_on_drop_kills_unresponsive_process() {
        let dir = unique_test_dir("drop-shutdown");
        let (ffmpeg, ffprobe) = dummy_binaries(&dir);
        let spawner = Arc::new(MockSpawner::new(MockBehavior {
            ignore_quit_signal: true,
            ..Default::default()
        }));
        let mut ctrl =
            RecordingController::with_spawner(Arc::clone(&spawner) as Arc<dyn ProcessSpawner>);

        let mut cfg = base_config(&dir, ffmpeg, ffprobe);
        cfg.stop_timeout = Duration::from_millis(50);
        ctrl.start(cfg).expect("start");
        drop(ctrl);

        let quits = spawner.quit_flags.lock().unwrap();
        let kills = spawner.kill_flags.lock().unwrap();
        assert!(
            quits[0].load(Ordering::SeqCst),
            "must request graceful quit first"
        );
        assert!(
            kills[0].load(Ordering::SeqCst),
            "must kill unresponsive process on Drop so no orphan remains"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_integrity_rejects_empty_and_corrupt_files() {
        let dir = unique_test_dir("integrity");
        let (ffmpeg, ffprobe) = dummy_binaries(&dir);
        let bins = FfmpegBinaries {
            ffmpeg: ffmpeg.clone(),
            ffprobe: Some(ffprobe.clone()),
        };

        // 0-byte file
        let empty_file = dir.join("empty.mp4");
        fs::write(&empty_file, b"").unwrap();
        let spawner_ok = MockSpawner::new(MockBehavior::default());
        assert!(matches!(
            validate_recorded_file(&bins, &spawner_ok, &empty_file),
            Err(RecordingError::OutputIntegrityFailed(_))
        ));

        // Non-empty file failing decode check
        let corrupt_file = dir.join("corrupt.mp4");
        fs::write(&corrupt_file, b"garbage").unwrap();
        let spawner_decode_err = MockSpawner::new(MockBehavior {
            decode_error: true,
            ..Default::default()
        });
        assert!(matches!(
            validate_recorded_file(&bins, &spawner_decode_err, &corrupt_file),
            Err(RecordingError::OutputIntegrityFailed(_))
        ));

        // Missing video stream / 0 duration in ffprobe
        let spawner_bad_probe = MockSpawner::new(MockBehavior {
            empty_ffprobe: true,
            ..Default::default()
        });
        assert!(matches!(
            validate_recorded_file(&bins, &spawner_bad_probe, &corrupt_file),
            Err(RecordingError::OutputIntegrityFailed(_))
        ));

        let _ = fs::remove_dir_all(&dir);
    }
}

// ===========================================================================
// Separated Real Desktop Capture & Real FFmpeg Playback Validation Tests
// ===========================================================================
// Run manually on a real Windows 11 desktop with ffmpeg + ffprobe installed:
//   cargo test -p titan-desktop recording::desktop_capture_tests -- --ignored --nocapture

#[cfg(test)]
mod desktop_capture_tests {
    use super::*;

    #[test]
    #[ignore = "requires Windows desktop session and installed ffmpeg/ffprobe in PATH"]
    fn real_desktop_capture_pause_resume_stop_and_playback_validation() {
        let out_dir =
            std::env::temp_dir().join(format!("titan-real-desktop-{}", std::process::id()));
        let mut ctrl = RecordingController::new();
        let mut cfg = RecordingConfig::with_output_dir(&out_dir);
        cfg.resolution = Resolution::R1280x720;
        cfg.frame_rate = FrameRate::Fps30;
        cfg.quality = QualityPreset::Medium;
        cfg.codec = VideoCodec::Auto;
        cfg.container = ContainerFormat::Mp4;

        ctrl.start(cfg)
            .expect("real Windows desktop capture should start");
        thread::sleep(Duration::from_secs(1));
        ctrl.pause().expect("pause should finalize segment 0");
        thread::sleep(Duration::from_millis(300));
        ctrl.resume().expect("resume should start segment 1");
        thread::sleep(Duration::from_secs(1));

        let artifact = ctrl
            .stop()
            .expect("stop should produce validated playable MP4");
        assert!(artifact.output_path.is_file());
        assert!(artifact.file_size_bytes > 1024);
        assert_eq!(artifact.segment_count, 2);
        match artifact.validation {
            PlaybackValidation::Verified {
                probed_duration_secs,
                width,
                height,
                decode_checked,
                ..
            } => {
                assert!(decode_checked);
                assert_eq!((width, height), (1280, 720));
                assert!(probed_duration_secs >= 1.0);
            }
            PlaybackValidation::DecodeCheckedOnly => {
                panic!("expected ffprobe verification alongside ffmpeg");
            }
        }

        let _ = fs::remove_dir_all(&out_dir);
    }

    #[test]
    #[ignore = "requires ffmpeg and ffprobe in PATH (headless CI container validation)"]
    fn real_ffmpeg_synthetic_encode_probe_and_playback_validation() {
        let binaries = discover_binaries(None, None).expect("ffmpeg must be in PATH");
        let spawner = OsProcessSpawner;
        let out_dir = std::env::temp_dir().join(format!("titan-real-synth-{}", std::process::id()));
        fs::create_dir_all(&out_dir).unwrap();
        let mp4 = out_dir.join("synthetic.mp4");

        let caps = probe_capabilities(&binaries, &spawner).expect("probe real ffmpeg");
        let (codec, _) = caps
            .resolve_codec(VideoCodec::Auto, true)
            .expect("at least one H.264 encoder required");

        let generator_spawner = spawner
            .run_captured(
                &binaries.ffmpeg,
                &[
                    "-y".into(),
                    "-v".into(),
                    "error".into(),
                    "-f".into(),
                    "lavfi".into(),
                    "-i".into(),
                    "testsrc2=size=640x360:rate=30".into(),
                    "-t".into(),
                    "1".into(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                    "-c:v".into(),
                    codec.ffmpeg_name().into(),
                    "-movflags".into(),
                    "+faststart".into(),
                    mp4.to_string_lossy().into_owned(),
                ],
                Duration::from_secs(15),
            )
            .expect("generate real mp4");
        assert!(
            generator_spawner.exit.success,
            "ffmpeg failed: {}",
            generator_spawner.stderr
        );

        let (size, validation) =
            validate_recorded_file(&binaries, &spawner, &mp4).expect("output must validate");
        assert!(size > 0);
        assert!(matches!(
            validation,
            PlaybackValidation::Verified {
                width: 640,
                height: 360,
                decode_checked: true,
                ..
            }
        ));

        let _ = fs::remove_dir_all(&out_dir);
    }
}
