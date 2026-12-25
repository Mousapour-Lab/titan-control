# TITAN Control

TITAN Control is a native Windows hardware-monitoring and gaming-control application under staged development. This repository contains the Milestone 1 shell and an in-progress Milestone 2 read-only hardware telemetry path. Game detection, history, recording, and system controls are not implemented.

## Current milestone: Milestone 2 hardware MVP preview

Implemented in source: a typed telemetry contract that distinguishes valid zero from unavailable/error/unsupported data; one bounded sampling worker and latest-only snapshot mailbox; read-only CPU identity and total utilization, physical memory, system commit and TITAN working set adapters; optional runtime-loaded NVIDIA NVML telemetry; WMI inventory for motherboard, BIOS and physical storage; and live CPU/GPU/RAM dashboard cards with freshness states.

The target Windows 11 PC is not available in this development environment. Milestone 2 is **not accepted or hardware-verified**: a Windows cross-target `cargo check` is not a Windows link or runtime test, and no values have yet been compared with a trusted independent tool. Unsupported CPU/DIMM/board/drive sensors remain explicit; fan control is not implemented. See [`docs/HARDWARE_SUPPORT.md`](docs/HARDWARE_SUPPORT.md).

## Prerequisites

- Rust stable 1.95 or newer.
- Windows 11 x64 and Visual Studio 2022 C++ Build Tools (MSVC) for the intended target runtime/release build.
- Slint 1.19.1 is pinned through `Cargo.lock`.

The current verification environment is Linux aarch64. It can compile-check the `x86_64-pc-windows-msvc` Rust target, but does not provide a Windows runtime or the target PC.

## Commands

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo check -p titan-desktop --target x86_64-pc-windows-msvc
cargo run -p titan-desktop
cargo build --release -p titan-desktop --target x86_64-pc-windows-msvc
```

The first four commands pass in the current sandbox. `cargo run` on non-Windows uses the explicit unsupported-platform adapter and does not report host measurements as target-PC data. The Windows Release command still needs a Windows/MSVC toolchain and a subsequent runtime test on the target PC. Set `RUST_LOG` to adjust structured logs, for example `RUST_LOG=titan_desktop=debug`.

## Configuration and logging

The app creates `settings.toml` on first launch under `%APPDATA%/TITAN Control/` on Windows, or `$XDG_CONFIG_HOME/TITAN Control/` / `$HOME/.config/TITAN Control/` on Linux. The initial keys are `language`, `start_minimized`, and `launch_at_startup`; the latter two remain settings only and do not trigger system changes in this milestone. Structured logs are JSON on stderr. Persistent/rotating log files are deferred until a product policy is selected.

## Scope boundaries

- Default posture is read-only; no administrator requirement or system modification is introduced.
- No production mock readings, persistent telemetry history, game detection, FPS/frame-time path, recording path, or background service.
- Sampling currently starts in Normal mode (3 seconds). Idle (10 seconds) and Gaming (1 second) rates exist but automatic transitions await game/visibility detection.
- No capability is claimed as verified until tested on the exact Windows 11 target and compared with an independent tool.

See `docs/ARCHITECTURE.md`, `docs/HARDWARE_SUPPORT.md`, `docs/RESOURCE_BUDGET.md`, and `docs/ADR/` for architecture, support status, measurement requirements, and decisions.
