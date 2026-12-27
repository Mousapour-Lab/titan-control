//! Read-only Windows hardware monitoring subsystem for TITAN Control.
//!
//! This module is completely independent of Slint and translates validated
//! hardware telemetry into [`crate::telemetry::TelemetrySnapshot`] via
//! [`crate::provider::HardwareProvider`].

pub mod board_bios;
pub mod cpu;
pub mod gpu;
pub mod memory;
pub mod model;
pub mod provider;
pub mod storage;
pub mod validation;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use model::{
    BoardBiosSnapshot, CpuSnapshot, FirmwareMode, FirmwareStatus, GpuSnapshot, HardwareReport,
    MemorySnapshot, StorageDeviceSnapshot, VolumeSnapshot,
};
#[allow(unused_imports)]
pub use provider::HardwareMonitorProvider;
#[cfg(target_os = "windows")]
#[allow(unused_imports)]
pub use provider::WindowsHardwareMonitorProvider;
#[allow(unused_imports)]
pub use validation::{SnapshotCache, StalenessPolicy, validate_reading};
