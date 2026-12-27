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
| tokio | 1.x (see Cargo.lock) | Added for the DNS benchmark (Milestone 3). MIT licence. Features: net, io-util, time, sync, rt, macros. The runtime is created lazily on first benchmark run, never at startup. |
| rand | 0.9.x (see Cargo.lock) | DNS transaction-id generation. MIT OR Apache-2.0. |
| rusqlite | 0.34.x (see Cargo.lock) | SQLite persistence for DNS shortlists (Milestone 3 storage). MIT licence. The `bundled` feature compiles the SQLite amalgamation (SQLite is public domain) from source at build time; no system SQLite is required or redistributed. |

The UI redesign phase added no new dependency. Theme tokens,
log-file writing and log rotation are implemented with the standard
library and the already-present `tracing-subscriber`.

Milestone 3 (DNS benchmark) added tokio, rand and rusqlite after a
licence review: all three are permissive (MIT / MIT OR Apache-2.0)
with no copyleft or redistribution restrictions. Exact resolved
versions are published by CI as `dep` annotations on each run (see
`windows-ci.yml`) until a refreshed `Cargo.lock` is committed.
