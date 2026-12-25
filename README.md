# TITAN Control

TITAN Control is planned as a lightweight native Windows hardware-monitoring and gaming-control application. This repository currently contains only the first shell foundation; hardware telemetry, game detection, recording, and system controls are not implemented.

## Current milestone

Milestone 0 plus the smallest Milestone 1 foundation: one Rust desktop app, a Slint navigation shell, JSON structured logs to stderr, per-user TOML configuration, and a small tested application-state/event layer. The dashboard deliberately displays em dashes and “Not connected” instead of fabricated readings.

## Prerequisites

- Rust stable 1.95 or newer.
- Windows 11 x64 and the Visual Studio 2022 C++ Build Tools (MSVC) for the intended release target.
- Slint 1.19.1 is pinned through `Cargo.lock` once dependencies have been resolved.

Slint's official setup guide currently requires Rust 1.95 or newer. The intended release target is `x86_64-pc-windows-msvc`. This initial source was created in a Linux ARM sandbox, which does not provide the Windows MSVC linker or the target PC; Windows Release build and resource measurements remain unverified.

## Commands

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo run -p titan-desktop
cargo build --release -p titan-desktop --target x86_64-pc-windows-msvc
```

On Windows, install the stable MSVC Rust target (if needed) and Visual Studio 2022 Build Tools before running the Release command. Set `RUST_LOG` to adjust the default `info` filter, for example `RUST_LOG=titan_desktop=debug`.

## Configuration and logging

The app creates `settings.toml` on first launch under `%APPDATA%/TITAN Control/` on Windows, or `$XDG_CONFIG_HOME/TITAN Control/` / `$HOME/.config/TITAN Control/` on Linux. The initial keys are `language`, `start_minimized`, and `launch_at_startup`; the latter two are settings only and do not trigger system changes in this milestone. Structured logs are JSON on stderr. Persistent/rotating log files are deferred until a product policy is selected.

## Scope boundaries

- Default posture: read-only; no administrator requirement or system modification.
- No production mock readings, sensor polling, external provider, database, or background service.
- Other navigation destinations are placeholders and clearly state they are not implemented.
- No hardware capability is claimed as verified until tested on the exact Windows 11 machine.

See `docs/ARCHITECTURE.md`, `docs/HARDWARE_SUPPORT.md`, `docs/RESOURCE_BUDGET.md`, and `docs/ADR/` for current decisions and open validation work.
