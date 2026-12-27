# Third-party notices

TITAN Control is built with the crates below (direct dependencies, from
`Cargo.lock`). This file is a starting point for the licence audit, not a
completed one: before any public release, verify every transitive crate's
licence against its published metadata and record the outcome here.

| Crate | Version in lockfile | Notes |
| --- | --- | --- |
| slint | 1.19.1 | Royalty-free route chosen by the project owner; Slint is dual-licensed (MIT OR Apache-2.0). The Settings page links here. |
| anyhow | 1.0.105 | — |
| serde | 1.0.230 | — |
| toml | 0.9.12+spec-1.1.0 | — |
| tracing | 0.1.45 | — |
| tracing-subscriber | 0.3.24 | — |
| nvml-wrapper | 0.13.0 | Windows only; loads the NVIDIA driver NVML library at runtime. The DLL is not redistributed. |
| windows-sys | 0.101.0 (direct) | Windows only. |
| wmi | 0.18.4 | Windows only. |

No new dependency was added by the UI redesign phase. Theme tokens,
log-file writing and log rotation are implemented with the standard
library and the already-present `tracing-subscriber`.
